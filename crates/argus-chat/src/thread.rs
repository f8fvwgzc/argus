//! A chat as this daemon knows it: its rows, its turn, what it waits for. What
//! Codex says of an open thread goes through [`State::said`], what was read of
//! one that is not open through [`State::take_over`].

use crate::access::Access;
use crate::command::{visible, Own};
use crate::items::{self, now_ms, Item, Kind, Output, Tokens, COMPACTING, STOPPED};
use crate::questions::Question;
use crate::stored::{self, Stamp};
use argus_projects::{client_of, one_line};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Characters of a title, and of the line of the last message.
pub(crate) const TITLE_MAX: usize = 120;

/// Characters of the reason that Codex's own reviewer or a hook gives.
const REASON_MAX: usize = 300;

/// The names of models by their ids.
pub(crate) type Names = HashMap<String, String>;

pub(crate) struct Chat {
    pub id: String,
    /// Held while Codex is asked to do something with it: two callers go one
    /// after the other. What only reads does not wait for it.
    pub gate: Mutex<()>,
    /// Held while its history is read, for the same reason.
    pub reading: Mutex<()>,
    pub state: Mutex<State>,
}

impl Chat {
    pub(crate) fn new(id: &str, own: Arc<Own>) -> Chat {
        Chat {
            id: id.to_string(),
            gate: Mutex::default(),
            reading: Mutex::default(),
            state: Mutex::new(State::new(own)),
        }
    }
}

/// What Codex says of a thread in its lists.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct About {
    name: String,
    /// Its first message, or what a copy is called until it has one of its own.
    pub preview: String,
    pub cwd: PathBuf,
    pub branch: String,
    pub model: String,
    pub effort: String,
    /// Unix seconds.
    pub started_at: i64,
    pub updated_at: i64,
    pub source: &'static str,
    pub archived: bool,
    /// The file Codex keeps it in.
    pub file: Option<PathBuf>,
    /// The thread it works for, when Codex started it for a part of the work.
    pub parent: Option<String>,
    /// The thread it is a copy of.
    pub copied: Option<String>,
}

impl About {
    /// Of a `Thread` of Codex.
    pub(crate) fn of(thread: &Value) -> About {
        let text = |key: &str| thread[key].as_str().unwrap_or("").to_string();
        let path = |key: &str| thread[key].as_str().map(PathBuf::from);
        let file = path("path");
        About {
            name: text("name"),
            preview: text("preview"),
            cwd: path("cwd").unwrap_or_default(),
            branch: thread["gitInfo"]["branch"].as_str().unwrap_or("").to_string(),
            model: text("model"),
            effort: text("reasoningEffort"),
            started_at: thread["createdAt"].as_i64().unwrap_or(0),
            updated_at: thread["updatedAt"].as_i64().unwrap_or(0),
            source: client_of(&text("originator"), thread["source"].as_str().unwrap_or_default()),
            // Codex moves the file and does not say it otherwise.
            archived: file
                .iter()
                .flat_map(|file| file.iter())
                .any(|part| part == "archived_sessions"),
            file,
            parent: thread["parentThreadId"].as_str().map(String::from),
            copied: thread["forkedFromId"].as_str().map(String::from),
        }
    }

    pub(crate) fn title(&self) -> String {
        let named = [&self.name, &self.preview];
        let named = named.into_iter().map(|text| one_line(text, TITLE_MAX));
        named
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or_else(|| "New chat".to_string())
    }

    /// Whether `word`, in small letters, stands in its name or in what it begins with.
    pub(crate) fn is_named(&self, word: &str) -> bool {
        let names = [&self.name, &self.preview];
        names.iter().any(|name| name.to_lowercase().contains(word))
    }

    /// Whether the title is only what its first message says.
    pub(crate) fn is_unnamed(&self) -> bool {
        self.name.is_empty() && !self.preview.is_empty()
    }
}

/// What a thread has used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub(crate) struct Usage {
    #[serde(flatten)]
    pub total: Tokens,
    /// What the model reads with each request by now.
    pub context: u64,
    /// The most it can read; 0 when Codex does not say.
    pub window: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Step {
    step: String,
    /// `pending`, `running` or `done`.
    status: &'static str,
}

/// A turn that runs.
#[derive(Debug, Clone, Default)]
pub(crate) struct Turn {
    /// Empty for the first one of an agent until Codex says it.
    pub id: String,
    /// What the thread had used when it began, as soon as that is known.
    before: Option<Tokens>,
    /// The model that answers instead of the chosen one.
    instead: Option<String>,
}

pub(crate) struct State {
    pub about: About,
    /// What is not shown in front of a command.
    pub own: Arc<Own>,
    /// The project it was started for from here.
    pub project: Option<String>,
    /// `None` until it is known.
    pub access: Option<Access>,
    /// The compaction limit of its project, when Codex goes by one.
    pub limit: Option<u64>,
    /// Another one: the rows do not go on from those before.
    pub epoch: String,
    /// Raised with each change.
    pub rev: i64,
    rows: Vec<Item>,
    /// Where the row of a key is.
    places: HashMap<String, usize>,
    /// What running commands have written.
    outputs: HashMap<String, Output>,
    /// Commands that run, by the key of their row, with Codex's name for the
    /// process: empty for one that Codex asked about first, as it says that name only
    /// in a list of its own. They can outlive their turn, as a server that was started
    /// to try something does.
    commands: HashMap<String, String>,
    /// Messages from here that the model has not read yet, by the id they were
    /// sent with, and the ids of those that were read before that was noted.
    unread: Vec<String>,
    read: Vec<String>,
    /// A hook turned a message of this turn away before it was noted here.
    refused: bool,
    /// Codex's server has the thread open, and nobody else can write to it.
    pub loaded: bool,
    /// Codex's server is about to have it open. The lock on it is that one's.
    pub opening: bool,
    /// This daemon works with it: it was opened here and not let go since.
    pub open: bool,
    /// When it was opened here last, and when Codex's server closed it last.
    pub since: Option<Instant>,
    pub closed: Option<Instant>,
    /// Its file as it was last read, and from when on it may be read again.
    read_at: Option<(Option<Stamp>, Instant)>,
    pub turn: Option<Turn>,
    /// The last turn whose end is known.
    pub over: String,
    /// An agent has answered, and the model was not asked again since. Codex keeps that for
    /// the next turn, and only as long as it has the thread open.
    pub answered: bool,
    /// Codex asks the model again now, if nobody stops it before.
    asks: bool,
    /// What the model said last is over, with all that it had done: Codex has counted it, or
    /// has cut it off for the answer. What begins now, the model was asked for again.
    ended: bool,
    /// The level that an agent was opened with, as long as it has had no other.
    pub level: Option<Access>,
    /// Another chat with the same agents works, or has worked beside this turn, on another level.
    pub mixed: bool,
    /// Somebody said yes to something for the rest of the chat. Codex goes by that as long as it
    /// has the thread open, whatever the level is by then.
    pub allowed: bool,
    /// The one that opened this agent. Codex has it down as an agent of that one, also when it
    /// works for a copy.
    pub under: Option<String>,
    /// It is an agent as older models have them.
    pub is_older: bool,
    /// Why the last turn failed.
    pub failed: String,
    pub plan: Vec<Step>,
    pub questions: Vec<Question>,
    pub usage: Option<Usage>,
    pub last: String,
    /// There are turns before those in the rows.
    pub older: bool,
    /// The last message, the end of the last turn, or the last answer of an agent.
    pub used: Instant,
    /// The last time somebody looked.
    pub seen: Instant,
}

/// What Codex says of its own reviewer, beside the items for each decision.
pub(crate) const REVIEWER: &str = "guardianWarning";

/// Whether the reviewer refused so much that Codex ends the turn. All else under that name
/// stands in the items too.
pub(crate) fn has_stopped(params: &Value) -> bool {
    let message = params["message"].as_str();
    message.is_some_and(|message| message.contains("too many approval requests"))
}

fn new_epoch() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    format!("{:x}-{}", now_ms(), COUNT.fetch_add(1, Ordering::Relaxed))
}

/// The key of a row: Codex numbers items anew in some turns.
fn key(turn: &str, item: &str) -> String {
    format!("{turn}/{item}")
}

/// Whether the row with this key is the one of `item`.
pub(crate) fn is_of(key: &str, item: &str) -> bool {
    key.split_once('/').is_some_and(|(_, of)| of == item)
}

/// What a chat says of an MCP server that it has to do without.
fn not_started(name: &str, error: &str) -> String {
    // In front of the reason Codex has the name, and types of its own in brackets.
    let why = error.split_once("` failed to start: ").map_or(error, |(_, why)| why);
    let why = why.strip_prefix("MCP startup failed: ").unwrap_or(why);
    let why = one_line(why.rsplit("] error: ").next().unwrap_or(why), 300);
    match why.trim_end_matches('.') {
        "" => format!("The MCP server {name} did not start."),
        why => format!("The MCP server {name} did not start: {why}."),
    }
}

/// "GPT-6.2 Sol · high".
fn label(model: &str, effort: &str, names: &Names) -> Option<String> {
    let name = names.get(model).map_or(model, String::as_str);
    let parts: Vec<&str> = [name, effort].into_iter().filter(|part| !part.is_empty()).collect();
    (!name.is_empty()).then(|| parts.join(" · "))
}

