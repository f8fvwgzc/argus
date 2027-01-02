//! What the engine says about the team link, kept for the pages of a workspace, the sidebar and
//! the rail.
//!
//! [`TeamData`] asks in one loop, and only while something of it is on the screen:
//!
//! | While | Asked | Every |
//! |---|---|---|
//! | a part of a workspace shows | `GET team` and that one workspace; with its chat also the channel after the last post held | second |
//! | the page without a workspace shows | `GET team` | second |
//! | either of the two | the other workspaces where something waits for this person: that agents of members ask to work here stands only there | 5 seconds, and at once when another number waits |
//! | Settings > Team link shows | `GET team` | 2 seconds |
//! | a project or an issue shows and the link is on | `GET team` | 10 seconds |
//! | anything else | nothing | |
//!
//! Elsewhere the numbers of `GET status` have to do (the dot of the rail, the menu-bar panel): the
//! first `GET team` makes the engine write its device key, and the engine of somebody who never
//! opens Workspaces or Settings > Team link is not to get one from this app. An engine whose link
//! is on has it.
//!
//! What came is held per workspace, by its id ([`Held`]), for as long as the window lives: a
//! workspace that is shown again is there at once, and its channel is read on from the last
//! post held, not from the start. An answer with the same bytes as the one before changes nothing
//! and draws nothing; the channel is only added to.
//! A change the user makes ([`TeamData::act`]) asks again at once.
//!
//! What is read is remembered per workspace in the preferences
//! ([`Prefs::team_seen`](crate::state::Prefs::team_seen)): the chat says when the reader is at
//! the foot of the channel ([`TeamData::set_reader`]), and only then a post counts as read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, Task};
use serde_json::Value;

use super::words;
use super::{calls, core_words};
use crate::api::projects::Project;
use crate::api::team::{
    CHANNEL_LIMIT, Channel, JoinRequest, LinkPatch, Opened, Post, TeamLink, TeamStatus, Workspace, WorkspaceRow,
};
use crate::api::workspace::CoreAsk;
use crate::api::{ApiError, Client};
use crate::state::{AppState, WorkspacePart};
use crate::ui::projects::data::{Fetch, fetch};
use crate::ui::widgets::Tone;

/// The most answers of the channel that are asked for in one round: a channel that is longer is
/// read on in the next one.
const PAGES_A_ROUND: usize = 5;

/// How often the engine is asked where what it says is on the screen itself.
const SOON: Duration = Duration::from_secs(2);

/// Every how many rounds the workspaces are asked for that are not shown and where something
/// waits.
const OTHERS_EVERY: usize = 5;

/// How often the engine is asked: in Workspaces, on the page of the link in Settings, beside a
/// project (whose head invites people to its workspace) and an issue (which says when a teammate
/// changes the same files), else not. `beside`: with a link that is on ([`link_is_on`]).
fn every(workspaces: bool, settings: bool, beside: bool) -> Option<Duration> {
    match (workspaces, settings, beside) {
        (true, _, _) => Some(Duration::from_secs(1)),
        (false, true, _) => Some(SOON),
        (false, false, true) => Some(Duration::from_secs(10)),
        (false, false, false) => None,
    }
}

/// The status says that the link is on: then the engine has its device key, and asking for the
/// team makes nothing new. Whether there is a workspace the status does not say.
fn link_is_on(status: Option<&TeamStatus>) -> bool {
    status.is_some_and(|team| team.on)
}

/// Where the page of a workspace is led ([`TeamData::lead`]).
#[derive(Debug, PartialEq, Eq)]
enum Way {
    /// To the workspace of the chosen project.
    To(String),
    /// To the page that says what a workspace is.
    Start,
    Stay,
}

/// `tab`: the tab of the chosen project shows; `start`: the page without a workspace, which gives
/// way. `of_project`: the workspace of that project.
fn way(tab: bool, start: bool, of_project: Option<String>) -> Way {
    match (tab, of_project) {
        (true, Some(id)) => Way::To(id),
        (true, None) => Way::Start,
        (false, Some(id)) if start => Way::To(id),
        (false, _) => Way::Stay,
    }
}

/// The number of the last thing that counts as read while the reader is at the foot of the
/// channel: the newest post held, or the number the workspace has counted to when that is
/// more. The engine also counts an overlap it notes, which is no post.
fn read_up_to(posts: &[Post], workspace: &Workspace) -> i64 {
    posts.last().map_or(0, |post| post.seq).max(workspace.last_seq)
}

/// The workspace that is shown: the one the place names, or, when it names none or one that is
/// not listed any more, the one listed before the others.
fn listed<'a>(link: &'a TeamLink, wanted: Option<&str>) -> Option<&'a WorkspaceRow> {
    let named = wanted.and_then(|id| link.workspaces.iter().find(|row| row.id == id));
    named.or(link.workspaces.first())
}

