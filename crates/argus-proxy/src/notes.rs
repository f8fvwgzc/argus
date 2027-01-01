//! The notes Argus adds to a conversation besides its packs: the lines behind
//! its first message (to read several things in one step, to leave alone what is
//! settled), the working map that stands right behind the summary of a
//! compaction, and what stands behind a tool output (see [`behind`]). And the
//! windows: what the model looks for again in the requests after a compaction,
//! with a map and without.
//!
//! The rules are those of packs. A note is decided once, in the request that
//! brings the item it stands behind (its anchor), and only there: the
//! provider has nothing of that item cached yet, so nothing is paid twice. Its
//! text is kept in the conversation's [`Ledger`](crate::session::Ledger) under
//! a hash of every item up to the anchor, and goes out again byte for byte
//! while those items are the same, after a restart of the daemon too, whatever
//! the settings or the graph say by then. When the client rewrites its
//! history, the hash no longer matches and the note is gone with the cache.

use crate::command::{
    basename, patched_in, path_words, plain_stages, script_patches, script_strings, statements, Purpose, ScriptPlan,
    CHECK_TOOLS, LAUNCHERS,
};
use crate::responses::{in_plan_mode, Ran, Usage};
use crate::session::{without_context_tags, Graph, Options};
use argus_core::inside::read_inside;
use argus_core::names::Marker;
use argus_core::schema::Schema;
use argus_core::{content_hash, file_id, kind, NodeLabel, NodeRec};
use argus_retrieve::budget::count;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

pub mod behind;
pub mod beside;
pub mod made;

use behind::{has_word, telling, Edit};
use made::{name_of, Changed};

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// How a feature that is still being measured runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trial {
    /// Not at all.
    Off,
    /// Worked out and counted, never sent.
    Shadow,
    /// Sent to half, by a coin, so the two halves can be compared.
    Trial,
    /// Sent to all.
    On,
}

impl Trial {
    pub fn parse(word: &str) -> Option<Trial> {
        match word {
            "off" => Some(Trial::Off),
            "shadow" => Some(Trial::Shadow),
            "trial" => Some(Trial::Trial),
            "on" => Some(Trial::On),
            _ => None,
        }
    }
}

/// Who asks with a request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Asked {
    /// A request of the work itself: a typed message, or the next step of it.
    #[default]
    Work,
    /// Codex asks for the summary of a compaction.
    Summary,
    /// Codex asks by itself: a title, a recap, an approval.
    Background,
}

/// Heads or tails for `key`: the same key always falls the same way, and two
/// tests with different names fall independently of each other.
pub(crate) fn coin(test: &str, key: &str) -> bool {
    let hash = content_hash(format!("{test}\0{key}").as_bytes());
    u64::from_str_radix(&hash[..16], 16).unwrap_or(0) < u64::MAX / 2
}

// ---------------------------------------------------------------------------
// The lines behind the first message
// ---------------------------------------------------------------------------

/// The lines a conversation gets, or was told already.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Lines {
    /// [`batch_line`].
    pub batch: bool,
    /// [`FOCUS_LINE`].
    pub focus: bool,
}

/// How every batch line of this file opens.
const BATCH_START: &str = "Read several things in one step:";
/// What the line `argus init --batch` writes into AGENTS.md and the first text
/// below share: a conversation that has either needs no other.
const BATCH_MARK: &str = "into one exec script";

/// The line that asks to read several things in one step, for an agent that runs
/// its commands from code-mode scripts (`exec`) and for one that makes a tool
/// call per command.
pub fn batch_line(exec: bool) -> &'static str {
    if exec {
        "Read several things in one step: put related read-only commands (several file ranges, or a search and the reads it points to) into one exec script, with one `tools.exec_command` call per command and one `text(result.output)` per result. Read only what the next step needs."
    } else {
        "Read several things in one step: make independent read-only calls (several file ranges, or several searches) in parallel in one response. Read only what the next step needs."
    }
}

/// How the focus line opens: instructions that have it need no other.
const FOCUS_START: &str = "Go by what the tools have shown:";

/// The line against thinking about what is settled already. It asks for no less
/// care: what has changed is checked again, and a new fact opens a question
/// again. It does not ask to look for less either: who looks too little builds
/// what is there already.
pub const FOCUS_LINE: &str = "Go by what the tools have shown: once the place to change is known, change it, and leave a settled question settled unless something new speaks against it. Check again only what has changed since.";

/// The text of a message item, of any role.
fn message_says(item: &Value, says: impl Fn(&str) -> bool) -> bool {
    if item.get("type").and_then(Value::as_str).unwrap_or("message") != "message" {
        return false;
    }
    match item.get("content") {
        Some(Value::String(s)) => says(s),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .any(says),
        _ => false,
    }
}

fn is_batch_line(text: &str) -> bool {
    text.contains(BATCH_MARK) || text.contains(BATCH_START)
}

fn is_focus_line(text: &str) -> bool {
    text.contains(FOCUS_START)
}

fn instructions(body: &Value) -> Option<&str> {
    body.get("instructions").and_then(Value::as_str)
}

/// The lines that the instructions or a message in front of the first one the
/// person typed (AGENTS.md) have already: such a conversation says nothing
/// about them, in either arm. Nor does one that starts in Codex's Plan mode
/// about [`FOCUS_LINE`], which asks for a change.
pub(crate) fn told_by_the_user(body: &Value, first_typed: usize) -> Lines {
    let input = body.get("input").and_then(Value::as_array);
    let before = input.map_or(&[][..], |input| &input[..first_typed.min(input.len())]);
    let says = |is_line: fn(&str) -> bool| {
        instructions(body).is_some_and(is_line) || before.iter().any(|item| message_says(item, is_line))
    };
    Lines {
        batch: says(is_batch_line),
        focus: says(is_focus_line) || in_plan_mode(before),
    }
}

/// True when the request has the code-mode tool: a custom tool named `exec`,
/// in the body's `tools` or in those an input item adds.
fn has_exec(body: &Value) -> bool {
    fn exec(tools: Option<&Value>) -> bool {
        tools
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|t| match t.get("type").and_then(Value::as_str) {
                Some("custom") => t.get("name").and_then(Value::as_str) == Some("exec"),
                Some("namespace") => exec(t.get("tools")),
                _ => false,
            })
    }
    exec(body.get("tools"))
        || body
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|item| item.get("type").and_then(Value::as_str) == Some("additional_tools") && exec(item.get("tools")))
}

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

/// A note as it was sent, in the ledger.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredNote {
    /// 16 hex characters of the hash of the client's items up to and
    /// including the one the note stands behind.
    pub key: String,
    /// The note, or nothing: decided that there is none.
    pub text: String,
    /// The role of its message; "" is `user`, the role of every note of a
    /// ledger that does not know another one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// What a note behind a tool output is about (see
    /// [`behind::Thing::about`]): told once in a conversation. Empty for the
    /// other notes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    /// For the place behind a summary: the files the conversation had changed
    /// by then, the newest first. The later maps name them too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<Changed>,
}

impl StoredNote {
    pub fn role(&self) -> &str {
        match self.role.as_str() {
            "" => "user",
            role => role,
        }
    }
}

/// Notes kept, besides those the latest request still carries. Most
/// compactions make the older ones useless, but not the line behind a first
/// message that every compaction keeps.
pub(crate) const MAX_NOTES: usize = 8;

/// The requests after one compaction, and what was looked for again in them.
/// Counted from the tool outputs as they came, before Argus shortened them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    /// When the compaction was seen (unix seconds).
    pub at: i64,
    /// The coin of the map's test; `None` outside it.
    pub arm: Option<bool>,
    /// The map went out.
    pub sent: bool,
    /// Size of the map that was built, sent or not, and the files it names.
    pub map_tokens: u64,
    pub map_files: u64,
    /// Requests so far, the one that brought the summary first.
    pub requests: u64,
    /// Reads of a file that had been read or changed before the compaction.
    pub again_calls: u64,
    pub again_tokens: u64,
    /// Of those, reads of a file the map names.
    pub again_named: u64,
    /// Searches and lists of paths.
    pub search_calls: u64,
    pub search_tokens: u64,
    /// Every tool output.
    pub tool_tokens: u64,
    /// Usage of the responses to these requests.
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    /// The part of the output that was thinking. `None` in a window of an
    /// older version, which did not count it.
    pub reasoning: Option<i64>,
    /// Nothing more is counted in it: it is [`WINDOW_REQUESTS`] long, or the
    /// next compaction came, after however few requests. One that a restart
    /// cut short is closed by the next compaction as well.
    pub closed: bool,
    /// Names the window while the daemon runs: a response may end after its
    /// window did.
    #[serde(skip)]
    serial: u64,
}

/// Requests of a window.
pub const WINDOW_REQUESTS: u64 = 20;
/// Windows kept of a conversation, in memory and in its record: the newest.
pub const WINDOWS_KEPT: usize = 100;

/// What an open window compares calls with.
#[derive(Debug, Clone, Default)]
struct Open {
    /// The folder its paths are relative to: a graph that is gone for a
    /// request (it is being rebuilt) must not change how files are named.
    base: Option<PathBuf>,
    /// Files read or changed before the compaction, and those the map names.
    before: Arc<BTreeSet<String>>,
    named: Arc<BTreeSet<String>>,
    /// Ids of the calls that were counted, or were made before it.
    counted: HashSet<String>,
}

/// One tool call, as far as the map and the windows read it.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub call_id: String,
    pub did: Did,
}

#[derive(Debug, Clone)]
pub(crate) enum Did {
    /// Shell commands whose output can be told apart: one for a shell call,
    /// those of a code-mode script with, for each printed part, the command it
    /// is from (`None`: there is one command).
    Ran(Vec<Ran>, Option<Vec<usize>>),
    /// A script that cannot be read with certainty, as it is.
    Script(String),
    Patched(Vec<String>),
    /// A search of Argus's own graph.
    GraphSearch,
    Other,
}

impl Did {
    /// What a code-mode script did.
    pub(crate) fn script(plan: Option<&ScriptPlan>, script: &str) -> Did {
        match plan {
            Some(plan) => Did::Ran(
                plan.commands
                    .iter()
                    .map(|c| Ran {
                        command: c.cmd.clone(),
                        workdir: c.workdir.clone(),
                    })
                    .collect(),
                plan.prints.clone(),
            ),
            None => Did::Script(script.to_string()),
        }
    }
}

/// A tool output new in the request: the tokens of each part a script printed
/// (one for any other tool), and of the status part in front of them.
#[derive(Debug, Clone, Default)]
pub(crate) struct NewOutput {
    pub call_id: String,
    pub status: usize,
    pub parts: Vec<usize>,
}

/// What a conversation remembers about its notes while the daemon runs.
#[derive(Debug, Clone, Default)]
pub(crate) struct Memory {
    /// A request of the work itself was seen. Without one, nothing says
    /// whether a summary in the request is new.
    met: bool,
    /// Hashes of the summaries seen so far.
    summaries: HashSet<u64>,
    /// The calls of the last request since its last summary, what they handed
    /// to the patch tool, and the folder the agent worked in.
    steps: Arc<Vec<Step>>,
    patches: Arc<HashMap<String, Edit>>,
    cwd: Option<String>,
    /// The last summary, and the files changed before it.
    last_summary: Option<u64>,
    changed: Arc<Vec<Changed>>,
    pub windows: Vec<Window>,
    open: Option<Open>,
    serials: u64,
    behind: behind::Kept,
}

