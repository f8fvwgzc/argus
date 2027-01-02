//! Rewriting one OpenAI Responses request body.
//!
//! The body's `input` is the whole conversation as a list of items. This
//! module finds the two kinds of item the proxy acts on, the output of a tool
//! call and a message the user typed, and leaves every other item, and every
//! other field of the body, exactly as it was. Items that carry ids or
//! encrypted reasoning are never opened; tool calls, scripts and patches are
//! read, never changed.
//!
//! Each output is decided once per conversation and replayed byte for byte on
//! every later request ([`Session`]). What a decision may depend on beyond the
//! item itself (a pointer to an identical earlier copy, lines that stand in an
//! earlier output, a re-run sent whole after a shortened one) is read from the
//! earlier items of the request, which never change, so the same request always
//! gives the same bytes.

use crate::above::Above;
use crate::command::{
    is_read_only, names_raw, normalise, only_reads, patch_paths, purpose, script_edits, script_plan, Purpose,
    ScriptPlan,
};
use crate::enhance::can_follow;
use crate::is_own_prompt;
use crate::notes::behind::Edit;
use crate::notes::{self, Did, NewOutput, Step};
use crate::rules::{Mode, RuleId};
use crate::session::{
    output_key, producer_of, same_path, Before, CallView, Draft, Graph, ItemKind, Options, Printed, Session, Unknown,
    What,
};
use crate::shorten::RunStatus;
use crate::wrapped;
use argus_core::stable_id;
use regex::Regex;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// What a request said about itself, and what was changed in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Typed requests the prompt enhancer rewrote for the first time.
    pub prompts: Vec<crate::session::PromptRewrite>,
    /// Directory the agent works in, from the last environment context that
    /// names one: a conversation can go on in another folder.
    pub cwd: Option<String>,
    /// The one it began in.
    pub first_cwd: Option<String>,
    /// It has worked in more than one.
    pub moved: bool,
    /// Identifies the conversation across requests.
    pub conversation: Option<String>,
    pub model: Option<String>,
    /// The first message the user typed, cut to 200 chars.
    pub first_user_message: String,
    /// The first typed message as it was, trimmed and cut to 200 chars, even
    /// when context comes before the request. Names a conversation that has
    /// no cache key and no thread header, as it always did.
    pub first_user_raw: String,
    /// The same message cut to [`ROUTED_CHARS`], for the router: a task whose
    /// scope is named after its first 200 characters is routed by all of it.
    pub first_user_text: String,
    /// The first typed message is the prompt of a run that Argus itself started: of the issue
    /// board or for a team's workspace.
    pub own_run: bool,
    /// It is the prompt of a turn for a team's workspace.
    pub workspace_turn: bool,
    /// The request carries a conversation already under way: an item other
    /// than a user, developer or system message and the tools and settings
    /// that come with one (reasoning, a tool call or its output, a compaction
    /// item, an item reference), an assistant message, more than one typed
    /// message, Codex's compaction summary or a turn-aborted notice, or a
    /// `previous_response_id`. False only for a conversation's genuine first
    /// request.
    pub has_history: bool,
    /// Tool outputs replaced in this request (old and new decisions alike).
    pub outputs_replaced: usize,
    /// Context messages present in this request.
    pub contexts_present: usize,
    /// Tokens not sent in this request: over the items replaced in it and the
    /// outputs `argus wrap` shortened, the tokens before less the tokens after.
    pub removed_present: i64,
    /// Tokens Argus added that are present in this request: of the context
    /// items, of the templates around typed requests (less the words that were
    /// typed), and of the brief the board put into a message of it.
    pub added_present: i64,
    /// One hash per input item as the client sent it.
    pub client_hashes: Vec<u64>,
    /// One hash per client input item as forwarded, with the context item
    /// inserted right after it, if any.
    pub forwarded_hashes: Vec<u64>,
    /// Names of the tools called in the request, each once, in order.
    pub called_tools: Vec<String>,
    /// Names the `exec` scripts of the request call from code mode
    /// (`tools.<name>(...)`), each once, in order.
    pub code_mode_calls: Vec<String>,
    /// Items first decided in this request (outputs, pointers, contexts).
    pub new_decisions: usize,
    /// The input item at which this request's forwarded prefix differs from
    /// the previous request's while the client's does not: a cache break the
    /// proxy caused.
    pub proxy_break_item: Option<usize>,
    /// The first input item the client changed since the previous request.
    pub client_break_item: Option<usize>,
    /// The largest tool outputs new in this request (not in the previous
    /// request of the conversation), largest first, at most
    /// [`LARGEST_NEW_OUTPUTS`].
    pub largest_new_outputs: Vec<OutputFact>,
}

/// Outputs kept in [`Seen::largest_new_outputs`].
pub const LARGEST_NEW_OUTPUTS: usize = 3;

/// Characters of the first typed message the router reads: enough for a task
/// with its scope, while a pasted log does not make the search slow.
pub const ROUTED_CHARS: usize = 4000;

/// One tool output as a request trace shows it. No output text.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputFact {
    /// What produced it, cut to 120 characters: the shell command, the
    /// commands of a script, or the tool's name.
    pub command: String,
    /// Tokens of the output as the client sent it.
    pub tokens: usize,
    /// Argus sent something else in its place.
    pub shortened: bool,
}

/// A shell command a tool call ran, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ran {
    pub command: String,
    pub workdir: Option<String>,
}

/// An output smaller than this is cheaper to repeat than to point at.
pub(crate) const REPEAT_MIN_BYTES: usize = 2000;

const SHELLS: [&str; 6] = ["bash", "zsh", "sh", "/bin/bash", "/bin/zsh", "/bin/sh"];

/// Names of the function tools that run a shell command.
pub(crate) const SHELL_TOOLS: [&str; 6] = [
    "shell",
    "container.exec",
    "exec_command",
    "local_shell",
    "shell_command",
    "bash",
];

/// Codex tools that change no file (their handlers in codex-rs/core/src/tools/handlers).
const READ_ONLY_TOOLS: [&str; 6] = [
    "update_plan",
    "view_image",
    "list_mcp_resources",
    "list_mcp_resource_templates",
    "read_mcp_resource",
    "tool_search",
];

/// The command line of a shell-type tool call, from its arguments object.
/// Understands `{"command": ["bash", "-lc", "..."]}`, `{"command": "..."}`
/// and `{"cmd": "..."}`.
pub(crate) fn command_of(args: &Value) -> Option<Ran> {
    let workdir = ["workdir", "cwd", "working_directory"]
        .iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .map(str::to_string);
    let command = match args.get("command").or_else(|| args.get("cmd"))? {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let words: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [shell, flag, script] if SHELLS.contains(shell) && matches!(*flag, "-lc" | "-c") => script.to_string(),
                _ => words.join(" "),
            }
        }
        _ => return None,
    };
    Some(Ran { command, workdir })
}

/// The text of a message item: its `input_text` parts joined.
fn message_text(item: &Value) -> Option<String> {
    match item.get("content")? {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| p.get("type").and_then(Value::as_str) == Some("input_text"))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}

/// Wrappers the agent puts around context it adds as user messages, lower-cased.
/// The last is how Codex opens the summary it writes when it compacts a
/// conversation (codex-rs/prompts/templates/compact/summary_prefix.md).
const INJECTED_STARTS: [&str; 10] = [
    "# agents.md instructions",
    "<environment_context>",
    "<turn_aborted>",
    "<user_shell_command>",
    "<subagent_notification>",
    "<codex_internal_context",
    "<external_",
    "<argus_context>",
    "<lge_context>",
    "another language model started to solve this problem and produced a summary",
];

/// True when a user-role message was written by the agent, not typed by the
/// person: environment context, instructions, notices. The agent says so in
/// the item's metadata when it sends one; otherwise the known wrappers decide,
/// and any other message that opens with a tag is treated as not typed.
fn is_injected(item: &Value, text: &str) -> bool {
    let kinds = item
        .get("internal_chat_message_metadata_passthrough")
        .and_then(|m| m.get("content_item_kinds"))
        .and_then(Value::as_array);
    if let Some(kinds) = kinds.filter(|k| !k.is_empty()) {
        return !kinds.iter().filter_map(Value::as_str).any(|k| k.starts_with("user."));
    }
    let t = text.trim_start().to_ascii_lowercase();
    INJECTED_STARTS.iter().any(|m| t.starts_with(m)) || t.starts_with('<')
}

/// The heading Codex puts between the context it adds in front of a message
/// (the IDE's open files and selection, referenced chats) and what the user
/// typed.
const REQUEST_HEADING: &str = "## My request for Codex:";

/// What the user asked, in a typed message that starts with context: the text
/// after the first `## My request for Codex:` line, trimmed. A message that
/// does not start with a `#` heading, or has no such line, is returned as it
/// is; one with nothing after the heading (a message of attachments only)
/// gives an empty string.
pub fn request_text(text: &str) -> Cow<'_, str> {
    // The harness's labels around an attached image (or audio clip) are lines
    // of their own in the joined text: they name a path, and say nothing about the task.
    let labelled = text.contains("<image") || text.contains("</image>") || text.contains("<audio");
    let stripped: Cow<'_, str> = if labelled {
        let is_label = |line: &str| {
            let l = line.trim();
            l == "</image>"
                || l == "<image>"
                || l.starts_with("<image name=")
                || l.starts_with("<audio")
                || l == "</audio>"
        };
        if text.lines().any(is_label) {
            Cow::Owned(text.lines().filter(|l| !is_label(l)).collect::<Vec<_>>().join("\n"))
        } else {
            Cow::Borrowed(text)
        }
    } else {
        Cow::Borrowed(text)
    };
    let t = stripped.trim_start();
    if !t.starts_with('#') {
        return stripped;
    }
    let mut at = 0;
    for line in t.split_inclusive('\n') {
        if line.starts_with(REQUEST_HEADING) {
            return Cow::Owned(t[at + REQUEST_HEADING.len()..].trim().to_string());
        }
        at += line.len();
    }
    stripped
}

/// Kinds of the parts a person wrote or attached. Codex calls more things `user.`: what a
/// person did elsewhere, told in words of its own.
const OWN_KINDS: [&str; 3] = ["user.text", "user.image", "user.audio"];

/// How the text begins that Codex sends for `/init`.
const INIT: &str = "Generate a file named AGENTS.md that serves as a contributor guide for this repository.";
/// How the text begins that Codex sends when a plan is accepted "with a cleared context": with the
/// plan behind it (0.160.0), or with the file it is in (0.180.0).
const PLAN_BELOW: &str = "A previous agent produced the plan below to accomplish the user's task.";
const PLAN_IN_A_FILE: &str = "Read the approved plan at ";
/// What a conversation is about that begins with such a file, which is not read here.
const PLANNED: &str = "The approved plan";
/// What `codex exec` writes between its prompt and the text that was piped into it.
const PIPED: &str = "\n\n<stdin>\n";

/// The person's words in a message that Codex wrote a frame of its own around: the goal
/// they set, the task they scheduled. Empty when they ask for nothing with it, as with
/// their answer to a question of the model. Of a text that is all Codex's own (`/init`, a plan
/// they accepted), what it asks for. `None` for any other message. `request` is its
/// [`request_text`].
///
/// Models know such a message as it is, so the enhancer leaves it alone.
fn in_a_frame<'a>(item: &Value, request: &'a str) -> Option<Cow<'a, str>> {
    let framed = request.trim_start();
    if framed.starts_with(INIT) {
        return Some(Cow::Borrowed(INIT));
    }
    if framed.starts_with(PLAN_BELOW) {
        return Some(Cow::Borrowed(framed.split_once("\n\n").map_or("", |(_, plan)| plan)));
    }
    if is_a_plan_in_a_file(framed) {
        return Some(Cow::Borrowed(""));
    }
    // Somebody else's text is most of it, and the rules in it are not the person's. What to look
    // for is in both.
    if framed.contains(PIPED) && framed.trim_end().ends_with("\n</stdin>") {
        return Some(Cow::Borrowed(request));
    }
    if framed.starts_with("<codex_internal_context source=\"user_goal\">") {
        let goal = framed
            .lines()
            .find_map(|line| line.strip_prefix("User set the goal: "))
            .and_then(|goal| serde_json::from_str::<String>(goal.trim()).ok());
        return Some(Cow::Owned(goal.unwrap_or_default()));
    }
    if framed.starts_with("<heartbeat>") {
        let task = framed
            .split_once("<instructions>")
            .and_then(|(_, rest)| rest.rsplit_once("</instructions>"));
        return Some(Cow::Borrowed(task.map_or("", |(task, _)| task.trim())));
    }
    let mut kinds = item
        .get("internal_chat_message_metadata_passthrough")
        .and_then(|m| m.get("content_item_kinds"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .peekable();
    let told_by_codex = kinds.peek().is_some() && !kinds.any(|kind| OWN_KINDS.contains(&kind));
    (told_by_codex || framed.starts_with("<send_user_message_question_reply>")).then_some(Cow::Borrowed(""))
}

fn is_a_plan_in_a_file(framed: &str) -> bool {
    framed.starts_with(PLAN_IN_A_FILE) && framed.trim_end().ends_with(" and implement it.")
}

/// What the user asked with the typed message `item`, whose text is `text`: its
/// [`request_text`], without the frame that Codex or the board wrote around it.
fn asked<'a>(item: &Value, text: &'a str) -> Cow<'a, str> {
    // What teammates wrote is a part of it, and can have the marks of a frame in it.
    if argus_mate::is_mate_prompt(text) {
        return Cow::Borrowed(text);
    }
    let request = request_text(text);
    let words = in_a_frame(item, &request).map(Cow::into_owned);
    match words.or_else(|| argus_board::message_in(&request).map(str::to_string)) {
        Some(words) => Cow::Owned(words),
        None => request,
    }
}

/// True when Codex is in its Plan mode behind `items`, by the last thing it said about the
/// mode. The model changes nothing there, and it plans in an order and a form that Codex
/// sets: a template that asks for a change and for a report of it would contradict them.
pub(crate) fn in_plan_mode(items: &[Value]) -> bool {
    let plans = |item: &Value| {
        let role = item.get("role").and_then(Value::as_str);
        let text = message_text(item).filter(|_| role == Some("developer"))?;
        let (_, mode) = text.rsplit_once("<collaboration_mode>")?;
        Some(mode.trim_start().to_ascii_lowercase().starts_with("# plan mode"))
    };
    items.iter().rev().find_map(plans).unwrap_or(false)
}

/// Whether a message of several lines begins with a margin, as pasted code does: in a template
/// its first line would lose it.
fn begins_with_code(text: &str) -> bool {
    let first = text.trim_start();
    let margin = text[..text.len() - first.len()].rsplit('\n').next();
    margin.is_some_and(|margin| !margin.is_empty()) && first.trim_end().contains('\n')
}

/// The text of a message the user typed, or `None` for any other item.
fn typed_text(item: &Value) -> Option<String> {
    if item.get("type").and_then(Value::as_str) != Some("message")
        || item.get("role").and_then(Value::as_str) != Some("user")
    {
        return None;
    }
    message_text(item).filter(|t| !is_injected(item, t))
}

/// What the messages before this one say about skills: Codex's list, and the few Argus named.
fn skills_told(items: &[Value]) -> String {
    let told = |text: &String| text.contains("<skills_instructions>") || text.contains("<skills_that_may_fit>");
    let texts: Vec<String> = items.iter().filter_map(message_text).filter(told).collect();
    texts.join("\n")
}

/// `body` of a request that goes to a model of this computer, with the skills that fit behind
/// each message someone typed. Nobody keeps a record of such a conversation, so each message is
/// decided in every request, the same way as before ([`argus_skills::Registry::once`]).
pub(crate) fn name_skills(body: &mut Value, registry: &argus_skills::Registry, folder: Option<&str>, thread: &str) {
    let Some(items) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let mut first = true;
    for at in 0..items.len() {
        let Some(text) = typed_text(&items[at]) else {
            continue;
        };
        let request = request_text(&text).trim().to_string();
        let plans = in_plan_mode(&items[..at]);
        if !plans
            && can_follow(&request)
            && holds_request(&items[at], &request)
            && in_a_frame(&items[at], &request).is_none()
        {
            let (before, rest) = items.split_at_mut(at);
            let key = hash_of(&[
                &Value::from(thread),
                &Value::from(at as u64),
                &Value::from(text.as_str()),
            ]);
            let folder = folder.map(std::path::Path::new);
            let skills = registry.once(key, || {
                registry.for_message(folder, &request, first, &skills_told(before))
            });
            if let Some(skills) = skills {
                replace_request(&mut rest[0], &request, &format!("{request}\n\n{skills}"));
            }
        }
        first = false;
    }
}

/// The input text parts of a user message (a string content is one part).
fn text_parts(item: &mut Value) -> Vec<&mut Value> {
    match item.get_mut("content") {
        Some(v @ Value::String(_)) => vec![v],
        Some(Value::Array(parts)) => parts
            .iter_mut()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("input_text"))
            .filter_map(|p| p.get_mut("text"))
            .collect(),
        _ => Vec::new(),
    }
}

/// True when one text part of the message holds `request` as written.
fn holds_request(item: &Value, request: &str) -> bool {
    let mut item = item.clone();
    text_parts(&mut item)
        .iter()
        .any(|t| t.as_str().is_some_and(|t| t.contains(request)))
}

/// `request` replaced by `sent` in the last text part that holds it. Returns
/// that part as it was and as it is now.
fn replace_request(item: &mut Value, request: &str, sent: &str) -> Option<(String, String)> {
    for part in text_parts(item).into_iter().rev() {
        if let Some(text) = part.as_str() {
            if let Some(at) = text.rfind(request) {
                let typed = text.to_string();
                let new = format!("{}{}{}", &text[..at], sent, &text[at + request.len()..]);
                *part = Value::String(new.clone());
                return Some((typed, new));
            }
        }
    }
    None
}

/// True when `path` is named in one of `items` before a message: in a tool
/// call's arguments, in a tool's output, or in context Argus added.
fn mentioned_in(items: &[Value], path: &str) -> bool {
    let named = |text: &str| crate::session::mentions(text, path);
    items
        .iter()
        .any(|item| match item.get("type").and_then(Value::as_str).unwrap_or("") {
            "function_call" => item.get("arguments").and_then(Value::as_str).is_some_and(named),
            "custom_tool_call" => item.get("input").and_then(Value::as_str).is_some_and(named),
            "local_shell_call" => item.get("action").is_some_and(|a| named(&a.to_string())),
            _ if is_output(item) => match item.get("output") {
                Some(Value::String(text)) => named(text),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .any(named),
                _ => false,
            },
            "message" if item.get("role").and_then(Value::as_str) == Some("user") => {
                message_text(item).is_some_and(|t| crate::session::context_in(&t).is_some() && named(&t))
            }
            _ => false,
        })
}

/// How Codex's environment context opens, lower-cased.
const ENVIRONMENT_CONTEXT: &str = "<environment_context>";

/// How the summary Codex writes when it compacts a conversation opens, and its
/// notice of an interrupted turn, lower-cased: an injected message that only
/// a conversation already under way carries.
const HISTORY_STARTS: [&str; 2] = [
    "another language model started to solve this problem and produced a summary",
    "<turn_aborted>",
];

/// The texts of a message item one by one: its `input_text` parts, or its
/// string content.
fn message_parts(item: &Value) -> Vec<&str> {
    match item.get("content") {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("input_text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    }
}

/// The working folder of Codex's environment context, read only from a part
/// that is one (Codex sends it as its own part, after AGENTS.md): a `<cwd>`
/// quoted in a typed message or a pasted log never counts.
fn environment_cwd(item: &Value) -> Option<String> {
    message_parts(item).into_iter().find_map(|part| {
        let trimmed = part.trim_start();
        let opens = trimmed
            .get(..ENVIRONMENT_CONTEXT.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(ENVIRONMENT_CONTEXT));
        opens.then(|| tag(trimmed, "cwd").map(str::to_string)).flatten()
    })
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim())
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

/// One exec result Codex printed as a JSON line in a code-mode part
/// (`{"chunk_id":..,"wall_time_seconds":..,"exit_code":..,"output":".."}`),
/// split around the bytes of its `output` string token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExecLine {
    /// The line's bytes before the `output` string token, and after it.
    prefix: String,
    suffix: String,
    /// The decoded `output`.
    pub output: String,
    pub status: RunStatus,
}

/// A tool output string split into what frames it and the command's own text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Framed {
    /// `prefix` + text. The prefix is the agent's status lines ending in
    /// `Output:` (exit code, wall time, chunk id), or empty.
    Plain {
        prefix: String,
        text: String,
        status: RunStatus,
    },
    /// A JSON object whose `output` field is the text.
    Json {
        object: Value,
        text: String,
        status: RunStatus,
    },
    /// Code mode: a script printed whole exec results, one JSON object per
    /// line, after `head` (Codex's truncation note, other printed lines).
    /// Each line is kept as it was, with its exec result when the line can be
    /// rewritten exactly.
    JsonLines {
        head: String,
        lines: Vec<(String, Option<ExecLine>)>,
    },
}

/// The status the prefix lines of a plain frame give.
fn plain_status(prefix: &str) -> RunStatus {
    static EXIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:Exit code: |Process exited with code )(-?\d+)$").expect("valid regex"));
    static RUNNING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:Process running with session ID \S+|Script running with cell ID \S+)$").expect("valid regex")
    });
    let mut status = RunStatus::default();
    for line in prefix.lines() {
        if let Some(c) = EXIT.captures(line) {
            status.exit = c[1].parse().ok();
        } else if RUNNING.is_match(line) {
            status.running = true;
        }
    }
    status
}

/// Keys of the object `tools.exec_command` returns in code mode
/// (codex-rs/core/src/tools/context.rs, `UnifiedExecCodeModeResult`).
const EXEC_KEYS: [&str; 6] = [
    "chunk_id",
    "wall_time_seconds",
    "exit_code",
    "session_id",
    "original_token_count",
    "output",
];

