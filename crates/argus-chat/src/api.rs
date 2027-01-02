//! The `chat…` endpoints. What only looks (`GET`) waits for no one who sends;
//! what changes a chat goes one after the other, by the chat's gate.

use crate::access::{Access, Around};
use crate::codex::{Lease, Why};
use crate::command::Own;
use crate::items::{Item, GRAPH};
use crate::questions::Question;
use crate::server::{Failure, Server};
use crate::stored::{self, Tail};
use crate::thread::{self, is_of, About, Chat, Names, Ran, State};
use crate::{lock, Host, Shared, NOT_HERE};
use anyhow::{anyhow, bail, ensure, Result};
use argus_core::process::output;
use argus_core::programs::clean_env;
use argus_projects::{checkout, one_line, writer_locked, Call, ProjectInfo, COMPACT_LIMIT};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long Codex may take to open a thread. It waits for the MCP servers that its
/// settings call required, 30 s for each unless they say more.
const OPEN: Duration = Duration::from_secs(300);
/// The same for what reads a thread, whose file can be large, and for the rest.
const READ: Duration = Duration::from_secs(20);
const ASK: Duration = Duration::from_secs(8);
/// How long a stop may take, and what Codex says by itself after an answer.
const STOP: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_secs(3);
const STEP: Duration = Duration::from_millis(10);
/// This many chats in a row can each be a copy of the one before, or an agent of it.
const COPIES: usize = 100;
/// How often a stop looks for agents that were started while it stopped others.
const AGAIN: usize = 3;
/// How long after a stop Codex can still begin what it was about to, and how often Argus
/// looks for that. It took up to 0.2 s.
const LATE: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_millis(100);
/// Codex's words for a turn that is over, or a thread that is about to close, when it is
/// asked to stop one.
const IS_OVER: [&str; 3] = ["active turn", "no longer accepting", "shut down before"];
/// Threads on one page of the list, and the most pages Codex is asked for when
/// only those of one project are wanted.
const PAGE: usize = 50;
const PAGES: usize = 10;
/// How long pages are asked for when Codex reads all chats for a word.
const FIND: Duration = Duration::from_secs(5);
/// The same for the names, a hundred at once: some thousand chats. So many are shown at once.
const NAMES: Duration = Duration::from_secs(2);
const NAMES_PAGES: usize = 100;
const NAMED: usize = 500;
/// A thread nobody uses for this long is let go, so that another Codex can have it.
const QUIET: Duration = Duration::from_secs(600);
/// Most ends of files that are remembered for the list.
const TAILS: usize = 1_000;
/// The list of projects is made anew after this long. For it the daemon looks at
/// every session file, and the pages ask up to three times a second.
const PLACES: Duration = Duration::from_secs(2);

const ELSEWHERE: &str = "This chat is open in another Codex. Close it there, or go on in a copy. After its terminal is closed, Codex keeps it for a minute more, and while a question waits there until `codex resume` answers it.";
const COMPACTING: &str = "Codex is summarizing the conversation. Send your message again when it is done.";
const ARCHIVED: &str = "This chat is archived. Take it out of the archive first.";
const RUNNING: &str = "Codex still works in this chat. Stop it first, or wait until it is done.";
const LENT: &str =
    "An agent of this chat works for its original or a copy. Stop it there first, or wait until it is done.";
pub(crate) const FORBIDDEN: &str = "The rules of your company do not allow what you picked. Pick something else.";

/// What the user sends. What is left out stays as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Body {
    text: String,
    images: Vec<String>,
    access: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct New {
    project_id: Option<String>,
    folder: Option<String>,
    place: Option<String>,
    branch: Option<String>,
    /// Whether the settings in the folder count: the user has read what they do.
    trust: Option<bool>,
    #[serde(flatten)]
    body: Body,
}

struct Message {
    /// Codex gives it back with the message, so that its row is found.
    id: String,
    text: String,
    images: Vec<String>,
    access: Option<Access>,
    model: Option<String>,
    effort: Option<String>,
}

impl Message {
    fn of(shared: &Shared, body: Body) -> Result<Message> {
        ensure!(
            !body.text.trim().is_empty() || !body.images.is_empty(),
            "write a message first"
        );
        for image in &body.images {
            let path = Path::new(image);
            ensure!(path.is_absolute() && path.is_file(), "there is no picture {image}");
        }
        let picked = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        let access = match picked(body.access) {
            Some(access) => Some(
                serde_json::from_value(json!(access))
                    .map_err(|_| anyhow!("`access` must be read, ask, work or config"))?,
            ),
            None => None,
        };
        Ok(Message {
            id: format!("argus-{}", shared.next()),
            text: body.text,
            images: body.images,
            access,
            model: picked(body.model),
            effort: picked(body.effort),
        })
    }

    fn input(&self) -> Value {
        let mut input = Vec::new();
        if !self.text.trim().is_empty() {
            input.push(json!({ "type": "text", "text": self.text }));
        }
        let images = self.images.iter();
        input.extend(images.map(|path| json!({ "type": "localImage", "path": path })));
        Value::Array(input)
    }
}

fn read<T: serde::de::DeserializeOwned>(body: &Value) -> Result<T> {
    ensure!(body.is_object(), "the request needs a JSON object of at most 1 MiB");
    serde_json::from_value(body.clone()).map_err(|e| anyhow!("the request cannot be read: {e}"))
}

/// The projects, to say which one a chat belongs to.
pub(crate) struct Places {
    projects: Vec<ProjectInfo>,
    /// Where Argus makes worktrees.
    made: PathBuf,
    /// Codex's home folder.
    home: PathBuf,
}

impl Places {
    fn of(host: &dyn Host) -> Places {
        let made = host.data_dir().join("worktrees");
        Places {
            projects: host.projects(),
            made: made.canonicalize().unwrap_or(made),
            home: host.codex_home(),
        }
    }

    /// The project `dir` is in, by the nearest of its checkouts, and whether
    /// that is not the main one. `known` is the project it was started for: a
    /// new worktree is not in the list at once.
    fn find(&self, dir: &Path, known: Option<&str>) -> (Option<&ProjectInfo>, bool) {
        let checkouts = self.projects.iter().flat_map(|project| {
            let all = std::iter::once(&project.root).chain(&project.worktrees);
            all.map(move |checkout| (project, checkout))
        });
        let around = checkouts.filter(|(_, checkout)| dir.starts_with(checkout));
        let nearest = around.max_by_key(|(_, checkout)| checkout.components().count());
        let made = dir.starts_with(&self.made);
        match nearest {
            Some((project, checkout)) => {
                let main = *checkout == project.root || project.worktrees.first() == Some(checkout);
                (Some(project), made || !main)
            }
            None => (self.projects.iter().find(|project| Some(&*project.id) == known), made),
        }
    }

    /// `below` is what the agents that work for the chat do, as a state.
    fn thread(&self, id: &str, about: &About, state: &State, below: &'static str) -> Value {
        let (project, worktree) = self.find(&about.cwd, state.project.as_deref());
        let folder = about.cwd.file_name().unwrap_or(about.cwd.as_os_str());
        let elsewhere = !state.loaded && !state.opening && writer_locked(&self.home, id);
        let state_now = match (state.state(elsewhere), below) {
            ("running", "waiting") => below,
            (own @ ("running" | "waiting"), _) | (own, "idle") => own,
            _ => below,
        };
        json!({
            "id": id,
            "title": about.title(),
            "project_id": project.map(|project| &project.id),
            "project": project.map_or_else(|| folder.to_string_lossy().into_owned(), |project| project.name.clone()),
            "cwd": about.cwd,
            "branch": about.branch,
            "worktree": worktree,
            "state": state_now,
            "model": about.model,
            "effort": about.effort,
            "access": state.access.unwrap_or_default(),
            "started_at": about.started_at,
            "updated_at": about.updated_at,
            "error": state.failed,
            "last": state.last,
            "tokens": state.usage,
            "source": about.source,
            "archived": about.archived,
        })
    }
}

/// Refuse to let Codex write in the home folder, or in one around it.
fn not_home(dir: &Path, access: Access) -> Result<()> {
    let home = std::env::home_dir().unwrap_or_default();
    let home = home.canonicalize().unwrap_or(home);
    ensure!(
        access == Access::Read || !home.starts_with(dir),
        "{} is too much to work in. Choose the folder of a project, or let Codex only read.",
        dir.display()
    );
    Ok(())
}