impl Memory {
    /// Add a response's usage to the window its request belonged to.
    pub(crate) fn charge(&mut self, window: u64, usage: &Usage) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.serial == window) {
            w.input += usage.input_tokens;
            w.cached += usage.cached_input_tokens;
            w.output += usage.output_tokens;
            *w.reasoning.get_or_insert(0) += usage.reasoning_tokens;
        }
    }

    /// The notes behind tool outputs so far, sent or not, and what came of them.
    pub(crate) fn told(&self) -> &[behind::Told] {
        &self.behind.told
    }

    /// Those of the time before the daemon restarted.
    pub(crate) fn restore_told(&mut self, told: Vec<behind::Told>) {
        self.behind.told = Arc::new(told);
    }
}

// ---------------------------------------------------------------------------
// One request
// ---------------------------------------------------------------------------

/// What a request brings that a note may be decided from.
#[derive(Debug, Default)]
pub(crate) struct Request {
    asked: Asked,
    met: bool,
    /// Item of the first typed message, when this is the conversation's first request.
    first_typed: Option<usize>,
    /// Item of the last summary, when it is new in this request.
    new_summary: Option<usize>,
    /// Hash of every summary of the request.
    summaries: Vec<u64>,
    exec: bool,
    /// The lines the instructions have already.
    told: Lines,
    cwd: Option<String>,
    pub steps: Vec<Step>,
    patches: HashMap<String, Edit>,
    pub outputs: Vec<NewOutput>,
    /// Of the calls whose outputs are new, those that may have changed files.
    pub edits: Vec<behind::Edit>,
    /// Item of the last output, when it is new and the request ends with it:
    /// the model goes on from there.
    pub last_output: Option<usize>,
    /// What was found out for the place behind it, once that was done.
    behind: Option<behind::Behind>,
    /// The map that was decided in this request, and the work it is about.
    map: Option<Decided>,
    work: Option<Work>,
    /// The files changed before the last summary, as its note has them.
    changed: Option<Vec<Changed>>,
}

/// What became of a compaction's map.
#[derive(Debug, Default)]
struct Decided {
    tokens: usize,
    files: BTreeSet<String>,
    arm: Option<bool>,
    sent: bool,
}

impl Request {
    /// Read `body` before anything in it is changed. `summaries`: its summary
    /// items (index, hash); `first_typed`: the first typed message of a
    /// conversation's genuine first request.
    pub(crate) fn read(
        body: &Value,
        summaries: &[(usize, u64)],
        first_typed: Option<usize>,
        cwd: Option<String>,
        memory: &Memory,
        opts: &Options,
    ) -> Request {
        let new_summary = summaries
            .last()
            .filter(|(_, hash)| memory.met && opts.asked == Asked::Work && !memory.summaries.contains(hash))
            .map(|(at, _)| *at);
        let first_typed = first_typed.filter(|_| opts.first_request && !memory.met && opts.asked == Asked::Work);
        let anchored = new_summary.is_some() || first_typed.is_some();
        let instructions = instructions(body).filter(|_| anchored);
        let patches = match body.get("input").and_then(Value::as_array) {
            Some(items) if opts.working_map != Trial::Off => {
                made::patches(&items[summaries.last().map_or(0, |(at, _)| at + 1)..])
            }
            _ => HashMap::new(),
        };
        Request {
            asked: opts.asked,
            met: memory.met,
            first_typed,
            new_summary,
            summaries: summaries.iter().map(|(_, hash)| *hash).collect(),
            exec: anchored && opts.batch_line && has_exec(body),
            told: Lines {
                batch: opts.batch_line && instructions.is_some_and(is_batch_line),
                focus: opts.focus_line && instructions.is_some_and(is_focus_line),
            },
            cwd,
            patches,
            ..Request::default()
        }
    }

    /// True when item `at` is one a note is decided behind.
    pub(crate) fn is_anchor(&self, at: usize) -> bool {
        self.first_typed == Some(at) || self.new_summary == Some(at) || self.ends_with(at)
    }

    /// Item `at` is the tool output the model goes on from. Not in the first
    /// request this daemon sees of a conversation: every output is new to it.
    fn ends_with(&self, at: usize) -> bool {
        self.last_output == Some(at) && self.met && self.asked == Asked::Work
    }

    /// The summary at `at` was decided on in an earlier request, which only a
    /// restart can have made this daemon forget: no compaction starts here.
    pub(crate) fn known_before(&mut self, at: usize) {
        self.new_summary = self.new_summary.filter(|new| *new != at);
    }

    /// The note of the request that stands last behind a summary.
    pub(crate) fn has_note(&mut self, note: &StoredNote) {
        if !note.changed.is_empty() {
            self.changed = Some(note.changed.clone());
        }
    }

    /// The note behind the anchor `at` (its key is `key`), seen for the first
    /// time: its text, "" for none, or `None` when nothing was to decide.
    /// `earlier`: the items before it as they go out, the anchor included.
    pub(crate) fn decide(&mut self, at: usize, key: &str, earlier: &[Value], around: &Around) -> Option<Note> {
        let Around {
            memory,
            graph,
            marker,
            opts,
            ..
        } = *around;
        if self.ends_with(at) {
            return self.look_behind(true, around);
        }
        let may_send = opts.inject_context && !opts.holdout;
        let said = |is_line: fn(&str) -> bool| earlier.iter().any(|item| message_says(item, is_line));
        let lines = Lines {
            batch: opts.batch_line && may_send && !self.told.batch && !said(is_batch_line),
            focus: opts.focus_line && may_send && !self.told.focus && !said(is_focus_line),
        };
        let text: Vec<&str> = [
            lines.batch.then(|| batch_line(self.exec)),
            lines.focus.then_some(FOCUS_LINE),
        ]
        .into_iter()
        .flatten()
        .collect();
        let line = (!text.is_empty()).then(|| text.join("\n"));
        let line = line.as_deref();
        // Codex shows the model the summary of a compaction as the last thing
        // there is: a message of the user behind it would look typed.
        let role = if self.new_summary == Some(at) { "developer" } else { "" };
        if self.new_summary != Some(at) || opts.working_map == Trial::Off {
            return line.map(|line| Note {
                text: framed(marker, None, Some(line)),
                role,
                lines,
                ..Note::default()
            });
        }
        let room = MAP_TOKENS.saturating_sub(line.map_or(0, count));
        let until = Instant::now() + opts.map_time;
        let work = work_before(memory, graph, until);
        let entries = graph.map_or_else(Vec::new, |g| entries_of(g, &work.files, opts, until));
        let checks = graph.and_then(|g| check_line(&work.checks, g.root));
        let map = build_map(&entries, checks, room, marker);
        let changed = changed_so_far(&work, &entries);
        self.work = Some(work);
        // Two conversations that open alike and compact alike (a copy, a task
        // started again) have the same key: the family tells them apart.
        let arm = (map.is_some() && may_send && opts.working_map == Trial::Trial)
            .then(|| coin("working map", &format!("{}\0{key}", opts.family)));
        let sent = map.is_some() && may_send && (opts.working_map == Trial::On || arm == Some(true));
        let body = map.as_ref().filter(|_| sent).map(|m| m.body.as_str());
        let text = match (body, line) {
            (None, None) => String::new(),
            (body, line) => framed(marker, body, line),
        };
        let built = map.is_some();
        self.map = map.map(|m| Decided {
            tokens: m.tokens,
            files: m.files,
            arm,
            sent,
        });
        Some(Note {
            text,
            role,
            map: built.then_some(sent),
            lines,
            changed,
            ..Note::default()
        })
    }

    /// The first request of the work after a compaction.
    pub(crate) fn is_after_compaction(&self) -> bool {
        self.asked == Asked::Work && self.new_summary.is_some()
    }

    /// The request is done: move the windows on and remember what the next
    /// request is compared with. Returns the window this request is in.
    pub(crate) fn finish(mut self, memory: &mut Memory, graph: Option<&Graph>, opts: &Options) -> Option<u64> {
        let mut window = None;
        if self.asked == Asked::Work && opts.working_map != Trial::Off {
            if self.new_summary.is_some() {
                self.open_window(memory, graph, opts);
            }
            window = self.count_request(memory);
        }
        // A title or an approval asked for under the same id says nothing about
        // the work: neither what was done nor which summaries it had. Nor does a
        // second summary asked for before the work went on from the first.
        let last_summary = self.summaries.last().copied();
        let is_second = self.asked == Asked::Summary
            && memory.met
            && last_summary.is_some_and(|summary| !memory.summaries.contains(&summary));
        if self.asked != Asked::Background && !is_second {
            memory.met = true;
            if let Some(changed) = self.changed {
                memory.changed = Arc::new(changed);
            } else if memory.last_summary != last_summary {
                memory.changed = Arc::default();
            }
            memory.last_summary = last_summary;
            memory.summaries.extend(&self.summaries);
            memory.steps = Arc::new(self.steps);
            memory.patches = Arc::new(self.patches);
            memory.cwd = self.cwd.or(memory.cwd.take());
        }
        if let Some(behind) = self.behind {
            memory.behind = behind.kept;
        }
        window
    }

    /// A compaction ends the window before it and starts the next one.
    fn open_window(&mut self, memory: &mut Memory, graph: Option<&Graph>, opts: &Options) {
        memory.open = None;
        if let Some(last) = memory.windows.last_mut() {
            last.closed = true;
        }
        let work = self
            .work
            .take()
            .unwrap_or_else(|| work_before(memory, graph, Instant::now() + opts.map_time));
        let before: BTreeSet<String> = work.files.into_iter().map(|f| f.path).collect();
        let map = self.map.as_ref();
        memory.serials += 1;
        memory.windows.push(Window {
            at: argus_retrieve::unix_now(),
            arm: map.and_then(|m| m.arm),
            sent: map.is_some_and(|m| m.sent),
            map_tokens: map.map_or(0, |m| m.tokens as u64),
            map_files: map.map_or(0, |m| m.files.len() as u64),
            reasoning: Some(0),
            serial: memory.serials,
            ..Window::default()
        });
        let extra = memory.windows.len().saturating_sub(WINDOWS_KEPT);
        memory.windows.drain(..extra);
        memory.open = Some(Open {
            base: work.base,
            before: Arc::new(before),
            named: Arc::new(map.map(|m| m.files.clone()).unwrap_or_default()),
            counted: memory.steps.iter().map(|s| s.call_id.clone()).collect(),
        });
    }

    /// Count this request, and the calls whose output it brings, in the open window.
    fn count_request(&self, memory: &mut Memory) -> Option<u64> {
        let open = memory.open.as_mut()?;
        let window = memory.windows.last_mut()?;
        let mut places = Places::new(open.base.as_deref(), self.cwd.as_deref());
        window.requests += 1;
        for output in &self.outputs {
            if !output.call_id.is_empty() && !open.counted.insert(output.call_id.clone()) {
                continue;
            }
            let total = output.status + output.parts.iter().sum::<usize>();
            window.tool_tokens += total as u64;
            let Some(step) = self.steps.iter().find(|s| s.call_id == output.call_id) else {
                continue;
            };
            for (what, tokens) in looked_for(step, output, total, &open.before, &open.named, &mut places) {
                match what {
                    Looked::Again { named } => {
                        window.again_calls += 1;
                        window.again_tokens += tokens as u64;
                        window.again_named += u64::from(named);
                    }
                    Looked::Search => {
                        window.search_calls += 1;
                        window.search_tokens += tokens as u64;
                    }
                }
            }
        }
        if window.requests >= WINDOW_REQUESTS {
            window.closed = true;
            memory.open = None;
        }
        memory.windows.last().map(|w| w.serial)
    }
}