/// The end (exclusive) of the JSON string token that starts at `i`.
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'"' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// The end (exclusive) of the JSON value that starts at `i`.
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => string_end(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = string_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => Some(
            (i..b.len())
                .find(|&j| matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'))
                .unwrap_or(b.len()),
        ),
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// The byte spans of the values of a JSON object's top-level keys, in order.
/// `None` when `s` is not exactly one JSON object.
pub(crate) fn top_level_spans(s: &str) -> Option<Vec<(String, std::ops::Range<usize>)>> {
    let b = s.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws(b, i + 1);
    let mut out = Vec::new();
    if b.get(i) == Some(&b'}') {
        return (skip_ws(b, i + 1) == b.len()).then_some(out);
    }
    loop {
        let key_end = string_end(b, i)?;
        let key: String = serde_json::from_str(&s[i..key_end]).ok()?;
        i = skip_ws(b, key_end);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        let end = value_end(b, i)?;
        out.push((key, i..end));
        i = skip_ws(b, end);
        match b.get(i) {
            Some(b',') => i = skip_ws(b, i + 1),
            Some(b'}') => {
                i += 1;
                break;
            }
            _ => return None,
        }
    }
    (skip_ws(b, i) == b.len()).then_some(out)
}

/// The byte spans of the elements of a JSON array, in order. `None` when `s` is
/// not exactly one JSON array.
pub(crate) fn element_spans(s: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let b = s.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws(b, i + 1);
    let mut out = Vec::new();
    if b.get(i) == Some(&b']') {
        return (skip_ws(b, i + 1) == b.len()).then_some(out);
    }
    loop {
        let end = value_end(b, i)?;
        out.push(i..end);
        i = skip_ws(b, end);
        match b.get(i) {
            Some(b',') => i = skip_ws(b, i + 1),
            Some(b']') => break,
            _ => return None,
        }
    }
    (skip_ws(b, i + 1) == b.len()).then_some(out)
}

/// A line that is an exec result printed as JSON: it starts with `{"`, ends
/// with `}`, and is one object with a string `output`, an `exit_code` or
/// `chunk_id`, and no key the exec result does not have. The inner result is
/// given when the `output` token re-encodes to exactly its bytes; otherwise
/// the line must be left alone.
fn exec_line(line: &str) -> Option<Option<ExecLine>> {
    if !line.starts_with("{\"") || !line.ends_with('}') {
        return None;
    }
    let object: serde_json::Map<String, Value> = serde_json::from_str(line).ok()?;
    let output = object.get("output")?.as_str()?;
    if !(object.contains_key("exit_code") || object.contains_key("chunk_id"))
        || object.keys().any(|k| !EXEC_KEYS.contains(&k.as_str()))
    {
        return None;
    }
    let exit = object.get("exit_code").and_then(Value::as_i64);
    let status = RunStatus {
        exit: exit.and_then(|e| i32::try_from(e).ok()),
        running: exit.is_none() && object.get("session_id").is_some_and(|s| !s.is_null()),
        masked: false,
    };
    let exact = || {
        let spans = top_level_spans(line)?;
        let mut outputs = spans.iter().filter(|(k, _)| k == "output");
        let (_, span) = outputs.next()?;
        if outputs.next().is_some() {
            return None;
        }
        let token = &line[span.clone()];
        let decoded: String = serde_json::from_str(token).ok()?;
        (decoded == output && serde_json::to_string(&decoded).ok()? == token).then(|| ExecLine {
            prefix: line[..span.start].to_string(),
            suffix: line[span.end..].to_string(),
            output: decoded,
            status,
        })
    };
    Some(exact())
}

/// Split a tool output into its frame and its text. `json_lines`: the text is
/// a code-mode part a script printed, which may hold whole exec results as
/// JSON lines.
pub(crate) fn unframe(raw: &str, json_lines: bool) -> Framed {
    if json_lines {
        let mut at = 0usize;
        let mut first = None;
        for line in raw.split('\n') {
            if exec_line(line).is_some() {
                first = Some(at);
                break;
            }
            at += line.len() + 1;
        }
        if let Some(start) = first {
            let lines = raw[start..]
                .split('\n')
                .map(|l| (l.to_string(), exec_line(l).flatten()))
                .collect();
            return Framed::JsonLines {
                head: raw[..start].to_string(),
                lines,
            };
        }
    }
    if raw.trim_start().starts_with('{') {
        if let Ok(object) = serde_json::from_str::<Value>(raw) {
            if let Some(text) = object.get("output").and_then(Value::as_str) {
                let text = text.to_string();
                let exit = object
                    .get("metadata")
                    .and_then(|m| m.get("exit_code"))
                    .and_then(Value::as_i64)
                    .and_then(|e| i32::try_from(e).ok());
                return Framed::Json {
                    object,
                    text,
                    status: RunStatus {
                        exit,
                        running: false,
                        masked: false,
                    },
                };
            }
        }
    }
    // The agent frames a command's text with a few status lines that end in
    // `Output:` (exit code, wall time, chunk id, a truncation warning).
    if let Some(at) = raw.find("\nOutput:\n") {
        if at < 600 && raw[..at].contains("Wall time") {
            let cut = at + "\nOutput:\n".len();
            return Framed::Plain {
                prefix: raw[..cut].to_string(),
                text: raw[cut..].to_string(),
                status: plain_status(&raw[..at]),
            };
        }
    }
    Framed::Plain {
        prefix: String::new(),
        text: raw.to_string(),
        status: RunStatus::default(),
    }
}

/// A plain or JSON frame with its text replaced.
fn reframe(framed: Framed, new_text: String) -> String {
    match framed {
        Framed::Plain { prefix, .. } => prefix + &new_text,
        Framed::Json { mut object, .. } => {
            object["output"] = Value::String(new_text);
            object.to_string()
        }
        Framed::JsonLines { .. } => new_text,
    }
}

/// JSON lines put back together, each rewritten line's new output spliced
/// between its original prefix and suffix bytes.
fn rejoin(head: &str, lines: &[(String, Option<ExecLine>)], new: &[Option<String>]) -> String {
    let mut out = String::from(head);
    for (k, (raw, exec)) in lines.iter().enumerate() {
        if k > 0 {
            out.push('\n');
        }
        match (exec, new.get(k).and_then(Option::as_ref)) {
            (Some(e), Some(text)) => {
                out.push_str(&e.prefix);
                out.push_str(&serde_json::to_string(text).unwrap_or_default());
                out.push_str(&e.suffix);
            }
            _ => out.push_str(raw),
        }
    }
    out
}

/// The extra item that carries graph context, right after the user's message
/// or, with the role `developer`, after a tool output.
fn context_item(role: &str, text: &str) -> Value {
    json!({ "type": "message", "role": role, "content": [{ "type": "input_text", "text": text }] })
}

/// The status part a code-mode script's result starts with
/// (`Script completed\nWall time 0.1 seconds\nOutput:\n`; codex-rs/core/src/tools/code_mode/output.rs).
fn is_script_header(part: &Value) -> bool {
    part.get("type").and_then(Value::as_str) == Some("input_text")
        && part
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(is_script_header_text)
}

/// The text of a code-mode status part.
pub(crate) fn is_script_header_text(t: &str) -> bool {
    t.len() < 600 && t.contains("Wall time") && t.trim_end().ends_with("Output:")
}

/// The status of what a script printed so far: still running when Codex
/// returned before the script finished.
fn script_status(header: &Value) -> RunStatus {
    let text = header.get("text").and_then(Value::as_str).unwrap_or("");
    RunStatus {
        exit: None,
        running: text.starts_with("Script running"),
        masked: false,
    }
}

/// A hash of an input item as JSON, as 16 hex characters of its content hash.
fn hash_of(parts: &[&Value]) -> u64 {
    let mut bytes = Vec::new();
    for v in parts {
        bytes.extend_from_slice(serde_json::to_string(v).unwrap_or_default().as_bytes());
        bytes.push(b'\n');
    }
    short_hash(&bytes)
}

fn short_hash(bytes: &[u8]) -> u64 {
    u64::from_str_radix(&argus_core::content_hash(bytes)[..16], 16).unwrap_or(0)
}

/// What Codex keeps for itself about an item. The model never sees it, and the
/// first items of a copied conversation get a new `id`.
const OF_THE_CLIENT: [&str; 2] = ["id", "internal_chat_message_metadata_passthrough"];

/// The hash of an input item by what the model gets of it (`without_ids`), or
/// as older versions took it, with everything the client wrote.
fn item_hash(item: &Value, without_ids: bool) -> u64 {
    let Some(fields) = item.as_object().filter(|_| without_ids) else {
        return hash_of(&[item]);
    };
    let mut bytes = Vec::new();
    for (name, value) in fields
        .iter()
        .filter(|(name, _)| !OF_THE_CLIENT.contains(&name.as_str()))
    {
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(b'\n');
        bytes.extend_from_slice(serde_json::to_string(value).unwrap_or_default().as_bytes());
        bytes.push(b'\n');
    }
    short_hash(&bytes)
}

/// One hash per input item of a request body, as the client sent it: what
/// [`Seen::client_hashes`] holds after [`transform`]. `without_ids`: as the
/// conversation it is compared with takes them ([`crate::session::Ledger::without_ids`]).
pub fn client_hashes(body: &Value, without_ids: bool) -> Vec<u64> {
    body.get("input")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(|item| item_hash(item, without_ids)).collect())
        .unwrap_or_default()
}

/// Where a request's typed part starts, and what no other conversation has: the
/// index of its first typed message, and of the first item of a turn the model
/// answered that tells it from others (the number of items when there is none).
pub fn opening(body: &Value) -> (usize, usize) {
    let items = body
        .get("input")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let first = |of: &dyn Fn(&Value) -> bool| items.iter().position(of).unwrap_or(items.len());
    (first(&|item| typed_text(item).is_some()), first(&tells_from_others))
}

/// True for an item of an answered turn that two conversations with the same
/// first words do not both have by chance, as they can have the same short answer
/// or the notice of an interrupted turn: one with the id of a call or what only the
/// provider reads, a summary, or an answer of more than a line or two.
fn tells_from_others(item: &Value) -> bool {
    const LONG: usize = 200;
    let has = |name: &str| {
        item.get(name)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    has("call_id")
        || has("encrypted_content")
        || match item_kind(item).what {
            What::Summary => true,
            What::Assistant => item
                .get("content")
                .is_some_and(|content| content.to_string().len() >= LONG),
            _ => false,
        }
}

/// True when a request brings something that someone typed, or the summary that a compaction left:
/// what Argus adds to either is decided in this request alone.
pub fn opens_a_turn(body: &Value) -> bool {
    let Some(items) = body.get("input").and_then(Value::as_array) else {
        return false;
    };
    let answered = items.iter().rposition(of_an_earlier_turn);
    let new = &items[answered.map_or(0, |last| last + 1)..];
    let is_summary = |at: usize| item_kind(&items[at]).what == What::Summary;
    new.iter().any(|item| typed_text(item).is_some()) || answered.is_some_and(is_summary)
}

/// How many items stand before the last typed message of a request.
pub fn before_last_typed(body: &Value) -> usize {
    body.get("input")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().rposition(|item| typed_text(item).is_some()))
        .unwrap_or(0)
}

/// True when the message opens like the summary a compaction leaves, or like
/// the notice of an interrupted turn: only a conversation under way has one.
fn history_notice(text: &str) -> bool {
    let lower = text.trim_start().to_ascii_lowercase();
    HISTORY_STARTS.iter().any(|start| lower.starts_with(start))
}

/// The output of a tool call.
fn is_output(item: &Value) -> bool {
    let kind = item.get("type").and_then(Value::as_str);
    matches!(
        kind,
        Some("function_call_output" | "custom_tool_call_output" | "local_shell_call_output")
    ) && !is_client_context(item)
}

/// What the client itself adds to a turn, as a selection or a goal. Newer versions of
/// Codex send it as the output of a function that nobody called: it names no call. It is
/// context, like a developer message.
fn is_client_context(item: &Value) -> bool {
    let has = |field: &str| item.get(field).and_then(Value::as_str).unwrap_or("");
    has("type") == "function_call_output" && has("call_id").is_empty()
}

/// The type of the item that changes the settings of a conversation from its place
/// on: newer versions of Codex send the reasoning effort in one, behind the typed
/// message it came with, from the first request on.
const CONFIGURATION_UPDATE: &str = "configuration_update";

/// The reasoning effort the last [`CONFIGURATION_UPDATE`] of a request sets. The
/// request's own `reasoning.effort` then keeps the value it had first, for the
/// provider's cache.
pub fn updated_effort(body: &Value) -> Option<&str> {
    let items = body.get("input")?.as_array()?.iter().rev();
    let mut updates = items.filter(|item| item.get("type").and_then(Value::as_str) == Some(CONFIGURATION_UPDATE));
    updates.find_map(|update| update.get("reasoning")?.get("effort")?.as_str())
}

/// The reasoning effort the model answers a request with, where it names one,
/// as Codex shows it: its "persistent" is "disabled" in a request
/// (codex-rs/protocol/src/openai_models/reasoning_effort.rs).
pub fn effort(body: &Value) -> Option<&str> {
    let effort = updated_effort(body).or_else(|| body.get("reasoning")?.get("effort")?.as_str())?;
    Some(if effort == "disabled" { "persistent" } else { effort })
}

/// True for an item that only a turn the model already answered leaves in a
/// request: anything but a user, developer or system message, the tools,
/// settings and context that come with one, and Codex's own notices of such a turn.
fn of_an_earlier_turn(item: &Value) -> bool {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("message");
    let role = item.get("role").and_then(Value::as_str).unwrap_or("");
    match (kind, role) {
        ("message", "user") => message_text(item).is_some_and(|t| is_injected(item, &t) && history_notice(&t)),
        ("message", "developer" | "system") | ("additional_tools" | CONFIGURATION_UPDATE, _) => false,
        _ => !is_client_context(item),
    }
}

/// What an input item is, for the cause of a cache break.
fn item_kind(item: &Value) -> ItemKind {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("message");
    let role = item.get("role").and_then(Value::as_str).unwrap_or("");
    let what = match (kind, role) {
        ("message", "user") => match message_text(item) {
            Some(text) if !is_injected(item, &text) => What::Typed,
            Some(text) if text.trim_start().to_ascii_lowercase().starts_with(HISTORY_STARTS[0]) => What::Summary,
            _ => What::Context,
        },
        ("message", "assistant") => What::Assistant,
        ("message", _) => What::Context,
        ("reasoning", _) => What::Reasoning,
        (k, _) if k.contains("compaction") => What::Summary,
        _ if is_client_context(item) => What::Context,
        (k, _) if k.ends_with("_output") => What::Output,
        (k, _) if k.ends_with("_call") => What::Call,
        _ => What::Other,
    };
    let parts = |field: &str| item.get(field).and_then(Value::as_array).into_iter().flatten();
    let images: Vec<&Value> = parts("content")
        .chain(parts("output"))
        .filter(|part| {
            part.get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("image"))
        })
        .collect();
    ItemKind {
        what,
        image: if images.is_empty() { 0 } else { hash_of(&images) },
        text: match what {
            What::Typed => hash_of(&[&Value::from(message_text(item))]),
            _ => 0,
        },
    }
}

/// For each input item, a hash of the client's items up to and including it:
/// the same value in two requests means the same items up to there.
fn prefix_hashes(client: &[u64]) -> Vec<u64> {
    let mut acc = 0u64;
    client
        .iter()
        .map(|h| {
            let mut bytes = acc.to_le_bytes().to_vec();
            bytes.extend_from_slice(&h.to_le_bytes());
            acc = short_hash(&bytes);
            acc
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The calls of a request
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum CallKind {
    /// A shell command.
    Shell(Ran),
    /// A code-mode script; its plan when what it runs is certain.
    Script { plan: Option<ScriptPlan>, edits: bool },
    /// `apply_patch`, with the paths it names.
    Patch(Vec<String>),
    /// Any other tool, by its name (`write_stdin` included).
    Tool(String),
}

#[derive(Debug, Clone)]
struct Call {
    /// Its place among the request's items.
    at: usize,
    call_id: String,
    name: String,
    kind: CallKind,
    /// It may have changed files.
    edit: bool,
    /// Where Codex cuts what it prints.
    cut: wrapped::Cut,
    /// It reads a file `argus wrap` keeps a whole output in.
    opens_kept: bool,
    /// It asks for the output whole with `ARGUS_RAW=1`, or goes on with one that
    /// did: what it prints is sent so.
    raw: bool,
    /// It takes a command, so it can be asked that way.
    takes_command: bool,
    /// What it says of the commands whose output it gives: its command, its
    /// script, or the line it types for one that ran on. Empty for other tools.
    said: String,
    /// The calls that started what it goes on with, or typed something into it.
    goes_on: Vec<usize>,
}

/// The commands and scripts that ran on when their call answered, by the number
/// the answer gives: a later `write_stdin` or `wait` names it, and gets the rest.
#[derive(Debug, Default)]
struct RunOn {
    /// Those run with `ARGUS_RAW=1`.
    raw: HashSet<String>,
    /// Sessions of a shell in which the last line typed asks for it.
    typed: HashSet<String>,
    /// The calls each was started by and went on with.
    calls: HashMap<String, Vec<usize>>,
}

impl RunOn {
    /// Reads the answer `output` of `call`, the request's call number `at`.
    fn answered(&mut self, output: &Value, call: &Call, at: usize) {
        // As Codex gives it: a cell's number is `3`, or `g2:3`.
        static GIVEN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?:Process|Script) running with (session|cell) ID ([\w:]+)"#).expect("valid regex")
        });
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").expect("valid regex"));
        for text in wrapped::texts(output) {
            let given = GIVEN.captures(&text[..text.floor_char_boundary(300)]);
            let given = given.map(|n| format!("{} {}", &n[1], &n[2]));
            if let Some(id) = &given {
                let calls = call.goes_on.iter().copied().chain([at]);
                self.calls.insert(id.clone(), calls.collect());
            }
            if !call.raw {
                // The number may have been a raw one's before.
                given.map(|id| self.raw.remove(&id));
                continue;
            }
            self.raw.extend(given);
            // A script prints the number of a session in its own words: any may be one. What it
            // prints after it ran on is what a `wait` gives.
            if matches!(call.kind, CallKind::Script { .. }) || call.name == "wait" {
                let numbers = NUMBER.find_iter(text);
                self.raw.extend(numbers.map(|n| format!("session {}", n.as_str())));
            }
        }
    }

    /// What a call with these arguments goes on with.
    fn named(args: &Value) -> Option<String> {
        let named = [("session", "session_id"), ("cell", "cell_id")];
        named.iter().find_map(|(kind, key)| {
            let id = args[*key].as_str().map(String::from);
            let id = id.or_else(|| args[*key].as_u64().map(|n| n.to_string()))?;
            Some(format!("{kind} {id}"))
        })
    }

    /// The calls before number `at` that say what it prints: it goes on with what
    /// they started. Empty when none of them is in the request.
    fn goes_on_with(&mut self, args: &Value, at: usize) -> Vec<usize> {
        let calls = Self::named(args).and_then(|id| self.calls.get_mut(&id));
        calls.map_or_else(Vec::new, |calls| {
            let before = calls.clone();
            calls.push(at);
            before
        })
    }

    /// Whether what a call with these arguments prints comes from a raw one.
    fn goes_on_raw(&mut self, args: &Value) -> bool {
        let Some(id) = Self::named(args) else { return false };
        let typed = args["chars"].as_str().unwrap_or_default();
        if names_raw(typed) {
            self.typed.insert(id.clone());
        } else if typed.contains(['\n', '\r']) && !typed.trim().is_empty() {
            self.typed.remove(&id);
        }
        self.is_raw(&id)
    }

    fn is_raw(&self, id: &str) -> bool {
        self.raw.contains(id) || self.typed.contains(id)
    }

    /// Whether a script asks for a whole output itself, or goes on with a raw one: it names the
    /// session, or it starts none and has the number from somewhere else.
    fn goes_on_in(&mut self, script: &str) -> bool {
        static SESSION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"session_id["']?\s*:\s*["']?(\d+)"#).expect("valid regex"));
        let mut named = SESSION
            .captures_iter(script)
            .map(|n| format!("session {}", &n[1]))
            .peekable();
        if names_raw(script) {
            self.typed.extend(named);
            return true;
        }
        if self.raw.is_empty() && self.typed.is_empty() {
            return false;
        }
        match named.peek() {
            Some(_) => named.any(|id| self.is_raw(&id)),
            None => script.contains("write_stdin") && !script.contains("exec_command"),
        }
    }
}

/// The namespace Codex puts its own tools in when it groups them.
const DEFAULT_TOOL_NAMESPACE: &str = "functions";

/// True for the tools Argus itself serves (`search_code_context`, ...), with
/// or without an MCP server prefix.
fn is_own_tool(name: &str) -> bool {
    let last = name.rsplit("__").next().unwrap_or(name);
    argus_mcp::tools().iter().any(|t| t.name == last)
}

/// A tool whose output may be a file the model will patch against: its JSON
/// is never minified.
fn file_tool(name: &str) -> bool {
    static FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(read|file|open|view|cat|source|content|document)").expect("valid regex"));
    FILE.is_match(name)
}

/// The patch among the arguments of an `apply_patch` call.
fn patch_of(arguments: &Value) -> Option<&str> {
    let patch = arguments.get("input").or_else(|| arguments.get("patch"));
    patch.and_then(Value::as_str)
}

/// The tool calls of a request, in order; `limit` is [`Options::codex_limit`].
fn history(items: &[Value], limit: usize) -> Vec<Call> {
    let mut calls: Vec<Call> = Vec::new();
    let mut run_on = RunOn::default();
    for (at, item) in items.iter().enumerate() {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        let Some(call_id) = item.get("call_id").and_then(Value::as_str) else {
            continue;
        };
        if is_output(item) {
            // `write_stdin` names the session it goes on with itself.
            if let Some(at) = calls.iter().rposition(|call| call.call_id == call_id) {
                if calls[at].prints_commands() && calls[at].name != "write_stdin" {
                    run_on.answered(&item["output"], &calls[at], at);
                }
            }
            continue;
        }
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        // Codex's own tools may come back in its default namespace; they are
        // named without it, as Codex names them (codex-rs/protocol/src/tool_name.rs).
        let namespace = item
            .get("namespace")
            .and_then(Value::as_str)
            .filter(|n| *n != DEFAULT_TOOL_NAMESPACE)
            .unwrap_or("");
        let mut cut = wrapped::Cut::of_call(&Value::Null, limit);
        let said = item.get("arguments").or_else(|| item.get("input"));
        let said = said.and_then(Value::as_str).unwrap_or("");
        let mut raw = names_raw(said);
        let mut takes_command = false;
        let mut typed = None;
        let mut goes_on = Vec::new();
        let kind = match item_type {
            "function_call" => {
                let args = serde_json::from_str::<Value>(said).ok();
                cut = args.as_ref().map_or(cut, |args| wrapped::Cut::of_call(args, limit));
                if let Some(args) = args.as_ref().filter(|_| matches!(name, "write_stdin" | "wait")) {
                    raw |= run_on.goes_on_raw(args);
                    goes_on = run_on.goes_on_with(args, calls.len());
                    typed = args["chars"].as_str().map(str::to_string);
                }
                takes_command = ["command", "cmd"]
                    .iter()
                    .any(|key| args.as_ref().is_some_and(|args| args.get(key).is_some()));
                if !namespace.is_empty() {
                    CallKind::Tool(format!("{namespace}{name}"))
                } else if SHELL_TOOLS.contains(&name) {
                    match args.as_ref().and_then(command_of) {
                        Some(ran) => CallKind::Shell(ran),
                        None => CallKind::Tool(name.to_string()),
                    }
                } else if name == "apply_patch" {
                    let patch = args.as_ref().and_then(patch_of).unwrap_or(said);
                    CallKind::Patch(patch_paths(patch))
                } else {
                    CallKind::Tool(name.to_string())
                }
            }
            "local_shell_call" => match item.get("action").and_then(command_of) {
                Some(ran) => {
                    raw = names_raw(&ran.command);
                    CallKind::Shell(ran)
                }
                None => CallKind::Tool("local_shell".to_string()),
            },
            "custom_tool_call" => match name {
                "exec" => {
                    cut = wrapped::Cut::of_script(said, limit);
                    raw = run_on.goes_on_in(said);
                    let plan = script_plan(said);
                    let edits = plan.as_ref().map_or_else(|| script_edits(said), |p| p.edits);
                    CallKind::Script { plan, edits }
                }
                "apply_patch" => CallKind::Patch(patch_paths(said)),
                _ => CallKind::Tool(name.to_string()),
            },
            _ => continue,
        };
        let opens_kept = match &kind {
            CallKind::Shell(ran) => wrapped::opens_kept(&ran.command),
            CallKind::Script { plan: Some(plan), .. } => plan.commands.iter().any(|c| wrapped::opens_kept(&c.cmd)),
            CallKind::Script { plan: None, .. } => wrapped::mentions_kept(said),
            _ => false,
        };
        let said = match &kind {
            CallKind::Shell(ran) => ran.command.clone(),
            CallKind::Script { .. } => said.to_string(),
            CallKind::Tool(_) => typed.unwrap_or_default(),
            CallKind::Patch(_) => String::new(),
        };
        let edit = match &kind {
            CallKind::Shell(ran) => !is_read_only(&ran.command),
            CallKind::Script { edits, .. } => *edits,
            CallKind::Patch(_) => true,
            CallKind::Tool(name) => !(is_own_tool(name) || READ_ONLY_TOOLS.contains(&name.as_str())),
        };
        let name = if !namespace.is_empty() {
            format!("{namespace}{name}")
        } else if item_type == "local_shell_call" {
            // Named by its tool type, as the request's tool list names it.
            "local_shell".to_string()
        } else {
            name.to_string()
        };
        calls.push(Call {
            at,
            call_id: call_id.to_string(),
            name,
            kind,
            edit,
            cut,
            opens_kept,
            raw,
            takes_command,
            said,
            goes_on,
        });
    }
    calls
}

/// The calls made before the conversation went on in `now`, another folder,
/// name the one they ran in: what they leave out is no longer that one.
fn name_their_folder(calls: &mut [Call], items: &[Value], now: Option<&str>) {
    let mut folders = items
        .iter()
        .enumerate()
        .filter_map(|(at, item)| Some((at, environment_cwd(item)?)));
    let mut next = folders.next();
    let mut folder: Option<String> = None;
    for call in calls {
        while let Some((_, named)) = next.take_if(|(at, _)| *at < call.at) {
            folder = Some(named);
            next = folders.next();
        }
        let Some(folder) = folder.as_deref().filter(|folder| Some(*folder) != now) else {
            continue;
        };
        let inside = |path: &str| Path::new(folder).join(path).to_string_lossy().into_owned();
        let name = |workdir: &mut Option<String>| *workdir = Some(inside(workdir.as_deref().unwrap_or_default()));
        match &mut call.kind {
            CallKind::Shell(ran) => name(&mut ran.workdir),
            CallKind::Script { plan: Some(plan), .. } => plan.commands.iter_mut().for_each(|c| name(&mut c.workdir)),
            CallKind::Patch(paths) => paths.iter_mut().for_each(|path| *path = inside(path)),
            CallKind::Script { plan: None, .. } | CallKind::Tool(_) => {}
        }
    }
}

impl Call {
    /// What a trace names the call by: its command, its script's commands,
    /// or the tool's name, cut to 120 characters.
    fn label(&self) -> String {
        let full = match &self.kind {
            CallKind::Shell(ran) => ran.command.clone(),
            CallKind::Script { plan: Some(plan), .. } => {
                let cmds: Vec<&str> = plan.commands.iter().map(|c| c.cmd.as_str()).collect();
                format!("exec: {}", cmds.join("; "))
            }
            CallKind::Script { plan: None, .. } => "exec (script)".to_string(),
            CallKind::Patch(_) => "apply_patch".to_string(),
            CallKind::Tool(name) => name.clone(),
        };
        full.chars().take(120).collect()
    }

