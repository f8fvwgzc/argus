//! The chats of every page: the Codex that answers, the list, and every change. The main window and
//! the menu-bar panel share it. What is said in a chat is never logged.
//!
//! `GET chat` answers from memory and is asked every two seconds while one of them is visible; the
//! first one starts Codex, so nobody asks before Chat was opened once ([`Prefs::chats`]). The
//! list is asked for when it is shown, when its filter changes and now and then, since another
//! Codex can begin and end chats too.
//!
//! [`Prefs::chats`]: crate::state::Prefs::chats

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use super::draft::Drafts;
use super::question::Begun;
use super::words;
use crate::api::chat::{
    self, ChatDetail, ChatStatus, Message, NewChat, Thread, ThreadsQuery, ThreadsResponse, resume_command,
    thread_action_path, thread_path, threads_path,
};
use crate::api::projects::{ProjectDetail, project_path};
use crate::api::{ApiError, Client};
use crate::panel;
use crate::state::AppState;
use crate::ui::projects::data::{Fetch, Remote, fetch, get, load, post, post_slow};
use crate::ui::widgets::Tone;

/// How often the open chats are asked for, while Codex starts, and of a daemon without chats.
const EVERY: Duration = Duration::from_secs(2);
const STARTING: Duration = Duration::from_millis(500);
const UNSUPPORTED: Duration = Duration::from_secs(60);
/// How often the list is asked for while it is shown, and what was searched for: for that Codex
/// reads all chats.
const LIST_EVERY: Duration = Duration::from_secs(15);
const SEARCH_EVERY: Duration = Duration::from_secs(60);
/// How long the search waits for the next letter.
const TYPING: Duration = Duration::from_millis(200);

/// What the daemon took.
pub enum Taken {
    /// A message; `None` is the one that began a chat. It leaves the box it was written in.
    Message { to: Option<SharedString>, message: Message },
    /// The answer to a question of a chat.
    Answer { to: SharedString, question: String },
}

impl EventEmitter<Taken> for ChatData {}