/// What surrounds a decision: the conversation and its settings.
#[derive(Clone, Copy)]
pub(crate) struct Around<'a> {
    pub memory: &'a Memory,
    pub graph: Option<&'a Graph<'a>>,
    pub marker: Marker,
    pub opts: &'a Options,
    /// The notes of the conversation's ledger.
    pub stored: &'a [StoredNote],
}

/// A note decided in this request.
#[derive(Default)]
pub(crate) struct Note {
    /// "" when nothing is added.
    pub text: String,
    /// As [`StoredNote::role`] has it.
    pub role: &'static str,
    /// A map was built: whether it is in the text.
    pub map: Option<bool>,
    /// The lines in it.
    pub lines: Lines,
    /// What it is about, for one behind a tool output.
    pub about: Vec<String>,
    /// As [`StoredNote::changed`].
    pub changed: Vec<Changed>,
}

// ---------------------------------------------------------------------------
// What calls did
// ---------------------------------------------------------------------------

/// Paths looked up on disk for one map or one request at most. A long
/// conversation names tens of thousands, most of them no file.
const MAX_LOOKUPS: usize = 1000;
/// Of the words of scripts and command lines that cannot be read with
/// certainty, the ones looked at for one map at most, over all of them.
const MAX_WORDS: usize = 500;
/// Strings looked at in one script.
const MAX_SCRIPT_STRINGS: usize = 60;

/// Resolves the paths commands name to paths inside one folder. Each path is
/// looked up on disk once.
struct Places {
    /// The folder, without links; `None` when there is none to resolve in.
    root: Option<PathBuf>,
    cwd: Option<PathBuf>,
    /// At most [`MAX_LOOKUPS`]: after that, a new path is no file.
    known: HashMap<(PathBuf, String), Option<String>>,
}

impl Places {
    fn new(root: Option<&Path>, cwd: Option<&str>) -> Places {
        Places {
            root: root.and_then(|r| r.canonicalize().ok()),
            cwd: cwd.map(PathBuf::from),
            known: HashMap::new(),
        }
    }

    /// The folder a command runs in: its own or the conversation's, then the
    /// `cd`s before it.
    fn dir(&self, workdir: Option<&str>, dirs: &[String]) -> PathBuf {
        let mut at = self.cwd.clone().or_else(|| self.root.clone()).unwrap_or_default();
        if let Some(workdir) = workdir {
            at = at.join(workdir);
        }
        for dir in dirs {
            at = at.join(dir);
        }
        at
    }

    /// `path`, as a command run in `dir` names it, relative to the folder: for
    /// a file inside it only (a link out of it is outside).
    fn file(&mut self, dir: &Path, path: &str) -> Option<String> {
        let root = self.root.as_ref()?;
        let asked = (dir.to_path_buf(), path.to_string());
        if let Some(known) = self.known.get(&asked) {
            return known.clone();
        }
        if self.known.len() >= MAX_LOOKUPS {
            return None;
        }
        let look = || {
            let found = dir.join(path).canonicalize().ok()?;
            let inside = found.strip_prefix(root).ok()?;
            if !found.is_file() {
                return None;
            }
            let name = inside.to_str()?.replace('\\', "/");
            (!name.chars().any(breaks_line)).then_some(name)
        };
        let found = look();
        self.known.insert(asked, found.clone());
        found
    }
}

/// A file that was worked on.
#[derive(Debug, Clone, Default)]
struct Worked {
    path: String,
    /// Changed since the last summary, and the lines each patch added to it.
    changed: bool,
    added: Vec<HashSet<String>>,
    /// Changed before that summary: its place in [`StoredNote::changed`], and
    /// what was made or changed there.
    before: Option<usize>,
    names: Vec<String>,
    /// The calls that touched it, and the last of them: higher is newer.
    calls: usize,
    last: usize,
    /// The line ranges that were read, newest first.
    ranges: Vec<(i64, i64)>,
    /// The call counted last.
    counted: Option<usize>,
}

impl Worked {
    /// Changed at any time of the conversation.
    fn is_changed(&self) -> bool {
        self.changed || self.before.is_some()
    }
}

/// What a list of calls worked on.
#[derive(Debug, Default)]
struct Work {
    /// The folder its paths are relative to.
    base: Option<PathBuf>,
    files: Vec<Worked>,
    /// Path -> its place in `files`.
    index: HashMap<String, usize>,
    /// Files the conversation changed in another folder.
    others: Vec<Changed>,
    /// Check commands, newest first, with the folder they ran in.
    checks: Vec<(String, PathBuf)>,
    /// Words looked at so far (see [`MAX_WORDS`]).
    words: usize,
}

impl Work {
    /// Call `now`, run in `dir`, touched what it names `path`: the file, when
    /// it is one of the folder's.
    fn touch(&mut self, places: &mut Places, dir: &Path, path: &str, now: usize) -> Option<&mut Worked> {
        let path = places.file(dir, path)?;
        let files = &mut self.files;
        let i = *self.index.entry(path.clone()).or_insert_with(|| {
            files.push(Worked {
                path,
                last: now,
                ..Worked::default()
            });
            files.len() - 1
        });
        let file = self.files.get_mut(i)?;
        if file.counted.replace(now) != Some(now) {
            file.calls += 1;
        }
        Some(file)
    }

    /// The lines that the patch `edit`, run in `dir`, added to files it changed.
    fn wrote(&mut self, places: &mut Places, dir: &Path, edit: &Edit) {
        for (path, lines) in edit.added() {
            let file = places.file(dir, &path).and_then(|path| self.index.get(&path));
            if let Some(file) = file.and_then(|i| self.files.get_mut(*i)) {
                let lines = lines.into_iter().filter_map(telling);
                file.added.push(lines.map(str::to_string).collect());
            }
        }
    }

    fn change(&mut self, places: &mut Places, dir: &Path, paths: &[String], now: usize) {
        for path in paths {
            if let Some(file) = self.touch(places, dir, path, now) {
                file.changed = true;
            }
        }
    }

    fn read(&mut self, places: &mut Places, dir: &Path, paths: &[String], now: usize) {
        for path in paths {
            self.touch(places, dir, path, now);
        }
    }

    /// Of a script that cannot be followed, the reads it has as whole
    /// commands: Codex likes to loop over a list of them. A check in such a
    /// list is left out, as nothing says that it ran.
    fn script(&mut self, places: &mut Places, home: &Path, text: &str, now: usize) {
        let (patches, beside) = script_patches(text);
        // One that cannot be read is taken as the script has it.
        for patch in patches.iter().chain([&beside]) {
            self.wrote(places, home, &Edit::new(patch, None));
        }
        let commands = script_strings(text, MAX_SCRIPT_STRINGS);
        for command in commands.iter().filter(|s| !s.contains(PATCH)).rev() {
            for s in statements(command).into_iter().flatten().rev() {
                if let Purpose::ReadRange { path, start, end, .. } = &s.purpose {
                    let dir = places.dir(None, &s.dirs);
                    if let Some(file) = self.touch(places, &dir, path, now) {
                        file.ranges.push((*start as i64, *end as i64));
                    }
                }
            }
        }
        self.guess(places, home, text, now);
    }

    /// Of a text that cannot be read, the words that are files.
    fn guess(&mut self, places: &mut Places, dir: &Path, text: &str, now: usize) {
        if self.words < MAX_WORDS {
            let mut words = path_words(text);
            words.truncate(MAX_WORDS - self.words);
            self.words += words.len();
            self.read(places, dir, &words, now);
        }
    }

    fn command(&mut self, places: &mut Places, ran: &Ran, now: usize) {
        let workdir = ran.workdir.as_deref();
        let dir = places.dir(workdir, &[]);
        if ran.command.contains(PATCH) {
            self.change(places, &dir, &patched_in(&ran.command), now);
            return self.wrote(places, &dir, &Edit::new(&ran.command, None));
        }
        let Some(found) = statements(&ran.command) else {
            return self.guess(places, &dir, &ran.command, now);
        };
        for s in found.into_iter().rev() {
            let dir = places.dir(workdir, &s.dirs);
            match &s.purpose {
                Purpose::ReadWhole { path, .. } => {
                    self.touch(places, &dir, path, now);
                }
                Purpose::ReadRange { path, start, end, .. } => {
                    if let Some(file) = self.touch(places, &dir, path, now) {
                        file.ranges.push((*start as i64, *end as i64));
                    }
                }
                Purpose::Check { .. } => self.checks.push((s.text, dir)),
                Purpose::Other if runs_a_script(&s.text) => self.checks.push((s.text, dir)),
                _ => self.read(places, &dir, &s.reads, now),
            }
        }
    }
}

/// A patch handed to the shell.
const PATCH: &str = "*** Begin Patch";

/// What `steps` worked on, read from the newest back: the limits of a long
/// conversation, and the end of the time, cost it the oldest steps. `patches`:
/// what they handed to the patch tool, by call id.
fn work_of(steps: &[Step], patches: &HashMap<String, Edit>, places: &mut Places, until: Instant) -> Work {
    let mut work = Work::default();
    let home = places.dir(None, &[]);
    for (now, step) in steps.iter().enumerate().rev() {
        if Instant::now() >= until {
            break;
        }
        match &step.did {
            Did::Patched(paths) => {
                work.change(places, &home, paths, now);
                if let Some(patch) = patches.get(&step.call_id) {
                    work.wrote(places, &home, patch);
                }
            }
            Did::Script(text) => {
                work.change(places, &home, &patched_in(text), now);
                work.script(places, &home, text, now);
            }
            Did::Ran(commands, _) => {
                for ran in commands.iter().rev() {
                    work.command(places, ran, now);
                }
            }
            Did::GraphSearch | Did::Other => {}
        }
    }
    work
}

/// The work in front of a compaction: what the map is made of, and what the
/// window after it compares calls with. First what was changed since the
/// summary before, then what was changed earlier in the conversation, the
/// newest of each first, then what was read, the most often read first: with a
/// graph, only files it has.
fn work_before(memory: &Memory, graph: Option<&Graph>, until: Instant) -> Work {
    let base: Option<PathBuf> = match graph {
        Some(graph) => Some(graph.root.to_path_buf()),
        None => memory.cwd.as_deref().map(PathBuf::from),
    };
    let mut places = Places::new(base.as_deref(), memory.cwd.as_deref());
    let mut work = work_of(&memory.steps, &memory.patches, &mut places, until);
    for file in work.files.iter_mut().filter(|f| !f.added.is_empty()) {
        // A patch that failed, or that was undone since, changed nothing: most
        // of what it adds is not there. Nor is a file called changed that there
        // was no time to look at.
        let text = places
            .root
            .as_ref()
            .filter(|_| Instant::now() < until)
            .and_then(|root| read_inside(root, &file.path).ok());
        let text = text.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
        let there: HashSet<&str> = text.lines().filter_map(telling).collect();
        let stands = |line: &&String| there.contains(line.as_str());
        file.added
            .retain(|lines| lines.iter().filter(stands).count() * 2 >= lines.len());
        file.changed = !file.added.is_empty();
    }
    for (at, earlier) in memory.changed.iter().enumerate() {
        let Some(path) = places.file(Path::new(""), &earlier.file) else {
            if Path::new(&earlier.file).is_file() {
                work.others.push(earlier.clone());
            }
            continue;
        };
        let i = *work.index.entry(path.clone()).or_insert(work.files.len());
        if i == work.files.len() {
            work.files.push(Worked {
                path,
                ..Worked::default()
            });
        }
        work.files[i].before = Some(at);
        work.files[i].names = earlier.names.clone();
    }
    if let Some(graph) = graph {
        let known = in_graph(graph, &work.files);
        work.files.retain(|f| f.is_changed() || known.contains(&f.path));
    }
    work.files.sort_by_key(|f| {
        let (group, calls) = match f.before {
            _ if f.changed => (0, 0),
            Some(_) => (1, 0),
            None => (2, f.calls),
        };
        (group, Reverse(calls), Reverse(f.last), f.before)
    });
    work.base = base;
    work
}