impl State {
    pub(crate) fn new(own: Arc<Own>) -> State {
        State {
            about: About::default(),
            own,
            project: None,
            access: None,
            limit: None,
            epoch: new_epoch(),
            rev: 0,
            rows: Vec::new(),
            places: HashMap::new(),
            outputs: HashMap::new(),
            commands: HashMap::new(),
            unread: Vec::new(),
            read: Vec::new(),
            refused: false,
            loaded: false,
            opening: false,
            open: false,
            since: None,
            closed: None,
            read_at: None,
            turn: None,
            over: String::new(),
            answered: false,
            asks: false,
            ended: false,
            level: None,
            mixed: false,
            allowed: false,
            under: None,
            is_older: false,
            failed: String::new(),
            plan: Vec::new(),
            questions: Vec::new(),
            usage: None,
            last: String::new(),
            older: false,
            used: Instant::now(),
            seen: Instant::now(),
        }
    }

    /// `elsewhere`: another Codex has the thread open.
    pub(crate) fn state(&self, elsewhere: bool) -> &'static str {
        if !self.questions.is_empty() {
            "waiting"
        } else if self.turn.is_some() {
            "running"
        } else if elsewhere && !self.loaded {
            "elsewhere"
        } else if !self.failed.is_empty() {
            "failed"
        } else {
            "idle"
        }
    }

    /// No turn runs and nothing is waited for.
    pub(crate) fn quiet(&self) -> bool {
        self.turn.is_none() && self.questions.is_empty()
    }

    /// Nor does a command of an earlier turn go on, which would end with the thread or the
    /// server.
    pub(crate) fn rests(&self) -> bool {
        self.quiet() && self.commands.is_empty()
    }

    /// An agent's answer waits for the next message, but not for ever.
    pub(crate) fn holds(&self) -> bool {
        self.answered && self.used.elapsed() < HOLD
    }

    /// The commands that run, those of one turn or all: the key of the row and
    /// Codex's name for the process.
    pub(crate) fn commands(&self, turn: Option<&str>) -> Vec<(String, String)> {
        let of = turn.map(|turn| key(turn, ""));
        let commands = self.commands.iter();
        commands
            .filter(|(key, _)| of.as_ref().is_none_or(|of| key.starts_with(of)))
            .map(|(key, process)| (key.clone(), process.clone()))
            .collect()
    }

    /// The commands that go on although no turn does, as they are shown.
    pub(crate) fn left(&self) -> impl Iterator<Item = &str> {
        let rows = self.rows.iter().filter(|_| self.turn.is_none());
        let rows = rows.filter(|row| self.commands.contains_key(&row.key));
        rows.map(|row| row.args.as_deref().unwrap_or(""))
    }

    /// The command does not run any more. When Codex says how it ended, that comes
    /// by itself, before this or after it.
    pub(crate) fn command_over(&mut self, key: &str) {
        self.commands.remove(key);
        let row = self.places.get(key).map(|place| &self.rows[*place]);
        if row.is_some_and(|row| row.running || !row.ok) {
            self.finish(key, |row| (row.ok, row.text) = (false, STOPPED.to_string()));
        }
    }

    /// The row does not go on. It keeps what was written so far.
    fn finish(&mut self, key: &str, change: impl FnOnce(&mut Item)) {
        let written = self.outputs.remove(key).map(|output| output.shown());
        self.change(key, |row| {
            row.running = false;
            row.output = written.filter(|output| !output.is_empty()).or(row.output.take());
            change(row);
        });
    }

    /// What is known here may not be all: it was not read, or its file has
    /// changed since. Of one that is open Codex says everything by itself.
    pub(crate) fn stale(&self) -> bool {
        if self.loaded || !self.quiet() {
            return false;
        }
        self.read_at.is_none_or(|(stamp, again)| {
            Instant::now() >= again && self.about.file.as_deref().and_then(stored::stamp) != stamp
        })
    }

    /// Whether the turn is one of those known here.
    pub(crate) fn knows(&self, turn: &str) -> bool {
        let of = key(turn, "");
        !turn.is_empty() && self.places.keys().any(|place| place.starts_with(&of))
    }

    /// Its file was read when it had `stamp`. Not again for `pause`.
    pub(crate) fn was_read(&mut self, stamp: Option<Stamp>, pause: Duration) {
        self.read_at = Some((stamp, Instant::now() + pause));
    }

    /// Codex's server has opened it for this daemon.
    pub(crate) fn opened(&mut self) {
        (self.loaded, self.open) = (true, true);
        self.used = Instant::now();
        self.since = Some(self.used);
        self.changed();
    }

    /// It is an agent's: Codex started it for a part of the work in the thread
    /// `above`. `started`: just now.
    pub(crate) fn works_for(&mut self, above: &str, dir: &Path, name: &str, started: bool) {
        self.about.parent.get_or_insert_with(|| above.to_string());
        if self.about.preview.is_empty() {
            (self.about.preview, self.about.cwd) = (name.to_string(), dir.to_path_buf());
        }
        // Its first turn runs before Codex says which one it is.
        if started && self.turn.is_none() && self.over.is_empty() {
            (self.turn, self.loaded) = (Some(Turn::default()), true);
        }
    }

    pub(crate) fn named(&mut self, name: &str) {
        self.about.name = name.to_string();
        self.changed();
    }

    pub(crate) fn archived(&mut self, archived: bool) {
        self.about.archived = archived;
        self.open = false;
        self.let_go();
    }

    /// The row of an item, for a question about it.
    pub(crate) fn row(&self, turn: &str, item: &str) -> Option<&Item> {
        self.places.get(&key(turn, item)).map(|place| &self.rows[*place])
    }

    /// The item of the call of a tool that Codex asks about for an MCP server. It does not name it:
    /// the newest one that runs in that turn, with the server and the arguments it does name.
    pub(crate) fn call_asked_about(&self, asked: &Value) -> Option<&str> {
        let meta = &asked["_meta"];
        if meta["codex_approval_kind"] != "mcp_tool_call" {
            return None;
        }
        let call = json!({ "type": "mcpToolCall", "server": asked["serverName"], "arguments": meta["tool_params"] });
        let call = items::row(&call, &self.about.cwd, &self.own)?;
        let is_it = |row: &&Item| {
            let of_server = row.tool.as_ref().zip(call.tool.as_ref());
            row.running && row.args == call.args && of_server.is_some_and(|(tool, server)| tool.starts_with(server))
        };
        let mut items = self
            .rows
            .iter()
            .rev()
            .filter(is_it)
            .filter_map(|row| row.key.split_once('/'));
        let turn = asked["turnId"].as_str()?;
        items.find(|(of, _)| *of == turn).map(|(_, item)| item)
    }

    /// The rows that changed after `after`.
    pub(crate) fn rows_after(&self, after: i64) -> Vec<Item> {
        let changed = self.rows.iter().filter(|row| row.rev > after);
        let shown = changed.map(|row| match self.outputs.get(&row.key) {
            Some(output) => Item {
                output: Some(output.shown()),
                ..row.clone()
            },
            None => row.clone(),
        });
        shown.collect()
    }

    /// Something other than a row changed.
    pub(crate) fn changed(&mut self) {
        self.rev += 1;
    }

    /// Add a row, or change the one with its key.
    fn put(&mut self, mut row: Item) {
        match self.places.get(&row.key) {
            Some(&place) => {
                let old = &mut self.rows[place];
                (row.seq, row.at, row.rev) = (old.seq, old.at, old.rev);
                if row != *old {
                    self.rev += 1;
                    row.rev = self.rev;
                    *old = row;
                }
            }
            None => {
                self.rev += 1;
                row.rev = self.rev;
                row.seq = self.rows.len() as i64 + 1;
                self.places.insert(row.key.clone(), self.rows.len());
                self.rows.push(row);
            }
        }
    }

    fn change(&mut self, key: &str, change: impl FnOnce(&mut Item)) -> bool {
        let Some(&place) = self.places.get(key) else {
            return false;
        };
        let mut row = self.rows[place].clone();
        change(&mut row);
        self.put(row);
        true
    }

    /// One notification of Codex about this thread.
    pub(crate) fn said(&mut self, method: &str, params: &Value, names: &Names) {
        let text = |key: &str| params[key].as_str().unwrap_or("");
        let turn = text("turnId");
        let item = &params["item"];
        if items::is_answer(item) {
            (self.answered, self.asks, self.ended) = (true, false, false);
            self.used = Instant::now();
        } else if self.turn.as_ref().is_some_and(|running| running.id == turn) {
            // A command of an earlier turn can be done now as well, and a script has several.
            match method {
                // After a summary, Codex asks the model once without what waits.
                "item/completed" if item["type"] == "contextCompaction" => {
                    (self.asks, self.ended) = (false, false);
                }
                "item/completed" => {
                    let goes_on = items::goes_on(item);
                    self.asks |= goes_on;
                    self.ended |= goes_on && items::is_said(item);
                }
                // With the same sum it is about something else.
                "thread/tokenUsage/updated" => {
                    let total = Tokens::of(&params["tokenUsage"]["total"]);
                    self.ended |= self.usage.is_none_or(|usage| usage.total != total);
                }
                "item/started" => {
                    let said = items::is_said(item);
                    let anew = (said && self.asks) || (self.ended && (said || items::goes_on(item)));
                    self.answered &= !anew;
                }
                _ => {}
            }
        }
        match method {
            "turn/started" => self.begin(params["turn"]["id"].as_str().unwrap_or("")),
            "turn/completed" => self.end(&params["turn"], names),
            "item/started" => self.item(turn, &params["item"], params["startedAtMs"].as_i64(), true),
            "item/completed" => self.item(turn, &params["item"], params["completedAtMs"].as_i64(), false),
            "item/agentMessage/delta" | "item/plan/delta" => {
                self.more(Kind::Assistant, &key(turn, text("itemId")), text("delta"));
            }
            "item/reasoning/summaryTextDelta" => {
                self.more(Kind::Reasoning, &key(turn, text("itemId")), text("delta"));
            }
            "item/reasoning/summaryPartAdded" if params["summaryIndex"].as_i64() != Some(0) => {
                self.more(Kind::Reasoning, &key(turn, text("itemId")), "\n\n");
            }
            "item/commandExecution/outputDelta" => self.output(key(turn, text("itemId")), text("delta")),
            "item/fileChange/patchUpdated" => {
                let item = json!({ "type": "fileChange", "id": params["itemId"], "changes": params["changes"] });
                self.item(turn, &item, None, true);
            }
            "thread/tokenUsage/updated" => self.count(&params["tokenUsage"]),
            "turn/plan/updated" => {
                let steps = params["plan"].as_array().into_iter().flatten();
                self.plan = steps
                    .map(|step| Step {
                        step: step["step"].as_str().unwrap_or("").to_string(),
                        status: match step["status"].as_str() {
                            Some("completed") => "done",
                            Some("inProgress" | "in_progress") => "running",
                            _ => "pending",
                        },
                    })
                    .collect();
                self.changed();
            }
            "model/rerouted" => {
                let name = |id: &str| names.get(id).map_or(id, String::as_str).to_string();
                let (from, to) = (name(text("fromModel")), name(text("toModel")));
                self.note(
                    &key(turn, "rerouted"),
                    format!("OpenAI answers with {to} here, not with {from}."),
                );
                if let Some(turn) = &mut self.turn {
                    turn.instead = Some(text("toModel").to_string());
                }
            }
            "mcpServer/startupStatus/updated" if text("status") == "failed" => {
                let name = text("name");
                // Codex starts them anew each time it opens the thread.
                self.note(&format!("mcp/{name}"), not_started(name, text("error")));
            }
            // Only when Codex's own settings say so: on the other levels the user is asked.
            "item/autoApprovalReview/completed" => {
                let said = self.review(params);
                self.note(&key(turn, &format!("review/{}", text("reviewId"))), said);
            }
            REVIEWER if has_stopped(params) => {
                let turn = self.turn.as_ref().map_or("", |turn| &turn.id).to_string();
                self.note(&key(&turn, "reviews"), text("message").trim().to_string());
            }
            "hook/completed" => self.hook(turn, &params["run"]),
            "warning" => {
                let text = text("message").trim();
                if !text.is_empty() {
                    // The same one again is no news.
                    self.note(&format!("warning/{text}"), text.to_string());
                }
            }
            "error" => {
                let error = items::error_text(&params["error"]);
                if params["willRetry"] == true {
                    let details = params["error"]["additionalDetails"].as_str().unwrap_or("");
                    let text = [error.as_str(), details].join("\n");
                    self.note(&key(turn, "retry"), text.trim().to_string());
                } else {
                    self.put(Item::new(Kind::Error, key(turn, "error"), error));
                }
            }
            "thread/name/updated" => self.named(text("threadName")),
            "thread/archived" | "thread/unarchived" => self.archived(method == "thread/archived"),
            // Of an agent that it closes by itself Codex says only the second.
            "thread/closed" => self.let_go(),
            "thread/status/changed" if params["status"]["type"] == "notLoaded" => self.let_go(),
            "serverRequest/resolved" => {
                self.questions.retain(|question| question.asked != params["requestId"]);
                self.changed();
            }
            _ => {}
        }
    }

    /// A turn runs. Codex says so twice, in its answer and by itself, and the
    /// first may come here after the turn's end.
    pub(crate) fn begin(&mut self, turn: &str) {
        let known = self.turn.as_ref().is_some_and(|running| running.id == turn);
        if turn.is_empty() || known || self.over == turn {
            return;
        }
        self.turn = Some(Turn {
            id: turn.to_string(),
            before: self.usage.map(|usage| usage.total),
            instead: None,
        });
        (self.answered, self.asks, self.ended, self.refused) = (false, false, false, false);
        self.failed.clear();
        if self.plan.iter().all(|step| step.status == "done") {
            self.plan.clear();
        }
        self.about.updated_at = now_ms() / 1000;
        self.changed();
    }

    /// Whether the model read the message with the id `sent` before Codex said that it
    /// has taken it.
    pub(crate) fn has_read(&self, sent: &str) -> bool {
        self.read.iter().any(|id| id == sent)
    }

    /// Codex has taken the user's message, sent with the id `sent`.
    pub(crate) fn sent(&mut self, sent: &str, text: &str, images: &[String]) {
        self.used = Instant::now();
        if self.about.preview.is_empty() {
            self.about.preview = text.to_string();
        }
        if self.has_read(sent) {
            return;
        }
        let mut row = Item::new(Kind::User, sent, text);
        row.images = images.to_vec();
        row.running = true;
        self.put(row);
        self.unread.push(sent.to_string());
        if self.turn.is_none() {
            // The turn it went into is over already.
            self.settle(Over::Done);
        }
    }

    fn item(&mut self, turn: &str, item: &Value, at: Option<i64>, started: bool) {
        let Some(mut row) = items::row(item, &self.about.cwd, &self.own) else {
            return;
        };
        row.key = key(turn, &row.key);
        let old = self.places.get(&row.key).map(|place| &self.rows[*place]);
        match (started, old, at) {
            (true, None, Some(at)) => row.at = at,
            // Some items have no time of their own.
            (false, Some(old), Some(at)) if row.ms == 0 && row.kind == Kind::Tool => row.ms = (at - old.at).max(0),
            _ => {}
        }
        if !row.ok && old.is_some_and(|old| old.kind == Kind::Tool && old.text == STOPPED) {
            row.text = STOPPED.to_string();
        }
        if started && item["type"] == "commandExecution" {
            let process = item["processId"].as_str().unwrap_or("");
            self.commands.insert(row.key.clone(), process.to_string());
        } else {
            self.commands.remove(&row.key);
        }
        if row.kind == Kind::User {
            self.cut_short();
            if let Some(sent) = item["clientId"].as_str() {
                self.message_read(sent, &row.key);
            }
        }
        row.running = started && row.kind != Kind::User;
        if row.kind == Kind::Note && started {
            row.text = COMPACTING.to_string();
        }
        if !started {
            let written = self.outputs.remove(&row.key).map(|output| output.shown());
            row.output = row.output.or(written.filter(|output| !output.is_empty()));
        }
        if row.kind == Kind::Assistant && !started {
            self.last = one_line(&row.text, TITLE_MAX);
        }
        self.put(row);
    }

    /// The model reads a message, so it does not go on with what it was writing. Newer
    /// versions of Codex drop that for the message, and do not say so.
    fn cut_short(&mut self) {
        let open = self.rows.iter().filter(|row| row.running);
        let open = open.filter(|row| matches!(row.kind, Kind::Assistant | Kind::Reasoning));
        for key in open.map(|row| row.key.clone()).collect::<Vec<_>>() {
            self.finish(&key, |_| {});
        }
    }

    /// The model reads the message sent with the id `sent`: its row goes on as
    /// the item with the key `key`.
    fn message_read(&mut self, sent: &str, key: &str) {
        if let Some(place) = self.places.remove(sent) {
            self.unread.retain(|id| id != sent);
            self.rows[place].key = key.to_string();
            self.places.insert(key.to_string(), place);
        } else if !self.places.contains_key(key) {
            self.read.push(sent.to_string());
            let old = self.read.len().saturating_sub(8);
            self.read.drain(..old);
        }
    }

    fn more(&mut self, kind: Kind, key: &str, delta: &str) {
        if let Some(&place) = self.places.get(key) {
            self.rev += 1;
            let row = &mut self.rows[place];
            row.text.push_str(delta);
            row.rev = self.rev;
        } else if !delta.trim().is_empty() {
            let mut row = Item::new(kind, key, delta);
            row.running = true;
            self.put(row);
        }
    }

    fn output(&mut self, key: String, delta: &str) {
        // One that is over has the whole already, and this can be a late piece of it.
        let place = self.places.get(&key).filter(|place| self.rows[**place].running);
        if let Some(&place) = place {
            self.outputs.entry(key).or_default().push(delta);
            self.rev += 1;
            self.rows[place].rev = self.rev;
        }
    }

    fn count(&mut self, usage: &Value) {
        let total = Tokens::of(&usage["total"]);
        if let Some(turn) = &mut self.turn {
            turn.before.get_or_insert(total.less(&Tokens::of(&usage["last"])));
        }
        self.usage = Some(Usage {
            total,
            context: usage["last"]["totalTokens"].as_u64().unwrap_or(0),
            window: usage["modelContextWindow"].as_u64().unwrap_or(0),
        });
        self.changed();
    }

    /// What Codex's own reviewer decided, and why it refused something.
    pub(crate) fn review(&self, params: &Value) -> String {
        const FAILED: &str = "Automatic approval review failed";
        let what = self.reviewed(&params["action"]);
        let why = params["review"]["rationale"].as_str().unwrap_or("").trim();
        match (params["review"]["status"].as_str(), why.strip_prefix(FAILED)) {
            (Some("approved"), _) => format!("Codex's own reviewer allowed {what}."),
            (Some("denied"), None) => format!("Codex's own reviewer refused {what}{}", because(why)),
            (_, failed) => {
                let why = failed.unwrap_or(why).trim_start_matches([':', ' ']);
                let error: Value = serde_json::from_str(why).unwrap_or_default();
                let why = error["error"]["message"].as_str().unwrap_or(why);
                format!("Codex's own reviewer gave no answer about {what}{}", because(why))
            }
        }
    }

    /// What Codex had its own reviewer look at.
    fn reviewed(&self, action: &Value) -> String {
        let text = |key: &str| action[key].as_str().unwrap_or("");
        let shown = |text: &str| format!("`{}`", one_line(&visible(text), TITLE_MAX));
        match text("type") {
            "command" => shown(&self.own.line(text("command"))),
            "execve" => shown(text("program")),
            "applyPatch" => "a change of files".to_string(),
            "networkAccess" => format!("the address {}", shown(text("host"))),
            "mcpToolCall" => format!("the tool {}", shown(text("toolName"))),
            _ => "what Codex wanted to do".to_string(),
        }
    }

    pub(crate) fn note(&mut self, key: &str, text: String) {
        self.put(Item::new(Kind::Note, key, text));
    }

    /// A hook of Codex's settings has run. What it refuses Codex says nowhere else.
    fn hook(&mut self, turn: &str, run: &Value) {
        let text = |key: &str| run[key].as_str().unwrap_or("");
        let (status, event) = (text("status"), text("eventName"));
        let did = match (status, event) {
            ("blocked" | "stopped", "userPromptSubmit") => "A hook did not let the message through",
            // Codex goes on with what the hook said.
            ("blocked" | "stopped", "postToolUse") => "A hook told Codex",
            ("stopped", _) => "A hook stopped Codex",
            ("blocked", "stop" | "subagentStop") => "A hook had Codex go on",
            ("blocked", _) => "A hook refused what Codex wanted to do",
            _ => return,
        };
        // The model gets no message, and nobody overlooked it.
        if event == "userPromptSubmit" || (status, event) == ("stopped", "sessionStart") {
            match self.unread.is_empty() {
                true => self.refused = true,
                false => {
                    let refused = self.unread.remove(0);
                    self.finish(&refused, |row| row.ok = false);
                }
            }
        }
        // The reason first. What it gave the model to know beside that can be long.
        let mut said: Vec<&Value> = run["entries"].as_array().into_iter().flatten().collect();
        said.sort_by_key(|entry| entry["kind"] == "context");
        let said: Vec<&str> = said.iter().filter_map(|entry| entry["text"].as_str()).collect();
        let note = format!("{did}{}", because(&said.join(" ")));
        // Its time has only seconds: two runs of a hook can share it.
        let run = format!("hook/{}/{}/{}", text("id"), run["startedAt"], self.rows.len());
        self.note(&key(turn, &run), note);
    }

    fn end(&mut self, turn: &Value, names: &Names) {
        let id = turn["id"].as_str().unwrap_or("");
        // Stopped at once, the first turn of an agent has an end without a beginning.
        let other = self.turn.as_ref().is_some_and(|now| !now.id.is_empty() && now.id != id);
        if id.is_empty() || other || self.over == id {
            return;
        }
        self.begin(id);
        let ran = self.turn.take().unwrap_or_default();
        let over = match turn["status"].as_str() {
            Some("interrupted") => Over::Stopped,
            Some("completed") => Over::Done,
            _ => Over::Broken,
        };
        self.answered &= over == Over::Stopped || !self.asks;
        self.settle(over);
        self.failed = match turn["status"].as_str() {
            Some("failed") => items::error_text(&turn["error"]),
            _ => String::new(),
        };
        if !self.failed.is_empty() {
            let error = Item::new(Kind::Error, key(id, "error"), self.failed.clone());
            self.put(error);
        }
        let used = self.usage.zip(ran.before);
        let model = ran.instead.as_deref().unwrap_or(&self.about.model);
        let run = Ran {
            label: label(model, &self.about.effort, names),
            tokens: used.map(|(usage, before)| usage.total.less(&before)),
        };
        self.put(run_row(turn, &run));
        self.over = id.to_string();
        if let Some(at) = turn["completedAt"].as_i64() {
            self.about.updated_at = at;
        }
        self.used = Instant::now();
    }

    /// A turn is over: end what its rows say is still open, but for commands,
    /// which go on.
    fn settle(&mut self, over: Over) {
        // Nobody said yes to these, so they never began.
        let asked = std::mem::take(&mut self.questions);
        let never_began = |key: &str| asked.iter().any(|question| is_of(key, &question.item));
        self.commands
            .retain(|key, process| !process.is_empty() || !never_began(key));
        for step in self.plan.iter_mut().filter(|step| step.status == "running") {
            step.status = "pending";
        }
        let unread = std::mem::take(&mut self.unread);
        let open = self.rows.iter().map(|row| (row.running, &row.key));
        let open = open.filter(|(running, key)| *running && !self.commands.contains_key(*key));
        for key in open.map(|(_, key)| key.clone()).collect::<Vec<_>>() {
            self.finish(&key, |row| match row.kind {
                Kind::Assistant | Kind::Reasoning => {}
                Kind::Note => row.text = "The conversation was not summarized.".to_string(),
                Kind::Tool if over == Over::Stopped => (row.ok, row.text) = (false, STOPPED.to_string()),
                Kind::Tool if never_began(&row.key) => {
                    (row.ok, row.output) = (false, Some("Not done: nobody said yes.".to_string()));
                }
                // It goes on without the turn, as a slow tool of an MCP server does when a message
                // comes meanwhile. What comes of it Codex says later, but not when a script has
                // given it up.
                Kind::Tool if over == Over::Done => {
                    let so_far = || "It had not answered when the turn was over.".to_string();
                    if !row.files.is_empty() {
                        // An edit has its lines from the start, before anybody said yes.
                        (row.ok, row.output) = (false, None);
                    }
                    row.output.get_or_insert_with(so_far);
                }
                _ => row.ok = false,
            });
        }
        if let Some(last) = unread.last().filter(|_| !self.refused) {
            let text = "Codex did not read the last message: the turn ended first. Send it again.";
            self.note(&format!("{last}/unread"), text.to_string());
        }
        self.changed();
    }

    /// Codex's server is gone, and with it what went on here: the turn, or what the
    /// agents of the last one still did.
    pub(crate) fn fail(&mut self, why: &str) {
        if let Some(ran) = self.turn.take().filter(|ran| !ran.id.is_empty()) {
            self.over = ran.id;
        }
        self.settle(Over::Broken);
        self.failed = why.to_string();
        self.put(Item::new(Kind::Error, key(&self.over, "error"), why));
        self.let_go();
    }

    /// Codex's server does not have it open any more, so nothing more is heard of
    /// its commands, nor of a turn, and what waited for the next one is gone. The rows stay.
    pub(crate) fn let_go(&mut self) {
        for (key, _) in self.commands(None) {
            self.command_over(&key);
        }
        if self.turn.take().is_some() {
            self.settle(Over::Stopped);
        }
        (self.loaded, self.level, self.under, self.allowed) = (false, None, None, false);
        self.closed = Some(Instant::now());
        if std::mem::take(&mut self.answered) {
            self.note(&key(&self.over, "lost"), LOST.to_string());
        }
        self.questions.clear();
        self.read_at = None;
        self.changed();
    }

    /// Take over the turns that Codex has stored, oldest first. What is known
    /// here of a turn stays: Codex stores less of it.
    pub(crate) fn take_over(&mut self, turns: Vec<(String, Vec<Item>)>, older: bool) {
        let known = turns.iter().position(|(id, _)| *id == self.over);
        let mut notes = Vec::new();
        let from = match known {
            Some(at) if self.places.contains_key(&key(&self.over, RUN)) => at + 1,
            Some(at) => at,
            None => {
                if !self.rows.is_empty() {
                    self.epoch = new_epoch();
                }
                let rows = std::mem::take(&mut self.rows);
                if self.over.is_empty() {
                    // Of a copy Codex says some things before its turns are read. The
                    // rows of a turn are stored too, maybe with other ids.
                    notes = rows;
                    notes.retain(|row| row.kind == Kind::Note);
                }
                self.places.clear();
                self.older = older;
                0
            }
        };
        for (id, rows) in turns.into_iter().skip(from) {
            if self.over != id {
                self.failed.clear();
            }
            for row in rows {
                match row.kind {
                    Kind::Assistant => self.last = one_line(&row.text, TITLE_MAX),
                    Kind::Error => self.failed = row.text.clone(),
                    _ => {}
                }
                self.put(row);
            }
            self.over = id;
        }
        notes.into_iter().for_each(|note| self.put(note));
    }
}

