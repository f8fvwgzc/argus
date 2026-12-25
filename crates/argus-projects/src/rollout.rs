//! Codex rollout files (`sessions/…/rollout-*.jsonl[.zst]`), read line by line
//! and resumably: a `.jsonl` file that grew is read from the byte after the
//! last complete line seen, a `.zst` file is read whole (Codex compresses only
//! files it no longer writes).
//!
//! Two readers consume the lines: [`Summary`] (one row of a session list) and
//! [`Trace`] (the timeline of one session). Neither keeps more text than it
//! shows, and nothing here is logged.

use crate::util::{cut, cut_middle, first_line, iso_ms, one_line, tail};
use anyhow::{Context, Result};
use argus_core::command_line::Own;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

/// Characters of a trace event's `detail`.
pub(crate) const DETAIL_CHARS: usize = 4000;
/// Characters of a trace event's `title`.
const TITLE_CHARS: usize = 200;
/// Characters of a session title taken from its first request.
pub(crate) const SESSION_TITLE_CHARS: usize = 80;

/// What a rollout line reader is told.
pub(crate) trait Lines {
    /// False for envelope types the reader never looks at: such lines are not
    /// parsed, only their time is passed to [`Lines::seen`].
    fn wants(&self, _kind: &str) -> bool {
        true
    }
    fn line(&mut self, v: &Value);
    fn seen(&mut self, _at_ms: Option<i64>) {}
}

/// The `"timestamp"` and `"type"` of a line's envelope, read from its first
/// bytes without parsing it. Codex writes `{"timestamp":…,"ordinal":…,"type":…,"payload":…}`;
/// anything else gives `None` and the line is parsed in full.
fn envelope_head(line: &[u8]) -> (Option<&str>, Option<&str>) {
    let head = &line[..line.len().min(200)];
    let Ok(head) = std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()])) else {
        return (None, None);
    };
    let value_after = |key: &str| -> Option<&str> {
        let at = head.find(key)?;
        let payload = head.find("\"payload\"").unwrap_or(usize::MAX);
        if at > payload {
            return None;
        }
        let rest = &head[at + key.len()..];
        rest.split_once('"').map(|(v, _)| v)
    };
    (value_after("\"timestamp\":\""), value_after("\"type\":\""))
}

/// Feed the complete lines of `path` after byte `offset` to `reader`; returns
/// the offset after the last complete line. A `.zst` file is always read whole
/// (call it with a fresh reader); its returned offset is its size.
pub(crate) fn feed(path: &Path, offset: u64, reader: &mut impl Lines) -> Result<u64> {
    if path.extension().is_some_and(|e| e == "zst") {
        argus_usage::for_each_line(path, |v| reader.line(v))?;
        return Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    let mut file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    file.seek(SeekFrom::Start(offset))?;
    let mut input = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::new();
    let mut at = offset;
    loop {
        buf.clear();
        let n = input.read_until(b'\n', &mut buf)?;
        if n == 0 || buf.last() != Some(&b'\n') {
            // End of file, or a line Codex is still writing: read it next time.
            return Ok(at);
        }
        at += n as u64;
        let line = buf.trim_ascii();
        let line = line.strip_prefix("\u{feff}".as_bytes()).unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (ts, kind) = envelope_head(line);
        if let Some(kind) = kind {
            if !reader.wants(kind) {
                reader.seen(ts.and_then(iso_ms));
                continue;
            }
        }
        if let Ok(v) = serde_json::from_slice::<Value>(line) {
            reader.line(&v);
        }
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn opt_s(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn int(v: &Value, key: &str) -> Option<i64> {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
}

/// Token counts as Codex reports them (cached is part of input, reasoning part of output).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tokens {
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub reasoning: i64,
}

impl Tokens {
    pub(crate) fn of(usage: &Value) -> Option<Tokens> {
        if !usage.is_object() {
            return None;
        }
        Some(Tokens {
            input: int(usage, "input_tokens").unwrap_or(0).max(0),
            cached: int(usage, "cached_input_tokens").unwrap_or(0).max(0),
            output: int(usage, "output_tokens").unwrap_or(0).max(0),
            reasoning: int(usage, "reasoning_output_tokens").unwrap_or(0).max(0),
        })
    }

    pub(crate) fn total(&self) -> i64 {
        self.input.saturating_add(self.output)
    }

    fn and(self, other: Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_add(other.input),
            cached: self.cached.saturating_add(other.cached),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
        }
    }

    pub(crate) fn json(&self) -> Value {
        json!({ "input": self.input, "cached": self.cached, "output": self.output, "reasoning": self.reasoning, "total": self.total() })
    }
}

/// How a session's last turn ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum End {
    #[default]
    None,
    Done,
    Failed,
    Interrupted,
}

/// A `git commit` in a shell command (`git commit`, `git -C x commit`, after `&&`).
fn git_commit_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[\s;&|(])git(?:\s+-[cC]\s+\S+|\s+--?[A-Za-z][\w-]*(?:=\S+)?)*\s+commit\b")
            .expect("valid regex")
    })
}

/// The short sha `git commit` prints: `[main 1a2b3c4] subject`.
fn commit_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\[[^\]\n]*?\b([0-9a-f]{7,40})\] ").expect("valid regex"))
}