/// What one call looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looked {
    /// A file that had been read or changed before the compaction; `named`:
    /// the map names it.
    Again { named: bool },
    /// Anything, anywhere.
    Search,
}

/// What a call looked for, and the tokens that came back for it. Commands
/// whose outputs can be told apart are told apart; a chain of them is one
/// output, and counts as a read when any of it is one.
fn looked_for(
    step: &Step,
    output: &NewOutput,
    total: usize,
    before: &BTreeSet<String>,
    named: &BTreeSet<String>,
    places: &mut Places,
) -> Vec<(Looked, usize)> {
    let of = |found: Vec<String>, search: bool| -> Option<Looked> {
        if found.iter().any(|path| before.contains(path)) {
            return Some(Looked::Again {
                named: found.iter().any(|path| named.contains(path)),
            });
        }
        search.then_some(Looked::Search)
    };
    match &step.did {
        Did::Ran(commands, prints) => {
            let mut read: Vec<(Vec<String>, bool)> = commands.iter().map(|ran| reads_of(ran, places)).collect();
            match prints {
                Some(prints) if prints.len() == output.parts.len() => {
                    let mut tokens = vec![0; commands.len()];
                    for (part, owner) in output.parts.iter().zip(prints) {
                        if let Some(t) = tokens.get_mut(*owner) {
                            *t += part;
                        }
                    }
                    read.into_iter()
                        .zip(tokens)
                        .filter_map(|((files, search), tokens)| Some((of(files, search)?, tokens)))
                        .collect()
                }
                _ => {
                    let search = read.iter().any(|(_, search)| *search);
                    let files = read.iter_mut().flat_map(|(files, _)| std::mem::take(files)).collect();
                    of(files, search).map(|l| (l, total)).into_iter().collect()
                }
            }
        }
        Did::Script(text) => {
            static SEARCH: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r#"(?:^|[\s"'`;&|(])(?:rg|grep|fd|find) "#).expect("valid regex"));
            let home = places.dir(None, &[]);
            // A patch names files it does not read.
            let files = if text.contains(PATCH) {
                Vec::new()
            } else {
                path_words(text).iter().filter_map(|w| places.file(&home, w)).collect()
            };
            of(files, SEARCH.is_match(text))
                .map(|l| (l, total))
                .into_iter()
                .collect()
        }
        Did::GraphSearch => vec![(Looked::Search, total)],
        Did::Patched(_) | Did::Other => Vec::new(),
    }
}

/// The files one command line reads, and whether it searches.
fn reads_of(ran: &Ran, places: &mut Places) -> (Vec<String>, bool) {
    let workdir = ran.workdir.as_deref();
    let dir = places.dir(workdir, &[]);
    if ran.command.contains(PATCH) {
        return (Vec::new(), false);
    }
    let Some(found) = statements(&ran.command) else {
        let files = path_words(&ran.command)
            .iter()
            .filter_map(|w| places.file(&dir, w))
            .collect();
        return (files, false);
    };
    let mut files = Vec::new();
    let mut search = false;
    for s in found {
        let dir = places.dir(workdir, &s.dirs);
        match &s.purpose {
            Purpose::ReadWhole { path, .. } | Purpose::ReadRange { path, .. } => files.extend(places.file(&dir, path)),
            Purpose::Search(_) | Purpose::Paths => search = true,
            _ => files.extend(s.reads.iter().filter_map(|w| places.file(&dir, w))),
        }
    }
    (files, search)
}

// ---------------------------------------------------------------------------
// The working map
// ---------------------------------------------------------------------------

/// Tokens of a map with its frame at most, and of the line of one file: ten
/// files fit. That of a changed one may be longer: what was made there is in it.
pub const MAP_TOKENS: usize = 500;
const MAP_LINE_TOKENS: usize = 50;
const MAP_CHANGED_TOKENS: usize = 80;
/// How long a map may take, all its reads together ([`Options::map_time`]).
/// Checked between them, so each of them is small. The compaction before it
/// takes seconds.
pub const MAP_TIME: std::time::Duration = std::time::Duration::from_millis(200);
/// Files a map names at most, and what it says about each: a file that was
/// changed has more names.
const MAP_FILES: usize = 16;
const MAP_NAMES: usize = 3;
const MAP_NAMES_CHANGED: usize = 6;
const MAP_USERS: usize = 3;
const MAP_TESTS: usize = 2;
/// Changed files that are kept for the later maps, the newest first, and the
/// names of each.
const CHANGED_KEPT: usize = 40;
const NAMES_KEPT: usize = 8;
/// Check commands a map names at most, the characters of one, and the newest
/// ones looked at for them.
const MAP_CHECKS: usize = 2;
const MAP_CHECK_CHARS: usize = 100;
const MAP_CHECKS_LOOKED_AT: usize = 40;
/// A file that was read whole or only changed has no lines to go by: who uses
/// it is asked for this many of its symbols, those the graph ranks highest
/// among the first [`MAP_SYMBOLS_RANKED`].
const MAP_SYMBOLS_ASKED: usize = 4;
const MAP_SYMBOLS_RANKED: usize = 300;
/// A longer name (a heading of a document) is not named.
const MAP_NAME_CHARS: usize = 60;
/// Uses of one symbol read at most. One with as many is used everywhere: which
/// files come first says nothing, and it is left out.
const MAP_USES: usize = 200;

/// The opening line of a note with a map, and of one without.
const MAP_INTRO: &str = "Where the work stood before the summary above, from Argus, not the user. What is named here exists already, at these lines as of now: go straight there instead of searching again, and use it instead of writing it a second time. The list is not complete: search for what is not in it.";
const LINE_INTRO: &str = "From Argus, not the user.";

/// A note as it goes out: nothing the project wrote can end its frame.
fn framed(marker: Marker, map: Option<&str>, line: Option<&str>) -> String {
    let tag = marker.context_tag();
    let intro = if map.is_some() { MAP_INTRO } else { LINE_INTRO };
    let parts: Vec<String> = [map.map(without_context_tags), line.map(str::to_string)]
        .into_iter()
        .flatten()
        .collect();
    format!("<{tag}>\n{intro}\n\n{}\n</{tag}>", parts.join("\n\n"))
}

/// A working map, without its frame.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Map {
    body: String,
    /// Its size with the frame.
    tokens: usize,
    files: BTreeSet<String>,
}

/// The paths of `files` the graph has a file of.
fn in_graph(graph: &Graph, files: &[Worked]) -> HashSet<String> {
    let ids: Vec<String> = files.iter().map(|f| file_id(&f.path)).collect();
    graph
        .store
        .nodes(&ids)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.label == NodeLabel::File)
        .map(|n| n.file_path)
        .collect()
}

/// What a map can say about one file.
#[derive(Debug, Default)]
struct Entry {
    path: String,
    changed: bool,
    /// It changed after the graph read it: its line numbers are not known.
    newer: bool,
    /// What was made or changed in it and the symbols that were read, each with
    /// its first line: the one that says most about the work first.
    names: Vec<(i64, String)>,
    users: Vec<String>,
    tests: Vec<String>,
    /// What was made or changed in it, for the later maps.
    kept: Vec<String>,
}

/// How much of an [`Entry`] is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    names: usize,
    users: usize,
    tests: usize,
}

impl Shown {
    /// What is added to the lines, one thing after the other, while there is
    /// room: who uses a file before more of the names in it.
    const MORE: [Shown; 7] = {
        const USER: Shown = Shown {
            names: 0,
            users: 1,
            tests: 0,
        };
        const TEST: Shown = Shown {
            names: 0,
            users: 0,
            tests: 1,
        };
        [USER, TEST, Shown::NAME, USER, Shown::NAME, USER, TEST]
    };
    const NAME: Shown = Shown {
        names: 1,
        users: 0,
        tests: 0,
    };

    fn plus(self, more: Shown) -> Shown {
        Shown {
            names: self.names + more.names,
            users: self.users + more.users,
            tests: self.tests + more.tests,
        }
    }
}

impl Entry {
    /// Its line, with the names in the order of the file.
    fn line(&self, shown: Shown) -> String {
        let state = match (self.changed, self.newer) {
            (true, true) => " (changed, newer than the graph)",
            (true, false) => " (changed)",
            (false, true) => " (newer than the graph)",
            (false, false) => "",
        };
        let mut line = format!("- {}{state}", self.path);
        let mut names: Vec<&(i64, String)> = self.names.iter().take(shown.names).collect();
        names.sort_by_key(|(start, _)| *start);
        let names: Vec<&str> = names.into_iter().map(|(_, name)| name.as_str()).collect();
        let first = |of: &[String], most: usize| of[..most.min(of.len())].join(", ");
        for (before, what) in [
            (": ", names.join(", ")),
            ("; used by ", first(&self.users, shown.users)),
            ("; tests: ", first(&self.tests, shown.tests)),
        ] {
            if !what.is_empty() {
                line.push_str(before);
                line.push_str(&what);
            }
        }
        line
    }

    fn says_more_than_a_path(&self) -> bool {
        !(self.names.is_empty() && self.users.is_empty() && self.tests.is_empty())
    }

    /// Its line with `shown` is not too long.
    fn is_short(&self, shown: Shown) -> bool {
        let most = if self.changed {
            MAP_CHANGED_TOKENS
        } else {
            MAP_LINE_TOKENS
        };
        count(&self.line(shown)) <= most
    }
}

/// A map while it is built.
struct Draft<'a> {
    entries: &'a [Entry],
    marker: Marker,
    /// Its tokens at most, with the frame.
    room: usize,
    /// The entries it names, and how much of each is shown.
    lines: Vec<(usize, Shown)>,
    /// Its last line.
    checks: Option<String>,
}

impl Draft<'_> {
    fn body(&self) -> String {
        let lines = self.lines.iter().map(|(i, shown)| self.entries[*i].line(*shown));
        lines.chain(self.checks.clone()).collect::<Vec<_>>().join("\n")
    }

    fn tokens(&self) -> usize {
        count(&framed(self.marker, Some(&self.body()), None))
    }

    fn fits(&self) -> bool {
        self.tokens() <= self.room
    }

    /// Names the entries `files` while there is room, each with one name in it.
    /// A file without that still saves the search for it.
    fn name(&mut self, files: Range<usize>) {
        for i in files {
            for shown in [Shown::NAME, Shown::default()] {
                if shown != Shown::default() && !self.entries[i].is_short(shown) {
                    continue;
                }
                self.lines.push((i, shown));
                if self.fits() {
                    break;
                }
                self.lines.pop();
            }
        }
    }

    /// Says `more` about each entry it names, where there is room for it.
    fn say(&mut self, more: Shown) {
        for k in 0..self.lines.len() {
            let (i, had) = self.lines[k];
            let (entry, shown) = (&self.entries[i], had.plus(more));
            if entry.line(shown) == entry.line(had) || !entry.is_short(shown) {
                continue;
            }
            self.lines[k].1 = shown;
            if !self.fits() {
                self.lines[k].1 = had;
            }
        }
    }
}

