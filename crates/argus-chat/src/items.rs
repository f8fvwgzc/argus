//! The rows of a chat, made from the items Codex has in a thread. A turn that
//! runs and one read from the history go through the same code.

use crate::command::Own;
use argus_projects::one_line;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Characters kept of a tool's output, of a diff and of a tool's arguments.
const SHOWN: usize = 4_000;
const DIFF_SHOWN: usize = 20_000;
const ARGS_MAX: usize = 300;
/// The name Argus's MCP server has in Codex.
pub(crate) const GRAPH: &str = "local_graph";

pub(crate) const COMPACTING: &str = "Codex is summarizing the conversation.";
pub(crate) const COMPACTED: &str = "Codex summarized the conversation so far.";
/// The text of a tool or a turn that did not come to its end, but did not fail.
pub(crate) const STOPPED: &str = "stopped";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    User,
    Assistant,
    Reasoning,
    Tool,
    /// The end of a turn: which model did it, and what it took.
    Run,
    /// What Codex says about the conversation itself.
    #[default]
    Note,
    Error,
}

/// Token counts as Codex reports them: cached is part of input, reasoning part of output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    /// Of a `TokenUsageBreakdown`.
    pub(crate) fn of(usage: &Value) -> Tokens {
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        Tokens {
            input: count("inputTokens"),
            cached: count("cachedInputTokens"),
            output: count("outputTokens"),
            reasoning: count("reasoningOutputTokens"),
        }
    }

    pub(crate) fn less(&self, other: &Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(other.input),
            cached: self.cached.saturating_sub(other.cached),
            output: self.output.saturating_sub(other.output),
            reasoning: self.reasoning.saturating_sub(other.reasoning),
        }
    }
}

/// A file an edit touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Changed {
    pub path: String,
    /// `added`, `changed`, `deleted` or `renamed`.
    pub kind: &'static str,
    /// Lines.
    pub added: usize,
    pub removed: usize,
}

/// One row, in the shape of a review's (`argus-agent`, `Item`) with `rev`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Item {
    /// Counted from 1.
    pub seq: i64,
    /// The count of the chat at its last change.
    pub rev: i64,
    /// Unix milliseconds.
    pub at: i64,
    pub kind: Kind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    pub ms: i64,
    pub ok: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Changed>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Tokens>,
    /// What it is of: Codex's id of the item, or a name of ours.
    #[serde(skip)]
    pub key: String,
}

impl Item {
    pub(crate) fn new(kind: Kind, key: impl Into<String>, text: impl Into<String>) -> Item {
        Item {
            at: now_ms(),
            kind,
            text: text.into(),
            ok: true,
            key: key.into(),
            ..Item::default()
        }
    }

    fn tool(key: &str, name: impl Into<String>, args: &str) -> Item {
        Item {
            tool: Some(name.into()),
            args: Some(one_line(args, ARGS_MAX)).filter(|args| !args.is_empty()),
            ..Item::new(Kind::Tool, key, "")
        }
    }
}

pub(crate) fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_millis() as i64)
}