/// How Codex is asked for its chats: for the newest, and for those in which a word was said.
const LIST: &str = "thread/list";
const SEARCH: &str = "thread/search";

/// Whether a word is worth looking for in all that was said. One or two letters stand everywhere,
/// but can be a word in a script that has more of them.
fn is_telling(word: &str) -> bool {
    !word.is_ascii() || word.len() > 2
}

/// `text` as one value of a query.
fn encoded(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~/".contains(&b);
    let one = |b: u8| match plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    text.bytes().map(one).collect()
}

/// Settings for one thread: where its graph tools are, unless Codex starts them itself,
/// and the compaction limit, unless its project has one. The folder is named, as Codex
/// does not say which one it works in. `trusting`: with this start Codex trusts it.
fn settings(host: &dyn Host, around: &Around, trusting: bool) -> Map<String, Value> {
    let starts = host.codex_starts_graph_tools() || around.starts(GRAPH, trusting);
    let url = host.mcp_url().filter(|_| !starts);
    let url = url.map(|url| format!("{url}?repo={}", encoded(&around.dir.to_string_lossy())));
    // As a table: its level can add to it, and Codex loses one of two keys of which one is
    // the beginning of the other.
    let tools = url.map(|url| ("mcp_servers".to_string(), json!({ GRAPH: { "url": url } })));
    let limit = host.codex_options().into_iter().find(|(key, _)| key == COMPACT_LIMIT);
    let limit = limit.filter(|_| around.limit(trusting).is_none());
    tools.into_iter().chain(limit).collect()
}

/// Codex's words for a thread that somebody else writes to, or that it does not
/// have, in ours. `id` is said as it was asked for.
fn plainly(failure: Failure, id: &str) -> anyhow::Error {
    if failure.says("active writer") {
        anyhow!(ELSEWHERE)
    } else if failure.says("is archived") {
        anyhow!(ARCHIVED)
    } else if ["no rollout found", "not loaded", "not found", "invalid thread id"]
        .iter()
        .any(|words| failure.says(words))
    {
        anyhow!("there is no chat {id}")
    } else if failure.says("disallowed by requirements") || failure.says("not in the allowed set") {
        anyhow!(FORBIDDEN)
    } else if failure.says("compact") || failure.says("Compact") {
        // "cannot steer a compact turn", or "… { turn_kind: Compact }".
        anyhow!(COMPACTING)
    } else {
        failure.into()
    }
}

impl Shared {
    pub(crate) fn handle(self: &Arc<Shared>, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        self.own
            .get_or_init(|| Arc::new(Own::new(host.argus(), std::env::var_os("SHELL"))));
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        match (call.method, &path[1..]) {
            ("GET", []) => Ok(self.overview(host)),
            ("POST", []) => self.create(host, call.body),
            ("GET", ["threads"]) => self.list(host, call),
            ("GET", [id]) => self.view(host, id, call),
            ("POST", [id, "send"]) => self.send(host, id, call.body),
            ("POST", [id, "answer"]) => self.answer(host, id, call.body),
            ("POST", [id, "stop"]) => self.stop(host, id),
            ("POST", [id, "compact"]) => self.compact(host, id),
            ("POST", [id, "name"]) => self.name(host, id, call.body),
            ("POST", [id, "archive"]) => self.archive(host, id, call.body),
            ("POST", [id, "fork"]) => self.fork(host, id),
            ("POST", [id, "release"]) => self.release(host, id),
            _ => bail!("no such endpoint"),
        }
    }

    /// `GET chat`: from memory, for a page that asks every second.
    fn overview(self: &Arc<Shared>, host: &Arc<dyn Host>) -> Value {
        self.wake(host);
        let facts = self.codex.facts();
        let note = host.codex_elsewhere().or(facts.elsewhere.map(String::from));
        let mut open = self.all();
        open.retain(|chat| lock(&chat.state).open);
        // Each is looked at once: Codex can change it while the list is sorted.
        open.sort_by_cached_key(|chat| std::cmp::Reverse(lock(&chat.state).about.updated_at));
        // The projects are known only once every session was read, after a start of the
        // daemon: what Codex is must not wait for that.
        let threads: Vec<Value> = match open.is_empty() {
            true => Vec::new(),
            false => {
                let places = self.places(&**host, PLACES);
                open.iter().map(|chat| self.shown(&places, chat)).collect()
            }
        };
        json!({
            "codex": facts.codex,
            "through": note.is_none(),
            "route_note": note.unwrap_or_default(),
            "wrap": facts.wrap,
            "models": facts.models,
            "defaults": facts.defaults,
            "threads": threads,
        })
    }

    /// A chat as `Thread`.
    fn shown(&self, places: &Places, chat: &Chat) -> Value {
        let below = self.state_below(&chat.id);
        let state = lock(&chat.state);
        places.thread(&chat.id, &state.about, &state, below)
    }

    fn thread(&self, host: &dyn Host, chat: &Chat) -> Value {
        self.shown(&self.places(host, PLACES), chat)
    }

    /// The projects as they were at most `old` ago.
    fn places(&self, host: &dyn Host, old: Duration) -> Arc<Places> {
        let mut kept = lock(&self.places);
        match &*kept {
            Some((at, places)) if at.elapsed() < old => places.clone(),
            _ => {
                let places = Arc::new(Places::of(host));
                *kept = Some((Instant::now(), places.clone()));
                places
            }
        }
    }

    /// The agents that Codex started for a part of this chat's work, and theirs.
    /// They have no page of their own.
    fn below(&self, id: &str) -> Vec<Arc<Chat>> {
        let all = self.all();
        let parent = |id: &str| {
            let chat = all.iter().find(|chat| chat.id == id)?;
            lock(&chat.state).about.parent.clone()
        };
        let below = all.iter().filter(|chat| {
            let above = std::iter::successors(parent(&chat.id), |id| parent(id));
            above.take(10).any(|above| above == id)
        });
        below.cloned().collect()
    }

    fn asked_below(&self, id: &str) -> Vec<Question> {
        let mut asked = Vec::new();
        for agent in self.below(id) {
            let state = lock(&agent.state);
            let name = state.about.title();
            asked.extend(state.questions.iter().map(|question| question.of_agent(&name)));
        }
        asked
    }

    /// The commands that its agents left running. No row of the chat has them.
    fn left_below(&self, id: &str) -> Vec<Value> {
        let mut left = Vec::new();
        for agent in self.below(id) {
            let state = lock(&agent.state);
            let name = state.about.title();
            left.extend(state.left().map(|command| json!({ "agent": name, "command": command })));
        }
        left
    }