/// Where the work before a compaction stood: the files it changed and read,
/// with the places in them, who uses those and which tests cover them, in at
/// most `room` tokens with the frame. `None` when there is too little to say.
fn build_map(entries: &[Entry], checks: Option<String>, room: usize, marker: Marker) -> Option<Map> {
    let entries = &entries[..entries.len().min(MAP_FILES)];
    let mut draft = Draft {
        entries,
        marker,
        room,
        lines: Vec::new(),
        checks: None,
    };
    // The best first: what was changed, how it was checked, all that was made
    // or changed there, what was read, and who uses it.
    let changed = entries.iter().take_while(|e| e.changed).count();
    draft.name(0..changed);
    draft.checks = checks;
    if !draft.fits() {
        draft.checks = None;
    }
    for _ in 1..MAP_NAMES_CHANGED {
        draft.say(Shown::NAME);
    }
    draft.name(changed..entries.len());
    for more in Shown::MORE {
        draft.say(more);
    }
    let named = || draft.lines.iter().map(|(i, _)| &entries[*i]);
    if draft.lines.len() < 2 || !named().any(Entry::says_more_than_a_path) {
        return None;
    }
    Some(Map {
        tokens: draft.tokens(),
        files: named().map(|e| e.path.clone()).collect(),
        body: draft.body(),
    })
}

/// The files changed until now, for the maps after later compactions.
fn changed_so_far(work: &Work, entries: &[Entry]) -> Vec<Changed> {
    let base = work.base.as_deref().unwrap_or(Path::new(""));
    let files = work.files.iter().enumerate().filter(|(_, f)| f.is_changed());
    let files = files.map(|(i, f)| Changed {
        file: base.join(&f.path).to_string_lossy().into_owned(),
        names: entries.get(i).map_or(&f.names, |e| &e.kept).clone(),
    });
    files.chain(work.others.iter().cloned()).take(CHANGED_KEPT).collect()
}

/// A file as it is now, and whether that is what the graph has read of it;
/// `None` when the graph has nothing of it.
fn as_it_is(graph: &Graph, path: &str) -> (Vec<u8>, Option<bool>) {
    let on_disk = read_inside(graph.root, path).unwrap_or_default();
    let info = graph.store.file_info(path).ok().flatten();
    let is_read = info.map(|info| info.content_hash == content_hash(&on_disk));
    (on_disk, is_read)
}

/// What the graph says about each of `files`, in their order: the first
/// [`MAP_FILES`], and every changed one that is kept for the later maps. A part
/// the graph cannot answer, or not `until` then, is left out: of the last files
/// first.
///
/// Small graph reads, none of them deeper than one edge, and only edges written
/// in the source (`static`).
fn entries_of(graph: &Graph, files: &[Worked], opts: &Options, until: Instant) -> Vec<Entry> {
    let in_time = || Instant::now() < until;
    let changed = files.iter().take_while(|f| f.is_changed()).count();
    let files = &files[..files.len().min(MAP_FILES.max(changed.min(CHANGED_KEPT)))];
    let schema = behind::schema_of(graph, opts, until.min(Instant::now() + opts.map_time / 2));
    let mut entries: Vec<Entry> = files
        .iter()
        .map(|file| Entry {
            path: file.path.clone(),
            changed: file.is_changed(),
            kept: file.names.clone(),
            ..Entry::default()
        })
        .collect();
    // The symbols to ask the users of, by file.
    let mut asked: Vec<Vec<String>> = Vec::with_capacity(files.len());
    for (entry, file) in entries.iter_mut().zip(files) {
        if !in_time() {
            break;
        }
        asked.push(name_things(graph, schema.as_deref(), file, entry, until));
    }
    let mut as_read: HashMap<String, bool> = HashMap::new();
    for (entry, ids) in entries.iter_mut().zip(asked).take(MAP_FILES) {
        // File -> how often it uses one of them, and whether only its tests do.
        let mut users: BTreeMap<String, (usize, bool)> = BTreeMap::new();
        for id in ids {
            if !in_time() {
                return entries;
            }
            let uses = graph.store.users_of(&id, MAP_USES).unwrap_or_default();
            if uses.len() >= MAP_USES {
                continue;
            }
            for (file, test) in uses {
                if !file.is_empty() && file != entry.path && !file.chars().any(breaks_line) {
                    let (uses, only_tests) = users.entry(file).or_insert((0, true));
                    *uses += 1;
                    *only_tests &= test;
                }
            }
        }
        // The files that use it most first.
        let mut users: Vec<(String, (usize, bool))> = users.into_iter().collect();
        users.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(&b.0)));
        for (file, (_, test)) in users {
            let (list, most) = match test {
                true => (&mut entry.tests, MAP_TESTS),
                false => (&mut entry.users, MAP_USERS),
            };
            // One that changed since may use it no more.
            let is_read = |file: &String| as_it_is(graph, file).1 == Some(true);
            if list.len() < most && *as_read.entry(file.clone()).or_insert_with_key(is_read) {
                list.push(file);
            }
        }
    }
    entries
}

/// Puts into `entry` what was made, changed and read in `file`. Returns the
/// symbols whose users are worth asking for.
fn name_things(
    graph: &Graph,
    schema: Option<&Schema>,
    file: &Worked,
    entry: &mut Entry,
    until: Instant,
) -> Vec<String> {
    let mut symbols: Vec<NodeRec> = graph
        .store
        .symbols_of_file(&file.path)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !matches!(s.kind.as_str(), kind::MODULE | kind::DOCUMENT))
        .collect();
    let (on_disk, is_read) = as_it_is(graph, &file.path);
    let text = String::from_utf8_lossy(&on_disk);
    entry.newer = is_read == Some(false);
    let is_read = is_read == Some(true);
    let mut tables = HashMap::new();
    if let Some(schema) = schema.filter(|_| is_read) {
        let (names, others) = made::tables_of(schema, &file.path, &text, &symbols);
        tables = names;
        symbols.extend(others);
    }
    let mut named: Vec<&NodeRec> = Vec::new();
    if is_read && file.is_changed() {
        named = made::written(&symbols, &text, &file.added);
        // Up to 0.5.1 a table that is a constant was kept as `table orders`.
        let is_name = |kept: &str, s: &NodeRec| kept == name_of(s) || kept.strip_prefix("table ") == Some(name_of(s));
        let is_known = |s: &&NodeRec| file.names.iter().any(|name| is_name(name, s));
        named.extend(symbols.iter().filter(is_known));
        named.retain(|s| can_be_named(s));
        let mut seen = HashSet::new();
        named.retain(|s| seen.insert(name_of(s)));
        entry.kept = named.iter().take(NAMES_KEPT).map(|s| name_of(s).to_string()).collect();
    }
    // A class that is a table goes by its own name where its head was read, and
    // not by those of its parts.
    let is_head_read = |s: &&NodeRec| {
        file.ranges
            .iter()
            .any(|(from, to)| (*from..=*to).contains(&s.start_line))
    };
    let is_table = |s: &&NodeRec| tables.contains_key(&s.id);
    let of_tables: Vec<&NodeRec> = symbols.iter().filter(is_table).filter(is_head_read).collect();
    let is_in = |s: &NodeRec, n: &NodeRec| n.start_line <= s.start_line && s.end_line <= n.end_line;
    let is_value = |s: &NodeRec| s.kind == kind::CONSTANT && !tables.contains_key(&s.id);
    for s in symbols_read(&symbols, &file.ranges, is_value, until) {
        let s = of_tables.iter().find(|table| is_in(s, table)).copied().unwrap_or(s);
        if (is_read || has_word(&text, &s.name)) && !named.iter().any(|n| is_in(s, n)) {
            named.push(s);
        }
    }
    named.truncate(if file.is_changed() {
        MAP_NAMES_CHANGED
    } else {
        MAP_NAMES
    });
    // Line numbers in the graph are only right for the content it has read, and
    // where a table that is a constant ends is not in it.
    let shown = |s: &&NodeRec| {
        let of_it = tables.get(&s.id).map(Vec::as_slice);
        // A class says what it is, a constant called like its table does not.
        let sign = match of_it {
            Some([]) if s.kind == kind::CONSTANT => "table ",
            _ => "",
        };
        let table = match of_it {
            None | Some([]) => String::new(),
            Some([table]) => format!(" (table {table})"),
            Some(tables) => format!(
                " ({} tables: {})",
                tables.len(),
                tables[..tables.len().min(3)].join(", ")
            ),
        };
        let lines = match (is_read, s.label) {
            (false, _) => String::new(),
            (true, NodeLabel::Symbol) if s.start_line != s.end_line => format!(" {}-{}", s.start_line, s.end_line),
            (true, _) => format!(" {}", s.start_line),
        };
        (s.start_line, format!("{sign}{}{table}{lines}", name_of(s)))
    };
    entry.names = named.iter().map(shown).collect();
    if named.is_empty() {
        return most_used(graph, &symbols);
    }
    named.iter().take(MAP_SYMBOLS_ASKED).map(|s| s.id.clone()).collect()
}

/// A short name on one line.
fn can_be_named(s: &NodeRec) -> bool {
    !s.name.is_empty() && s.name.chars().count() <= MAP_NAME_CHARS && !s.name.chars().any(breaks_line)
}

/// Of a file's symbols the ones most of the code depends on.
fn most_used(graph: &Graph, symbols: &[NodeRec]) -> Vec<String> {
    let ids: Vec<String> = symbols.iter().take(MAP_SYMBOLS_RANKED).map(|s| s.id.clone()).collect();
    let mut ranked = graph.store.metrics(&ids).unwrap_or_default();
    ranked.retain(|m| m.degree > 0 && m.degree < MAP_USES as i64);
    ranked.sort_by(|a, b| b.rank.total_cmp(&a.rank));
    ranked.into_iter().take(MAP_SYMBOLS_ASKED).map(|m| m.id).collect()
}

/// The symbols the line ranges (newest first) show, at most [`MAP_NAMES`]: of
/// nested ones the innermost, those of the newest range first, and within one
/// range the ones it shows most of, a mere value (`is_value`) after the others. A
/// test says less about the work than what it tests, and comes after everything
/// else. A range not looked at `until` then is left out.
fn symbols_read<'a>(
    symbols: &'a [NodeRec],
    ranges: &[(i64, i64)],
    is_value: impl Fn(&NodeRec) -> bool,
    until: Instant,
) -> Vec<&'a NodeRec> {
    // By their first line, and of those that start together the longest first:
    // what lies inside a symbol stands behind it.
    let mut sorted: Vec<&NodeRec> = symbols.iter().collect();
    sorted.sort_by_key(|s| (s.start_line, Reverse(s.end_line)));
    let mut named: Vec<&NodeRec> = Vec::new();
    let mut tests: Vec<&NodeRec> = Vec::new();
    for (start, end) in ranges {
        if named.len() >= MAP_NAMES || Instant::now() >= until {
            break;
        }
        let shown = |s: &NodeRec| s.end_line.min(*end) - s.start_line.max(*start) + 1;
        // One pass from the back. `first_end` is the smallest last line of the
        // symbols behind this one: one of them lies inside it when that is not
        // behind its own. Symbols of the same lines do not count as inside.
        let mut inner: Vec<&NodeRec> = Vec::new();
        let mut first_end = i64::MAX;
        let mut before: Option<(i64, i64)> = None;
        for s in sorted.iter().rev().filter(|s| shown(s) > 0) {
            let lines = (s.start_line, s.end_line);
            if let Some((_, end)) = before.filter(|b| *b != lines) {
                first_end = first_end.min(end);
            }
            before = Some(lines);
            if first_end > s.end_line {
                inner.push(s);
            }
        }
        inner.reverse();
        inner.sort_by_key(|s| (is_value(s), Reverse(shown(s)), s.start_line));
        for s in inner {
            let is_new = can_be_named(s) && !named.iter().chain(&tests).any(|o| o.name == s.name);
            let list = if s.is_test { &mut tests } else { &mut named };
            if is_new && list.len() < MAP_NAMES {
                list.push(s);
            }
            if named.len() >= MAP_NAMES {
                break;
            }
        }
    }
    named.extend(tests);
    named.truncate(MAP_NAMES);
    named
}

