//! MCP stdio server: the code graph and the long-term memory as tools for a
//! coding agent.
//!
//! The transport is newline-delimited JSON-RPC 2.0 on stdin and stdout, written
//! by hand: a tool server needs four methods (`initialize`, `tools/list`,
//! `tools/call`, `ping`), and owning them keeps the binary free of an async
//! runtime and gives exact control over how many bytes each answer costs.
//! The tool logic is in [`Server::call`], apart from the transport.
//!
//! Every answer is compact text under a token budget and ends with the indexed
//! commit. The server process owns the database: before answering it re-indexes
//! a working tree that changed.

use anyhow::{bail, Context, Result};
use argus_core::{content_hash, NodeLabel, NodeRec};
use argus_memory::{recall, refresh_pages, retain, search_pages, Outcome, RecallOptions, RetainInput, BRANCH_TAG};
use argus_retrieve::budget::{count, truncate_lines, DEFAULT_TOOL_BUDGET};
use argus_retrieve::names::clean_target;
use argus_retrieve::{
    architecture, commit_line, dependencies, evidence_pack, impact, refresh_if_stale_with, render_deps, render_impact,
    render_impact_chain, render_trace, render_trace_chain, repo_map, resolve_targets, trace, unix_now, Freshness,
    IndexOptions, PackOptions, WalkOptions,
};
use argus_store::GraphStore;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Told to the client at `initialize`. Short on purpose: it is part of every
/// session's prompt.
pub const INSTRUCTIONS: &str = "Code graph and project memory for this repository. \
Ask here before the first grep, directory listing or file read: `search_code_context` for a task or question, \
`analyze_change_impact` before editing a symbol or file, `trace_execution_flow` and `find_dependencies` for how code connects, \
`get_architecture_context` for services, APIs, queues and tables, `get_file_outline` before reading a whole file, \
`get_relevant_source` for exact lines, `search_symbols` when unsure of a name. \
`recall_memory` returns decisions and conventions from earlier sessions; `retain_memory` stores one at the end of a task. \
Read raw files only for lines these tools located. Edges marked inferred or unresolved are not verified: check them.";

/// Protocol revisions this server speaks. The tool methods are the same in all.
const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_BUDGET: usize = 20_000;
/// Directory entries read at most when looking for a file on disk.
const MAX_WALK: usize = 30_000;
/// Folders never searched for a file: version control, dependencies, builds.
const SKIP_DIRS: [&str; 12] = [
    ".git",
    "node_modules",
    "vendor",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".terraform",
    ".idea",
];
/// Default for [`Server::fresh_for`].
const FRESH_FOR: Duration = Duration::from_millis(250);
/// Default for [`Server::listing_for`].
const LISTING_FOR: Duration = Duration::from_secs(20);
/// The longest one call reads files for lines that name a file.
const MENTIONS_TIME: Duration = Duration::from_millis(1500);
/// Characters of a question that are searched: the rest of a pasted page
/// adds search time and no better starting points.
const MAX_QUESTION_CHARS: usize = 1500;
/// Targets of one call that are looked up; a folder gives the symbols of this many files.
const MAX_TARGETS: usize = 8;
const MAX_FOLDER_FILES: usize = 30;

// The names a model gives the one thing each tool needs. The first is the
// published one; the others are what the same idea is called in the other
// tools and in other agents' tools, accepted so a slip is not a failed call.
const QUESTION: &[&str] = &[
    "question",
    "query",
    "q",
    "text",
    "prompt",
    "task",
    "description",
    "input",
];
const TARGET: &[&str] = &[
    "target",
    "file",
    "path",
    "file_path",
    "symbol",
    "name",
    "targets",
    "files",
    "symbols",
    "paths",
    "names",
    "filename",
];
const SYMBOL: &[&str] = &[
    "symbol",
    "target",
    "name",
    "endpoint",
    "function",
    "symbols",
    "qualified_name",
    "query",
];
const QUERY: &[&str] = &[
    "query", "q", "question", "name", "symbol", "pattern", "text", "search", "keyword",
];
const FILE: &[&str] = &["file", "path", "file_path", "filename", "target", "files"];
const FACT: &[&str] = &["text", "fact", "content", "memory", "statement", "note"];
const BUDGET: &[&str] = &["budget", "max_tokens", "token_budget", "tokens"];
/// A name in the answer of an impact or a flow whose chain is wanted too. Not
/// in the schema: every request would carry its description.
const WHY: &str = "why";
/// Arguments that never hold the thing a tool is asked about.
const OPTIONS: &[&str] = &[
    WHY,
    "budget",
    "max_tokens",
    "token_budget",
    "tokens",
    "service",
    "direction",
    "max_depth",
    "depth",
    "limit",
    "max_results",
    "top_k",
    "kind",
    "key",
    "tags",
    "start_line",
    "end_line",
    "start",
    "end",
    "line",
    "lines",
    "range",
];
/// Sessions remembered at once; the oldest is forgotten first.
const MAX_SESSIONS: usize = 64;
/// Answers remembered per session for [`Server::dedup`].
const MAX_ANSWERS: usize = 256;

/// What a session (see [`Server::call_in`]) has received.
#[derive(Debug, Default)]
struct McpSession {
    /// Symbol id -> hash of the source already returned whole.
    sent: HashMap<String, String>,
    /// Tool and arguments -> (hash of the answer, the call that gave it).
    answers: HashMap<String, (String, u32)>,
    calls: u32,
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

impl ToolDef {
    /// What a call can do, for the client that has to allow it. Without this,
    /// clients assume the worst: `codex exec`, where nobody can be asked,
    /// refuses every call ("requires approval, but approval policy is never").
    pub fn annotations(&self) -> Value {
        match self.name {
            // Adds to Argus's own memory; an older fact is superseded, not deleted.
            "retain_memory" => json!({ "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false }),
            _ => json!({ "readOnlyHint": true, "openWorldHint": false }),
        }
    }
}

/// Extra properties are allowed: the server ignores what it does not know, and
/// a client that checks arguments against the schema must not refuse a call
/// for one.
fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// The tools, in the order they are listed to the client. Descriptions are one
/// line each: they are sent with every session.
pub fn tools() -> Vec<ToolDef> {
    let budget = json!({ "type": "integer", "description": "Token budget for the answer" });
    vec![
        ToolDef {
            name: "search_code_context",
            description: "Ranked code context for a task or question: starting symbols with source, what they use, what uses them, tests.",
            input_schema: schema(
                json!({ "question": { "type": "string", "description": "The task, in words or names" }, "service": { "type": "string", "description": "Restrict to one service" }, "budget": budget }),
                &["question"],
            ),
        },
        ToolDef {
            name: "trace_execution_flow",
            description: "Call path from or to a symbol or endpoint, across services, with call sites.",
            input_schema: schema(
                json!({
                    "symbol": { "type": "string", "description": "Symbol name, qualified name, or endpoint like `POST /orders`" },
                    "direction": { "type": "string", "enum": ["downstream", "upstream"] },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 6 },
                    "budget": budget
                }),
                &["symbol"],
            ),
        },
        ToolDef {
            name: "analyze_change_impact",
            description: "What is affected by changing a symbol or file: code, tests, APIs, services.",
            input_schema: schema(json!({ "target": { "type": "string", "description": "Symbol or file path" }, "budget": budget }), &["target"]),
        },
        ToolDef {
            name: "find_dependencies",
            description: "Direct upstream and downstream edges of a symbol, file, service, endpoint, table or queue, with provenance.",
            input_schema: schema(json!({ "target": { "type": "string", "description": "Symbol, file path or service" }, "budget": budget }), &["target"]),
        },
        ToolDef {
            name: "get_relevant_source",
            description: "Exact source of symbols, or of a file line range.",
            input_schema: schema(
                json!({
                    "symbols": { "type": "array", "items": { "type": "string" } },
                    "file": { "type": "string" },
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 },
                    "budget": budget
                }),
                &[],
            ),
        },
        ToolDef {
            name: "get_file_outline",
            description: "A file's symbols with line ranges and signatures: read this instead of the whole file.",
            input_schema: schema(json!({ "file": { "type": "string" }, "budget": budget }), &["file"]),
        },
        ToolDef {
            name: "search_symbols",
            description: "Symbols whose name matches a word or part of a name, with file and lines.",
            input_schema: schema(
                json!({ "query": { "type": "string", "description": "Name or part of one" }, "limit": { "type": "integer", "minimum": 1, "maximum": 50 } }),
                &["query"],
            ),
        },
        ToolDef {
            name: "get_architecture_context",
            description: "Services and what connects them: dependencies, endpoints, queues, tables, key symbols.",
            input_schema: schema(json!({ "service": { "type": "string" }, "budget": budget }), &[]),
        },
        ToolDef {
            name: "recall_memory",
            description: "Decisions, conventions and facts from earlier sessions that match a query.",
            input_schema: schema(json!({ "query": { "type": "string" }, "budget": budget }), &["query"]),
        },
        ToolDef {
            name: "retain_memory",
            description: "Store one fact for later sessions (a decision, a convention, what a task found).",
            input_schema: schema(
                json!({
                    "text": { "type": "string", "description": "One statement" },
                    "kind": { "type": "string", "enum": ["world", "experience", "decision", "convention", "observation"] },
                    "key": { "type": "string", "description": "What it is about, e.g. `auth.token-expiry`; a newer fact with the same key replaces it" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }),
                &["text"],
            ),
        },
    ]
}

/// Answer one JSON-RPC message of the protocol. `call` runs a tool by name
/// and returns its text. `None` for a notification. The transport (stdio
/// lines, HTTP posts) is the caller's.
pub fn reply(message: &Value, call: &mut dyn FnMut(&str, &Value) -> Result<String>) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    // A response of the client (to a request this server never sends) is not answered.
    if method.is_empty() && (message.get("result").is_some() || message.get("error").is_some()) {
        return None;
    }
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let reply = |result: Value| {
        id.clone()
            .map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    };
    let fail = |code: i64, text: String| {
        Some(
            json!({ "jsonrpc": "2.0", "id": id.clone().unwrap_or(Value::Null), "error": { "code": code, "message": text } }),
        )
    };
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if PROTOCOLS.contains(&asked) {
                asked
            } else {
                PROTOCOLS[1]
            };
            reply(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": argus_core::names::BIN, "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => reply(json!({})),
        "tools/list" => {
            let list: Vec<Value> = tools()
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                        "annotations": t.annotations(),
                    })
                })
                .collect();
            reply(json!({ "tools": list }))
        }
        "tools/call" => {
            let name = tool_name(params.get("name").and_then(Value::as_str).unwrap_or(""));
            let args = arguments(&params);
            let (text, is_error) = match call(&name, &args) {
                Ok(text) => (text, false),
                Err(e) => (format!("error: {e}\n"), true),
            };
            reply(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
        }
        "resources/list" => reply(json!({ "resources": [] })),
        "resources/templates/list" => reply(json!({ "resourceTemplates": [] })),
        "prompts/list" => reply(json!({ "prompts": [] })),
        "logging/setLevel" => reply(json!({})),
        // A notification gets no answer, whatever it is.
        _ if id.is_none() => None,
        "" => fail(-32600, "not a JSON-RPC request".to_string()),
        other => fail(-32601, format!("method `{other}` is not supported")),
    }
}