/// The chats of every project.
pub struct ChatData {
    state: Entity<AppState>,
    /// The Codex that answers and the chats the daemon has open.
    pub status: Option<Arc<ChatStatus>>,
    /// Why the last question about them had no answer.
    pub error: Option<SharedString>,
    unsupported: bool,
    hash: u64,
    /// Raised when the daemon took a change: an answer asked for before is stale.
    changes: u64,
    /// What the list is asked for.
    pub query: ThreadsQuery,
    listed: Vec<Thread>,
    /// What `listed` is the answer to.
    answered: Option<ThreadsQuery>,
    pub list_error: Option<SharedString>,
    /// The chats of Codex are missing from the list.
    pub without_codex: bool,
    /// There are older chats behind the last one.
    next: Option<String>,
    list_at: Option<Instant>,
    list: Option<Task<()>>,
    /// The project of the page that starts a chat, with its branches.
    pub project: Remote<ProjectDetail>,
    /// The new chat that was asked for last, and why it waits for a word of the user.
    asked: NewChat,
    untrusted: Option<SharedString>,
    /// A chat is being started.
    pub starting: bool,
    /// Chats with a change on its way.
    sending: HashSet<SharedString>,
    /// The last chat with a change that failed (`None`: a new one), and when that was said.
    failed: Option<(Option<SharedString>, Instant)>,
    /// What was written and not sent.
    pub drafts: Drafts,
    /// What was picked and typed for a question of Codex and not sent.
    pub begun: Begun,
    refreshes: u32,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.follow(cx))];
        Self {
            state,
            status: None,
            error: None,
            unsupported: false,
            hash: 0,
            changes: 0,
            query: ThreadsQuery::default(),
            listed: Vec::new(),
            answered: None,
            list_error: None,
            without_codex: false,
            next: None,
            list_at: None,
            list: None,
            project: Remote::default(),
            asked: NewChat::default(),
            untrusted: None,
            starting: false,
            sending: HashSet::new(),
            failed: None,
            drafts: Drafts::default(),
            begun: Begun::default(),
            refreshes: 0,
            poll: None,
            _subscriptions: subscriptions,
        }
    }

    // ---------------------------------------------------------------- reads

    /// The chats the daemon has open.
    pub fn open(&self) -> &[Thread] {
        self.status.as_ref().map_or(&[], |s| &s.threads)
    }

    /// What the list shows. While another filter is asked for, what is here already is filtered.
    pub fn listed(&self) -> Vec<Thread> {
        let mut chats = words::current(&self.listed, self.open(), &self.query);
        if self.answered.as_ref() != Some(&self.query) {
            let here = std::mem::take(&mut chats);
            chats = words::current(&[], &here, &self.query);
        }
        chats
    }

    /// The daemon has answered for this filter.
    pub fn is_list_loaded(&self) -> bool {
        self.answered.as_ref() == Some(&self.query)
    }

    pub fn has_more(&self) -> bool {
        self.is_list_loaded() && self.next.is_some()
    }

    pub fn chat(&self, id: &str) -> Option<&Thread> {
        let is = |t: &&Thread| t.id == id;
        self.open().iter().find(is).or_else(|| self.listed.iter().find(is))
    }

    /// Codex runs, and can be asked for chats.
    pub fn is_ready(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.codex.ready)
    }

    /// There are chats to ask for: Codex's, or those with a model of this computer.
    fn has_chats(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.has_chats())
    }

    /// Raised when the daemon took a change.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Something of this chat is on its way to the daemon.
    pub fn is_sending(&self, id: &str) -> bool {
        self.sending.contains(id)
    }

    // ---------------------------------------------------------------- polling

    /// Asks when there is somebody to see it. The state calls it when it changes, and the menu-bar
    /// panel when it opens.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (project, refreshes) = (state.scope().asked(), state.refreshes);
        if self.query.project != project {
            self.query.project = project;
            self.list_at = None;
            cx.notify();
        }
        let anew = std::mem::replace(&mut self.refreshes, refreshes) != refreshes;
        if anew {
            self.list_at = None;
        }
        if !self.wanted(cx) {
            self.poll = None;
        } else if self.poll.is_none() || anew {
            self.ask(cx);
        }
        self.keep_list(cx);
    }

    fn wanted(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let is_seen = state.main_window_visible || panel::is_open(cx);
        // Not before the user opened the chats once: the first question starts Codex.
        is_seen && (state.place.is_chats() || state.prefs.chats)
    }

    fn is_list_shown(&self, cx: &Context<Self>) -> bool {
        self.state.read(cx).shows_chat()
    }

    /// Asks for the open chats now, and again while somebody looks.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((previous, changes)) = weak.read_with(cx, |this, _| (this.hash, this.changes)) else {
                    return;
                };
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { fetch::<ChatStatus>(&client, chat::chat_path(), previous) })
                    .await;
                let wait = weak.update(cx, |this, cx| {
                    if changes == this.changes {
                        this.apply(answer, cx);
                    }
                    this.keep_list(cx);
                    let wait = this.wanted(cx).then(|| this.wait());
                    if wait.is_none() {
                        this.poll = None;
                    }
                    wait
                });
                let Ok(Some(wait)) = wait else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn wait(&self) -> Duration {
        match &self.status {
            _ if self.unsupported => UNSUPPORTED,
            Some(status) if status.codex.is_starting() => STARTING,
            _ => EVERY,
        }
    }

    fn apply(&mut self, answer: Result<Fetch<ChatStatus>, ApiError>, cx: &mut Context<Self>) {
        match answer {
            Ok(Fetch::Changed(status, hash)) => {
                let comes = |had: bool, has: bool| has && !had;
                if comes(self.is_ready(), status.codex.ready) || comes(self.has_chats(), status.has_chats()) {
                    self.list_at = None;
                }
                self.begun.follow(&status.threads);
                (self.status, self.hash) = (Some(status), hash);
                (self.error, self.unsupported) = (None, false);
                cx.notify();
            }
            Ok(Fetch::Unchanged) => {
                self.unsupported = false;
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
            Err(error) => {
                self.unsupported = error.is_missing_endpoint();
                let text: SharedString = error.to_string().into();
                if self.error.as_ref() != Some(&text) {
                    self.error = Some(text);
                    cx.notify();
                }
            }
        }
    }

    // ---------------------------------------------------------------- the list

    /// Asks for the list when it is shown and old.
    fn keep_list(&mut self, cx: &mut Context<Self>) {
        let every = if self.query.search.is_empty() {
            LIST_EVERY
        } else {
            SEARCH_EVERY
        };
        let due = self.list_at.is_none_or(|at| at.elapsed() >= every);
        if due && self.has_chats() && self.is_list_shown(cx) {
            self.ask_list(None, cx);
        }
    }

    /// The first page, or the one behind `cursor`.
    fn ask_list(&mut self, cursor: Option<String>, cx: &mut Context<Self>) {
        self.list_at = Some(Instant::now());
        let client = self.state.read(cx).client();
        let (query, changes) = (self.query.clone(), self.changes);
        let path = threads_path(&ThreadsQuery {
            cursor: cursor.clone(),
            ..query.clone()
        });
        self.list = Some(cx.spawn(async move |weak, cx| {
            let answer = cx
                .background_spawn(async move { get::<ThreadsResponse>(&client, &path) })
                .await;
            weak.update(cx, |this, cx| {
                this.list = None;
                if changes != this.changes || query != this.query {
                    return this.ask_list(None, cx);
                }
                match answer {
                    Ok(page) => this.take_page(page, cursor.is_some()),
                    Err(error) => this.list_error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn take_page(&mut self, page: ThreadsResponse, is_older: bool) {
        (self.list_error, self.without_codex) = (None, page.error.is_some());
        let same = self.is_list_loaded();
        self.answered = Some(self.query.clone());
        if is_older {
            let new = page.threads.into_iter();
            let new: Vec<Thread> = new.filter(|t| !self.listed.iter().any(|l| l.id == t.id)).collect();
            self.listed.extend(new);
            self.next = page.next;
            return;
        }
        let size = page.threads.len();
        // Nothing was found up to there either, and the way on is behind that.
        let is_behind = same && size == 0 && page.next.is_some();
        self.listed = if same && page.next.is_some() {
            words::renewed(page.threads, &self.listed, &self.query.search)
        } else {
            page.threads
        };
        // With older pages behind it, the way on is behind the last of those.
        if self.listed.len() == size && !is_behind {
            self.next = page.next;
        }
    }

    /// Older chats behind the last one.
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.list.is_none()
            && let Some(next) = self.next.clone()
        {
            self.ask_list(Some(next), cx);
        }
    }

    /// Asks for everything again now.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.list_at = None;
        self.keep_list(cx);
        self.ask(cx);
        cx.notify();
    }

    pub fn is_list_loading(&self) -> bool {
        self.list.is_some()
    }

    /// Another word to search for, or the archive instead of the list.
    pub fn filter(&mut self, search: String, archived: bool, cx: &mut Context<Self>) {
        if (&self.query.search, self.query.archived) == (&search, archived) {
            return;
        }
        let typed = self.query.search != search;
        (self.query.search, self.query.archived) = (search, archived);
        if !typed || self.query.search.is_empty() {
            self.ask_list(None, cx);
        } else {
            self.list = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(TYPING).await;
                weak.update(cx, |this, cx| this.ask_list(None, cx)).ok();
            }));
        }
        cx.notify();
    }

    /// The branches of the project a chat is started in.
    pub fn load_project(&mut self, id: &str, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        load(self, cx, client, project_path(id, false), |d| &mut d.project, |_, _| {});
    }

    // ---------------------------------------------------------------- changes

    /// Takes a newer version of a chat that is known already.
    pub fn news(&mut self, chat: &Thread, cx: &mut Context<Self>) {
        let is_other = |known: &&mut Thread| known.id == chat.id && *known != chat;
        let open = self
            .status
            .as_mut()
            .filter(|s| s.threads.iter().any(|t| t.id == chat.id));
        let open = open.into_iter().flat_map(|s| &mut Arc::make_mut(s).threads);
        let mut changed = false;
        for known in open.chain(&mut self.listed).filter(is_other) {
            *known = chat.clone();
            changed = true;
        }
        if changed {
            // The next answer can be older than this.
            self.hash = 0;
            cx.notify();
        }
    }

    /// Shows this version of a chat until the next answer, also one that is new.
    fn put(&mut self, chat: Thread, cx: &mut Context<Self>) {
        if chat.id.is_empty() {
            return;
        }
        if self.chat(&chat.id).is_none()
            && let Some(status) = &mut self.status
        {
            Arc::make_mut(status).threads.push(chat.clone());
            self.hash = 0;
            cx.notify();
        }
        self.news(&chat, cx);
    }

    fn say(&self, text: impl Into<SharedString>, tone: Tone, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.say(text, tone, cx));
    }

    /// Sends a change of the chat `of` (`None`: a new one) and asks for the news after it.
    fn send<T: Send + 'static>(
        &mut self,
        of: Option<SharedString>,
        call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.sending.extend(of.clone());
        // Said of the try before, it would read as if this one had failed too.
        if let Some((_, at)) = self.failed.take_if(|(chat, _)| *chat == of) {
            self.state.update(cx, |s, cx| s.take_back(at, cx));
        }
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                match &of {
                    Some(id) => _ = this.sending.remove(id),
                    None => this.starting = false,
                }
                match answer {
                    Ok(answer) => {
                        this.changes += 1;
                        this.hash = 0;
                        done(this, answer, cx);
                        this.ask(cx);
                    }
                    // The page that starts a chat asks for it.
                    Err(ApiError::Untrusted(why)) => this.untrusted = Some(why.into()),
                    Err(error) => {
                        this.say(error.to_string(), Tone::Bad, cx);
                        this.failed = this.state.read(cx).message.as_ref().map(|said| (of, said.at));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Why a chat like `new` did not start: the user has to say first that its folder can be trusted.
    pub fn untrusted(&self, new: &NewChat) -> Option<SharedString> {
        self.untrusted.clone().filter(|_| self.asked.works_like(new))
    }

    /// Starts a chat with its first message, and opens it if the page that starts one is still
    /// shown: a new worktree of a large project takes a while.
    pub fn start(&mut self, new: NewChat, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        self.starting = true;
        (self.asked, self.untrusted) = (new.clone(), None);
        let (body, message) = (json!(new), new.message);
        self.send(
            None,
            move |c| post_slow::<Thread>(c, chat::chat_path(), &body),
            move |this, chat, cx| {
                this.drafts.sent(None, &message);
                if this.is_shown(None, cx) {
                    this.drafts.begun(chat.id.clone().into());
                }
                cx.emit(Taken::Message { to: None, message });
                this.open_new(chat, None, "The chat has begun", cx);
            },
            cx,
        );
    }

    /// The page of this chat is the one that is open; `None`: the page that starts one.
    fn is_shown(&self, chat: Option<&SharedString>, cx: &App) -> bool {
        let place = &self.state.read(cx).place;
        place.is_chats() && place.chat.as_ref() == chat
    }

    /// Opens a chat that was just made, if the page it was asked for on (`from`) is still shown.
    /// Whoever went on elsewhere stays there and is told.
    fn open_new(&mut self, chat: Thread, from: Option<&SharedString>, told: &str, cx: &mut Context<Self>) {
        let (id, project, name) = (chat.id.clone(), chat.project_id.clone(), words::title(&chat));
        self.put(chat, cx);
        if self.is_shown(from, cx) {
            self.state.update(cx, |s, cx| s.open_chat(id, project.as_deref(), cx));
        } else {
            self.say(format!("{told}: {name}"), Tone::Ok, cx);
        }
    }

    /// Sends a message: a new turn, or a word into the one that runs.
    pub fn message(&mut self, id: &str, message: Message, cx: &mut Context<Self>) {
        let to = SharedString::from(id.to_string());
        if self.is_sending(id) {
            return;
        }
        let (path, body) = (thread_action_path(id, "send"), json!(message));
        self.send(
            Some(to.clone()),
            move |c| post_slow::<Thread>(c, &path, &body),
            move |this, chat, cx| {
                this.drafts.sent(Some(&to), &message);
                cx.emit(Taken::Message { to: Some(to), message });
                this.put(chat, cx);
            },
            cx,
        );
    }

    /// Answers a question with one of its choices, or with what was filled in.
    pub fn answer(&mut self, id: &str, question: String, answer: Answer, cx: &mut Context<Self>) {
        if self.is_sending(id) {
            return;
        }
        let to = SharedString::from(id.to_string());
        let (path, body) = (thread_action_path(id, "answer"), answer.body(&question));
        self.send(
            Some(to.clone()),
            move |c| post::<Value>(c, &path, &body),
            move |_, _, cx| cx.emit(Taken::Answer { to, question }),
            cx,
        );
    }

    /// `stop`, `compact`, `name`, `archive`: `shown` is the chat after it, where the answer does not
    /// have it.
    fn act(
        &mut self,
        id: &str,
        action: &str,
        body: Value,
        shown: impl FnOnce(&mut Thread) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (path, id) = (thread_action_path(id, action), SharedString::from(id.to_string()));
        self.send(
            Some(id.clone()),
            move |c| post_slow::<Thread>(c, &path, &body),
            move |this, answer, cx| {
                let known = this.chat(&id).cloned();
                let mut chat = if answer.id.is_empty() {
                    known.unwrap_or_default()
                } else {
                    answer
                };
                shown(&mut chat);
                this.put(chat, cx);
            },
            cx,
        );
    }

    pub fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(id, "stop", json!({}), |_| {}, cx);
    }

    /// Codex summarizes the conversation now.
    pub fn compact(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(id, "compact", json!({}), |_| {}, cx);
    }

    pub fn rename(&mut self, id: &str, title: String, cx: &mut Context<Self>) {
        let body = json!({ "title": title });
        self.act(id, "name", body, move |chat| chat.title = title, cx);
    }

    /// Puts a chat into the archive or takes it out again.
    pub fn archive(&mut self, id: &str, archived: bool, cx: &mut Context<Self>) {
        let body = json!({ "archived": archived });
        self.act(id, "archive", body, move |chat| chat.archived = archived, cx);
    }

    /// Goes on in a copy, which is opened. What was written and not sent goes along.
    pub fn fork(&mut self, id: &str, cx: &mut Context<Self>) {
        let (path, of) = (thread_action_path(id, "fork"), SharedString::from(id.to_string()));
        self.send(
            Some(of.clone()),
            move |c| post_slow::<Thread>(c, &path, &json!({})),
            move |this, chat, cx| {
                this.drafts.go_along(&of, chat.id.clone().into());
                this.open_new(chat, Some(&of), "The copy is ready", cx);
            },
            cx,
        );
    }

    /// Lets go of a chat, so that a terminal can go on with it, and copies how.
    pub fn to_terminal(&mut self, id: &str, cx: &mut Context<Self>) {
        let (path, id) = (thread_action_path(id, "release"), id.to_string());
        self.send(
            Some(id.clone().into()),
            move |c| post::<Thread>(c, &path, &json!({})),
            move |this, chat, cx| this.copy_command(&id, &chat.access, cx),
            cx,
        );
    }

    /// Copies how a terminal goes on with a session. The daemon is asked what it may do when no list says
    /// it: there "ask" also stands for a chat whose level is not known.
    pub fn copy_resume(&mut self, id: &str, cx: &mut Context<Self>) {
        let known = self.chat(id).map(|chat| chat.access.clone());
        if let Some(access) = known.filter(|access| access != "ask") {
            return self.copy_command(id, &access, cx);
        }
        // Codex may have to start for it.
        self.say("Asking Codex what this chat may do…", Tone::Dim, cx);
        let (path, id) = (thread_path(id), id.to_string());
        let task = self.state.read(cx).call(cx, move |c| get::<ChatDetail>(c, &path));
        cx.spawn(async move |weak, cx| {
            let access = task.await.map(|detail| detail.thread.access);
            weak.update(cx, |this, cx| this.copy_command(&id, &access.unwrap_or_default(), cx))
                .ok();
        })
        .detach();
    }

    fn copy_command(&self, id: &str, access: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(resume_command(id, access)));
        self.say("Copied. Paste it in a terminal to go on there.", Tone::Ok, cx);
    }
}

/// The answer to a question.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Choice(String),
    /// By field, in their order.
    Fields(Vec<(String, Vec<String>)>),
}

impl Answer {
    fn body(&self, question: &str) -> Value {
        match self {
            Self::Choice(id) => json!({ "question": question, "choice": id }),
            Self::Fields(fields) => {
                let answers: serde_json::Map<String, Value> = fields
                    .iter()
                    .map(|(id, answers)| (id.clone(), json!(answers)))
                    .collect();
                json!({ "question": question, "answers": answers })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_names_its_question() {
        assert_eq!(
            Answer::Choice("accept".into()).body("q7"),
            json!({"question": "q7", "choice": "accept"})
        );
        let fields = vec![
            ("a".to_string(), vec!["Yes".to_string()]),
            ("b".to_string(), Vec::new()),
        ];
        assert_eq!(
            Answer::Fields(fields).body("q7"),
            json!({"question": "q7", "answers": {"a": ["Yes"], "b": []}})
        );
    }
}