    /// What it printed is what commands printed: a command, a script, or what
    /// comes later of one of them.
    fn prints_commands(&self) -> bool {
        match &self.kind {
            CallKind::Shell(_) | CallKind::Script { .. } => true,
            CallKind::Tool(name) => matches!(name.as_str(), "write_stdin" | "wait"),
            CallKind::Patch(_) => false,
        }
    }

    /// The text that says which commands printed its output, one of `calls`: its own
    /// and that of what it goes on with. `None` when no command printed it, or when
    /// it is not known which one.
    fn printed_by<'a>(&'a self, calls: &'a [Call]) -> Option<Cow<'a, str>> {
        match &self.kind {
            CallKind::Shell(_) | CallKind::Script { .. } => Some(Cow::from(&self.said)),
            CallKind::Tool(_) if self.goes_on.is_empty() => None,
            CallKind::Tool(_) => {
                let before = self.goes_on.iter().map(|at| calls[*at].said.as_str());
                let all: Vec<&str> = before.chain([self.said.as_str()]).collect();
                Some(all.join("\n").into())
            }
            CallKind::Patch(_) => None,
        }
    }

    /// It reads a file `long_output` keeps a whole output in. Not when it only names it.
    fn opens_long(&self) -> bool {
        match &self.kind {
            CallKind::Shell(ran) => wrapped::opens_long(&ran.command),
            CallKind::Script { plan: Some(plan), .. } => plan.commands.iter().any(|c| wrapped::opens_long(&c.cmd)),
            CallKind::Script { plan: None, .. } | CallKind::Tool(_) => wrapped::mentions_long(&self.said),
            CallKind::Patch(_) => false,
        }
    }

    /// What `argus wrap` had shortened in the output of the call, as Codex sends it.
    fn came_shorter(&self, output: &Value) -> wrapped::Counts {
        if !self.prints_commands() {
            return wrapped::Counts::default();
        }
        let mut marks: Vec<wrapped::Mark> = wrapped::texts(output).flat_map(wrapped::marks).collect();
        // `argus wrap` never shortens a file that is read, a lock file aside: such a line
        // in there is one that the file quotes.
        let commands = if marks.is_empty() { Vec::new() } else { self.commands() };
        if !commands.is_empty() && commands.iter().all(|command| only_reads(command)) {
            marks.clear();
        }
        let present = match marks.is_empty() {
            true => 0,
            false => wrapped::texts(output).map(argus_retrieve::budget::count).sum(),
        };
        wrapped::Counts {
            opened: u64::from(self.opens_kept),
            ..wrapped::Counts::of(&marks, present, self.cut)
        }
    }

    /// The shell commands the call ran, as far as it is known.
    fn commands(&self) -> Vec<String> {
        match &self.kind {
            CallKind::Shell(ran) => vec![ran.command.clone()],
            CallKind::Script { plan: Some(plan), .. } => plan.commands.iter().map(|c| c.cmd.clone()).collect(),
            _ => Vec::new(),
        }
    }

    fn view(&self) -> CallView {
        CallView {
            call_id: self.call_id.clone(),
            edit: self.edit,
            commands: self.commands(),
            script: matches!(self.kind, CallKind::Script { .. }).then(|| self.said.clone()),
            opens: self.opens_long().then(|| self.said.clone()),
            patched: match &self.kind {
                CallKind::Patch(paths) => paths.clone(),
                _ => Vec::new(),
            },
        }
    }
}

/// The calls from item `from` on, as the notes read them.
fn steps(calls: &[Call], items: &[Value], from: usize) -> Vec<Step> {
    calls
        .iter()
        .filter(|call| call.at >= from)
        .map(|call| Step {
            call_id: call.call_id.clone(),
            did: match &call.kind {
                CallKind::Shell(ran) => Did::Ran(vec![ran.clone()], None),
                CallKind::Script { plan, .. } => {
                    let script = items[call.at].get("input").and_then(Value::as_str).unwrap_or("");
                    Did::script(plan.as_ref(), script)
                }
                CallKind::Patch(paths) => Did::Patched(paths.clone()),
                CallKind::Tool(name) if is_own_tool(name) && name.ends_with("search_code_context") => Did::GraphSearch,
                CallKind::Tool(_) => Did::Other,
            },
        })
        .collect()
}

/// Those of `calls` that may have changed files and whose output `is_new`: what
/// they wrote, as the model wrote it.
fn edits(calls: &[Call], items: &[Value], is_new: impl Fn(usize) -> bool) -> Vec<Edit> {
    let outputs = items
        .iter()
        .enumerate()
        .filter(|(at, item)| is_output(item) && is_new(*at));
    let new: HashSet<&str> = outputs
        .filter_map(|(_, item)| item.get("call_id").and_then(Value::as_str))
        .collect();
    let text = |call: &Call, key: &str| {
        items[call.at]
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    calls
        .iter()
        .filter(|call| call.edit && new.contains(call.call_id.as_str()))
        .map(|call| match &call.kind {
            CallKind::Shell(ran) => Edit::new(&ran.command, ran.workdir.as_deref()),
            CallKind::Script { .. } => Edit::of_script(&text(call, "input")),
            CallKind::Patch(_) | CallKind::Tool(_) => {
                let arguments = text(call, "arguments");
                let patch = serde_json::from_str::<Value>(&arguments).ok();
                let patch = patch.as_ref().and_then(patch_of).map(str::to_string);
                Edit::new(&patch.unwrap_or(arguments + &text(call, "input")), None)
            }
        })
        .collect()
}

/// The string two calls share when they ran the same command.
fn normalised_command(command: &str) -> String {
    normalise(command).map_or_else(|| command.trim().to_string(), |n| n.command)
}

// ---------------------------------------------------------------------------
// Outputs whose command is known
// ---------------------------------------------------------------------------

/// A large output sent whole, which a later identical copy can point at.
struct Whole {
    key: String,
    /// Its normalised command, and its run among the calls of the request
    /// that ran it.
    command: String,
    run: usize,
}

/// A read sent whole, which a later read of the same lines is compared with.
struct ReadCopy {
    path: String,
    numbered: bool,
    start: usize,
    end: usize,
    text: String,
    command: String,
}

/// The tool outputs of one request whose command is known, rewritten in
/// conversation order.
struct Known<'s, 'g> {
    session: &'s mut Session,
    graph: Option<&'g Graph<'g>>,
    opts: &'s Options,
    default_dir: Option<String>,
    calls: &'s [Call],
    /// Edit calls before each call index: `edits_before[i]` counts calls `< i`.
    edits_before: Vec<usize>,
    /// (call index, command index) -> its run among the request's calls of
    /// the same normalised command, from 1.
    runs: HashMap<(usize, usize), usize>,
    /// Keys of the items seen so far in this request.
    present: HashSet<String>,
    /// Content hash -> the first large output sent whole with it.
    sent_in_full: HashMap<String, Whole>,
    /// Normalised command -> (call index, key) of each earlier output.
    by_command: HashMap<String, Vec<(usize, String)>>,
    /// Normalised command -> (run, text) of its latest output sent whole.
    last_whole: HashMap<String, (usize, String)>,
    reads: Vec<ReadCopy>,
    /// What commands printed so far, as far as it goes out unchanged.
    above: Above,
}

impl<'s, 'g> Known<'s, 'g> {
    fn new(
        session: &'s mut Session,
        graph: Option<&'g Graph<'g>>,
        opts: &'s Options,
        default_dir: Option<String>,
        calls: &'s [Call],
    ) -> Self {
        let mut edits_before = Vec::with_capacity(calls.len() + 1);
        let mut edits = 0;
        for call in calls {
            edits_before.push(edits);
            edits += usize::from(call.edit);
        }
        edits_before.push(edits);
        let mut counter: HashMap<String, usize> = HashMap::new();
        let mut runs = HashMap::new();
        for (i, call) in calls.iter().enumerate() {
            for (j, command) in call.commands().iter().enumerate() {
                let n = counter.entry(normalised_command(command)).or_insert(0);
                *n += 1;
                runs.insert((i, j), *n);
            }
        }
        Known {
            session,
            graph,
            opts,
            default_dir,
            calls,
            edits_before,
            runs,
            present: HashSet::new(),
            sent_in_full: HashMap::new(),
            by_command: HashMap::new(),
            last_whole: HashMap::new(),
            reads: Vec::new(),
            above: Above::default(),
        }
    }

    /// Edit calls strictly between call indexes `a` and `b` (`a <= b`).
    fn edits_between(&self, a: usize, b: usize) -> usize {
        if b <= a + 1 {
            return 0;
        }
        self.edits_before[b] - self.edits_before[a + 1]
    }

    /// The re-run recovery rule: an earlier call ran the same normalised
    /// command, its output was shortened by a lossy rule, and no call that
    /// may have changed files lies between them.
    fn recovery(&self, at: usize, command: &str) -> bool {
        let Some(earlier) = self.by_command.get(command) else {
            return false;
        };
        for (e, key) in earlier.iter().rev() {
            if self.edits_between(*e, at) > 0 {
                return false;
            }
            if self.session.lossy(key) {
                return true;
            }
        }
        false
    }

    /// Whether call `at` asks once more for what `long_output` or `repeat_lines` left
    /// out: it reads the file with a whole output, also one of `argus wrap`, or it is
    /// the same script again with no edit in between.
    fn asks_again(&self, at: usize) -> bool {
        let call = &self.calls[at];
        let same = |before: &Call| before.said == call.said && self.session.has_cut(&before.call_id);
        call.opens_kept
            || call.opens_long()
            || (matches!(call.kind, CallKind::Script { .. })
                && (0..at)
                    .rev()
                    .take_while(|before| self.edits_between(*before, at) == 0)
                    .any(|before| same(&self.calls[before])))
    }

    /// What to send instead of one text that command `j` of call `at`
    /// printed, or `None` to send it as it is. `id` names the text (its call
    /// id, its part and line): decided once for it, and replayed after.
    fn text(&mut self, at: usize, j: usize, ran: &Ran, id: &str, text: &str, status: RunStatus) -> Option<String> {
        let key = output_key(id, &ran.command, text);
        let command = normalised_command(&ran.command);
        let present = &self.present;
        let replayed = self.session.replay(&key, &|target| present.contains(target));
        let result = match replayed {
            Some(known) => {
                self.session.keep_again(&key, text, self.opts);
                known
            }
            None => self.decide(at, ran, &key, &command, text, status),
        };
        let printed = self.printed(at, ran);
        let result = result.or_else(|| self.session.without_repeats(&key, text, &mut self.above, &printed));
        if result.is_none() {
            // Only what goes out whole may be pointed at.
            self.present.insert(key.clone());
            self.keep_whole(at, j, ran, &key, &command, text);
        }
        self.by_command.entry(command).or_default().push((at, key));
        result
    }

    /// `ran`, a command of call `at`, as what printed an output.
    fn printed<'r>(&self, at: usize, ran: &'r Ran) -> Printed<'r>
    where
        's: 'r,
    {
        let calls: &'s [Call] = self.calls;
        Printed {
            call: &calls[at].call_id,
            command: Some(&ran.command),
            script: None,
        }
    }

    /// Remember an output sent whole: later identical copies point at it, and
    /// later re-runs and re-reads are measured against it.
    fn keep_whole(&mut self, at: usize, j: usize, ran: &Ran, key: &str, command: &str, text: &str) {
        let run = self.runs.get(&(at, j)).copied().unwrap_or(1);
        if text.len() >= REPEAT_MIN_BYTES {
            self.sent_in_full
                .entry(argus_core::content_hash(text.as_bytes()))
                .or_insert_with(|| Whole {
                    key: key.to_string(),
                    command: command.to_string(),
                    run,
                });
        }
        if !self.opts.shorten_outputs {
            return;
        }
        if self.opts.mode(RuleId::RerunDelta) != Mode::Off {
            self.last_whole.insert(command.to_string(), (run, text.to_string()));
        }
        if self.opts.mode(RuleId::ReadDelta) != Mode::Off {
            if let Some((path, numbered, start)) = read_of(&purpose(&ran.command)) {
                let lines = text.lines().count();
                if lines > 0 {
                    self.reads.push(ReadCopy {
                        path,
                        numbered,
                        start,
                        end: start + lines - 1,
                        text: text.to_string(),
                        command: command.to_string(),
                    });
                }
            }
        }
    }

    /// The first decision for an output: the rules for its purpose, else a
    /// pointer to an identical earlier copy, else one for the lines that stand in
    /// earlier outputs, else the measured deltas.
    #[allow(clippy::too_many_arguments)]
    fn decide(
        &mut self,
        at: usize,
        ran: &Ran,
        key: &str,
        command: &str,
        text: &str,
        status: RunStatus,
    ) -> Option<String> {
        let dir: Option<PathBuf> = ran
            .workdir
            .clone()
            .or_else(|| self.default_dir.clone())
            .map(PathBuf::from);
        let p = purpose(&ran.command);
        // Decided before the daemon restarted: the rules it got then, and only those.
        let pinned = self.session.pinned(key).map(|mask| self.opts.pinned(mask));
        let opts = pinned.as_ref().unwrap_or(self.opts);
        let active = opts.shorten_outputs && p != Purpose::Raw;
        // What is read in the file with a whole output is never shortened. Decided
        // before that was so, it stays as it was sent.
        let call = &self.calls[at];
        let opens = !opts.decided_before && (call.opens_kept || call.opens_long());
        let recovery = active && (opens || self.recovery(at, command));
        let mut draft: Draft =
            self.session
                .draft_known(self.graph, &ran.command, dir.as_deref(), text, status, opts, recovery);
        draft.pinned = pinned.is_some();
        let call_id = self.calls[at].call_id.clone();
        if draft.text.is_none() && active && text.len() >= REPEAT_MIN_BYTES {
            // The same large output again (a file read twice, a command rerun
            // with nothing changed): point to the first copy sent whole, which
            // is still in this request. Never to a shortened copy.
            if let Some(first) = self.sent_in_full.get(&argus_core::content_hash(text.as_bytes())) {
                let pointer = pointer_text(first, text);
                let target = first.key.clone();
                match opts.mode(RuleId::RepeatPointer) {
                    Mode::On => {
                        return Some(self.session.commit_pointer(
                            key.to_string(),
                            target,
                            pointer,
                            draft,
                            text,
                            &call_id,
                        ));
                    }
                    Mode::Shadow => draft.add_shadow(RuleId::RepeatPointer, text, &pointer),
                    Mode::Off => {}
                }
            }
        }
        let printed = self.printed(at, ran);
        let repeats = (active || draft.pinned)
            && self
                .session
                .repeat_lines(&mut draft, key, text, &mut self.above, &printed, opts);
        if draft.text.is_none() && active && !draft.pinned && !repeats {
            self.deltas(&mut draft, &p, command, text);
        }
        let producer = normalise(&ran.command).map(|n| producer_of(&n));
        self.session.commit(key.to_string(), draft, text, &call_id, producer)
    }

    /// What a diff against an earlier whole copy would save, counted in shadow.
    fn deltas(&self, draft: &mut Draft, p: &Purpose, command: &str, text: &str) {
        match read_of(p) {
            Some((path, numbered, start)) => {
                if self.opts.mode(RuleId::ReadDelta) == Mode::Off {
                    return;
                }
                let lines = text.lines().count();
                if lines == 0 {
                    return;
                }
                let end = start + lines - 1;
                let covering =
                    self.reads.iter().rev().find(|r| {
                        r.numbered == numbered && same_path(&r.path, &path) && r.start <= start && r.end >= end
                    });
                if let Some(e) = covering {
                    let cmd: String = e.command.chars().take(120).collect();
                    if let Some(out) = crate::delta::read_delta(&e.text, e.start, text, start, &cmd) {
                        draft.add_shadow(RuleId::ReadDelta, text, &out);
                    }
                }
            }
            None if *p == Purpose::Diff => {}
            None => {
                if self.opts.mode(RuleId::RerunDelta) == Mode::Off {
                    return;
                }
                if let Some((run, earlier)) = self.last_whole.get(command) {
                    let cmd: String = command.chars().take(120).collect();
                    if let Some(out) = crate::delta::rerun_delta(earlier, text, *run, &cmd) {
                        draft.add_shadow(RuleId::RerunDelta, text, &out);
                    }
                }
            }
        }
    }

    /// One text of an output, with its frame: replaced in place when the
    /// decision says so. `json_lines`: a code-mode part that may hold exec
    /// results; each line is then decided on its own, by `ran` when the
    /// script runs one command, else by its content.
    #[allow(clippy::too_many_arguments)]
    fn part(
        &mut self,
        raw: &mut String,
        at: usize,
        j: usize,
        ran: &Ran,
        id: &str,
        json_lines: bool,
        single: bool,
        outer: RunStatus,
    ) -> usize {
        match unframe(raw, json_lines) {
            Framed::JsonLines { head, lines } => {
                let call = &self.calls[at];
                let about = Unknown {
                    raw: call.raw,
                    printed_by: Some(&call.said),
                    again: !single && self.asks_again(at),
                    ..Unknown::default()
                };
                let skip = head.matches('\n').count();
                let mut new: Vec<Option<String>> = Vec::with_capacity(lines.len());
                let mut replaced = 0;
                for (k, (_, exec)) in lines.iter().enumerate() {
                    let decided = exec.as_ref().and_then(|e| {
                        if single {
                            let line_id = format!("{id}#{}", skip + k);
                            self.text(at, j, ran, &line_id, &e.output, e.status)
                        } else {
                            let above = &mut self.above;
                            self.session
                                .decide_content(&call.call_id, &e.output, e.status, about, above, self.opts)
                        }
                    });
                    replaced += usize::from(decided.is_some());
                    new.push(decided);
                }
                if replaced > 0 {
                    *raw = rejoin(&head, &lines, &new);
                }
                replaced
            }
            framed => {
                let (text, status) = match &framed {
                    Framed::Plain { text, status, .. } | Framed::Json { text, status, .. } => (text.clone(), *status),
                    Framed::JsonLines { .. } => unreachable!("handled above"),
                };
                let status = RunStatus {
                    exit: status.exit.or(outer.exit),
                    running: status.running || outer.running,
                    masked: false,
                };
                match self.text(at, j, ran, id, &text, status) {
                    Some(new) => {
                        *raw = reframe(framed, new);
                        1
                    }
                    None => 0,
                }
            }
        }
    }

    /// Rewrite the output of `item`, the result of call `at`. Returns how many
    /// texts were replaced, or `None` when the output has a shape this does not
    /// read (it is then judged by its content). The JSON type of `output`, the
    /// number of its parts and every part that is not text never change.
    fn output(&mut self, item: &mut Value, kind: &str, at: usize) -> Option<usize> {
        let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
        let calls = self.calls;
        let call = &calls[at];
        let (commands, prints): (Vec<Ran>, Option<&Vec<usize>>) = match &call.kind {
            CallKind::Shell(ran) => (vec![ran.clone()], None),
            CallKind::Script { plan: Some(plan), .. } => (
                plan.commands
                    .iter()
                    .map(|c| Ran {
                        command: c.cmd.clone(),
                        workdir: c.workdir.clone(),
                    })
                    .collect(),
                plan.prints.as_ref(),
            ),
            _ => return None,
        };
        let script = matches!(call.kind, CallKind::Script { .. });
        match item.get_mut("output")? {
            Value::String(raw) => {
                // One text: a shell's output, or a script's whole result as one string.
                if prints.is_some() {
                    return None;
                }
                let id = if call_id.is_empty() {
                    argus_core::content_hash(raw.as_bytes())
                } else {
                    call_id.clone()
                };
                let id = if script { format!("{id}#0") } else { id };
                Some(self.part(raw, at, 0, &commands[0], &id, script, true, RunStatus::default()))
            }
            // A code-mode script's result: its status part, then what the
            // script printed. The status part stays as it is.
            Value::Array(parts)
                if kind == "custom_tool_call_output" && script && parts.first().is_some_and(is_script_header) =>
            {
                let outer = script_status(&parts[0]);
                let texts: Vec<usize> = (1..parts.len())
                    .filter(|i| parts[*i].get("type").and_then(Value::as_str) == Some("input_text"))
                    .collect();
                // Several commands: part k is the k-th text() call's, when the
                // counts agree; otherwise none can be told apart.
                let owner: Vec<usize> = match prints {
                    Some(p) if p.len() == texts.len() => p.clone(),
                    Some(_) => return None,
                    None => vec![0; texts.len()],
                };
                let mut replaced = 0;
                for (k, i) in texts.into_iter().enumerate() {
                    let Some(Value::String(raw)) = parts[i].get_mut("text") else {
                        continue;
                    };
                    let id = if call_id.is_empty() {
                        argus_core::content_hash(raw.as_bytes())
                    } else {
                        format!("{call_id}#{i}")
                    };
                    let j = owner[k];
                    let Some(ran) = commands.get(j) else { continue };
                    replaced += self.part(raw, at, j, ran, &id, prints.is_none(), commands.len() == 1, outer);
                }
                Some(replaced)
            }
            _ => None,
        }
    }
}

/// The path, numbered flag and first line of a read.
fn read_of(p: &Purpose) -> Option<(String, bool, usize)> {
    match p {
        Purpose::ReadWhole { path, numbered } => Some((path.clone(), *numbered, 1)),
        Purpose::ReadRange {
            path, start, numbered, ..
        } => Some((path.clone(), *numbered, *start)),
        _ => None,
    }
}

/// The text that replaces an output identical to an earlier one. It names the
/// run it repeats and quotes its first line, so the model can tell which of
/// several runs of a command it is.
fn pointer_text(first: &Whole, text: &str) -> String {
    let cmd: String = first.command.chars().take(120).collect();
    let line: String = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim_end()
        .chars()
        .take(80)
        .collect();
    format!(
        "{} identical to the output of run {} of `{cmd}` earlier in this conversation ({} lines, first line: \"{line}\"); it is not repeated here.\n",
        argus_core::names::note(),
        first.run,
        text.lines().count()
    )
}

