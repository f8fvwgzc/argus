//! Chats with Codex (desktop/DESIGN.md section 14): Argus as a client of
//! `codex app-server`. Codex keeps the threads; nothing is stored here.
//! [`Chats::handle`] answers the `chat…` endpoints.

mod access;
mod api;
mod codex;
mod command;
mod items;
mod questions;
mod server;
mod stored;
mod thread;

// The unit tests use the stand-in for Codex of the others.
#[cfg(test)]
extern crate self as argus_chat;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

use crate::command::Own;
use crate::questions::Question;
use crate::server::{Listener, Server};
use crate::thread::{About, Chat, State};
use anyhow::Result;
use argus_core::terminal;
use argus_projects::{Call, ProjectInfo};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// What Codex gets for a question that would be shown nowhere.
const NOT_HERE: &str = "Argus has no such chat open";

/// What an error of [`Chats::handle`] waits for, as the key `needs` of its answer:
/// `trust` when the user has to say first that a folder can be trusted.
pub fn needs(error: &anyhow::Error) -> Option<&'static str> {
    error.is::<access::Untrusted>().then_some("trust")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the chats need of the daemon.
pub trait Host: Send + Sync + 'static {
    fn projects(&self) -> Vec<ProjectInfo>;
    /// Where the worktrees of chats go (`<data dir>/worktrees`).
    fn data_dir(&self) -> PathBuf;
    /// Codex's home folder.
    fn codex_home(&self) -> PathBuf;
    /// The Codex CLI; `None` when it is not installed.
    fn codex(&self) -> Option<PathBuf> {
        argus_core::programs::find_codex()
    }
    /// This program, which Argus's hook puts in front of commands (`argus wrap`).
    /// A command is shown without it.
    fn argus(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }
    /// Settings for a Codex that Argus starts, as keys and values of its config:
    /// this daemon's address where Codex's own settings name none, and the
    /// compaction limit where they have none. A project with a limit of its own
    /// keeps that one.
    fn codex_options(&self) -> Vec<(String, Value)>;
    /// Why Codex's requests do not go through Argus, in one sentence; `None`
    /// when they do.
    fn codex_elsewhere(&self) -> Option<String>;
    /// Where Codex finds the graph tools; `None` when the daemon cannot be
    /// reached from this machine.
    fn mcp_url(&self) -> Option<String>;
    /// Whether Codex is set up to start graph tools itself, as a program. It
    /// cannot be told where this daemon's are then.
    fn codex_starts_graph_tools(&self) -> bool {
        false
    }
    /// Start the index of the project in `root`, unless there is one or the user
    /// does not want it. It goes on beside the caller.
    fn prepare(&self, _root: &Path) {}
}

/// The chats of this daemon. Dropping it ends Codex's server.
#[derive(Default)]
pub struct Chats {
    shared: Arc<Shared>,
}

impl Chats {
    pub fn new() -> Chats {
        Chats::default()
    }

    /// True when `path` (after `/argus/api/`) is the chats'.
    pub fn handles(path: &str) -> bool {
        path == "chat" || path.starts_with("chat/")
    }

    /// Answer one call. An error is the caller's (the daemon answers 400).
    pub fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        call.only_local()?;
        self.shared.handle(host, call)
    }

    /// End every turn and Codex's server, for a daemon about to exit. Returns
    /// within 4.5 s, at once when no chat was open.
    pub fn close(&self) {
        self.shared.close();
    }
}

impl Drop for Chats {
    fn drop(&mut self) {
        self.close();
    }
}

/// What the endpoints and the threads beside them work on.
struct Shared {
    codex: codex::Codex,
    chats: Mutex<HashMap<String, Arc<Chat>>>,
    /// The ends of threads' files as they were last read, for the list.
    tails: Mutex<HashMap<PathBuf, (stored::Stamp, stored::Tail)>>,
    own: OnceLock<Arc<Own>>,
    /// The projects, and when they were asked for.
    places: Mutex<Option<(Instant, Arc<api::Places>)>>,
    /// The chat that each of these was copied from. They stay when nobody uses the chat any more.
    origins: Mutex<HashMap<String, Option<String>>>,
    /// Counts what gets an id from here. The time in front keeps an id of an
    /// earlier daemon, in a window that is still open, from naming another thing.
    count: AtomicU64,
    born: i64,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared {
            codex: codex::Codex::default(),
            chats: Mutex::default(),
            tails: Mutex::default(),
            own: OnceLock::new(),
            places: Mutex::default(),
            origins: Mutex::default(),
            count: AtomicU64::new(0),
            born: items::now_ms(),
        }
    }
}