/// The row of one of Codex's items; `None` for one that shows nothing. `dir` is
/// the folder of the thread.
pub(crate) fn row(item: &Value, dir: &Path, own: &Own) -> Option<Item> {
    let text = |key: &str| item[key].as_str().unwrap_or("");
    let id = text("id");
    let mut row = match text("type") {
        "userMessage" => said(id, &item["content"]),
        "agentMessage" => Item::new(Kind::Assistant, id, message(item)),
        "plan" => Item::new(Kind::Assistant, id, text("text")),
        "reasoning" => Item::new(Kind::Reasoning, id, joined(&item["summary"], "\n\n")),
        "commandExecution" => command(id, item, dir, own),
        "fileChange" => edit(id, item, dir),
        "mcpToolCall" => {
            let name = match text("server") {
                GRAPH => text("tool").to_string(),
                server => format!("{server} {}", text("tool")),
            };
            let output = match item["error"]["message"].as_str() {
                Some(error) => error.to_string(),
                None => texts(&item["result"]["content"]),
            };
            with_output(Item::tool(id, name, &plain_values(&item["arguments"])), &output)
        }
        "dynamicToolCall" => {
            let row = Item::tool(id, text("tool"), &plain_values(&item["arguments"]));
            with_output(row, &texts(&item["contentItems"]))
        }
        "webSearch" => Item::tool(id, "web_search", web(item)),
        "imageView" => Item::tool(id, "view_image", &shown_path(text("path"), dir)),
        "imageGeneration" => {
            let mut row = Item::tool(id, "generate_image", text("revisedPrompt"));
            row.images = item["savedPath"].as_str().map(String::from).into_iter().collect();
            row
        }
        "collabAgentToolCall" => Item::tool(id, words(text("tool")), text("prompt")),
        "subAgentActivity" if text("kind") == "started" => Item::tool(id, "spawn_agent", agent_name(item)),
        "contextCompaction" => Item::new(Kind::Note, id, COMPACTED),
        "exitedReviewMode" => Item::new(Kind::Assistant, id, text("review")),
        _ => return None,
    };
    if row.kind == Kind::Tool {
        let status = text("status");
        row.running = matches!(status, "inProgress" | "in_progress");
        row.ok &= !matches!(status, "failed" | "declined") && item["success"].as_bool() != Some(false);
        row.ms = item["durationMs"].as_i64().unwrap_or(0);
        if status == "declined" && row.output.is_none() {
            row.output = Some("Not done: it was refused.".to_string());
        }
    }
    let empty = row.text.trim().is_empty() && row.tool.is_none() && row.images.is_empty();
    (!empty).then_some(row)
}

/// The agents an item names: the ids of their threads, what they are called, and
/// whether they were started with it. Older models name them by their work only.
pub(crate) fn agents(item: &Value) -> (Vec<&str>, &str, bool) {
    let text = |key: &str| item[key].as_str().unwrap_or("");
    match text("type") {
        "subAgentActivity" => (vec![text("agentThreadId")], agent_name(item), text("kind") == "started"),
        "collabAgentToolCall" => {
            let ids = item["receiverThreadIds"].as_array().into_iter().flatten();
            let ids = ids.filter_map(Value::as_str).collect();
            (ids, text("prompt"), text("tool") == "spawnAgent")
        }
        _ => (Vec::new(), "", false),
    }
}

/// Whether an older model does something with its agents here.
pub(crate) fn is_of_older(item: &Value) -> bool {
    item["type"] == "collabAgentToolCall"
}

/// Whether the model gives work here to agents that are there already. Older models do that by
/// their ids, which a copy of a chat has as well.
pub(crate) fn gives_work(item: &Value) -> bool {
    is_of_older(item) && matches!(item["tool"].as_str(), Some("sendInput" | "resumeAgent"))
}

/// Whether an older model has just opened agents here, new ones or some that were closed.
pub(crate) fn opens(item: &Value) -> bool {
    let is_open = matches!(item["tool"].as_str(), Some("spawnAgent" | "resumeAgent"));
    is_open && is_of_older(item) && item["status"] == "completed"
}

/// Whether an agent is done with this, so that its answer waits for the one it works for.
/// Older ones answer in a call of the model.
pub(crate) fn is_answer(item: &Value) -> bool {
    item["type"] == "subAgentActivity" && item["kind"] == "completed"
}

/// Whether Codex asks the model again when this is done, with all that waits for it: after a
/// thought, what it says in between, and what a tool did here. Not after its last words.
pub(crate) fn goes_on(item: &Value) -> bool {
    match item["type"].as_str().unwrap_or("") {
        "agentMessage" => item["phase"] == "commentary",
        "userMessage" | "reasoning" | "commandExecution" | "fileChange" | "mcpToolCall" => true,
        "dynamicToolCall" | "collabAgentToolCall" | "imageView" => true,
        _ => false,
    }
}

/// Whether the model itself says or thinks this. A tool can also be called by a script.
pub(crate) fn is_said(item: &Value) -> bool {
    matches!(item["type"].as_str(), Some("agentMessage" | "reasoning"))
}

/// `helper` of `/root/helper`.
fn agent_name(item: &Value) -> &str {
    let path = item["agentPath"].as_str().unwrap_or("");
    path.strip_prefix("/root/").unwrap_or(path)
}

