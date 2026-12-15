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

use anyhow::{anyhow, bail, Context, Result};
use lge_core::{content_hash, NodeLabel, NodeRec};
use lge_memory::{recall, refresh_pages, retain, search_pages, Outcome, RecallOptions, RetainInput};
use lge_retrieve::budget::{count, truncate_lines, DEFAULT_TOOL_BUDGET};
use lge_retrieve::{
    architecture, commit_line, dependencies, evidence_pack, impact, refresh_if_stale, render_deps, render_impact,
    render_trace, repo_map, resolve_targets, trace, unix_now, Freshness, IndexOptions, PackOptions, WalkOptions,
};
use lge_store::GraphStore;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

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
/// MCP sessions remembered at once; the oldest is forgotten first.
const MAX_SESSIONS: usize = 64;
/// Answers remembered per session for [`Server::dedup`].
const MAX_ANSWERS: usize = 256;
/// The session of the stdio transport: one client per process.
pub const STDIO_SESSION: &str = "stdio";

/// What one MCP session (one client connection) has received.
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

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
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
                json!({ "question": { "type": "string" }, "service": { "type": "string", "description": "Restrict to one service" }, "budget": budget }),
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
            input_schema: schema(json!({ "target": { "type": "string" }, "budget": budget }), &["target"]),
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
                json!({ "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 50 } }),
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
                "serverInfo": { "name": "lge", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => reply(json!({})),
        "tools/list" => {
            let list: Vec<Value> = tools()
                .into_iter()
                .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema }))
                .collect();
            reply(json!({ "tools": list }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (text, is_error) = match call(&name, &args) {
                Ok(text) => (text, false),
                Err(e) => (format!("error: {e}\n"), true),
            };
            reply(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
        }
        "resources/list" => reply(json!({ "resources": [] })),
        "prompts/list" => reply(json!({ "prompts": [] })),
        // A notification gets no answer, whatever it is.
        _ if id.is_none() => None,
        "" => fail(-32600, "not a JSON-RPC request".to_string()),
        other => fail(-32601, format!("method `{other}` is not supported")),
    }
}

pub struct Server {
    store: Box<dyn GraphStore>,
    root: PathBuf,
    index: IndexOptions,
    fresh: Freshness,
    /// What each MCP session received, by session id. A call without a
    /// session (an HTTP client that sent no `Mcp-Session-Id`) is answered
    /// in full, with nothing remembered: one client is never told that it
    /// already has what another one received.
    sessions: HashMap<String, McpSession>,
    session_order: VecDeque<String>,
    /// The session of the call being answered.
    current: Option<String>,
    /// The folder the agent works in, when the caller knows it: a relative
    /// path the agent gives is read from there first.
    cwd: Option<PathBuf>,
    /// Where pages are mirrored as markdown; `None` keeps them in the database only.
    pub pages_dir: Option<PathBuf>,
    /// Re-index a changed tree before answering. Off for a read-only snapshot.
    pub keep_fresh: bool,
    /// A tree that was checked this recently is not checked again.
    pub fresh_for: Duration,
}

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("`{name}` is required"))
}

fn opt_text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn budget_arg(args: &Value, default: usize) -> usize {
    args.get("budget")
        .and_then(Value::as_u64)
        .map(|b| b as usize)
        .unwrap_or(default)
        .clamp(100, MAX_BUDGET)
}

fn label_of(n: &NodeRec) -> &str {
    if n.qualified_name.is_empty() {
        &n.name
    } else {
        &n.qualified_name
    }
}

impl Server {
    pub fn new(store: Box<dyn GraphStore>, root: &Path, index: IndexOptions) -> Server {
        Server {
            store,
            root: root.to_path_buf(),
            index,
            fresh: Freshness::default(),
            sessions: HashMap::new(),
            session_order: VecDeque::new(),
            current: None,
            cwd: None,
            pages_dir: None,
            keep_fresh: true,
            fresh_for: FRESH_FOR,
        }
    }