// ---------------------------------------------------------------------------
// The checks a map may name
// ---------------------------------------------------------------------------

// The command was the model's, but the map that repeats it is kept and sent by
// Argus. A secret cannot be told from another value by its looks, so the rule
// is the other way round: a check is named when every word of it is one of the
// kinds below, and any other word leaves the whole command out.

/// Programs that run a script or a target by its name: whether it is a check,
/// the name says (see [`is_check_name`]).
const SCRIPT_RUNNERS: [&str; 6] = ["npm", "pnpm", "yarn", "bun", "make", "dotnet"];
/// Check tools whose other words are goals and tasks, named the same way.
const TASK_TOOLS: [&str; 4] = ["mvn", "mvnw", "gradle", "gradlew"];

/// Words that may stand anywhere: they say what is done, and to nothing.
const PLAIN_WORDS: [&str; 10] = [
    "test", "build", "check", "vet", "clippy", "nextest", "run", "clean", "+nightly", "+stable",
];

/// Options without a value.
const FLAGS: [&str; 71] = [
    // cargo
    "--release",
    "--workspace",
    "--all",
    "--all-targets",
    "--all-features",
    "--no-default-features",
    "--lib",
    "--bins",
    "--examples",
    "--benches",
    "--doc",
    "--locked",
    "--offline",
    "--frozen",
    "--no-run",
    "--no-deps",
    "--no-fail-fast",
    "--fail-fast",
    "--keep-going",
    "--nocapture",
    "--no-capture",
    "--show-output",
    "--exact",
    "--ignored",
    "--include-ignored",
    "--quiet",
    "--verbose",
    // pytest, mypy, ruff
    "--last-failed",
    "--lf",
    "--failed-first",
    "--ff",
    "--stepwise",
    "--sw",
    "--no-cov",
    "--no-header",
    "--no-summary",
    "--collect-only",
    "--strict",
    "--strict-markers",
    "--strict-config",
    // npm, jest, vitest, tsc
    "--run",
    "--ci",
    "--coverage",
    "--silent",
    "--if-present",
    "--runInBand",
    "--passWithNoTests",
    "--pass-with-no-tests",
    "--noEmit",
    // go
    "-race",
    "-short",
    "-cover",
    "-json",
    // mvn, gradle, dotnet
    "-am",
    "-amd",
    "-ntp",
    "-DskipTests",
    "-DskipITs",
    "--batch-mode",
    "--continue",
    "--rerun-tasks",
    "--no-daemon",
    "--stacktrace",
    "--info",
    "--debug",
    "--no-build",
    "--no-restore",
    "--nologo",
    // gcc, clang
    "-Wall",
    "-Wextra",
    "-Werror",
];

/// Options that take the name of a test, a module, a package, a feature or a
/// lint, several of them, or a path.
const NAME_OPTIONS: [&str; 38] = [
    "-p",
    "--package",
    "--test",
    "--tests",
    "--bin",
    "--example",
    "--bench",
    "--features",
    "--exclude",
    "--skip",
    "-k",
    "-m",
    "--cov",
    "-run",
    "-tags",
    "-pl",
    "--projects",
    "-Dtest",
    "-Dit.test",
    "-t",
    "--testNamePattern",
    "--testPathPattern",
    "--grep",
    "--filter",
    "--project",
    "--profile",
    "--prefix",
    "--dir",
    "--cwd",
    "--ext",
    "-w",
    "-C",
    "-D",
    "-W",
    "-A",
    "-F",
    "--select",
    "--ignore",
];

/// Options that take a number: of jobs, of failures, of seconds.
const NUMBER_OPTIONS: [&str; 17] = [
    "-j",
    "--jobs",
    "-n",
    "--numprocesses",
    "-T",
    "--test-threads",
    "--maxfail",
    "--max-failures",
    "--max-warnings",
    "--maxWorkers",
    "--max-workers",
    "--timeout",
    "-timeout",
    "-count",
    "--retries",
    "--reruns",
    "--durations",
];

/// Options that take one of [`VALUES`].
const VALUE_OPTIONS: [&str; 19] = [
    "--tb",
    "--color",
    "--pretty",
    "--capture",
    "--cov-report",
    "--import-mode",
    "--dist",
    "--watch",
    "--watchAll",
    "--reporter",
    "--message-format",
    "--console",
    "--output-format",
    "-c",
    "--configuration",
    "--verbosity",
    "--logger",
    "-DskipTests",
    "-DfailIfNoTests",
];
const VALUES: [&str; 36] = [
    "true",
    "false",
    "auto",
    "always",
    "never",
    "yes",
    "no",
    "on",
    "off",
    "short",
    "long",
    "line",
    "native",
    "plain",
    "rich",
    "term",
    "term-missing",
    "dot",
    "verbose",
    "quiet",
    "minimal",
    "normal",
    "detailed",
    "diagnostic",
    "concise",
    "full",
    "default",
    "basic",
    "sys",
    "fd",
    "importlib",
    "loadfile",
    "loadscope",
    "worksteal",
    "Release",
    "Debug",
];

/// Parts of a name that say a value next to it may be a secret.
const SECRET_NAMES: [&str; 12] = [
    "pass", "secret", "token", "key", "jwt", "cookie", "dsn", "cred", "auth", "bearer", "pwd", "pw",
];

/// Files a command may name that are gone since it ran: source code only.
const SOURCES: [&str; 31] = [
    "rs", "py", "pyi", "go", "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte", "astro", "java",
    "kt", "kts", "scala", "groovy", "c", "h", "cc", "cpp", "cxx", "hpp", "cs", "fs", "rb", "php", "swift",
];

/// Where a command ran: a folder, and the repository it is in. Both without links.
#[derive(Clone, Copy)]
struct Here<'a> {
    dir: &'a Path,
    root: &'a Path,
}

impl Here<'_> {
    /// True for a path in the repository: one that is there, links followed,
    /// or one that is gone and looks like a source file. The name of a test
    /// may follow it (`tests/a.py::test_b`), or go's `...`.
    fn holds(self, word: &str) -> bool {
        let mut parts = word.split("::");
        let path = parts.next().unwrap_or(word);
        let path = path.strip_suffix("...").unwrap_or(path);
        if path.is_empty() || path.starts_with('/') || path.split('/').any(|p| p == "..") || !parts.all(is_name) {
            return false;
        }
        if let Ok(found) = self.dir.join(path).canonicalize() {
            return found.starts_with(self.root);
        }
        let path = Path::new(path);
        let source = path.extension().and_then(|e| e.to_str());
        source.is_some_and(|e| SOURCES.contains(&e))
            && path.iter().all(|p| p == "." || p.to_str().is_some_and(is_name))
            && path
                .ancestors()
                .find_map(|p| self.dir.join(p).canonicalize().ok())
                .is_some_and(|found| found.starts_with(self.root))
    }

    /// True when `value` is what the option `name` takes.
    fn takes(self, name: &str, value: &str) -> bool {
        is_option(name).is_some()
            && (self.holds(value)
                || NAME_OPTIONS.contains(&name) && are_names(value)
                || NUMBER_OPTIONS.contains(&name) && is_number(value)
                || VALUE_OPTIONS.contains(&name) && VALUES.contains(&value))
    }

    /// True for a variable in front of a check that only says how it runs.
    fn sets(self, name: &str, value: &str) -> bool {
        const LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];
        match name {
            "CI" => ["0", "1", "true", "false"].contains(&value),
            "NODE_ENV" => ["test", "development", "production"].contains(&value),
            "RUST_BACKTRACE" => ["0", "1", "full"].contains(&value),
            "RUST_LOG" => value.split(',').all(|part| match part.split_once('=') {
                Some((module, level)) => is_name(module) && LEVELS.contains(&level),
                None => LEVELS.contains(&part),
            }),
            "PYTHONPATH" => value.split(':').all(|path| self.holds(path)),
            _ => false,
        }
    }
}

fn may_be_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_NAMES.iter().any(|part| name.contains(part))
}

/// `4`, `600`, `30s`, `auto`.
fn is_number(value: &str) -> bool {
    let digits = value.strip_suffix(['s', 'm', 'h', 'C']).unwrap_or(value);
    value == "auto" || (1..=4).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The name of a test, a module, a package or a feature:
/// `notes::tests::a_map`, `OrderServiceTest`, `orders-api`. Few of them have
/// digits, and those that have them have few; a key, a code or a hash has more.
/// What starts with a dash is an option.
fn is_name(name: &str) -> bool {
    let digits = |of: &str| of.bytes().filter(u8::is_ascii_digit).count();
    let name = name.replace("::", ".");
    name.len() <= 80
        && !name.starts_with('-')
        && digits(&name) <= 3
        && name.bytes().any(|b| b.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.*".contains(&b))
        && name
            .split(['_', '-', '.', '*'])
            .all(|part| part.len() <= 40 && (digits(part) == 0 || digits(part) == part.len() || part.len() <= 4))
        && !may_be_secret(&name)
}

/// One name, several, or an expression of them: `cart and not slow`. pytest
/// switches a plugin off with `no:` in front of it.
fn are_names(value: &str) -> bool {
    let value = value.strip_prefix("no:").unwrap_or(value);
    let mut words = value
        .split([' ', ',', '|', '(', ')'])
        .filter(|w| !w.is_empty())
        .peekable();
    words.peek().is_some() && words.all(is_name)
}

/// The name of a script, a goal or a target that checks something, as far as
/// it says: `test:unit`, `typecheck`, `:orders:test`.
fn is_check_name(word: &str) -> bool {
    const CHECKS: [&str; 10] = [
        "test", "check", "lint", "build", "verify", "compile", "types", "coverage", "spec", "e2e",
    ];
    let lower = word.to_ascii_lowercase();
    word.split(':').filter(|part| !part.is_empty()).all(is_name) && CHECKS.iter().any(|check| lower.contains(check))
}

/// Whether `word` is an option that says nothing by itself: `None` when it may
/// say more (`-phunter2`), and `Some(false)` for one this file does not know,
/// so the next word may be its value.
fn is_option(word: &str) -> Option<bool> {
    // Several letters in one word (`-xvs`, `-rA`), and a number behind one (`-j4`).
    static LETTERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^-(?:[qvsxl]{1,5}|[eBU]|r[fEsxXpPwaAN]{1,6}|[jnT][0-9]{1,3}C?|O[0-3sg])$").expect("valid regex")
    });
    static UNKNOWN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-(?:[A-Za-z]|-[A-Za-z][A-Za-z-]{1,39})$").expect("valid regex"));
    let known = FLAGS.contains(&word)
        || NAME_OPTIONS.contains(&word)
        || NUMBER_OPTIONS.contains(&word)
        || VALUE_OPTIONS.contains(&word)
        || LETTERS.is_match(word);
    (known || UNKNOWN.is_match(word) && !may_be_secret(word)).then_some(known)
}