impl Shared {
    /// An id that nothing else has.
    fn next(&self) -> String {
        format!("{:x}-{}", self.born, self.count.fetch_add(1, Ordering::Relaxed))
    }

    /// What is not shown in front of a command; known since the first call.
    fn own(&self) -> Arc<Own> {
        self.own.get().cloned().unwrap_or_default()
    }

    fn all(&self) -> Vec<Arc<Chat>> {
        lock(&self.chats).values().cloned().collect()
    }

    fn chat(&self, id: &str) -> Option<Arc<Chat>> {
        lock(&self.chats).get(id).cloned()
    }

    fn chat_or_new(&self, id: &str) -> Arc<Chat> {
        self.chat(id)
            .unwrap_or_else(|| self.add(Arc::new(Chat::new(id, self.own()))))
    }

    /// Keep `chat`, or have the one with its id that somebody else kept first.
    fn add(&self, chat: Arc<Chat>) -> Arc<Chat> {
        lock(&self.chats).entry(chat.id.clone()).or_insert(chat).clone()
    }

    /// Know the agents that an item names. They work for the thread it is in.
    fn meet(&self, params: &Value) {
        let (ids, name, started) = items::agents(&params["item"]);
        let above = params["threadId"].as_str().and_then(|id| self.chat(id));
        let Some(above) = above.filter(|_| !ids.is_empty()) else {
            return;
        };
        let (dir, level) = {
            let state = lock(&above.state);
            let is_agent = state.about.parent.is_some();
            let level = if is_agent { state.level } else { state.access };
            // With an agent Codex opens those below it too, and does not say so. Then this one can
            // have been open, on the level of the other chat.
            (state.about.cwd.clone(), level.filter(|_| !state.mixed))
        };
        for id in ids {
            let agent = self.chat_or_new(id);
            // An agent that writes to the one it works for names that one.
            let back = self.with_below(&agent).iter().any(|chat| chat.id == above.id);
            let mut state = lock(&agent.state);
            state.is_older |= items::is_of_older(&params["item"]);
            if !back && !state.open {
                // So its questions come up where it was given the work: maybe in a copy of its chat.
                if items::gives_work(&params["item"]) {
                    state.about.parent = None;
                }
                if items::opens(&params["item"]) && (started || !state.loaded) {
                    (state.loaded, state.level) = (true, level);
                    state.under = Some(above.id.clone());
                }
                state.works_for(&above.id, &dir, name, started);
            }
        }
    }

    /// What Codex's own reviewer decided for an agent stands in the chat too: an agent has no
    /// page. So does that it stopped the agent.
    fn reviewed_below(&self, agent: &Arc<Chat>, method: &str, params: &Value) {
        let above = |id: &String| {
            let chat = self.chat(id)?;
            let state = lock(&chat.state);
            state.about.parent.clone()
        };
        let top = std::iter::successors(Some(agent.id.clone()), above).take(10).last();
        let top = top.filter(|id| *id != agent.id).and_then(|id| self.chat(&id));
        let Some(top) = top else { return };
        let (key, said) = {
            let state = lock(&agent.state);
            let (key, said) = match method {
                thread::REVIEWER => {
                    let turn = state.turn.as_ref().map_or("", |turn| &turn.id);
                    let said = params["message"].as_str().unwrap_or("").trim();
                    (format!("reviews/{}/{turn}", agent.id), said.to_string())
                }
                _ => {
                    let id = params["reviewId"].as_str().unwrap_or("");
                    (format!("review/{id}"), state.review(params))
                }
            };
            (key, format!("Agent {}: {said}", state.about.title()))
        };
        lock(&top.state).note(&key, said);
    }

    fn drop_chat(&self, id: &str) {
        lock(&self.chats).remove(id);
    }

    /// A turn runs, or Codex waits for an answer. With `commands` also when only a
    /// command of an earlier turn goes on.
    fn busy(&self, commands: bool) -> bool {
        let free = |state: &State| if commands { state.rests() } else { state.quiet() };
        self.all().iter().any(|chat| !free(&lock(&chat.state)))
    }

