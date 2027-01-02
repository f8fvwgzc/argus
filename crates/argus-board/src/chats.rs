//! Chats with Argus's own agent, which works with an open-weight model of this computer. Codex has
//! no part in them and no key is needed, so Argus keeps them itself: a record of each, and its rows
//! as those of an issue. The chats with Codex are Codex's own (`argus-chat`); the daemon puts both
//! into one list, so what is answered here has the same shape.
//!
//! The agent reads in the folder that was chosen. It changes files only in a worktree: that of the
//! chat, made with the first message that lets it, or the chosen folder when it is one already.

mod light;
mod turn;

use crate::model::Mode;
use crate::rows::{new_id, Rows};
use crate::run::{Refused, Slot, State, Stopper};
use crate::steps::Steps;
use crate::talk::{self, Item, Kind, Ran};
use crate::{lock, Board, Host, Shared};
use anyhow::{anyhow, bail, ensure, Result};
use argus_projects::hands::Hands;
use argus_projects::{checkout, one_line, setup, Call, ProjectInfo};
use argus_providers::{Tokens, Use, LOCAL};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How the ids of these chats begin. Codex's are UUIDs.
const PREFIX: &str = "own-";
/// Characters of a name, of the line about the last message, and of a message.
const TITLE_MAX: usize = 80;
const LAST_MAX: usize = 160;
const TEXT_MAX: usize = 200_000;
/// So many rows are sent of a long chat when all of it is asked for.
const ROWS_MAX: usize = 600;
/// Chats that show beside those of Codex while nobody asks for the list.
const RECENT: usize = 20;
/// A word of fewer letters is looked for in the names only.
const WORD_MIN: usize = 3;
/// The part of a model's room, in percent, from which on a conversation begins anew.
const FULL: u64 = 60;

/// How long the projects are not looked at again for what is only shown: that can read a file of
/// every session, and the pages ask up to three times a second.
const PLACES: Duration = Duration::from_secs(2);

const RUNNING: &str = "Argus's agent still works in this chat. Stop it first, or wait until it is done.";
const ARCHIVED: &str = "This chat is archived. Take it out of the archive first.";
const CUT_OFF: &str = "Argus ended while the agent worked. Send a message to go on.";
const SHORTER: &str = "The agent goes on with a short form of this conversation.";
const PICTURES: &str = "Argus's agent cannot look at pictures yet. Send the message without them.";
const OTHER_AGENT: &str =
    "This chat is one with Argus's agent, which works with the models of this computer. Begin a new chat for another model.";

/// A chat as it is stored. What a later version adds has a default here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Chat {
    pub id: String,
    title: String,
    /// "" for a folder that is no project.
    #[serde(default)]
    pub project_id: String,
    /// The folder that was chosen, in which the agent reads.
    folder: PathBuf,
    /// The worktree of the chat, once it has one.
    worktree: Option<PathBuf>,
    /// The branch of that worktree, and before there is one what it is to start from.
    #[serde(default)]
    branch: String,
    /// What the branch began at: another worktree begins there too when this one is gone.
    #[serde(default)]
    from: String,
    /// A worktree was asked for, also to read in.
    #[serde(default)]
    apart: bool,
    #[serde(rename = "use")]
    pick: Use,
    /// It may change files.
    writes: bool,
    /// The conversation of the agent.
    thread: Option<String>,
    /// What that one was told it may do.
    #[serde(default)]
    told: Option<bool>,
    /// Tokens of its last request, and of all requests of the chat.
    #[serde(default)]
    size: u64,
    #[serde(default)]
    tokens: Tokens,
    #[serde(default)]
    last: String,
    /// Why the last turn failed.
    #[serde(default)]
    error: String,
    /// A turn goes on. When no run has it, the daemon ended in it.
    #[serde(default)]
    working: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    archived: bool,
}

/// What the user sends. What is left out stays as it is.
#[derive(Debug, Default, Deserialize)]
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
    #[serde(flatten)]
    body: Body,
}