    /// `waiting` when one of them waits for an answer, `running` when one works.
    fn state_below(&self, id: &str) -> &'static str {
        let below = self.below(id);
        let states = below.iter().map(|chat| lock(&chat.state).state(false));
        let order = ["waiting", "running"];
        let first = states
            .filter_map(|state| order.iter().position(|one| *one == state))
            .min();
        first.map_or("idle", |first| order[first])
    }

    /// Nothing goes on in the chat, nor in what works for it.
    fn quiet(&self, chat: &Chat) -> bool {
        lock(&chat.state).quiet() && self.state_below(&chat.id) == "idle"
    }

    /// The chat and the agents that work for it.
    pub(crate) fn with_below(&self, chat: &Arc<Chat>) -> Vec<Arc<Chat>> {
        let below = self.below(&chat.id);
        std::iter::once(chat.clone()).chain(below).collect()
    }

    fn list(self: &Arc<Shared>, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        // One project, or several with commas between them: a folder and the repositories in it.
        let project = call.param("project").filter(|id| !id.is_empty());
        let search = call.param("search").map(|text| text.trim().to_string());
        let search = search.filter(|text| !text.is_empty());
        let archived = call.param("archived").is_some_and(|value| value == "1");
        let mut next = json!(call.param("cursor").filter(|cursor| !cursor.is_empty()));
        let places = self.places(&**host, PLACES);
        let is_asked = |id: &str| match &project {
            Some(ids) => ids.split(',').any(|one| one == id),
            None => true,
        };
        if let Some(ids) = &project {
            // One of several may have gone meanwhile: the others have their chats all the same.
            let known = places.projects.iter().any(|project| is_asked(&project.id));
            ensure!(known, "there is no project {ids}");
        }
        let server = self.server(host, Why::Look)?;
        let ask = |how: &str, next: &Value, word: Option<&str>, has_names: bool| {
            let some = project.is_none() && search.is_some() == word.is_some();
            let mut ask = json!({
                "cursor": next, "limit": if some { PAGE } else { 2 * PAGE }, "sortKey": "updated_at",
                "sortDirection": "desc", "archived": archived, "searchTerm": word,
            });
            if how == LIST && search.is_some() && has_names {
                // For a word Codex opens every file else, though its database has the names.
                ask["useStateDbOnly"] = json!(true);
            }
            server.ask(how, ask, READ)
        };
        let take = |threads: &mut Vec<Value>, page: &Value, is_wanted: &dyn Fn(&About) -> bool| {
            for row in page["data"].as_array().into_iter().flatten() {
                // Beside one that was found stand the words around what was looked for.
                let thread = row.get("thread").unwrap_or(row);
                let about = About::of(thread);
                let id = thread["id"].as_str().unwrap_or("");
                let of = places.find(&about.cwd, None).0.map(|project| &project.id);
                let is_new = threads.iter().all(|known| known["id"] != id);
                if is_new && of.map_or(project.is_none(), |id| is_asked(id)) && is_wanted(&about) {
                    threads.push(self.listed(&places, id, about));
                }
            }
        };
        let (mut threads, mut how, mut has_names) = (Vec::new(), LIST, true);
        let word = search.as_deref().map(str::to_lowercase);
        // Codex finds a word in what was said however it is written, but not in the names. There
        // it looks only for the very letters, so they are read here.
        if let Some(word) = word.as_deref().filter(|_| next.is_null()) {
            let (mut names, until) = (Value::Null, Instant::now() + NAMES);
            for _ in 0..NAMES_PAGES {
                let Ok(page) = ask(LIST, &names, None, true) else {
                    // The database cannot be read. What was said is searched all the same.
                    has_names = false;
                    break;
                };
                take(&mut threads, &page, &|about| about.is_named(word));
                names = page["nextCursor"].clone();
                if names.is_null() || threads.len() >= NAMED || Instant::now() >= until {
                    break;
                }
            }
        }
        if search.as_deref().is_some_and(is_telling) {
            how = SEARCH;
        }
        let until = Instant::now() + FIND;
        let is_said = |about: &About| {
            let (Some(file), Some(word)) = (&about.file, &word) else {
                return true;
            };
            Instant::now() >= until || about.is_named(word) || stored::is_said(file, word).unwrap_or(true)
        };
        // A shorter word stands everywhere: only the names were looked at.
        let pages = if how == LIST && word.is_some() && has_names && next.is_null() {
            0
        } else {
            PAGES
        };
        for _ in 0..pages {
            let mut page = ask(how, &next, search.as_deref(), has_names);
            if page.is_err() && how == SEARCH {
                // It is older than that, or has too many chats to read them all in time.
                how = LIST;
                page = ask(how, &next, search.as_deref(), has_names);
            }
            let page = page?;
            take(&mut threads, &page, &|about| how != SEARCH || is_said(about));
            next = page["nextCursor"].clone();
            let late = how == SEARCH && Instant::now() >= until;
            if next.is_null() || threads.len() >= PAGE || late {
                break;
            }
        }
        if search.is_some() {
            threads.sort_by_key(|thread| Reverse(thread["updated_at"].as_i64()));
        }
        Ok(json!({ "threads": threads, "next": next }))
    }

    /// A thread of Codex's list, with what is known here or in its file.
    fn listed(&self, places: &Places, id: &str, about: About) -> Value {
        if let Some(chat) = self.chat(id) {
            let below = self.state_below(id);
            let state = lock(&chat.state);
            let about = if state.open { &state.about } else { &about };
            return places.thread(id, about, &state, below);
        }
        let mut state = State::new(self.own());
        if let Some(file) = &about.file {
            let tail = self.tail(file);
            (state.access, state.usage, state.last) =
                (tail.access, tail.usage, one_line(&tail.last, thread::TITLE_MAX));
        }
        places.thread(id, &about, &state, "idle")
    }

    /// The end of a thread's file, read once for each change of it.
    fn tail(&self, file: &Path) -> Tail {
        let stamp = stored::stamp(file);
        if let Some((known, tail)) = lock(&self.tails).get(file) {
            if Some(*known) == stamp {
                return tail.clone();
            }
        }
        let tail = stored::tail(file, stored::FOR_A_LIST);
        let tail = Tail {
            turns: Default::default(),
            ..tail
        };
        if let Some(stamp) = stamp {
            let mut tails = lock(&self.tails);
            if tails.len() >= TAILS {
                tails.clear();
            }
            tails.insert(file.to_path_buf(), (stamp, tail.clone()));
        }
        tail
    }

    fn view(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, call: &Call) -> Result<Value> {
        let chat = self.look(host, id)?;
        let mut thread = self.thread(&**host, &chat);
        let own = lock(&chat.state).limit;
        if let Some(limit) = own {
            thread["compact_limit"] = json!(limit);
        }
        let mut questions = lock(&chat.state).questions.clone();
        questions.extend(self.asked_below(id));
        let left = self.left_below(id);
        let state = lock(&chat.state);
        let same = call.param("epoch").is_none_or(|epoch| epoch == state.epoch);
        let after = call.param("after").filter(|_| same);
        let after = after.and_then(|after| after.parse().ok()).unwrap_or(0);
        Ok(json!({
            "thread": thread,
            "items": state.rows_after(after),
            "rev": state.rev,
            "epoch": state.epoch,
            "questions": questions,
            "left": left,
            "plan": state.plan,
            "older": state.older,
        }))
    }

    /// The chat with this id as it is now. One that is not open here is read
    /// again when its file has changed; Codex does not open it for that.
    fn look(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str) -> Result<Arc<Chat>> {
        let chat = self.chat(id).unwrap_or_else(|| Arc::new(Chat::new(id, self.own())));
        {
            let mut state = lock(&chat.state);
            state.seen = Instant::now();
            if !state.stale() {
                return Ok(chat.clone());
            }
        }
        let _one = lock(&chat.reading);
        if !lock(&chat.state).stale() {
            return Ok(chat.clone());
        }
        let server = match self.server(host, Why::Look) {
            Ok(server) => server,
            // What is known here is better than nothing.
            Err(_) if self.chat(id).is_some() => return Ok(chat.clone()),
            Err(e) => return Err(e),
        };
        let began = Instant::now();
        let read = server.ask("thread/read", json!({ "threadId": id }), READ);
        let thread = read.map_err(|failure| plainly(failure, id))?["thread"].take();
        let about = About::of(&thread);
        // Before the turns: what comes in between is read the next time.
        let stamp = about.file.as_deref().and_then(stored::stamp);
        let file = about.file.as_deref();
        let tail = file.map(|file| stored::tail_with_level(file, stored::FOR_A_CHAT));
        let tail = tail.unwrap_or_default();
        let (turns, older) = stored::turns(&server, id).map_err(|failure| plainly(failure, id))?;
        let rows = rows(&turns, &about, &self.own(), &tail, &self.codex.names());
        let config = config(&server, &about.cwd).unwrap_or_default();
        let kept = self.add(chat.clone());
        let mut state = lock(&kept.state);
        // Opened here meanwhile: Codex says all of it by itself.
        if state.stale() {
            state.about = about;
            state.limit = Around::of(config).limit(false);
            // What is known here stays until somebody goes on elsewhere: by its file it can
            // look like another level.
            if state.access.is_none() || !state.knows(&tail.turn) {
                state.access = tail.access.or(state.access);
            }
            state.usage = tail.usage.or(state.usage);
            state.take_over(rows, older);
            // A long file takes a while to read. Reading it is not all Codex does.
            state.was_read(stamp, began.elapsed() * 4);
        }
        drop(state);
        Ok(kept)
    }

    fn create(self: &Arc<Shared>, host: &Arc<dyn Host>, body: &Value) -> Result<Value> {
        let new: New = read(body)?;
        let message = Message::of(self, new.body)?;
        let access = message.access.unwrap_or(Access::Work);
        let places = self.places(&**host, Duration::ZERO);
        let given = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        let (folder, project) = match (given(new.project_id), given(new.folder)) {
            (Some(id), _) => {
                let project = places.projects.iter().find(|project| project.id == id);
                let project = project.ok_or_else(|| anyhow!("there is no project {id}"))?;
                (project.root.clone(), Some(project))
            }
            (None, Some(folder)) => {
                let folder = PathBuf::from(folder);
                ensure!(
                    folder.is_absolute() && folder.is_dir(),
                    "there is no folder {}",
                    folder.display()
                );
                let folder = folder.canonicalize()?;
                let project = places.find(&folder, None).0;
                (folder, project)
            }
            (None, None) => bail!("say where Codex works: `project_id` or `folder`"),
        };
        ensure!(folder.is_dir(), "the folder {} is gone", folder.display());
        not_home(&folder, access)?;
        let server = self.signed_in(host)?;
        let ask_first = |dir: &Path| -> Result<Around> {
            let around = around(&**host, &server, dir)?;
            access.ask_first(&around, new.trust)?;
            Ok(around)
        };
        let mut around = ask_first(&folder)?;
        let mut tree = None;
        let dir = match given(new.place).as_deref() {
            None | Some("folder") => folder.clone(),
            Some("new_worktree") => {
                let project = project.filter(|project| project.git);
                let project = project.ok_or_else(|| anyhow!("a worktree needs a project with git"))?;
                let branch = new.branch.unwrap_or_default();
                let made = checkout::add_worktree(project, &host.data_dir(), "chat", &message.text, branch.trim())?;
                // Its branch can have other settings than the project's folder.
                around = ask_first(&made.path).inspect_err(|_| checkout::take_back(project, &made))?;
                tree.insert((project, made)).1.path.clone()
            }
            Some(_) => bail!("`place` must be folder or new_worktree"),
        };
        // Each new try would leave one more. But only after a no of Codex: when its answer is
        // late, or it ended before that, it may have worked there.
        let take_back = |e: &anyhow::Error| match (&tree, e.downcast_ref()) {
            (_, Some(Failure::Late | Failure::Gone)) | (None, _) => {}
            (Some((project, made)), _) => checkout::take_back(project, made),
        };
        host.prepare(project.map_or(&folder, |project| &project.root));
        let trusted = new.trust == Some(true);
        let trusting = access.makes_trust(&around, trusted);
        let limit = around.limit(trusting);
        let mut config = settings(&**host, &around, trusting);
        if let Some(effort) = &message.effort {
            config.insert("model_reasoning_effort".to_string(), json!(effort));
        }
        let mut ask = json!({ "cwd": dir, "config": config });
        if let Some(model) = &message.model {
            ask["model"] = json!(model);
        }
        let first = access.of_start(&around, trusted, &mut ask);
        let started = server.ask("thread/start", ask, OPEN).map_err(anyhow::Error::from);
        let chat = started.and_then(|mut started| {
            if first.is_some() {
                // It may write as soon as it has something to do.
                started["sandbox"]["type"] = json!("workspaceWrite");
            }
            self.opened(&server, &started, access, limit)
        });
        let chat = chat.inspect_err(take_back)?;
        {
            let mut state = lock(&chat.state);
            state.project = project.map(|project| project.id.clone());
        }
        let _one = lock(&chat.gate);
        if let Err(e) = self.begin(&server, &chat, &message, first.map(|rights| (access, rights))) {
            // Codex can still go on with it after a late answer.
            if !matches!(e.downcast_ref(), Some(Failure::Late)) {
                self.give_back(&server, &chat.id);
            }
            take_back(&e);
            return Err(e);
        }
        Ok(self.thread(&**host, &chat))
    }

    /// Have Codex close a thread that it opened in vain, and forget it.
    fn give_back(&self, server: &Server, id: &str) {
        let _ = server.ask("thread/unsubscribe", json!({ "threadId": id }), ASK);
        self.drop_chat(id);
    }

    /// Take in a thread that Codex has just started, opened or copied for us with
    /// this access. `limit`: its project's own.
    fn opened(&self, server: &Server, answer: &Value, access: Access, limit: Option<u64>) -> Result<Arc<Chat>> {
        let thread = &answer["thread"];
        let id = thread["id"].as_str().filter(|id| !id.is_empty());
        let id = id.ok_or_else(|| anyhow!("Codex did not say which chat it opened. Try again."))?;
        let (access, other) = access.given(answer).inspect_err(|_| self.give_back(server, id))?;
        let chat = self.chat_or_new(id);
        let mut about = About::of(thread);
        if about.branch.is_empty() {
            // Codex stores it a moment after the start.
            about.branch = branch_of(&about.cwd);
        }
        let text = |key: &str| answer[key].as_str().unwrap_or("").to_string();
        (about.model, about.effort) = (text("model"), text("reasoningEffort"));
        let mut state = lock(&chat.state);
        about.file = about.file.take().or(state.about.file.take());
        state.about = about;
        (state.access, state.limit) = (Some(access), limit);
        state.opened();
        if let Some(other) = other {
            state.note(&format!("access/{other}"), other);
        }
        drop(state);
        Ok(chat)
    }

    /// Start a turn with the message. `access` goes with it when it changes, in the
    /// words of Codex.
    fn begin(&self, server: &Server, chat: &Chat, message: &Message, access: Option<(Access, Value)>) -> Result<()> {
        let mut ask = json!({ "threadId": chat.id, "input": message.input(), "clientUserMessageId": message.id });
        let (model, effort) = {
            let state = lock(&chat.state);
            let other = |picked: &Option<String>, now: &str| picked.clone().filter(|picked| picked != now);
            (
                other(&message.model, &state.about.model),
                other(&message.effort, &state.about.effort),
            )
        };
        if let Some(model) = &model {
            ask["model"] = json!(model);
        }
        if let Some(effort) = &effort {
            ask["effort"] = json!(effort);
        }
        for (key, value) in access.iter().filter_map(|(_, rights)| rights.as_object()).flatten() {
            ask[key] = value.clone();
        }
        // It can go on with the message long before it answers.
        let begun = || lock(&chat.state).has_read(&message.id);
        let started = match server.ask_while("turn/start", ask, OPEN, &|| !begun()) {
            Err(Failure::Late) if begun() => Value::Null,
            started => started.map_err(|failure| plainly(failure, &chat.id))?,
        };
        let mut state = lock(&chat.state);
        // Else Codex ended right after its answer, and this turn with it.
        ensure!(state.loaded, Failure::Gone);
        state.about.model = model.unwrap_or(std::mem::take(&mut state.about.model));
        state.about.effort = effort.unwrap_or(std::mem::take(&mut state.about.effort));
        if let Some((access, _)) = access {
            state.access = Some(access);
        }
        state.begin(started["turn"]["id"].as_str().unwrap_or(""));
        state.sent(&message.id, &message.text, &message.images);
        Ok(())
    }

    fn send(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, body: &Value) -> Result<Value> {
        let message = Message::of(self, read(body)?)?;
        let chat = self.look(host, id)?;
        let _one = lock(&chat.gate);
        let server = self.signed_in(host)?;
        {
            // The turn that runs keeps its level, also for what is said now.
            let state = lock(&chat.state);
            let is_other = message
                .access
                .is_some_and(|access| access != state.access.unwrap_or_default());
            ensure!(state.turn.is_none() || !is_other, RUNNING);
        }
        if !self.steer(&server, &chat, &message)? {
            let (now, dir) = {
                let state = lock(&chat.state);
                (state.access.unwrap_or_default(), state.about.cwd.clone())
            };
            let access = message.access.unwrap_or(now);
            // One that began elsewhere can have more than it would get here, and may have less.
            if access > now || (access != now && access == Access::Work) {
                not_home(&dir, access)?;
            }
            // One that is opened now gets its access with that.
            let mut change = None;
            if self.open(&**host, &server, &chat, access)? && access != now {
                let around = around(&**host, &server, &dir)?;
                self.meet_open(&server)?;
                ensure!(self.quiet(&chat), RUNNING);
                let is_apart = now.is_apart(&around) || access.is_apart(&around);
                // What was allowed for the rest of the chat was allowed on the level it had.
                let is_less = access < now && self.with_below(&chat).iter().any(|chat| lock(&chat.state).allowed);
                if is_apart || is_less || !self.all_take(&server, &chat, access, &around) {
                    self.close_threads(&server, self.with_below(&chat))?;
                    self.open(&**host, &server, &chat, access)?;
                } else {
                    change = Some((access, access.of_turn(&around)));
                }
            }
            self.share_agents(&**host, &server, &chat, access)?;
            self.begin(&server, &chat, &message, change)?;
        }
        Ok(self.thread(&**host, &chat))
    }

    /// Have the agents of a chat take this level, from their next turn on; false when one keeps
    /// the rights it was started with. Only an older one takes others. A newer one has the same
    /// ones again when Codex closed it meanwhile, as long as it has the chat itself open (0.180.0;
    /// 0.160.0 gave it those of the chat).
    fn all_take(&self, server: &Server, chat: &Chat, access: Access, around: &Around) -> bool {
        let since = lock(&chat.state).since;
        self.below(&chat.id).iter().all(|agent| {
            let kept = {
                let mut state = lock(&agent.state);
                state.level = None;
                (!state.loaded).then_some(!state.is_older && state.closed > since)
            };
            kept.map_or_else(|| takes(server, agent, access.of_turn(around)), |kept| !kept)
        })
    }

    /// Have older agents go on with this level. One keeps the rights it was started with as long as
    /// its thread is open, also when the model gives it more to do. It takes others meanwhile, from
    /// its next turn on. For a level that no turn can have it is closed, unless it works: Codex
    /// opens it again with those of its chat.
    fn give(&self, server: &Server, mut agents: Vec<Arc<Chat>>, access: Access, around: &Around) -> Result<()> {
        let is_apart = access.is_apart(around);
        agents.retain(|agent| {
            let rests = {
                let mut state = lock(&agent.state);
                state.level = None;
                state.quiet()
            };
            let given = !(is_apart && rests) && takes(server, agent, access.of_turn(around));
            rests && !given
        });
        self.close_threads(server, agents)
    }

    /// A model gives work to an older agent by its id. That stands in what a copy has in common
    /// with the chat it was copied from, so each of them finds those of the other: they go on
    /// with the level of the chat that goes on. While another one works they get no more than
    /// both have.
    fn share_agents(&self, host: &dyn Host, server: &Server, chat: &Arc<Chat>, mut access: Access) -> Result<()> {
        let is_agent = |chat: &Arc<Chat>| lock(&chat.state).about.parent.is_some();
        let is_copy = lock(&chat.state).about.copied.is_some();
        if !is_copy && self.family(chat).iter().all(is_agent) {
            return Ok(());
        }
        self.know_origin(server, chat)?;
        self.meet_open(server)?;
        let (mut agents, others): (Vec<_>, Vec<_>) = self.family(chat).into_iter().partition(is_agent);
        let own = access;
        let mark = |chat: &Arc<Chat>, mixed: bool| {
            let all = self.with_below(chat);
            all.iter().for_each(|chat| lock(&chat.state).mixed = mixed);
        };
        mark(chat, false);
        for other in others {
            let level = {
                let state = lock(&other.state);
                state.turn.as_ref().map(|_| state.access)
            };
            if let Some(level) = level.filter(|level| *level != Some(own)) {
                access = access.min(level.unwrap_or_default()).min(Access::Ask);
                mark(&other, true);
                mark(chat, true);
            }
        }
        // Those of newer models take no orders from here, and only from their own chat.
        agents.retain(|agent| lock(&agent.state).loaded && takes(server, agent, json!({})));
        if agents.is_empty() {
            return Ok(());
        }
        let dir = lock(&chat.state).about.cwd.clone();
        let around = around(host, server, &dir)?;
        if access == Access::Read {
            // Opened once more it would take another of the few places that Codex has for agents.
            // On the other levels Codex's settings count too, and those can have changed since.
            agents.retain(|agent| lock(&agent.state).level != Some(access));
        }
        self.give(server, agents, access, &around)
    }

    /// Know which chat this one was copied from, and that one, back to the first. Maybe nobody
    /// has opened those in between here.
    fn know_origin(&self, server: &Server, chat: &Chat) -> Result<()> {
        let read = |chat: Arc<Chat>| {
            let about = lock(&chat.state).about.clone();
            (!about.cwd.as_os_str().is_empty()).then_some(about.copied)
        };
        let mut next = lock(&chat.state).about.copied.clone();
        lock(&self.origins).insert(chat.id.clone(), next.clone());
        for _ in 0..COPIES {
            let Some(id) = next.take() else { break };
            // Codex answers only when it has opened or copied that one, which can take long.
            let known = lock(&self.origins).get(&id).cloned();
            next = match known.or_else(|| self.chat(&id).and_then(read)) {
                Some(from) => from,
                None => match server.ask("thread/read", json!({ "threadId": id }), READ) {
                    Ok(read) => About::of(&read["thread"]).copied,
                    // It is gone, and with it what it was copied from.
                    Err(Failure::Refused(_)) => break,
                    Err(failure) => return Err(failure.into()),
                },
            };
            // That chat is forgotten when nobody uses it, and this must not be.
            lock(&self.origins).insert(id, next.clone());
        }
        Ok(())
    }

    /// All others that began in the same chat: the one that this is a copy of, more copies, and
    /// the agents of each.
    fn family(&self, chat: &Chat) -> Vec<Arc<Chat>> {
        let mut all = self.all();
        let before = |id: &String| {
            let known = self.chat(id).and_then(|chat| {
                let state = lock(&chat.state);
                state.about.parent.clone().or_else(|| state.about.copied.clone())
            });
            known.or_else(|| lock(&self.origins).get(id).cloned().flatten())
        };
        let first = |id: &str| std::iter::successors(Some(id.to_string()), before).take(COPIES).last();
        let own = first(&chat.id);
        all.retain(|other| other.id != chat.id && first(&other.id) == own);
        all
    }

    /// Send the message into the turn that runs; false when none does.
    fn steer(&self, server: &Server, chat: &Chat, message: &Message) -> Result<bool> {
        let Some(turn) = lock(&chat.state).turn.as_ref().map(|turn| turn.id.clone()) else {
            return Ok(false);
        };
        let ask = json!({
            "threadId": chat.id, "expectedTurnId": turn, "input": message.input(), "clientUserMessageId": message.id,
        });
        match server.ask("turn/steer", ask, ASK) {
            Ok(_) => {
                lock(&chat.state).sent(&message.id, &message.text, &message.images);
                Ok(true)
            }
            // It ended just now. What Codex says of its end comes first.
            Err(failure) if failure.says("active turn") => {
                self.wait(|| lock(&chat.state).turn.as_ref().is_none_or(|now| now.id != turn));
                Ok(false)
            }
            Err(failure) => Err(plainly(failure, &chat.id)),
        }
    }

    /// Open the thread in Codex's server, so that it can go on; true when it was
    /// open already.
    fn open(&self, host: &dyn Host, server: &Server, chat: &Chat, access: Access) -> Result<bool> {
        let (loaded, about) = {
            let state = lock(&chat.state);
            (state.loaded, state.about.clone())
        };
        if loaded {
            return Ok(true);
        }
        ensure!(!about.archived, ARCHIVED);
        let dir = &about.cwd;
        ensure!(dir.is_dir(), "The folder of this chat is gone: {}", dir.display());
        // Without a model: Codex goes on with the chat's own.
        let around = around(host, server, dir)?;
        let limit = around.limit(false);
        let mut ask = json!({ "threadId": chat.id, "excludeTurns": true, "config": settings(host, &around, false) });
        access.of_thread(&around, &mut ask);
        let until = Instant::now() + SETTLE;
        lock(&chat.state).opening = true;
        let answer = loop {
            match server.ask("thread/resume", ask.clone(), OPEN) {
                Err(failure) if failure.says("closing") && Instant::now() < until => std::thread::sleep(10 * STEP),
                answer => break answer,
            }
        };
        lock(&chat.state).opening = false;
        let answer = answer.map_err(|failure| plainly(failure, &chat.id))?;
        self.opened(server, &answer, access, limit)?;
        Ok(false)
    }

    fn answer(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, body: &Value) -> Result<Value> {
        let asked = body["question"].as_str().unwrap_or("");
        let has = |chat: &Chat| lock(&chat.state).questions.iter().any(|question| question.id == asked);
        let gone = || anyhow!("This question is not open any more.");
        let chat = self.chat(id).ok_or_else(gone)?;
        let mut open = vec![chat.clone()];
        if !has(&chat) && self.asked_below(id).iter().any(|question| question.id == asked) {
            open = self.all();
        }
        let holder = open.into_iter().find(|chat| has(chat)).ok_or_else(gone)?;
        let server = self.server(host, Why::Look)?;
        let mut state = lock(&holder.state);
        let at = state.questions.iter().position(|question| question.id == asked);
        let at = at.ok_or_else(gone)?;
        let answer = state.questions[at].answer(body)?;
        // Taken out at once: a second click finds nothing to say yes to.
        let question = state.questions.remove(at);
        state.allowed |= question.is_for_the_chat(body);
        state.changed();
        server.answer(&question.asked, &answer);
        // To an MCP server Codex says no and goes on, whichever no it was.
        let stops = question.kind == "mcp" && answer["action"] == "cancel";
        let turn = state.turn.as_ref().map(|turn| turn.id.clone()).filter(|_| stops);
        drop(state);
        if let Some(turn) = turn {
            self.interrupt(&server, &holder, &turn)?;
            self.end_commands(&server, &holder, Some(&turn));
        }
        Ok(self.thread(&**host, &chat))
    }

    /// Stop what goes on: the turns, with the commands they began. When only
    /// commands of earlier turns are left, those.
    fn stop(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str) -> Result<Value> {
        let chat = self.look(host, id)?;
        // The chat first: it must not go on with what its agents leave.
        let mut all = self.with_below(&chat);
        all.retain(|chat| !lock(&chat.state).rests());
        if all.is_empty() {
            return Ok(self.thread(&**host, &chat));
        }
        let server = self.server(host, Why::Act)?;
        let mut turns = running(all);
        if turns.is_empty() {
            self.end_left(&server, &chat);
        }
        let (mut stopped, mut done) = (Vec::new(), Ok(()));
        for _ in 0..AGAIN {
            for (chat, turn) in turns {
                match self.interrupt(&server, &chat, &turn) {
                    Ok(()) => {
                        self.end_commands(&server, &chat, Some(&turn));
                        stopped.push((chat, turn));
                    }
                    // One that cannot be stopped keeps none of the others going.
                    failed => done = done.and(failed),
                }
            }
            // An agent can start another one until it is stopped itself.
            turns = running(self.below(id));
            if done.is_err() {
                break;
            }
        }
        if !stopped.is_empty() {
            self.stop_late(server.kept(), chat.clone(), stopped);
        }
        done?;
        Ok(self.thread(&**host, &chat))
    }

    /// What Codex was about to begin when a turn was stopped it begins all the same, after
    /// it has said that the turn is over. End that too. Nobody waits for this.
    fn stop_late(self: &Arc<Shared>, server: Arc<Server>, chat: Arc<Chat>, mut stopped: Vec<(Arc<Chat>, String)>) {
        let shared = self.clone();
        let over = lock(&chat.state).over.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + LATE;
            while Instant::now() < until && !server.is_gone() {
                std::thread::sleep(LOOK);
                // An agent of the next message is wanted.
                let next = {
                    let state = lock(&chat.state);
                    state.turn.is_some() || state.over != over
                };
                let agents = if next { Vec::new() } else { shared.below(&chat.id) };
                for (agent, turn) in running(agents) {
                    if shared.interrupt(&server, &agent, &turn).is_ok() {
                        stopped.push((agent, turn));
                    }
                }
                for (chat, turn) in &stopped {
                    for (item, process) in processes(&server, chat).unwrap_or_default() {
                        let row = lock(&chat.state).row(turn, &item).map(|row| row.key.clone());
                        if let Some(key) = row {
                            shared.end_command(&server, chat, &key, &process);
                        }
                    }
                }
            }
        });
    }

    /// End the commands that earlier turns of the chat and of its agents left. One
    /// that ended with the chat instead would look like one that failed.
    fn end_left(&self, server: &Server, chat: &Arc<Chat>) {
        for chat in self.with_below(chat) {
            self.end_commands(server, &chat, None);
        }
    }

    /// Codex leaves the commands of a turn running when the turn is stopped. One
    /// that it does not end goes on, and its row says so.
    fn end_commands(&self, server: &Server, chat: &Chat, turn: Option<&str>) {
        let commands = lock(&chat.state).commands(turn);
        let is_unnamed = commands.iter().any(|(_, process)| process.is_empty());
        let run = is_unnamed.then(|| processes(server, chat)).flatten();
        for (key, process) in commands {
            let process = match &run {
                _ if !process.is_empty() => Some(process),
                Some(run) => run
                    .iter()
                    .find(|(item, _)| is_of(&key, item))
                    .map(|(_, process)| process.clone()),
                // Nobody knows what became of it.
                None => continue,
            };
            match process {
                Some(process) => self.end_command(server, chat, &key, &process),
                // It never began, or it is over: nobody said yes to it.
                None => lock(&chat.state).command_over(&key),
            }
        }
    }

    fn end_command(&self, server: &Server, chat: &Chat, key: &str, process: &str) {
        let ask = json!({ "threadId": chat.id, "processId": process });
        if server.ask("thread/backgroundTerminals/terminate", ask, ASK).is_ok() {
            lock(&chat.state).command_over(key);
        }
    }

    /// Codex says by itself when a command ends, but not when one never began,
    /// because nobody said yes to it before its turn was over.
    fn check_commands(&self, server: &Server, chat: &Chat) {
        let commands = {
            let state = lock(&chat.state);
            if state.quiet() {
                state.commands(None)
            } else {
                Vec::new()
            }
        };
        if commands.is_empty() {
            return;
        }
        let Some(run) = processes(server, chat) else { return };
        for (key, process) in commands {
            if !run.iter().any(|(item, runs)| *runs == process || is_of(&key, item)) {
                lock(&chat.state).command_over(&key);
            }
        }
    }

    fn interrupt(&self, server: &Server, chat: &Chat, turn: &str) -> Result<()> {
        // Codex answers when the turn is over, and never when it was over before.
        let runs = || lock(&chat.state).turn.as_ref().is_some_and(|now| now.id == turn);
        let ask = json!({ "threadId": chat.id, "turnId": turn });
        match server.ask_while("turn/interrupt", ask, STOP, &runs) {
            Err(failure) if !IS_OVER.iter().any(|words| failure.says(words)) && runs() => Err(failure.into()),
            _ => {
                self.wait(|| !runs());
                Ok(())
            }
        }
    }

    /// Wait until what Codex says by itself has come as well.
    fn wait(&self, until: impl Fn() -> bool) {
        let end = Instant::now() + SETTLE;
        while !until() && Instant::now() < end {
            std::thread::sleep(STEP);
        }
    }

    fn compact(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str) -> Result<Value> {
        let chat = self.look(host, id)?;
        let _one = lock(&chat.gate);
        // Codex would drop the turn for it.
        ensure!(self.quiet(&chat), RUNNING);
        let server = self.signed_in(host)?;
        let access = lock(&chat.state).access.unwrap_or_default();
        self.open(&**host, &server, &chat, access)?;
        let over = lock(&chat.state).over.clone();
        let asked = server.ask("thread/compact/start", json!({ "threadId": id }), ASK);
        asked.map_err(|failure| plainly(failure, id))?;
        // The turn of the summary, in which Codex takes no message. Of a chat that was
        // opened only now it says other things first.
        self.wait(|| {
            let state = lock(&chat.state);
            state.turn.is_some() || state.over != over
        });
        Ok(self.thread(&**host, &chat))
    }

    fn name(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, body: &Value) -> Result<Value> {
        let title = one_line(body["title"].as_str().unwrap_or(""), thread::TITLE_MAX);
        ensure!(!title.is_empty(), "give the chat a name");
        let chat = self.look(host, id)?;
        ensure!(!lock(&chat.state).about.archived, ARCHIVED);
        let server = self.server(host, Why::Act)?;
        let named = server.ask("thread/name/set", json!({ "threadId": id, "name": title }), ASK);
        named.map_err(|failure| plainly(failure, id))?;
        lock(&chat.state).named(&title);
        Ok(self.thread(&**host, &chat))
    }

    fn archive(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, body: &Value) -> Result<Value> {
        let archived = body["archived"].as_bool();
        let archived = archived.ok_or_else(|| anyhow!("say `archived`: true or false"))?;
        let chat = self.look(host, id)?;
        let _one = lock(&chat.gate);
        ensure!(self.quiet(&chat), RUNNING);
        ensure!(!archived || !self.lends(&chat), LENT);
        if lock(&chat.state).about.archived != archived {
            let server = self.server(host, Why::Act)?;
            self.end_left(&server, &chat);
            let method = if archived { "thread/archive" } else { "thread/unarchive" };
            let done = server.ask(method, json!({ "threadId": id }), READ);
            done.map_err(|failure| match failure.says("active writer") {
                true => anyhow!("This chat is open in another Codex. Close it there first."),
                false => plainly(failure, id),
            })?;
            lock(&chat.state).archived(archived);
        }
        Ok(self.thread(&**host, &chat))
    }

    /// Whether an agent that this chat opened works for a copy of it by now. Codex would put it
    /// away together with this chat.
    fn lends(&self, chat: &Chat) -> bool {
        let above = |id: &String| {
            let agent = self.chat(id)?;
            let state = lock(&agent.state);
            state.under.clone().or_else(|| state.about.parent.clone())
        };
        let mut agents = self.family(chat).into_iter().filter(|agent| {
            let state = lock(&agent.state);
            state.about.parent.is_some() && !state.quiet()
        });
        agents.any(|agent| {
            let mut all = std::iter::successors(Some(agent.id.clone()), above).take(COPIES);
            all.any(|id| id == chat.id)
        })
    }

    fn fork(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str) -> Result<Value> {
        let chat = self.look(host, id)?;
        let (about, access, project) = {
            let state = lock(&chat.state);
            (
                state.about.clone(),
                state.access.unwrap_or_default(),
                state.project.clone(),
            )
        };
        let dir = &about.cwd;
        ensure!(dir.is_dir(), "The folder of this chat is gone: {}", dir.display());
        let server = self.signed_in(host)?;
        // A copy has neither the model nor the level by itself.
        let around = around(&**host, &server, dir)?;
        let limit = around.limit(false);
        let mut config = settings(&**host, &around, false);
        if !about.effort.is_empty() {
            config.insert("model_reasoning_effort".to_string(), json!(about.effort));
        }
        let mut ask = json!({ "threadId": id, "excludeTurns": true, "cwd": dir, "config": config });
        if !about.model.is_empty() {
            ask["model"] = json!(about.model);
        }
        access.of_thread(&around, &mut ask);
        let copied = server.ask("thread/fork", ask, OPEN);
        let copy = self.opened(&server, &copied.map_err(|failure| plainly(failure, id))?, access, limit)?;
        // A name that the user gave goes with a copy. Without one Codex would call it by its
        // own first message, and by nothing before that.
        let title = about.title();
        let ask = json!({ "threadId": copy.id, "name": title });
        let is_set = about.is_unnamed() && server.ask("thread/name/set", ask, ASK).is_ok();
        let (turns, older) = stored::turns(&server, &copy.id)?;
        let mut state = lock(&copy.state);
        state.project = project;
        match is_set {
            true => state.named(&title),
            false => state.about.preview = title,
        }
        let rows = rows(&turns, &state.about, &state.own, &Tail::default(), &self.codex.names());
        state.take_over(rows, older);
        drop(state);
        Ok(self.thread(&**host, &copy))
    }

    fn release(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str) -> Result<Value> {
        let chat = self.look(host, id)?;
        let _one = lock(&chat.gate);
        ensure!(self.quiet(&chat), RUNNING);
        if lock(&chat.state).loaded {
            let server = self.server(host, Why::Act)?;
            self.let_go(&server, &chat)?;
        }
        lock(&chat.state).open = false;
        Ok(self.thread(&**host, &chat))
    }

    /// Have Codex's server close the thread, and those of its agents. The caller
    /// holds the chat's gate.
    fn let_go(&self, server: &Server, chat: &Arc<Chat>) -> Result<()> {
        self.meet_open(server)?;
        self.close_threads(server, self.with_below(chat))
    }

    /// Know every agent that Codex's server has open, and whose it is. Codex opens one again
    /// when something is said to it, and with it those that work for it. It names only the
    /// one that was spoken to, and does not say that any of them is open.
    fn meet_open(&self, server: &Server) -> Result<()> {
        let is_known = |chat: Arc<Chat>| {
            let state = lock(&chat.state);
            state.open || state.about.parent.is_some()
        };
        let open = server.ask("thread/loaded/list", json!({}), ASK)?;
        for id in open["data"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            // Its thread says whose an agent is, and so does the thread of that one.
            let mut next = Some(id.to_string());
            while let Some(id) = next.take().filter(|id| !self.chat(id).is_some_and(is_known)) {
                let thread = server.ask("thread/read", json!({ "threadId": id }), READ)?;
                let about = About::of(&thread["thread"]);
                if let Some(above) = about.parent {
                    lock(&self.chat_or_new(&id).state).works_for(&above, &about.cwd, "", false);
                    next = Some(above);
                }
            }
            if let Some(agent) = self.chat(id) {
                let mut state = lock(&agent.state);
                state.loaded |= state.about.parent.is_some();
            }
        }
        Ok(())
    }

    /// Have Codex's server close these threads, with the commands they left: each agent before
    /// the one it works for. Codex 0.180 closes one that lost its chat only after a second.
    fn close_threads(&self, server: &Server, chats: Vec<Arc<Chat>>) -> Result<()> {
        chats.iter().for_each(|chat| self.end_commands(server, chat, None));
        for chat in chats.into_iter().rev() {
            if lock(&chat.state).loaded {
                let answer = server.ask("thread/unsubscribe", json!({ "threadId": chat.id }), ASK)?;
                if answer["status"] != "notLoaded" {
                    self.wait(|| !lock(&chat.state).loaded);
                }
            }
            let mut state = lock(&chat.state);
            state.let_go();
            state.open = false;
        }
        Ok(())
    }

    /// What a thread asks that belongs to no chat here is seen by nobody.
    fn refuse_unseen(&self, server: &Server, chat: &Chat) {
        let mut state = lock(&chat.state);
        if !state.open {
            for question in state.questions.drain(..) {
                server.refuse(&question.asked, NOT_HERE);
            }
        }
    }

    /// Let go of the threads that nobody used for `quiet`, and forget those that
    /// are not open and that nobody looks at.
    pub(crate) fn tidy(&self, server: &Server, quiet: Duration) {
        for chat in self.all() {
            let Ok(_one) = chat.gate.try_lock() else { continue };
            // An agent goes with the chat it works for, which may need it again.
            let above = lock(&chat.state).about.parent.clone();
            if above.is_none() {
                self.refuse_unseen(server, &chat);
            }
            let above = above.and_then(|id| self.chat(&id));
            if above.is_some_and(|above| lock(&above.state).loaded) {
                continue;
            }
            let all = self.with_below(&chat);
            all.iter().for_each(|chat| self.check_commands(server, chat));
            let rests = all.iter().all(|chat| {
                let state = lock(&chat.state);
                state.rests() && !state.holds() && state.used.elapsed() >= quiet
            });
            let (loaded, unseen) = {
                let state = lock(&chat.state);
                (state.loaded, !state.open && state.seen.elapsed() >= quiet)
            };
            if loaded && rests {
                let _ = self.let_go(server, &chat);
            } else if !loaded && rests && unseen {
                self.drop_chat(&chat.id);
            }
        }
    }

    /// Tidy up as long as the server `number` runs.
    pub(crate) fn keep_tidy(shared: &Arc<Shared>, server: &Arc<Server>, number: u64) {
        const LOOK: Duration = Duration::from_secs(20);
        let (shared, server) = (Arc::downgrade(shared), Arc::downgrade(server));
        std::thread::spawn(move || loop {
            std::thread::sleep(LOOK);
            let (Some(shared), Some(server)) = (shared.upgrade(), server.upgrade()) else {
                return;
            };
            if !shared.codex.counts(number) {
                return;
            }
            shared.tidy(&server, QUIET);
        });
    }

    /// Codex's server, with somebody signed in to it.
    fn signed_in(self: &Arc<Shared>, host: &Arc<dyn Host>) -> Result<Lease> {
        let server = self.server(host, Why::Act)?;
        if self.codex.facts().codex.signed_in {
            return Ok(server);
        }
        drop(server);
        // It does not notice a sign-in by itself.
        let server = self.server(host, Why::SignIn)?;
        let codex = self.codex.facts().codex;
        ensure!(codex.signed_in, "{}", codex.error);
        Ok(server)
    }
}