/// The Codex thread whose conversation gets the answer to a `tools/call`.
/// Other clients do not say who asks, and what a code-mode script prints of an
/// answer (Codex names its calls `exec-<uuid>`) nobody knows.
pub fn thread(message: &Value) -> Option<&str> {
    let call = message.pointer("/params/_meta/callId").and_then(Value::as_str);
    asking_thread(message).filter(|_| !call.is_some_and(|id| id.starts_with("exec-")))
}

/// The Codex thread that makes a `tools/call`, by itself or in a script.
pub fn asking_thread(message: &Value) -> Option<&str> {
    message.pointer("/params/_meta/threadId")?.as_str()
}

/// The root of the git repository that thread works in, when Codex names one.
pub fn workspace(message: &Value) -> Option<&str> {
    let named = message.pointer("/params/_meta/x-codex-turn-metadata/workspaces")?;
    let mut roots = named.as_object()?.keys();
    let root = roots.next()?;
    roots.next().is_none().then_some(root)
}

/// The tool a client means by `raw`: its name, also when it comes with the
/// server's name in front (`local_graph.search_code_context`,
/// `mcp__local_graph__search_code_context`), in other case or with dashes.
/// A name that is no tool is returned as it came. `retain_memory` writes, so
/// it is run only under its own name or with a server's name in front, never
/// for a longer name that merely ends in it.
pub fn tool_name(raw: &str) -> String {
    let names: Vec<&str> = tools().iter().map(|t| t.name).collect();
    let lower = raw.trim().to_lowercase().replace(['-', ' '], "_");
    if names.contains(&lower.as_str()) {
        return lower;
    }
    let tail = lower.rsplit(['.', '/', ':']).next().unwrap_or("");
    let tail = tail.rsplit("__").next().unwrap_or("");
    if names.contains(&tail) {
        return tail.to_string();
    }
    match names.iter().find(|n| **n != "retain_memory" && lower.ends_with(*n)) {
        Some(n) => n.to_string(),
        None => raw.to_string(),
    }
}

/// The arguments of a `tools/call`, as an object whenever they can be read as
/// one: sent as a JSON string, or wrapped once more in `arguments`, `args`,
/// `input` or `params`. Anything else (a bare string, a list) is passed on
/// and taken as the one thing the tool needs.
pub fn arguments(params: &Value) -> Value {
    let mut args = ["arguments", "args", "input"]
        .iter()
        .find_map(|k| params.get(*k).filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or_else(|| json!({}));
    for _ in 0..2 {
        if let Value::String(text) = &args {
            match serde_json::from_str::<Value>(text) {
                Ok(parsed) if parsed.is_object() || parsed.is_array() => args = parsed,
                _ => break,
            }
        }
        let inner = args.as_object().filter(|o| o.len() == 1).and_then(|o| {
            ["arguments", "args", "input", "params"]
                .iter()
                .find_map(|k| o.get(*k))
                .filter(|v| v.is_object() || v.as_str().is_some_and(|s| s.trim_start().starts_with('{')))
                .cloned()
        });
        match inner {
            Some(inner) => args = inner,
            None => break,
        }
    }
    args
}

/// The branch that is checked out in `root` when that is a linked worktree:
/// its `.git` is a file that names the folder with its `HEAD`.
fn worktree_branch(root: &Path) -> Option<String> {
    let link = std::fs::read_to_string(root.join(".git")).ok()?;
    let dir = root.join(link.trim().strip_prefix("gitdir: ")?);
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(str::to_string)
}

/// What a refresh of the index is doing, shared with the thread that runs it.
#[derive(Default)]
struct Refresh {
    state: Mutex<RefreshState>,
    done: Condvar,
}

#[derive(Default)]
struct RefreshState {
    fresh: Freshness,
    /// When the refresh that is running started.
    running: Option<Instant>,
    /// Why the last refresh failed.
    error: Option<String>,
    /// The running refresh is writing: it has taken changed files out of
    /// the graph and has not stored the edges again yet, so the graph is
    /// not whole (see [`argus_retrieve::index_repo_with`]).
    writing: bool,
    /// How many times a refresh started to write.
    writes: u64,
}

/// A poisoned lock means a thread panicked while it held it; the data is
/// still the best there is, and one panic must not fail every later call.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Server {
    store: Arc<dyn GraphStore>,
    root: PathBuf,
    index: IndexOptions,
    refresh: Arc<Refresh>,
    /// What each session received, by its name (see [`Server::call_in`]).
    sessions: HashMap<String, McpSession>,
    session_order: VecDeque<String>,
    /// The session of the call being answered.
    current: Option<String>,
    /// The folder the agent works in, when the caller knows it: a relative
    /// path the agent gives is read from there first.
    cwd: Option<PathBuf>,
    /// The files of the repository as last listed, and when.
    listing: RefCell<Option<(Instant, Arc<Vec<String>>)>>,
    /// When the call being answered started.
    call_started: Instant,
    /// The answer being built is not a plain answer of the graph (a note
    /// about a refresh, how to call the tool, a failure): it is not
    /// remembered for [`Server::dedup`].
    passing: bool,
    /// Where pages are mirrored as markdown; `None` keeps them in the database only.
    pub pages_dir: Option<PathBuf>,
    /// Re-index a changed tree before answering. Off for a read-only snapshot.
    pub keep_fresh: bool,
    /// A tree that was checked this recently is not checked again.
    pub fresh_for: Duration,
    /// How long a call waits for the index to be brought up to date before it
    /// answers from the graph as it is (with a line that says so), while the
    /// refresh goes on in the background. `None` waits until it is done: one
    /// client on a pipe, where nothing else queues behind the call.
    pub refresh_wait: Option<Duration>,
    /// The list of the repository's files is read from disk at most this
    /// often, unless a name is not in it.
    pub listing_for: Duration,
}

/// The JSON type of a value, for a line that says what a call carried.
fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "list",
        Value::Object(_) => "object",
    }
}

/// The argument names of a call with the type of each value, never the
/// values (they hold names from the user's code): `file: string, budget: number`.
pub fn shape(args: &Value) -> String {
    match args {
        Value::Object(o) if o.is_empty() => "no arguments".to_string(),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| format!("{k}: {}", json_type(v)))
            .collect::<Vec<_>>()
            .join(", "),
        other => format!("a bare {}", json_type(other)),
    }
}

fn usable(v: &Value) -> Vec<String> {
    let one = |v: &Value| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

/// The values of the first of `keys` the call carries: a string, a number
/// (as text) or a list of them. Without any of the keys: arguments that are
/// one bare string or list, or the one string among arguments that are not
/// options.
fn strings(args: &Value, keys: &[&str]) -> Vec<String> {
    for k in keys {
        let found = args.get(*k).map(usable).unwrap_or_default();
        if !found.is_empty() {
            return found;
        }
    }
    match args {
        Value::Object(o) => {
            let mut rest = o
                .iter()
                .filter(|(k, v)| !OPTIONS.contains(&k.as_str()) && (v.is_string() || v.is_array()))
                .map(|(_, v)| usable(v))
                .filter(|v| !v.is_empty());
            match (rest.next(), rest.next()) {
                (Some(only), None) => only,
                _ => Vec::new(),
            }
        }
        other => usable(other),
    }
}

/// The values of the first of `keys` the call carries, and nothing else: for
/// a tool that writes, where a call that does not name what to store must
/// not have another argument, or a bare string, stored in its place.
fn named(args: &Value, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .map(|k| args.get(*k).map(usable).unwrap_or_default())
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

fn opt_text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// A count a call gives under one of `keys`: a number, or a number in a string.
fn num(args: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| match args.get(*k) {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Some(Value::String(s)) => {
            let s = s.trim();
            s.parse::<u64>()
                .ok()
                .or_else(|| s.parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f as u64))
        }
        _ => None,
    })
}