/// True for a statement that runs a package's script or a target, which may be
/// a check.
fn runs_a_script(text: &str) -> bool {
    let program = text.split_whitespace().find(|w| !w.contains('='));
    program.is_some_and(|p| SCRIPT_RUNNERS.contains(&p)) && !text.contains('|')
}

/// True for a check command, run in `dir` of the repository `root`, that
/// certainly holds no secret and names nothing outside the repository. Behind
/// a known check tool it may have, and nothing else:
///
/// - options without a value;
/// - paths in the repository, also as the value of an option;
/// - names of tests, modules and packages after [`NAME_OPTIONS`], and, when no
///   option of unknown meaning stands before them, a test's name for cargo and
///   a check's name for [`TASK_TOOLS`] and [`SCRIPT_RUNNERS`];
/// - numbers after [`NUMBER_OPTIONS`] and one of [`VALUES`] after [`VALUE_OPTIONS`].
fn harmless(command: &str, dir: &Path, root: &Path) -> bool {
    // No expansion, no escape, no address, and nothing but plain words.
    static PLAIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^[A-Za-z0-9_ ./:,=+*\[\]"'|>&()-]+$"#).expect("valid regex"));
    // How the keys of well-known services start: never named, wherever they stand.
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:^|[^A-Za-z0-9])(?:(?i:sk|pk|rk|ghp|gho|ghs|ghu|ghr|github_pat|glpat|npm|pypi|hf|shpat|dop_v1|xox[a-z])[-_][A-Za-z0-9_-]{4}|AIza|AKIA|ASIA[A-Z0-9]|eyJ|ya29|SG\.)",
        )
        .expect("valid regex")
    });
    let here = Here { dir, root };
    if !PLAIN.is_match(command) || KEY.is_match(command) {
        return false;
    }
    let Some(stages) = plain_stages(command) else {
        return false;
    };
    let Some((check, cuts)) = stages.split_first() else {
        return false;
    };
    // Behind a pipe, what only cuts the output: `| tail -5`.
    let cut = |stage: &Vec<String>| {
        let (program, args) = stage.split_first().map_or(("", &stage[..]), |(p, a)| (p.as_str(), a));
        let lines = |a: &String| a == "-n" || is_number(a.trim_start_matches("-n").trim_start_matches('-'));
        program == "cat" && args.is_empty() || ["head", "tail"].contains(&program) && args.iter().all(lines)
    };
    if !cuts.iter().all(cut) {
        return false;
    }
    let mut words: &[String] = check;
    while let Some((name, value)) = words.first().and_then(|w| w.split_once('=')) {
        if !here.sets(name, value) {
            return false;
        }
        words = &words[1..];
    }
    // Through RTK, which only shows the output in another way.
    for wrapper in [&["rtk"][..], &["proxy", "bypass"]] {
        match words.split_first() {
            Some((first, rest)) if wrapper.contains(&first.as_str()) => words = rest,
            _ => break,
        }
    }
    // The tool: the program itself, or behind launchers (`timeout 600 npx jest`).
    let launches = |(i, w): (usize, &String)| {
        LAUNCHERS.contains(&w.as_str()) || is_option(w).is_some() || i > 0 && words[i - 1] == "timeout" && is_number(w)
    };
    let tool = words
        .iter()
        .position(|w| CHECK_TOOLS.contains(&basename(w)))
        .filter(|at| words.iter().enumerate().take(*at).all(launches));
    let runner = words.first().filter(|w| SCRIPT_RUNNERS.contains(&w.as_str()));
    let (program, args) = match (tool, runner) {
        (Some(at), _) => (words[at].as_str(), &words[at + 1..]),
        (None, Some(runner)) => (runner.as_str(), &words[1..]),
        (None, None) => return false,
    };
    let tool = basename(program);
    if tool != program && !["./gradlew", "./mvnw"].contains(&program) && !here.holds(program) {
        return false;
    }
    let runs_tasks = TASK_TOOLS.contains(&tool) || SCRIPT_RUNNERS.contains(&tool);
    let names = |word: &str| {
        tool == "cargo" && is_name(word)
            || runs_tasks && is_check_name(word)
            || ["mvn", "mvnw"].contains(&tool) && ["install", "package"].contains(&word)
    };
    // Every option so far is known: the next word is not the value of one.
    let mut known = true;
    // A script or a target is a check by its name only.
    let mut checks = !SCRIPT_RUNNERS.contains(&tool);
    let mut args = args.iter().map(String::as_str).peekable();
    while let Some(word) = args.next() {
        if word == "--" {
            continue;
        }
        if !word.starts_with('-') {
            if !(PLAIN_WORDS.contains(&word) || here.holds(word) || known && names(word)) {
                return false;
            }
            checks |= !["run", "clean"].contains(&word) && (PLAIN_WORDS.contains(&word) || is_check_name(word));
            continue;
        }
        if let Some((name, value)) = word.split_once('=') {
            if !here.takes(name, value) {
                return false;
            }
            continue;
        }
        let Some(is_known) = is_option(word) else {
            return false;
        };
        let takes_one = NAME_OPTIONS.contains(&word) || NUMBER_OPTIONS.contains(&word) || VALUE_OPTIONS.contains(&word);
        let had_it = takes_one && args.next_if(|value| here.takes(word, value)).is_some();
        // Without the value it takes, what follows is not a name either.
        known &= is_known && (!takes_one || had_it || args.peek().is_none_or(|next| next.starts_with('-')));
    }
    checks
}

/// The line that names the last checks that ran (`checks` is newest first).
fn check_line(checks: &[(String, PathBuf)], root: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let mut shown: Vec<String> = Vec::new();
    for (command, dir) in checks.iter().take(MAP_CHECKS_LOOKED_AT) {
        let command = command.trim_end_matches(" 2>&1");
        let command = ["ARGUS_RAW=1 ", "LGE_RAW=1 "]
            .iter()
            .fold(command, |c, marker| c.strip_prefix(marker).unwrap_or(c));
        // A folder that is gone or outside the repository: nothing is said.
        let Some(dir) = dir.canonicalize().ok().filter(|d| d.starts_with(&root)) else {
            continue;
        };
        // Where it ran, when that is not the folder of the repository.
        let Some(inside) = dir.strip_prefix(&root).ok().and_then(Path::to_str) else {
            continue;
        };
        let text = match inside {
            "" => format!("`{command}`"),
            inside => format!("`{command}` in {inside}"),
        };
        if text.chars().count() <= MAP_CHECK_CHARS
            && !inside.chars().any(breaks_line)
            && !shown.contains(&text)
            && harmless(command, &dir, &root)
        {
            shown.push(text);
        }
        if shown.len() == MAP_CHECKS {
            break;
        }
    }
    (!shown.is_empty()).then(|| format!("Last checks run: {}", shown.join("; ")))
}