/// Whether Codex gives an agent these settings while its thread is open.
fn takes(server: &Server, agent: &Chat, mut settings: Value) -> bool {
    settings["threadId"] = json!(agent.id);
    server.ask("thread/settings/update", settings, ASK).is_ok()
}

/// Those of the chats that have a turn, with its id.
fn running(chats: Vec<Arc<Chat>>) -> Vec<(Arc<Chat>, String)> {
    let turn = |chat: &Chat| lock(&chat.state).turn.as_ref().map(|turn| turn.id.clone());
    let chats = chats.into_iter();
    chats.filter_map(|chat| turn(&chat).map(|turn| (chat, turn))).collect()
}

/// The commands that Codex has running in a thread: the item of each, and its name for the
/// process. `None` when it does not say.
fn processes(server: &Server, chat: &Chat) -> Option<Vec<(String, String)>> {
    let list = server.ask("thread/backgroundTerminals/list", json!({ "threadId": chat.id }), ASK);
    let list = list.ok()?;
    let commands = list["data"].as_array().into_iter().flatten();
    let text = |command: &Value, key: &str| command[key].as_str().unwrap_or("").to_string();
    Some(
        commands
            .map(|command| (text(command, "itemId"), text(command, "processId")))
            .collect(),
    )
}

/// The branch that is checked out in `dir`; empty without one.
fn branch_of(dir: &Path) -> String {
    let mut git = std::process::Command::new("git");
    git.arg("-C")
        .arg(dir)
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"]);
    clean_env(&mut git);
    let asked = output(git, ASK).ok().filter(|asked| asked.ok);
    asked.map(|asked| asked.stdout.trim().to_string()).unwrap_or_default()
}