/// The workspaces beside the one that is shown (`shown`) that are asked for in a round: those
/// where something waits for this person, when it is their turn (`due`), and each where another
/// number waits than when it was asked last (`known`), also when nothing waits there any more.
fn waiting_elsewhere(
    link: &TeamLink,
    shown: Option<&str>,
    known: &BTreeMap<String, i64>,
    due: bool,
) -> Vec<(String, i64)> {
    let asked = |row: &&WorkspaceRow| {
        let before = known.get(&row.id).copied().unwrap_or(0);
        shown != Some(row.id.as_str()) && (row.needs != before || (due && row.needs > 0))
    };
    let rows = link.workspaces.iter().filter(asked);
    rows.map(|row| (row.id.clone(), row.needs)).collect()
}

/// What the window shows of the workspaces.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    /// The workspace the place names.
    wanted: Option<String>,
    /// Its channel is on the screen.
    chat: bool,
}

/// What a round asks for.
struct Ask {
    link_hash: u64,
    link: Option<Arc<TeamLink>>,
    /// The part of a workspace that shows; `None`: no workspace is asked for.
    shown: Option<Shown>,
    /// Of each workspace that is held: the hash of its answer, and its last post.
    held: BTreeMap<String, (u64, Last)>,
    /// The other workspaces are asked for too ([`waiting_elsewhere`]): what waited in each when
    /// it was asked last, and whether it is their turn.
    others: Option<(BTreeMap<String, i64>, bool)>,
}

/// What a round brought.
struct Round {
    link: Result<Fetch<TeamLink>, ApiError>,
    /// The workspace that is shown (`None`: there is none, or none was asked for).
    workspace: Option<Found>,
    /// Others, where something waits for this person.
    others: Vec<Found>,
}

struct Found {
    id: String,
    /// How many things waited there by the list of the workspaces.
    needs: i64,
    workspace: Result<Fetch<Workspace>, ApiError>,
    /// The number the channel was read on after.
    after: i64,
    /// What was read; `None`: the channel is not on the screen and was not asked for.
    posts: Option<Result<Read, ApiError>>,
}

/// What a round read of a channel.
#[derive(Default)]
struct Read {
    /// The posts from the last one that is held on, itself included.
    posts: Vec<Post>,
    /// The posts that are held are of another time ([`Last::goes_on`]).
    anew: bool,
}

/// The last post of a channel that is held: the channel is read on from it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Last {
    /// Its number; 0: none is held.
    seq: i64,
    id: String,
}

impl Last {
    /// Whether `posts`, read from this post on, begin with it. The numbers of a channel are this
    /// computer's own and begin again when it leaves the workspace and joins it again, which can
    /// happen while nothing of it is on the screen: what is held is then of another time.
    fn goes_on(&self, posts: &[Post]) -> bool {
        let same = |post: &Post| (post.seq, &post.id) == (self.seq, &self.id);
        self.seq == 0 || posts.first().is_some_and(same)
    }
}

fn round(client: &Client, ask: Ask) -> Round {
    let link = fetch::<TeamLink>(client, crate::api::team::TEAM, ask.link_hash);
    let now = match &link {
        Ok(Fetch::Changed(link, _)) => Some(link.clone()),
        Ok(Fetch::Unchanged) => ask.link.clone(),
        Err(_) => None,
    };
    let wanted = ask.shown.as_ref().and_then(|shown| {
        let row = listed(now.as_ref()?, shown.wanted.as_deref())?;
        Some((row.id.clone(), row.needs, shown.chat))
    });
    let find = |id: String, needs: i64, chat: bool| {
        let (hash, last) = ask.held.get(&id).cloned().unwrap_or_default();
        Found {
            needs,
            workspace: fetch::<Workspace>(client, &crate::api::team::workspace_path(&id), hash),
            after: last.seq,
            posts: chat.then(|| posts_from(client, &id, &last)),
            id,
        }
    };
    let elsewhere = match (&now, &ask.others) {
        (Some(link), Some((known, due))) => {
            let shown = wanted.as_ref().map(|(id, ..)| id.as_str());
            waiting_elsewhere(link, shown, known, *due)
        }
        _ => Vec::new(),
    };
    Round {
        link,
        workspace: wanted.map(|(id, needs, chat)| find(id, needs, chat)),
        others: elsewhere
            .into_iter()
            .map(|(id, needs)| find(id, needs, false))
            .collect(),
    }
}

