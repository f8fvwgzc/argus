//! What the engine says about the team link, kept for the Team page and the sidebar.
//!
//! [`TeamData`] asks in one loop, and only while something of it is on the screen:
//!
//! | While | Asked | Every |
//! |---|---|---|
//! | the Team page shows | `GET team`, the workspace of the chosen project, its channel after the last post held | second |
//! | Settings > Team link shows | `GET team` | 2 seconds |
//! | the sidebar lists the parts of a project, and the status says the link is on | `GET team` (members online, the number of the last post) | 5 seconds |
//! | anything else | nothing | |
//!
//! Beside the rows the engine is asked only while the status the app holds already says that
//! the team link is on ([`beside_rows`]): the first `GET team` makes the engine write its device
//! key, and the engine of somebody who never opens the Team page or Settings > Team link is not
//! to get one from this app.
//!
//! An answer with the same bytes as the one before changes nothing and draws nothing; the
//! channel is only added to. A change the user makes ([`TeamData::act`]) asks again at once.
//!
//! What is read is remembered per workspace in the preferences
//! ([`Prefs::team_seen`](crate::state::Prefs::team_seen)): the page says when the reader is at
//! the foot of the channel ([`TeamData::set_reader`]), and only then a post counts as read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, Task};
use serde_json::Value;

use super::calls;
use super::words;
use crate::api::team::{CHANNEL_LIMIT, Channel, Opened, Post, TeamLink, Workspace, WorkspaceRow};
use crate::api::{ApiError, Client};
use crate::state::{AppState, Rail};
use crate::ui::projects::data::{Fetch, fetch};
use crate::ui::widgets::Tone;

/// The most answers of the channel that are asked for in one round: a channel that is longer is
/// read on in the next one.
const PAGES_A_ROUND: usize = 5;

/// How often the engine is asked: on the Team page, on the page of the link in Settings, beside
/// the rows of a project, else not.
fn every(team: bool, settings: bool, rows: bool) -> Option<Duration> {
    match (team, settings, rows) {
        (true, ..) => Some(Duration::from_secs(1)),
        (false, true, _) => Some(Duration::from_secs(2)),
        (false, false, true) => Some(Duration::from_secs(5)),
        (false, false, false) => None,
    }
}

/// Whether `GET team` is asked beside the rows of a project: the window shows them, and the
/// status of the engine, which the app holds anyway, says that the team link is on. With the
/// link off, and with an engine that says nothing about a team, the rows ask nothing.
fn beside_rows(visible: bool, projects: bool, link_on: Option<bool>) -> bool {
    visible && projects && link_on == Some(true)
}

/// The number of the last thing that counts as read while the reader is at the foot of the
/// channel: the newest post held, or the number the workspace has counted to when that is
/// more. The engine also counts an overlap it notes, which is no post.
fn read_up_to(posts: &[Post], workspace: &Workspace) -> i64 {
    posts.last().map_or(0, |post| post.seq).max(workspace.last_seq)
}

/// What a round asks for.
struct Ask {
    link_hash: u64,
    link: Option<Arc<TeamLink>>,
    /// The chosen project, while the Team page shows: its workspace and channel are asked for.
    project: Option<SharedString>,
    /// The workspace that is held, the hash of its answer and the number of its last post.
    held: Option<(String, u64, i64)>,
}

/// What a round brought.
struct Round {
    project: Option<SharedString>,
    link: Result<Fetch<TeamLink>, ApiError>,
    /// The workspace of the project (`None`: the project has none, or it was not asked for).
    workspace: Option<Found>,
}

struct Found {
    id: String,
    workspace: Result<Fetch<Workspace>, ApiError>,
    /// The posts after the last one held, and whether they start the channel anew.
    posts: Result<Vec<Post>, ApiError>,
    anew: bool,
}