/// How a turn ended: by itself, because somebody stopped it, or because something broke.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    Done,
    Stopped,
    Broken,
}

/// The rest of a sentence, with the reason that somebody else gives.
fn because(why: &str) -> String {
    match one_line(&visible(why), REASON_MAX) {
        why if why.is_empty() => ".".to_string(),
        why => format!(": {why}"),
    }
}

/// How long a chat stays open only because an agent's answer waits.
const HOLD: Duration = Duration::from_secs(3600);

const LOST: &str = "An agent answered too late for the last turn, and the chat was closed before Codex read that. Ask \
                    for it again.";

/// The name of the row at the end of a turn, in its key.
const RUN: &str = "run";

/// What did a turn, and what it took.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ran {
    pub label: Option<String>,
    pub tokens: Option<Tokens>,
}

impl Ran {
    pub(crate) fn new(model: &str, effort: &str, tokens: Option<Tokens>, names: &Names) -> Ran {
        Ran {
            label: label(model, effort, names),
            tokens,
        }
    }
}

/// The row at the end of a turn.
fn run_row(turn: &Value, ran: &Ran) -> Item {
    let text = if turn["status"] == "interrupted" { STOPPED } else { "" };
    let mut row = Item::new(Kind::Run, key(turn["id"].as_str().unwrap_or(""), RUN), text);
    if let Some(at) = turn["completedAt"].as_i64() {
        row.at = at * 1000;
    }
    row.provider = Some("Codex".to_string());
    row.label = ran.label.clone();
    row.ms = turn["durationMs"].as_i64().unwrap_or(0);
    row.ok = turn["status"] == "completed";
    // Codex does not count what a compaction takes. That is not nothing.
    row.tokens = ran.tokens.filter(|tokens| *tokens != Tokens::default());
    row
}