/// Codex's settings for `dir`, with the files they come from.
fn config(server: &Server, dir: &Path) -> Result<Value, Failure> {
    server.ask("config/read", json!({ "includeLayers": true, "cwd": dir }), ASK)
}

/// What decides, beside its level, what Codex may do in a chat in `dir`.
fn around(host: &dyn Host, server: &Server, dir: &Path) -> Result<Around> {
    let settings = config(server, dir)?;
    // Without an answer they are not known, which is not the same as none.
    let mut rules = server.ask("configRequirements/read", Value::Null, ASK)?;
    Ok(Around {
        dir: dir.to_path_buf(),
        home: host.codex_home(),
        rules: rules["requirements"].take(),
        ..Around::of(settings)
    })
}

/// The rows of stored turns. One without an end that is the last can still run,
/// in the Codex that has the thread open.
fn rows(turns: &[Value], about: &About, own: &Own, tail: &Tail, names: &Names) -> Vec<(String, Vec<Item>)> {
    let last = turns.len().saturating_sub(1);
    let turns = turns.iter().enumerate();
    turns
        .map(|(i, turn)| {
            let took = turn["id"].as_str().and_then(|id| tail.turns.get(id));
            let ran = took.map(|took| Ran::new(&took.model, &took.effort, took.tokens, names));
            let open = i == last && turn["completedAt"].is_null();
            thread::stored(turn, &about.cwd, own, &ran.unwrap_or_default(), open)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Test;

    #[test]
    fn what_codex_refuses_is_said_in_plain_words() {
        let said = |text: &str| plainly(Failure::Refused(text.to_string()), "c-1").to_string();
        for text in [
            "cannot steer a compact turn",
            "failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact }",
        ] {
            assert_eq!(said(text), COMPACTING);
        }
        assert_eq!(said("thread c-1 already has an active writer"), ELSEWHERE);
        assert_eq!(said("thread not loaded: c-1"), "there is no chat c-1");
        assert_eq!(said("no credit"), "Codex said: no credit");
    }

    #[test]
    fn one_or_two_letters_are_not_looked_for_in_all_that_was_said() {
        assert_eq!(["ab", "abc", "検索"].map(is_telling), [false, true, true]);
    }

    #[test]
    fn a_quiet_chat_is_let_go_and_then_forgotten() {
        let test = Test::new();
        let host: Arc<dyn Host> = test.host.clone();
        let shared = &test.chats.shared;
        let id = test.start("serve the app");
        test.state(&id, "idle");
        let server = shared.server(&host, Why::Look).unwrap();
        let tidy = || shared.tidy(&server, Duration::ZERO);
        let answer = |id: &str, choice: &str| {
            let chat = test.state(id, "waiting");
            let answer = json!({ "question": chat["questions"][0]["id"], "choice": choice });
            test.post(&format!("chat/{id}/answer"), answer);
            test.state(id, "idle");
        };
        let loaded = |id: &str| shared.chat(id).map(|chat| lock(&chat.state).loaded);
        tidy();
        assert_eq!(loaded(&id), Some(true), "its command would end with it");
        test.post(&format!("chat/{id}/stop"), json!({}));
        shared.tidy(&server, QUIET);
        assert_eq!(loaded(&id), Some(true), "not yet");
        tidy();
        assert_eq!(loaded(&id), Some(false));
        tidy();
        assert_eq!(loaded(&id), None);
        // The same for one that had to ask first, whose process Codex names only in its list.
        let id = test.start("allow the server");
        answer(&id, "accept");
        tidy();
        assert_eq!(loaded(&id), Some(true), "its command would end with it");
        test.post(&format!("chat/{id}/stop"), json!({}));
        assert_eq!(test.heard("thread/backgroundTerminals/terminate").len(), 2);
        tidy();
        assert_eq!(loaded(&id), Some(false));
        // Codex says nothing of a command that never began.
        let id = test.start("never do it");
        test.state(&id, "idle");
        assert!(!lock(&shared.chat(&id).unwrap().state).rests());
        tidy();
        assert_eq!(loaded(&id), Some(false));
        // Agents stay as long as the chat they work for.
        let id = test.start("team, look");
        test.state(&id, "waiting");
        tidy();
        let all = [&id, "agent-1", "agent-2"];
        assert_eq!(all.map(loaded), [Some(true); 3]);
        test.post(&format!("chat/{id}/stop"), json!({}));
        tidy();
        assert!(all.map(loaded).iter().all(|loaded| *loaded != Some(true)));
    }

    #[test]
    fn a_copy_between_two_others_can_be_forgotten() {
        let test = Test::new();
        let shared = &test.chats.shared;
        let copy_of = |id: &str| {
            let copy = test.post(&format!("chat/{id}/fork"), json!({}));
            copy["id"].as_str().unwrap().to_string()
        };
        let first = test.start("hello");
        test.state(&first, "idle");
        let second = copy_of(&first);
        let third = copy_of(&second);
        test.post(&format!("chat/{third}/send"), json!({ "text": "hello" }));
        shared.drop_chat(&second);
        let family = shared.family(&shared.chat(&first).unwrap());
        let ids: Vec<_> = family.iter().map(|chat| &chat.id).collect();
        assert_eq!(ids, [&third]);
    }

    #[test]
    fn chats_at_work_on_other_levels_are_marked() {
        let test = Test::new();
        let first = test.start("keep an agent");
        test.state(&first, "idle");
        let copies = [(); 2].map(|_| {
            let copy = test.post(&format!("chat/{first}/fork"), json!({}));
            copy["id"].as_str().unwrap().to_string()
        });
        let send = |id: &str, words: &str, access: &str| {
            test.post(&format!("chat/{id}/send"), json!({ "text": words, "access": access }));
        };
        let all = [&first, "agent-1", &copies[0], &copies[1]];
        let mixed = || {
            all.map(|id| {
                let chat = test.chats.shared.chat(id).unwrap();
                let state = lock(&chat.state);
                state.mixed
            })
        };
        copies.iter().for_each(|copy| send(copy, "wait", "read"));
        assert_eq!(mixed(), [false; 4], "they have the same");
        send(&first, "wait", "work");
        assert_eq!(mixed(), [true; 4]);
        for id in [&first, &copies[1]] {
            test.post(&format!("chat/{id}/stop"), json!({}));
            test.state(id, "idle");
        }
        send(&copies[1], "hello", "read");
        assert_eq!(mixed()[2..], [true, false], "the turn of the other one still runs");
    }
}