/// Which chats are asked for.
#[derive(Debug, Default)]
pub struct ChatsAsk<'a> {
    /// The ids of projects with commas between them; `None` for all.
    pub projects: Option<&'a str>,
    /// "" for all of them.
    pub search: &'a str,
    pub archived: bool,
}

fn read<T: serde::de::DeserializeOwned>(body: &Value) -> Result<T> {
    ensure!(body.is_object(), "the request needs a JSON object of at most 1 MiB");
    serde_json::from_value(body.clone()).map_err(|e| anyhow!("the request cannot be read: {e}"))
}

fn given(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

impl Body {
    fn check(&self) -> Result<()> {
        ensure!(self.images.is_empty(), PICTURES);
        ensure!(!self.text.trim().is_empty(), "write a message first");
        let length = self.text.chars().count();
        ensure!(
            length <= TEXT_MAX,
            "the message has {length} characters, at most {TEXT_MAX} are possible"
        );
        Ok(())
    }

    /// Whether the agent may change files, when the message says something of it. It cannot ask
    /// before each step as Codex does, so with every other access it only reads.
    fn writes(&self) -> Option<bool> {
        let access = self.access.as_deref().filter(|access| !access.is_empty());
        access.map(|access| access == "work")
    }
}

/// The project that `dir` is in, by the nearest of its checkouts.
fn nearest<'a>(projects: &'a [ProjectInfo], dir: &Path) -> Option<&'a ProjectInfo> {
    let checkouts = projects.iter().flat_map(|project| {
        let all = std::iter::once(&project.root).chain(&project.worktrees);
        all.map(move |checkout| (project, checkout))
    });
    let around = checkouts.filter(|(_, checkout)| dir.starts_with(checkout));
    let found = around.max_by_key(|(_, checkout)| checkout.components().count());
    found.map(|(project, _)| project)
}