/// A command's text: `["/bin/zsh", "-lc", "cargo test"]` is `cargo test`.
pub(crate) fn command_text(command: &Value) -> String {
    match command {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            let shell = parts.first().is_some_and(|p| {
                let name = p.rsplit('/').next().unwrap_or(p);
                matches!(name, "sh" | "bash" | "zsh" | "fish" | "dash")
            });
            if shell && parts.len() >= 3 && parts[1].starts_with('-') && parts[1].contains('c') {
                parts[2..].join(" ")
            } else {
                parts.join(" ")
            }
        }
        _ => String::new(),
    }
}

/// The command as the model wrote it, without the wrapper that Argus's hook puts in front.
fn plain(command: &str) -> String {
    static OWN: OnceLock<Own> = OnceLock::new();
    OWN.get_or_init(Own::of_this_program).line(command)
}

/// A duration as Codex writes it: `{"secs": 1, "nanos": 5}`, seconds, or `"1.5s"`.
fn duration_ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Object(o) => {
            let secs = o.get("secs").and_then(Value::as_i64).unwrap_or(0);
            let nanos = o.get("nanos").and_then(Value::as_i64).unwrap_or(0);
            Some(secs * 1000 + nanos / 1_000_000)
        }
        Value::Number(n) => n.as_f64().map(|f| (f * 1000.0) as i64),
        Value::String(t) => {
            let t = t.trim();
            if let Some(ms) = t.strip_suffix("ms") {
                ms.trim().parse::<f64>().ok().map(|f| f as i64)
            } else {
                t.trim_end_matches('s').parse::<f64>().ok().map(|f| (f * 1000.0) as i64)
            }
        }
        _ => None,
    }
}

/// One session's row, built from its rollout lines.
#[derive(Debug, Clone, Default)]
pub(crate) struct Summary {
    pub id: String,
    pub cwd: String,
    pub originator: String,
    /// `source` when it is a string (`exec`, `vscode`, `cli`), else `subagent`/`internal`.
    pub source: String,
    pub background: Option<String>,
    pub parent_id: Option<String>,
    pub git_branch: Option<String>,
    pub git_sha: Option<String>,
    pub repo_url: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix milliseconds of the newest line.
    pub last_line_ms: i64,
    pub model: String,
    pub effort: Option<String>,
    pub turns: i64,
    pub turn_open: bool,
    pub end: End,
    /// Unix seconds of the last finished turn.
    pub ended_at: i64,
    /// Codex's own count of the thread. Of a file that goes on from another one it has
    /// what was used before, see [`Summary::tokens`].
    pub thread_tokens: Tokens,
    /// The sum of the requests written in this file.
    pub own_tokens: Tokens,
    /// What was used in the thread's files before this one.
    pub earlier_tokens: Tokens,
    /// It goes on from another file: the one of the conversation it is a copy of, or the one
    /// before an edit of an earlier message.
    pub goes_on: bool,
    /// See [`argus_usage::has_usage_records`].
    pub has_records: bool,
    pub last_total: Option<i64>,
    pub context_window: Option<i64>,
    pub first_request: Option<String>,
    pub files: BTreeSet<String>,
    /// Short shas `git commit` printed in this session.
    pub commit_shas: Vec<String>,
    pub commits: i64,
    pub seen_meta: bool,
}

impl Summary {
    /// The share of the model's context the last request filled.
    pub(crate) fn context_fill(&self) -> Option<f64> {
        let window = self.context_window.filter(|w| *w > 0)?;
        let used = self.last_total?;
        Some(((used as f64 / window as f64) * 1000.0).round().clamp(0.0, 1000.0) / 1000.0)
    }

    /// What the session used itself.
    pub(crate) fn tokens(&self) -> Tokens {
        let here = match self.goes_on && (self.has_records || self.own_tokens.total() > 0) {
            true => self.own_tokens,
            false => self.thread_tokens,
        };
        here.and(self.earlier_tokens)
    }

    fn tokens_seen(&mut self, usage: &Value) {
        if let Some(t) = Tokens::of(usage) {
            if t.total() >= self.thread_tokens.total() {
                self.thread_tokens = t;
            }
        }
    }

    /// Add what an earlier file of the same thread holds: all of it was done and paid for,
    /// also what the model no longer knows since the edit.
    pub(crate) fn add_earlier(&mut self, earlier: &Summary) {
        self.earlier_tokens = self.earlier_tokens.and(earlier.tokens());
        self.turns += earlier.turns;
        self.files.extend(earlier.files.iter().cloned());
        self.commits += earlier.commits;
        self.commit_shas.extend(earlier.commit_shas.iter().cloned());
        // How it began.
        self.created_at = earlier.created_at;
        self.first_request = earlier.first_request.clone().or(self.first_request.take());
        self.git_sha = earlier.git_sha.clone().or(self.git_sha.take());
        // How it stands, when nothing was asked since the edit.
        if self.model.is_empty() {
            self.model = earlier.model.clone();
            self.effort = earlier.effort.clone();
        }
        if self.end == End::None && !self.turn_open {
            (self.end, self.ended_at) = (earlier.end, earlier.ended_at);
        }
        self.last_total = self.last_total.or(earlier.last_total);
        self.context_window = self.context_window.or(earlier.context_window);
    }