/// The answers in the frame that Codex puts around them when it asked something and went on
/// meanwhile, each under its question, as Codex's terminal shows them. `None` for any other text.
fn answers(text: &str) -> Option<String> {
    let framed = text.trim().strip_prefix("<send_user_message_question_reply>")?;
    let framed = framed.strip_suffix("</send_user_message_question_reply>")?;
    let replies = match serde_json::from_str(framed.trim()).ok()? {
        Value::Array(replies) => replies,
        reply => vec![reply],
    };
    let shown = replies.iter().map(|reply| {
        Some(format!(
            "> {}\n\n{}",
            reply["question"].as_str()?,
            reply["answer"].as_str()?
        ))
    });
    let shown = shown.collect::<Option<Vec<_>>>()?.join("\n\n");
    (!shown.is_empty()).then_some(shown)
}

/// What the user sent: the words as typed, and the pictures.
fn said(id: &str, content: &Value) -> Item {
    let text = texts(content);
    let mut row = Item::new(Kind::User, id, answers(&text).unwrap_or(text));
    let parts = content.as_array().into_iter().flatten();
    row.images = parts
        .filter(|part| part["type"] == "localImage")
        .filter_map(|part| part["path"].as_str().map(String::from))
        .collect();
    row
}

/// A message of the model, with what it asks in it.
fn message(item: &Value) -> String {
    let mut text = item["text"].as_str().unwrap_or("").to_string();
    for question in item["questions"].as_array().into_iter().flatten() {
        let title = question["title"].as_str().unwrap_or("");
        // Codex repeats here what its text already says.
        if text.contains(title) {
            continue;
        }
        text.push_str("\n\n");
        text.push_str(title);
        let options = question["options"].as_array().into_iter().flatten();
        for option in options.filter_map(Value::as_str) {
            text.push_str("\n- ");
            text.push_str(option);
        }
    }
    text
}

fn command(id: &str, item: &Value, dir: &Path, own: &Own) -> Item {
    let line = own.line(item["command"].as_str().unwrap_or(""));
    let actions: Vec<&Value> = item["commandActions"].as_array().into_iter().flatten().collect();
    let all = |kind: &str| !actions.is_empty() && actions.iter().all(|a| a["type"] == kind);
    let part = |action: &Value, key: &str| action[key].as_str().unwrap_or("").to_string();
    let mut row = if all("read") {
        let paths = actions.iter().map(|a| shown_path(&part(a, "path"), dir));
        Item::tool(id, "read_file", &paths.collect::<Vec<_>>().join(" "))
    } else if all("search") {
        let searches = actions
            .iter()
            .map(|a| format!("{} {}", part(a, "query"), part(a, "path")));
        Item::tool(id, "search_code", &searches.collect::<Vec<_>>().join(" "))
    } else {
        Item::tool(id, "shell", &line)
    };
    if row.args.is_none() {
        row = Item::tool(id, "shell", &line);
    }
    let output = item["aggregatedOutput"].as_str().unwrap_or("");
    let code = item["exitCode"].as_i64().unwrap_or(0);
    row.ok = code == 0;
    // Below zero: it was stopped, and has no code of its own.
    match code {
        1.. => with_output(row, &format!("{}\nExit code {code}", output.trim_end())),
        _ => with_output(row, output),
    }
}

fn edit(id: &str, item: &Value, dir: &Path) -> Item {
    let (files, diff) = changes(&item["changes"], dir);
    let args = match files.as_slice() {
        [one] => one.path.clone(),
        files => format!("{} files", files.len()),
    };
    let mut row = Item::tool(id, "edit", &args);
    row.output = Some(diff).filter(|diff| !diff.is_empty());
    row.files = files;
    row
}