fn budget_arg(args: &Value, default: usize) -> usize {
    num(args, BUDGET)
        .map(|b| b.min(MAX_BUDGET as u64) as usize)
        .unwrap_or(default)
        .clamp(100, MAX_BUDGET)
}

/// `Some(true)` downstream, `Some(false)` upstream, `None` both ways.
fn direction(args: &Value) -> Option<bool> {
    let word = opt_text(args, "direction").unwrap_or("").to_lowercase();
    match word.as_str() {
        "up" | "upstream" | "callers" | "caller" | "incoming" | "inbound" | "in" | "backward" | "backwards"
        | "reverse" | "to" | "called_by" | "before" => Some(false),
        "both" | "all" | "bidirectional" | "any" => None,
        _ => Some(true),
    }
}

/// The lines of a lookup's note that say the answer is for less, or for
/// something else, than what was named (they start with `note:` and go in
/// front of the answer), and the other lines (names that were not found,
/// which go after it).
fn front_notes(note: &str) -> (String, String) {
    let (mut front, mut rest) = (String::new(), String::new());
    for line in note.split_inclusive('\n') {
        if line.starts_with("note:") {
            front.push_str(line);
        } else {
            rest.push_str(line);
        }
    }
    (front, rest)
}

fn label_of(n: &NodeRec) -> &str {
    if n.qualified_name.is_empty() {
        &n.name
    } else {
        &n.qualified_name
    }
}

/// Answers questions about the code ([`argus_retrieve::ask`]) from the graph of
/// a [`Server`].
pub struct Reader {
    store: Arc<dyn GraphStore>,
    root: PathBuf,
    refresh: Arc<Refresh>,
    fresh: bool,
    until: Instant,
}

/// What was there already and comes closest to what some files add.
pub struct Nearest {
    pub functions: Vec<argus_retrieve::same::Candidate>,
    pub tables: Vec<argus_retrieve::same::TableCandidate>,
}

/// Why there is no answer while the graph is written.
pub const BEING_WRITTEN: &str =
    "The graph is being brought up to date with files that have changed. Ask again in a few seconds.";

impl Reader {
    /// The answer to a question; `None` when the graph was not whole in time.
    pub fn ask(&self, question: &str, target: Option<String>) -> Result<Option<argus_retrieve::ask::Answer>> {
        let mut opts = argus_retrieve::ask::AskOptions {
            target,
            root: Some(self.root.clone()),
            ..Default::default()
        };
        self.read(|fresh| {
            opts.fresh = fresh;
            argus_retrieve::ask::ask(self.store.as_ref(), question, &opts)
        })
    }

    /// What is known about the databases; `None` when the graph was not whole in
    /// time.
    pub fn schema(&self) -> Result<Option<argus_retrieve::schema::Known>> {
        self.read(|fresh| argus_retrieve::schema::known(self.store.as_ref(), fresh))
    }

    /// The functions that repeat another one; `None` when the graph was not whole,
    /// or the functions were not all read, in time.
    pub fn same(&self, asked: &argus_retrieve::same::Asked) -> Result<Option<argus_retrieve::same::Report>> {
        let found = self.read(|_| argus_retrieve::same::report(self.store.as_ref(), &self.root, asked, self.until))?;
        Ok(found.flatten())
    }