    fn command_done(&mut self, command: &Value, exit_code: Option<i64>, output: &str) {
        if exit_code != Some(0) {
            return;
        }
        let text = command_text(command);
        if !git_commit_re().is_match(&text) {
            return;
        }
        self.commits += 1;
        for c in commit_line_re().captures_iter(output) {
            if let Some(sha) = c.get(1) {
                self.commit_shas.push(sha.as_str().to_string());
            }
        }
    }

    fn item(&mut self, item: &Value) {
        match s(item, "type") {
            "UserMessage" if self.first_request.is_none() => {
                let text = content_text(item.get("content"));
                if !text.trim().is_empty() {
                    self.first_request = Some(one_line(&text, SESSION_TITLE_CHARS));
                }
            }
            "FileChange" => {
                if let Some(changes) = item.get("changes").and_then(Value::as_object) {
                    self.files.extend(changes.keys().cloned());
                }
            }
            "CommandExecution" => {
                let out = output_of(item);
                self.command_done(
                    item.get("command").unwrap_or(&Value::Null),
                    int(item, "exit_code"),
                    &out,
                );
            }
            _ => {}
        }
    }
}

impl Lines for Summary {
    fn wants(&self, kind: &str) -> bool {
        kind != "response_item"
    }

    fn seen(&mut self, at_ms: Option<i64>) {
        if let Some(at) = at_ms {
            self.last_line_ms = self.last_line_ms.max(at);
        }
    }