    /// An agent's answer waits for the next message of a chat, and would be lost with the server.
    fn holds(&self) -> bool {
        self.all().iter().any(|chat| lock(&chat.state).holds())
    }

    /// Codex's server was ended while nothing ran.
    fn all_closed(&self) {
        for chat in self.all() {
            let mut state = lock(&chat.state);
            state.let_go();
            state.open = false;
        }
    }
}

/// Hears what one server says by itself.
struct Ears {
    shared: Arc<Shared>,
    /// Which server; only the newest counts.
    number: u64,
}

impl Listener for Ears {
    fn said(&self, method: &str, params: &Value) {
        if !self.shared.codex.counts(self.number) {
            return;
        }
        match method {
            "account/updated" => return self.shared.codex.forget(),
            "turn/completed" => {
                let why = params["turn"]["error"]["message"].as_str().unwrap_or("");
                if terminal::is_missing(why) {
                    self.shared.codex.lacks_variable();
                }
            }
            // What Codex says next of a thread can come before its answer was read.
            "thread/started" => {
                let thread = &params["thread"];
                let Some(id) = thread["id"].as_str() else { return };
                let chat = self.shared.chat_or_new(id);
                let mut state = lock(&chat.state);
                state.loaded = true;
                if state.about == About::default() {
                    state.about = About::of(thread);
                }
                return;
            }
            // Codex starts threads by itself too, for agents that do a part of the
            // work, and says so only in an item of the thread they work for. That can
            // come after their first turn has begun.
            "turn/started" => {
                if let Some(id) = params["threadId"].as_str() {
                    lock(&self.shared.chat_or_new(id).state).loaded = true;
                }
            }
            "item/started" | "item/completed" => self.shared.meet(params),
            // Of a copy Codex says this even before it answers with its id.
            "mcpServer/startupStatus/updated" if params["status"] == "failed" => {
                if let Some(id) = params["threadId"].as_str() {
                    self.shared.chat_or_new(id);
                }
            }
            _ => {}
        }
        let chat = params["threadId"].as_str().and_then(|id| self.shared.chat(id));
        if let Some(chat) = chat {
            let names = self.shared.codex.names();
            lock(&chat.state).said(method, params, &names);
            if method == "item/autoApprovalReview/completed"
                || method == thread::REVIEWER && thread::has_stopped(params)
            {
                self.shared.reviewed_below(&chat, method, params);
            }
        }
    }

    fn asked(&self, server: &Arc<Server>, id: Value, method: &str, params: &Value) {
        let chat = params["threadId"].as_str().and_then(|id| self.shared.chat(id));
        let chat = chat.filter(|_| self.shared.codex.counts(self.number));
        let question = Question::of(method, params, &self.shared.own());
        let Some(chat) = chat else {
            return server.refuse(&id, NOT_HERE);
        };
        let mut state = lock(&chat.state);
        let Some(mut question) = question else {
            server.refuse(&id, "Argus cannot do this");
            let text = format!("Codex asked for something Argus cannot do ({method}). It goes on without it.");
            return state.note(&format!("refused/{method}"), text);
        };
        question.id = format!("q{}", self.shared.next());
        question.asked = id;
        if question.kind == "edit" {
            // The change itself came before, as an item.
            let turn = params["turnId"].as_str().unwrap_or("");
            question.about(state.row(turn, &question.item));
        }
        if question.kind == "mcp" {
            question.item = state.call_asked_about(params).unwrap_or_default().to_string();
        }
        state.questions.push(question);
        state.changed();
    }

    fn ended(&self, server: &Arc<Server>) {
        if !self.shared.codex.counts(self.number) {
            return;
        }
        self.shared.codex.lost(server);
        let why = match server.has_hung() {
            true => "Codex did not answer any more, so Argus ended it. Send a message to go on.",
            false => "Codex ended unexpectedly. Send a message to go on.",
        };
        // What an agent did is missing in the chat it worked for.
        let rests = |chat: &Arc<Chat>| {
            let all = self.shared.with_below(chat);
            all.iter().all(|chat| lock(&chat.state).quiet())
        };
        let (rest, work): (Vec<_>, Vec<_>) = self.shared.all().into_iter().partition(rests);
        rest.iter().for_each(|chat| lock(&chat.state).let_go());
        work.iter().for_each(|chat| lock(&chat.state).fail(why));
    }
}