/// A character that would end a line of a note early: a control character,
/// or a Unicode line or paragraph separator. A name that holds one is left out.
fn breaks_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with what the commands below name.
    fn shop() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("shop");
        for folder in ["tests", "src", "web/src", "internal/cart", "cmd/shop"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in [
            "tests/a.py",
            "src/a.c",
            "web/src/cart.test.ts",
            "tsconfig.json",
            "Shop.sln",
            "pom.xml",
        ] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let root = root.canonicalize().unwrap();
        (dir, root)
    }

    #[test]
    fn only_a_plainly_harmless_command_is_named() {
        let (_dir, root) = shop();
        let no = [
            "TOKEN=abc pytest",
            "DB_PASS=hunter2 pytest",
            "DB_PASSWORD='x y' cargo test",
            "AWS_SECRET_ACCESS_KEY=1 make test",
            "OPENAI_KEY=abc pytest",
            "JWT=abc pytest",
            "SESSION_COOKIE=abc pytest",
            "REGION=eu pytest",
            "env REGION=eu pytest",
            "pytest --api-key k",
            "pytest --auth-token=k",
            "pytest --password hunter2",
            "pytest --basic admin:hunter2",
            "pytest --login=admin:hunter2",
            "pytest admin:hunter2",
            "mvn test -Ddb.pw=hunter2",
            "pytest --db postgres://me:pw@host/db",
            "pytest --db me@host",
            "pytest --key sk-12345678abcd",
            "pytest --run sk-12345678abcd",
            "pytest --run 0123456789abcdef0123456789abcdef",
            "pytest --id 9f8e7d6c5b4a39281706",
            "pytest $SUITE",
            "pytest `cat suite`",
            "pytest ~/suite",
            "pytest /etc/suite",
            "pytest --rootdir=/etc/suite",
            "gcc -I/usr/include a.c",
            "pytest ../suite",
            "pytest tests/../../suite",
            "PYTHONPATH=/srv/lib pytest",
            "PYTHONPATH=src:/srv/lib pytest",
            "PYTHONPATH=../lib pytest",
            "pytest tests # for anna",
            // What a reviewer found named: neither the option nor the shape of
            // the value says that it is a secret.
            "pytest -q --heroku 01234567-89ab-cdef-0123-456789abcdef",
            "pytest -q --pin 482193",
            "pytest -q --login admin hunter2",
            "pytest -q --otp 123456",
            "pytest -q --pat 7f3a9c2e41",
            "pytest -q --license ABCD-1234-EFGH-5678",
            "PYTHONPATH=hunter2 pytest -q",
            "pytest -q --stripe sk_live_4eC39HqL",
            "pytest -q --stripe sk_test_4eC39HqL",
            "pytest -q --openai sk-proj-a1B2c3",
            "pytest -q --maps AIzaSyD4x9",
            // The same shapes where a name may stand.
            "pytest -k 01234567-89ab-cdef-0123-456789abcdef",
            "cargo test 01234567-89ab-cdef-0123-456789abcdef",
            "cargo test -p x 7f3a9c2e41",
            "cargo test -p x 482193",
            "cargo test hunter2",
            "cargo test -p hunter2",
            "cargo test --pin 4821",
            "cargo test --login admin",
            "cargo test --user admin name",
            "pytest -k ABCD-1234-EFGH-5678",
            "pytest -k sk_live_abcdefgh",
            "pytest -k sk-proj-abcdefgh",
            "pytest -m AIzaSyDabcdefgh",
            "pytest -k ghp_abcdefghij",
            "cargo test --features glpat-abcdefgh",
            "cargo test --test eyJhbGciOi.eyJzdWIi.abcdefg",
            "pytest --jwt-like eyJhbGciOi.eyJzdWIi.abcdefg",
            // Base64 and hex, short, long, and with a slash.
            "pytest --basic dXNlcjpwYXNz",
            "pytest --basic aGVsbG8/d29ybGQ",
            "pytest --basic=aGVsbG8gd29ybGQ=",
            "pytest --salt deadbeef",
            "pytest --salt=cafebabe",
            "pytest tests/a.py deadbeef",
            // A user and a password, in every way they are written.
            "pytest -u admin -p hunter2",
            "pytest -uadmin -phunter2",
            "pytest --user=admin tests",
            "pytest tests admin hunter",
            "./gradlew test -Puser=admin -Ppin=4821",
            "mvn -q test -Duser=admin",
            "mvn test --settings hunter",
            "npm test -- --user admin",
            "npm test -- hunter",
            "npm run hunter",
            "make test PIN=4821",
            "make hunter",
            "dotnet test -- Db.User=admin",
            "go test ./... -args -pin 4821",
            "uv --pin 4821 run pytest",
            "timeout 600 uv --pin 4821 run pytest",
            // A variable in front that is none of the few, and those with
            // another value than they take.
            "PIN=4821 pytest -q",
            "USER=admin cargo test",
            "NODE_ENV=hunter npm test",
            "RUST_LOG=hunter cargo test",
            "CI=hunter npm test",
            "RUST_BACKTRACE=4821 cargo test",
            // Addresses, here-documents, quotes, redirections, more than one command.
            "pytest --url https://me:hunter@host.example/db",
            "npm test --registry=https://host.example/hunter",
            "pytest --dsn-like me:hunter@host.example:5432/db",
            "pytest <<< hunter",
            "pytest <<EOF",
            "pytest -k \"$(cat hunter)\"",
            "pytest --login 'admin hunter'",
            "pytest 'hunter hunter'",
            "pytest \"hunter",
            "pytest > hunter.txt",
            "pytest && echo hunter",
            "pytest | grep hunter",
            "pytest | tee hunter",
            "pytest tests/*.py",
            "pytest 'tests/a.py::test_x[hunter]'",
            // What is no check names none.
            "npm install left-pad",
            "npm run start",
            "echo tests",
            "mysql -p hunter",
            "./tests/run hunter",
            "rtk hunter pytest",
            "rtk proxy echo hunter",
            "",
        ];
        let named: Vec<&str> = no.into_iter().filter(|c| harmless(c, &root, &root)).collect();
        assert!(named.is_empty(), "{named:#?}");
        let yes = [
            "cargo test",
            "cargo test -p argus-proxy --test notes",
            "cargo test -p x name",
            "cargo test -p x cart::tests::a_total -- --nocapture --test-threads=1",
            "cargo test --workspace --all-features --no-fail-fast",
            "cargo +nightly check --all-targets",
            "cargo nextest run -p argus-proxy",
            "RUST_LOG=argus_proxy=info,warn cargo test cart_budget",
            "RUST_BACKTRACE=1 CI=true cargo test notes::tests::a_map",
            "cargo clippy --all-targets -- -D warnings | tail -5",
            "cargo build --release -j 4",
            "pytest",
            "pytest tests/a.py -q -k login",
            "PYTHONPATH=src pytest -q tests",
            "pytest -q tests/a.py::test_refund -k \"cart and total\"",
            "pytest -xvs --tb=short --maxfail=1 -n auto tests",
            "pytest -p no:cacheprovider -m 'not slow' --cov=src --cov-report=term-missing",
            "pytest -q tests/test_that_is_gone.py",
            "python -m pytest -q",
            "uv run pytest -x tests",
            "poetry run pytest -rA --durations 10",
            "timeout 600 pytest -q 2>/dev/null",
            "NODE_ENV=test npm run test:unit -- --watch=false",
            "npm test",
            "npm run lint",
            "npm run typecheck",
            "pnpm --filter web test",
            "yarn test",
            "bun test",
            "npx tsc --noEmit -p tsconfig.json",
            "npx eslint src --max-warnings=0",
            "npx vitest run web/src/cart.test.ts",
            "npx jest --ci --coverage -t \"refund total\"",
            "go test ./...",
            "go test ./internal/cart -run TestTotal -count=1 -race -v",
            "go vet ./...",
            "go build ./cmd/shop",
            "golangci-lint run ./...",
            "mvn -q test",
            "mvn -q -pl orders -am -Dtest=OrderServiceTest clean verify",
            "./mvnw clean install -DskipTests",
            "./gradlew test",
            "./gradlew :orders:test --tests com.shop.OrderServiceTest --info",
            "dotnet test",
            "dotnet test Shop.sln -c Release --no-build",
            "make test",
            "make -j4 check",
            "make -C web lint",
            "ruff check .",
            "mypy src --strict",
            "flake8 src tests",
            "pyright",
            "gcc -Wall -Wextra -O2 -c src/a.c",
            "rtk cargo test -p x",
            "rtk proxy pytest -q",
            "npx tsc --noEmit --pretty false",
            "npx eslint --ext .ts,.tsx web",
            "pnpm --dir web typecheck",
            "go test -tags integration ./...",
        ];
        let refused: Vec<&str> = yes.into_iter().filter(|c| !harmless(c, &root, &root)).collect();
        assert!(refused.is_empty(), "{refused:#?}");

        // Nor does one of them stay harmless with a value put anywhere in it,
        // bare or behind an option or a name nobody knows.
        let mut named = Vec::new();
        for command in yes {
            let words: Vec<&str> = command.split(' ').collect();
            for at in 0..=words.len() {
                let (front, back) = words.split_at(at);
                // Between two words, not inside a quoted one.
                if front.concat().matches(['"', '\'']).count() % 2 == 1 {
                    continue;
                }
                let mut put = |what: String| {
                    let command = [front, &[what.as_str()], back].concat().join(" ");
                    if harmless(&command, &root, &root) {
                        named.push(command);
                    }
                };
                for value in [
                    "hunter2",
                    "482193",
                    "7f3a9c2e41",
                    "ABCD-1234-EFGH-5678",
                    "01234567-89ab-cdef-0123-456789abcdef",
                    "sk_live_abcdefgh",
                    "admin:hunter",
                    "aGVsbG8gd29ybGQ=",
                ] {
                    put(value.to_string());
                }
                for value in ["hunter", "'hunter hunter'", "4821", "dXNlcjpwYXNz"] {
                    for option in ["--login", "-u"] {
                        put(format!("{option} {value}"));
                        put(format!("{option}={value}"));
                    }
                    put(format!("-u{value}"));
                    put(format!("LOGIN={value}"));
                }
            }
        }
        assert!(named.is_empty(), "{named:#?}");
    }

    #[test]
    fn two_tests_of_one_conversation_fall_independently() {
        let keys: Vec<String> = (0..400).map(|i| format!("conversation {i}")).collect();
        let both = keys.iter().filter(|k| coin("batch reads", k) && coin("working map", k));
        let both = both.count();
        assert!((60..=140).contains(&both), "{both} of 400, expected about 100");
        assert!(keys.iter().all(|k| coin("batch reads", k) == coin("batch reads", k)));
    }

    fn soon() -> Instant {
        Instant::now() + MAP_TIME * 600
    }

    fn symbol(name: &str, start_line: i64, end_line: i64) -> NodeRec {
        NodeRec {
            start_line,
            end_line,
            ..NodeRec::bare(name, NodeLabel::Symbol, name, name, "function")
        }
    }

    /// The work must not grow with the square of the symbols: that took 26
    /// seconds here in a debug build, and one pass takes some milliseconds.
    #[test]
    fn a_range_over_a_file_of_very_many_functions_is_read_in_one_pass() {
        let all: Vec<NodeRec> = (1..=20_000).map(|i| symbol(&format!("limit_{i}"), i, i)).collect();
        let started = Instant::now();
        let read = symbols_read(&all, &[(1, 20_000)], |_| false, soon());
        let names: Vec<&str> = read.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["limit_1", "limit_2", "limit_3"]);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        // Nor when none of them is worth a name, or all are tests.
        for change in [
            |s: &mut NodeRec| s.name.clear(),
            |s: &mut NodeRec| s.is_test = true,
            |s: &mut NodeRec| s.end_line = 40_000,
        ] {
            let mut all = all.clone();
            all.iter_mut().for_each(change);
            let started = Instant::now();
            assert!(symbols_read(&all, &[(1, 20_000)], |_| false, soon()).len() <= MAP_NAMES);
            assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        }
    }

    /// A file read over and over: the clock ends it between two ranges.
    #[test]
    fn ranges_there_is_no_time_for_are_left_out() {
        let all: Vec<NodeRec> = (1..=20_000)
            .map(|i| NodeRec {
                is_test: true,
                ..symbol(&format!("limit_{i}"), i, i)
            })
            .collect();
        let ranges = vec![(1, 20_000); 100_000];
        let started = Instant::now();
        assert_eq!(
            symbols_read(&all, &ranges, |_| false, started + MAP_TIME).len(),
            MAP_NAMES
        );
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
        assert!(symbols_read(&all, &ranges, |_| false, started).is_empty());
    }

    /// What [`symbols_read`] finds, said the long way: of the symbols a range
    /// shows, those with no smaller one of them inside.
    #[test]
    fn the_symbols_read_are_those_of_the_definition() {
        let mut seed = 7u64;
        let mut random = |below: i64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % below as u64) as i64
        };
        for case in 0..400 {
            let all: Vec<NodeRec> = (0..random(25))
                .map(|_| {
                    let (name, start) = (random(30), 1 + random(40));
                    let mut s = symbol(&format!("s{name}"), start, start + [0, 3, 12, 40][random(4) as usize]);
                    s.id = format!("{name} {start} {}", s.end_line);
                    s.is_test = name % 3 == 0;
                    s
                })
                .collect();
            let ranges: Vec<(i64, i64)> = (0..=random(3))
                .map(|_| {
                    let start = 1 + random(60);
                    (start, start + random(30))
                })
                .collect();
            let mut expected: Vec<&NodeRec> = Vec::new();
            for (start, end) in &ranges {
                let shown = |s: &NodeRec| s.end_line.min(*end) - s.start_line.max(*start) + 1;
                let mut inner: Vec<&NodeRec> = all
                    .iter()
                    .filter(|s| shown(s) > 0)
                    .filter(|s| {
                        !all.iter().filter(|o| shown(o) > 0).any(|o| {
                            o.start_line >= s.start_line
                                && o.end_line <= s.end_line
                                && (o.end_line - o.start_line) < (s.end_line - s.start_line)
                        })
                    })
                    .collect();
                inner.sort_by_key(|s| (Reverse(shown(s)), s.start_line));
                for s in inner {
                    if !expected.iter().any(|o| o.name == s.name) {
                        expected.push(s);
                    }
                }
                if expected.iter().filter(|s| !s.is_test).count() >= MAP_NAMES {
                    break;
                }
            }
            expected.sort_by_key(|s| s.is_test);
            expected.truncate(MAP_NAMES);
            let ids = |of: &[&NodeRec]| of.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
            assert_eq!(
                ids(&symbols_read(&all, &ranges, |_| false, soon())),
                ids(&expected),
                "case {case}: {ranges:?}"
            );
        }
    }

    #[test]
    fn of_nested_symbols_the_innermost_is_named_and_the_newest_range_first() {
        let all = [
            symbol("Class", 1, 100),
            symbol("one", 2, 20),
            symbol("two", 22, 40),
            symbol("three", 42, 60),
            symbol("four", 62, 80),
            symbol("five", 82, 99),
        ];
        let names = |ranges: &[(i64, i64)]| -> Vec<String> {
            symbols_read(&all, ranges, |_| false, soon())
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(names(&[(5, 10)]), ["one"]);
        assert_eq!(names(&[(21, 21)]), ["Class"], "between two methods");
        assert_eq!(names(&[(45, 90), (5, 10)]), ["four", "three", "five"]);
        assert_eq!(names(&[(45, 79), (5, 10)]), ["four", "three", "one"]);
        assert_eq!(names(&[(1, 200)]).len(), MAP_NAMES);
        assert!(names(&[(200, 300)]).is_empty());
        // A test is named when there is room for it.
        let mut all = all;
        all[3].is_test = true;
        all[4].is_test = true;
        let names = |ranges: &[(i64, i64)]| -> Vec<String> {
            symbols_read(&all, ranges, |_| false, soon())
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(names(&[(45, 99), (5, 10)]), ["five", "one", "four"]);
        assert_eq!(names(&[(62, 70)]), ["four"]);
    }
}