/// The files of a change with their lines, and all of it as one diff.
pub(crate) fn changes(changes: &Value, dir: &Path) -> (Vec<Changed>, String) {
    let mut files = Vec::new();
    let mut diffs = Vec::new();
    for change in changes.as_array().into_iter().flatten() {
        let path = shown_path(change["path"].as_str().unwrap_or(""), dir);
        let body = change["diff"].as_str().unwrap_or("");
        let count = |sign: char| body.lines().filter(|line| line.starts_with(sign)).count();
        // A new or a deleted file comes as its text, a changed one as a diff.
        let whole = |sign: &str| -> String { body.lines().map(|line| format!("{sign}{line}\n")).collect() };
        let lines = body.lines().count();
        let (file, diff) = match change["kind"]["type"].as_str() {
            Some("add") => (
                changed(&path, "added", lines, 0),
                format!("--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{lines} @@\n{}", whole("+")),
            ),
            Some("delete") => (
                changed(&path, "deleted", 0, lines),
                format!("--- a/{path}\n+++ /dev/null\n@@ -1,{lines} +0,0 @@\n{}", whole("-")),
            ),
            _ => {
                let moved = change["kind"]["move_path"].as_str();
                let new = moved.map_or(path.clone(), |to| shown_path(to, dir));
                let kind = if moved.is_some() { "renamed" } else { "changed" };
                // Codex says the new place again below the diff.
                let hunks = body.split("\n\nMoved to: ").next().unwrap_or("").trim_end_matches('\n');
                (
                    changed(&new, kind, count('+'), count('-')),
                    format!("--- a/{path}\n+++ b/{new}\n{hunks}\n"),
                )
            }
        };
        files.push(file);
        diffs.push(diff);
    }
    (files, shown(&diffs.concat(), DIFF_SHOWN))
}

fn changed(path: &str, kind: &'static str, added: usize, removed: usize) -> Changed {
    Changed {
        path: path.to_string(),
        kind,
        added,
        removed,
    }
}

fn web(item: &Value) -> &str {
    let action = &item["action"];
    let said = [&item["query"], &action["url"], &action["pattern"]];
    let mut said = said.into_iter().filter_map(Value::as_str);
    said.find(|text| !text.is_empty()).unwrap_or("")
}

fn with_output(mut row: Item, output: &str) -> Item {
    row.output = Some(shown(output, SHOWN)).filter(|output| !output.is_empty());
    row
}

/// At most `max` characters of `text`, and a line that says how many are missing:
/// its start says what it is, its end how it went.
pub(crate) fn shown(text: &str, max: usize) -> String {
    let text = text.trim_end();
    let extra = text.chars().count().saturating_sub(max);
    if extra == 0 {
        return text.to_string();
    }
    let head = max / 4;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(head + extra).collect();
    format!("{start}\n… {extra} characters left out …\n{end}")
}

/// The output of a command that still runs. Only as much as is shown is kept.
#[derive(Debug, Default)]
pub(crate) struct Output {
    start: String,
    end: String,
    /// Characters that came in all.
    all: usize,
}

impl Output {
    pub(crate) fn push(&mut self, more: &str) {
        const HEAD: usize = SHOWN / 4;
        let into_start = HEAD.saturating_sub(self.all);
        self.start.extend(more.chars().take(into_start));
        self.end.extend(more.chars().skip(into_start));
        self.all += more.chars().count();
        // Now and then, so that a long output is not counted again at every line.
        if self.end.len() > 16 * SHOWN {
            self.end = last(&self.end, SHOWN - HEAD).to_string();
        }
    }

    /// As [`shown`] makes it of the whole.
    pub(crate) fn shown(&self) -> String {
        if self.all <= SHOWN {
            return format!("{}{}", self.start, self.end).trim_end().to_string();
        }
        let extra = self.all - SHOWN;
        let end = last(&self.end, SHOWN - SHOWN / 4).trim_end();
        format!("{}\n… {extra} characters left out …\n{end}", self.start)
    }
}

/// The last `max` characters of `text`.
fn last(text: &str, max: usize) -> &str {
    let mut starts = text.char_indices().rev();
    let start = starts.nth(max.saturating_sub(1)).map_or(0, |(at, _)| at);
    &text[start..]
}

/// A path as it is shown: inside the folder of the chat.
fn shown_path(path: &str, dir: &Path) -> String {
    let path = Path::new(path);
    path.strip_prefix(dir).unwrap_or(path).to_string_lossy().into_owned()
}

/// `spawn_agent` for `spawnAgent`.
fn words(name: &str) -> String {
    let mut words = String::with_capacity(name.len() + 4);
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            words.push('_');
        }
        words.push(c.to_ascii_lowercase());
    }
    words
}

/// The arguments of a tool call in a few words: its plain values, in order.
fn plain_values(args: &Value) -> String {
    let values = args.as_object().into_iter().flat_map(|args| args.values());
    let plain = values.filter_map(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    });
    plain.collect::<Vec<_>>().join(" ")
}

/// The texts in the parts of a message or of a tool's result.
pub(crate) fn texts(parts: &Value) -> String {
    let parts = parts.as_array().into_iter().flatten();
    let texts: Vec<&str> = parts.filter_map(|part| part["text"].as_str()).collect();
    texts.join("\n")
}