/// Shorten the texts of an output whose command is not known, each judged by
/// its content and by what stands `above` it. Returns how many were replaced. The
/// JSON type of `output` and the number of its parts never change. `code_mode`: a
/// script's result, whose parts may hold exec results as JSON lines.
fn rewrite_by_content(
    item: &mut Value,
    session: &mut Session,
    opts: &Options,
    call: &str,
    code_mode: bool,
    about: Unknown,
    above: &mut Above,
) -> usize {
    let mut one = |raw: &mut String, outer: RunStatus| -> usize {
        match unframe(raw, code_mode) {
            Framed::JsonLines { head, lines } => {
                let new: Vec<Option<String>> = lines
                    .iter()
                    .map(|(_, exec)| {
                        let about = Unknown { minify: false, ..about };
                        exec.as_ref()
                            .and_then(|e| session.decide_content(call, &e.output, e.status, about, above, opts))
                    })
                    .collect();
                let replaced = new.iter().filter(|n| n.is_some()).count();
                if replaced > 0 {
                    *raw = rejoin(&head, &lines, &new);
                }
                replaced
            }
            framed => {
                let (text, status) = match &framed {
                    Framed::Plain { text, status, .. } | Framed::Json { text, status, .. } => (text.clone(), *status),
                    Framed::JsonLines { .. } => unreachable!("handled above"),
                };
                let status = RunStatus {
                    exit: status.exit.or(outer.exit),
                    running: status.running || outer.running,
                    masked: false,
                };
                match session.decide_content(call, &text, status, about, above, opts) {
                    Some(new) => {
                        *raw = reframe(framed, new);
                        1
                    }
                    None => 0,
                }
            }
        }
    };
    match item.get_mut("output") {
        Some(Value::String(raw)) => one(raw, RunStatus::default()),
        Some(Value::Array(parts)) => {
            let outer = parts
                .first()
                .filter(|p| is_script_header(p))
                .map(script_status)
                .unwrap_or_default();
            let mut replaced = 0;
            for part in parts.iter_mut() {
                if part.get("type").and_then(Value::as_str) != Some("input_text") {
                    continue;
                }
                let Some(Value::String(text)) = part.get_mut("text") else {
                    continue;
                };
                replaced += one(text, outer);
            }
            replaced
        }
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Background requests
// ---------------------------------------------------------------------------

/// The header (and `client_metadata` key) in which Codex names the sub-agent
/// a request comes from (codex-rs/codex-api/src/requests/headers.rs,
/// codex-rs/core/src/responses_metadata.rs).
pub const SUBAGENT_HEADER: &str = "x-openai-subagent";
/// The sub-agent label of a spawned agent doing real work in its own thread:
/// its requests are a conversation like any other.
const SPAWNED_AGENT: &str = "collab_spawn";
/// Characters of a sub-agent label kept.
const LABEL_CHARS: usize = 40;
/// The header (and `client_metadata` key) in which Codex sends a turn's
/// metadata as JSON, its thread's `thread_source` among it
/// (codex-rs/core/src/responses_metadata.rs).
pub const TURN_METADATA_HEADER: &str = "x-codex-turn-metadata";

/// A field of a request's turn metadata, from the body's `client_metadata`
/// or else from the header (`turn_metadata`).
pub(crate) fn turn_metadata_field(turn_metadata: Option<&str>, body: &Value, field: &str) -> Option<String> {
    let from_body = body
        .get("client_metadata")
        .and_then(|m| m.get(TURN_METADATA_HEADER))
        .and_then(Value::as_str);
    [from_body, turn_metadata].into_iter().flatten().find_map(|json| {
        let metadata: Value = serde_json::from_str(json).ok()?;
        metadata.get(field)?.as_str().map(str::to_string)
    })
}

/// True for the request in which Codex asks the model for the summary of a
/// compaction: its turn metadata's `request_kind` is `compaction`
/// (codex-rs/core/src/responses_metadata.rs). It is a request of the
/// conversation itself (no sub-agent header), sent to `/responses`.
pub fn compaction_request(turn_metadata: Option<&str>, body: &Value) -> bool {
    turn_metadata_field(turn_metadata, body, "request_kind").as_deref() == Some("compaction")
}

/// True for the request in which Codex reads an earlier conversation for its
/// memories (its setting `memories`): its turn metadata's `request_kind` is
/// `memory`. It goes out under the thread that is open at that time, often
/// before that thread's own first request, and is none of its requests: Codex
/// leaves the thread out of the metadata of this kind alone.
pub fn memory_request(turn_metadata: Option<&str>, body: &Value) -> bool {
    turn_metadata_field(turn_metadata, body, "request_kind").as_deref() == Some("memory")
}

/// What the client calls the agent that sends a request, as `/root/tests`.
pub fn agent_name(turn_metadata: Option<&str>, body: &Value) -> Option<String> {
    turn_metadata_field(turn_metadata, body, "agent_name").filter(|name| !name.trim().is_empty())
}

/// The label of a request Codex makes in the background, or `None` for a
/// request of a conversation the person works in. Background: the
/// `x-openai-subagent` header, or the same key of the body's
/// `client_metadata`, names a sub-agent other than a spawned agent
/// (`review`, `memory_consolidation`, `guardian`, ...; codex-rs maps a
/// `compact` sub-agent too, but no request of it sends one); the turn
/// metadata's `thread_source` is a task title, a recap, an app's own prompt, an
/// approval review or a memory consolidation (see
/// [`argus_usage::background_thread_source`]);
/// the model is the approval reviewer's (label `guardian`); or the
/// instructions, or a message up to and including the first typed one, open
/// with one of Codex's own prompts ([`argus_usage::BACKGROUND_PROMPTS`]: the
/// desktop app's title prompt, the approval reviewer's, a memory
/// consolidation's). `subagent` and `turn_metadata` are the headers' values.
pub fn background_label(subagent: Option<&str>, turn_metadata: Option<&str>, body: &Value) -> Option<String> {
    let label = |value: &str| -> Option<String> {
        let value = value.trim();
        if value.eq_ignore_ascii_case(SPAWNED_AGENT) {
            return None;
        }
        Some(if value.is_empty() {
            "subagent".to_string()
        } else {
            value.chars().take(LABEL_CHARS).collect()
        })
    };
    let metadata = body
        .get("client_metadata")
        .and_then(|m| m.get(SUBAGENT_HEADER))
        .and_then(Value::as_str);
    if let Some(found) = subagent.and_then(label).or_else(|| metadata.and_then(label)) {
        return Some(found);
    }
    if let Some(found) = turn_metadata_field(turn_metadata, body, "thread_source")
        .as_deref()
        .and_then(argus_usage::background_thread_source)
    {
        return Some(found.to_string());
    }
    if body
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|m| m.trim().eq_ignore_ascii_case(argus_usage::REVIEWER_MODEL))
    {
        return Some("guardian".to_string());
    }
    let prompt = |text: &str| argus_usage::background_task(text).map(str::to_string);
    if let Some(found) = body.get("instructions").and_then(Value::as_str).and_then(prompt) {
        return Some(found);
    }
    match body.get("input") {
        Some(Value::String(text)) => return prompt(text),
        Some(Value::Array(items)) => {
            // The messages up to the first one the person typed.
            for item in items {
                if item.get("type").and_then(Value::as_str) != Some("message") {
                    continue;
                }
                let Some(text) = message_text(item) else { continue };
                if let Some(found) = prompt(&text) {
                    return Some(found);
                }
                if item.get("role").and_then(Value::as_str) == Some("user") && !is_injected(item, &text) {
                    break;
                }
            }
        }
        _ => {}
    }
    None
}

/// True for a request of an agent that another one started: its
/// `x-openai-subagent` header (or the same key of `client_metadata`) is
/// `collab_spawn`, or its turn metadata calls the thread a sub-agent's. What
/// is typed in such a thread was written by the agent that started it.
pub fn spawned_agent(subagent: Option<&str>, turn_metadata: Option<&str>, body: &Value) -> bool {
    let metadata = body.get("client_metadata").and_then(|m| m.get(SUBAGENT_HEADER));
    let says = |field: &str, value: &str| {
        turn_metadata_field(turn_metadata, body, field).is_some_and(|v| v.trim().eq_ignore_ascii_case(value))
    };
    [subagent, metadata.and_then(Value::as_str)]
        .into_iter()
        .flatten()
        .any(|v| v.trim().eq_ignore_ascii_case(SPAWNED_AGENT))
        || says("subagent_kind", "thread_spawn")
        || says("thread_source", "subagent")
}

/// Read what the request says about itself, without changing it.
pub fn inspect(body: &Value) -> Seen {
    let mut seen = Seen {
        conversation: body.get("prompt_cache_key").and_then(Value::as_str).map(str::to_string),
        model: body.get("model").and_then(Value::as_str).map(str::to_string),
        has_history: body.get("previous_response_id").is_some_and(|v| !v.is_null()),
        ..Seen::default()
    };
    let mut typed = 0usize;
    for item in body.get("input").and_then(Value::as_array).into_iter().flatten() {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("message");
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        match (kind, role) {
            ("message", "user") => {}
            ("message", "developer" | "system") | ("additional_tools" | CONFIGURATION_UPDATE, _) => continue,
            // What another agent wrote to this one, its task to begin with.
            ("agent_message", _) => continue,
            _ if is_client_context(item) => continue,
            // Reasoning, a tool call or its output, an assistant message, a
            // compaction item, an item reference: an earlier turn.
            _ => {
                seen.has_history = true;
                continue;
            }
        }
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let Some(text) = message_text(item) else { continue };
        if let Some(cwd) = environment_cwd(item) {
            seen.first_cwd.get_or_insert_with(|| cwd.clone());
            seen.moved |= seen.cwd.as_ref().is_some_and(|before| *before != cwd);
            seen.cwd = Some(cwd);
        }
        if is_injected(item, &text) {
            if history_notice(&text) {
                seen.has_history = true;
            }
            continue;
        }
        typed += 1;
        if typed > 1 {
            seen.has_history = true;
        }
        if typed == 1 {
            seen.own_run = is_own_prompt(&text);
            seen.workspace_turn = argus_mate::is_mate_prompt(&text);
        }
        if seen.first_user_raw.is_empty() {
            seen.first_user_raw = text.trim().chars().take(200).collect();
        }
        // The task is what the user asked, not the context in front of it; a
        // message with nothing but context (attachments) is not the task.
        if seen.first_user_message.is_empty() {
            let request_owned = asked(item, &text);
            let request = request_owned.trim();
            seen.first_user_message = request.chars().take(200).collect();
            seen.first_user_text = request.chars().take(ROUTED_CHARS).collect();
            if request.is_empty() && is_a_plan_in_a_file(request_text(&text).trim_start()) {
                // It is the title of the conversation too.
                seen.first_user_message = PLANNED.to_string();
            }
        }
    }
    seen
}

/// The tools a code-mode script calls: `tools.name(` and `tools["name"](`.
/// Names in a comment or a string count too: a tool then shows as called
/// rather than as one nobody uses.
pub fn nested_tool_names(script: &str) -> Vec<String> {
    static CALL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let call = CALL.get_or_init(|| {
        regex::Regex::new(r#"\btools(?:\.([A-Za-z_][A-Za-z0-9_]*)|\[\s*["']([^"']+)["']\s*\])\s*\("#)
            .expect("a valid pattern")
    });
    call.captures_iter(script)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()))
        .collect()
}

/// Rewrite `body` in place. Only `input` is touched, and in it only tool
/// outputs (replaced) and typed user messages (a context item is added after).
/// A body that is not a Responses request is left alone. Starts a request in
/// the session ([`Session::begin_request`]); afterwards the session has judged
/// the follow-ups of earlier items and compared the prefix with the previous
/// request's.
///
/// Every text added for the model carries the conversation's own name (see
/// [`argus_core::names::Marker`]): `lge:` notes and `<lge_context>` for a
/// conversation started before the rename, so its bytes replay.
pub fn transform(body: &mut Value, session: &mut Session, graph: Option<&Graph>, opts: &Options) -> Seen {
    argus_core::names::with_marker(session.marker(), || transform_marked(body, session, graph, opts))
}

/// [`transform`] with the thread's marker set.
fn transform_marked(body: &mut Value, session: &mut Session, graph: Option<&Graph>, opts: &Options) -> Seen {
    let mut seen = inspect(body);
    let Some(items) = body.get("input").and_then(Value::as_array) else {
        return seen;
    };
    session.begin_request();
    // What a note may be decided from, read while the request is whole.
    let (without_ids, knows_context) = (session.ledger().without_ids, session.ledger().knows_context);
    let hash = |item: &Value| item_hash(item, without_ids);
    let client: Vec<u64> = items.iter().map(hash).collect();
    let kinds: Vec<ItemKind> = items.iter().map(item_kind).collect();
    let summaries: Vec<(usize, u64)> = (0..items.len())
        .filter(|at| kinds[*at].what == What::Summary && !asks_to_compact(&items[*at]))
        .map(|at| (at, client[at]))
        .collect();
    let first_typed = items
        .iter()
        .position(|item| typed_text(item).is_some())
        .filter(|_| !seen.has_history);
    let memory = session.notes_memory();
    let mut noted = notes::Request::read(body, &summaries, first_typed, seen.cwd.clone(), memory, opts);
    let Some(items) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return seen;
    };
    let mut calls = history(items, opts.codex_limit);
    if seen.moved {
        name_their_folder(&mut calls, items, seen.cwd.as_deref());
    }
    let calls = calls;
    noted.steps = steps(&calls, items, summaries.last().map_or(0, |(at, _)| at + 1));
    let index: HashMap<&str, usize> = calls.iter().enumerate().map(|(i, c)| (c.call_id.as_str(), i)).collect();
    for call in &calls {
        if !seen.called_tools.contains(&call.name) {
            seen.called_tools.push(call.name.clone());
        }
    }
    // A tool called from inside an `exec` script is named only in its text.
    for item in items.iter() {
        let script = match item.get("type").and_then(Value::as_str) {
            Some("custom_tool_call") if item.get("name").and_then(Value::as_str) == Some("exec") => "input",
            Some("function_call") if item.get("name").and_then(Value::as_str) == Some("exec") => "arguments",
            _ => continue,
        };
        if let Some(text) = item.get(script).and_then(Value::as_str) {
            for name in nested_tool_names(text) {
                if !seen.code_mode_calls.contains(&name) {
                    seen.code_mode_calls.push(name);
                }
            }
        }
    }
    // Calls of the provider's own tools carry no call id: named by their tool type.
    for item in items.iter() {
        let hosted = match item.get("type").and_then(Value::as_str) {
            Some("web_search_call") => "web_search",
            Some("image_generation_call") => "image_generation",
            Some("tool_search_call") => "tool_search",
            _ => continue,
        };
        if !seen.called_tools.iter().any(|t| t == hosted) {
            seen.called_tools.push(hosted.to_string());
        }
    }
    // Where what the model has not answered yet starts: a typed message from
    // here on is new in this request.
    let unanswered = items.iter().rposition(of_an_earlier_turn).map_or(0, |last| last + 1);
    let previous = session.previous_client_hashes();
    let previous_len = session.previous_len();
    let is_new = |at: usize| !previous.contains(&client[at]);
    noted.edits = edits(&calls, items, is_new);
    noted.last_output = unanswered
        .checked_sub(1)
        .filter(|last| is_output(&items[*last]) && is_new(*last))
        .filter(|last| !items[*last..].iter().any(|item| typed_text(item).is_some()));
    let mut new_outputs: Vec<OutputFact> = Vec::new();
    // Where the client rewrote its history since the previous request (a
    // compaction, an edit, a rollback): packs of messages at or after it are
    // retired, the newest typed message may keep its own, and every item
    // before it keeps its bytes.
    let client_break = session.client_break(&client);
    // Behind every item of the last request of the work, or behind a summary
    // that one did not have (Codex compacted, then added the message): a
    // message there is new, also one whose text, "continue", was typed before.
    let added_from = session.added_from(&client, &summaries);
    let prefixes = prefix_hashes(&client);
    let newest = items
        .iter()
        .rposition(|item| typed_text(item).is_some())
        .unwrap_or(usize::MAX);
    // Typed texts seen so far in this request: a copy of one gets no pack, so
    // the packs present never exceed the conversation budget (in a
    // conversation of an older version, a copy replays its text's pack).
    let mut typed_before: HashSet<String> = HashSet::new();
    let mut planned_before: HashSet<String> = HashSet::new();
    let copies_replay = !session.no_pack_for_copies();
    // The messages so far brought context of Argus, and its tokens.
    let mut briefed = false;
    let mut brief_tokens = 0;

    let mut known = Known::new(session, graph, opts, seen.cwd.clone(), &calls);
    let mut out: Vec<Value> = Vec::with_capacity(items.len() + 2);
    let mut forwarded: Vec<u64> = Vec::with_capacity(items.len());
    for mut item in std::mem::take(items) {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("").to_string();
        match kind.as_str() {
            _ if is_output(&item) => {
                let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
                let at = index.get(call_id.as_str()).copied();
                // A new item's size, read before it is rewritten.
                let came = client[forwarded.len()];
                let fresh = !previous.contains(&came);
                let mut tokens = 0;
                if fresh {
                    let parts = new_output(&item, &call_id);
                    tokens = parts.status + parts.parts.iter().sum::<usize>();
                    noted.outputs.push(parts);
                }
                if let Some(at) = at {
                    // Read before a rule rewrites it.
                    let count = || calls[at].came_shorter(&item["output"]);
                    known.session.came_shorter(came, opts.first_request, count);
                }
                let replaced = at.and_then(|at| known.output(&mut item, &kind, at));
                // No command to go by (another tool, a script this cannot read), or an
                // output of another shape: each text is judged by its content alone.
                let replaced = replaced.unwrap_or_else(|| {
                    let call = at.map(|at| &calls[at]);
                    let code_mode = matches!(
                        call.map(|c| &c.kind),
                        Some(CallKind::Script {
                            plan: None | Some(ScriptPlan { prints: None, .. }),
                            ..
                        })
                    );
                    let printed_by = call.and_then(|call| call.printed_by(&calls));
                    let about = Unknown {
                        minify: matches!(call.map(|c| &c.kind), Some(CallKind::Tool(name)) if name != "write_stdin" && !file_tool(name)),
                        unread: matches!(call.map(|c| &c.kind), Some(CallKind::Script { .. })),
                        no_command: call.is_some_and(|c| !(c.prints_commands() || c.takes_command)),
                        raw: call.is_some_and(|c| c.raw),
                        printed_by: printed_by.as_deref(),
                        again: at.is_some_and(|at| known.asks_again(at)),
                    };
                    let above = &mut known.above;
                    rewrite_by_content(&mut item, known.session, opts, &call_id, code_mode, about, above)
                });
                seen.outputs_replaced += replaced;
                if fresh {
                    new_outputs.push(OutputFact {
                        command: at.map(|at| calls[at].label()).unwrap_or_default(),
                        tokens,
                        shortened: replaced > 0,
                    });
                }
                // An item left as it was has the client's hash.
                forwarded.push(if replaced > 0 {
                    hash(&item)
                } else {
                    client[forwarded.len()]
                });
                out.push(item);
            }
            "message" if item.get("role").and_then(Value::as_str) == Some("user") => {
                let at = forwarded.len();
                // Looked up with or without a graph: a message decided once
                // keeps its pack, or its lack of one, on every later turn.
                // A copy of a message typed earlier in the request gets none,
                // decided from the items before it like everything else.
                let typed = typed_text(&item).map(|text| {
                    let copy = !typed_before.insert(text.clone());
                    (text, copy)
                });
                let typed_raw = typed.clone();
                let appended = added_from.is_some_and(|from| at >= from);
                // Typed for this request: the model has answered nothing after it.
                let typed_now = at == newest && at >= unanswered;
                let met = typed.as_ref().is_some_and(|(text, copy)| {
                    known.session.meet_typed(text, *copy, at >= unanswered, appended, opts)
                });
                let context = match typed {
                    Some((text, copy)) if !copy || copies_replay => {
                        let earlier: &[Value] = &out;
                        let mentioned = |path: &str| mentioned_in(earlier, path);
                        let before = Before {
                            pack_tokens: known.session.pack_tokens_present(),
                            mentions: &mentioned,
                            rewritten: client_break.is_some_and(|b| b <= at),
                            // The anchor is the first copy's.
                            prefix: (!copy).then(|| prefixes[at]),
                            newest: at == newest,
                            briefed,
                        };
                        let own = (opts.copied && typed_now).then(|| Options {
                            holdout: false,
                            ..opts.clone()
                        });
                        let opts = own.as_ref().unwrap_or(opts);
                        known
                            .session
                            .context_after_request(graph, &text, &asked(&item, &text), &before, opts)
                    }
                    _ => None,
                };
                if let Some((text, _)) = &typed_raw {
                    if let Some(brief) = crate::session::context_in(text) {
                        briefed = true;
                        if is_own_prompt(text) {
                            brief_tokens += argus_retrieve::budget::count(brief) as i64;
                        }
                    }
                }
                // The prompt enhancer: the request the user typed, rewritten
                // into its template in the request that brings it, and
                // replayed as it was in every request after that one,
                // whether that request gets templates or not.
                let mut rewritten = false;
                if let Some((text, copy)) = &typed_raw {
                    let request = request_text(text).trim().to_string();
                    if !request.is_empty() && holds_request(&item, &request) {
                        // One in a frame of Codex's is only sent again as an older
                        // version rewrote it.
                        let framed = in_a_frame(&item, &request).is_some();
                        // Where the history changed and after it, the
                        // provider's cache has nothing to match. Not told
                        // after a restart (there is no previous request
                        // then): the message is sent as it was.
                        let new_here = client_break.is_some_and(|b| b <= at) || at >= previous_len;
                        // The same words can have been typed before the plan. Up to 0.5.0 they
                        // were rewritten in Plan mode as well: then another copy is, too, or the
                        // first one would change.
                        let plans = in_plan_mode(&out);
                        let planned = plans
                            && !planned_before.contains(text)
                            && known.session.typed_in_plan_mode(text, typed_now && new_here);
                        let fresh = typed_now && !framed && !begins_with_code(&request_text(text));
                        let retyped = !copy && previous_len > 0 && new_here;
                        let templates = opts.enhance.as_deref();
                        let skills = || {
                            let registry = opts.skills.as_ref().filter(|_| can_follow(&request))?;
                            let first = typed_before.len() == 1;
                            let folder = seen.cwd.as_deref().map(std::path::Path::new);
                            registry.for_message(folder, &request, first, &skills_told(&out))
                        };
                        let sent = (!planned)
                            .then(|| {
                                known
                                    .session
                                    .enhanced_request(text, &request, fresh, retyped, templates, &skills)
                            })
                            .flatten();
                        if let Some((typed, sent)) = sent.and_then(|sent| replace_request(&mut item, &request, &sent)) {
                            rewritten = true;
                            if plans {
                                planned_before.insert(text.clone());
                            }
                            let tokens = |text: &str| argus_retrieve::budget::count(text) as i64;
                            known.session.enhanced(text, met, || tokens(&sent) - tokens(&typed));
                        }
                    }
                }
                match context {
                    Some(context) => {
                        let added = context_item("user", &context);
                        forwarded.push(hash_of(&[&Value::from(hash(&item)), &added]));
                        out.push(item);
                        out.push(added);
                        seen.contexts_present += 1;
                    }
                    None => {
                        forwarded.push(if rewritten {
                            hash(&item)
                        } else {
                            client[forwarded.len()]
                        });
                        out.push(item);
                    }
                }
            }
            // Decided in a version before 0.5.0, it goes out as it did there. Nothing new is
            // decided about it.
            _ if is_client_context(&item) && !knows_context => {
                let opts = Options {
                    shorten_outputs: false,
                    ..opts.clone()
                };
                let about = Unknown::default();
                let replaced = rewrite_by_content(&mut item, known.session, &opts, "", false, about, &mut known.above);
                forwarded.push(if replaced > 0 {
                    hash(&item)
                } else {
                    client[forwarded.len()]
                });
                out.push(item);
            }
            _ => {
                forwarded.push(client[forwarded.len()]);
                out.push(item);
            }
        }
        // A note stands behind its item, and behind the item's pack.
        let at = forwarded.len() - 1;
        let place = (at, prefixes[at]);
        if let Some(note) = known.session.note_behind(&mut noted, place, &out, graph, opts) {
            let added = context_item(note.role(), &note.text);
            forwarded[at] = hash_of(&[&Value::from(forwarded[at]), &added]);
            out.push(added);
            seen.contexts_present += 1;
        }
    }
    *items = out;

    let views: Vec<CallView> = calls.iter().map(Call::view).collect();
    session.judge(&views);
    session.finish_notes(noted, graph, opts);
    let pairs: Vec<(u64, u64)> = client.iter().copied().zip(forwarded.iter().copied()).collect();
    (seen.proxy_break_item, seen.client_break_item) = session.compare_prefix(pairs, kinds);
    if opts.asked != notes::Asked::Background {
        session.remember_work();
    }
    (seen.removed_present, seen.added_present) = session.present_tokens();
    // Argus added the brief too, before the client had the message.
    seen.added_present += brief_tokens;
    seen.new_decisions = session.new_this_request().len();
    seen.prompts = session.new_prompts().to_vec();
    seen.client_hashes = client;
    seen.forwarded_hashes = forwarded;
    // Largest first; among equals, the earlier item first.
    new_outputs.sort_by_key(|o| std::cmp::Reverse(o.tokens));
    new_outputs.truncate(LARGEST_NEW_OUTPUTS);
    seen.largest_new_outputs = new_outputs;
    seen
}

/// Tokens of a tool output item's text, as it came: the string, or each of its
/// text parts, a script's status part apart.
fn new_output(item: &Value, call_id: &str) -> NewOutput {
    let mut out = NewOutput {
        call_id: call_id.to_string(),
        ..NewOutput::default()
    };
    match item.get("output") {
        Some(Value::String(s)) => out.parts.push(argus_retrieve::budget::count(s)),
        Some(Value::Array(parts)) => {
            for (i, part) in parts.iter().enumerate() {
                if part.get("type").and_then(Value::as_str) != Some("input_text") {
                    continue;
                }
                let tokens = part
                    .get("text")
                    .and_then(Value::as_str)
                    .map_or(0, argus_retrieve::budget::count);
                if i == 0 && is_script_header(part) {
                    out.status = tokens;
                } else {
                    out.parts.push(tokens);
                }
            }
        }
        _ => {}
    }
    out
}

/// True for the item that asks the provider for a compaction, which stands at
/// the end of a history and is no summary of it.
fn asks_to_compact(item: &Value) -> bool {
    item.get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.ends_with("_trigger"))
}

/// Token usage reported at the end of a streamed response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Usage {
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
}

/// A reasoning item of the request that the provider kept from the model, and
/// why: an entry of the response's `input_transformations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withheld {
    pub id: String,
    pub reason: String,
}

/// The reason of a [`Withheld`] item whose history is not the one it was
/// written in.
const PREFIX_MISMATCH: &str = "prefix_mismatch";

/// The reasoning items of a conversation that the provider kept from the model:
/// by reason, a short hash of the id of each. The provider names an item again
/// with every later request that has it, so each counts once, under the reason
/// it was first given.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct WithheldItems(BTreeMap<String, BTreeSet<String>>);

impl WithheldItems {
    /// Count those of `items` that are new. Returns how many are, and how many
    /// of them for a history that changed.
    pub fn add(&mut self, items: &[Withheld]) -> (usize, usize) {
        let (mut new, mut changed) = (0, 0);
        for item in items {
            let id = stable_id(&["reasoning", &item.id])[..12].to_string();
            if self.0.values().any(|ids| ids.contains(&id)) {
                continue;
            }
            new += 1;
            changed += usize::from(item.reason == PREFIX_MISMATCH);
            self.0.entry(item.reason.clone()).or_default().insert(id);
        }
        (new, changed)
    }