/// The posts of a channel from `last` on, as far as a round reads. The last post that is held
/// comes once more: it says whether the channel is still the one that was read.
fn posts_from(client: &Client, id: &str, last: &Last) -> Result<Read, ApiError> {
    let mut posts: Vec<Post> = Vec::new();
    let mut after = (last.seq - 1).max(0);
    for round in 0..PAGES_A_ROUND {
        let page: Channel = calls::channel(client, id, after)?;
        if round == 0 && !last.goes_on(&page.posts) {
            return Ok(Read {
                anew: true,
                ..Read::default()
            });
        }
        let count = page.posts.len();
        // Only what comes after the last one: an answer never puts a post in twice.
        posts.extend(page.posts.into_iter().filter(|post| post.seq > after));
        after = posts.last().map_or(after, |post| post.seq);
        if count < CHANNEL_LIMIT {
            break;
        }
    }
    Ok(Read { posts, anew: false })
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

/// What is busy ([`TeamData::is_busy`]) while the link is being turned on.
pub const TURN_ON: &str = "turn on";

/// What is busy ([`TeamData::is_busy`]) while the run of the own agent is being ended, and while
/// all agents of a workspace are being paused or let go on.
pub const STOP: &str = "stop my agent";
pub const PAUSE: &str = "pause all agents";

/// What is busy ([`TeamData::is_busy`]) while the link goes on in another network.
pub const GO_ON: &str = "go on in this network";

/// What is busy ([`TeamData::is_busy`]) while it is decided whether agents of members may work
/// on this computer.
pub fn core_key(workspace: &str) -> String {
    format!("core {workspace}")
}

/// What is busy ([`TeamData::is_busy`]) while the agent of a member is being stopped here.
pub fn guest_key(work: &str) -> String {
    format!("guest {work}")
}

/// What is busy ([`TeamData::is_busy`]) while a workspace is being left.
pub fn leave_key(workspace: &str) -> String {
    format!("leave {workspace}")
}

/// Says whether the reader of the channel is at its foot.
type Reader = Box<dyn Fn(&App) -> bool>;

/// A workspace as far as it was read since the window opened.
#[derive(Default)]
pub struct Held {
    /// The workspace; `None` before its first answer.
    pub workspace: Option<Arc<Workspace>>,
    hash: u64,
    /// Why it or its channel could not be asked for.
    pub error: Option<SharedString>,
    /// The posts of its channel, oldest first.
    pub posts: Vec<Post>,
    /// Counts up when `posts` changes.
    pub version: u64,
    /// The channel was asked for at least once.
    pub loaded: bool,
    /// How many things waited for this person when it was asked for last.
    needs: i64,
}

impl Held {
    /// The number of the last post that is held.
    fn last(&self) -> i64 {
        self.posts.last().map_or(0, |post| post.seq)
    }

    /// The last post that is held, to read the channel on from it.
    fn last_post(&self) -> Last {
        let named = |post: &Post| Last {
            seq: post.seq,
            id: post.id.clone(),
        };
        self.posts.last().map(named).unwrap_or_default()
    }

    /// Takes what a round brought. True when something of it is new.
    fn take(&mut self, found: Found) -> bool {
        let mut changed = false;
        let mut failed: Option<SharedString> = None;
        if found.workspace.is_ok() {
            self.needs = found.needs;
        }
        match found.workspace {
            Ok(Fetch::Changed(workspace, hash)) => {
                (self.workspace, self.hash) = (Some(workspace), hash);
                changed = true;
            }
            Ok(Fetch::Unchanged) => {}
            Err(error) => failed = Some(error.to_string().into()),
        }
        match found.posts {
            // Nothing that is held holds any more: the round after this one reads from the start.
            Some(Ok(read)) if read.anew => {
                self.posts.clear();
                self.version += 1;
                self.loaded = false;
                changed = true;
            }
            // Posts that would leave a gap are not taken: the round after this one asks from
            // the last post that is held now.
            Some(Ok(read)) if found.after <= self.last() => {
                if add_posts(&mut self.posts, read.posts) || !self.loaded {
                    self.version += 1;
                    self.loaded = true;
                    changed = true;
                }
            }
            Some(Err(error)) => failed = failed.or(Some(error.to_string().into())),
            _ => {}
        }
        if self.error != failed {
            self.error = failed;
            changed = true;
        }
        changed
    }
}

/// The team link, and each workspace that was shown with its channel.
pub struct TeamData {
    state: Entity<AppState>,
    /// `GET team`.
    pub link: Option<Arc<TeamLink>>,
    link_hash: u64,
    /// Why the link could not be asked for.
    pub error: Option<SharedString>,
    /// The engine does not know the team link: it is older than this app.
    pub older: bool,
    /// The workspaces that were shown, by their ids.
    held: BTreeMap<String, Held>,
    /// When each request of this computer to join was first seen ended (refused or failed):
    /// the page lists such a one for a few minutes ([`words::asked_to_join`]).
    pub ended: BTreeMap<String, i64>,
    /// How many requests to join the page lists now: it is drawn anew when one goes.
    listed: usize,
    /// The shared branches this app fetched again while their worktree stood: the worktree is
    /// behind what was fetched until the engine's `open` moves it ([`words::update_offered`]).
    behind: BTreeSet<String>,
    /// What is being changed: the ids of drafts, shared branches and requests, [`TURN_ON`], and
    /// what [`leave_key`] names.
    busy: BTreeSet<String>,
    reader: Option<Reader>,
    /// A text for the message box of a workspace: another page put it there, and the chat takes it
    /// when it shows ([`TeamData::write`]).
    to_write: Option<(String, String)>,
    /// What showed when the engine was asked last.
    asked: Option<Shown>,
    /// The rounds since the loop began, for [`OTHERS_EVERY`].
    rounds: usize,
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
            held: BTreeMap::new(),
            ended: BTreeMap::new(),
            listed: 0,
            behind: BTreeSet::new(),
            busy: BTreeSet::new(),
            reader: None,
            to_write: None,
            asked: None,
            rounds: 0,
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

    /// The chat tells how to see whether the reader is at the foot of the channel.
    pub fn set_reader(&mut self, reader: impl Fn(&App) -> bool + 'static) {
        self.reader = Some(Box::new(reader));
    }

    /// What is held of a workspace.
    pub fn held(&self, id: &str) -> Option<&Held> {
        self.held.get(id)
    }

    /// A workspace, once it was shown.
    pub fn workspace(&self, id: &str) -> Option<&Arc<Workspace>> {
        self.held.get(id)?.workspace.as_ref()
    }

    /// The workspaces this computer is in, in the order of the engine.
    pub fn rows(&self) -> &[WorkspaceRow] {
        self.link.as_ref().map_or(&[], |link| &link.workspaces)
    }

    /// The row of a workspace.
    pub fn row(&self, id: &str) -> Option<&WorkspaceRow> {
        self.rows().iter().find(|row| row.id == id)
    }

    /// The row of the workspace a project has.
    pub fn row_of(&self, project: &str) -> Option<&WorkspaceRow> {
        self.link.as_ref()?.workspace_of(project)
    }

    /// The row of the workspace that a project has, or one of the repositories in its folder.
    pub fn row_for(&self, project: &Project) -> Option<&WorkspaceRow> {
        let held = project.holds.iter().filter(|id| **id != project.id);
        std::iter::once(&project.id).chain(held).find_map(|id| self.row_of(id))
    }

    /// The row of the workspace that is shown. `None` on the page without one, and while the
    /// place names one that is not listed (yet: it was just made, or not any more: it was left).
    pub fn shown_row(&self, cx: &App) -> Option<&WorkspaceRow> {
        let place = &self.state.read(cx).place;
        place.workspace_shown()?;
        self.row(place.workspace.as_deref()?)
    }

    /// The workspace that is shown, once it answered.
    pub fn shown_workspace(&self, cx: &App) -> Option<Arc<Workspace>> {
        self.workspace(&self.shown_row(cx)?.id).cloned()
    }

    /// The link of this computer carries something: the others can see it.
    pub fn listening(&self) -> bool {
        self.link.as_ref().is_some_and(|link| link.listening)
    }

    /// Who asks to be let into a workspace of this computer, while the engine is asked for it:
    /// an answer from before may name somebody who was let in since.
    pub fn joins(&self) -> &[JoinRequest] {
        match (&self.link, self.every) {
            (Some(link), Some(every)) if every <= SOON => &link.joins,
            _ => &[],
        }
    }

    /// Whose agents wait for a yes to work on this computer in one workspace, as far as it was
    /// read. The list of the workspaces is newer than a workspace that is not shown: while
    /// nothing waits there, nobody asks.
    pub fn core_asks_of(&self, row: &WorkspaceRow) -> &[CoreAsk] {
        let held = self.workspace(&row.id).filter(|_| row.needs > 0);
        let core = held.and_then(|workspace| workspace.core.as_ref());
        core.filter(|core| core.open.is_none()).map_or(&[], |core| &core.asks)
    }

    /// Who asks to be let into one workspace.
    pub fn joins_of(&self, workspace: &str) -> impl Iterator<Item = &JoinRequest> {
        let joins = self.link.as_ref().map_or(&[][..], |link| &link.joins);
        joins.iter().filter(move |join| join.workspace == workspace)
    }

    /// The number of the last post there is in a workspace, as far as it is known.
    pub fn last_seq(&self, row: &WorkspaceRow) -> i64 {
        let held = self.held.get(&row.id);
        let counted = held.and_then(|held| held.workspace.as_ref()).map_or(0, |w| w.last_seq);
        row.last_seq.max(counted).max(held.map_or(0, Held::last))
    }

    /// How many members of a workspace are online. Of the one that is shown this is the count
    /// of its people, so the sidebar and the page say one number; else the count of `GET team`,
    /// since a workspace that is not shown is not asked for.
    pub fn online(&self, row: &WorkspaceRow, cx: &App) -> i64 {
        let shown = self.shown_row(cx).is_some_and(|shown| shown.id == row.id);
        let held = shown.then(|| self.workspace(&row.id)).flatten();
        held.map_or(row.online, |workspace| workspace.online(self.listening()) as i64)
    }

    /// How many posts of a workspace are not read.
    pub fn unread(&self, row: &WorkspaceRow, cx: &App) -> usize {
        let seen = self.state.read(cx).prefs.team_seen.get(&row.id).copied();
        words::unread(self.last_seq(row), seen)
    }

    /// How many posts that name this person are not read. They are counted in the posts that are
    /// held; of a channel that was not read here only that there is one is known.
    pub fn names_me(&self, row: &WorkspaceRow, cx: &App) -> usize {
        let Some(seen) = self.state.read(cx).prefs.team_seen.get(&row.id).copied() else {
            return 0;
        };
        let held = self.held.get(&row.id).filter(|held| held.loaded);
        let me = held
            .and_then(|held| held.workspace.as_ref())
            .map(|workspace| workspace.me.clone());
        match (held, me) {
            (Some(held), Some(me)) => words::naming(&held.posts, &me, seen),
            _ => usize::from(row.named_seq > seen),
        }
    }

    pub fn is_busy(&self, key: &str) -> bool {
        self.busy.contains(key)
    }

    /// What the window shows of the workspaces; `None` while no part of one is on the screen.
    fn shown(&self, cx: &App) -> Option<Shown> {
        let state = self.state.read(cx);
        let part = state.place.workspace_shown().filter(|_| state.shows_workspaces())?;
        Some(Shown {
            wanted: state.place.workspace.clone(),
            chat: part == WorkspacePart::Chat,
        })
    }

    /// Asks while something of the team is on the screen, and stops when nothing is. Another
    /// workspace, or another part of it, is asked for at once.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.lead(false, cx);
        let state = self.state.read(cx);
        let team = state.status.as_ref().and_then(|status| status.team.as_ref());
        let beside = (state.shows_project() || state.shows_issue().is_some()) && link_is_on(team);
        let wanted = every(state.shows_workspaces(), state.shows_team_link(), beside);
        let shown = self.shown(cx);
        if wanted == self.every && shown == self.asked {
            return;
        }
        (self.every, self.asked) = (wanted, shown);
        // The list is here already (it was read beside the rows of a project): nothing to wait for.
        if self.asked.as_ref().is_some_and(|shown| shown.wanted.is_none()) {
            self.settle(cx);
        }
        self.start(cx);
    }

    /// Writes the workspace that is shown into the place when the place names none, or one that
    /// is gone. The page, the sidebar and the message box then all mean this one, whatever the
    /// engine lists before it later. Without a workspace nothing is written: the page says so.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown(cx) else { return };
        let Some(row) = self
            .link
            .as_ref()
            .and_then(|link| listed(link, shown.wanted.as_deref()))
        else {
            return;
        };
        if shown.wanted.as_deref() == Some(row.id.as_str()) {
            return;
        }
        let id = row.id.clone();
        // It was asked for with this round, so the change of the place asks for nothing.
        self.asked = Some(Shown {
            wanted: Some(id.clone()),
            ..shown
        });
        self.state.update(cx, |state, cx| state.settle_workspace(&id, cx));
    }

    /// The tab Team of a project shows the workspace of that project, or says that it has none:
    /// also when another project is chosen while the tab shows. `first`: the engine just answered
    /// for the first time; then the page without a workspace gives way to the project's one too.
    fn lead(&mut self, first: bool, cx: &mut Context<Self>) {
        let way = {
            let state = self.state.read(cx);
            // Nothing is known before the first answer.
            if self.link.is_none() || !state.shows_workspaces() {
                return;
            }
            let row = state.current_project().and_then(|project| self.row_for(project));
            let id = row.map(|row| row.id.clone());
            way(state.place.is_team(), first && state.place.workspace_start, id)
        };
        self.state.update(cx, |state, cx| match way {
            Way::To(id) => state.settle_workspace(&id, cx),
            Way::Start => state.settle_no_workspace(cx),
            Way::Stay => {}
        });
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

    /// The workspace as the engine just answered a change of it: shown at once, and asked for
    /// again.
    pub fn took_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if !workspace.id.is_empty() {
            let held = self.held.entry(workspace.id.clone()).or_default();
            (held.workspace, held.hash) = (Some(Arc::new(workspace)), 0);
            cx.notify();
        }
        self.refresh(cx);
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.poll = None;
        let Some(every) = self.every else { return };
        let client = self.state.read(cx).client();
        self.rounds = 0;
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok(ask) = weak.update(cx, |this, cx| this.ask(cx)) else {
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

    fn ask(&mut self, cx: &App) -> Ask {
        let due = self.rounds.is_multiple_of(OTHERS_EVERY);
        self.rounds += 1;
        let held = |(id, held): (&String, &Held)| (id.clone(), (held.hash, held.last_post()));
        let known = |(id, held): (&String, &Held)| (id.clone(), held.needs);
        let workspaces = self.state.read(cx).shows_workspaces();
        Ask {
            link_hash: self.link_hash,
            link: self.link.clone(),
            shown: self.shown(cx),
            held: self.held.iter().map(held).collect(),
            others: workspaces.then(|| (self.held.iter().map(known).collect(), due)),
        }
    }

    fn apply(&mut self, round: Round, cx: &mut Context<Self>) {
        let mut changed = false;
        let first = self.link.is_none();
        match round.link {
            Ok(Fetch::Changed(link, hash)) => {
                // What was left, or taken from this computer and left then, is forgotten: when it
                // is joined again its channel may start anew.
                self.held
                    .retain(|id, _| link.workspaces.iter().any(|row| row.id == *id));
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
        // It is kept under its id also when the place moved on while the engine answered.
        for found in round.workspace.into_iter().chain(round.others) {
            changed |= self.held.entry(found.id.clone()).or_default().take(found);
        }
        self.lead(first, cx);
        self.settle(cx);
        self.read_at_the_foot(cx);
        changed |= self.note_joining();
        if changed {
            cx.notify();
        }
    }

    /// Notes which requests to join ended, and says whether another number of them is listed
    /// than before: one that ended some minutes ago goes from the list.
    fn note_joining(&mut self) -> bool {
        let now = crate::ui::widgets::unix_now();
        let joining = self
            .link
            .as_ref()
            .map(|link| link.joining.as_slice())
            .unwrap_or_default();
        let mut changed = words::note_ended(&mut self.ended, joining, now);
        let listed = words::asked_to_join(joining, &self.ended, now).len();
        changed |= listed != self.listed;
        self.listed = listed;
        changed
    }

    /// Remembers what is there as read while the chat shows and its reader is at the foot of the
    /// channel.
    fn read_at_the_foot(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.shown(cx).and_then(|shown| shown.wanted.filter(|_| shown.chat)) else {
            return;
        };
        let Some(held) = self.held.get(&id).filter(|held| held.loaded) else {
            return;
        };
        let Some(workspace) = &held.workspace else { return };
        if !self.reader.as_ref().is_some_and(|at_foot| at_foot(cx)) {
            return;
        }
        let last = read_up_to(&held.posts, workspace);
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

    /// A post this computer just sent to a workspace, put where it belongs without waiting for
    /// the next round.
    pub fn sent(&mut self, workspace: &str, post: Post, cx: &mut Context<Self>) {
        if let Some(held) = self.held.get_mut(workspace) {
            // Only the very next one: with a gap the round that follows brings them in order.
            if post.seq == held.last() + 1 && held.loaded && add_posts(&mut held.posts, vec![post]) {
                held.version += 1;
                cx.notify();
            }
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

    /// [`act`](Self::act) for a call that answers the workspace as it is then: it shows at once.
    pub fn change(
        &mut self,
        key: impl Into<String>,
        call: impl FnOnce(&Client) -> Result<Workspace, ApiError> + Send + 'static,
        told: Option<&'static str>,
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
                let said = match answer {
                    Ok(workspace) => {
                        this.took_workspace(workspace, cx);
                        told.map(|text| (SharedString::from(text), Tone::Ok))
                    }
                    Err(error) => {
                        this.refresh(cx);
                        Some((error.to_string().into(), Tone::Bad))
                    }
                };
                if let Some((text, tone)) = said {
                    this.state.update(cx, |state, cx| state.say(text, tone, cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ends the run of the own agent in a workspace. What it changed stays in its folder.
    pub fn stop_agent(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.change(STOP, move |client| calls::stop_agent(client, &id), None, cx);
    }

    /// No agent of the workspace starts a run by itself, on any computer; or they do again.
    pub fn pause_agents(&mut self, workspace: &str, paused: bool, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.change(PAUSE, move |client| calls::pause_agents(client, &id, paused), None, cx);
    }

    /// Lets agents of members work on this computer in a workspace, or no longer: only after the
    /// person's click.
    pub fn set_core(&mut self, workspace: &str, open: bool, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.change(
            core_key(workspace),
            move |client| calls::set_core(client, &id, open),
            Some(match open {
                true => core_words::ALLOWED,
                false => core_words::NOT_ALLOWED,
            }),
            cx,
        );
    }

    /// Lets these agents run commands here too, or no longer: only after the person's click.
    pub fn set_core_runs(&mut self, workspace: &str, runs: bool, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.change(
            core_key(workspace),
            move |client| calls::set_core_runs(client, &id, runs),
            Some(match runs {
                true => core_words::RUNS_ALLOWED,
                false => core_words::RUNS_NOT_ALLOWED,
            }),
            cx,
        );
    }

    /// Ends what the agent of a member does on this computer now.
    pub fn stop_guest(&mut self, workspace: &str, work: &str, cx: &mut Context<Self>) {
        let (id, of) = (workspace.to_string(), work.to_string());
        self.change(
            guest_key(work),
            move |client| calls::stop_guest(client, &id, &of),
            None,
            cx,
        );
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
        let held = self.workspace(workspace);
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

    /// Turns the team link on, at the address it had.
    pub fn turn_on(&mut self, cx: &mut Context<Self>) {
        self.act(
            TURN_ON,
            |client| calls::set_link(client, &LinkPatch::switch(true)).map(|link| Value::from(link.on)),
            |_| None,
            cx,
        );
    }

    /// The person says that the link goes on at `address`: this computer is in another network
    /// than before.
    pub fn go_on_at(&mut self, address: &str, cx: &mut Context<Self>) {
        let patch = LinkPatch {
            address: Some(address.to_string()),
            ..Default::default()
        };
        self.act(
            GO_ON,
            move |client| calls::set_link(client, &patch).map(|link| Value::from(link.on)),
            |_| None,
            cx,
        );
    }

    /// Ends a request of this computer to join, and forgets it.
    pub fn stop_joining(&mut self, joining: &str, cx: &mut Context<Self>) {
        let id = joining.to_string();
        self.act(
            joining,
            move |client| calls::stop_joining(client, &id).map(|done| Value::from(done.ok)),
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

    /// Opens the chat of a workspace with `text` at the front of its message box: the name of an
    /// agent or a branch, for the person to go on from. Nothing is sent.
    pub fn write(&mut self, workspace: &str, text: impl Into<String>, cx: &mut Context<Self>) {
        self.to_write = Some((workspace.to_string(), text.into()));
        self.state.update(cx, |state, cx| {
            state.open_workspace(workspace, WorkspacePart::Chat, cx);
        });
        cx.notify();
    }

    /// The text another page wrote for the message box of a workspace: once.
    pub fn take_text(&mut self, workspace: &str) -> Option<String> {
        self.to_write.take_if(|(of, _)| of == workspace).map(|(_, text)| text)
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

    /// Shows the members of a workspace what is changed in the connected folders of this computer,
    /// or not any more.
    pub fn set_show_open(&mut self, workspace: &str, show: bool, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        let told = match show {
            true => "Members see your open changes now.",
            false => "Members no longer see your open changes.",
        };
        self.change(
            "show-open",
            move |client| calls::set_show_open(client, &id, show),
            Some(told),
            cx,
        );
    }

    /// Leaves a workspace.
    pub fn leave(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let id = workspace.to_string();
        self.act(
            leave_key(workspace),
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
    fn the_engine_is_asked_only_while_something_of_a_workspace_is_on_the_screen() {
        assert_eq!(every(true, false, false), Some(Duration::from_secs(1)));
        assert_eq!(every(true, true, true), Some(Duration::from_secs(1)));
        assert_eq!(every(false, true, true), Some(Duration::from_secs(2)));
        // Nothing while the link is off: the first `GET team` makes the engine write its device key.
        assert_eq!(every(false, false, false), None);
    }

    #[test]
    fn a_project_and_an_issue_learn_of_the_workspace_without_a_visit_to_workspaces() {
        assert_eq!(every(false, false, true), Some(Duration::from_secs(10)));
        let team = |on: bool| TeamStatus {
            on,
            ..Default::default()
        };
        assert!(link_is_on(Some(&team(true))));
        // Without the link nobody changes anything there, and the engine is left alone.
        assert!(!link_is_on(Some(&team(false))));
        assert!(!link_is_on(None), "an engine before 0.8.0");
    }

    #[test]
    fn the_tab_of_a_project_shows_its_own_workspace_or_none() {
        let id = |id: &str| Some(id.to_string());
        // Whatever was shown before: the one of this project, also right after another was chosen.
        assert_eq!(way(true, false, id("w_1")), Way::To("w_1".into()));
        assert_eq!(way(true, true, id("w_1")), Way::To("w_1".into()));
        assert_eq!(way(true, false, None), Way::Start);
        // Team in the rail stays where the user left it; its page without a workspace gives way
        // once, with the first answer.
        assert_eq!(way(false, false, id("w_1")), Way::Stay);
        assert_eq!(way(false, true, id("w_1")), Way::To("w_1".into()));
        assert_eq!(way(false, true, None), Way::Stay);
    }

    #[test]
    fn the_place_names_the_workspace_and_a_gone_one_gives_way_to_the_first() {
        let row = |id: &str| WorkspaceRow {
            id: id.into(),
            ..Default::default()
        };
        let link = |ids: &[&str]| TeamLink {
            workspaces: ids.iter().map(|id| row(id)).collect(),
            ..Default::default()
        };
        let shown = |link: &TeamLink, wanted: Option<&str>| listed(link, wanted).map(|row| row.id.clone());
        let two = link(&["w_1", "w_2"]);
        assert_eq!(shown(&two, Some("w_2")).as_deref(), Some("w_2"));
        // None was chosen yet, and one that was left.
        assert_eq!(shown(&two, None).as_deref(), Some("w_1"));
        assert_eq!(shown(&two, Some("w_9")).as_deref(), Some("w_1"));
        // Another order of the list does not move the one that is named.
        assert_eq!(shown(&link(&["w_2", "w_1"]), Some("w_1")).as_deref(), Some("w_1"));
        assert_eq!(shown(&link(&[]), Some("w_1")), None);
    }

    #[test]
    fn a_workspace_that_is_not_shown_is_asked_for_while_something_waits_there() {
        let row = |id: &str, needs: i64| WorkspaceRow {
            id: id.into(),
            needs,
            ..Default::default()
        };
        let link = TeamLink {
            workspaces: vec![row("w_1", 1), row("w_2", 1), row("w_3", 0), row("w_4", 2)],
            ..Default::default()
        };
        let known = |all: &[(&str, i64)]| -> BTreeMap<String, i64> {
            all.iter().map(|(id, needs)| (id.to_string(), *needs)).collect()
        };
        let ids = |known: &BTreeMap<String, i64>, due: bool| -> Vec<String> {
            let asked = waiting_elsewhere(&link, Some("w_1"), known, due);
            asked.into_iter().map(|(id, _)| id).collect()
        };
        // Nothing was read yet: at once, and never the one that is shown, which is asked for anyway.
        assert_eq!(ids(&known(&[]), false), ["w_2", "w_4"]);
        // The same waits as before: only in their turn.
        let read = known(&[("w_2", 1), ("w_4", 2)]);
        assert!(ids(&read, false).is_empty());
        assert_eq!(ids(&read, true), ["w_2", "w_4"]);
        // Another number waits, or nothing any more: at once, so that no old question stands there.
        assert_eq!(
            ids(&known(&[("w_2", 3), ("w_3", 1), ("w_4", 2)]), false),
            ["w_2", "w_3"]
        );
    }

    /// What a round brings of a workspace: its number of posts, and those after `after`.
    fn found(last_seq: i64, after: i64, posts: Option<std::ops::RangeInclusive<i64>>) -> Found {
        let workspace = Workspace {
            id: "w_1".into(),
            last_seq,
            ..Default::default()
        };
        Found {
            id: "w_1".into(),
            needs: 0,
            workspace: Ok(Fetch::Changed(Arc::new(workspace), 7)),
            after,
            posts: posts.map(|seqs| {
                Ok(Read {
                    posts: seqs.map(post).collect(),
                    anew: false,
                })
            }),
        }
    }

    fn post(seq: i64) -> Post {
        Post {
            seq,
            ..Default::default()
        }
    }

    #[test]
    fn a_workspace_that_is_shown_again_is_read_on_and_not_from_the_start() {
        let mut held = Held::default();
        assert!(held.take(found(3, 0, Some(1..=3))) && held.loaded);
        assert_eq!((held.last(), held.version), (3, 1));
        // Another part of it shows: the channel is not asked for, and what is held stays.
        let mut other = found(5, 3, None);
        other.workspace = Ok(Fetch::Unchanged);
        assert!(!held.take(other));
        assert_eq!((held.last(), held.version, held.loaded), (3, 1, true));
        // Back in the chat: only what came since then.
        assert!(held.take(found(5, 3, Some(4..=5))));
        assert_eq!((held.last(), held.version), (5, 2));
        assert_eq!(held.posts.len(), 5);
    }

    #[test]
    fn posts_that_would_leave_a_gap_are_not_taken() {
        // The workspace was left and joined again while the engine answered: nothing is held.
        let mut held = Held::default();
        held.take(found(9, 7, Some(8..=9)));
        assert!(held.posts.is_empty() && !held.loaded);
        // The round after it asks from the start.
        held.take(found(9, 0, Some(1..=9)));
        assert_eq!((held.posts.len(), held.loaded), (9, true));
        // A post this computer sent came in between: what the round brought is added after it.
        held.take(found(10, 8, Some(9..=10)));
        assert_eq!(held.last(), 10);
    }

    #[test]
    fn a_channel_that_starts_anew_is_read_from_the_start() {
        let named = |seq: i64, id: &str| Post {
            id: id.to_string(),
            ..post(seq)
        };
        let last = Last {
            seq: 9,
            id: "p_9".into(),
        };
        // The post that is held stands where it stood, with and without posts after it.
        assert!(last.goes_on(&[named(9, "p_9")]));
        assert!(last.goes_on(&[named(9, "p_9"), named(10, "p_10")]));
        // The channel has counted less far, or another post has that number now.
        assert!(!last.goes_on(&[]));
        assert!(!last.goes_on(&[named(9, "p_12"), named(10, "p_13")]));
        // Nothing is held yet: whatever comes is right.
        assert!(Last::default().goes_on(&[]) && Last::default().goes_on(&[named(1, "p_1")]));
        let mut held = Held::default();
        held.take(found(9, 0, Some(1..=9)));
        let mut other = found(2, 9, None);
        other.posts = Some(Ok(Read {
            anew: true,
            ..Read::default()
        }));
        assert!(held.take(other) && held.posts.is_empty() && !held.loaded);
        assert!(held.take(found(2, 0, Some(1..=2))));
        assert_eq!((held.last(), held.loaded), (2, true));
    }

    #[test]
    fn a_workspace_says_why_it_did_not_load_and_keeps_what_it_has() {
        let mut held = Held::default();
        held.take(found(2, 0, Some(1..=2)));
        let mut lost = found(2, 2, None);
        lost.workspace = Err(ApiError::Unreachable("no engine".into()));
        assert!(held.take(lost));
        assert!(held.error.is_some() && held.workspace.is_some() && held.posts.len() == 2);
        // The engine answers again, and nothing was said meanwhile.
        let mut quiet = found(2, 2, None);
        quiet.posts = Some(Ok(Read::default()));
        assert!(held.take(quiet));
        assert_eq!(held.error, None);
    }

    #[test]
    fn an_overlap_the_engine_counted_is_read_with_the_posts() {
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