fn round(client: &Client, ask: Ask) -> Round {
    let link = fetch::<TeamLink>(client, crate::api::team::TEAM, ask.link_hash);
    let now = match &link {
        Ok(Fetch::Changed(link, _)) => Some(link.clone()),
        Ok(Fetch::Unchanged) => ask.link.clone(),
        Err(_) => None,
    };
    let row = ask
        .project
        .as_ref()
        .and_then(|project| now.as_ref()?.workspace_of(project).cloned());
    let workspace = row.map(|row| {
        let (hash, after, anew) = match &ask.held {
            Some((id, hash, after)) if *id == row.id => (*hash, *after, false),
            _ => (0, 0, true),
        };
        let workspace = fetch::<Workspace>(client, &crate::api::team::workspace_path(&row.id), hash);
        Found {
            posts: posts_after(client, &row.id, after),
            id: row.id,
            workspace,
            anew,
        }
    });
    Round {
        project: ask.project,
        link,
        workspace,
    }
}

/// The posts of a channel after `after`, as far as a round reads.
fn posts_after(client: &Client, id: &str, mut after: i64) -> Result<Vec<Post>, ApiError> {
    let mut posts: Vec<Post> = Vec::new();
    for _ in 0..PAGES_A_ROUND {
        let page: Channel = calls::channel(client, id, after)?;
        let count = page.posts.len();
        // Only what comes after the last one: an answer never puts a post in twice.
        posts.extend(page.posts.into_iter().filter(|post| post.seq > after));
        after = posts.last().map_or(after, |post| post.seq);
        if count < CHANNEL_LIMIT {
            break;
        }
    }
    Ok(posts)
}

/// Adds what came to the posts that are held, in the order of their numbers. A post that is
/// held already, or older than the last one, is not added again. True when one was added.
fn add_posts(held: &mut Vec<Post>, came: Vec<Post>) -> bool {
    let before = held.len();
    for post in came {
        if post.seq > held.last().map_or(0, |last| last.seq) {
            held.push(post);
        }
    }
    held.len() != before
}

/// Says whether the reader of the channel is at its foot.
type Reader = Box<dyn Fn(&App) -> bool>;