fn joined(texts: &Value, between: &str) -> String {
    let texts = texts.as_array().into_iter().flatten();
    let texts: Vec<&str> = texts.filter_map(Value::as_str).collect();
    texts.join(between)
}

/// The sentence in an error: the provider's errors arrive as JSON in the text.
pub(crate) fn error_text(error: &Value) -> String {
    let text = error["message"].as_str().unwrap_or("").trim();
    let inner = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from));
    match inner.as_deref().unwrap_or(text) {
        "" => "Codex reported an error without a message.".to_string(),
        text => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of(item: Value) -> Item {
        row(&item, Path::new("/w"), &Own::default()).unwrap()
    }

    fn command(command: &str, more: Value) -> Item {
        let mut item = json!({ "type": "commandExecution", "id": "c", "command": command, "status": "completed" });
        item.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        of(item)
    }

    #[test]
    fn commands_are_named_by_what_they_do() {
        let named = |actions: Value| {
            let row = command("/bin/zsh -lc 'x y'", json!({ "commandActions": actions }));
            (row.tool.unwrap(), row.args.unwrap())
        };
        let read = json!({ "type": "read", "name": "a.rs", "path": "/w/src/a.rs" });
        let search = json!({ "type": "search", "query": "due", "path": "src" });
        assert_eq!(named(json!([read, read])).0, "read_file");
        assert_eq!(named(json!([read])).1, "src/a.rs");
        assert_eq!(named(json!([search])), ("search_code".into(), "due src".into()));
        for other in [
            json!([]),
            json!([read, search]),
            json!([{ "type": "listFiles", "path": "src" }]),
            json!([{ "type": "search", "query": null, "path": null }]),
        ] {
            assert_eq!(named(other), ("shell".into(), "x y".into()));
        }
    }

    #[test]
    fn a_command_says_how_it_went() {
        let ended = |status: &str, code: Value, output: Value| {
            let more = json!({ "status": status, "exitCode": code, "aggregatedOutput": output, "durationMs": 12 });
            let row = command("/bin/zsh -lc 'cargo test'", more);
            (row.output, row.ok, row.running, row.ms)
        };
        let said = |text: &str| Some(text.to_string());
        assert_eq!(ended("inProgress", json!(null), json!(null)), (None, true, true, 12));
        assert_eq!(
            ended("completed", json!(0), json!("fine\n")),
            (said("fine"), true, false, 12)
        );
        let failed = said("1 failed\nExit code 101");
        assert_eq!(
            ended("failed", json!(101), json!("1 failed\n")),
            (failed, false, false, 12)
        );
        assert_eq!(
            ended("failed", json!(-1), json!("half")),
            (said("half"), false, false, 12)
        );
        let refused = said("Not done: it was refused.");
        assert_eq!(ended("declined", json!(null), json!(null)), (refused, false, false, 12));
    }

    #[test]
    fn an_edit_has_its_files_and_one_diff() {
        let changes = json!([
            { "path": "/w/app.py", "kind": { "type": "update", "move_path": null },
              "diff": "@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n" },
            { "path": "/w/new.md", "kind": { "type": "add" }, "diff": "# Notes\n+ not a sign\n" },
            { "path": "/w/old.md", "kind": { "type": "delete" }, "diff": "gone\n" },
            { "path": "/w/x.rs", "kind": { "type": "update", "move_path": "/w/y.rs" },
              "diff": "@@ -1 +1 @@\n-x\n+y\n\n\nMoved to: /w/y.rs" },
        ]);
        let row = of(json!({ "type": "fileChange", "id": "e", "status": "completed", "changes": changes }));
        assert_eq!(
            (row.tool.as_deref(), row.args.as_deref()),
            (Some("edit"), Some("4 files"))
        );
        assert_eq!(
            row.files,
            [
                changed("app.py", "changed", 2, 1),
                changed("new.md", "added", 2, 0),
                changed("old.md", "deleted", 0, 1),
                changed("y.rs", "renamed", 1, 1),
            ]
        );
        let diff = "--- a/app.py\n+++ b/app.py\n@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n\
                    --- /dev/null\n+++ b/new.md\n@@ -0,0 +1,2 @@\n+# Notes\n++ not a sign\n\
                    --- a/old.md\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-gone\n\
                    --- a/x.rs\n+++ b/y.rs\n@@ -1 +1 @@\n-x\n+y";
        assert_eq!(row.output.as_deref(), Some(diff));
        let one = json!([{ "path": "/w/app.py", "kind": { "type": "update" }, "diff": "" }]);
        let one = of(json!({ "type": "fileChange", "id": "e", "status": "inProgress", "changes": one }));
        assert_eq!((one.args.as_deref(), one.running), (Some("app.py"), true));
        let long = json!([{ "path": "/w/l", "kind": { "type": "add" }, "diff": "x\n".repeat(20_000) }]);
        let long = of(json!({ "type": "fileChange", "id": "e", "status": "completed", "changes": long }));
        assert_eq!(long.files[0].added, 20_000, "counted before it is cut");
        assert!(long.output.unwrap().chars().count() < DIFF_SHOWN + 50);
    }

    #[test]
    fn what_was_said_comes_as_it_was() {
        let content = json!([{ "type": "text", "text": " Fix\nit " }, { "type": "localImage", "path": "/tmp/a.png" }]);
        let user = of(json!({ "type": "userMessage", "id": "u", "content": content }));
        assert_eq!((user.kind, user.text.as_str()), (Kind::User, " Fix\nit "));
        assert_eq!(user.images, ["/tmp/a.png"]);
        let reply = |answer: &str| json!({ "answer": answer, "question": "Delete it?", "questionItemId": "q" });
        let framed = |replies: Value| {
            let text = format!("<send_user_message_question_reply>\n{replies}\n</send_user_message_question_reply>");
            of(json!({ "type": "userMessage", "id": "u", "content": [{ "type": "text", "text": text }] })).text
        };
        assert_eq!(framed(json!([reply("No\nkeep it")])), "> Delete it?\n\nNo\nkeep it");
        assert_eq!(framed(json!(reply("Yes"))), "> Delete it?\n\nYes");
        assert!(
            framed(json!([{ "answer": 1 }])).starts_with("<send_user"),
            "nothing is lost"
        );
        let picture = json!([{ "type": "localImage", "path": "/tmp/a.png" }]);
        assert!(row(
            &json!({ "type": "userMessage", "id": "u", "content": picture }),
            Path::new("/w"),
            &Own::default()
        )
        .is_some());
        let asks = json!([{ "title": "Which one?", "options": ["a", "b"] }]);
        let model = of(json!({ "type": "agentMessage", "id": "m", "text": "Hm.", "questions": asks }));
        assert_eq!(model.text, "Hm.\n\nWhich one?\n- a\n- b");
        // As Codex 0.160.0 sends it.
        let text = "Which one?\n- a\n- b";
        let model = of(json!({ "type": "agentMessage", "id": "m", "text": text, "questions": asks }));
        assert_eq!(model.text, text);
        let thought = json!({ "type": "reasoning", "id": "r", "summary": ["One", "Two"], "content": ["secret"] });
        assert_eq!(of(thought).text, "One\n\nTwo");
    }

    #[test]
    fn tools_have_their_names_arguments_and_results() {
        let call = |server: &str, rest: Value| {
            let mut item = json!({ "type": "mcpToolCall", "id": "t", "server": server, "tool": "search_symbols",
                                   "status": "completed", "arguments": { "query": "due", "limit": 5, "deep": true } });
            item.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            of(item)
        };
        let found = json!({ "result": { "content": [{ "type": "text", "text": "3 found" }] }, "durationMs": 7 });
        let own = call("local_graph", found.clone());
        assert_eq!(own.tool.as_deref(), Some("search_symbols"));
        assert_eq!(
            (own.args.as_deref(), own.output.as_deref()),
            (Some("due 5"), Some("3 found"))
        );
        assert_eq!((own.ms, own.ok), (7, true));
        assert_eq!(call("github", found).tool.as_deref(), Some("github search_symbols"));
        let failed = call(
            "local_graph",
            json!({ "status": "failed", "error": { "message": "no graph" } }),
        );
        assert_eq!((failed.output.as_deref(), failed.ok), (Some("no graph"), false));
        let web = |item: Value| of(item).args.unwrap();
        assert_eq!(web(json!({ "type": "webSearch", "id": "w", "query": "gpui" })), "gpui");
        let open = json!({ "type": "webSearch", "id": "w", "query": "", "action": { "type": "openPage", "url": "https://a.b" } });
        assert_eq!(web(open), "https://a.b");
        let agent = of(json!({ "type": "collabAgentToolCall", "id": "a", "tool": "spawnAgent", "prompt": "Look" }));
        assert_eq!(
            (agent.tool.as_deref(), agent.args.as_deref()),
            (Some("spawn_agent"), Some("Look"))
        );
        let image = of(json!({ "type": "imageView", "id": "i", "path": "/w/a.png" }));
        assert_eq!(
            (image.tool.as_deref(), image.args.as_deref()),
            (Some("view_image"), Some("a.png"))
        );
    }

    #[test]
    fn an_agent_is_named_in_the_thread_it_works_for() {
        let mut item = json!({ "type": "subAgentActivity", "id": "s", "kind": "started",
                               "agentThreadId": "A", "agentPath": "/root/helper/reader" });
        assert_eq!(agents(&item), (vec!["A"], "helper/reader", true));
        let start = of(item.clone());
        assert_eq!(
            (start.tool.as_deref(), start.args.as_deref()),
            (Some("spawn_agent"), Some("helper/reader"))
        );
        // It was written to: no news for the reader, but it can work again.
        item["kind"] = json!("interacted");
        assert_eq!(agents(&item), (vec!["A"], "helper/reader", false));
        assert_eq!(row(&item, Path::new("/w"), &Own::default()), None);
        let older = json!({ "type": "collabAgentToolCall", "id": "s", "tool": "spawnAgent", "status": "completed",
                            "receiverThreadIds": ["A", "B"], "prompt": "look at the tests" });
        assert_eq!(agents(&older), (vec!["A", "B"], "look at the tests", true));
        let words = json!({ "type": "agentMessage", "id": "m", "text": "Done." });
        assert!(agents(&words).0.is_empty());
    }

    #[test]
    fn what_shows_nothing_has_no_row() {
        for item in [
            json!({ "type": "reasoning", "id": "r", "summary": [], "content": ["raw"] }),
            json!({ "type": "agentMessage", "id": "m", "text": " " }),
            json!({ "type": "hologram", "id": "x", "text": "new" }),
            json!({ "id": "no type" }),
            json!("text"),
            Value::Null,
        ] {
            assert_eq!(row(&item, Path::new("/w"), &Own::default()), None, "{item}");
        }
    }

    #[test]
    fn a_long_output_keeps_its_start_and_its_end() {
        let text = format!("start{}end\n", "ä".repeat(SHOWN));
        let short = shown(&text, SHOWN);
        assert!(short.starts_with("startä") && short.ends_with("äend"));
        assert!(short.contains("\n… 8 characters left out …\n"), "{short}");
        // The same, whether it comes at once or in pieces.
        for size in [1, 7, 999, 5_000] {
            let mut output = Output::default();
            let chars: Vec<char> = text.trim_end().chars().collect();
            for piece in chars.chunks(size) {
                output.push(&piece.iter().collect::<String>());
            }
            assert_eq!(output.shown(), short, "in pieces of {size}");
        }
        let mut much = Output::default();
        (0..100_000).for_each(|n| much.push(&format!("{n}\n")));
        assert!(much.shown().starts_with("0\n1\n") && much.shown().ends_with("\n99999"));
        assert!(much.end.len() < 20 * SHOWN, "memory stays bounded");
        let mut little = Output::default();
        little.push("a\n");
        assert_eq!(little.shown(), "a");
    }

    #[test]
    fn a_row_in_json() {
        let mut row = of(json!({ "type": "commandExecution", "id": "c", "command": "ls", "status": "completed" }));
        (row.seq, row.rev, row.at) = (3, 9, 1);
        let json = r#"{"seq":3,"rev":9,"at":1,"kind":"tool","text":"","tool":"shell","args":"ls","ms":0,"ok":true,"running":false}"#;
        assert_eq!(serde_json::to_string(&row).unwrap(), json);
        assert_eq!(
            error_text(&json!({ "message": "{\"error\":{\"message\":\"bad model\"}}" })),
            "bad model"
        );
        assert_eq!(error_text(&json!({ "message": " no credit\n" })), "no credit");
        assert!(error_text(&Value::Null).contains("without a message"));
    }
}