    /// What was there already and comes closest to the functions and the tables
    /// that `files` add, at most `most` for each; `None` as for [`same`](Self::same).
    pub fn nearest(&self, files: &[argus_retrieve::same::NewFile], most: usize) -> Result<Option<Nearest>> {
        let found = self.read(|_| {
            let store = self.store.as_ref();
            let functions = argus_retrieve::same::nearest(store, &self.root, files, most, self.until)?;
            let tables = argus_retrieve::same::nearest_tables(store, files, most)?;
            Ok(functions.map(|functions| Nearest { functions, tables }))
        })?;
        Ok(found.flatten())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What `read` gives, read from a whole graph; it is told whether the graph
    /// holds the files as they are. While changed files are written into the
    /// graph this waits, and what was read meanwhile is read again. `None` when
    /// that lasts beyond the time there is.
    fn read<T>(&self, mut read: impl FnMut(bool) -> Result<T>) -> Result<Option<T>> {
        loop {
            let Some((writes, fresh)) = self.whole() else {
                return Ok(None);
            };
            let got = read(fresh);
            let state = locked(&self.refresh.state);
            if !state.writing && state.writes == writes {
                return got.map(Some);
            }
            drop(state);
            if Instant::now() >= self.until {
                return Ok(None);
            }
        }
    }

    /// Wait until nothing is written into the graph: how many times that had
    /// started by then, and whether the graph holds the files as they are.
    fn whole(&self) -> Option<(u64, bool)> {
        let mut state = locked(&self.refresh.state);
        while state.writing {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let woken = self.refresh.done.wait_timeout(state, left);
            state = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
        // The refresh that was still running when this was made may be through.
        let through = state.running.is_none() && state.error.is_none();
        Some((state.writes, self.fresh || through))
    }
}

impl Server {
    pub fn new(store: Box<dyn GraphStore>, root: &Path, index: IndexOptions) -> Server {
        Server {
            store: Arc::from(store),
            root: root.to_path_buf(),
            index,
            refresh: Arc::new(Refresh::default()),
            sessions: HashMap::new(),
            session_order: VecDeque::new(),
            current: None,
            cwd: None,
            listing: RefCell::new(None),
            call_started: Instant::now(),
            passing: false,
            pages_dir: None,
            keep_fresh: true,
            fresh_for: FRESH_FOR,
            refresh_wait: None,
            listing_for: LISTING_FOR,
        }
    }

    /// The store this server answers from.
    pub fn store(&self) -> &dyn GraphStore {
        self.store.as_ref()
    }

    /// The graph for a caller that goes on with it when this server is free again.
    pub fn shared_store(&self) -> Arc<dyn GraphStore> {
        self.store.clone()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn commit(&self) -> String {
        self.store
            .repository()
            .ok()
            .flatten()
            .map(|(_, c)| c)
            .unwrap_or_default()
    }

    /// Take the working tree as `seen` saw it as indexed: for a caller that
    /// ran the index itself before it made this server, so the first call
    /// does not run it again. `seen` is from before that index run started
    /// ([`argus_retrieve::index_repo_fresh`]), so a file that changed while it
    /// ran is indexed by the first check.
    pub fn set_fresh(&mut self, seen: Freshness) {
        locked(&self.refresh.state).fresh = seen;
    }

    /// True while a refresh of the index runs in the background.
    pub fn refreshing(&self) -> bool {
        locked(&self.refresh.state).running.is_some()
    }

    /// True while a refresh is writing changed files and their edges: the
    /// graph is not whole then. Symbols of the changed files can be missing,
    /// and so can every edge from or to them, also in code that did not
    /// change. A caller that keeps what it reads (context added to a
    /// conversation) must not read the graph while this is true.
    pub fn rebuilding(&self) -> bool {
        locked(&self.refresh.state).writing
    }

    /// For tests: take the graph as being rebuilt (or no longer).
    #[doc(hidden)]
    pub fn set_rebuilding(&self, on: bool) {
        let mut state = locked(&self.refresh.state);
        state.writing = on;
        if on {
            state.writes += 1;
        }
        self.refresh.done.notify_all();
    }

    /// Whether the graph is being rebuilt, and how many rebuilds have started.
    fn rebuild_mark(&self) -> (bool, u64) {
        let state = locked(&self.refresh.state);
        (state.writing, state.writes)
    }

    /// Bring the index up to date, waiting at most [`Server::refresh_wait`]
    /// for it. The check and the index run are on a thread of their own with
    /// the shared store, so a slow one (a large folder, a changed file whose
    /// edges are resolved again) never holds the answer longer than that:
    /// the answer then comes from the graph as it is, with the returned line
    /// in front. A failure does not block the answer either; it is reported
    /// in front of it, because the answer may then be stale.
    ///
    /// Past [`Server::fresh_for`] the tree is always looked at: the answer
    /// of a graph tool is read as the code as it is now.
    pub fn freshen(&mut self) -> Option<String> {
        self.freshen_as(false)
    }

    /// [`Server::freshen`] for context that is added to a request, not asked
    /// for by a tool call: on a folder where looking at the tree is slow,
    /// the look is repeated less often ([`Freshness::due_unhurried`]).
    pub fn freshen_unhurried(&mut self) -> Option<String> {
        self.freshen_as(true)
    }

    fn freshen_as(&mut self, unhurried: bool) -> Option<String> {
        if !self.keep_fresh {
            return None;
        }
        let shared = self.refresh.clone();
        let mut state = locked(&shared.state);
        if state.running.is_none() {
            let due = if unhurried {
                state.fresh.due_unhurried(self.fresh_for)
            } else {
                state.fresh.due(self.fresh_for)
            };
            if !due {
                return None;
            }
            state.running = Some(Instant::now());
            state.error = None;
            let mut fresh = std::mem::take(&mut state.fresh);
            let (store, root, index, min) = (
                self.store.clone(),
                self.root.clone(),
                self.index.clone(),
                self.fresh_for,
            );
            let thread = self.refresh.clone();
            let spawned = std::thread::Builder::new()
                .name("argus-refresh".to_string())
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let writing = |on: bool| {
                            let mut state = locked(&thread.state);
                            state.writing = on;
                            if on {
                                state.writes += 1;
                            }
                        };
                        let report = refresh_if_stale_with(store.as_ref(), &root, &index, &mut fresh, min, &writing);
                        // Also after a failure: what the run left is all there is
                        // until the next one, and the warning says the index failed.
                        writing(false);
                        let report = report?;
                        // New commits and merged pull requests since the last call.
                        let _ = argus_memory::ingest_repo_history(store.as_ref(), &root, unix_now());
                        Ok::<_, anyhow::Error>(report)
                    }));
                    let mut state = locked(&thread.state);
                    state.fresh = fresh;
                    state.running = None;
                    state.writing = false;
                    state.error = match result {
                        Ok(Ok(_)) => None,
                        Ok(Err(e)) => Some(format!("{e:#}")),
                        Err(_) => Some("the index run stopped unexpectedly".to_string()),
                    };
                    thread.done.notify_all();
                });
            if let Err(e) = spawned {
                state.running = None;
                return Some(format!("warning: index not refreshed, answer may be stale: {e}\n"));
            }
        }
        // Calls that arrive while a refresh runs wait for what is left of
        // the one allowance, not for a new one each.
        while let Some(started) = state.running {
            match self.refresh_wait {
                None => state = shared.done.wait(state).unwrap_or_else(|e| e.into_inner()),
                Some(wait) => {
                    let left = wait.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        return Some(
                            "note: the index is being brought up to date in the background; this answer is from the graph as it was a moment ago, so code changed in the last seconds may be missing or shown as it was.\n"
                                .to_string(),
                        );
                    }
                    state = shared
                        .done
                        .wait_timeout(state, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        }
        state
            .error
            .as_ref()
            .map(|e| format!("warning: index not refreshed, answer may be stale: {e}\n"))
    }

    /// What a question about the code is answered from: the graph, brought up
    /// to date first as for a tool call. The answer is worked out on the
    /// [`Reader`], which needs neither this server nor the lock it is kept
    /// behind. Neither waits for the graph beyond `until`.
    pub fn reader(&mut self, until: Instant) -> Reader {
        let usual = self.refresh_wait;
        let left = until.saturating_duration_since(Instant::now());
        self.refresh_wait = Some(usual.map_or(left, |wait| wait.min(left)));
        let behind = self.freshen().is_some();
        self.refresh_wait = usual;
        Reader {
            store: self.store.clone(),
            root: self.root.clone(),
            refresh: self.refresh.clone(),
            fresh: !behind,
            until,
        }
    }

    /// The state of the session being answered, created on first use.
    fn session(&mut self) -> Option<&mut McpSession> {
        let id = self.current.clone()?;
        if !self.sessions.contains_key(&id) {
            if self.sessions.len() >= MAX_SESSIONS {
                if let Some(old) = self.session_order.pop_front() {
                    self.sessions.remove(&old);
                }
            }
            self.session_order.push_back(id.clone());
        }
        Some(self.sessions.entry(id).or_default())
    }

    /// Run one tool for the client on stdio and return its text. Nothing says
    /// here when that client drops an earlier answer, so each one is whole.
    pub fn call(&mut self, name: &str, args: &Value) -> Result<String> {
        self.call_in(None, name, args)
    }

    /// Run one tool and return its text. An answer may point to an earlier one
    /// of the same `session`, so that is a name for as long as nothing leaves
    /// the conversation of the one who asks: after a compaction it is another.
    /// `None`: the caller cannot tell, and every answer is whole. The tool's
    /// name and the arguments are taken as [`tool_name`] and [`arguments`]
    /// read them.
    pub fn call_in(&mut self, session: Option<&str>, name: &str, args: &Value) -> Result<String> {
        let name = tool_name(name);
        let args = arguments(&json!({ "arguments": args }));
        self.current = session.map(str::to_string);
        self.call_started = Instant::now();
        self.passing = false;
        let text = self.run(&name, &args)?;
        Ok(self.dedup(&name, &args, text))
    }

    /// The same call with the same answer as earlier in the session gets a
    /// one-line pointer to that call instead (after Gortex's conditional
    /// fetch). Asked again, the answer is sent whole: the client evidently
    /// no longer has it.
    fn dedup(&mut self, name: &str, args: &Value, text: String) -> String {
        if name == "retain_memory" || self.passing || text.starts_with("error") {
            return text;
        }
        let Some(s) = self.session() else {
            return text;
        };
        s.calls += 1;
        let call = s.calls;
        let key = format!("{name} {args}");
        let hash = content_hash(text.as_bytes());
        if let Some((_, at)) = s.answers.get(&key).filter(|(h, _)| *h == hash) {
            let at = *at;
            let pointer = format!(
                "Same answer as call {at} of this session: nothing changed since. If it is no longer in your context, ask again and it is sent whole.\n"
            );
            s.answers.insert(key, (content_hash(pointer.as_bytes()), call));
            return pointer;
        }
        if s.answers.len() >= MAX_ANSWERS {
            s.answers.clear();
        }
        s.answers.insert(key, (hash, call));
        text
    }

    fn run(&mut self, name: &str, args: &Value) -> Result<String> {
        if !tools().iter().any(|t| t.name == name) {
            let names: Vec<&str> = tools().iter().map(|t| t.name).collect();
            bail!("unknown tool `{name}`; the tools are: {}", names.join(", "));
        }
        // Recall needs the latest commits too; storing a fact needs nothing fresh.
        let warning = if name == "retain_memory" { None } else { self.freshen() };
        // While the refresh that runs beside the calls is writing, the graph
        // is not whole: changed files have lost their edges, in both
        // directions. A tool whose whole answer is edges does not answer
        // from that (it would say nothing depends on the code that was just
        // edited); it says to ask again. The other tools answer, with a
        // line that says what can be missing. A rebuild that started while
        // the answer was being read counts the same.
        let edges = matches!(
            name,
            "analyze_change_impact" | "find_dependencies" | "trace_execution_flow"
        );
        let before = self.rebuild_mark();
        let answer = if before.0 && edges {
            None
        } else {
            Some(match name {
                "search_code_context" => self.search_code_context(args),
                "trace_execution_flow" => self.trace_execution_flow(args),
                "analyze_change_impact" => self.analyze_change_impact(args),
                "find_dependencies" => self.find_dependencies(args),
                "get_relevant_source" => self.get_relevant_source(args),
                "get_file_outline" => self.get_file_outline(args),
                "search_symbols" => self.search_symbols(args),
                "get_architecture_context" => self.get_architecture_context(args),
                "recall_memory" => self.recall_memory(args),
                _ => self.retain_memory(args),
            })
        };
        let after = self.rebuild_mark();
        let rebuilt = name != "retain_memory" && (before.0 || after.0 || before.1 != after.1);
        let answer = match answer {
            Some(answer) if !(rebuilt && edges) => answer,
            _ => Ok(format!(
                "The graph is being rebuilt after a change to the code. `{name}` answers from the links between symbols (calls, imports, tests), and those of the changed files are not stored again yet: an answer now could say that nothing depends on code that has dependents, so nothing was looked up. Ask again in a few seconds; search_symbols, get_file_outline and get_relevant_source answer meanwhile.\n"
            )),
        };
        // The line about an index that is behind gives way to the one about
        // a rebuild; a failed refresh is said either way.
        let mut warning = warning.filter(|w| !rebuilt || w.starts_with("warning:"));
        if rebuilt {
            self.passing = true;
            if !edges {
                warning = Some(
                    warning.unwrap_or_default()
                        + "note: the graph is being rebuilt after a change to the code: for some seconds, symbols of the changed files and the links from and to them (callers, dependents, tests) can be missing from this answer.\n",
                );
            }
        }
        // A query the database refused, a file that cannot be read: the call
        // is answered with what happened. The client's turn goes on, and the
        // reason is in the log of the process.
        let text = match answer {
            Ok(text) => text,
            Err(e) => {
                self.passing = true;
                eprintln!("argus: graph tool {name} could not answer ({}): {e:#}", shape(args));
                format!(
                    "`{name}` could not answer this call: {e:#}. The arguments were understood; the graph could not be read for it. Ask again, use another graph tool, or read the files for this step.\n"
                )
            }
        };
        if warning.is_some() {
            self.passing = true;
        }
        Ok(warning.unwrap_or_default() + &text)
    }

    /// The answer to a call that did not say what it is about: what the tool
    /// needs, what the call carried, and one call that works. An answer, not
    /// an error: the next call is then the right one.
    fn usage(&mut self, tool: &str, needs: &str, what: &str, args: &Value, example: Value) -> String {
        self.passing = true;
        eprintln!(
            "argus: graph tool {tool} was called without `{needs}` ({})",
            shape(args)
        );
        format!(
            "`{tool}` needs `{needs}`: {what}. This call carried: {}. Nothing was looked up. Call it like: {example}\n",
            shape(args)
        )
    }

    /// The service a call names, as the graph spells it, and a line for the
    /// answer when the graph has no such service (the call is then answered
    /// for the whole graph: a model working in a sub-folder often gives the
    /// folder's name).
    fn service_arg(&self, args: &Value) -> (Option<String>, String) {
        let Some(given) = opt_text(args, "service") else {
            return (None, String::new());
        };
        let Ok(services) = self.store.nodes_by_label(NodeLabel::Service, 1000) else {
            return (Some(given.to_string()), String::new());
        };
        let names: Vec<&str> = services.iter().map(|n| n.name.as_str()).collect();
        if names.contains(&given) {
            return (Some(given.to_string()), String::new());
        }
        let last = |s: &str| s.trim_matches('/').rsplit('/').next().unwrap_or("").to_lowercase();
        let wanted = last(given);
        if let Some(n) = names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(given))
            .or_else(|| names.iter().find(|n| !wanted.is_empty() && last(n) == wanted))
        {
            return (Some(n.to_string()), String::new());
        }
        let shown: Vec<&str> = names.iter().take(12).copied().collect();
        (
            None,
            format!(
                "note: no service is called `{given}`{}; this is answered for the whole graph.\n",
                if shown.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (services: {}{})",
                        shown.join(", "),
                        if names.len() > shown.len() { ", ..." } else { "" }
                    )
                }
            ),
        )
    }

    fn search_code_context(&mut self, args: &Value) -> Result<String> {
        let question = strings(args, QUESTION).join(" ");
        if question.is_empty() {
            return Ok(self.usage(
                "search_code_context",
                "question",
                "the task or question in words, or names from the code",
                args,
                json!({ "question": "where are orders created" }),
            ));
        }
        let (service, mut note) = self.service_arg(args);
        let total = question.chars().count();
        let question: String = if total > MAX_QUESTION_CHARS {
            note.push_str(&format!(
                "note: the question has {total} characters; its first {MAX_QUESTION_CHARS} were searched.\n"
            ));
            question.chars().take(MAX_QUESTION_CHARS).collect()
        } else {
            question
        };
        let opts = PackOptions {
            budget: budget_arg(args, DEFAULT_TOOL_BUDGET),
            service,
            shown: self.session().map(|s| s.sent.clone()).unwrap_or_default(),
            header: Some(format!("# Context for: {}", argus_retrieve::headline(&question))),
            ..PackOptions::default()
        };
        let pack = evidence_pack(self.store.as_ref(), &question, &opts)?;
        // The source the pack showed whole is remembered, so a later request
        // for the same symbol gets a pointer; one already pointed to is
        // forgotten, so asking for it gets it whole.
        if let Some(s) = self.session() {
            s.sent.extend(pack.full_sources.iter().cloned());
            for id in &pack.pointed {
                s.sent.remove(id);
            }
        }
        Ok(note + &pack.text)
    }

    /// The nodes one name stands for: a symbol, endpoint, service or file, a
    /// file given by an absolute path or one from another checkout, a folder
    /// (the symbols of its files), and the same written the way a model
    /// often does (see [`clean_target`]). A name the graph does not have is
    /// answered with similar names instead of failing the call (`Err` holds
    /// that answer). With the nodes comes a line for the answer when they
    /// are not all of what was named, or more than it: a folder with more
    /// files than are read, a `file::name` whose file has no such symbol.
    fn lookup(&self, raw: &str) -> Result<std::result::Result<(Vec<NodeRec>, String), String>> {
        let whole = |nodes: Vec<NodeRec>| Ok(Ok((nodes, String::new())));
        let nodes = resolve_targets(self.store.as_ref(), raw)?;
        if !nodes.is_empty() {
            return whole(nodes);
        }
        let target = clean_target(raw);
        let text = target.text.as_str();
        if text.is_empty() {
            return Ok(Err(format!("`{raw}` names nothing.\n")));
        }
        if target.symbol.is_none() {
            for name in [text.to_string(), text.replace("::", ".")] {
                if name != raw {
                    let nodes = resolve_targets(self.store.as_ref(), &name)?;
                    if !nodes.is_empty() {
                        return whole(nodes);
                    }
                }
            }
        }
        // `Type.method`, `module.function`: the end of a qualified name.
        let dotted = text.replace("::", ".");
        if let Some((_, last)) = dotted.rsplit_once('.').filter(|(a, b)| !a.is_empty() && !b.is_empty()) {
            if target.symbol.is_none() && !dotted.contains('/') {
                let tail = format!(".{dotted}");
                let named: Vec<NodeRec> = resolve_targets(self.store.as_ref(), last)?
                    .into_iter()
                    .filter(|n| n.label == NodeLabel::Symbol && n.qualified_name.ends_with(&tail))
                    .collect();
                if !named.is_empty() {
                    return whole(named);
                }
            }
        }
        let mut several = None;
        match self.resolve_file(text) {
            Ok(rel) => {
                let nodes = resolve_targets(self.store.as_ref(), &rel)?;
                if nodes.is_empty() {
                    // A file that is not code Argus parses: say where it is named.
                    let name = Path::new(&rel)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| rel.clone());
                    let found = self.mentions(&name, 15);
                    return Ok(Err(format!(
                        "`{rel}` is not code Argus parses (configuration, a Dockerfile, data), so the graph has no dependency edges for it. {}\n{}",
                        if found.is_empty() {
                            format!("Nothing in the repository names `{name}`.")
                        } else {
                            format!("Where `{name}` is named ({} lines shown):", found.len())
                        },
                        found.iter().map(|l| format!("- {l}\n")).collect::<String>()
                    )));
                }
                // `path::name`, `path#name`: that symbol of the file, when it has it.
                if let Some(symbol) = &target.symbol {
                    let last = symbol.rsplit(['.', ':']).next().unwrap_or(symbol);
                    let named: Vec<NodeRec> = nodes.iter().filter(|n| n.name == last).cloned().collect();
                    if !named.is_empty() {
                        return whole(named);
                    }
                    return Ok(Ok((
                        nodes,
                        format!(
                            "note: `{rel}` has no symbol called `{symbol}`; this is answered for the whole file.\n"
                        ),
                    )));
                }
                return whole(nodes);
            }
            Err(e) => {
                let e = e.to_string();
                if e.contains(" matches ") {
                    several = Some(e);
                }
            }
        }
        if let Some(found) = self.folder_symbols(text) {
            return Ok(Ok(found));
        }
        // `Type#name`, `file::name` whose left part is no file: the symbols
        // of that name inside what the left part names. The left part is
        // never dropped without a word: every symbol of a common name
        // (`save`, `get`, `run`) is not what was asked about.
        if let Some(symbol) = &target.symbol {
            let nodes = resolve_targets(self.store.as_ref(), symbol)?;
            let owner = format!(".{}.", text.replace("::", "."));
            let file = format!("/{}", text.trim_start_matches('/'));
            let (inside, others): (Vec<NodeRec>, Vec<NodeRec>) = nodes.into_iter().partition(|n| {
                format!(".{}.", n.qualified_name).contains(&owner)
                    || n.file_path == text
                    || n.file_path.ends_with(&file)
            });
            if !inside.is_empty() {
                return whole(inside);
            }
            match others.as_slice() {
                [] => {}
                [one] => {
                    let note = format!(
                        "note: nothing in the graph is called `{text}`; `{symbol}` is taken as {} ({}:{}), the only thing of that name.\n",
                        label_of(one),
                        one.file_path,
                        one.start_line
                    );
                    return Ok(Ok((others, note)));
                }
                many => {
                    let shown: Vec<String> = many
                        .iter()
                        .take(12)
                        .map(|n| format!("- {}  ({}:{})\n", label_of(n), n.file_path, n.start_line))
                        .collect();
                    return Ok(Err(format!(
                        "Nothing in the graph of {} is called `{text}`, so `{raw}` names no one symbol. `{symbol}` alone names {} things{}; ask again with one of them:\n{}",
                        self.root.display(),
                        many.len(),
                        if many.len() > shown.len() {
                            format!(" (the first {} are listed)", shown.len())
                        } else {
                            String::new()
                        },
                        shown.concat()
                    )));
                }
            }
        }
        // A file name several files have: which they are, so the next call names one.
        if let Some(several) = several {
            return Ok(Err(format!("{several}\n")));
        }
        let similar = self.similar(text, 5);
        Ok(Err(format!(
            "Nothing in the graph of {} is called `{raw}`{}\n",
            self.root.display(),
            if similar.is_empty() {
                "; search_symbols finds a name from part of it.".to_string()
            } else {
                format!("; similar: {}", similar.join(", "))
            }
        )))
    }

    /// The symbols of the files under a folder of the repository (the first
    /// [`MAX_FOLDER_FILES`] files, with a line that says so when the folder
    /// has more), `None` when `text` is not such a folder.
    fn folder_symbols(&self, text: &str) -> Option<(Vec<NodeRec>, String)> {
        let path = Path::new(text);
        let normal = |p: &Path| !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
        let mut tried: Vec<PathBuf> = Vec::new();
        if path.is_absolute() {
            for root in [Some(self.root.clone()), self.root.canonicalize().ok()]
                .into_iter()
                .flatten()
            {
                if let Ok(rel) = path.strip_prefix(&root) {
                    tried.push(rel.to_path_buf());
                }
            }
        } else {
            tried.extend(self.cwd_rel().map(|c| c.join(path)));
            tried.push(path.to_path_buf());
        }
        let rel = tried.into_iter().find(|r| normal(r) && self.root.join(r).is_dir())?;
        let prefix = format!("{}/", rel.to_string_lossy().replace('\\', "/"));
        let mut files: Vec<String> = self
            .store
            .file_hashes()
            .ok()?
            .into_keys()
            .filter(|f| f.starts_with(&prefix))
            .collect();
        files.sort();
        let mut nodes = Vec::new();
        for file in files.iter().take(MAX_FOLDER_FILES) {
            nodes.extend(
                self.store
                    .symbols_in_file(file)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|n| n.kind != "module"),
            );
        }
        if nodes.is_empty() {
            return None;
        }
        let note = if files.len() > MAX_FOLDER_FILES {
            format!(
                "note: `{}` holds {} indexed files; only the first {MAX_FOLDER_FILES} (by path, up to {}) were taken, so this answer is NOT for the whole folder. Ask for a sub-folder or for single files to cover the rest.\n",
                prefix.trim_end_matches('/'),
                files.len(),
                files[MAX_FOLDER_FILES - 1]
            )
        } else {
            String::new()
        };
        Some((nodes, note))
    }

    /// The nodes several names stand for, with a line for each name that
    /// stands for nothing; `Err` (an answer) when none of them does. One name
    /// that stands for nothing is read as a list when it is one: names
    /// separated by commas or spaces.
    fn lookup_all(&self, targets: &[String]) -> Result<std::result::Result<(Vec<NodeRec>, String), String>> {
        let mut nodes: Vec<NodeRec> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut missing = String::new();
        let mut first_answer = None;
        let mut names: Vec<String> = targets.iter().take(MAX_TARGETS).cloned().collect();
        if let [one] = names.as_slice() {
            match self.lookup(one)? {
                Ok(found) => return Ok(Ok(found)),
                Err(answer) => {
                    let verb = one
                        .split_once(' ')
                        .is_some_and(|(v, _)| v.chars().all(|c| c.is_ascii_uppercase()));
                    let parts: Vec<String> = if one.contains(',') {
                        one.split(',').map(|p| p.trim().to_string()).collect()
                    } else if !verb && one.split_whitespace().all(|p| p.contains(['/', '.', '_'])) {
                        one.split_whitespace().map(str::to_string).collect()
                    } else {
                        Vec::new()
                    };
                    let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
                    if parts.len() < 2 || parts.len() > MAX_TARGETS {
                        return Ok(Err(answer));
                    }
                    first_answer = Some(answer);
                    names = parts;
                }
            }
        }
        for name in &names {
            match self.lookup(name)? {
                Ok((found, note)) => {
                    nodes.extend(found.into_iter().filter(|n| seen.insert(n.id.clone())));
                    missing.push_str(&note);
                }
                Err(answer) => missing.push_str(&answer),
            }
        }
        if nodes.is_empty() {
            return Ok(Err(first_answer.unwrap_or(missing)));
        }
        if targets.len() > MAX_TARGETS {
            missing.push_str(&format!(
                "{} names were given; the first {MAX_TARGETS} were looked up.\n",
                targets.len()
            ));
        }
        Ok(Ok((nodes, missing)))
    }

    fn trace_execution_flow(&mut self, args: &Value) -> Result<String> {
        let Some(symbol) = strings(args, SYMBOL).into_iter().next() else {
            return Ok(self.usage(
                "trace_execution_flow",
                "symbol",
                "a symbol name, a qualified name, or an endpoint like `POST /orders`",
                args,
                json!({ "symbol": "create_order", "direction": "upstream" }),
            ));
        };
        let symbol = symbol.as_str();
        let depth = num(args, &["max_depth", "depth"]).unwrap_or(4).clamp(1, 6) as u8;
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let (nodes, note) = match self.lookup(symbol)? {
            Ok(found) => found,
            Err(answer) => return Ok(answer),
        };
        let starts: Vec<&NodeRec> = nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.label,
                    NodeLabel::Symbol | NodeLabel::ApiEndpoint | NodeLabel::Queue | NodeLabel::DbTable
                )
            })
            .collect();
        if starts.len() > 1 {
            let names: Vec<String> = starts
                .iter()
                .take(12)
                .map(|n| format!("- {}  ({}:{})", label_of(n), n.file_path, n.start_line))
                .collect();
            return Ok(format!(
                "{note}`{symbol}` names {} things. Ask again with one qualified name:\n{}\n",
                starts.len(),
                names.join("\n")
            ));
        }
        let Some(start) = starts.first() else {
            // A service: no call path starts there.
            let what = match nodes.first().map(|n| n.label) {
                Some(NodeLabel::Service) => "service",
                Some(NodeLabel::File) => "file",
                Some(NodeLabel::Repository) => "repository",
                _ => "node",
            };
            return Ok(format!(
                "`{symbol}` is a {what} of the graph, not a symbol, endpoint, table or queue, so no call path starts or ends at it. find_dependencies shows what it uses and what uses it; get_architecture_context shows its endpoints and key symbols, which can be traced.\n"
            ));
        };
        let opts = WalkOptions {
            depth,
            ..WalkOptions::default()
        };
        let ways: &[bool] = match direction(args) {
            Some(true) => &[true],
            Some(false) => &[false],
            None => &[false, true],
        };
        let commit = self.commit();
        let mut out = note;
        // Nothing runs after a table: what leads to it is the only flow there is.
        let ways = if start.label == NodeLabel::DbTable {
            if ways.contains(&true) {
                out.push_str(&format!(
                    "note: `{}` is a table, where a flow ends; this is what leads to it.\n",
                    start.name
                ));
            }
            &[false]
        } else {
            ways
        };
        for downstream in ways {
            match trace(self.store.as_ref(), &start.id, *downstream, &opts)? {
                Some(found) => {
                    out.push_str(&render_trace(&found, &commit, budget / ways.len()));
                    let chain = opt_text(args, WHY).and_then(|w| render_trace_chain(&found, w, budget / 4));
                    out.push_str(&chain.unwrap_or_default());
                }
                None => {
                    return Ok(format!(
                        "`{symbol}` was in the graph a moment ago and is not any more (its file was just changed or removed); search_symbols finds its name now.\n"
                    ))
                }
            }
        }
        Ok(out)
    }

    fn analyze_change_impact(&mut self, args: &Value) -> Result<String> {
        let targets = strings(args, TARGET);
        let Some(target) = targets.first().cloned() else {
            return Ok(self.usage(
                "analyze_change_impact",
                "target",
                "the symbol or the file path that is about to change (a list of them works too)",
                args,
                json!({ "target": "orders_api/routes.py" }),
            ));
        };
        let (ids, note): (Vec<String>, String) = match self.lookup_all(&targets)? {
            Ok((nodes, note)) => (nodes.into_iter().map(|n| n.id).collect(), note),
            Err(answer) => return Ok(answer),
        };
        let found = impact(self.store.as_ref(), &ids, &WalkOptions::default())?;
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let mut text = render_impact(&found, &self.commit(), budget);
        let chain = opt_text(args, WHY).and_then(|w| render_impact_chain(&found, w, budget / 4));
        text.push_str(&chain.unwrap_or_default());
        // Nothing in the code depends on it (a configuration file, a Dockerfile,
        // a document): where its name appears is what a change can break.
        if found.affected.is_empty() {
            if let Ok(rel) = self.resolve_file(&clean_target(&target).text) {
                let name = Path::new(&rel)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| rel.clone());
                let lines: Vec<String> = self
                    .mentions(&name, 15)
                    .into_iter()
                    .filter(|l| !l.starts_with(&format!("{rel}:")))
                    .collect();
                if !lines.is_empty() {
                    text.push_str(&format!("\nWhere `{name}` is named ({} lines shown):\n", lines.len()));
                    for l in lines {
                        text.push_str(&format!("- {l}\n"));
                    }
                }
            }
        }
        let (front, rest) = front_notes(&note);
        Ok(front + &text + &rest)
    }

    fn find_dependencies(&mut self, args: &Value) -> Result<String> {
        let targets = strings(args, TARGET);
        let Some(target) = targets.first().cloned() else {
            return Ok(self.usage(
                "find_dependencies",
                "target",
                "a symbol, file path, service, endpoint, table or queue",
                args,
                json!({ "target": "create_order" }),
            ));
        };
        let (nodes, note) = match self.lookup_all(&targets)? {
            Ok(found) => found,
            Err(answer) => return Ok(answer),
        };
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let commit = self.commit();
        let shown = nodes.len().min(3);
        let mut out = String::new();
        for node in nodes.iter().take(shown) {
            if let Some(deps) = dependencies(self.store.as_ref(), &node.id)? {
                out.push_str(&render_deps(&deps, &commit, budget / shown));
            }
        }
        if nodes.len() > shown {
            out.push_str(&format!(
                "`{target}` names {} things; the first {shown} are shown.\n",
                nodes.len()
            ));
        }
        if out.is_empty() {
            out = format!(
                "`{target}` was in the graph a moment ago and is not any more (its file was just changed or removed); search_symbols finds its name now.\n"
            );
        }
        let (front, rest) = front_notes(&note);
        Ok(front + &out + &rest)
    }

    /// The folder the agent works in (`None`: unknown), for relative paths.
    pub fn set_cwd(&mut self, cwd: Option<PathBuf>) {
        self.cwd = cwd;
    }

    /// The agent's working folder relative to the root, when it is under it.
    fn cwd_rel(&self) -> Option<PathBuf> {
        let cwd = self.cwd.as_ref()?;
        [Some(self.root.clone()), self.root.canonicalize().ok()]
            .into_iter()
            .flatten()
            .find_map(|root| cwd.strip_prefix(&root).ok().map(Path::to_path_buf))
            .filter(|r| !r.as_os_str().is_empty())
    }

    /// The path, relative to the repository root, of a file the agent named:
    /// relative to the folder the agent works in, to the root, or written from
    /// another folder or checkout (an absolute path, `src/x.py` said from a
    /// sub-folder, a bare file name): then the files whose path ends with it,
    /// one under the agent's folder first. Never a path outside the root.
    fn resolve_file(&self, file: &str) -> Result<String> {
        let given = clean_target(file).text;
        let path = Path::new(&given);
        let normal = |p: &Path| !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
        let exists = |rel: &Path| normal(rel) && self.root.join(rel).is_file();
        let as_str = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let cwd_rel = self.cwd_rel();
        if path.is_absolute() {
            for root in [Some(self.root.clone()), self.root.canonicalize().ok()]
                .into_iter()
                .flatten()
            {
                if let Ok(rel) = path.strip_prefix(&root) {
                    if exists(rel) {
                        return Ok(as_str(rel));
                    }
                }
            }
        } else {
            if path.components().any(|c| !matches!(c, Component::Normal(_))) {
                bail!("`{file}` must be a path inside the repository");
            }
            if let Some(rel) = cwd_rel.as_ref().map(|c| c.join(path)).filter(|r| exists(r)) {
                return Ok(as_str(&rel));
            }
            if exists(path) {
                return Ok(as_str(path));
            }
        }
        // Written from another folder: the files whose path ends with it, the
        // longest tail that matches any (an absolute path from another
        // checkout loses its leading folders one by one).
        let parts: Vec<String> = path
            .components()
            .filter_map(|c| match c {
                Component::Normal(p) => Some(p.to_string_lossy().to_string()),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            bail!("`{file}` is not a file");
        }
        let starts = if path.is_absolute() { 0..parts.len() } else { 0..1 };
        // The list of files is kept for a while; a name that is not in a
        // list made before this call is looked for in a new one (the file
        // may have been created since).
        for again in [false, true] {
            if again && !self.listing_is_old() {
                break;
            }
            let all = self.all_files(again);
            for start in starts.clone() {
                let tail = parts[start..].join("/");
                let found: Vec<&String> = all
                    .iter()
                    .filter(|p| **p == tail || p.ends_with(&format!("/{tail}")))
                    .collect();
                if found.is_empty() {
                    continue;
                }
                if found.len() == 1 {
                    return Ok(found[0].clone());
                }
                if let Some(c) = &cwd_rel {
                    let under: Vec<&&String> = found.iter().filter(|p| Path::new(p.as_str()).starts_with(c)).collect();
                    if under.len() == 1 {
                        return Ok(under[0].to_string());
                    }
                }
                let list: Vec<&str> = found.iter().take(8).map(|p| p.as_str()).collect();
                bail!(
                    "`{file}` matches {} files: {}{}; give one of them",
                    found.len(),
                    list.join(", "),
                    if found.len() > 8 { ", ..." } else { "" }
                );
            }
        }
        bail!(
            "`{file}` is not a file in {} (no file there ends with it)",
            self.root.display()
        )
    }

    /// True when the kept list of files was made before this call started.
    fn listing_is_old(&self) -> bool {
        self.listing
            .borrow()
            .as_ref()
            .is_none_or(|(at, _)| *at < self.call_started)
    }

    /// Every file of the repository, relative to the root: the files of the
    /// graph, and the other files on disk (configuration, Dockerfiles), at
    /// most [`MAX_WALK`] entries, without `.git`, dependency and build
    /// folders. Read from disk at most every [`Server::listing_for`], or now
    /// with `again`: a call must not walk a large folder each time.
    fn all_files(&self, again: bool) -> Arc<Vec<String>> {
        if !again {
            if let Some((at, files)) = self.listing.borrow().as_ref() {
                if at.elapsed() < self.listing_for {
                    return files.clone();
                }
            }
        }
        let files = Arc::new(self.walk_files());
        *self.listing.borrow_mut() = Some((Instant::now(), files.clone()));
        files
    }

    fn walk_files(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .store
            .file_hashes()
            .map(|m| m.into_keys().collect())
            .unwrap_or_default();
        let mut seen: HashSet<String> = out.iter().cloned().collect();
        let mut stack = vec![self.root.clone()];
        let mut entries = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for e in read.flatten() {
                entries += 1;
                if entries > MAX_WALK {
                    return out;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let Ok(kind) = e.file_type() else { continue };
                if kind.is_dir() {
                    if !SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(e.path());
                    }
                } else if kind.is_file() {
                    if let Ok(rel) = e.path().strip_prefix(&self.root) {
                        let rel = rel.to_string_lossy().replace('\\', "/");
                        if seen.insert(rel.clone()) {
                            out.push(rel);
                        }
                    }
                }
            }
        }
        out
    }

    /// Lines of the repository's files that name `needle` (`path:line: text`),
    /// at most `limit`: small text files only, and for at most
    /// [`MENTIONS_TIME`], so a large repository gives the lines found by then.
    fn mentions(&self, needle: &str, limit: usize) -> Vec<String> {
        let started = Instant::now();
        let mut out = Vec::new();
        for rel in self.all_files(false).iter() {
            if started.elapsed() > MENTIONS_TIME {
                break;
            }
            let path = self.root.join(rel);
            if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(true) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if line.contains(needle) {
                    let mut l: String = line.trim().chars().take(140).collect();
                    if line.trim().chars().count() > 140 {
                        l.push('…');
                    }
                    out.push(format!("{rel}:{}: {l}", i + 1));
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// Lines `start..=end` of a file under the repository root.
    fn file_lines(&self, file: &str, start: usize, end: usize) -> Result<String> {
        let rel = self.resolve_file(file)?;
        let text = std::fs::read_to_string(self.root.join(&rel)).with_context(|| format!("cannot read {file}"))?;
        Ok(text
            .lines()
            .skip(start.saturating_sub(1))
            .take(end.saturating_sub(start) + 1)
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// Up to `limit` qualified names close to `name` (its last segment as a
    /// prefix, then a search), for an answer that found nothing.
    fn similar(&self, name: &str, limit: usize) -> Vec<String> {
        let last = name.rsplit(['.', ':', '/']).next().unwrap_or(name).trim();
        if last.len() < 2 {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        let hits = self
            .store
            .find_prefix(last, limit)
            .unwrap_or_default()
            .into_iter()
            .chain(self.store.search(last, limit).unwrap_or_default());
        for h in hits {
            let q = if h.qualified_name.is_empty() {
                h.name
            } else {
                h.qualified_name
            };
            if !out.contains(&q) {
                out.push(q);
            }
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    fn get_file_outline(&mut self, args: &Value) -> Result<String> {
        let Some(file) = strings(args, FILE).into_iter().next() else {
            return Ok(self.usage(
                "get_file_outline",
                "file",
                "the path of one file",
                args,
                json!({ "file": "orders_api/routes.py" }),
            ));
        };
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let rel = match self.resolve_file(&file) {
            Ok(rel) => rel,
            Err(e) => return Ok(format!("{e}\n")),
        };
        let lines = std::fs::read_to_string(self.root.join(&rel))
            .map(|t| t.lines().count())
            .unwrap_or(0);
        let mut symbols: Vec<NodeRec> = self
            .store
            .symbols_in_file(&rel)?
            .into_iter()
            .filter(|n| n.kind != "module")
            .collect();
        symbols.sort_by_key(|n| (n.start_line, n.end_line));
        if symbols.is_empty() {
            return Ok(format!(
                "{rel}: {lines} lines, no symbols in the graph (not a language Argus parses, or not indexed yet); read it with get_relevant_source and a line range.\n"
            ));
        }
        let mut text = format!("{rel}: {lines} lines, {} symbols\n", symbols.len());
        for n in &symbols {
            let mut sig: String = n.signature.lines().next().unwrap_or("").trim().to_string();
            if sig.chars().count() > 110 {
                sig = sig.chars().take(110).collect::<String>() + "…";
            }
            text.push_str(&format!(
                "{}-{}  {} {}{}\n",
                n.start_line,
                n.end_line,
                n.kind,
                label_of(n),
                if sig.is_empty() {
                    String::new()
                } else {
                    format!("  {sig}")
                }
            ));
        }
        let (mut cut, _) = truncate_lines(&text, budget.saturating_sub(20));
        if !cut.ends_with('\n') {
            cut.push('\n');
        }
        cut.push_str(&commit_line(&self.commit()));
        Ok(cut)
    }

    fn search_symbols(&mut self, args: &Value) -> Result<String> {
        let query = strings(args, QUERY).join(" ");
        if query.is_empty() {
            return Ok(self.usage(
                "search_symbols",
                "query",
                "a name or a part of one",
                args,
                json!({ "query": "create_order" }),
            ));
        }
        let query = clean_target(&query).text;
        let query = query.as_str();
        let limit = num(args, &["limit", "max_results", "top_k"]).unwrap_or(20).clamp(1, 50) as usize;
        let mut seen = HashSet::new();
        let mut rows: Vec<String> = Vec::new();
        let hits = self
            .store
            .find(query)?
            .into_iter()
            .chain(self.store.find_prefix(query, limit)?)
            .chain(self.store.search(query, limit)?);
        for h in hits {
            if rows.len() >= limit || !seen.insert(h.id.clone()) {
                continue;
            }
            let name = if h.qualified_name.is_empty() {
                &h.name
            } else {
                &h.qualified_name
            };
            rows.push(format!(
                "{} {}  {}:{}-{}{}",
                h.kind,
                name,
                h.file_path,
                h.start_line,
                h.end_line,
                if h.is_test { "  [test]" } else { "" }
            ));
        }
        if rows.is_empty() {
            return Ok(format!(
                "No symbol matches `{query}`. Try a shorter part of the name, or search_code_context with a description.\n"
            ));
        }
        Ok(rows.join("\n") + "\n")
    }

    fn get_relevant_source(&mut self, args: &Value) -> Result<String> {
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let commit = self.commit();
        let mut out = String::new();
        let mut left = budget.saturating_sub(count(&commit_line(&commit)));

        let num = |keys: &[&str]| num(args, keys);
        let file = ["file", "path", "file_path", "filename"]
            .iter()
            .find_map(|k| opt_text(args, k));
        // `lines: "10-20"`, or the range written after the path (`a.py:10-20`).
        let range = ["lines", "range", "line_range"]
            .iter()
            .find_map(|k| opt_text(args, k))
            .and_then(|r| clean_target(&format!("x:{r}")).lines)
            .or_else(|| file.and_then(|f| clean_target(f).lines));
        if let Some(file) = file {
            match self.resolve_file(file) {
                Ok(rel) => {
                    let total = std::fs::read_to_string(self.root.join(&rel))
                        .map(|t| t.lines().count())
                        .unwrap_or(0);
                    let start = num(&["start_line", "start", "line"])
                        .or(range.map(|r| r.0 as u64))
                        .unwrap_or(1)
                        .max(1) as usize;
                    let end = num(&["end_line", "end"])
                        .or(range.filter(|r| r.1 > r.0).map(|r| r.1 as u64))
                        .map(|e| e as usize)
                        .filter(|e| *e >= start)
                        .unwrap_or(start + 80)
                        .min(total.max(1));
                    if start > total {
                        out.push_str(&format!("{rel} has {total} lines; line {start} is past its end.\n"));
                    } else {
                        let (code, used) = truncate_lines(&self.file_lines(&rel, start, end)?, left.saturating_sub(12));
                        out.push_str(&format!("{rel}:{start}-{end}\n```\n{code}\n```\n"));
                        left = left.saturating_sub(used + 12);
                    }
                }
                Err(e) => out.push_str(&format!("{e}\n")),
            }
        }

        // A list, or one name (or several separated by commas).
        let names: Vec<String> = match ["symbols", "symbol", "names", "name"].iter().find_map(|k| args.get(*k)) {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .collect(),
            Some(Value::String(s)) => s.split(',').map(|n| n.trim().to_string()).collect(),
            _ => Vec::new(),
        };
        let names: Vec<String> = names.into_iter().filter(|n| !n.is_empty()).collect();
        if names.is_empty() && file.is_none() {
            return Ok(self.usage(
                "get_relevant_source",
                "symbols",
                "a list of symbol names, or `file` with `start_line` and `end_line`",
                args,
                json!({ "file": "orders_api/routes.py", "start_line": 1, "end_line": 60 }),
            ));
        }
        for name in names {
            let name = name.as_str();
            // As the other tools read a name: `Cart.total` is the end of a qualified name.
            let (found, note) = match self.lookup(name) {
                Ok(Ok(found)) => found,
                _ => Default::default(),
            };
            out.push_str(&note);
            if found.is_empty() {
                // One unknown name never fails the others.
                let similar = self.similar(name, 5);
                out.push_str(&format!(
                    "`{name}`: no symbol of that name in the graph{}\n",
                    if similar.is_empty() {
                        "; use search_symbols with part of the name.".to_string()
                    } else {
                        format!("; similar: {}", similar.join(", "))
                    }
                ));
                continue;
            }
            let nodes: Vec<NodeRec> = found.into_iter().filter(|n| n.label == NodeLabel::Symbol).collect();
            if nodes.is_empty() {
                out.push_str(&format!(
                    "`{name}` is not a symbol; give a file and line range instead.\n"
                ));
            }
            for n in nodes.iter().take(4) {
                let header = format!(
                    "{}:{}-{}  {} {}",
                    n.file_path, n.start_line, n.end_line, n.kind, n.qualified_name
                );
                // The stored body is capped; a longer symbol is read from the file.
                let stored = self.store.symbol_body(&n.id).ok().flatten().unwrap_or_default();
                let lines = (n.end_line - n.start_line + 1).max(1) as usize;
                let body = if stored.lines().count() >= lines {
                    stored
                } else {
                    self.file_lines(&n.file_path, n.start_line as usize, n.end_line as usize)
                        .unwrap_or(stored)
                };
                let hash = content_hash(body.trim_end().as_bytes());
                // Pointed to once; asked again, it is sent whole.
                if let Some(s) = self.session().filter(|s| s.sent.get(&n.id) == Some(&hash)) {
                    s.sent.remove(&n.id);
                    out.push_str(&format!(
                        "{header}  (source returned earlier in this session, unchanged; ask again if it is no longer in your context)\n"
                    ));
                    continue;
                }
                let (code, used) = truncate_lines(body.trim_end(), left.saturating_sub(count(&header) + 12));
                if code.lines().count() <= 1 && body.lines().count() > 1 {
                    out.push_str(&format!("{header}  (does not fit the budget; ask with a larger one)\n"));
                    continue;
                }
                left = left.saturating_sub(used + count(&header) + 12);
                // Only a complete body counts as shown.
                if code == body.trim_end() {
                    if let Some(s) = self.session() {
                        s.sent.insert(n.id.clone(), hash);
                    }
                }
                out.push_str(&format!("{header}\n```\n{code}\n```\n"));
            }
            if nodes.len() > 4 {
                out.push_str(&format!(
                    "`{name}` names {} symbols; the first 4 are shown.\n",
                    nodes.len()
                ));
            }
        }
        out.push_str(&commit_line(&commit));
        Ok(out)
    }

    fn get_architecture_context(&mut self, args: &Value) -> Result<String> {
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let (service, note) = self.service_arg(args);
        let service = service.as_deref();
        let (mut text, used) = truncate_lines(&architecture(self.store.as_ref(), service)?, budget);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        // Room left: add the symbols most of the code depends on.
        if budget.saturating_sub(used) > 200 {
            if let Ok(map) = repo_map(self.store.as_ref(), service, budget - used) {
                text.push('\n');
                text.push_str(&map);
            }
        }
        Ok(note + &text)
    }

    fn recall_memory(&mut self, args: &Value) -> Result<String> {
        let query = strings(args, QUERY).join(" ");
        if query.is_empty() {
            return Ok(self.usage(
                "recall_memory",
                "query",
                "what to remember about, in words",
                args,
                json!({ "query": "token expiry" }),
            ));
        }
        let query = query.as_str();
        let budget = budget_arg(args, 800);
        let found = recall(
            self.store.as_ref(),
            query,
            &RecallOptions {
                budget,
                now: unix_now(),
                // An explicit question gets the newest facts when nothing matches.
                admit_recent_only: true,
                ..RecallOptions::default()
            },
            None,
        )?;
        let mut out = found.text;
        let mut left = budget.saturating_sub(found.tokens);
        for hit in search_pages(self.store.as_ref(), query, 2)? {
            let line = format!("page {}: {}\n", hit.slug, hit.snippet.replace('\n', " "));
            let cost = count(&line);
            if cost <= left {
                left -= cost;
                out.push_str(&line);
            }
        }
        if out.is_empty() {
            out.push_str("No stored fact or page matches.\n");
        } else if found.omitted > 0 {
            out.push_str(&format!(
                "{} more fact(s) not shown; ask with a budget of about {}.\n",
                found.omitted,
                budget * 2
            ));
        }
        Ok(out)
    }

    /// Bring the pages up to date with the facts.
    fn write_pages(&self, now: i64) -> Result<()> {
        refresh_pages(self.store.as_ref(), now)?;
        if let Some(dir) = &self.pages_dir {
            argus_memory::export_pages(self.store.as_ref(), dir)?;
        }
        Ok(())
    }

    /// Take over what another checkout of the project learned.
    pub fn learn(&self, facts: &[argus_core::MemoryRec]) -> Result<()> {
        let now = unix_now();
        if argus_memory::learn(self.store.as_ref(), facts, now)? > 0 {
            self.write_pages(now)?;
        }
        Ok(())
    }

    fn retain_memory(&mut self, args: &Value) -> Result<String> {
        // Only an argument that says it is the fact is stored: a question
        // meant for recall_memory, or a bare string, must not become one.
        let fact = named(args, FACT).join(" ");
        if fact.is_empty() {
            return Ok(self.usage(
                "retain_memory",
                "text",
                "one statement to keep, under that name; nothing was stored",
                args,
                json!({ "text": "Tokens expire after 15 minutes.", "kind": "decision" }),
            ));
        }
        let mut tags: Vec<String> = args
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        tags.extend(worktree_branch(&self.root).map(|branch| format!("{BRANCH_TAG}{branch}")));
        let input = RetainInput {
            text: fact,
            kind: opt_text(args, "kind").unwrap_or_default().to_string(),
            key: opt_text(args, "key").unwrap_or_default().to_string(),
            tags,
            // Not in the tool's schema: Argus' own Reviewer names itself here.
            source: opt_text(args, "source").unwrap_or("mcp").to_string(),
            valid_at: None,
        };
        let now = unix_now();
        let kept = retain(self.store.as_ref(), &input, now)?;
        self.write_pages(now)?;
        let what = match &kept.outcome {
            Outcome::Stored => "stored".to_string(),
            Outcome::Repeated => "already known; confirmation counted".to_string(),
            Outcome::Superseded(old) => format!("stored; it replaces {} older fact(s) with the same key", old.len()),
        };
        Ok(format!(
            "{what}; linked to {} code entit{}.\n",
            kept.links.len(),
            if kept.links.len() == 1 { "y" } else { "ies" }
        ))
    }

    // ---- transport -------------------------------------------------------

    /// Answer one JSON-RPC message. `None` for a notification.
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        reply(message, &mut |name, args| self.call(name, args))
    }

    /// Serve until the input ends. One JSON message per line in, one per line out.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let answer = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.handle(&message),
                Err(e) => Some(
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("invalid JSON: {e}") } }),
                ),
            };
            if let Some(answer) = answer {
                // serde_json never writes a raw newline inside a value.
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}