/// The rows of a turn that Codex has stored. `open`: it may still run elsewhere.
pub(crate) fn stored(turn: &Value, dir: &Path, own: &Own, ran: &Ran, open: bool) -> (String, Vec<Item>) {
    let id = turn["id"].as_str().unwrap_or("").to_string();
    let at = turn["startedAt"].as_i64().map(|at| at * 1000);
    let mut rows = Vec::new();
    for item in turn["items"].as_array().into_iter().flatten() {
        let Some(mut row) = items::row(item, dir, own) else {
            continue;
        };
        row.key = key(&id, &row.key);
        row.at = at.unwrap_or(row.at);
        // A command that was ended has no exit code of its own.
        let ended = row.running || item["exitCode"].as_i64().is_some_and(|code| code < 0);
        if ended && row.kind == Kind::Tool && turn["status"] == "interrupted" {
            row.text = STOPPED.to_string();
        }
        row.ok &= !row.running;
        row.running = false;
        rows.push(row);
    }
    if turn["status"] == "failed" {
        let mut row = Item::new(Kind::Error, key(&id, "error"), items::error_text(&turn["error"]));
        row.at = at.unwrap_or(row.at);
        rows.push(row);
    }
    if !open {
        rows.push(run_row(turn, ran));
    }
    (id, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::COMPACTED;

    fn names() -> Names {
        Names::from([("gpt-6.2-sol".to_string(), "GPT-6.2 Sol".to_string())])
    }

    fn chat() -> State {
        let mut state = State::new(Arc::default());
        let thread = json!({ "id": "t", "cwd": "/w", "model": "gpt-6.2-sol", "reasoningEffort": "high" });
        state.about = About::of(&thread);
        state.loaded = true;
        state
    }

    fn say(state: &mut State, method: &str, params: Value) {
        state.said(method, &params, &names());
    }

    fn item(state: &mut State, method: &str, item: Value) {
        let params = json!({ "turnId": "T1", "item": item, "startedAtMs": 1_000, "completedAtMs": 1_250 });
        say(state, method, params);
    }

    fn done(state: &mut State, turn: &str, status: &str, error: Value) {
        let turn = json!({ "id": turn, "status": status, "error": error, "completedAt": 9, "durationMs": 476 });
        say(state, "turn/completed", json!({ "turn": turn }));
    }

    fn used(state: &mut State, input: u64, last: u64) {
        let count = |n: u64| json!({ "inputTokens": n, "cachedInputTokens": n / 2, "outputTokens": 10, "reasoningOutputTokens": 4, "totalTokens": n + 10 });
        let usage = json!({ "total": count(input), "last": count(last), "modelContextWindow": 258_400 });
        say(state, "thread/tokenUsage/updated", json!({ "tokenUsage": usage }));
    }

    /// Kind, text or tool, whether it goes on, whether it went well.
    fn rows(state: &State) -> Vec<(Kind, String, bool, bool)> {
        let rows = state.rows_after(0).into_iter();
        rows.map(|row| (row.kind, row.tool.unwrap_or(row.text), row.running, row.ok))
            .collect()
    }

    #[test]
    fn a_turn_from_its_message_to_its_end() {
        let mut state = chat();
        assert_eq!(state.state(false), "idle");
        state.begin("T1");
        state.sent("c-1", "fix it", &[]);
        assert_eq!(state.state(false), "running");
        assert_eq!(
            rows(&state),
            [(Kind::User, "fix it".into(), true, true)],
            "not read yet"
        );
        say(&mut state, "turn/started", json!({ "turn": { "id": "T1" } }));
        let said = json!({ "type": "userMessage", "id": "u", "clientId": "c-1", "content": [{ "type": "text", "text": "fix it" }] });
        item(&mut state, "item/started", said.clone());
        item(&mut state, "item/completed", said);
        let run = json!({ "type": "commandExecution", "id": "x", "command": "/bin/zsh -lc 'pytest'", "status": "inProgress" });
        item(&mut state, "item/started", run.clone());
        let rev = state.rev;
        for delta in ["one\n", "two\n"] {
            say(
                &mut state,
                "item/commandExecution/outputDelta",
                json!({ "turnId": "T1", "itemId": "x", "delta": delta }),
            );
        }
        let changed = state.rows_after(rev);
        assert_eq!(changed.len(), 1, "only what changed");
        assert_eq!(changed[0].output.as_deref(), Some("one\ntwo"));
        assert!(changed[0].running && changed[0].rev == state.rev);
        let mut over = run;
        over["status"] = json!("completed");
        over["aggregatedOutput"] = json!("one\ntwo\nthree\n");
        item(&mut state, "item/completed", over);
        // Codex can send the last of it again, after the whole.
        let late = json!({ "turnId": "T1", "itemId": "x", "delta": "three\n" });
        say(&mut state, "item/commandExecution/outputDelta", late);
        let all = state.rows_after(rev);
        assert_eq!(all[0].output.as_deref(), Some("one\ntwo\nthree"));
        used(&mut state, 1_000, 1_000);
        for delta in ["Do", "ne."] {
            say(
                &mut state,
                "item/agentMessage/delta",
                json!({ "turnId": "T1", "itemId": "m", "delta": delta }),
            );
        }
        assert_eq!(rows(&state)[2], (Kind::Assistant, "Done.".into(), true, true));
        item(
            &mut state,
            "item/completed",
            json!({ "type": "agentMessage", "id": "m", "text": "Done.\nAll." }),
        );
        used(&mut state, 2_500, 1_500);
        done(&mut state, "T1", "completed", Value::Null);
        assert_eq!(
            rows(&state),
            [
                (Kind::User, "fix it".into(), false, true),
                (Kind::Tool, "shell".into(), false, true),
                (Kind::Assistant, "Done.\nAll.".into(), false, true),
                (Kind::Run, String::new(), false, true),
            ]
        );
        assert_eq!((state.state(false), state.last.as_str()), ("idle", "Done. All."));
        let all = state.rows_after(0);
        assert_eq!(all[1].output.as_deref(), Some("one\ntwo\nthree"));
        assert_eq!((all[1].at, all[1].ms), (1_000, 250));
        let run = &all[3];
        assert_eq!(
            (run.provider.as_deref(), run.label.as_deref()),
            (Some("Codex"), Some("GPT-6.2 Sol · high"))
        );
        let tokens = Tokens {
            input: 2_500,
            cached: 1_250,
            output: 10,
            reasoning: 4,
        };
        assert_eq!((run.tokens, run.ms), (Some(tokens), 476));
        let seqs: Vec<i64> = all.iter().map(|row| row.seq).collect();
        assert_eq!(seqs, [1, 2, 3, 4]);
        assert!(state.rows_after(state.rev).is_empty());
        // The next turn has its own tokens, not all of the thread's.
        state.begin("T2");
        used(&mut state, 3_000, 500);
        done(&mut state, "T2", "completed", Value::Null);
        assert_eq!(state.rows_after(0)[4].tokens.unwrap().input, 500);
        let usage = serde_json::to_value(state.usage).unwrap();
        assert_eq!(
            usage,
            json!({ "input": 3_000, "cached": 1_500, "output": 10, "reasoning": 4, "context": 510, "window": 258_400 })
        );
    }

    #[test]
    fn answers_that_come_late_change_nothing() {
        let mut state = chat();
        let said = json!({ "type": "userMessage", "id": "u", "clientId": "c-1", "content": [{ "type": "text", "text": "hi" }] });
        say(&mut state, "turn/started", json!({ "turn": { "id": "T1" } }));
        item(&mut state, "item/completed", said);
        done(&mut state, "T1", "completed", Value::Null);
        // Codex's answer to the sending comes only now.
        state.begin("T1");
        assert_eq!(state.state(false), "idle");
        let rev = state.rev;
        done(&mut state, "T1", "completed", Value::Null);
        assert_eq!((state.rev, rows(&state).len()), (rev, 2));
        let mut state = chat();
        let said = json!({ "type": "userMessage", "id": "u", "clientId": "c-1", "content": [{ "type": "text", "text": "hi" }] });
        say(&mut state, "turn/started", json!({ "turn": { "id": "T1" } }));
        item(&mut state, "item/started", said);
        state.sent("c-1", "hi", &[]);
        assert_eq!(
            rows(&state),
            [(Kind::User, "hi".into(), false, true)],
            "one row, not two"
        );
        done(&mut state, "T1", "completed", Value::Null);
        state.sent("c-1", "hi", &[]);
        assert_eq!(rows(&state).len(), 2, "also after the end");
        // One that went into a turn that was over before the model read it.
        state.sent("c-2", "more", &[]);
        assert_eq!(rows(&state)[2], (Kind::User, "more".into(), false, false));
        assert!(rows(&state)[3].1.contains("Send it again"));
        // A turn that is not the one that runs ends nothing.
        state.begin("T3");
        done(&mut state, "T2", "completed", Value::Null);
        assert_eq!(state.state(false), "running");
    }

    #[test]
    fn an_agent_is_at_work_before_its_turn_has_a_name() {
        let mut agent = State::new(Arc::default());
        agent.works_for("T", Path::new("/w"), "helper", true);
        assert_eq!(
            (agent.state(false), agent.about.title().as_str()),
            ("running", "helper")
        );
        agent.begin("A1");
        done(&mut agent, "A1", "completed", Value::Null);
        assert_eq!(agent.state(false), "idle");
        // Another agent writes to it later.
        agent.works_for("B", Path::new("/w"), "helper", false);
        assert_eq!((agent.state(false), agent.about.parent.as_deref()), ("idle", Some("T")));
        // It can be done before Codex says whose it is.
        let mut fast = State::new(Arc::default());
        fast.begin("A1");
        done(&mut fast, "A1", "completed", Value::Null);
        fast.works_for("T", Path::new("/w"), "helper", true);
        assert_eq!(fast.state(false), "idle");
        // Of a turn that was stopped at once Codex may tell only the end, and of none
        // when it closes the agent first.
        for (method, params) in [
            (
                "turn/completed",
                json!({ "turn": { "id": "A1", "status": "interrupted" } }),
            ),
            ("thread/status/changed", json!({ "status": { "type": "notLoaded" } })),
        ] {
            let mut agent = State::new(Arc::default());
            agent.works_for("T", Path::new("/w"), "helper", true);
            say(
                &mut agent,
                "thread/status/changed",
                json!({ "status": { "type": "idle" } }),
            );
            assert_eq!(agent.state(false), "running");
            say(&mut agent, method, params);
            assert_eq!(agent.state(false), "idle", "{method}");
        }
    }

    #[test]
    fn a_message_ends_the_answer_that_codex_drops_for_it() {
        let mut state = chat();
        state.begin("T1");
        let run = json!({ "type": "commandExecution", "id": "x", "command": "npm run dev", "status": "inProgress" });
        item(&mut state, "item/started", run);
        let thought = json!({ "turnId": "T1", "itemId": "r", "summaryIndex": 0, "delta": "Let me see" });
        say(&mut state, "item/reasoning/summaryTextDelta", thought);
        let words = json!({ "turnId": "T1", "itemId": "m", "delta": "I will" });
        say(&mut state, "item/agentMessage/delta", words);
        state.sent("c-2", "in English", &[]);
        let said = json!({ "type": "userMessage", "id": "u", "clientId": "c-2", "content": [{ "type": "text", "text": "in English" }] });
        item(&mut state, "item/started", said);
        assert_eq!(
            rows(&state),
            [
                (Kind::Tool, "shell".into(), true, true),
                (Kind::Reasoning, "Let me see".into(), false, true),
                (Kind::Assistant, "I will".into(), false, true),
                (Kind::User, "in English".into(), false, true),
            ]
        );
        assert_eq!(state.state(false), "running");
    }

    #[test]
    fn a_stop_ends_what_was_open() {
        let mut state = chat();
        state.begin("T1");
        item(
            &mut state,
            "item/started",
            json!({ "type": "commandExecution", "id": "x", "command": "sleep 9", "status": "inProgress" }),
        );
        say(
            &mut state,
            "item/commandExecution/outputDelta",
            json!({ "turnId": "T1", "itemId": "x", "delta": "half" }),
        );
        say(
            &mut state,
            "item/agentMessage/delta",
            json!({ "turnId": "T1", "itemId": "m", "delta": "I am" }),
        );
        let plan = json!([{ "step": "Look", "status": "completed" }, { "step": "Fix", "status": "inProgress" }]);
        say(&mut state, "turn/plan/updated", json!({ "turnId": "T1", "plan": plan }));
        state.sent("c-2", "and be polite", &[]);
        // Nobody has said yes to the command, so it does not go on.
        state.questions.push(Question {
            item: "x".to_string(),
            ..Question::default()
        });
        assert_eq!(state.state(false), "waiting");
        done(&mut state, "T1", "interrupted", Value::Null);
        assert_eq!((state.state(false), state.questions.len()), ("idle", 0));
        let texts: Vec<String> = rows(&state).into_iter().map(|row| row.1).collect();
        assert!(texts[3].contains("did not read the last message"), "{texts:?}");
        let all = state.rows_after(0);
        assert_eq!(
            (all[0].ok, all[0].running, all[0].output.as_deref()),
            (false, false, Some("half"))
        );
        assert_eq!((all[1].ok, all[1].running), (true, false), "words are words");
        assert_eq!((all[2].ok, all[2].running), (false, false));
        assert!(!all[4].ok && all[4].kind == Kind::Run);
        assert_eq!([&*all[0].text, &all[4].text], [STOPPED, STOPPED]);
        let plan = serde_json::to_value(&state.plan).unwrap();
        assert_eq!(
            plan,
            json!([{ "step": "Look", "status": "done" }, { "step": "Fix", "status": "pending" }])
        );
    }

    #[test]
    fn what_waits_for_a_yes_when_its_turn_ends_was_not_done() {
        // A script can go on without the edit that it asked for.
        let lines = json!([{ "path": "/p/a.py", "kind": { "type": "add" }, "diff": "one\ntwo\n" }]);
        for (is_asked, changes) in [
            (true, json!([])),
            (false, json!([])),
            (true, lines.clone()),
            (false, lines),
        ] {
            let is_edit = changes != json!([]);
            let edit = json!({ "type": "fileChange", "id": "x", "changes": changes, "status": "inProgress" });
            let mut state = chat();
            state.begin("T1");
            item(&mut state, "item/started", edit);
            state.questions.extend(is_asked.then(|| Question {
                item: "x".to_string(),
                ..Question::default()
            }));
            done(&mut state, "T1", "completed", Value::Null);
            let row = &state.rows_after(0)[0];
            assert_eq!((row.kind, row.running), (Kind::Tool, false));
            assert_eq!(row.ok, !is_asked && !is_edit);
            let said = match is_asked {
                true => "Not done: nobody said yes.",
                false => "It had not answered when the turn was over.",
            };
            assert_eq!(row.output.as_deref(), Some(said));
        }
    }

    #[test]
    fn what_a_hook_did_is_said_with_its_reason() {
        let said = |event: &str, status: &str| {
            let mut state = chat();
            state.begin("T1");
            state.sent("c-1", "fix it", &[]);
            let entries = json!([{ "kind": "context", "text": "more" }, { "kind": "feedback", "text": "Lint it." }]);
            let run = json!({ "id": "h", "eventName": event, "status": status, "entries": entries });
            say(&mut state, "hook/completed", json!({ "turnId": "T1", "run": run }));
            done(&mut state, "T1", "completed", Value::Null);
            let rows = state.rows_after(0);
            let notes = rows.iter().filter(|row| row.kind == Kind::Note);
            notes.map(|row| row.text.clone()).collect::<Vec<_>>()
        };
        let unread = "Codex did not read the last message: the turn ended first. Send it again.";
        for status in ["blocked", "stopped"] {
            assert_eq!(
                said("postToolUse", status),
                ["A hook told Codex: Lint it. more", unread]
            );
        }
        assert_eq!(said("stop", "stopped"), ["A hook stopped Codex: Lint it. more", unread]);
        assert_eq!(said("sessionStart", "stopped"), ["A hook stopped Codex: Lint it. more"]);
        assert_eq!(said("preToolUse", "completed"), [unread]);
    }

    #[test]
    fn each_message_that_a_hook_refuses_has_a_note() {
        let mut state = chat();
        state.begin("T1");
        for sent in ["c-1", "c-2"] {
            state.sent(sent, "fix it", &[]);
            let run = json!({ "id": "h", "eventName": "userPromptSubmit", "status": "blocked", "startedAt": 7 });
            say(&mut state, "hook/completed", json!({ "turnId": "T1", "run": run }));
        }
        done(&mut state, "T1", "completed", Value::Null);
        let shown: Vec<_> = rows(&state).into_iter().map(|row| (row.0, row.3)).collect();
        assert_eq!(
            shown,
            [
                (Kind::User, false),
                (Kind::Note, true),
                (Kind::User, false),
                (Kind::Note, true),
                (Kind::Run, true)
            ]
        );
    }

    #[test]
    fn a_message_that_a_hook_refused_was_not_overlooked() {
        let refuse = |state: &mut State| {
            let entries = json!([{ "kind": "feedback", "text": "Not this word.\n" }]);
            let run = json!({ "id": "h", "eventName": "userPromptSubmit", "status": "blocked", "entries": entries });
            say(state, "hook/completed", json!({ "turnId": "T1", "run": run }));
            done(state, "T1", "completed", Value::Null);
        };
        let said = "A hook did not let the message through: Not this word.";
        // Codex can have said that before its answer to the message is read here.
        for is_known in [true, false] {
            let mut state = chat();
            state.begin("T1");
            if is_known {
                state.sent("c-1", "fix it", &[]);
                refuse(&mut state);
            } else {
                refuse(&mut state);
                state.sent("c-1", "fix it", &[]);
            }
            let rows = rows(&state);
            let of = |kind: Kind| {
                rows.iter()
                    .filter(move |row| row.0 == kind)
                    .cloned()
                    .collect::<Vec<_>>()
            };
            assert_eq!(of(Kind::User), [(Kind::User, "fix it".into(), false, false)]);
            assert_eq!(of(Kind::Note), [(Kind::Note, said.into(), false, true)]);
            // The next one is another matter.
            state.begin("T2");
            state.sent("c-2", "and this", &[]);
            done(&mut state, "T2", "completed", Value::Null);
            assert!(state.rows_after(0).iter().any(|row| row.text.contains("did not read")));
        }
    }

    #[test]
    fn a_command_goes_on_when_its_turn_is_over() {
        let command = |status: &str, code: Value| {
            json!({ "type": "commandExecution", "id": "x", "processId": "7", "command": "npm run dev",
                    "status": status, "exitCode": code })
        };
        let left = |status: &str| {
            let mut state = chat();
            state.begin("T1");
            item(&mut state, "item/started", command("inProgress", Value::Null));
            done(&mut state, "T1", status, Value::Null);
            assert_eq!(rows(&state)[0], (Kind::Tool, "shell".into(), true, true), "it runs");
            assert_eq!(
                (state.state(false), state.quiet(), state.rests()),
                ("idle", true, false)
            );
            assert_eq!(state.commands(Some("T1")), [("T1/x".to_string(), "7".to_string())]);
            assert_eq!(state.commands(Some("T")), []);
            state
        };
        // Codex does not name the process of one that had to ask first.
        let mut state = chat();
        state.begin("T1");
        let mut asked = command("inProgress", Value::Null);
        asked["processId"].take();
        item(&mut state, "item/started", asked);
        done(&mut state, "T1", "completed", Value::Null);
        assert_eq!(rows(&state)[0], (Kind::Tool, "shell".into(), true, true), "it runs");
        assert_eq!(state.commands(None), [("T1/x".to_string(), String::new())]);
        let shown = |state: &State| {
            assert!(state.rests());
            let row = state.rows_after(0).swap_remove(0);
            (row.text, row.running, row.ok)
        };
        let stopped = (STOPPED.to_string(), false, false);
        // By itself, long after.
        let mut state = left("completed");
        item(&mut state, "item/completed", command("completed", json!(0)));
        assert_eq!(shown(&state), (String::new(), false, true));
        state.command_over("T1/x");
        assert_eq!(shown(&state), (String::new(), false, true), "it had ended well");
        // Ended from here: Codex says so before its answer, or after it.
        for says_first in [true, false] {
            let mut state = left("interrupted");
            if says_first {
                item(&mut state, "item/completed", command("failed", json!(-1)));
            }
            state.command_over("T1/x");
            assert_eq!(shown(&state), stopped);
            item(&mut state, "item/completed", command("failed", json!(-1)));
            assert_eq!(shown(&state), stopped);
        }
        // With the thread, or with Codex's server.
        let mut state = left("completed");
        say(&mut state, "thread/closed", json!({}));
        assert_eq!(shown(&state), stopped);
    }

    #[test]
    fn an_answer_of_an_agent_waits_until_the_model_is_asked_again() {
        let both = |state: &mut State, value: &Value| {
            item(state, "item/started", value.clone());
            item(state, "item/completed", value.clone());
        };
        let answer = json!({ "type": "subAgentActivity", "id": "s", "kind": "completed", "agentThreadId": "a" });
        let run = |status: &str| json!({ "type": "commandExecution", "id": "x", "command": "ls", "status": status });
        let words = |phase: &str| json!({ "type": "agentMessage", "id": phase, "text": "Yes.", "phase": phase });
        let thought = json!({ "type": "reasoning", "id": "r" });
        let running = |steps: &[&Value]| {
            let mut state = chat();
            state.begin("T1");
            steps.iter().for_each(|step| both(&mut state, step));
            state
        };
        let commentary = words("commentary");
        for next in [&run("completed"), &commentary, &thought] {
            let mut state = running(&[&answer, next]);
            assert!(state.answered, "a stop can come now: {next}");
            // Another command can be the next one of a script. But what the model says is cut
            // off, to ask it again with the answer.
            item(&mut state, "item/started", run("inProgress"));
            assert_eq!(state.answered, next["type"] == "commandExecution", "{next}");
            item(&mut state, "item/started", thought.clone());
            assert!(!state.answered);
        }
        let mut state = running(&[&answer, &words("final_answer")]);
        item(&mut state, "item/started", run("inProgress"));
        assert!(state.answered, "last words are not cut off");
        // It can go on with a command at once, without a word or a thought.
        let used = |sum: i64| {
            let sum = json!({ "inputTokens": sum, "outputTokens": 0, "totalTokens": sum });
            json!({ "turnId": "T1", "tokenUsage": { "total": sum, "last": sum } })
        };
        let begins = |sum: i64, next: &Value| {
            let mut state = running(&[]);
            say(&mut state, "thread/tokenUsage/updated", used(7));
            both(&mut state, &answer);
            say(&mut state, "thread/tokenUsage/updated", used(sum));
            assert!(state.answered, "a stop can come now");
            item(&mut state, "item/started", next.clone());
            state
        };
        assert!(!begins(9, &run("inProgress")).answered);
        assert!(begins(7, &run("inProgress")).answered, "nothing was counted anew");
        // With a summary in between, the model is asked once without the answer.
        let summary = json!({ "type": "contextCompaction", "id": "c" });
        for next in [&run("inProgress"), &thought] {
            let mut state = running(&[&answer, &run("completed")]);
            say(&mut state, "thread/tokenUsage/updated", used(9));
            both(&mut state, &summary);
            item(&mut state, "item/started", next.clone());
            assert!(state.answered, "{next}");
            say(&mut state, "thread/tokenUsage/updated", used(11));
            item(&mut state, "item/started", next.clone());
            assert!(!state.answered);
        }
        let over = |steps: &[&Value], status: &str| {
            let mut state = running(steps);
            done(&mut state, "T1", status, Value::Null);
            both(&mut state, &run("completed"));
            assert!(state.rests());
            state
        };
        assert!(!over(&[&answer, &run("completed")], "completed").answered);
        // "No, and stop": the command is over, and nobody asks the model.
        assert!(over(&[&answer, &run("declined")], "interrupted").answered);
        // Codex reads no more after the last words, and nobody but the thread waits for that.
        let mut state = over(&[&commentary, &answer, &words("final_answer")], "completed");
        assert!(state.answered && state.holds());
        if let Some(before) = Instant::now().checked_sub(HOLD) {
            state.used = before;
            assert!(!state.holds());
            item(&mut state, "item/completed", answer.clone());
            assert!(state.holds(), "it worked longer than that");
        }
        state.begin("T2");
        assert!(!state.answered);
    }

    #[test]
    fn what_was_stopped_did_not_fail() {
        let run = |id: &str, code: Value| json!({ "type": "commandExecution", "id": id, "command": id, "status": "failed", "exitCode": code });
        let items = json!([run("test", json!(1)), run("sleep", json!(-1)), run("none", Value::Null)]);
        let texts = |status: &str| {
            let (_, rows) = read(&[turn("T1", status, items.clone())]).swap_remove(0);
            rows.into_iter().map(|row| (row.text, row.ok)).collect::<Vec<_>>()
        };
        let row = |text: &str, ok: bool| (text.to_string(), ok);
        assert_eq!(
            texts("interrupted"),
            [row("", false), row(STOPPED, false), row("", false), row(STOPPED, false)]
        );
        assert_eq!(texts("completed")[1..], [row("", false), row("", false), row("", true)]);
    }

    #[test]
    fn an_mcp_server_that_did_not_start_is_named_once() {
        let mut state = chat();
        let starts = |state: &mut State, name: &str, status: &str, error: Value| {
            let params = json!({ "name": name, "status": status, "error": error });
            say(state, "mcpServer/startupStatus/updated", params);
        };
        let missing =
            "MCP client for `demo` failed to start: MCP startup failed: No such file or directory (os error 2)";
        for _ in 0..2 {
            starts(&mut state, "local_graph", "ready", Value::Null);
            starts(&mut state, "demo", "starting", Value::Null);
            starts(&mut state, "demo", "failed", json!(missing));
        }
        let slow = "MCP client for `slow` timed out after 30 seconds. Add or adjust `startup_timeout_sec` in your config.toml:\n[mcp_servers.slow]";
        starts(&mut state, "slow", "failed", json!(slow));
        let far = "MCP client for `far` failed to start: MCP startup failed: handshaking with MCP server failed: Send message error Transport [codex_rmcp_client::Worker<rmcp::Client>] error: Client error: error sending request for url (http://127.0.0.1:9/mcp)";
        starts(&mut state, "far", "failed", json!(far));
        starts(&mut state, "odd", "failed", Value::Null);
        let texts: Vec<String> = rows(&state).into_iter().map(|row| row.1).collect();
        assert_eq!(
            texts,
            [
                "The MCP server demo did not start: No such file or directory (os error 2).",
                "The MCP server slow did not start: MCP client for `slow` timed out after 30 seconds. Add or adjust `startup_timeout_sec` in your config.toml: [mcp_servers.slow].",
                "The MCP server far did not start: Client error: error sending request for url (http://127.0.0.1:9/mcp).",
                "The MCP server odd did not start.",
            ]
        );
        assert_eq!(state.state(false), "idle");
    }

    #[test]
    fn a_failed_turn_says_why_once() {
        let mut state = chat();
        state.begin("T1");
        let error = |message: &str, retry: bool| json!({ "turnId": "T1", "willRetry": retry, "error": { "message": message, "additionalDetails": "no route" } });
        say(&mut state, "error", error("Reconnecting... 1/5", true));
        say(&mut state, "error", error("Reconnecting... 2/5", true));
        say(&mut state, "error", error("no credit", false));
        done(&mut state, "T1", "failed", json!({ "message": "no credit" }));
        assert_eq!((state.state(false), state.failed.as_str()), ("failed", "no credit"));
        let kinds: Vec<(Kind, String)> = rows(&state).into_iter().map(|row| (row.0, row.1)).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Note, "Reconnecting... 2/5\nno route".into()),
                (Kind::Error, "no credit".into()),
                (Kind::Run, String::new()),
            ]
        );
        state.begin("T2");
        assert_eq!((state.state(false), state.failed.as_str()), ("running", ""));
        state.fail("Codex ended.");
        assert_eq!((state.state(false), state.loaded), ("failed", false));
        assert_eq!(rows(&state).last().unwrap().1, "Codex ended.");
        let rows_now = rows(&state).len();
        state.fail("Codex ended.");
        assert_eq!(rows(&state).len(), rows_now, "it is said once");
    }

    #[test]
    fn what_codex_says_of_the_conversation_is_a_note() {
        let mut state = chat();
        state.begin("T1");
        item(
            &mut state,
            "item/started",
            json!({ "type": "contextCompaction", "id": "c" }),
        );
        assert_eq!(rows(&state), [(Kind::Note, COMPACTING.into(), true, true)]);
        item(
            &mut state,
            "item/completed",
            json!({ "type": "contextCompaction", "id": "c" }),
        );
        say(&mut state, "warning", json!({ "message": "Long chats cost more." }));
        say(&mut state, "warning", json!({ "message": "Long chats cost more." }));
        say(
            &mut state,
            "model/rerouted",
            json!({ "turnId": "T1", "fromModel": "gpt-6.2-sol", "toModel": "gpt-6-luna" }),
        );
        item(
            &mut state,
            "item/started",
            json!({ "type": "contextCompaction", "id": "d" }),
        );
        done(&mut state, "T1", "interrupted", Value::Null);
        let texts: Vec<String> = rows(&state).into_iter().map(|row| row.1).collect();
        assert_eq!(
            texts[..4],
            [
                COMPACTED,
                "Long chats cost more.",
                "OpenAI answers with gpt-6-luna here, not with GPT-6.2 Sol.",
                "The conversation was not summarized.",
            ]
        );
        assert_eq!(state.rows_after(0)[4].label.as_deref(), Some("gpt-6-luna · high"));
        let rev = state.rev;
        say(&mut state, "something/new", json!({ "a": 1 }));
        say(&mut state, "item/started", Value::Null);
        assert_eq!(state.rev, rev, "what is unknown changes nothing");
    }

    #[test]
    fn the_name_the_archive_and_questions_follow_codex() {
        let mut state = chat();
        assert_eq!(state.about.title(), "New chat");
        state.sent("c", "  Fix\nthe login ", &[]);
        assert_eq!(state.about.title(), "Fix the login");
        say(&mut state, "thread/name/updated", json!({ "threadName": "Login" }));
        assert_eq!(state.about.title(), "Login");
        let question = |id: i64| Question {
            asked: json!(id),
            ..Question::default()
        };
        state.questions = vec![question(0), question(1)];
        say(&mut state, "serverRequest/resolved", json!({ "requestId": 0 }));
        assert_eq!(state.questions, [question(1)]);
        state.questions.clear();
        say(&mut state, "thread/archived", json!({}));
        assert_eq!((state.about.archived, state.loaded), (true, false));
        assert_eq!(state.state(true), "elsewhere");
        say(&mut state, "thread/unarchived", json!({}));
        assert!(!state.about.archived);
    }

    fn turn(id: &str, status: &str, items: Value) -> Value {
        json!({ "id": id, "status": status, "startedAt": 7, "completedAt": 9, "durationMs": 5, "items": items, "error": null })
    }

    fn words(id: &str, text: &str) -> Value {
        json!({ "type": "agentMessage", "id": id, "text": text })
    }

    fn read(turns: &[Value]) -> Vec<(String, Vec<Item>)> {
        let ran = Ran::new("gpt-6.2-sol", "low", None, &names());
        let dir = std::path::Path::new("/w");
        turns
            .iter()
            .map(|turn| stored(turn, dir, &Own::default(), &ran, turn["completedAt"].is_null()))
            .collect()
    }

    #[test]
    fn a_stored_chat_goes_on_where_it_was_read() {
        let mut state = chat();
        let first = turn("T1", "completed", json!([words("m", "One")]));
        state.take_over(read(std::slice::from_ref(&first)), true);
        let epoch = state.epoch.clone();
        let all = state.rows_after(0);
        assert_eq!((all[0].at, all[1].at, state.older), (7_000, 9_000, true));
        assert_eq!(all[1].label.as_deref(), Some("GPT-6.2 Sol · low"));
        // Another Codex goes on with it: first half of a turn, then all of it.
        let mut second = turn("T2", "interrupted", json!([words("m", "Two")]));
        second["completedAt"] = Value::Null;
        let rev = state.rev;
        state.take_over(read(&[first.clone(), second]), false);
        assert_eq!(state.rows_after(rev).len(), 1, "no end yet");
        let second = turn("T2", "completed", json!([words("m", "Two"), words("n", "Three")]));
        let rev = state.rev;
        state.take_over(read(&[first.clone(), second.clone()]), false);
        let new: Vec<(i64, Kind)> = state.rows_after(rev).iter().map(|row| (row.seq, row.kind)).collect();
        assert_eq!(new, [(4, Kind::Assistant), (5, Kind::Run)]);
        assert_eq!((state.epoch == epoch, state.last.as_str()), (true, "Three"));
        let rev = state.rev;
        state.take_over(read(&[first, second]), false);
        assert_eq!(state.rev, rev, "nothing new");
        // Taken back elsewhere and gone on another way.
        state.take_over(read(&[turn("T9", "failed", json!([]))]), false);
        assert_ne!(state.epoch, epoch);
        assert_eq!(state.rows_after(0).len(), 2);
        assert_eq!(state.rows_after(0)[0].kind, Kind::Error);
        state.let_go();
        assert_eq!(state.state(false), "failed", "as Codex has stored it");
        state.take_over(
            read(&[turn("T9", "failed", json!([])), turn("TA", "completed", json!([]))]),
            false,
        );
        assert_eq!(state.state(false), "idle");
        // Let go in its first turn, which Codex has stored with an id of its own.
        let mut state = chat();
        state.note("mcp/demo", "It did not start.".into());
        say(&mut state, "turn/started", json!({ "turn": { "id": "T1" } }));
        let item = words("live", "One");
        say(&mut state, "item/completed", json!({ "turnId": "T1", "item": item }));
        state.let_go();
        state.take_over(read(&[turn("T1", "completed", json!([words("m", "One")]))]), false);
        let kinds: Vec<Kind> = state.rows_after(0).iter().map(|row| row.kind).collect();
        assert_eq!(kinds, [Kind::Assistant, Kind::Run, Kind::Note]);
    }

    #[test]
    fn a_chat_is_read_again_when_its_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("archived_sessions/r.jsonl");
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "a").unwrap();
        let mut state = State::new(Arc::default());
        assert!(state.stale(), "never read");
        state.about = About::of(&json!({ "path": file }));
        assert!(state.about.archived);
        state.was_read(stored::stamp(&file), Duration::ZERO);
        assert!(!state.stale());
        std::fs::write(&file, "ab").unwrap();
        assert!(state.stale());
        state.was_read(None, Duration::from_secs(60));
        assert!(!state.stale(), "not yet");
        state.was_read(None, Duration::ZERO);
        state.opened();
        assert!(!state.stale(), "Codex says it by itself");
        state.let_go();
        assert!(state.stale());
    }

    #[test]
    fn what_was_seen_here_stays_over_what_is_stored() {
        let mut state = chat();
        state.begin("T1");
        let declined = json!({ "type": "commandExecution", "id": "x", "command": "rm a", "status": "declined" });
        item(&mut state, "item/completed", declined);
        used(&mut state, 100, 100);
        done(&mut state, "T1", "completed", Value::Null);
        state.let_go();
        let (rev, epoch) = (state.rev, state.epoch.clone());
        state.take_over(read(&[turn("T1", "completed", json!([]))]), false);
        assert_eq!((state.rev, &state.epoch), (rev, &epoch));
        state.take_over(
            read(&[
                turn("T1", "completed", json!([])),
                turn("T2", "completed", json!([words("m", "More")])),
            ]),
            false,
        );
        assert_eq!((rows(&state).len(), &state.epoch), (4, &epoch));
    }
}