    /// The counts as the status shows them; `None` when there are none.
    pub fn counts(&self) -> Option<Value> {
        let reasons: BTreeMap<&String, usize> = self.0.iter().map(|(reason, ids)| (reason, ids.len())).collect();
        let items: usize = reasons.values().sum();
        (items > 0).then(|| json!({ "items": items, "reasons": reasons }))
    }
}

/// The response in one server-sent event's data, when it is the closing event of
/// one (`response.completed`, or a failed or incomplete one that still reports
/// what was used).
fn closed_response(data: &str) -> Option<Value> {
    let mut event: Value = serde_json::from_str(data).ok()?;
    let kind = event.get("type").and_then(Value::as_str)?;
    if !matches!(kind, "response.completed" | "response.incomplete" | "response.failed") {
        return None;
    }
    event.get_mut("response").map(Value::take)
}

fn usage_of(response: &Value) -> Option<Usage> {
    let usage = response.get("usage")?;
    let n = |v: Option<&Value>| v.and_then(Value::as_i64).unwrap_or(0);
    Some(Usage {
        input_tokens: n(usage.get("input_tokens")),
        cached_input_tokens: n(usage.get("input_tokens_details").and_then(|d| d.get("cached_tokens"))),
        output_tokens: n(usage.get("output_tokens")),
        reasoning_tokens: n(usage
            .get("output_tokens_details")
            .and_then(|d| d.get("reasoning_tokens"))),
    })
}

fn withheld_of(response: &Value) -> Vec<Withheld> {
    let items = response.get("input_transformations").and_then(Value::as_array);
    let withheld = items.into_iter().flatten().enumerate().filter_map(|(n, item)| {
        let word = |key: &str| item.get(key).and_then(Value::as_str);
        let is_name = |reason: &&str| reason.len() <= 40 && reason.bytes().all(|b| b == b'_' || b.is_ascii_lowercase());
        (word("type") == Some("reasoning") && word("action") == Some("removed")).then(|| Withheld {
            // Without an id, its place says which one it is: they come in the order of the input.
            id: word("id").map_or_else(|| n.to_string(), str::to_string),
            reason: word("reason").filter(is_name).unwrap_or("other").to_string(),
        })
    });
    withheld.collect()
}

/// Reads what the closing event of a response says in a stream of server-sent
/// events fed in arbitrary chunks: what was used, and the reasoning that was
/// kept from the model.
#[derive(Default)]
pub struct UsageScanner {
    pending: Vec<u8>,
    pub usage: Option<Usage>,
    pub withheld: Vec<Withheld>,
}

impl UsageScanner {
    /// Read a finished `response`: that of the closing event, or the body of one
    /// that was not streamed.
    pub fn read(&mut self, response: &Value) {
        self.usage = usage_of(response).or(self.usage);
        self.withheld = withheld_of(response);
    }