    /// The store this server answers from.
    pub fn store(&self) -> &dyn GraphStore {
        self.store.as_ref()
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

    /// Bring the index up to date. A failure does not block the answer; it is
    /// reported in front of it, because the answer may then be stale.
    pub fn freshen(&mut self) -> Option<String> {
        if !self.keep_fresh {
            return None;
        }
        match refresh_if_stale(
            self.store.as_ref(),
            &self.root,
            &self.index,
            &mut self.fresh,
            self.fresh_for,
        ) {
            Ok(_) => {
                // New commits and merged pull requests since the last call.
                let _ = lge_memory::ingest_repo_history(self.store.as_ref(), &self.root, unix_now());
                None
            }
            Err(e) => Some(format!("warning: index not refreshed, answer may be stale: {e}\n")),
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

    /// Run one tool for the stdio client and return its text.
    pub fn call(&mut self, name: &str, args: &Value) -> Result<String> {
        self.call_in(Some(STDIO_SESSION), name, args)
    }

    /// Run one tool for an MCP session (`None`: a client without one) and
    /// return its text.
    pub fn call_in(&mut self, session: Option<&str>, name: &str, args: &Value) -> Result<String> {
        self.current = session.map(str::to_string);
        let text = self.run(name, args)?;
        Ok(self.dedup(name, args, text))
    }

    /// The same call with the same answer as earlier in the session gets a
    /// one-line pointer to that call instead (after Gortex's conditional
    /// fetch). Asked again, the answer is sent whole: the client evidently
    /// no longer has it.
    fn dedup(&mut self, name: &str, args: &Value, text: String) -> String {
        if name == "retain_memory" || text.starts_with("error") {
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
        // Recall needs the latest commits too; storing a fact needs nothing fresh.
        let warning = if name == "retain_memory" { None } else { self.freshen() };
        let text = match name {
            "search_code_context" => self.search_code_context(args)?,
            "trace_execution_flow" => self.trace_execution_flow(args)?,
            "analyze_change_impact" => self.analyze_change_impact(args)?,
            "find_dependencies" => self.find_dependencies(args)?,
            "get_relevant_source" => self.get_relevant_source(args)?,
            "get_file_outline" => self.get_file_outline(args)?,
            "search_symbols" => self.search_symbols(args)?,
            "get_architecture_context" => self.get_architecture_context(args)?,
            "recall_memory" => self.recall_memory(args)?,
            "retain_memory" => self.retain_memory(args)?,
            other => bail!("unknown tool `{other}`"),
        };
        Ok(warning.unwrap_or_default() + &text)
    }

    fn search_code_context(&mut self, args: &Value) -> Result<String> {
        let question = text_arg(args, "question")?;
        let opts = PackOptions {
            budget: budget_arg(args, DEFAULT_TOOL_BUDGET),
            service: opt_text(args, "service").map(str::to_string),
            shown: self.session().map(|s| s.sent.clone()).unwrap_or_default(),
            ..PackOptions::default()
        };
        let pack = evidence_pack(self.store.as_ref(), question, &opts)?;
        // The source the pack showed whole is remembered, so a later request
        // for the same symbol gets a pointer; one already pointed to is
        // forgotten, so asking for it gets it whole.
        if let Some(s) = self.session() {
            s.sent.extend(pack.full_sources.iter().cloned());
            for id in &pack.pointed {
                s.sent.remove(id);
            }
        }
        Ok(pack.text)
    }

    /// The nodes a tool argument names, or a short error that says how to be specific.
    /// The nodes a tool argument names: a symbol, endpoint, service or file,
    /// a file given by an absolute path or one from another checkout too. A
    /// name the graph does not have is answered with similar names instead of
    /// failing the call (`Err` holds that answer).
    fn lookup(&self, text: &str) -> Result<std::result::Result<Vec<NodeRec>, String>> {
        let mut nodes = resolve_targets(self.store.as_ref(), text)?;
        if nodes.is_empty() {
            if let Ok(rel) = self.resolve_file(text) {
                nodes = resolve_targets(self.store.as_ref(), &rel)?;
                if nodes.is_empty() {
                    // A file that is not code lge parses: say where it is named.
                    let name = Path::new(&rel)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| rel.clone());
                    let found = self.mentions(&name, 15);
                    return Ok(Err(format!(
                        "`{rel}` is not code lge parses (configuration, a Dockerfile, data), so the graph has no dependency edges for it. {}\n{}",
                        if found.is_empty() {
                            format!("Nothing in the repository names `{name}`.")
                        } else {
                            format!("Where `{name}` is named ({} lines shown):", found.len())
                        },
                        found.iter().map(|l| format!("- {l}\n")).collect::<String>()
                    )));
                }
            }
        }
        if !nodes.is_empty() {
            return Ok(Ok(nodes));
        }
        let similar = self.similar(text, 5);
        Ok(Err(format!(
            "Nothing in the graph of {} is called `{text}`{}\n",
            self.root.display(),
            if similar.is_empty() {
                "; search_symbols finds a name from part of it.".to_string()
            } else {
                format!("; similar: {}", similar.join(", "))
            }
        )))
    }

    fn trace_execution_flow(&mut self, args: &Value) -> Result<String> {
        let symbol = text_arg(args, "symbol")?;
        let downstream = opt_text(args, "direction") != Some("upstream");
        let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(4).clamp(1, 6) as u8;
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let nodes = match self.lookup(symbol)? {
            Ok(nodes) => nodes,
            Err(answer) => return Ok(answer),
        };
        let starts: Vec<&NodeRec> = nodes
            .iter()
            .filter(|n| matches!(n.label, NodeLabel::Symbol | NodeLabel::ApiEndpoint | NodeLabel::Queue))
            .collect();
        if starts.len() > 1 {
            let names: Vec<String> = starts
                .iter()
                .take(12)
                .map(|n| format!("- {}  ({}:{})", label_of(n), n.file_path, n.start_line))
                .collect();
            return Ok(format!(
                "`{symbol}` names {} things. Ask again with one qualified name:\n{}\n",
                starts.len(),
                names.join("\n")
            ));
        }
        let Some(start) = starts.first() else {
            bail!("`{symbol}` is not a symbol, endpoint or queue")
        };
        let opts = WalkOptions {
            depth,
            ..WalkOptions::default()
        };
        let found = trace(self.store.as_ref(), &start.id, downstream, &opts)?
            .ok_or_else(|| anyhow!("`{symbol}` is no longer in the graph"))?;
        Ok(render_trace(&found, &self.commit(), budget))
    }

    fn analyze_change_impact(&mut self, args: &Value) -> Result<String> {
        let target = text_arg(args, "target")?;
        let ids: Vec<String> = match self.lookup(target)? {
            Ok(nodes) => nodes.into_iter().map(|n| n.id).collect(),
            Err(answer) => return Ok(answer),
        };
        let found = impact(self.store.as_ref(), &ids, &WalkOptions::default())?;
        let mut text = render_impact(&found, &self.commit(), budget_arg(args, DEFAULT_TOOL_BUDGET));
        // Nothing in the code depends on it (a configuration file, a Dockerfile,
        // a document): where its name appears is what a change can break.
        if found.affected.is_empty() {
            if let Ok(rel) = self.resolve_file(target) {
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
        Ok(text)
    }

    fn find_dependencies(&mut self, args: &Value) -> Result<String> {
        let target = text_arg(args, "target")?;
        let nodes = match self.lookup(target)? {
            Ok(nodes) => nodes,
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
        Ok(out)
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
        let given = file.trim().trim_start_matches("./");
        let path = Path::new(given);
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
        let mut files: Option<Vec<String>> = None;
        for start in starts {
            let tail = parts[start..].join("/");
            let all = files.get_or_insert_with(|| self.all_files());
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
        bail!(
            "`{file}` is not a file in {} (no file there ends with it)",
            self.root.display()
        )
    }

    /// Every file of the repository, relative to the root: the files of the
    /// graph, and the other files on disk (configuration, Dockerfiles), at
    /// most [`MAX_WALK`] entries, without `.git`, dependency and build folders.
    fn all_files(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .store
            .file_hashes()
            .map(|m| m.into_keys().collect())
            .unwrap_or_default();
        let mut seen: std::collections::HashSet<String> = out.iter().cloned().collect();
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
    /// at most `limit`: small text files only.
    fn mentions(&self, needle: &str, limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        for rel in self.all_files() {
            let path = self.root.join(&rel);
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
        let file = ["file", "path", "file_path"]
            .iter()
            .find_map(|k| opt_text(args, k))
            .ok_or_else(|| anyhow!("`file` is required"))?;
        let budget = budget_arg(args, DEFAULT_TOOL_BUDGET);
        let rel = match self.resolve_file(file) {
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
                "{rel}: {lines} lines, no symbols in the graph (not a language lge parses, or not indexed yet); read it with get_relevant_source and a line range.\n"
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
        let query = text_arg(args, "query")?;
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 50) as usize;
        let mut seen = std::collections::HashSet::new();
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

        let num = |keys: &[&str]| {
            keys.iter().find_map(|k| match args.get(*k) {
                Some(Value::Number(n)) => n.as_u64(),
                Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
                _ => None,
            })
        };
        let file = ["file", "path", "file_path"].iter().find_map(|k| opt_text(args, k));
        if let Some(file) = file {
            match self.resolve_file(file) {
                Ok(rel) => {
                    let total = std::fs::read_to_string(self.root.join(&rel))
                        .map(|t| t.lines().count())
                        .unwrap_or(0);
                    let start = num(&["start_line", "start", "line"]).unwrap_or(1).max(1) as usize;
                    let end = num(&["end_line", "end"])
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
            bail!("give `symbols` (a list of names), or `file` with `start_line` and `end_line`");
        }
        for name in names {
            let name = name.as_str();
            let found = resolve_targets(self.store.as_ref(), name).unwrap_or_default();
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
                let stored = self.store.symbol_body(&n.id)?.unwrap_or_default();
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
        let service = opt_text(args, "service");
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
        Ok(text)
    }

    fn recall_memory(&mut self, args: &Value) -> Result<String> {
        let query = text_arg(args, "query")?;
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

    fn retain_memory(&mut self, args: &Value) -> Result<String> {
        let input = RetainInput {
            text: text_arg(args, "text")?.to_string(),
            kind: opt_text(args, "kind").unwrap_or_default().to_string(),
            key: opt_text(args, "key").unwrap_or_default().to_string(),
            tags: args
                .get("tags")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
            source: "mcp".to_string(),
            valid_at: None,
        };
        let now = unix_now();
        let kept = retain(self.store.as_ref(), &input, now)?;
        refresh_pages(self.store.as_ref(), now)?;
        if let Some(dir) = &self.pages_dir {
            lge_memory::export_pages(self.store.as_ref(), dir)?;
        }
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