/// The team link, the workspace of the chosen project and its channel.
pub struct TeamData {
    state: Entity<AppState>,
    /// `GET team`.
    pub link: Option<Arc<TeamLink>>,
    link_hash: u64,
    /// Why the link could not be asked for.
    pub error: Option<SharedString>,
    /// The engine does not know the team link: it is older than this app.
    pub older: bool,
    /// The workspace of the chosen project.
    pub workspace: Option<Arc<Workspace>>,
    workspace_hash: u64,
    /// Why the workspace or its channel could not be asked for.
    pub workspace_error: Option<SharedString>,
    /// The posts of its channel, oldest first.
    pub posts: Vec<Post>,
    /// Counts up when `posts` changes.
    pub posts_version: u64,
    /// The channel was asked for at least once.
    pub channel_loaded: bool,
    /// When each request of this computer to join was first seen ended (refused or failed):
    /// the page lists such a one for a few minutes ([`words::asked_to_join`]).
    pub ended: BTreeMap<String, i64>,
    /// How many requests to join the page lists now: it is drawn anew when one goes.
    listed: usize,
    /// The shared branches this app fetched again while their worktree stood: the worktree is
    /// behind what was fetched until the engine's `open` moves it ([`words::update_offered`]).
    behind: BTreeSet<String>,
    /// What is being changed: the ids of drafts, shared branches and requests, and `leave`.
    busy: BTreeSet<String>,
    reader: Option<Reader>,
    every: Option<Duration>,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TeamData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.follow(cx))];
        let mut data = Self {
            state,
            link: None,
            link_hash: 0,
            error: None,
            older: false,
            workspace: None,
            workspace_hash: 0,
            workspace_error: None,
            posts: Vec::new(),
            posts_version: 0,
            channel_loaded: false,
            ended: BTreeMap::new(),
            listed: 0,
            behind: BTreeSet::new(),
            busy: BTreeSet::new(),
            reader: None,
            every: None,
            poll: None,
            _subscriptions: subscriptions,
        };
        data.follow(cx);
        data
    }

    pub fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    /// The page tells how to see whether the reader is at the foot of the channel.
    pub fn set_reader(&mut self, reader: impl Fn(&App) -> bool + 'static) {
        self.reader = Some(Box::new(reader));
    }

    /// The row of the workspace a project has.
    pub fn row_of(&self, project: &str) -> Option<&WorkspaceRow> {
        self.link.as_ref()?.workspace_of(project)
    }

    /// The workspace that is held, when it is the one of `project`.
    pub fn workspace_of(&self, project: &str) -> Option<&Arc<Workspace>> {
        self.workspace.as_ref().filter(|w| w.project_id == project)
    }

    /// The number of the last post there is in a workspace, as far as it is known.
    pub fn last_seq(&self, row: &WorkspaceRow) -> i64 {
        let held = self.workspace.as_ref().filter(|w| w.id == row.id);
        let posted = self.posts.last().map_or(0, |post| post.seq);
        row.last_seq.max(held.map_or(0, |w| w.last_seq.max(posted)))
    }

    /// How many members of a project's workspace are online. While the workspace itself is
    /// held (the Team page shows it) this is the count of the panel, so the row of the sidebar
    /// and the panel say one number; else the count of `GET team`.
    pub fn online(&self, project: &str) -> Option<i64> {
        let row = self.row_of(project)?;
        let listening = self.link.as_ref().is_some_and(|link| link.listening);
        let held = self.workspace.as_ref().filter(|w| w.id == row.id);
        Some(held.map_or(row.online, |workspace| workspace.online(listening) as i64))
    }

    /// How many posts of a project's workspace are not read.
    pub fn unread(&self, project: &str, cx: &App) -> usize {
        let Some(row) = self.row_of(project) else { return 0 };
        let seen = self.state.read(cx).prefs.team_seen.get(&row.id).copied();
        words::unread(self.last_seq(row), seen)
    }

    pub fn is_busy(&self, key: &str) -> bool {
        self.busy.contains(key)
    }

    /// Asks while something of the team is on the screen, and stops when nothing is.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let (wanted, project) = {
            let state = self.state.read(cx);
            let link_on = match crate::ui::projects::fixtures::enabled() {
                // The samples have a link and no status, and they make no key.
                true => Some(true),
                false => state
                    .status
                    .as_ref()
                    .and_then(|status| status.team.as_ref())
                    .map(|team| team.on),
            };
            let projects = state.place.section.rail() == Rail::Projects;
            let rows = beside_rows(state.main_window_visible, projects, link_on);
            let wanted = every(state.shows_team(), state.shows_team_link(), rows);
            (wanted, state.chosen_project().cloned())
        };
        // Another project: what is held is not its workspace.
        let held = self.workspace.as_ref().map(|w| w.project_id.as_str());
        if held.is_some() && held != project.as_deref() {
            self.forget_workspace();
            cx.notify();
        }
        if wanted == self.every {
            return;
        }
        self.every = wanted;
        self.start(cx);
    }

    fn forget_workspace(&mut self) {
        (self.workspace, self.workspace_hash, self.workspace_error) = (None, 0, None);
        self.posts.clear();
        self.posts_version += 1;
        self.channel_loaded = false;
    }

    /// Asks now, and from now on as often as [`every`] says.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.start(cx);
    }

    /// The link as the engine just answered a change of it: shown at once, and asked for again.
    pub fn took(&mut self, link: TeamLink, cx: &mut Context<Self>) {
        (self.link, self.link_hash) = (Some(Arc::new(link)), 0);
        (self.error, self.older) = (None, false);
        cx.notify();
        self.refresh(cx);
    }

    /// The workspace as the engine just answered a change of it, when it is the one held.
    pub fn took_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if self.workspace.as_ref().is_some_and(|held| held.id == workspace.id) {
            (self.workspace, self.workspace_hash) = (Some(Arc::new(workspace)), 0);
            cx.notify();
        }
        self.refresh(cx);
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.poll = None;
        let Some(every) = self.every else { return };
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok(ask) = weak.read_with(cx, |this, cx| this.ask(cx)) else {
                    return;
                };
                let client = client.clone();
                let brought = cx.background_spawn(async move { round(&client, ask) }).await;
                if weak.update(cx, |this, cx| this.apply(brought, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(every).await;
            }
        }));
    }

    fn ask(&self, cx: &App) -> Ask {
        let state = self.state.read(cx);
        let held = self.workspace.as_ref().map(|workspace| {
            let after = self.posts.last().map_or(0, |post| post.seq);
            (workspace.id.clone(), self.workspace_hash, after)
        });
        Ask {
            link_hash: self.link_hash,
            link: self.link.clone(),
            project: state.shows_team().then(|| state.chosen_project().cloned()).flatten(),
            held,
        }
    }

    fn apply(&mut self, round: Round, cx: &mut Context<Self>) {
        let mut changed = false;
        match round.link {
            Ok(Fetch::Changed(link, hash)) => {
                (self.link, self.link_hash) = (Some(link), hash);
                (self.error, self.older) = (None, false);
                changed = true;
            }
            Ok(Fetch::Unchanged) => changed |= self.error.take().is_some(),
            Err(error) => {
                let older = error.is_missing_endpoint();
                let text: SharedString = error.to_string().into();
                if self.error.as_ref() != Some(&text) || self.older != older {
                    (self.error, self.older) = (Some(text), older);
                    changed = true;
                }
            }
        }
        // The place moved on while the engine answered: this is not the workspace to show.
        let still = {
            let state = self.state.read(cx);
            state.shows_team() && state.chosen_project() == round.project.as_ref()
        };
        match round.workspace {
            Some(found) if still => changed |= self.apply_workspace(found),
            None if still && round.project.is_some() && self.link.is_some() && self.workspace.is_some() => {
                // The project has no workspace any more: it was left, or the admin removed us.
                self.forget_workspace();
                changed = true;
            }
            _ => {}
        }
        if still {
            self.read_at_the_foot(cx);
        }
        changed |= self.note_joining(round.project.as_deref());
        if changed {
            cx.notify();
        }
    }

    fn apply_workspace(&mut self, found: Found) -> bool {
        let mut changed = false;
        if found.anew && self.workspace.as_ref().is_some_and(|w| w.id != found.id) {
            self.forget_workspace();
            changed = true;
        }
        let mut failed: Option<SharedString> = None;
        match found.workspace {
            Ok(Fetch::Changed(workspace, hash)) => {
                (self.workspace, self.workspace_hash) = (Some(workspace), hash);
                changed = true;
            }
            Ok(Fetch::Unchanged) => {}
            Err(error) => failed = Some(error.to_string().into()),
        }
        match found.posts {
            // Posts are only taken for the workspace that is held.
            Ok(posts) if self.workspace.as_ref().is_some_and(|w| w.id == found.id) => {
                if add_posts(&mut self.posts, posts) || !self.channel_loaded {
                    self.posts_version += 1;
                    self.channel_loaded = true;
                    changed = true;
                }
            }
            Ok(_) => {}
            Err(error) => failed = failed.or(Some(error.to_string().into())),
        }
        if self.workspace_error != failed {
            self.workspace_error = failed;
            changed = true;
        }
        changed
    }

    /// Notes which requests to join ended, and says whether the page of `project` lists
    /// another number of them than before: one that ended some minutes ago goes from the page.
    fn note_joining(&mut self, project: Option<&str>) -> bool {
        let now = crate::ui::widgets::unix_now();
        let joining = self
            .link
            .as_ref()
            .map(|link| link.joining.as_slice())
            .unwrap_or_default();
        let mut changed = words::note_ended(&mut self.ended, joining, now);
        let listed = project.map_or(0, |project| {
            words::asked_to_join(joining, project, &self.ended, now).len()
        });
        changed |= listed != self.listed;
        self.listed = listed;
        changed
    }

    /// Remembers what is there as read while the reader is at the foot of the channel.
    fn read_at_the_foot(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = &self.workspace else { return };
        if !self.channel_loaded || !self.reader.as_ref().is_some_and(|at_foot| at_foot(cx)) {
            return;
        }
        let last = read_up_to(&self.posts, workspace);
        let id = workspace.id.clone();
        if self.state.read(cx).prefs.team_seen.get(&id) == Some(&last) {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.update_prefs(
                |prefs| {
                    prefs.team_seen.insert(id, last);
                },
                cx,
            )
        });
    }

    /// A post this computer just sent, put where it belongs without waiting for the next round.
    pub fn sent(&mut self, post: Post, cx: &mut Context<Self>) {
        let after = self.posts.last().map_or(0, |post| post.seq);
        // Only the very next one: with a gap the round that follows brings them in order.
        if post.seq == after + 1 && self.channel_loaded && add_posts(&mut self.posts, vec![post]) {
            self.posts_version += 1;
            cx.notify();
        }
        self.refresh(cx);
    }

    /// Changes something in the engine: `key` is busy until the answer is here, a refusal is
    /// said on the card under the page, and then the engine is asked again. `told`: what is
    /// said when it went well.
    pub fn act(
        &mut self,
        key: impl Into<String>,
        call: impl FnOnce(&Client) -> Result<Value, ApiError> + Send + 'static,
        told: impl FnOnce(&Value) -> Option<SharedString> + 'static,
        cx: &mut Context<Self>,
    ) {
        let key = key.into();
        if !self.busy.insert(key.clone()) {
            return;
        }
        cx.notify();
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.busy.remove(&key);
                let said = match &answer {
                    Ok(value) => told(value).map(|text| (text, Tone::Ok)),
                    Err(error) => Some((error.to_string().into(), Tone::Bad)),
                };
                if let Some((text, tone)) = said {
                    this.state.update(cx, |state, cx| state.say(text, tone, cx));
                }
                cx.notify();
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Posts a draft of the agent as it is, or drops it.
    pub fn answer_draft(&mut self, workspace: &str, draft: &str, post: bool, cx: &mut Context<Self>) {
        let (workspace, id) = (workspace.to_string(), draft.to_string());
        self.act(
            draft,
            move |client| calls::draft(client, &workspace, &id, post).map(|done| Value::from(done.ok)),
            |_| None,
            cx,
        );
    }

    /// Whether this app fetched over the worktree of a shared branch and did not move it since.
    pub fn is_behind(&self, shared: &str) -> bool {
        self.behind.contains(shared)
    }

    /// Moves the worktree of an opened branch forward to what was fetched last: the engine's
    /// `open` again. It refuses when something would be lost, and says why.
    pub fn forward(&mut self, workspace: &str, shared: &str, cx: &mut Context<Self>) {
        let (workspace, id, key) = (workspace.to_string(), shared.to_string(), shared.to_string());
        if !self.busy.insert(key.clone()) {
            return;
        }
        cx.notify();
        let call = move |client: &Client| calls::open(client, &workspace, &id).map(|_| Value::Null);
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.busy.remove(&key);
                let (text, tone): (SharedString, Tone) = match &answer {
                    Ok(_) => {
                        this.behind.remove(&key);
                        (words::UPDATED.into(), Tone::Ok)
                    }
                    Err(error) => (error.to_string().into(), Tone::Bad),
                };
                this.state.update(cx, |state, cx| state.say(text, tone, cx));
                cx.notify();
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Fetches a shared branch: the workspace says how far it is. A worktree that stands from
    /// an earlier fetch is noted: it stays behind until it is moved forward.
    pub fn fetch(&mut self, workspace: &str, shared: &str, cx: &mut Context<Self>) {
        let held = self.workspace.as_ref().filter(|held| held.id == workspace);
        let found = held.and_then(|held| held.shared.iter().find(|s| s.id == shared));
        if found.is_some_and(words::fetch_leaves_behind) {
            self.behind.insert(shared.to_string());
        }
        let (workspace, id) = (workspace.to_string(), shared.to_string());
        self.act(
            shared,
            move |client| calls::fetch(client, &workspace, &id).map(|_| Value::Null),
            |_| None,
            cx,
        );
    }

    /// Opens a fetched branch in a worktree of its own, and says what the engine says about it.
    pub fn open(&mut self, workspace: &str, shared: &str, cx: &mut Context<Self>) {
        let (workspace, id) = (workspace.to_string(), shared.to_string());
        self.act(
            shared,
            move |client| {
                let opened: Opened = calls::open(client, &workspace, &id)?;
                Ok(Value::from(opened.notice))
            },
            |notice| {
                notice
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .map(|n| n.to_string().into())
            },
            cx,
        );
    }

    /// Takes back a branch this computer shared.
    pub fn unshare(&mut self, workspace: &str, shared: &str, cx: &mut Context<Self>) {
        let (workspace, id) = (workspace.to_string(), shared.to_string());
        self.act(
            shared,
            move |client| calls::unshare(client, &workspace, &id).map(|done| Value::from(done.ok)),
            |_| None,
            cx,
        );
    }

    /// Refuses a request to join.
    pub fn refuse(&mut self, join: &str, cx: &mut Context<Self>) {
        let id = join.to_string();
        self.act(
            join,
            move |client| calls::refuse(client, &id).map(|done| Value::from(done.ok)),
            |_| None,
            cx,
        );
    }

    /// Lets the agents of this computer read the channel of a workspace, or not.
    pub fn set_agents_read(&mut self, workspace: &str, read: bool, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.act(
            "agents-read",
            move |client| calls::set_agents_read(client, &id, read).map(|workspace| Value::from(workspace.agents_read)),
            move |_| {
                Some(match read {
                    true => "Your agents read this workspace's channel.".into(),
                    false => "Your agents no longer read this workspace's channel.".into(),
                })
            },
            cx,
        );
    }

    /// Leaves a workspace.
    pub fn leave(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.act(
            "leave",
            move |client| calls::leave(client, &id).map(|done| Value::from(done.ok)),
            |_| Some("You left the workspace.".into()),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_asked_only_while_the_team_is_on_the_screen() {
        assert_eq!(every(true, false, true), Some(Duration::from_secs(1)));
        assert_eq!(every(true, false, false), Some(Duration::from_secs(1)));
        assert_eq!(every(false, true, false), Some(Duration::from_secs(2)));
        assert_eq!(every(false, true, true), Some(Duration::from_secs(2)));
        assert_eq!(every(false, false, true), Some(Duration::from_secs(5)));
        assert_eq!(every(false, false, false), None);
    }

    #[test]
    fn the_rows_ask_only_while_the_status_says_the_link_is_on() {
        assert!(beside_rows(true, true, Some(true)));
        // The link is off, or the engine says nothing of a team: no `GET team` beside the rows,
        // so the engine makes no device key because this app's window is open.
        assert!(!beside_rows(true, true, Some(false)));
        assert!(!beside_rows(true, true, None));
        assert!(!beside_rows(false, true, Some(true)));
        assert!(!beside_rows(true, false, Some(true)));
        // The Team page and the page of the link ask whatever the status says.
        assert_eq!(
            every(true, false, beside_rows(true, true, Some(false))),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            every(false, true, beside_rows(true, false, None)),
            Some(Duration::from_secs(2))
        );
        assert_eq!(every(false, false, beside_rows(true, true, Some(false))), None);
    }

    #[test]
    fn an_overlap_the_engine_counted_is_read_with_the_posts() {
        let post = |seq| Post {
            seq,
            ..Default::default()
        };
        let workspace = |last_seq| Workspace {
            last_seq,
            ..Default::default()
        };
        // Eight posts and one overlap: the engine has counted to nine.
        let posts: Vec<Post> = (1..=8).map(post).collect();
        assert_eq!(read_up_to(&posts, &workspace(9)), 9);
        assert_eq!(words::unread(9, Some(read_up_to(&posts, &workspace(9)))), 0);
        // A post that is here before the workspace was asked again.
        assert_eq!(read_up_to(&posts, &workspace(7)), 8);
        assert_eq!(read_up_to(&[], &workspace(0)), 0);
    }

    #[test]
    fn the_channel_is_only_added_to() {
        let post = |seq| Post {
            seq,
            ..Default::default()
        };
        let seqs = |held: &[Post]| held.iter().map(|p| p.seq).collect::<Vec<_>>();
        let mut held = Vec::new();
        assert!(add_posts(&mut held, vec![post(1), post(2), post(3)]));
        assert!(!add_posts(&mut held, Vec::new()));
        // The same answer twice, and one that starts before the end.
        assert!(!add_posts(&mut held, vec![post(2), post(3)]));
        assert!(add_posts(&mut held, vec![post(3), post(4), post(4), post(6), post(5)]));
        assert_eq!(seqs(&held), [1, 2, 3, 4, 6]);
    }
}