    fn line(&mut self, v: &Value) {
        self.seen(v.get("timestamp").and_then(Value::as_str).and_then(iso_ms));
        let p = &v["payload"];
        match s(v, "type") {
            "session_meta" if !self.seen_meta => {
                self.seen_meta = true;
                self.id = s(p, "id").to_string();
                if self.cwd.is_empty() {
                    self.cwd = s(p, "cwd").to_string();
                }
                self.originator = s(p, "originator").to_string();
                self.source = match p.get("source") {
                    Some(Value::String(x)) => x.clone(),
                    Some(Value::Object(o)) => o.keys().next().cloned().unwrap_or_default(),
                    _ => String::new(),
                };
                // A chat of `/side`, next to the one it came from: Codex's own lists have none of them.
                let beside = p["attached_thread"] == true || s(p, "thread_source") == "tui_side_chat";
                self.background = argus_usage::background_session(p).or(beside.then(|| "side chat".to_string()));
                self.goes_on = !p["history_base"].is_null() || opt_s(p, "forked_from_id").is_some();
                self.has_records = argus_usage::has_usage_records(p);
                self.parent_id = opt_s(p, "parent_thread_id")
                    .or_else(|| opt_s(p, "forked_from_id"))
                    .or_else(|| {
                        p.pointer("/source/subagent/thread_spawn/parent_thread_id")
                            .and_then(Value::as_str)
                            .map(String::from)
                    });
                let git = &p["git"];
                self.git_branch = opt_s(git, "branch");
                self.git_sha = opt_s(git, "commit_hash");
                self.repo_url = opt_s(git, "repository_url").map(|u| crate::git::strip_userinfo(&u));
                if let Some(ms) = p.get("timestamp").and_then(Value::as_str).and_then(iso_ms) {
                    self.created_at = ms / 1000;
                }
            }
            "turn_context" => {
                if self.cwd.is_empty() {
                    self.cwd = s(p, "cwd").to_string();
                }
                let settings = p.pointer("/collaboration_mode/settings").unwrap_or(&Value::Null);
                if let Some(m) = opt_s(p, "model").or_else(|| opt_s(settings, "model")) {
                    self.model = m;
                }
                if let Some(e) = opt_s(p, "effort").or_else(|| opt_s(settings, "reasoning_effort")) {
                    self.effort = Some(e);
                }
            }
            "token_usage_record" => {
                self.tokens_seen(&p["thread_token_usage"]);
                // A copy can hold the lines of the other conversation too.
                if let Some(used) = Tokens::of(&p["usage"]).filter(|_| [&self.id, ""].contains(&s(p, "thread_id"))) {
                    self.own_tokens = self.own_tokens.and(used);
                }
            }
            "event_msg" => match s(p, "type") {
                "task_started" => {
                    self.turns += 1;
                    self.turn_open = true;
                    if let Some(w) = int(p, "model_context_window") {
                        self.context_window = Some(w);
                    }
                }
                "task_complete" => {
                    self.turn_open = false;
                    self.end = if p.get("error").is_some_and(|e| !e.is_null()) {
                        End::Failed
                    } else {
                        End::Done
                    };
                    self.ended_at = int(p, "completed_at").unwrap_or(self.last_line_ms / 1000);
                }
                "turn_aborted" => {
                    self.turn_open = false;
                    self.end = End::Interrupted;
                    self.ended_at = self.last_line_ms / 1000;
                }
                "token_count" => {
                    let info = &p["info"];
                    if info.is_object() {
                        self.tokens_seen(&info["total_token_usage"]);
                        if let Some(t) = int(&info["last_token_usage"], "total_tokens") {
                            self.last_total = Some(t);
                        }
                        if let Some(w) = int(info, "model_context_window") {
                            self.context_window = Some(w);
                        }
                    }
                }
                "item_completed" => self.item(&p["item"]),
                // History mode `legacy`.
                "user_message" if self.first_request.is_none() => {
                    let text = s(p, "message");
                    if !text.trim().is_empty() {
                        self.first_request = Some(one_line(text, SESSION_TITLE_CHARS));
                    }
                }
                "patch_apply_end" => {
                    if let Some(changes) = p.get("changes").and_then(Value::as_object) {
                        self.files.extend(changes.keys().cloned());
                    }
                }
                "exec_command_end" => {
                    let out = output_of(p);
                    self.command_done(p.get("command").unwrap_or(&Value::Null), int(p, "exit_code"), &out);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// The text parts of a message's `content` (`[{type:"text", text}]`, or a string).
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A command's output: `aggregated_output`, else `formatted_output`, else stdout and stderr.
fn output_of(v: &Value) -> String {
    for key in ["aggregated_output", "formatted_output"] {
        if let Some(t) = v.get(key).and_then(Value::as_str).filter(|t| !t.is_empty()) {
            return t.to_string();
        }
    }
    let joined = [s(v, "stdout"), s(v, "stderr")]
        .iter()
        .filter(|t| !t.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    joined
}

/// The text of a tool output (`output` as a string, parts, or an object).
fn tool_output_text(output: &Value) -> String {
    match output {
        Value::String(t) => t.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(o) => o
            .get("content")
            .or_else(|| o.get("output"))
            .map(tool_output_text)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn exit_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*(?:Process exited with code|Exit code:?|exit code:?)\s*(-?\d+)").expect("valid regex")
    })
}

fn wall_time_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\s*Wall time:\s*([\d.]+)\s*s").expect("valid regex"))
}

/// Exit code and duration a shell tool's output reports, if it does.
fn exit_and_duration(text: &str) -> (Option<i64>, Option<i64>, String) {
    // The old `shell` tool answered JSON: {"output": …, "metadata": {"exit_code": …, "duration_seconds": …}}.
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        if let Some(meta) = v.get("metadata") {
            let out = s(&v, "output").to_string();
            let dur = meta
                .get("duration_seconds")
                .and_then(Value::as_f64)
                .map(|f| (f * 1000.0) as i64);
            return (int(meta, "exit_code"), dur, out);
        }
    }
    let exit = exit_code_re()
        .captures(text)
        .and_then(|c| c.get(1)?.as_str().parse().ok());
    let dur = wall_time_re()
        .captures(text)
        .and_then(|c| c.get(1)?.as_str().parse::<f64>().ok())
        .map(|f| (f * 1000.0) as i64);
    (exit, dur, text.to_string())
}

/// Between what was done before an edit and what was done after it.
const EDITED: &str = "An earlier message was edited. Codex went on from there and no longer knows what came after it.";

/// Shell tools whose calls are drawn as commands while they run.
const SHELL_TOOLS: [&str; 6] = [
    "exec_command",
    "shell",
    "shell_command",
    "container.exec",
    "local_shell",
    "unified_exec",
];

/// One event of a session's timeline.
#[derive(Debug, Clone, Default)]
pub(crate) struct Event {
    pub kind: &'static str,
    pub at: i64,
    pub turn: i64,
    pub title: String,
    pub detail: Option<String>,
    pub duration_ms: Option<i64>,
    pub exit_code: Option<i64>,
    pub files: Option<Vec<String>>,
    pub tokens: Option<Tokens>,
    /// An exec whose command has not finished.
    pub running: bool,
    /// Line number at which the event was made and last changed.
    pub created: u64,
    pub updated: u64,
    /// An exec that got its command's final values.
    filled: bool,
}

impl Event {
    pub(crate) fn json(&self, seq: usize) -> Value {
        let mut v = json!({
            "seq": seq, "at": self.at, "turn": self.turn, "kind": self.kind, "title": self.title,
            "detail": self.detail, "duration_ms": self.duration_ms, "exit_code": self.exit_code,
            "files": self.files, "tokens": self.tokens.map(|t| t.json()),
        });
        if self.kind == "exec" {
            v["running"] = json!(self.running);
        }
        v
    }
}

/// The timeline of one session, grown line by line.
#[derive(Debug, Clone, Default)]
pub(crate) struct Trace {
    pub events: Vec<Event>,
    pub cwd: String,
    turn: i64,
    line: u64,
    /// Tool calls drawn as running commands, by call id.
    open: HashMap<String, usize>,
    /// A command closed by its tool output before its item arrived.
    closed_unfilled: Option<usize>,
    /// The lines that come next are of another file.
    edited: bool,
}

impl Trace {
    /// What comes next is of the file that Codex began when an earlier message was edited.
    pub(crate) fn next_file(&mut self) {
        self.close_open();
        self.edited = true;
    }

    fn push(&mut self, kind: &'static str, at: i64, title: String) -> usize {
        self.events.push(Event {
            kind,
            at,
            turn: self.turn,
            title: cut(&title, TITLE_CHARS),
            created: self.line,
            updated: self.line,
            ..Event::default()
        });
        self.events.len() - 1
    }

    fn push_text(&mut self, kind: &'static str, at: i64, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let i = self.push(kind, at, first_line(text, TITLE_CHARS));
        self.events[i].detail = Some(if kind == "user" {
            // A long request often ends with what it is about.
            cut_middle(text, DETAIL_CHARS)
        } else {
            cut(text, DETAIL_CHARS)
        });
    }

    /// A tool call that runs a shell command: drawn as running until it ends.
    fn command_started(&mut self, call_id: &str, at: i64, title: String) {
        let title = if title.trim().is_empty() {
            "command".to_string()
        } else {
            first_line(&plain(&title), TITLE_CHARS)
        };
        let i = self.push("exec", at, title);
        self.events[i].running = true;
        if !call_id.is_empty() {
            self.open.insert(call_id.to_string(), i);
        }
    }

    /// A command finished: fill the event of its call (by id, else the oldest
    /// running one, else the one its output just closed), or add one.
    #[allow(clippy::too_many_arguments)]
    fn command_done(
        &mut self,
        call_id: Option<&str>,
        at: i64,
        title: String,
        output: &str,
        exit: Option<i64>,
        dur: Option<i64>,
    ) {
        let events = &self.events;
        let by_id = call_id.and_then(|c| self.open.get(c).copied());
        let target = by_id
            .or_else(|| {
                self.open
                    .values()
                    .copied()
                    .filter(|i| !events[*i].filled && events[*i].kind == "exec")
                    .min()
            })
            .or_else(|| self.closed_unfilled.filter(|i| *i + 1 == events.len()));
        let i = match target {
            Some(i) => {
                if self.closed_unfilled == Some(i) {
                    self.closed_unfilled = None;
                }
                if let Some(c) = call_id {
                    self.open.remove(c);
                }
                i
            }
            None => self.push("exec", at, String::new()),
        };
        let line = self.line;
        let e = &mut self.events[i];
        if !title.trim().is_empty() {
            e.title = first_line(&plain(&title), TITLE_CHARS);
        }
        e.detail = (!output.trim().is_empty()).then(|| tail(output.trim_end(), DETAIL_CHARS));
        e.exit_code = exit;
        e.duration_ms = dur;
        e.running = false;
        e.filled = true;
        e.updated = line;
    }

    /// Commands still drawn as running when their turn ended have ended too.
    fn close_open(&mut self) {
        let line = self.line;
        for (_, i) in self.open.drain() {
            let e = &mut self.events[i];
            if e.running {
                e.running = false;
                e.updated = line;
            }
        }
        self.closed_unfilled = None;
    }

    fn response_item(&mut self, p: &Value, at: i64) {
        let call_id = s(p, "call_id");
        match s(p, "type") {
            "function_call" => {
                let name = s(p, "name");
                let args: Value = serde_json::from_str(s(p, "arguments")).unwrap_or(Value::Null);
                if SHELL_TOOLS.contains(&name) {
                    let cmd = args
                        .get("cmd")
                        .or_else(|| args.get("command"))
                        .map(command_text)
                        .unwrap_or_default();
                    self.command_started(call_id, at, cmd);
                } else if name == "update_plan" {
                    let steps: Vec<String> = args
                        .get("plan")
                        .and_then(Value::as_array)
                        .map(|steps| {
                            steps
                                .iter()
                                .map(|st| {
                                    let mark = match s(st, "status") {
                                        "completed" => "[x]",
                                        "in_progress" => "[~]",
                                        _ => "[ ]",
                                    };
                                    format!("{mark} {}", s(st, "step"))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let explanation = s(&args, "explanation");
                    let title = if explanation.is_empty() {
                        "Plan updated".to_string()
                    } else {
                        explanation.to_string()
                    };
                    let i = self.push("plan", at, first_line(&title, TITLE_CHARS));
                    self.events[i].detail = (!steps.is_empty()).then(|| cut(&steps.join("\n"), DETAIL_CHARS));
                }
            }
            "custom_tool_call" if s(p, "name") == "exec" => {
                self.command_started(call_id, at, s(p, "input").to_string());
            }
            "local_shell_call" => {
                let cmd = p.pointer("/action/command").map(command_text).unwrap_or_default();
                let id = if call_id.is_empty() { s(p, "id") } else { call_id };
                self.command_started(id, at, cmd);
            }
            "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                let Some(i) = self.open.remove(call_id) else { return };
                if self.events[i].filled {
                    return;
                }
                let text = tool_output_text(&p["output"]);
                let (exit, dur, out) = exit_and_duration(&text);
                let line = self.line;
                let e = &mut self.events[i];
                e.running = false;
                e.exit_code = exit;
                e.duration_ms = dur;
                e.detail = (!out.trim().is_empty()).then(|| tail(out.trim_end(), DETAIL_CHARS));
                e.updated = line;
                self.closed_unfilled = Some(i);
            }
            _ => {}
        }
    }

    fn item(&mut self, envelope: &Value, at: i64) {
        let item = &envelope["item"];
        let started = int(envelope, "started_at_ms").unwrap_or(at);
        let done = int(envelope, "completed_at_ms").unwrap_or(at);
        match s(item, "type") {
            "UserMessage" => self.push_text("user", done, &content_text(item.get("content"))),
            "AgentMessage" => self.push_text("assistant", done, &content_text(item.get("content"))),
            "Reasoning" => {
                let text = [&item["summary_text"], &item["raw_content"]]
                    .iter()
                    .filter_map(|v| v.as_array())
                    .flat_map(|a| a.iter().filter_map(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = text.replace("**", "");
                self.push_text("reasoning", done, &text);
            }
            "Plan" => {
                let text = s(item, "text");
                if !text.trim().is_empty() {
                    let i = self.push("plan", done, first_line(text, TITLE_CHARS));
                    self.events[i].detail = Some(cut(text, DETAIL_CHARS));
                }
            }
            "CommandExecution" => {
                let out = output_of(item);
                self.command_done(
                    None,
                    started,
                    command_text(item.get("command").unwrap_or(&Value::Null)),
                    &out,
                    int(item, "exit_code"),
                    duration_ms(item.get("duration")),
                );
            }
            "FileChange" => {
                let changes = item.get("changes").and_then(Value::as_object);
                self.patch(changes, s(item, "status"), started);
            }
            "McpToolCall" | "DynamicToolCall" => {
                let server = item
                    .get("server")
                    .or_else(|| item.get("namespace"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool = s(item, "tool");
                let title = if server.is_empty() {
                    tool.to_string()
                } else {
                    format!("{server}.{tool}")
                };
                let detail = item
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .or_else(|| item.get("error").and_then(Value::as_str).map(String::from))
                    .unwrap_or_else(|| {
                        tool_output_text(
                            item.pointer("/result/content")
                                .or_else(|| item.get("content_items"))
                                .unwrap_or(&Value::Null),
                        )
                    });
                let i = self.push("mcp", started, title);
                self.events[i].duration_ms = duration_ms(item.get("duration"));
                self.events[i].detail = (!detail.trim().is_empty()).then(|| cut(&detail, DETAIL_CHARS));
            }
            "WebSearch" => {
                let q = opt_s(item, "query")
                    .or_else(|| item.pointer("/action/query").and_then(Value::as_str).map(String::from))
                    .unwrap_or_else(|| "web search".to_string());
                self.push("web_search", started, q);
            }
            "ContextCompaction" => {
                self.push("compaction", done, "Context compacted".to_string());
            }
            "ExitedReviewMode" => {
                let review = &item["review_output"];
                let text = s(review, "overall_explanation");
                let i = self.push(
                    "assistant",
                    done,
                    format!("Review: {}", s(review, "overall_correctness")),
                );
                self.events[i].detail = (!text.is_empty()).then(|| cut(text, DETAIL_CHARS));
            }
            _ => {}
        }
    }

    fn patch(&mut self, changes: Option<&serde_json::Map<String, Value>>, status: &str, at: i64) {
        let Some(changes) = changes else { return };
        let rel = |p: &str| -> String {
            if self.cwd.is_empty() {
                return p.to_string();
            }
            Path::new(p)
                .strip_prefix(&self.cwd)
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_else(|_| p.to_string())
        };
        let mut files: Vec<String> = changes.keys().map(|k| rel(k)).collect();
        files.sort();
        let verb = |kind: &str| match kind {
            "add" => "Added",
            "delete" => "Deleted",
            _ => "Edited",
        };
        let mut title = match files.as_slice() {
            [one] => {
                let kind = changes.values().next().map(|c| s(c, "type")).unwrap_or("");
                format!("{} {one}", verb(kind))
            }
            many => format!("Edited {} files", many.len()),
        };
        if matches!(status, "failed" | "declined") {
            title = format!("Patch {status}: {title}");
        }
        let mut detail = String::new();
        for (path, change) in changes {
            let diff = s(change, "unified_diff");
            if diff.is_empty() {
                continue;
            }
            detail.push_str(&format!("--- {}\n{diff}\n", rel(path)));
            if detail.chars().count() > DETAIL_CHARS {
                break;
            }
        }
        let i = self.push("patch", at, title);
        let e = &mut self.events[i];
        e.files = Some(files);
        e.detail = (!detail.is_empty()).then(|| cut(&detail, DETAIL_CHARS));
    }

    fn event(&mut self, p: &Value, at: i64) {
        match s(p, "type") {
            "task_started" => {
                self.turn += 1;
                let at = int(p, "started_at").map_or(at, |s| s * 1000);
                let n = self.turn;
                self.push("turn_start", at, format!("Turn {n}"));
            }
            "task_complete" => {
                self.close_open();
                let at = int(p, "completed_at").map_or(at, |s| s * 1000);
                let error = p.get("error").filter(|e| !e.is_null());
                if let Some(e) = error {
                    let text = e
                        .get("message")
                        .and_then(Value::as_str)
                        .map(String::from)
                        .or_else(|| e.as_str().map(String::from))
                        .unwrap_or_else(|| e.to_string());
                    let i = self.push("error", at, first_line(&text, TITLE_CHARS));
                    self.events[i].detail = Some(cut(&text, DETAIL_CHARS));
                }
                let n = self.turn;
                let word = if error.is_some() { "failed" } else { "finished" };
                let i = self.push("turn_end", at, format!("Turn {n} {word}"));
                self.events[i].duration_ms = int(p, "duration_ms");
            }
            "turn_aborted" => {
                self.close_open();
                let n = self.turn;
                let reason = s(p, "reason");
                let title = if reason.is_empty() {
                    format!("Turn {n} interrupted")
                } else {
                    format!("Turn {n} interrupted ({reason})")
                };
                self.push("turn_end", at, title);
            }
            "token_count" => {
                let Some(t) = Tokens::of(&p["info"]["last_token_usage"]) else {
                    return;
                };
                let i = self.push("token", at, format!("{} in · {} out", t.input, t.output));
                self.events[i].tokens = Some(t);
            }
            "item_completed" => self.item(p, at),
            // History mode `legacy`.
            "user_message" => self.push_text("user", at, s(p, "message")),
            "agent_message" => self.push_text("assistant", at, s(p, "message")),
            "agent_reasoning" => self.push_text("reasoning", at, &s(p, "text").replace("**", "")),
            "exec_command_end" => {
                let out = output_of(p);
                let call = opt_s(p, "call_id");
                self.command_done(
                    call.as_deref(),
                    at,
                    command_text(p.get("command").unwrap_or(&Value::Null)),
                    &out,
                    int(p, "exit_code"),
                    duration_ms(p.get("duration")),
                );
            }
            "patch_apply_end" => {
                let status = if p.get("success").and_then(Value::as_bool) == Some(false) {
                    "failed"
                } else {
                    "completed"
                };
                self.patch(p.get("changes").and_then(Value::as_object), status, at);
            }
            "mcp_tool_call_end" => {
                let inv = &p["invocation"];
                let title = format!("{}.{}", s(inv, "server"), s(inv, "tool"));
                let i = self.push("mcp", at, title);
                self.events[i].duration_ms = duration_ms(p.get("duration"));
            }
            "web_search_end" => {
                let q = opt_s(p, "query").unwrap_or_else(|| "web search".to_string());
                self.push("web_search", at, q);
            }
            "context_compacted" => {
                self.push("compaction", at, "Context compacted".to_string());
            }
            "error" => self.push_text("error", at, s(p, "message")),
            _ => {}
        }
    }
}

impl Lines for Trace {
    fn line(&mut self, v: &Value) {
        self.line += 1;
        let at = v.get("timestamp").and_then(Value::as_str).and_then(iso_ms).unwrap_or(0);
        let p = &v["payload"];
        match s(v, "type") {
            "session_meta" if self.edited => {
                self.edited = false;
                self.push("note", at, EDITED.to_string());
            }
            "session_meta" if self.cwd.is_empty() => self.cwd = s(p, "cwd").to_string(),
            "compacted" if self.events.last().is_none_or(|e| e.kind != "compaction") => {
                self.push("compaction", at, "Context compacted".to_string());
            }
            "response_item" => self.response_item(p, at),
            "event_msg" => self.event(p, at),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(reader: &mut impl Lines, text: &str) {
        for l in text.lines() {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                reader.line(&v);
            }
        }
    }

    #[test]
    fn commands_read_as_text() {
        assert_eq!(
            command_text(&json!(["/bin/zsh", "-lc", "cargo test -p x"])),
            "cargo test -p x"
        );
        assert_eq!(command_text(&json!(["git", "status"])), "git status");
        assert!(git_commit_re().is_match("git add -A && git commit -m 'x'"));
        assert!(git_commit_re().is_match("git -C /r commit -am x"));
        assert!(!git_commit_re().is_match("git log --grep commit"));
        let out = "[main 1a2b3c4] Fix it\n 1 file changed";
        assert_eq!(
            commit_line_re().captures(out).unwrap().get(1).unwrap().as_str(),
            "1a2b3c4"
        );
        assert_eq!(duration_ms(Some(&json!({"secs": 2, "nanos": 500_000_000}))), Some(2500));
    }

    #[test]
    fn a_command_is_shown_without_the_wrapper() {
        let argus = std::env::current_exe().unwrap().canonicalize().unwrap();
        let wrapped = format!("{} wrap git status", argus.display());
        assert_eq!(plain(&wrapped), "git status");
        let mut t = Trace::default();
        let done = json!({ "type": "event_msg", "payload": { "type": "item_completed", "item": {
            "type": "CommandExecution", "command": ["/bin/zsh", "-lc", wrapped], "exit_code": 0 } } });
        lines(&mut t, &done.to_string());
        assert_eq!(t.events[0].title, "git status");
        assert_eq!(
            plain("argus wrap git status"),
            "argus wrap git status",
            "another program"
        );
    }

    #[test]
    fn a_copy_counts_what_it_used_itself() {
        let meta = |more: Value| {
            let mut payload = json!({ "id": "copy", "cwd": "/r" });
            payload
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            json!({ "type": "session_meta", "payload": payload }).to_string()
        };
        let record = |thread: &str, used: i64, total: i64| {
            json!({ "type": "token_usage_record", "payload": { "thread_id": thread,
                "usage": { "input_tokens": used, "output_tokens": 1 },
                "thread_token_usage": { "input_tokens": total, "output_tokens": 9 } } })
            .to_string()
        };
        let used = |first: String| {
            let mut s = Summary::default();
            let text = [
                first,
                record("origin", 50, 50),
                record("copy", 60, 110),
                record("copy", 70, 180),
            ];
            lines(&mut s, &text.join("\n"));
            (s.tokens().input, s.tokens().output)
        };
        assert_eq!(used(meta(json!({ "forked_from_id": "origin" }))), (130, 2));
        assert_eq!(
            used(meta(json!({ "history_base": { "thread_id": "origin" } }))),
            (130, 2)
        );
        assert_eq!(used(meta(json!({}))), (180, 9), "Codex's own count");

        // Its only request was refused, and Codex wrote the other's total once more.
        let refused = |version: &str| {
            let mut s = Summary::default();
            let first = meta(json!({ "cli_version": version, "forked_from_id": "origin", "history_base": {} }));
            let total = json!({ "total_token_usage": { "input_tokens": 50, "output_tokens": 9 } });
            let count = json!({ "type": "event_msg", "payload": { "type": "token_count", "info": total } });
            lines(&mut s, &format!("{first}\n{count}"));
            s.tokens().total()
        };
        assert_eq!((refused("0.180.0"), refused("0.150.0")), (0, 59));
    }

    #[test]
    fn running_command_is_filled_in_place() {
        let mut t = Trace::default();
        lines(
            &mut t,
            r#"{"timestamp":"2026-01-01T00:00:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t1","started_at":1767225600}}
{"timestamp":"2026-01-01T00:00:01Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"c1","arguments":"{\"cmd\":\"cargo test\"}"}}"#,
        );
        assert_eq!(t.events.len(), 2);
        assert!(t.events[1].running);
        assert_eq!(t.events[1].title, "cargo test");
        lines(
            &mut t,
            r#"{"timestamp":"2026-01-01T00:00:05Z","type":"event_msg","payload":{"type":"item_completed","started_at_ms":1767225601000,"completed_at_ms":1767225605000,"item":{"type":"CommandExecution","command":["/bin/zsh","-lc","cargo test"],"exit_code":0,"duration":{"secs":4,"nanos":0},"aggregated_output":"ok"}}}
{"timestamp":"2026-01-01T00:00:06Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"Process exited with code 0"}}"#,
        );
        assert_eq!(t.events.len(), 2, "the command keeps its seq");
        let e = &t.events[1];
        assert!(!e.running);
        assert_eq!(
            (e.exit_code, e.duration_ms, e.detail.as_deref()),
            (Some(0), Some(4000), Some("ok"))
        );
        assert!(e.updated > e.created);
    }

    #[test]
    fn summary_reads_status_inputs() {
        let mut s = Summary::default();
        lines(
            &mut s,
            r#"{"timestamp":"2026-01-01T00:00:00Z","type":"session_meta","payload":{"id":"abc","cwd":"/r","originator":"codex_exec","source":"exec","git":{"branch":"main","commit_hash":"deadbeef","repository_url":"https://u:p@github.com/o/r"}}}
{"timestamp":"2026-01-01T00:00:01Z","type":"event_msg","payload":{"type":"task_started","model_context_window":1000}}
{"timestamp":"2026-01-01T00:00:02Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":"Fix   the\nlogin form"}]}}}
{"timestamp":"2026-01-01T00:00:03Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10,"reasoning_output_tokens":5,"total_tokens":110},"last_token_usage":{"total_tokens":250},"model_context_window":1000}}}
{"timestamp":"2026-01-01T00:00:04Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":["/bin/zsh","-lc","git commit -am fix"],"exit_code":0,"aggregated_output":"[main 1234abc] fix\n"}}}
{"timestamp":"2026-01-01T00:00:05Z","type":"event_msg","payload":{"type":"task_complete","completed_at":1767225605}}"#,
        );
        assert_eq!(s.id, "abc");
        assert_eq!(s.first_request.as_deref(), Some("Fix the login form"));
        assert_eq!(s.repo_url.as_deref(), Some("https://github.com/o/r"));
        assert_eq!((s.turns, s.turn_open, s.end), (1, false, End::Done));
        assert_eq!(s.tokens().total(), 110);
        assert_eq!(s.context_fill(), Some(0.25));
        assert_eq!((s.commits, s.commit_shas.clone()), (1, vec!["1234abc".to_string()]));
        assert_eq!(s.ended_at, 1_767_225_605);
    }

    #[test]
    fn envelope_head_reads_time_and_type() {
        let (ts, kind) = envelope_head(
            br#"{"timestamp":"2026-01-01T00:00:00Z","ordinal":1,"type":"response_item","payload":{"type":"message"}}"#,
        );
        assert_eq!((ts, kind), (Some("2026-01-01T00:00:00Z"), Some("response_item")));
        let (_, kind) = envelope_head(br#"{"payload":{"type":"message"},"type":"x"}"#);
        assert_eq!(kind, None);
    }
}