fn is_same(one: &Path, other: &Path) -> bool {
    one == other
        || one
            .canonicalize()
            .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

fn named(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The repository of a chat in `folder`, which the project `id` has when there is one. An error
/// says what the agent lacks there.
fn repository(host: &dyn Host, id: &str, folder: &Path) -> Result<ProjectInfo> {
    ensure!(folder.is_dir(), "the folder {} is gone", folder.display());
    let projects = host.projects();
    let known = projects.iter().find(|project| !id.is_empty() && project.id == id);
    let project = match known.or_else(|| nearest(&projects, folder)) {
        Some(project) if project.git => project.clone(),
        found => {
            let name = found.map_or_else(|| named(folder), |project| project.name.clone());
            match setup::ground(folder, host.home().as_deref()) {
                setup::Ground::Ready { .. } | setup::Ground::Empty { .. } => {
                    let id = found.map_or("", |project| &project.id);
                    setup::info_at(id, &name, folder)
                }
                setup::Ground::Plain { inside } if !inside.is_empty() => {
                    let names: Vec<&str> = inside.iter().map(|one| one.name.as_str()).collect();
                    bail!(
                        "{name} holds the repositories {}. Argus's agent works in one of them: choose it for this chat.",
                        names.join(", ")
                    );
                }
                setup::Ground::Plain { .. } => bail!(
                    "{name} is not a git repository yet, and Argus's agent needs one. Make it one on the page of the \
                     project, or choose another folder."
                ),
                setup::Ground::Shut(why) => bail!("Argus's agent cannot work in {name}: {why}"),
                setup::Ground::Gone => bail!("the folder {} is gone", folder.display()),
            }
        }
    };
    // What its tools say of the folder they say now and not in the first turn.
    Hands::own(&project, folder, None, false)
        .map_err(|e| anyhow!("Argus's agent cannot work in {}: {e:#}", project.name))?;
    Ok(project)
}

/// Words for a run that could not begin: those of an issue name an issue.
fn refused(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref() {
        Some(Refused::Busy) => anyhow!(RUNNING),
        _ => error,
    }
}

impl Board {
    /// Whether the chat `id` is one with Argus's own agent.
    pub fn has_chat(id: &str) -> bool {
        id.starts_with(PREFIX)
    }

    /// Begin a chat with the model of `pick`, which is one of this computer.
    pub fn begin_chat(&self, host: &Arc<dyn Host>, pick: Use, call: &Call) -> Result<Value> {
        call.only_local()?;
        let new: New = read(call.body)?;
        new.body.check()?;
        let (id, folder) = match (given(new.project_id), given(new.folder)) {
            (Some(id), _) => {
                let project = crate::project(&**host, &id)?;
                (id, project.root)
            }
            (None, Some(folder)) => {
                let folder = PathBuf::from(folder);
                ensure!(
                    folder.is_absolute() && folder.is_dir(),
                    "there is no folder {}",
                    folder.display()
                );
                // The agent works in a whole checkout.
                let folder = folder.canonicalize()?;
                let folder = checkout::top(&folder).unwrap_or(folder);
                let id = nearest(&host.projects(), &folder).map(|project| project.id.clone());
                (id.unwrap_or_default(), folder)
            }
            (None, None) => bail!("say where the agent works: `project_id` or `folder`"),
        };
        let apart = match new.place.as_deref() {
            None | Some("folder") => false,
            Some("new_worktree") => true,
            Some(_) => bail!("`place` must be folder or new_worktree"),
        };
        let project = repository(&**host, &id, &folder)?;
        host.prepare(&project.root);
        let now = host.now();
        let chat = Chat {
            id: format!("{PREFIX}{}", new_id("chat")),
            title: one_line(&new.body.text, TITLE_MAX),
            project_id: id,
            folder,
            worktree: None,
            branch: String::new(),
            from: given(new.branch).unwrap_or_default(),
            apart,
            pick,
            writes: new.body.writes().unwrap_or_default(),
            thread: None,
            told: None,
            size: 0,
            tokens: Tokens::default(),
            last: String::new(),
            error: String::new(),
            working: false,
            created_at: now,
            updated_at: now,
            archived: false,
        };
        self.shared.say(host, chat, &new.body)
    }

    /// Answer a call about one chat: `chat/<id>` and what is below it.
    pub fn chat(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        call.only_local()?;
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        let id = path.get(1).copied().unwrap_or_default();
        let (shared, asked) = (&self.shared, &**host);
        let chat = shared.chat(asked, id)?;
        match (call.method, &path[2..]) {
            ("GET", []) => shared.page(asked, &chat, call),
            ("POST", ["send"]) => {
                let body: Body = read(call.body)?;
                body.check()?;
                let model = given(body.model.clone());
                ensure!(
                    model.as_deref().is_none_or(|model| model.starts_with(LOCAL)),
                    OTHER_AGENT
                );
                ensure!(!chat.archived, ARCHIVED);
                shared.say(host, chat, &body)
            }
            ("POST", ["stop"]) => {
                shared.runs.stop(id);
                Ok(shared.about(asked, &chat))
            }
            ("POST", ["compact"]) => shared.shorten(asked, id),
            ("POST", ["name"]) => {
                let title = one_line(call.body["title"].as_str().unwrap_or(""), TITLE_MAX);
                ensure!(!title.is_empty(), "give the chat a name");
                ensure!(!chat.archived, ARCHIVED);
                shared.change_chat(asked, id, |chat| chat.title = title)
            }
            ("POST", ["archive"]) => {
                let archived = call.body["archived"].as_bool();
                let archived = archived.ok_or_else(|| anyhow!("say `archived`: true or false"))?;
                ensure!(!shared.runs.running(id), RUNNING);
                shared.change_chat(asked, id, |chat| chat.archived = archived)
            }
            ("POST", [_]) => bail!("this is not possible in a chat with Argus's agent"),
            _ => bail!("no such endpoint"),
        }
    }

    /// The chats that `ask` names, the newest first.
    pub fn chats(&self, host: &dyn Host, ask: &ChatsAsk) -> Result<Vec<Value>> {
        let projects = self.shared.projects(host);
        let word = ask.search.trim().to_lowercase();
        let mut found = Vec::new();
        for chat in self.shared.all_chats(host)? {
            let of = self
                .shared
                .project_of(&projects, &chat)
                .map(|project| project.id.as_str());
            let is_asked = ask
                .projects
                .is_none_or(|ids| of.is_some_and(|of| ids.split(',').any(|id| id == of)));
            if chat.archived == ask.archived && is_asked && self.shared.says(host, &chat, &word)? {
                found.push(self.shared.chat_json(host, &projects, &chat));
            }
        }
        Ok(found)
    }

    /// The newest of them, for the answer that is asked for all the time.
    pub fn recent_chats(&self, host: &dyn Host) -> Result<Vec<Value>> {
        let mut chats = self.shared.all_chats(host)?;
        chats.retain(|chat| !chat.archived);
        chats.truncate(RECENT);
        if chats.is_empty() {
            return Ok(Vec::new());
        }
        let projects = self.shared.projects(host);
        let shown = chats.iter().map(|chat| self.shared.chat_json(host, &projects, chat));
        Ok(shown.collect())
    }
}

/// The projects as they were a moment ago.
#[derive(Default)]
pub(crate) struct Known(Mutex<Option<(Instant, Arc<Vec<ProjectInfo>>)>>);

impl Shared {
    fn projects(&self, host: &dyn Host) -> Arc<Vec<ProjectInfo>> {
        let mut known = lock(&self.known.0);
        if let Some((_, projects)) = known.as_ref().filter(|(at, _)| at.elapsed() < PLACES) {
            return projects.clone();
        }
        let projects = Arc::new(host.projects());
        *known = Some((Instant::now(), projects.clone()));
        projects
    }

    /// All chats, the newest first. One in which the daemon before this one ended says so.
    fn all_chats(&self, host: &dyn Host) -> Result<Vec<Chat>> {
        let mut chats = Rows(host.store()).chats()?;
        for chat in chats.iter_mut().filter(|chat| chat.working) {
            if !self.runs.running(&chat.id) {
                *chat = self.chat(host, &chat.id)?;
            }
        }
        chats.sort_by_key(|chat| Reverse((chat.updated_at, chat.created_at)));
        Ok(chats)
    }

    /// The chat `id`. When the daemon ended in its last turn, that is noted in it first.
    fn chat(&self, host: &dyn Host, id: &str) -> Result<Chat> {
        let chat = Rows(host.store()).chat(id)?;
        if !chat.working || self.runs.running(id) {
            return Ok(chat);
        }
        let _writes = lock(&self.writes);
        let rows = Rows(host.store());
        let mut chat = rows.chat(id)?;
        // A turn that has ended meanwhile has stored that.
        if chat.working && !self.runs.running(id) {
            let talk = self.talks.of(host, id)?;
            let seq = talk.add(Item {
                ok: false,
                ..Item::new(Kind::Error, CUT_OFF)
            });
            if let Some(item) = talk.change(seq, |_| {}) {
                rows.put_item(id, &item, host.now())?;
            }
            (chat.working, chat.error) = (false, CUT_OFF.to_string());
            rows.put_chat(&chat)?;
        }
        Ok(chat)
    }

    /// Read the chat `id`, change it and store it, as one step.
    fn change_chat(&self, host: &dyn Host, id: &str, change: impl FnOnce(&mut Chat)) -> Result<Value> {
        let chat = {
            let _writes = lock(&self.writes);
            let rows = Rows(host.store());
            let mut chat = rows.chat(id)?;
            change(&mut chat);
            rows.put_chat(&chat)?;
            chat
        };
        Ok(self.about(host, &chat))
    }

    /// Whether `word` is in the name of the chat, or in what was said. It has small letters.
    fn says(&self, host: &dyn Host, chat: &Chat, word: &str) -> Result<bool> {
        if word.is_empty() || chat.title.to_lowercase().contains(word) {
            return Ok(true);
        }
        if word.chars().count() < WORD_MIN {
            return Ok(false);
        }
        let items = Rows(host.store()).items(&chat.id)?;
        let mut said = items.iter().filter(|i| matches!(i.kind, Kind::User | Kind::Assistant));
        Ok(said.any(|item| item.text.to_lowercase().contains(word)))
    }

    fn project_of<'a>(&self, projects: &'a [ProjectInfo], chat: &Chat) -> Option<&'a ProjectInfo> {
        let own = projects.iter().find(|project| project.id == chat.project_id);
        own.or_else(|| nearest(projects, &chat.folder))
    }

    fn about(&self, host: &dyn Host, chat: &Chat) -> Value {
        self.chat_json(host, &self.projects(host), chat)
    }

    fn chat_json(&self, host: &dyn Host, projects: &[ProjectInfo], chat: &Chat) -> Value {
        let run = self.runs.shown(&chat.id);
        let state = match run.state {
            State::Running => "running",
            _ if chat.error.is_empty() => "idle",
            _ => "failed",
        };
        let project = self.project_of(projects, chat);
        let is_main = project.is_none_or(|project| is_same(&chat.folder, &project.root));
        let window = self.room_of(host, &chat.pick);
        json!({
            "id": chat.id,
            "title": chat.title,
            "project_id": project.map(|project| &project.id),
            "project": project.map_or_else(|| named(&chat.folder), |project| project.name.clone()),
            "cwd": chat.worktree.as_ref().unwrap_or(&chat.folder),
            "branch": Some(&chat.branch).filter(|branch| !branch.is_empty()),
            "worktree": chat.worktree.is_some() || !is_main,
            "state": state,
            "model": chat.pick.model,
            "effort": chat.pick.effort,
            "access": if chat.writes { "work" } else { "read" },
            "started_at": chat.created_at,
            "updated_at": chat.updated_at,
            "error": Some(&chat.error).filter(|error| !error.is_empty()),
            "last": chat.last,
            "tokens": (chat.tokens.total() > 0).then(|| json!({
                "input": chat.tokens.input, "cached": chat.tokens.cached, "output": chat.tokens.output,
                "reasoning": chat.tokens.reasoning, "context": chat.size, "window": window,
            })),
            "source": "argus",
            "agent": "argus",
            "archived": chat.archived,
        })
    }

    /// Tokens that a request to the model of `pick` can have; 0 when it is not set up any more.
    fn room_of(&self, host: &dyn Host, pick: &Use) -> u64 {
        let near = host.providers().near();
        let near = near.iter().find(|near| near.model.id == pick.model);
        near.map_or(0, |near| near.window)
    }

    /// The chat with what changed in it since the caller saw it last.
    fn page(&self, host: &dyn Host, chat: &Chat, call: &Call) -> Result<Value> {
        let after = call.param("after").map(|n| n.parse::<u64>()).transpose();
        let after = after.map_err(|_| anyhow!("`after` must be a number"))?;
        let epoch = call.param("epoch").unwrap_or_default();
        let news = self.talks.of(host, &chat.id)?.since(&epoch, after);
        // Read after the rows: a turn stores its rows before it shows as ended.
        let chat = self.chat(host, &chat.id)?;
        let extra = match news.all {
            true => news.items.len().saturating_sub(ROWS_MAX),
            false => 0,
        };
        let items = news.items.iter().skip(extra).map(|item| {
            let mut shown = talk::shown(item);
            shown["rev"] = json!(news.clock);
            shown
        });
        Ok(json!({
            "thread": self.about(host, &chat), "items": items.collect::<Vec<_>>(), "rev": news.clock,
            "epoch": news.epoch, "questions": [], "left": [], "plan": [], "older": extra > 0,
        }))
    }

    /// Let the conversation of the agent begin anew with the next message, which then has the last
    /// of what was said with it.
    fn shorten(&self, host: &dyn Host, id: &str) -> Result<Value> {
        ensure!(!self.runs.running(id), RUNNING);
        let talk = self.talks.of(host, id)?;
        if !talk.noted(SHORTER) || Rows(host.store()).chat(id)?.thread.is_some() {
            let seq = talk.add(Item::new(Kind::Note, SHORTER));
            if let Some(item) = talk.change(seq, |_| {}) {
                Rows(host.store()).put_item(id, &item, host.now())?;
            }
        }
        self.change_chat(host, id, |chat| (chat.thread, chat.size) = (None, 0))
    }

    /// Take the message of `body` into `chat` and let the agent answer it. A chat that is new is
    /// stored here.
    fn say(self: &Arc<Shared>, host: &Arc<dyn Host>, chat: Chat, body: &Body) -> Result<Value> {
        let mut pick = chat.pick.clone();
        if let Some(model) = given(body.model.clone()) {
            pick.model = model;
        }
        if let Some(effort) = &body.effort {
            pick.effort.clone_from(effort);
        }
        host.providers().api_for(&pick)?;
        let writes = body.writes().unwrap_or(chat.writes);
        let mode = if writes { Mode::Work } else { Mode::Discuss };
        let slot = Slot::take(self, &chat.id, mode, host.now()).map_err(refused)?;
        slot.uses(&pick);
        let (provider, label) = host.providers().describe(&pick);
        let ran = Ran {
            pick: pick.clone(),
            label,
            provider: provider.to_string(),
            why: String::new(),
        };
        let talk = self.talks.of(&**host, &chat.id)?;
        let chat = {
            let _writes = lock(&self.writes);
            let rows = Rows(host.store());
            let is_new = talk.rows(None).is_empty();
            // Its name may have changed since it was read.
            let mut chat = if is_new { chat } else { rows.chat(&chat.id)? };
            (chat.pick, chat.writes, chat.working) = (pick, writes, true);
            chat.updated_at = host.now();
            chat.last = one_line(&body.text, LAST_MAX);
            chat.error.clear();
            rows.put_chat(&chat)?;
            chat
        };
        let steps = Steps::of_chat(&**host, &chat.id, &talk, &body.text, mode, ran);
        let shown = self.about(&**host, &chat);
        let cancel = Arc::<AtomicBool>::default();
        slot.begin(Stopper::Ask(cancel.clone()));
        turn::start(self, host, chat, steps, talk, body.text.clone(), cancel);
        Ok(shown)
    }

    /// Whether the agent works in a chat of one of `projects` right now.
    pub(crate) fn chats_work_for(&self, host: &dyn Host, projects: &[String]) -> Result<bool> {
        let chats = Rows(host.store()).chats()?;
        let mut of_them = chats.iter().filter(|chat| projects.contains(&chat.project_id));
        Ok(of_them.any(|chat| self.runs.running(&chat.id)))
    }

    /// Bring home the chats of projects that are listed under another id now.
    pub(crate) fn gather_chats(&self, host: &dyn Host, formerly: &HashMap<String, String>) -> Result<()> {
        let _writes = lock(&self.writes);
        let rows = Rows(host.store());
        for mut chat in rows.chats()? {
            if let Some(to) = formerly.get(&chat.project_id) {
                chat.project_id.clone_from(to);
                rows.put_chat(&chat)?;
            }
        }
        Ok(())
    }
}

impl Chat {
    /// Where the agent works now: in the worktree of the chat, in the chosen folder when that is a
    /// worktree or the turn only reads, or in a worktree that is still to be made (`None`).
    fn place(&self, project: &ProjectInfo, data_dir: &Path) -> Option<PathBuf> {
        if let Some(worktree) = &self.worktree {
            let path = worktree.to_string_lossy();
            if let Ok(found) = checkout::worktree_of(project, data_dir, &path) {
                return Some(found);
            }
        }
        let reads_there = !self.writes && (!self.apart || self.worktree.is_some());
        let is_own = !is_same(&self.folder, &project.root) && !self.apart;
        (reads_there || is_own).then(|| self.folder.clone())
    }
}