    /// Feed the next bytes of the stream.
    pub fn feed(&mut self, chunk: &[u8]) {
        // What is kept from before has no line end in it.
        let mut read = self.pending.len();
        self.pending.extend_from_slice(chunk);
        while let Some(end) = self.pending[read..].iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=read + end).collect();
            read = 0;
            let line = String::from_utf8_lossy(&line);
            if let Some(data) = line.trim_end().strip_prefix("data:") {
                // Only the closing event is large enough to matter and it names itself early.
                if data.contains("\"response.completed\"")
                    || data.contains("\"response.incomplete\"")
                    || data.contains("\"response.failed\"")
                {
                    if let Some(response) = closed_response(data.trim_start()) {
                        self.read(&response);
                    }
                }
            }
        }
        // A line that never ends must not grow without bound.
        if self.pending.len() > 16 * 1024 * 1024 {
            self.pending.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Mode;

    fn user(text: &str) -> Value {
        json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] })
    }

    fn call(id: &str, command: &str) -> Value {
        json!({ "type": "function_call", "name": "exec_command", "call_id": id, "arguments": json!({ "cmd": command, "workdir": "/repo", "yield_time_ms": 10000 }).to_string() })
    }

    fn output(id: &str, text: &str) -> Value {
        json!({ "type": "function_call_output", "call_id": id, "output": text })
    }

    fn patch(id: &str, path: &str) -> Value {
        json!({ "type": "custom_tool_call", "call_id": id, "name": "apply_patch", "input": format!("*** Begin Patch\n*** Update File: {path}\n@@\n-a\n+b\n*** End Patch\n") })
    }

    fn patched(id: &str) -> Value {
        json!({ "type": "custom_tool_call_output", "call_id": id, "output": "Success. Updated the following files:\nM src/a.rs\n" })
    }

    fn passing_run() -> String {
        let mut run = String::from(
            "============================= test session starts ==============================\ncollected 300 items\n\n",
        );
        for i in 0..300 {
            run.push_str(&format!(
                "tests/test_orders.py::test_case_number_{i} PASSED                              [{:3}%]\n",
                i / 3
            ));
        }
        run + "\n============================= 300 passed in 9.87s ==============================\n"
    }

    /// `cargo clippy` with `n` warnings, as Codex frames it.
    fn clippy(n: usize) -> String {
        let mut out = String::from("    Checking shop v0.1.0 (/repo)\n");
        let lints = [
            ("needless_return", "unneeded `return` statement"),
            ("redundant_clone", "redundant clone"),
        ];
        for i in 0..n {
            let (lint, message) = lints[i % 2];
            out.push_str(&format!(
                "warning: {message}\n  --> src/m{i}.rs:{l}:5\n   |\n{l} |     return value_{i}.clone();\n   |     ^^^^^^^^^^^^^^^^^^^^^^^^\n   |\n   = help: for further information visit https://rust-lang.github.io/rust-clippy/master/index.html#{lint}\n   = note: `#[warn(clippy::{lint})]` on by default\nhelp: remove this\n   |\n{l} -     return value_{i}.clone();\n{l} +     value_{i}\n   |\n\n",
                l = i + 10
            ));
        }
        out.push_str(&format!(
            "warning: `shop` (lib) generated {n} warnings (run `cargo clippy --fix --lib -p shop` to apply {n} suggestions)\n    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.52s\n"
        ));
        format!("Chunk ID: 1a2b\nWall time: 1.2000 seconds\nProcess exited with code 0\nOutput:\n{out}")
    }

    fn file_text() -> String {
        (0..120)
            .map(|i| format!("line {i}: some source text that is long enough to matter\n"))
            .collect()
    }

    fn texts(body: &Value) -> Vec<String> {
        body["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["output"].as_str().map(str::to_string).unwrap_or_default())
            .collect()
    }

    #[test]
    fn commands_are_read_from_every_argument_shape() {
        let c = |v: Value| command_of(&v).map(|r| (r.command, r.workdir));
        assert_eq!(
            c(json!({ "command": ["bash", "-lc", "cat a.py"], "workdir": "/r" })),
            Some(("cat a.py".into(), Some("/r".into())))
        );
        assert_eq!(
            c(json!({ "command": ["rg", "-n", "foo"] })),
            Some(("rg -n foo".into(), None))
        );
        assert_eq!(
            c(json!({ "command": "pytest -q", "cwd": "/r" })),
            Some(("pytest -q".into(), Some("/r".into())))
        );
        assert_eq!(c(json!({ "cmd": "git status" })), Some(("git status".into(), None)));
        assert_eq!(c(json!({ "path": "a.py" })), None);
    }

    #[test]
    fn only_shell_outputs_change_and_everything_else_is_untouched() {
        let diff: String = (0..120)
            .map(|i| format!("-    old_line_{i} = compute({i})\n+    new_line_{i} = compute({i}, True)\n"))
            .collect();
        let run = passing_run();
        let framed = format!("Chunk ID: a1b2c3\nWall time: 9.9123 seconds\nProcess exited with code 0\nOriginal token count: 5460\nOutput:\n{run}");
        let mut body = json!({
            "model": "gpt-test",
            "prompt_cache_key": "conv-1",
            "instructions": "system text",
            "input": [
                user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>"),
                user("run the tests please"),
                { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "opaque==" },
                call("c1", "pytest -v"),
                output("c1", &framed),
                call("c2", "git diff"),
                output("c2", &diff),
                { "type": "function_call", "name": "update_plan", "call_id": "c3", "arguments": "{\"plan\":[]}" },
                output("c3", "Plan updated"),
            ],
            "tools": [{ "type": "function", "name": "shell" }],
            "stream": true,
        });
        let before = body.clone();
        let mut session = Session::default();
        let seen = transform(&mut body, &mut session, None, &Options::default());
        assert_eq!(seen.cwd.as_deref(), Some("/repo"));
        assert_eq!(seen.conversation.as_deref(), Some("conv-1"));
        assert_eq!(seen.model.as_deref(), Some("gpt-test"));
        assert_eq!(seen.first_user_message, "run the tests please");
        assert_eq!(seen.outputs_replaced, 1);
        assert_eq!(seen.called_tools, ["exec_command", "update_plan"]);
        assert_eq!(seen.client_hashes.len(), 9);
        assert_eq!(seen.forwarded_hashes.len(), 9);

        let items = body["input"].as_array().unwrap();
        assert_eq!(items.len(), 9, "no item is added without a graph");
        let short = items[4]["output"].as_str().unwrap();
        assert!(
            short.starts_with("Chunk ID: a1b2c3\nWall time: 9.9123 seconds\nProcess exited with code 0\nOriginal token count: 5460\nOutput:\nok"),
            "the frame stays: {short}"
        );
        assert!(short.len() * 10 < framed.len());
        // Every other item, and every other field, is byte-identical.
        for i in [0, 1, 2, 3, 5, 6, 7, 8] {
            assert_eq!(items[i], before["input"][i], "item {i}");
            assert_eq!(seen.client_hashes[i], seen.forwarded_hashes[i], "item {i}");
        }
        assert_ne!(seen.client_hashes[4], seen.forwarded_hashes[4]);
        for field in ["model", "prompt_cache_key", "instructions", "tools", "stream"] {
            assert_eq!(body[field], before[field], "{field}");
        }

        // The next turn resends the conversation: the same item gets the same bytes.
        let mut again = before.clone();
        again["input"].as_array_mut().unwrap().push(user("thanks"));
        let next = transform(&mut again, &mut session, None, &Options::default());
        assert_eq!(again["input"][4], body["input"][4]);
        assert_eq!(session.saved.outputs_shortened, 1, "decided once");
        // Only the new message is decided (no pack: there is no graph).
        assert_eq!(next.new_decisions, 1);
        assert_eq!(next.contexts_present, 0);
        assert_eq!((next.proxy_break_item, next.client_break_item), (None, None));
    }

    #[test]
    fn a_repeated_output_points_to_its_first_copy_while_that_copy_is_there() {
        let file = file_text();
        let mut body = json!({ "input": [
            call("c1", "cat src/app.py"), output("c1", &file),
            call("c2", "sed -n '1,200p' src/app.py"), output("c2", &file),
            call("c3", "cat small.txt"), output("c3", "short"),
            call("c4", "cat small.txt"), output("c4", "short"),
        ] });
        let mut session = Session::default();
        let seen = transform(&mut body, &mut session, None, &Options::default());
        assert_eq!(seen.outputs_replaced, 1);
        assert_eq!(body["input"][1]["output"], file, "the first copy stays whole");
        assert_eq!(
            body["input"][3]["output"],
            "argus: identical to the output of run 1 of `cat src/app.py` earlier in this conversation (120 lines, first line: \"line 0: some source text that is long enough to matter\"); it is not repeated here.\n"
        );
        assert_eq!(
            body["input"][7]["output"], "short",
            "a small output is cheaper to repeat"
        );
        // Resent on the next turn: the same bytes, and counted once.
        let first = body.clone();
        let mut again = json!({ "input": [call("c1", "cat src/app.py"), output("c1", &file), call("c2", "sed -n '1,200p' src/app.py"), output("c2", &file)] });
        transform(&mut again, &mut session, None, &Options::default());
        assert_eq!(again["input"][3], first["input"][3]);
        assert_eq!(session.saved.outputs_shortened, 1);
        assert_eq!(session.saved.by_rule["repeat_pointer"].items, 1);
        // The agent compacted its history and the first copy is gone: the content is sent again.
        let mut compacted = json!({ "input": [call("c2", "sed -n '1,200p' src/app.py"), output("c2", &file)] });
        transform(&mut compacted, &mut session, None, &Options::default());
        assert_eq!(compacted["input"][1]["output"], file);
        // Switched off.
        let mut off =
            json!({ "input": [call("c1", "cat a"), output("c1", &file), call("c2", "cat a"), output("c2", &file)] });
        transform(
            &mut off,
            &mut Session::default(),
            None,
            &Options {
                shorten_outputs: false,
                ..Options::default()
            },
        );
        assert_eq!(off["input"][3]["output"], file);
    }

    #[test]
    fn a_pointer_names_the_run_it_repeats() {
        // Run A fails, run B passes, run A' fails exactly as A did.
        let a: String = (0..80)
            .map(|i| format!("step {i}: building the order fixtures for the failing case\n"))
            .collect();
        let a = format!("worker 7 did not start, retrying\n{a}");
        let b: String = (0..80)
            .map(|i| format!("step {i}: building the order fixtures for the passing case\n"))
            .collect();
        let items = vec![
            call("c1", "make check"),
            output("c1", &a),
            call("c2", "make check"),
            output("c2", &b),
            call("c3", "make check"),
            output("c3", &a),
        ];
        let mut body = json!({ "input": items.clone() });
        let mut session = Session::default();
        transform(&mut body, &mut session, None, &Options::default());
        let pointer = "argus: identical to the output of run 1 of `make check` earlier in this conversation (81 lines, first line: \"worker 7 did not start, retrying\"); it is not repeated here.\n";
        assert_eq!(body["input"][5]["output"], pointer);
        assert_eq!(body["input"][3]["output"], b.as_str());
        let mut next = json!({ "input": items });
        next["input"].as_array_mut().unwrap().push(user("and now?"));
        transform(&mut next, &mut session, None, &Options::default());
        assert_eq!(next["input"][5]["output"], pointer, "the same bytes next turn");
    }

    #[test]
    fn a_rerun_with_nothing_changed_between_is_sent_whole() {
        let run = clippy(30);
        let items = vec![
            call("c1", "cargo clippy --all-targets"),
            output("c1", &run),
            call("c2", "cargo clippy --all-targets"),
            output("c2", &run),
            call("c3", "cargo clippy --all-targets"),
            output("c3", &run),
        ];
        let mut body = json!({ "input": items.clone() });
        let mut session = Session::default();
        transform(&mut body, &mut session, None, &Options::default());
        let out = texts(&body);
        assert!(
            out[1].contains("Output:\nok: 30 warnings\n"),
            "the first run is shortened: {}",
            out[1]
        );
        assert!(
            out[1].contains("argus: output of `cargo` reduced to its result and its 30 warnings"),
            "{}",
            out[1]
        );
        assert_eq!(out[3], run, "the re-run with nothing changed is sent whole");
        assert!(
            out[5].contains("argus: identical to the output of run 2 of `cargo clippy --all-targets`"),
            "a third identical run points at the second, never at the shortened first: {}",
            out[5]
        );
        let key = output_key(
            "c2",
            "cargo clippy --all-targets",
            run.split("Output:\n").nth(1).unwrap(),
        );
        assert!(session.is_raw_call(&key));
        // Stable on the next turn, and after a settings change.
        let mut next = json!({ "input": items.clone() });
        transform(&mut next, &mut session, None, &Options::default());
        assert_eq!(texts(&next), out);
        let mut off = json!({ "input": items });
        transform(
            &mut off,
            &mut session,
            None,
            &Options {
                shorten_outputs: false,
                ..Options::default()
            },
        );
        assert_eq!(texts(&off), out);
    }

    #[test]
    fn a_rerun_after_apply_patch_is_shortened_again() {
        let run = clippy(30);
        let mut body = json!({ "input": [
            call("c1", "cargo clippy --all-targets"), output("c1", &run),
            patch("p1", "src/a.rs"), patched("p1"),
            call("c2", "cargo clippy --all-targets"), output("c2", &run),
        ] });
        transform(&mut body, &mut Session::default(), None, &Options::default());
        let out = texts(&body);
        assert!(out[1].contains("argus: output of `cargo` reduced"), "{}", out[1]);
        assert!(out[5].contains("argus: output of `cargo` reduced"), "{}", out[5]);
        // A command that may write files counts as an edit too; a read does not.
        let mut write = json!({ "input": [
            call("c1", "cargo clippy --all-targets"), output("c1", &run),
            call("c2", "cargo fmt"), output("c2", ""),
            call("c3", "cargo clippy --all-targets"), output("c3", &run),
        ] });
        transform(&mut write, &mut Session::default(), None, &Options::default());
        assert!(texts(&write)[5].contains("argus: output of `cargo` reduced"));
        let mut read = json!({ "input": [
            call("c1", "cargo clippy --all-targets"), output("c1", &run),
            call("c2", "cat src/a.rs"), output("c2", "fn main() {}\n"),
            call("c3", "cargo clippy --all-targets"), output("c3", &run),
        ] });
        transform(&mut read, &mut Session::default(), None, &Options::default());
        assert_eq!(texts(&read)[5], run);
    }

    #[test]
    fn a_raw_prefix_is_never_shortened() {
        let run = clippy(30);
        let file = file_text();
        let mut body = json!({ "input": [
            call("c1", "ARGUS_RAW=1 cargo clippy --all-targets"), output("c1", &run),
            call("c2", "cat src/app.py"), output("c2", &file),
            call("c3", "LGE_RAW=1 cat src/app.py"), output("c3", &file),
        ] });
        let before = body.clone();
        let seen = transform(&mut body, &mut Session::default(), None, &Options::default());
        assert_eq!(seen.outputs_replaced, 0);
        assert_eq!(body, before, "not reduced and not pointed at");
    }

    #[test]
    fn what_a_raw_command_prints_later_is_sent_whole_too() {
        let run = passing_run();
        let running = |head: &str, text: &str| format!("Chunk ID: ab\nWall time: 10.0 seconds\n{head}Output:\n{text}");
        let started = |id: &str, session: u32| {
            output(
                id,
                &running(
                    &format!("Process running with session ID {session}\nOriginal token count: 9\n"),
                    "collecting ...\n",
                ),
            )
        };
        let ended = |id: &str| output(id, &running("Process exited with code 0\n", &run));
        let tool = |id: &str, name: &str, arguments: Value| json!({ "type": "function_call", "name": name, "call_id": id, "arguments": arguments.to_string() });
        let script = |id: &str, input: &str| json!({ "type": "custom_tool_call", "call_id": id, "name": "exec", "input": input });
        let printed = |id: &str, kind: &str, head: &str, text: &str| {
            json!({ "type": kind, "call_id": id, "output": [
                { "type": "input_text", "text": format!("{head}\nWall time 10.0 seconds\nOutput:\n") },
                { "type": "input_text", "text": text },
            ] })
        };
        let goes_on = |id: &str, session: u32| tool(id, "write_stdin", json!({ "session_id": session, "chars": "" }));
        // How many of the outputs are replaced, and that no other item changes.
        let replaced = |items: Vec<Value>| {
            let mut body = json!({ "input": items.clone() });
            let mut session = Session::default();
            let seen = transform(&mut body, &mut session, None, &later());
            let changed = body["input"]
                .as_array()
                .unwrap()
                .iter()
                .zip(&items)
                .filter(|(a, b)| a != b);
            assert_eq!(changed.count(), seen.outputs_replaced);
            let mut again = json!({ "input": items });
            transform(&mut again, &mut session, None, &later());
            assert_eq!(again, body, "the same bytes on the next request");
            seen.outputs_replaced
        };
        for (command, n) in [
            ("pytest -v", 1),
            ("ARGUS_RAW=1 pytest -v", 0),
            ("cd web && LGE_RAW=1 pytest -v", 0),
            ("bash -lc \"ARGUS_RAW=1 pytest -v\"", 0),
            ("docker exec web bash -lc \"ARGUS_RAW=1 pytest -v\"", 0),
            ("for d in shop web; do ARGUS_RAW=1 pytest -v $d; done", 0),
            ("time ARGUS_RAW=1 pytest -v", 0),
        ] {
            assert_eq!(
                replaced(vec![
                    call("c1", command),
                    started("c1", 4711),
                    goes_on("c2", 4711),
                    ended("c2")
                ]),
                n,
                "{command}"
            );
        }
        // The same text of both: each is judged for itself. A number given again is the new one's.
        let both = vec![
            call("c1", "pytest -v"),
            started("c1", 4711),
            goes_on("c2", 4711),
            ended("c2"),
            call("c3", "ARGUS_RAW=1 pytest -v"),
            started("c3", 4712),
            goes_on("c4", 4712),
            started("c4", 4712),
            goes_on("c5", 4712),
            ended("c5"),
            call("c6", "pytest -v"),
            started("c6", 4712),
            goes_on("c7", 4712),
            ended("c7"),
        ];
        assert_eq!(replaced(both), 2, "that of c2 and that of c7");
        // Typed into a shell that runs on, it holds until the next line is typed there.
        for (lines, n) in [
            (&["pytest -v\n"][..], 1),
            (&["ARGUS_RAW=1 pytest -v\n"], 0),
            (&["ARGUS_RAW=1 pytest -v --pdb\n", "", "\n", "c"], 0),
            (&["ARGUS_RAW=1 pytest -v\n", "pytest -v\n"], 1),
        ] {
            for (shell, n) in [("bash", n), ("ARGUS_RAW=1 bash", 0)] {
                let mut items = vec![call("c1", shell), started("c1", 4711)];
                for (at, line) in lines.iter().enumerate() {
                    let id = format!("t{at}");
                    let arguments = json!({ "session_id": 4711, "chars": line });
                    items.extend([tool(&id, "write_stdin", arguments), ended(&id)]);
                }
                assert_eq!(replaced(items), n, "{shell}: {lines:?}");
            }
        }
        // It stays whole when Codex takes the call it was asked with out of its history, and when
        // the daemon starts anew in between.
        let poll = [goes_on("c2", 4711), ended("c2")];
        let mut items = vec![call("c1", "ARGUS_RAW=1 pytest -v"), started("c1", 4711)];
        items.extend(poll.clone());
        let mut session = Session::default();
        transform(&mut json!({ "input": items }), &mut session, None, &later());
        for restarted in [false, true] {
            if restarted {
                let ledger = session.ledger().clone();
                session = Session::default();
                session.restore(ledger);
            }
            let mut body = json!({ "input": poll.clone() });
            transform(&mut body, &mut session, None, &later());
            assert_eq!(body["input"], json!(poll), "restarted: {restarted}");
        }
        // Scripts: one that is read, one that is not, and one that goes on with another's command.
        let one = |raw: &str| {
            format!(
                "const r = await tools.exec_command({{cmd: \"{raw}pytest -v\", workdir: \"/repo\"}});\ntext(r.output);"
            )
        };
        let many = |raw: &str| {
            format!("for (const d of dirs) {{ const r = await tools.exec_command({{cmd: `cd ${{d}} && {raw}pytest -v`}}); text(r.output); }}")
        };
        for (raw, n) in [("", 1), ("ARGUS_RAW=1 ", 0)] {
            for input in [one(raw), many(raw)] {
                let done = printed("s1", "custom_tool_call_output", "Script completed", &run);
                assert_eq!(replaced(vec![script("s1", &input), done]), n, "{input}");
                // The second form is that of a Codex whose host for scripts began anew.
                for cell in ["3", "g2:1"] {
                    let head = format!("Script running with cell ID {cell}");
                    let running = printed("s1", "custom_tool_call_output", &head, "collecting ...\n");
                    let rest = printed("w1", "function_call_output", "Script completed", &run);
                    let wait = tool("w1", "wait", json!({ "cell_id": cell }));
                    let items = vec![script("s1", &input), running, wait, rest];
                    assert_eq!(replaced(items), n, "{cell}: {input}");
                }
            }
            // A script that goes on with it, by its number or by what an earlier one noted.
            for started in [
                r#"{"chunk_id":"ab","wall_time_seconds":10.0,"session_id":4711,"output":""}"#,
                "still running (4711)",
            ] {
                for id in ["4711", "load(\"sid\")"] {
                    let input = format!("const r = await tools.exec_command({{cmd: \"{raw}pytest -v\", yield_time_ms: 1000}});\nstore(\"sid\", r.session_id); tell(r);");
                    let next = format!(
                        "const r = await tools.write_stdin({{session_id: {id}, chars: \"\"}});\ntext(r.output);"
                    );
                    let mut items = vec![
                        script("s1", &input),
                        printed("s1", "custom_tool_call_output", "Script completed", started),
                        script("s2", &next),
                        printed("s2", "custom_tool_call_output", "Script completed", &run),
                    ];
                    assert_eq!(replaced(items.clone()), n, "{raw}{started} {id}");
                    // The same number asked for directly.
                    items.splice(2.., [goes_on("c2", 4711), ended("c2")]);
                    assert_eq!(replaced(items.clone()), n, "{raw}{started} directly");
                    // The script had run on itself before it printed the number.
                    let running = printed("s1", "custom_tool_call_output", "Script running with cell ID 3", "");
                    let wait = tool("w1", "wait", json!({ "cell_id": "3" }));
                    let rest = printed("w1", "function_call_output", "Script completed", started);
                    items.splice(1..2, [running, wait, rest]);
                    assert_eq!(replaced(items), n, "{raw}{started} after a wait");
                }
            }
        }
    }

    #[test]
    fn nothing_is_left_out_of_what_a_tool_without_a_command_gave() {
        let run = passing_run();
        let sent = |arguments: Value| {
            let mut item = call("c1", "x");
            item["name"] = "run".into();
            item["namespace"] = "mcp__box__".into();
            item["arguments"] = arguments.to_string().into();
            let mut body = json!({ "input": [item, output("c1", &run)] });
            transform(&mut body, &mut Session::default(), None, &later());
            body["input"][1]["output"].as_str().unwrap().to_string()
        };
        assert_eq!(sent(json!({ "suite": "all" })), run);
        // One that takes a command can be asked for the whole.
        let command = sent(json!({ "command": "pytest -v" }));
        assert!(
            command.ends_with("Running it again with ARGUS_RAW=1 in front of the command prints it whole.\n"),
            "{command}"
        );
        assert_eq!(sent(json!({ "command": "ARGUS_RAW=1 pytest -v" })), run);
        // The same text from both, in one request and in the next one.
        let asked = |id: &str, arguments: Value| {
            let mut item = call(id, "x");
            item["name"] = "run".into();
            item["namespace"] = "mcp__box__".into();
            item["arguments"] = arguments.to_string().into();
            item
        };
        let items = json!([
            asked("c1", json!({ "command": "pytest -v" })),
            output("c1", &run),
            asked("c2", json!({ "run": 7 })),
            output("c2", &run),
        ]);
        let mut session = Session::default();
        for _ in 0..2 {
            let mut body = json!({ "input": items });
            transform(&mut body, &mut session, None, &later());
            assert_eq!(body["input"][1]["output"], json!(command));
            assert_eq!(body["input"][3]["output"], json!(run));
        }
    }

    #[test]
    fn turning_shortening_off_mid_conversation_keeps_past_items() {
        let run = clippy(30);
        let first = vec![call("c1", "cargo clippy --all-targets"), output("c1", &run)];
        let mut session = Session::default();
        let mut body = json!({ "input": first.clone() });
        transform(&mut body, &mut session, None, &Options::default());
        let shortened = body["input"][1].clone();
        assert_ne!(shortened, first[1]);
        let off = Options {
            shorten_outputs: false,
            ..Options::default()
        };
        let mut items = first.clone();
        items.extend([call("c2", "pytest -v"), output("c2", &passing_run())]);
        let mut next = json!({ "input": items.clone() });
        let seen = transform(&mut next, &mut session, None, &off);
        assert_eq!(next["input"][1], shortened, "the old item keeps its bytes");
        assert_eq!(next["input"][3], items[3], "a new item is untouched");
        assert_eq!(seen.proxy_break_item, None);
        // Switched on again: the item decided while it was off stays as it was.
        let mut again = json!({ "input": items.clone() });
        transform(&mut again, &mut session, None, &Options::default());
        assert_eq!(again["input"][3], items[3]);
    }

    #[test]
    fn a_pointer_survives_a_settings_change() {
        let file = file_text();
        let items = vec![
            call("c1", "cat src/app.py"),
            output("c1", &file),
            call("c2", "cat src/app.py"),
            output("c2", &file),
        ];
        let mut session = Session::default();
        let mut body = json!({ "input": items.clone() });
        transform(&mut body, &mut session, None, &Options::default());
        let pointer = body["input"][3].clone();
        assert_ne!(pointer, items[3]);
        for opts in [
            Options {
                shorten_outputs: false,
                ..Options::default()
            },
            Options {
                rules: crate::rules::RuleModes::all(Mode::Off),
                ..Options::default()
            },
            Options {
                holdout: true,
                ..Options::default()
            },
        ] {
            let mut again = json!({ "input": items.clone() });
            transform(&mut again, &mut session, None, &opts);
            assert_eq!(again["input"][3], pointer, "{opts:?}");
        }
    }

    #[test]
    fn promotion_from_shadow_to_on_applies_to_new_items_only() {
        let lock: String = {
            let mut text = String::from("# This file is automatically @generated by Cargo.\nversion = 4\n\n");
            for i in 0..80 {
                text.push_str(&format!(
                    "[[package]]\nname = \"crate-number-{i}\"\nversion = \"1.{i}.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{:064x}\"\n\n",
                    i * 7919
                ));
            }
            text
        };
        let mut session = Session::default();
        let first = vec![call("c1", "cat Cargo.lock"), output("c1", &lock)];
        let mut body = json!({ "input": first.clone() });
        transform(&mut body, &mut session, None, &Options::default());
        assert_eq!(body["input"][1], first[1], "lockfile is in shadow by default");
        assert_eq!(session.saved.by_rule["lockfile"].shadow_items, 1);
        let mut on = Options::default();
        on.rules.lockfile = Mode::On;
        let mut items = first.clone();
        items.extend([call("c2", "cat Cargo.lock"), output("c2", &lock)]);
        let mut next = json!({ "input": items });
        transform(&mut next, &mut session, None, &on);
        assert_eq!(next["input"][1], first[1], "decided in shadow: stays as it was");
        let new = next["input"][3]["output"].as_str().unwrap();
        assert!(
            new.starts_with("argus: Cargo.lock shown as its package list (80 packages"),
            "{new}"
        );
        assert_eq!(session.saved.by_rule["lockfile"].items, 1);
    }

    #[test]
    fn holdout_forwards_bodies_byte_identical_and_counts_what_would_be_saved() {
        let run = clippy(30);
        let file = file_text();
        let mut body = json!({ "input": [
            call("c1", "cargo clippy --all-targets"), output("c1", &run),
            call("c2", "cat src/app.py"), output("c2", &file),
            call("c3", "cat src/app.py"), output("c3", &file),
        ] });
        let before = body.clone();
        let mut session = Session::default();
        let opts = Options {
            holdout: true,
            ..Options::default()
        };
        let seen = transform(&mut body, &mut session, None, &opts);
        assert_eq!(body, before);
        assert_eq!(seen.outputs_replaced, 0);
        assert_eq!(seen.removed_present, 0);
        let check = session.saved.by_rule["check"];
        assert_eq!((check.items, check.shadow_items), (0, 1));
        assert!(check.shadow_tokens_after < check.shadow_tokens_before);
        assert_eq!(session.saved.by_rule["repeat_pointer"].shadow_items, 1);
        assert_eq!(session.saved.outputs_shortened, 0);
    }

    #[test]
    fn exit_codes_and_running_states_are_read_from_every_frame() {
        let status = |raw: &str, lines: bool| match unframe(raw, lines) {
            Framed::Plain { status, .. } | Framed::Json { status, .. } => status,
            Framed::JsonLines { lines, .. } => lines.iter().find_map(|(_, e)| e.as_ref()).unwrap().status,
        };
        let done = |code| RunStatus {
            exit: Some(code),
            running: false,
            masked: false,
        };
        let running = RunStatus {
            exit: None,
            running: true,
            masked: false,
        };
        assert_eq!(
            status("Exit code: 2\nWall time: 1.0 seconds\nOutput:\nx", false),
            done(2)
        );
        assert_eq!(
            status(
                "Chunk ID: ab\nWall time: 1.0 seconds\nProcess exited with code -1\nOutput:\nx",
                false
            ),
            done(-1)
        );
        assert_eq!(
            status("Chunk ID: ab\nWall time: 10.0 seconds\nProcess running with session ID 4711\nOriginal token count: 9\nOutput:\nx", false),
            running
        );
        assert_eq!(
            status(
                r#"{"output":"x","metadata":{"exit_code":1,"duration_seconds":0.5}}"#,
                false
            ),
            done(1)
        );
        assert_eq!(
            status(
                r#"{"chunk_id":"ab","wall_time_seconds":0.5,"exit_code":3,"output":"x"}"#,
                true
            ),
            done(3)
        );
        assert_eq!(
            status(
                r#"{"chunk_id":"ab","wall_time_seconds":10.0,"session_id":17,"output":"x"}"#,
                true
            ),
            running
        );
        assert_eq!(status("no frame at all", false), RunStatus::default());
        // JSON lines are read only from what a script printed.
        assert!(matches!(
            unframe(
                r#"{"chunk_id":"ab","wall_time_seconds":0.5,"exit_code":3,"output":"x"}"#,
                false
            ),
            Framed::Json { .. }
        ));
        // A key the exec result does not have: not an exec result.
        assert!(!matches!(
            unframe(r#"{"chunk_id":"ab","exit_code":3,"output":"x","path":"a"}"#, true),
            Framed::JsonLines { .. }
        ));
    }

    #[test]
    fn json_lines_splice_keeps_every_byte_outside_the_output() {
        let line = r#"{"chunk_id":"ab","wall_time_seconds":3.458e-6,"exit_code":0,"original_token_count":12,"output":"a\u001b[1m\"b\"\n"}"#;
        let raw = format!("Warning: truncated output (original token count: 9)\nTotal output lines: 3\n\n{line}\nnot json\n{{\"chunk_id\":\"cut");
        let Framed::JsonLines { head, lines } = unframe(&raw, true) else {
            panic!("not read as JSON lines");
        };
        assert_eq!(
            head,
            "Warning: truncated output (original token count: 9)\nTotal output lines: 3\n\n"
        );
        assert_eq!(lines.len(), 3);
        let exec = lines[0].1.as_ref().unwrap();
        assert_eq!(exec.output, "a\u{1b}[1m\"b\"\n");
        assert!(lines[1].1.is_none() && lines[2].1.is_none());
        assert_eq!(rejoin(&head, &lines, &[None, None, None]), raw);
        let spliced = rejoin(&head, &lines, &[Some("ok".to_string()), None, None]);
        assert_eq!(
            spliced,
            raw.replace(r#""a\u001b[1m\"b\"\n""#, r#""ok""#),
            "only the output token changes"
        );
        // An escape serde_json would write differently: the line is left alone.
        let other = r#"{"chunk_id":"ab","exit_code":0,"output":"a\/b"}"#;
        let Framed::JsonLines { lines, .. } = unframe(other, true) else {
            panic!()
        };
        assert!(lines[0].1.is_none());
    }

    #[test]
    fn an_output_without_a_known_command_is_judged_by_its_content() {
        // A script run (code mode) with two commands, each printed by its own
        // text() call: each part is matched to its command.
        let listing: String = (0..200)
            .map(|i| {
                format!(
                    "src/mod_{}/views.py:{}:    return render(request, template)\n",
                    i % 25,
                    i
                )
            })
            .collect();
        let mut body = json!({ "input": [
            { "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": "const r = await tools.exec_command({cmd: 'pytest -v'}); text(r.output);\nconst s = await tools.exec_command({cmd: 'rg -n render src'}); text(s.output);" },
            { "type": "custom_tool_call_output", "call_id": "s1", "output": [
                { "type": "input_text", "text": "Script completed\nWall time 9.9 seconds\nOutput:\n" },
                { "type": "input_text", "text": passing_run() },
                { "type": "input_image", "image_url": "data:image/png;base64,AAAA" },
                { "type": "input_text", "text": listing },
            ] },
            output("zz", &passing_run()),
            output("yy", "a short note"),
            { "type": "function_call_output", "call_id": "m1", "output": "Wall time: 0.1 seconds\nOutput:\n{\"rows\": [1, 2, 3]}" },
        ] });
        let before = body.clone();
        let mut session = Session::default();
        let seen = transform(&mut body, &mut session, None, &Options::default());
        let parts = body["input"][1]["output"].as_array().unwrap();
        assert_eq!(seen.outputs_replaced, 3);
        assert_eq!(parts.len(), 4, "the number of parts never changes");
        assert_eq!(parts[0], before["input"][1]["output"][0]);
        assert!(parts[1]["text"].as_str().unwrap().starts_with("ok"), "{}", parts[1]);
        assert!(
            parts[1]["text"]
                .as_str()
                .unwrap()
                .contains("argus: output of `pytest` reduced"),
            "matched to its command: {}",
            parts[1]
        );
        assert_eq!(parts[2], before["input"][1]["output"][2]);
        assert!(
            parts[3]["text"]
                .as_str()
                .unwrap()
                .contains("argus: 25 of 200 matching lines shown"),
            "{}",
            parts[3]
        );
        assert!(body["input"][2]["output"].as_str().unwrap().starts_with("ok"));
        assert_eq!(
            body["input"][0], before["input"][0],
            "the script itself is never touched"
        );
        assert_eq!(body["input"][3], before["input"][3]);
        assert_eq!(
            body["input"][4], before["input"][4],
            "an unrecognised result passes through"
        );
        // Decided once: the same request again gives the same bytes.
        let mut again = before.clone();
        transform(&mut again, &mut session, None, &Options::default());
        assert_eq!(again, body);
        assert_eq!(session.saved.outputs_shortened, 3, "each item counted once");
    }

    #[test]
    fn json_from_a_tool_that_is_not_a_file_reader_is_minified() {
        let rows: Vec<Value> = (0..200)
            .map(|i| json!({ "id": i, "name": format!("order {i}"), "status": "open" }))
            .collect();
        let pretty = serde_json::to_string_pretty(&json!({ "rows": rows })).unwrap();
        let framed = format!("Wall time: 0.1000 seconds\nOutput:\n{pretty}");
        let mut body = json!({ "input": [
            { "type": "function_call", "name": "query", "namespace": "mcp__db__", "call_id": "m1", "arguments": "{}" },
            output("m1", &framed),
            { "type": "function_call", "name": "read_file", "namespace": "mcp__fs__", "call_id": "m2", "arguments": "{}" },
            output("m2", &framed),
        ] });
        let seen = transform(&mut body, &mut Session::default(), None, &Options::default());
        assert_eq!(seen.outputs_replaced, 1);
        assert_eq!(seen.called_tools, ["mcp__db__query", "mcp__fs__read_file"]);
        let small = body["input"][1]["output"].as_str().unwrap();
        assert!(
            small.starts_with("Wall time: 0.1000 seconds\nOutput:\n{\"rows\":[{\"id\":0,"),
            "{small}"
        );
        assert_eq!(
            body["input"][3]["output"],
            framed.as_str(),
            "a file tool's output stays"
        );
    }

    #[test]
    fn paths_are_folded_and_progress_noise_is_measured_in_shadow() {
        let paths: String = (0..120)
            .map(|i| format!("crates/argus-proxy/src/module_number_{}/file_{i}.rs\n", i / 30))
            .collect();
        let mut install: String = (0..150)
            .map(|i| format!("Collecting package-number-{i}==1.{i}.0\n  Downloading package_number_{i}-1.{i}.0-py3-none-any.whl (12 kB)\n"))
            .collect();
        install.push_str("Installing collected packages: many\nSuccessfully installed 150 packages\n");
        let framed = format!("Chunk ID: 9f\nWall time: 3.1000 seconds\nProcess exited with code 0\nOutput:\n{install}");
        let mut body = json!({ "input": [
            call("c1", "git ls-files"), output("c1", &paths),
            call("c2", "pip install -r requirements.txt"), output("c2", &framed),
        ] });
        let mut session = Session::default();
        let mut opts = Options::default();
        // It would cut the long list of the install.
        opts.rules.long_output = Mode::Off;
        let seen = transform(&mut body, &mut session, None, &opts);
        let folded = body["input"][1]["output"].as_str().unwrap();
        assert!(folded.starts_with(&crate::fold::header()), "{folded}");
        assert_eq!(crate::fold::unfold_paths(folded), paths, "lossless");
        assert_eq!(session.saved.by_rule["path_fold"].items, 1);
        let noise = session.saved.by_rule.get("noise").copied().unwrap_or_default();
        assert_eq!(noise.items, 0, "noise is in shadow by default");
        assert_eq!(noise.shadow_items, 1, "{:?}", session.saved.by_rule);
        let mut on = opts.clone();
        on.rules.noise = Mode::On;
        let mut again = json!({ "input": [call("c9", "pip install -r requirements.txt"), output("c9", &framed)] });
        transform(&mut again, &mut Session::default(), None, &on);
        let short = again["input"][1]["output"].as_str().unwrap();
        assert!(
            short.ends_with("argus: 301 progress lines of `pip install` left out (exit code 0).\n"),
            "{short}"
        );
        // Without a known exit code 0, progress lines stay.
        let unknown = json!({ "input": [call("c8", "pip install -r requirements.txt"), output("c8", &install)] });
        let mut unknown_body = unknown.clone();
        transform(&mut unknown_body, &mut Session::default(), None, &on);
        assert_eq!(unknown_body, unknown);
        assert!(seen.outputs_replaced >= 1);
    }

    #[test]
    fn reruns_and_rereads_are_measured_as_deltas_in_shadow() {
        let log = |changed: &str| -> String {
            (0..150)
                .map(|i| {
                    if i == 75 {
                        format!("{changed}\n")
                    } else {
                        format!("job {i}: compiled the module for the order service in release mode\n")
                    }
                })
                .collect()
        };
        let file = file_text();
        let middle: String = file.lines().skip(9).take(51).map(|l| format!("{l}\n")).collect();
        let mut body = json!({ "input": [
            call("c1", "make all"), output("c1", &log("job 75: failed")),
            call("c2", "make all"), output("c2", &log("job 75: done")),
            call("c3", "cat src/app.py"), output("c3", &file),
            call("c4", "sed -n '10,60p' src/app.py"), output("c4", &middle),
        ] });
        let before = body.clone();
        let mut session = Session::default();
        let mut opts = Options::default();
        // It would leave out what the second ones have in common with the first.
        opts.rules.repeat_lines = Mode::Off;
        transform(&mut body, &mut session, None, &opts);
        assert_eq!(body, before, "measured only");
        assert_eq!(session.saved.by_rule["rerun_delta"].shadow_items, 1);
        assert_eq!(session.saved.by_rule["read_delta"].shadow_items, 1);
        let r = session.saved.by_rule["read_delta"];
        assert!(r.shadow_tokens_after * 5 < r.shadow_tokens_before, "{r:?}");
        // Switched off, nothing is measured.
        let mut off = opts;
        off.rules.rerun_delta = Mode::Off;
        off.rules.read_delta = Mode::Off;
        let mut quiet = Session::default();
        transform(&mut before.clone(), &mut quiet, None, &off);
        assert!(!quiet.saved.by_rule.contains_key("rerun_delta") && !quiet.saved.by_rule.contains_key("read_delta"));
    }

    #[test]
    fn removed_tokens_are_summed_over_the_items_present() {
        let run = clippy(30);
        let mut session = Session::default();
        let opts = Options::default();
        let one = vec![call("c1", "cargo clippy --all-targets"), output("c1", &run)];
        let mut body = json!({ "input": one.clone() });
        let first = transform(&mut body, &mut session, None, &opts);
        assert!(first.removed_present > 1000, "{}", first.removed_present);
        let mut two = one.clone();
        two.extend([call("c2", "pytest -v"), output("c2", &passing_run())]);
        let mut body = json!({ "input": two.clone() });
        let second = transform(&mut body, &mut session, None, &opts);
        assert!(second.removed_present > first.removed_present);
        let mut body = json!({ "input": two });
        let third = transform(&mut body, &mut session, None, &opts);
        assert_eq!(
            third.removed_present, second.removed_present,
            "replayed items count every time"
        );
        // After a compaction the items are gone, and so is what they removed.
        let mut body = json!({ "input": [user("summary of the work so far")] });
        let after = transform(&mut body, &mut session, None, &opts);
        assert_eq!(after.removed_present, 0);
        assert_eq!(after.client_break_item, Some(0));
    }

    /// An output of `argus wrap` with `lines` lines, for a command that printed `whole` tokens.
    fn came_short(lines: usize, whole: usize) -> (String, usize) {
        let text: String = (0..lines).map(|n| format!("line {n} of what is shown\n")).collect();
        let shown = argus_retrieve::budget::count(&text);
        let closing = wrapped::line("one line per commit", shown, whole, None);
        (format!("{text}{closing}\n"), shown)
    }

    /// The numbers of [`wrapped::Counts`].
    fn numbers(session: &Session) -> (u64, u64, u64, u64) {
        let c = session.saved.wrapped;
        (c.commands, c.tokens_before, c.tokens_after, c.opened)
    }

    fn later() -> Options {
        Options {
            first_request: false,
            ..Options::default()
        }
    }

    #[test]
    fn what_argus_wrap_took_out_is_missing_from_every_request_with_the_output() {
        let count = argus_retrieve::budget::count;
        let mut asked = call("c1", "git log -20");
        asked["arguments"] = json!({ "cmd": "git log -20", "max_output_tokens": 4000 })
            .to_string()
            .into();
        let ((log, log_shown), (ps, ps_shown)) = (came_short(5, 6607), came_short(400, 61_766));
        let items = vec![
            user("what changed?"),
            asked,
            output("c1", &log),
            // A longer one: Codex would have passed on 10,000 tokens of it.
            call("c2", "ps aux"),
            output("c2", &ps),
        ];
        let (log_room, ps_room) = (4_000 - count(&log), 10_000 - count(&ps));
        for holdout in [false, true] {
            let opts = Options { holdout, ..later() };
            let mut session = Session::default();
            for n in 1..4 {
                let mut body = json!({ "input": items.clone() });
                let seen = transform(&mut body, &mut session, None, &opts);
                assert_eq!(body["input"], json!(items), "nothing is changed on top");
                let removed = (log_room + ps_room) as i64;
                assert_eq!(seen.removed_present, removed, "request {n}, held out: {holdout}");
            }
            let shown = (log_shown + ps_shown) as u64;
            let removed = (log_room + ps_room) as u64;
            assert_eq!(numbers(&session), (2, shown + removed, shown, 0), "each output once");
        }
        // A model with less room: the shorter output fills it already.
        let mut session = Session::default();
        let opts = Options {
            codex_limit: 1_000,
            ..later()
        };
        let mut body = json!({ "input": items });
        let seen = transform(&mut body, &mut session, None, &opts);
        assert_eq!(seen.removed_present, 1_000 - count(&log) as i64);
    }

    #[test]
    fn what_a_conversation_starts_with_was_counted_in_another() {
        let (log, shown) = came_short(5, 700);
        let removed = 700 - shown as i64;
        let mut items = vec![user("what changed?"), call("c1", "git log -9"), output("c1", &log)];
        let mut session = Session::default();
        let first = transform(
            &mut json!({ "input": items.clone() }),
            &mut session,
            None,
            &Options::default(),
        );
        assert_eq!(first.removed_present, removed, "the request is shorter all the same");
        assert_eq!(numbers(&session), (0, 0, 0, 0));
        items.extend([call("c2", "git log -8"), output("c2", &log)]);
        let second = transform(&mut json!({ "input": items }), &mut session, None, &later());
        assert_eq!(second.removed_present, 2 * removed);
        assert_eq!(numbers(&session), (1, 700, shown as u64, 0));
    }

    #[test]
    fn a_refused_request_counts_its_wrapped_outputs_once() {
        let (log, shown) = came_short(5, 700);
        let items = json!([user("what changed?"), call("c1", "git log -9"), output("c1", &log)]);
        let mut session = Session::default();
        for _ in 0..2 {
            transform(&mut json!({ "input": items.clone() }), &mut session, None, &later());
            session.revert_new();
            let again = transform(&mut json!({ "input": items.clone() }), &mut session, None, &later());
            assert_eq!(again.removed_present, 700 - shown as i64);
            assert_eq!(numbers(&session), (1, 700, shown as u64, 0));
        }
    }

    #[test]
    fn only_what_commands_print_is_searched_for_the_closing_line() {
        let (log, shown) = came_short(5, 700);
        let tool = |name: &str, arguments: Value| {
            let mut item = call("c1", "x");
            item["name"] = name.into();
            item["arguments"] = arguments.to_string().into();
            item
        };
        let counted = |call: Value, text: &str| {
            let mut session = Session::default();
            let mut body = json!({ "input": [user("look"), call, output("c1", text)] });
            transform(&mut body, &mut session, None, &later());
            numbers(&session)
        };
        let one = (1, 700, shown as u64, 0);
        assert_eq!(counted(call("c1", "git log -9"), &log), one);
        // What a command that runs on prints later.
        assert_eq!(
            counted(tool("write_stdin", json!({ "session_id": 1, "chars": "" })), &log),
            one
        );
        assert_eq!(counted(tool("wait", json!({ "cell_id": "1" })), &log), one);
        assert_eq!(counted(tool("fetch_page", json!({ "url": "x" })), &log), (0, 0, 0, 0));
        // A file that quotes some, however few tokens they name.
        for command in [
            "cat notes.md",
            "sed -n 1,200p notes.md",
            "cd docs && head -300 notes.md",
        ] {
            for quoted in [(1850, 6607), (40, 6607)] {
                let quoted = wrapped::line("one line per commit", quoted.0, quoted.1, None);
                let text = format!("{}{quoted}\n", "a line of the notes\n".repeat(60));
                assert_eq!(counted(call("c1", command), &text), (0, 0, 0, 0), "{command}");
            }
        }
        // Of a lock file that is what the wrapper says.
        assert_eq!(counted(call("c1", "cat Cargo.lock"), &log), one);
        // The same for several files at once, and for a script.
        let script = |command: &str| {
            let input = format!("const r = await tools.exec_command({{cmd: \"{command}\"}});\ntext(r.output);");
            json!({ "type": "custom_tool_call", "call_id": "c1", "name": "exec", "input": input })
        };
        for (command, found) in [
            ("cat a.md b.md", (0, 0, 0, 0)),
            ("sed -n 1,90p a.md && sed -n 1,90p b.md", (0, 0, 0, 0)),
            ("cat a.md && git log -9", one),
            ("cat Cargo.lock && cat a.md", one),
        ] {
            assert_eq!(counted(call("c1", command), &log), found, "{command}");
            assert_eq!(counted(script(command), &log), found, "script: {command}");
        }
    }

    #[test]
    fn an_output_is_counted_when_it_is_new_and_only_then() {
        let file = "/tmp/argus-501/3f2a9c1b04.txt";
        // A search in a kept file that finds nothing has opened it as well.
        let nothing = [
            user("look"),
            call("c1", &format!("rg -n nothing {file}")),
            output("c1", ""),
            call("c2", &format!("rg -n more {file}")),
            output(
                "c2",
                "Chunk ID: ab\nWall time: 0.0 seconds\nProcess exited with code 1\nOutput:\n",
            ),
        ];
        let mut session = Session::default();
        for _ in 0..3 {
            transform(&mut json!({ "input": nothing.clone() }), &mut session, None, &later());
            assert_eq!(numbers(&session), (0, 0, 0, 2));
        }
        // Of a script that prints nothing Codex sends only the head, the same text for both.
        let script = |id: &str, input: &str| json!({ "type": "custom_tool_call", "call_id": id, "name": "exec", "input": input });
        let silent = |id: &str| {
            json!({ "type": "custom_tool_call_output", "call_id": id, "output": [
                { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
            ] })
        };
        for input in [
            format!("const r = await tools.exec_command({{cmd: \"rg -n nothing {file}\"}});\ntext(r.output);"),
            format!("for (const f of [\"{file}\"]) {{ const r = await tools.exec_command({{cmd: `rg -n x ${{f}}`}}); if (r.output) text(r.output); }}"),
        ] {
            let items = [user("look"), script("s1", &input), silent("s1"), script("s2", &input), silent("s2")];
            let mut session = Session::default();
            for restarted in [false, false, true] {
                if restarted {
                    let (ledger, saved) = (session.ledger().clone(), session.saved.clone());
                    session = Session::default();
                    session.restore(ledger);
                    session.saved = saved;
                }
                transform(&mut json!({ "input": items.clone() }), &mut session, None, &later());
                assert_eq!(numbers(&session), (0, 0, 0, 2), "restarted: {restarted}, {input}");
            }
        }
        // The same large output twice: the second is a pointer to the first. When Codex takes the
        // first out of its history, the second is decided anew, and counts no second time.
        let text: String = (0..300)
            .map(|n| format!("{n:07x} fix number {n} of the shop\n"))
            .collect();
        let shown = argus_retrieve::budget::count(&text);
        let log = format!("{text}{}\n", wrapped::line("one line per commit", shown, 9_900, None));
        let items = [
            user("look"),
            call("c1", "git log -300"),
            output("c1", &log),
            call("c2", "git log -300"),
            output("c2", &log),
        ];
        let mut session = Session::default();
        let mut body = json!({ "input": items.clone() });
        transform(&mut body, &mut session, None, &later());
        assert_ne!(body["input"][4], items[4], "a pointer");
        let counted = numbers(&session);
        assert_eq!(counted.0, 2);
        let mut body = json!({ "input": [items[0], items[3], items[4]] });
        transform(&mut body, &mut session, None, &later());
        assert_eq!(body["input"][2], items[4], "whole again");
        assert_eq!(numbers(&session), counted);
    }

    #[test]
    fn a_whole_output_is_opened_once_a_call() {
        let file = "/tmp/argus-501/3f2a9c1b04.txt";
        let opened = |call: Value, out: Value| {
            let mut session = Session::default();
            let mut body = json!({ "input": [user("look"), call, out] });
            transform(&mut body, &mut session, None, &later());
            session.saved.wrapped.opened
        };
        let read = format!("sed -n 1,20p {file}");
        assert_eq!(opened(call("c1", &read), output("c1", "commit 6dab0229\n")), 1);
        let script =
            |input: String| json!({ "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": input });
        let printed = json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": [
            { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
            { "type": "input_text", "text": "the log" },
            { "type": "input_text", "text": "commit 6dab0229\n" },
        ] });
        for input in [
            format!("const r = await tools.exec_command({{cmd: \"{read}\"}});\ntext(\"the log\");\ntext(r.output);"),
            // One that cannot be read command by command.
            format!("for (const f of [\"{file}\"]) {{ const r = await tools.exec_command({{cmd: `cat ${{f}}`}}); text(\"the log\"); text(r.output); }}"),
        ] {
            assert_eq!(opened(script(input.clone()), printed.clone()), 1, "{input}");
        }
        assert_eq!(opened(call("c1", &format!("rm {file}")), output("c1", "")), 0);
    }

    #[test]
    fn the_prefix_monitor_tells_proxy_breaks_from_client_breaks() {
        let run = clippy(30);
        let items = vec![
            user("fix the warnings"),
            call("c1", "cargo clippy --all-targets"),
            output("c1", &run),
        ];
        let mut session = Session::default();
        for _ in 0..2 {
            let mut body = json!({ "input": items.clone() });
            let seen = transform(&mut body, &mut session, None, &Options::default());
            assert_eq!((seen.proxy_break_item, seen.client_break_item), (None, None));
        }
        assert_eq!(session.prefix, crate::session::PrefixStats::default());
        // A forced re-decision: the item gets other bytes while the client's are the same.
        session.forget_outputs();
        let mut off = Options::default();
        off.rules.check = Mode::Off;
        let mut body = json!({ "input": items.clone() });
        let seen = transform(&mut body, &mut session, None, &off);
        assert_eq!(seen.proxy_break_item, Some(2));
        assert_eq!(session.prefix.proxy_breaks, 1);
        assert_eq!(session.prefix.first_proxy_break_item, Some(2));
        assert_eq!(session.prefix.client_breaks, 0);
        // A compaction replaces the items: a client break, not a proxy one.
        let mut body = json!({ "input": [user("compacted summary"), call("c9", "ls"), output("c9", "a\nb\n")] });
        let seen = transform(&mut body, &mut session, None, &Options::default());
        assert_eq!((seen.proxy_break_item, seen.client_break_item), (None, Some(0)));
        assert_eq!((session.prefix.proxy_breaks, session.prefix.client_breaks), (1, 1));
    }

    #[test]
    fn a_retry_makes_only_this_requests_new_decisions_raw() {
        let run = clippy(30);
        let mut session = Session::default();
        let opts = Options::default();
        let one = vec![call("c1", "cargo clippy --all-targets"), output("c1", &run)];
        let mut body = json!({ "input": one.clone() });
        transform(&mut body, &mut session, None, &opts);
        let old = body["input"][1].clone();
        let saved = session.saved.clone();
        let prefix = session.prefix.clone();

        let mut two = one.clone();
        two.extend([call("c2", "pytest -v"), output("c2", &passing_run())]);
        let mut body = json!({ "input": two.clone() });
        let seen = transform(&mut body, &mut session, None, &opts);
        assert_eq!(seen.new_decisions, 1);
        assert_ne!(body["input"][3], two[3]);
        session.revert_new();
        assert_eq!(session.saved, saved, "the counters go back");
        let mut retry = json!({ "input": two.clone() });
        let seen = transform(&mut retry, &mut session, None, &opts);
        assert_eq!(seen.new_decisions, 0);
        assert_eq!(retry["input"][1], old, "an old decision replays");
        assert_eq!(retry["input"][3], two[3], "the new one is sent as it is");
        assert_eq!(session.saved, saved);
        assert_eq!(session.prefix, prefix, "a retry is not a cache break");
    }

    #[test]
    fn bodies_of_another_shape_pass_through() {
        for mut body in [
            json!({}),
            json!({ "input": "a plain string" }),
            json!({ "messages": [{ "role": "user", "content": "hi" }] }),
            json!([1, 2, 3]),
        ] {
            let before = body.clone();
            transform(&mut body, &mut Session::default(), None, &Options::default());
            assert_eq!(body, before);
        }
    }

    #[test]
    fn a_json_framed_output_keeps_its_frame() {
        let run = passing_run();
        let framed = json!({ "output": run, "metadata": { "exit_code": 0, "duration_seconds": 9.9 } }).to_string();
        let mut body = json!({ "input": [call("c1", "pytest -v"), output("c1", &framed)] });
        transform(&mut body, &mut Session::default(), None, &Options::default());
        let new: Value = serde_json::from_str(body["input"][1]["output"].as_str().unwrap()).unwrap();
        assert!(new["output"].as_str().unwrap().starts_with("ok"), "{new}");
        assert_eq!(new["metadata"]["exit_code"], 0);
        // A non-zero exit with a passing tally is not called a pass.
        let failed = json!({ "output": run, "metadata": { "exit_code": 1, "duration_seconds": 9.9 } }).to_string();
        let mut body = json!({ "input": [call("c1", "pytest -v"), output("c1", &failed)] });
        transform(&mut body, &mut Session::default(), None, &Options::default());
        assert_eq!(body["input"][1]["output"], failed.as_str());
    }

    #[test]
    fn typed_messages_are_told_from_what_the_agent_adds() {
        let typed = user("please fix the login bug");
        let mut tagged = user("# AGENTS.md instructions for /repo\n\n<INSTRUCTIONS>\nbe nice\n</INSTRUCTIONS>");
        assert!(!is_injected(&typed, "please fix the login bug"));
        assert!(is_injected(&tagged, "# AGENTS.md instructions for /repo"));
        for text in [
            "<environment_context>\n<cwd>/r</cwd>",
            "  <turn_aborted>",
            "<argus_context>x",
            "<lge_context>x",
            "<anything else>",
        ] {
            assert!(is_injected(&typed, text), "{text}");
        }
        // The summary Codex writes when it compacts is not typed either.
        assert!(is_injected(
            &typed,
            "Another language model started to solve this problem and produced a summary of its thinking process."
        ));
        // The agent's own labels win over the text when they are present.
        tagged["internal_chat_message_metadata_passthrough"] = json!({ "content_item_kinds": ["user.text"] });
        assert!(!is_injected(&tagged, "<looks like a tag>"));
        tagged["internal_chat_message_metadata_passthrough"] =
            json!({ "content_item_kinds": ["agents_md.instructions", "environments.environment_context"] });
        assert!(is_injected(&tagged, "please fix the login bug"));
        // Both parts of the agent's context message are read for the working directory.
        let body = json!({ "input": [{ "type": "message", "role": "user", "content": [
            { "type": "input_text", "text": "# AGENTS.md instructions for /repo\n\n<INSTRUCTIONS>\nx\n</INSTRUCTIONS>" },
            { "type": "input_text", "text": "<environment_context>\n  <cwd>/repo/app</cwd>\n  <shell>zsh</shell>\n</environment_context>" },
        ] }, typed] });
        let seen = inspect(&body);
        assert_eq!(
            (seen.cwd.as_deref(), seen.first_user_message.as_str()),
            (Some("/repo/app"), "please fix the login bug")
        );
    }

    #[test]
    fn an_agent_begins_with_what_another_one_wrote_to_it() {
        let context = user("<environment_context><cwd>/w</cwd></environment_context>");
        let task = json!({ "type": "agent_message", "author": "/root", "recipient": "/root/look",
                           "content": [{ "type": "input_text", "text": "look at the login" }] });
        let begins = json!({ "model": "gpt-test", "input": [context, task] });
        let seen = inspect(&begins);
        assert!(!seen.has_history && seen.first_user_message.is_empty(), "{seen:?}");
        let mut goes_on = begins.clone();
        let said = json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "It is fine." }] });
        goes_on["input"].as_array_mut().unwrap().push(said);
        assert!(inspect(&goes_on).has_history);
        let named = r#"{"agent_name":"/root/look","request_kind":"turn"}"#;
        assert_eq!(agent_name(Some(named), &begins).as_deref(), Some("/root/look"));
        assert_eq!(agent_name(None, &begins), None);
    }

    #[test]
    fn the_most_persistent_effort_has_the_name_codex_shows() {
        let asked = |effort: &str| json!({ "reasoning": { "effort": effort } });
        assert_eq!(effort(&asked("disabled")), Some("persistent"));
        assert_eq!(effort(&asked("high")), Some("high"));
        assert_eq!(effort(&json!({ "reasoning": {} })), None);
    }

    #[test]
    fn background_requests_are_told_by_header_metadata_model_and_title_prompt() {
        let plain = json!({ "model": "gpt-test", "input": [user("<environment_context>x</environment_context>"), user("fix the login bug")] });
        assert_eq!(background_label(None, None, &plain), None);
        // Codex's sub-agent header, any label but a spawned agent's.
        for label in ["guardian", "review", "compact", "memory_consolidation", "my-task"] {
            assert_eq!(background_label(Some(label), None, &plain).as_deref(), Some(label));
        }
        assert_eq!(background_label(Some("collab_spawn"), None, &plain), None);
        assert_eq!(background_label(Some(" "), None, &plain).as_deref(), Some("subagent"));
        // The same key in the body's client metadata.
        let mut meta = plain.clone();
        meta["client_metadata"] = json!({ "x-openai-subagent": "guardian", "thread_id": "t" });
        assert_eq!(background_label(None, None, &meta).as_deref(), Some("guardian"));
        meta["client_metadata"]["x-openai-subagent"] = json!("collab_spawn");
        assert_eq!(background_label(None, None, &meta), None);
        // The approval reviewer's model, in any case.
        let mut model = plain.clone();
        model["model"] = json!("Codex-Auto-Review");
        assert_eq!(background_label(None, None, &model).as_deref(), Some("guardian"));
        // The desktop app's title prompt, in the instructions or the first typed message.
        let prompt = format!("{}.\n\nUser prompt: fix the login bug", argus_usage::TITLE_PROMPT);
        let mut instructions = plain.clone();
        instructions["instructions"] = json!(prompt);
        assert_eq!(background_label(None, None, &instructions).as_deref(), Some("title"));
        let first = json!({ "model": "gpt-test", "input": [user("<environment_context>x</environment_context>"), user(&prompt)] });
        assert_eq!(background_label(None, None, &first).as_deref(), Some("title"));
        // Quoted later, or after a typed message, it is not one.
        let later = json!({ "model": "gpt-test", "input": [user("fix the login bug"), user(&prompt)] });
        assert_eq!(background_label(None, None, &later), None);
        let quoted = json!({ "input": [user(&format!("why does this start with: {prompt}"))] });
        assert_eq!(background_label(None, None, &quoted), None);

        // Codex's own temporary threads (a task title, a recap) and its
        // reviewer and memory threads, by the turn metadata's thread source,
        // in the body's client metadata or in the header.
        let turn = |source: &str| json!({ "turn_id": "t1", "thread_source": source }).to_string();
        for (source, label) in [
            ("thread_title", "title"),
            ("system", "recap"),
            ("thread_sample", "sample"),
            ("composer_predictions", "sample"),
            ("guardian_review", "guardian"),
            ("memory_consolidation", "memory_consolidation"),
        ] {
            let mut body = plain.clone();
            body["client_metadata"] = json!({ "x-codex-turn-metadata": turn(source) });
            assert_eq!(background_label(None, None, &body).as_deref(), Some(label), "{source}");
            assert_eq!(
                background_label(None, Some(&turn(source)), &plain).as_deref(),
                Some(label),
                "{source}"
            );
        }
        for source in ["user", "subagent", "automation"] {
            assert_eq!(background_label(None, Some(&turn(source)), &plain), None, "{source}");
        }
        assert_eq!(background_label(None, Some("not json"), &plain), None);

        // Codex's request for a compaction's summary is told by its request kind.
        let mut summary = plain.clone();
        summary["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
        assert!(compaction_request(None, &summary));
        assert!(compaction_request(Some(r#"{"request_kind":"compaction"}"#), &plain));
        assert!(!compaction_request(Some(r#"{"request_kind":"turn"}"#), &plain));
        assert!(!compaction_request(None, &plain));
        assert_eq!(background_label(None, None, &summary), None, "not a background session");
    }

    #[test]
    fn the_reviewer_and_memory_prompts_are_background_only_up_to_the_first_typed_message() {
        let env = user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>");
        for (prompt, label) in [
            (argus_usage::GUARDIAN_PROMPT, "guardian"),
            (argus_usage::MEMORY_PROMPT, "memory_consolidation"),
            (argus_usage::TITLE_PROMPT, "title"),
        ] {
            let text = format!("{prompt}\n\nThe transcript follows.");
            let first = json!({ "model": "gpt-test", "input": [env.clone(), user(&text)] });
            assert_eq!(background_label(None, None, &first).as_deref(), Some(label));
            let instructions = json!({ "model": "gpt-test", "instructions": text, "input": [env.clone(), user("go")] });
            assert_eq!(background_label(None, None, &instructions).as_deref(), Some(label));
            // After a typed message, or quoted inside one, it is not one.
            let later = json!({ "model": "gpt-test", "input": [env.clone(), user("fix the login bug"), user(&text)] });
            assert_eq!(background_label(None, None, &later), None, "{label}");
            let quoted = json!({ "model": "gpt-test", "input": [user(&format!("what does this mean: {text}"))] });
            assert_eq!(background_label(None, None, &quoted), None, "{label}");
        }
    }

    #[test]
    fn the_working_folder_comes_only_from_codexs_environment_context() {
        let context = json!({ "type": "message", "role": "user", "content": [
            { "type": "input_text", "text": "# AGENTS.md instructions for /repo\n\n<INSTRUCTIONS>\nbe brief\n</INSTRUCTIONS>" },
            { "type": "input_text", "text": "<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>" },
        ] });
        let typed = user("look at <cwd>/elsewhere</cwd>");
        let both = json!({ "input": [typed.clone(), context] });
        assert_eq!(inspect(&both).cwd.as_deref(), Some("/repo"));
        assert!(!inspect(&both).moved);
        let single = json!({ "input": [typed.clone(), user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>")] });
        assert_eq!(inspect(&single).cwd.as_deref(), Some("/repo"));
        // The last one that names it: Codex tells what changed, and a conversation can go on
        // in another folder.
        let moved = json!({ "input": [
            user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>"),
            typed.clone(),
            user("<environment_context>\n  <cwd>/other</cwd>\n</environment_context>"),
            user("<environment_context>\n  <current_date>2026-12-25</current_date>\n</environment_context>"),
        ] });
        let seen = inspect(&moved);
        assert_eq!(
            (seen.first_cwd.as_deref(), seen.cwd.as_deref(), seen.moved),
            (Some("/repo"), Some("/other"), true)
        );
        let pasted =
            json!({ "input": [typed, user("<user_shell_command>\n<cwd>/other</cwd>\n</user_shell_command>")] });
        assert_eq!(
            inspect(&pasted).cwd,
            None,
            "only the environment context names the folder"
        );
    }

    #[test]
    fn a_call_made_in_another_folder_says_where_it_ran() {
        let env = |cwd: &str| {
            user(&format!(
                "<environment_context>\n  <cwd>{cwd}</cwd>\n</environment_context>"
            ))
        };
        let run = |id: &str, args: Value| json!({ "type": "function_call", "name": "exec_command", "call_id": id, "arguments": args.to_string() });
        let script =
            |id: &str, text: &str| json!({ "type": "custom_tool_call", "name": "exec", "call_id": id, "input": text });
        let patch = |id: &str, file: &str| json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": id, "input": format!("*** Begin Patch\n*** Delete File: {file}\n*** End Patch") });
        let items = [
            env("/a"),
            run("c1", json!({ "cmd": "cat x.py" })),
            run("c2", json!({ "cmd": "cat x.py", "workdir": "src" })),
            run("c3", json!({ "cmd": "cat x.py", "workdir": "/elsewhere" })),
            script(
                "c4",
                "const r = await tools.exec_command({cmd: 'cat x.py'}); text(r.output);",
            ),
            patch("c5", "x.py"),
            env("/b"),
            run("c6", json!({ "cmd": "cat x.py" })),
            patch("c7", "x.py"),
        ];
        let mut calls = history(&items, 10_000);
        name_their_folder(&mut calls, &items, Some("/b"));
        let folders: Vec<Option<String>> = calls
            .iter()
            .map(|call| match &call.kind {
                CallKind::Shell(ran) => ran.workdir.clone(),
                CallKind::Script { plan: Some(plan), .. } => plan.commands[0].workdir.clone(),
                CallKind::Patch(paths) => Some(paths[0].clone()),
                _ => panic!("{call:?}"),
            })
            .collect();
        let folders: Vec<Option<&str>> = folders
            .iter()
            .map(|f| f.as_deref().map(|f| f.trim_end_matches('/')))
            .collect();
        assert_eq!(
            folders,
            [
                Some("/a"),
                Some("/a/src"),
                Some("/elsewhere"),
                Some("/a"),
                Some("/a/x.py"),
                None,
                Some("x.py"),
            ]
        );
    }

    #[test]
    fn a_genuine_first_request_is_told_from_one_that_carries_history() {
        let env = user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>");
        let developer =
            json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "rules" }] });
        let tools = json!({ "type": "additional_tools", "tools": [] });
        // Context of the client names no call.
        let context =
            json!({ "type": "function_call_output", "name": "selection", "namespace": "agent", "output": "ok" });
        let mut empty = context.clone();
        empty["call_id"] = json!("");
        let long = format!(
            "rename shout_text {} then update every caller in the billing service",
            "x".repeat(300)
        );
        let first = json!({ "input": [tools, developer, env.clone(), context, user(&long), empty] });
        let seen = inspect(&first);
        assert!(!seen.has_history, "{seen:?}");
        assert_eq!(seen.first_user_message.chars().count(), 200);
        assert!(
            seen.first_user_text.ends_with("billing service"),
            "the router reads it all"
        );
        let with = |extra: Value| json!({ "input": [env.clone(), user("fix it"), extra] });
        for extra in [
            json!({ "type": "reasoning", "summary": [], "encrypted_content": "x" }),
            json!({ "type": "function_call", "name": "shell", "call_id": "c1", "arguments": "{}" }),
            json!({ "type": "function_call_output", "call_id": "c1", "output": "ok" }),
            json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "done" }] }),
            json!({ "type": "compaction", "encrypted_content": "x" }),
            json!({ "type": "item_reference", "id": "msg_1" }),
            user("and the other one too"),
            user(
                "Another language model started to solve this problem and produced a summary of its thinking process.",
            ),
            user("<turn_aborted>\nThe user interrupted the previous turn.\n</turn_aborted>"),
        ] {
            assert!(inspect(&with(extra.clone())).has_history, "{extra}");
        }
        let mut chained = first.clone();
        chained["previous_response_id"] = json!("resp_1");
        assert!(inspect(&chained).has_history);
    }

    #[test]
    fn usage_is_found_in_a_stream_cut_anywhere() {
        let stream = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n\
            event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"usage\":{\"input_tokens\":1200,\"input_tokens_details\":{\"cached_tokens\":1000},\"output_tokens\":300,\"output_tokens_details\":{\"reasoning_tokens\":250},\"total_tokens\":1500}}}\n\n";
        let want = Usage {
            input_tokens: 1200,
            cached_input_tokens: 1000,
            output_tokens: 300,
            reasoning_tokens: 250,
        };
        for size in [1, 7, 64, stream.len()] {
            let mut scanner = UsageScanner::default();
            for chunk in stream.as_bytes().chunks(size) {
                scanner.feed(chunk);
            }
            assert_eq!(scanner.usage, Some(want), "chunk size {size}");
        }
        let mut none = UsageScanner::default();
        none.feed(b"data: [DONE]\n\n");
        // An event that only names the closing one, or is no JSON.
        none.feed(b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"response.completed\",\"usage\":{\"input_tokens\":1}}}\n\n");
        none.feed(b"data: \"response.completed\" not json\n\n");
        assert_eq!((none.usage, none.withheld), (None, Vec::new()));
    }

    #[test]
    fn a_long_line_of_a_stream_is_looked_through_once() {
        // A picture comes in one line, in many small pieces.
        let picture = format!("data: {{\"type\":\"picture\",\"b64\":\"{}\"}}\n\n", "A".repeat(4 << 20));
        let end = "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":7}}}\n\n";
        let began = std::time::Instant::now();
        let mut scanner = UsageScanner::default();
        for chunk in (picture + end).as_bytes().chunks(1024) {
            scanner.feed(chunk);
        }
        assert_eq!(scanner.usage.map(|u| u.input_tokens), Some(7));
        assert!(began.elapsed().as_secs() < 10, "{:?}", began.elapsed());
    }

    #[test]
    fn what_someone_typed_or_a_compaction_left_opens_a_turn() {
        let opens = |items: &[&Value]| opens_a_turn(&json!({ "input": items }));
        let context = user("<environment_context><cwd>/w</cwd></environment_context>");
        let (typed, more) = (user("please fix the login bug"), user("and add a test"));
        let said =
            json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Done." }] });
        let call = json!({ "type": "function_call", "name": "shell", "call_id": "c1", "arguments": "{}" });
        let output = json!({ "type": "function_call_output", "call_id": "c1", "output": "ok" });
        assert!(opens(&[&context, &typed]));
        assert!(opens(&[&context, &typed, &call, &output, &said, &more]));
        assert!(opens(&[&context, &typed, &said, &more, &context]));
        assert!(!opens(&[&context, &typed, &call, &output]));
        assert!(!opens(&[&context, &typed, &said, &more, &call, &output]));
        assert!(!opens(&[&context]) && !opens(&[]) && !opens_a_turn(&json!({})));
        for summary in [
            json!({ "type": "compaction", "encrypted_content": "x" }),
            user(
                "Another language model started to solve this problem and produced a summary of its thinking process.",
            ),
        ] {
            assert!(opens(&[&typed, &summary]), "{summary}");
            assert!(!opens(&[&typed, &summary, &call, &output]), "{summary}");
        }
    }

    #[test]
    fn the_largest_new_outputs_and_the_tools_called_are_reported() {
        let mut body = json!({
            "prompt_cache_key": "conv-n",
            "input": [
                user("run the tests"),
                call("c1", "pytest -v"),
                output("c1", &passing_run()),
                call("c2", "ls"),
                output("c2", "a.py\nb.py\n"),
                { "type": "function_call", "name": "shell", "namespace": "functions", "call_id": "c3", "arguments": json!({ "command": ["bash", "-lc", "cat a.py"] }).to_string() },
                output("c3", "print('a')\n"),
                { "type": "local_shell_call", "call_id": "c4", "status": "completed", "action": { "type": "exec", "command": ["bash", "-lc", "pwd"] } },
                output("c4", "/repo\n"),
                { "type": "web_search_call", "id": "ws_1", "status": "completed" },
            ],
        });
        let mut session = Session::default();
        let seen = transform(&mut body.clone(), &mut session, None, &Options::default());
        assert_eq!(
            seen.called_tools,
            ["exec_command", "shell", "local_shell", "web_search"]
        );
        let largest: Vec<(&str, bool)> = seen
            .largest_new_outputs
            .iter()
            .map(|o| (o.command.as_str(), o.shortened))
            .collect();
        assert_eq!(largest.len(), LARGEST_NEW_OUTPUTS);
        assert_eq!(largest[0], ("pytest -v", true));
        assert!(seen.largest_new_outputs[0].tokens > seen.largest_new_outputs[1].tokens);
        // Codex's default namespace is no namespace: the call is a shell call.
        assert!(largest.iter().any(|(c, _)| *c == "cat a.py"), "{largest:?}");

        // Next turn: only the items added since count as new.
        body["input"].as_array_mut().unwrap().push(call("c5", "git status"));
        body["input"]
            .as_array_mut()
            .unwrap()
            .push(output("c5", "nothing to commit\n"));
        let seen = transform(&mut body, &mut session, None, &Options::default());
        assert_eq!(seen.largest_new_outputs.len(), 1);
        assert_eq!(
            (
                seen.largest_new_outputs[0].command.as_str(),
                seen.largest_new_outputs[0].shortened
            ),
            ("git status", false)
        );
    }

    #[test]
    fn the_task_is_the_request_after_the_context_codex_puts_in_front() {
        let task = |text: &str| {
            let seen = inspect(&json!({ "input": [{ "type": "message", "role": "user", "content": [
                { "type": "input_text", "text": text }] }] }));
            (seen.first_user_message, seen.first_user_text, seen.first_user_raw)
        };
        let ide = "# Context from my IDE setup:\n\n## Active file: src/lib.rs\n\n## Open tabs:\n- lib.rs: src/lib.rs\n\n## My request for Codex:\nfix the login bug";
        let (message, text, raw) = task(ide);
        assert_eq!(
            (message.as_str(), text.as_str()),
            ("fix the login bug", "fix the login bug")
        );
        assert!(raw.starts_with("# Context from my IDE setup:"), "{raw}");
        let files = "# Files mentioned by the user:\n\n## Screenshot.png: /var/folders/x/Screenshot.png\n\n## My request for Codex:\nwhy is the cart empty";
        assert_eq!(task(files).0, "why is the cart empty");
        let selection = "x".repeat(30_000);
        let big = format!("# Context from my IDE setup:\n\n## Active selection of the file:\n{selection}\n## My request for Codex:\nwhy does this fail");
        assert_eq!(task(&big).1, "why does this fail");
        // Not a context: the phrase inside a plain message changes nothing.
        let plain = "explain `## My request for Codex:` to me";
        assert_eq!(request_text(plain), plain);
        let inline = "# Notes\nsee ## My request for Codex: in the docs";
        assert_eq!(request_text(inline), inline);
        // No heading: the message as it is.
        let no_heading = "# Files mentioned by the user:\n\n## a.png: /tmp/a.png";
        assert_eq!(request_text(no_heading), no_heading);
    }

    #[test]
    fn the_labels_around_an_attached_image_are_not_part_of_the_task() {
        // Codex says the message is typed in its metadata; without it a message that opens
        // with a tag counts as not typed (unchanged: that would move old decisions).
        let user = |parts: Value| {
            json!({ "type": "message", "role": "user", "content": parts,
            "internal_chat_message_metadata_passthrough": { "content_item_kinds": ["user.text", "user.image", "user.text", "user.text"] } })
        };
        let seen = inspect(&json!({ "input": [user(json!([
            { "type": "input_text", "text": "<image name=[Image #1] path=\"/tmp/a.png\">" },
            { "type": "input_image", "image_url": "data:image/png;base64,AAAA" },
            { "type": "input_text", "text": "</image>" },
            { "type": "input_text", "text": "fix the cart" },
        ]))] }));
        assert_eq!(seen.first_user_message, "fix the cart");
        assert_eq!(seen.first_user_text, "fix the cart");
        // The ledger key's text keeps the labels: it is what the client sent.
        assert!(seen.first_user_raw.contains("<image name="), "{}", seen.first_user_raw);
        assert_eq!(request_text("<audio>\nlisten\n</audio>\nplay it"), "listen\nplay it");
        assert_eq!(request_text("use <image> tags in html"), "use <image> tags in html");
    }

    #[test]
    fn a_message_of_attachments_only_is_not_the_task() {
        let user = |text: &str| json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] });
        let seen = inspect(&json!({ "input": [
            user("# Files mentioned by the user:\n\n## a.png: /tmp/a.png\n\n## My request for Codex:\n"),
            user("why is the cart empty"),
        ] }));
        assert_eq!(seen.first_user_message, "why is the cart empty");
        assert!(seen.has_history, "two typed messages");
    }
    #[test]
    fn tools_called_from_an_exec_script_are_seen() {
        assert_eq!(
            nested_tool_names("await tools.mcp__cua_repl__js_reset({});\nconst t = await tools.clock__curr_time ();\nawait tools[\"my tool\"](1)"),
            ["mcp__cua_repl__js_reset", "clock__curr_time", "my tool"]
        );
        assert!(nested_tool_names("const mytools.x = 1; tools.exec_command").is_empty());
        let mut body = json!({ "input": [
            { "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": "await tools.mcp__cua_repl__js_reset({}); await tools.clock__curr_time();" },
            { "type": "custom_tool_call", "call_id": "s2", "name": "exec", "input": "await tools.clock__curr_time();" },
            { "type": "custom_tool_call", "call_id": "s3", "name": "other", "input": "tools.hidden()" },
        ] });
        let seen = transform(&mut body, &mut Session::default(), None, &Options::default());
        assert_eq!(seen.code_mode_calls, ["mcp__cua_repl__js_reset", "clock__curr_time"]);
    }

    #[test]
    fn a_question_on_an_issue_counts_by_the_developers_words() {
        let board = "Message from the developer:\n\nWhere is the price in shop/cart.py computed?\n";
        assert_eq!(
            asked(&user(board), board),
            "Where is the price in shop/cart.py computed?"
        );
        let typed = "Fix it.\n\nMessage from the developer:\n\nWhere is the price computed?";
        assert_eq!(asked(&user(typed), typed), typed);
    }

    /// Messages that Codex writes around a person's words, as Codex 0.180.0 sends them:
    /// the kind of its part, its text, and what is asked with it.
    fn framed() -> [(&'static str, &'static str, &'static str); 13] {
        let answer = "<send_user_message_question_reply>\n[{\"answer\":\"Euro\",\"question\":\"Which currency should the totals in shop/invoice.py have?\",\"questionItemId\":\"q-1\"}]\n</send_user_message_question_reply>";
        [
            ("user.goal", "<codex_internal_context source=\"user_goal\">\nUser set the goal: \"every test in \\\"shop\\\" passes\"\nUser set goal status: \"active\".\n</codex_internal_context>", "every test in \"shop\" passes"),
            ("user.goal", "<codex_internal_context source=\"user_goal\">\nUser set goal status: \"paused\".\n</codex_internal_context>", ""),
            ("user.goal", "<codex_internal_context source=\"user_goal\">\nUser cleared the goal.\n</codex_internal_context>", ""),
            ("user.goal.omitted", "<codex_internal_context source=\"user_goal\">\nUser set the goal: [objective omitted; exceeds the evidence limit].\n</codex_internal_context>", ""),
            ("user.heartbeat", "<heartbeat>\n  <automation_id>nightly-1</automation_id>\n  <current_time_iso>2026-12-25T01:00:00Z</current_time_iso>\n  <instructions>\nCheck the build of main and fix the failing test.\n  </instructions>\n</heartbeat>\n", "Check the build of main and fix the failing test."),
            // The terminal and the desktop app send an answer as if it was typed.
            ("user.text", answer, ""),
            ("user.answered_question", answer, ""),
            ("user.answered_question", "> Which currency should the totals have?\n\nEuro", ""),
            // One of a later version.
            ("user.something_new", "The user pressed the button to fix the failing test.", ""),
            // `/init`, much shortened. Read as a request, it is about commits and pull requests.
            ("user.text", "Generate a file named AGENTS.md that serves as a contributor guide for this repository.\nBefore writing, check whether AGENTS.md already exists in the current working directory. If it does, do not overwrite or modify it.\n\nCommit & Pull Request Guidelines\n\n- Summarize commit message conventions found in the project\u{2019}s Git history.\n", INIT),
            // A plan that was accepted "with a cleared context", in 0.160.0 and in 0.180.0.
            ("user.text", "A previous agent produced the plan below to accomplish the user's task. Implement the plan in a fresh context.\n\n# Login\n\n- Do not change greet.\n- Add a test, then run the suite.", "# Login\n\n- Do not change greet.\n- Add a test, then run the suite."),
            ("user.text", "Read the approved plan at /home/dev/.codex/attachments/1/approved-plan.md and implement it.", ""),
            // `cat RULES.md | codex exec "please translate this into German"`
            ("user.text", "please translate this into German\n\n<stdin>\nDo not push to main.\nCommit often.\n</stdin>", "please translate this into German\n\n<stdin>\nDo not push to main.\nCommit often.\n</stdin>"),
        ]
    }

    /// A user message whose only part has the kind `kind`.
    fn of_kind(kind: &str, text: &str) -> Value {
        let mut item = user(text);
        item["internal_chat_message_metadata_passthrough"] = json!({ "content_item_kinds": [kind] });
        item
    }

    #[test]
    fn what_codex_writes_around_a_persons_words_goes_out_as_it_wrote_it() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        for (kind, text, words) in framed() {
            let item = of_kind(kind, text);
            assert_eq!(asked(&item, text), words, "{text}");
            let before = json!({ "model": "m", "input": [item] });
            let mut body = before.clone();
            let seen = transform(&mut body, &mut Session::default(), None, &opts);
            assert_eq!(body, before, "{text}");
            let title = if text.starts_with(PLAN_IN_A_FILE) {
                PLANNED
            } else {
                words
            };
            assert_eq!(seen.first_user_message, title);
        }
        // Behind what the IDE puts in front, too.
        let (_, answer, _) = framed()[5];
        let text =
            format!("# Context from my IDE setup:\n\n## Open tabs:\n- a.rs\n\n## My request for Codex:\n{answer}");
        let before = json!({ "model": "m", "input": [of_kind("user.text", &text)] });
        let mut body = before.clone();
        transform(&mut body, &mut Session::default(), None, &opts);
        assert_eq!(body, before);
        // What a person typed is rewritten, also when it opens with a tag, and with a picture.
        for typed in ["fix the failing test", "<div> is not closed, fix the failing test"] {
            let mut item = of_kind("user.text", typed);
            item["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
                json!(["user.image", "user.text"]);
            let before = json!({ "model": "m", "input": [item] });
            let mut body = before.clone();
            transform(&mut body, &mut Session::default(), None, &opts);
            assert_ne!(body, before, "{typed}");
        }
    }

    /// A computer with two skills.
    fn skills() -> (tempfile::TempDir, std::sync::Arc<argus_skills::Registry>) {
        let dir = tempfile::tempdir().unwrap();
        for (name, about) in [
            ("kubernetes", "Kubernetes clusters: pods, deployments, services"),
            ("pdf", "Merge and split PDF files"),
        ] {
            let skill = dir.path().join(".agents/skills").join(name);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {about}\n---\n"),
            )
            .unwrap();
        }
        let places = argus_skills::Places {
            home: dir.path().into(),
            codex: dir.path().join(".codex"),
        };
        let registry = argus_skills::Registry::open(places, &dir.path().join("argus"));
        (dir, std::sync::Arc::new(registry))
    }

    #[test]
    fn a_message_is_followed_by_the_skills_that_fit_it_and_stays_so() {
        let (_dir, registry) = skills();
        let opts = Options {
            skills: Some(registry.clone()),
            ..Options::default()
        };
        let mut session = Session::default();
        let asked = "why do the pods in our kubernetes cluster restart";
        let answer =
            json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "x" }] });
        let mut ask = |input: Vec<Value>, opts: &Options| -> Vec<String> {
            let mut body = json!({ "model": "m", "input": input });
            transform(&mut body, &mut session, None, opts);
            let items = body["input"].as_array().unwrap();
            items.iter().filter_map(message_text).collect()
        };
        let first = ask(vec![user(asked)], &opts);
        assert!(
            first[0].starts_with(&format!("{asked}\n\n<skills_that_may_fit>\n")),
            "{first:?}"
        );
        assert!(
            first[0].contains("\n- kubernetes: ") && !first[0].contains("- pdf"),
            "{first:?}"
        );
        // Later, with the registry off too, the same bytes; and the same skill is not named twice.
        let later = vec![
            user(asked),
            answer.clone(),
            user("and the other pods of the kubernetes cluster?"),
        ];
        let second = ask(later.clone(), &opts);
        assert_eq!(
            (&second[0], second[1].as_str()),
            (&first[0], "and the other pods of the kubernetes cluster?")
        );
        assert_eq!(ask(later, &Options::default()), second);
        // Nothing behind a command, in Plan mode, or for a skill Codex describes itself.
        let plan = json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text",
            "text": "<collaboration_mode># Plan Mode</collaboration_mode>" }] });
        let list = json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text",
            "text": "<skills_instructions>\n- pdf: Merge and split PDF files (file: r0/pdf/SKILL.md)\n</skills_instructions>" }] });
        let merge = "merge these pdf files";
        for input in [
            vec![user("/review pdf files")],
            vec![plan, user(merge)],
            vec![list, user(merge)],
        ] {
            let mut body = json!({ "model": "m", "input": input });
            let before = body.clone();
            transform(&mut body, &mut Session::default(), None, &opts);
            assert_eq!(body, before);
        }
    }

    #[test]
    fn a_template_and_skills_go_together() {
        let (_dir, registry) = skills();
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            skills: Some(registry),
            ..Options::default()
        };
        let mut session = Session::default();
        let mut body = json!({ "model": "m", "input": [user("fix the bug that the merged pdf files have no title")] });
        transform(&mut body, &mut session, None, &opts);
        let sent = message_text(&body["input"][0]).unwrap();
        assert!(
            sent.contains("\n## Problem\nfix the bug that") && sent.ends_with("</skills_that_may_fit>"),
            "{sent}"
        );
        let templates = crate::enhance::Templates::default();
        // A later request of its kind still finds the template in it, and points back at it.
        let whole = argus_skills::before_block(&sent);
        let mut kinds = crate::enhance::Kind::ALL.iter();
        assert!(kinds.any(|kind| templates.is_full(kind.name(), whole)), "{sent}");
    }

    #[test]
    fn a_model_of_this_computer_gets_the_same_skills_each_time() {
        let (dir, registry) = skills();
        let asked = "merge these pdf files";
        let input = |more: &[&str]| {
            let all = std::iter::once(asked).chain(more.iter().copied());
            json!({ "input": all.map(user).collect::<Vec<_>>() })
        };
        let named = |mut body: Value| {
            name_skills(&mut body, &registry, None, "t1");
            message_text(&body["input"][0]).unwrap()
        };
        let first = named(input(&[]));
        assert!(first.starts_with(asked) && first.contains("\n- pdf: "), "{first}");
        // The skill is gone, and the conversation still says the same.
        std::fs::remove_dir_all(dir.path().join(".agents")).unwrap();
        assert_eq!(named(input(&["now split them"])), first);
    }

    #[test]
    fn pasted_code_at_the_top_of_a_message_keeps_its_margin() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        let sent = |typed: &str| {
            let mut body = json!({ "model": "m", "input": [user(typed)] });
            transform(&mut body, &mut Session::default(), None, &opts);
            message_text(&body["input"][0]).unwrap()
        };
        let pasted = "\n\n  web:\n    image: nginx\n\nwhat is missing in this service";
        assert_eq!(sent(pasted), pasted);
        for typed in [
            " fix the failing login test",
            "\n\nfix the failing login test\nand the one after it",
        ] {
            assert!(
                sent(typed).contains("\n## Problem\nfix the failing login test"),
                "{typed}"
            );
        }
    }

    #[test]
    fn what_an_older_version_made_of_such_a_message_is_sent_again() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        for (kind, text, _) in framed() {
            let mut session = Session::default();
            session.begin_request();
            // Up to 0.5.0 it was rewritten like a typed one, whole.
            let Some(sent) =
                session.enhanced_request(text, text.trim(), true, false, opts.enhance.as_deref(), &|| None)
            else {
                panic!("{text}")
            };
            let mut body = json!({ "model": "m", "input": [of_kind(kind, text)] });
            transform(&mut body, &mut session, None, &opts);
            let now = body["input"][0]["content"][0]["text"].as_str().unwrap();
            assert_eq!(now.trim(), sent.trim(), "{text}");
        }
    }

    #[test]
    fn what_is_typed_in_plan_mode_goes_out_as_typed() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        let told = |mode: &str| {
            json!({ "type": "message", "role": "developer", "content": [
                { "type": "input_text", "text": "<permissions instructions>\nAsk first.\n</permissions instructions>" },
                { "type": "input_text", "text": format!("<collaboration_mode>{mode}</collaboration_mode>") },
            ] })
        };
        let done =
            json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Done." }] });
        let mut input = vec![
            told("# Plan Mode (Conversational)\n\nYou work in 3 phases."),
            user("add a check for an empty name to the login"),
        ];
        let mut session = Session::default();
        let mut send = |input: &[Value]| {
            let mut body = json!({ "model": "m", "input": input });
            transform(&mut body, &mut session, None, &opts);
            body["input"].as_array().unwrap().clone()
        };
        assert_eq!(send(&input), input);
        // Codex says that the mode is over, in one version with nothing but the empty tag.
        for over in [
            "# Collaboration Mode: Default\n\nYou are now in Default mode, no longer in Plan Mode.",
            "",
        ] {
            input.extend([done.clone(), told(over), user("fix the failing test of the login")]);
            let sent = send(&input);
            assert_eq!(sent[1], input[1]);
            assert_ne!(sent.last(), input.last());
            input.extend([
                done.clone(),
                told("# Plan Mode (Conversational)"),
                user("fix the other failing test too"),
            ]);
            let next = send(&input);
            assert_eq!(next[..sent.len()], sent);
            assert_eq!(next.last(), input.last());
            input.push(done.clone());
            input.push(user("and add a test for that"));
            assert_eq!(send(&input)[..next.len()], next);
        }
        // Stopped, and typed again for a plan: the same words.
        let again = "fix the login for an empty name too";
        input.extend([done.clone(), told(""), user(again)]);
        let sent = send(&input);
        assert_ne!(sent.last(), input.last());
        input.extend([told("# Plan Mode (Conversational)"), user(again)]);
        let next = send(&input);
        assert_eq!(next[..sent.len()], sent);
        assert_eq!(next.last(), input.last());
        input.extend([done.clone(), user("go on")]);
        assert_eq!(send(&input)[..next.len()], next);
    }

    #[test]
    fn the_same_words_typed_for_another_plan_change_no_earlier_copy() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        let plan = json!({ "type": "message", "role": "developer", "content": [
            { "type": "input_text", "text": "<collaboration_mode># Plan Mode (Conversational)</collaboration_mode>" },
        ] });
        let done =
            json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Done." }] });
        let text = "fix the login for an empty name too";
        let mut session = Session::default();
        session.begin_request();
        // Up to 0.5.0 what was typed in Plan mode was rewritten as well.
        let rewritten = session.enhanced_request(text, text, true, false, opts.enhance.as_deref(), &|| None);
        let mut input = vec![plan, user(text), done.clone(), user("go on")];
        let mut send = |input: &[Value]| {
            let mut body = json!({ "model": "m", "input": input });
            transform(&mut body, &mut session, None, &opts);
            body["input"].as_array().unwrap().clone()
        };
        let first = send(&input);
        assert_eq!(message_text(&first[1]), rewritten);
        for typed in [text, "now the same for the sign-up page", text] {
            input.extend([done.clone(), user(typed)]);
            let sent = send(&input);
            assert_eq!(sent[..first.len()], first);
            input.extend([done.clone(), user("go on")]);
            assert_eq!(send(&input)[..sent.len()], sent, "{typed}");
        }
    }

    #[test]
    fn a_new_typed_request_is_enhanced_once_and_sent_the_same_every_time() {
        let opts = Options {
            enhance: Some(std::sync::Arc::new(crate::enhance::Templates::default())),
            ..Options::default()
        };
        let env = user("<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>");
        let old = user("okay thanks, can you rename the helper please");
        let ide = user("# Context from my IDE setup:\n\n## Open tabs:\n- a.rs\n\n## My request for Codex:\nokay can you fix the failing checkout test please, thanks!");
        let text_of = |v: &Value, i: usize| v["input"][i]["content"][0]["text"].as_str().unwrap().to_string();
        let mut session = Session::default();
        // A conversation first seen with an older message in it: only the newest is enhanced.
        let mut body = json!({ "model": "m", "input": [env.clone(), old.clone(), ide.clone()] });
        let seen = transform(&mut body, &mut session, None, &opts);
        assert_eq!(text_of(&body, 1), "okay thanks, can you rename the helper please");
        let sent = text_of(&body, 2);
        assert!(sent.starts_with("# Context from my IDE setup:\n\n## Open tabs:\n- a.rs\n\n## My request for Codex:\nYou are a senior software engineer who debugs systematically"), "{sent}");
        assert!(
            sent.contains("## Problem\nokay can you fix the failing checkout test\n"),
            "{sent}"
        );
        assert_eq!(seen.prompts.len(), 1);
        assert_eq!(seen.prompts[0].kind, "debug");
        // The next request carries the same bytes, and reports nothing new.
        let mut again = json!({ "model": "m", "input": [env.clone(), old.clone(), ide.clone(), user("yes")] });
        let seen = transform(&mut again, &mut session, None, &opts);
        assert_eq!(text_of(&again, 2), sent);
        assert_eq!(text_of(&again, 1), "okay thanks, can you rename the helper please");
        assert_eq!(text_of(&again, 3), "yes");
        assert!(seen.prompts.is_empty());
        // Codex's own messages are never touched; no templates, nothing changes.
        assert!(text_of(&again, 0).starts_with("<environment_context>"));
        let mut plain = json!({ "model": "m", "input": [env, ide] });
        transform(&mut plain, &mut Session::default(), None, &Options::default());
        assert!(text_of(&plain, 1)
            .ends_with("## My request for Codex:\nokay can you fix the failing checkout test please, thanks!"));
    }
}
