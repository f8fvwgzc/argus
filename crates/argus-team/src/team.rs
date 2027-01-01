//! The workspaces of this computer: what is kept, the one thread that reads the link's
//! events, and what each message of a teammate does.
//!
//! Nothing a message does goes beyond this crate's own records and the link: a post is
//! stored, a member list replaces the stored one, presence is kept in memory. Who sent a
//! message is the certificate of its connection. Whether that member belongs to the
//! workspace the message names, and whether its role allows the message, is checked for
//! every one of them, here.

use crate::agents::Agents;
use crate::core::Core;
use crate::firewall::{self, Firewall};
use crate::host::{Host, Local, Running, Worktree, CHANGED_FILES};
use crate::lanes::{Lanes, LanesTold, Movers};
use crate::look::Known;
use crate::probe::Looks;
use crate::proto::{
    AgentTold, ChangesAsk, CoreAsk, LaneFetch, Msg, WireCopy, WireGuest, WireMember, WireShared, KNOWS, LANES,
};
use crate::records::{
    member_record, shared_record, workspace_record, DraftRec, MemberRec, PostRec, Refs, Rows, SharedRec, WorkspaceRec,
};
use crate::repos::Repos;
use crate::text::{clean_line, clean_path, NAME_CHARS};
use crate::there::There;
use crate::{
    net, wire, Address, Event, Events, Fingerprint, Identity, InviteLink, Link, Member, Options, Stream, TeamConfig,
};
use anyhow::{Context, Result};
use argus_projects::bundle::{check_branch, is_commit_id};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Posts one author may make in a minute.
pub const POSTS_A_MINUTE: u32 = 30;
/// Posts a workspace keeps on one computer. The oldest go.
pub const POSTS_KEPT: usize = 5_000;
/// Members of one workspace, the admin among them.
pub const MEMBERS_MAX: usize = 12;
/// Branches one member shares at a time.
pub const SHARED_MAX: usize = 50;
/// Drafts that wait in one workspace. The oldest go.
pub const DRAFTS_MAX: usize = 50;
const WORKTREES_MAX: usize = 32;
const RUNNING_MAX: usize = 16;
/// How the link names the end of a connection whose other side took this computer off its list.
const CUT_BY_THE_OTHER_SIDE: &str = "removed by the other side";
/// How long the end of the daemon waits for the looker's last program.
const LOOKER_ENDS: Duration = Duration::from_secs(3);
/// Frames of one member in one workspace that are no posts: so many in a minute (about 20
/// a second), and so many at once: with 40 repositories a member that connects tells what is
/// true in each of them. Posts have limits of their own.
const FRAMES_A_MINUTE: u32 = 1_200;
const FRAMES_AT_ONCE: u32 = 200;

pub(crate) const ADMIN: &str = "admin";
pub(crate) const PARTICIPANT: &str = "participant";
pub(crate) const VIEWER: &str = "viewer";

/// When the workspace layer does what.
#[derive(Debug, Clone)]
pub struct Pace {
    /// How often the worker looks at its lists.
    pub tick: Duration,
    /// How often this computer's own state is looked at; a change is told at once. With many
    /// worktrees it takes longer to look, and then it is looked at less often. So it is where
    /// nothing changed for a while.
    pub check: Duration,
    /// How often it is told without a change.
    pub repeat: Duration,
    /// A member nobody heard for this long is away.
    pub away: Duration,
    /// How long to wait before a link that stopped by itself is started again.
    pub restart: Duration,
    /// A branch that is on its way for longer than this is given up, on both computers.
    pub transfer: Duration,
    /// How long to wait before an owner that had no place for a transfer is asked again.
    pub retry: Duration,
    /// How often a computer that still writes a bundle says so to the one that waits for it.
    pub wait: Duration,
    /// How long the link listens and nobody else of a workspace is there until that is said,
    /// and how often it is looked why.
    pub lost: Duration,
    /// How often the firewall of this computer is looked at while the link is on.
    pub firewall: Duration,
    /// How long the agent of a member keeps its place here when that member is not connected,
    /// when it asks for nothing, and in all.
    pub guest_lost: Duration,
    pub guest_idle: Duration,
    pub guest_most: Duration,
    /// How long the end of a turn waits for the other computer it worked at, when that cannot be
    /// reached.
    pub end_waits: Duration,
    /// How often this computer looks for folders of guests that nobody needs any more.
    pub tidy: Duration,
    /// Tests only: how much longer it takes to write a bundle.
    #[cfg(test)]
    pub(crate) slow_bundle: Duration,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            tick: Duration::from_secs(1),
            check: Duration::from_secs(5),
            repeat: Duration::from_secs(15),
            away: Duration::from_secs(45),
            restart: Duration::from_secs(10),
            transfer: Duration::from_secs(600),
            retry: Duration::from_secs(5),
            wait: crate::link::WAIT_EVERY,
            lost: net::hurried(Duration::from_secs(60)),
            firewall: net::hurried(Duration::from_secs(300)),
            guest_lost: Duration::from_secs(120),
            guest_idle: Duration::from_secs(20 * 60),
            guest_most: Duration::from_secs(70 * 60),
            end_waits: Duration::from_secs(120),
            tidy: Duration::from_secs(60),
            #[cfg(test)]
            slow_bundle: Duration::ZERO,
        }
    }
}

/// The switches of a [`Team`]. The defaults are the ones the product uses.
#[derive(Debug, Clone, Default)]
pub struct TeamOptions {
    pub link: Options,
    pub pace: Pace,
    /// Tests only: the program that is asked what this computer's firewall does.
    #[cfg(test)]
    pub(crate) firewall: Option<PathBuf>,
}

/// So many of something in a stretch of time, and no more.
#[derive(Debug, Clone)]
pub(crate) struct Bucket {
    tokens: f64,
    cap: f64,
    per_second: f64,
    at: Instant,
}

impl Bucket {
    pub(crate) fn new(cap: u32, per_minute: u32) -> Bucket {
        Bucket {
            tokens: f64::from(cap),
            cap: f64::from(cap),
            per_second: f64::from(per_minute) / 60.0,
            at: Instant::now(),
        }
    }

    pub(crate) fn take(&mut self, now: Instant) -> bool {
        let passed = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + passed * self.per_second).min(self.cap);
        self.at = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

/// What a member told on the connection there is now. All of it is over when that ends.
#[derive(Default)]
pub(crate) struct Told {
    /// Which messages its program knows: 0 until its first `hello`, 1 for an earlier Argus.
    pub v: u32,
    pub lanes: LanesTold,
}

/// What a member said of one repository.
#[derive(Default)]
pub(crate) struct Place {
    pub local: Local,
    /// Its copies of the branches, for [`crate::lanes`].
    #[allow(dead_code)]
    pub copies: Vec<WireCopy>,
    /// The copies there in which the agents of other members work.
    pub guests: Vec<WireGuest>,
}

/// What this computer knows of a member right now. Nothing of it is stored.
pub(crate) struct Live {
    pub connected: bool,
    pub heard: Option<Instant>,
    /// What it said last, also when it is away now: of the first repository, and by id of
    /// each further one with its copies of the branches in all of them.
    pub presence: Option<Local>,
    pub places: BTreeMap<String, Place>,
    /// The repositories that are connected on its computer, as it said last.
    pub here: Vec<String>,
    /// It lets the agents of members work on those.
    pub agents_here: bool,
    pub agent: Option<AgentTold>,
    pub told: Told,
    /// Its new posts.
    pub(crate) bucket: Bucket,
    /// Its posts that were missed here.
    pub(crate) catch: Bucket,
    /// Up to which of its posts a catch-up was asked for.
    pub(crate) catch_to: u64,
    /// Its questions for posts of this computer.
    pub(crate) wants: Bucket,
    /// When it was last asked for its posts, and whether its answer is still awaited.
    pub(crate) asked: Option<Instant>,
    pub(crate) need: bool,
    /// Its frames that are no posts: about 20 a second, the rest is dropped.
    frames: Bucket,
    /// What it says of this computer's own newest post was looked at: once is enough.
    told_mine: bool,
    /// Its next hello is answered with what a member is told first: it may not have had
    /// this workspace yet when it was told.
    answer: bool,
}

impl Default for Live {
    fn default() -> Live {
        Live {
            connected: false,
            heard: None,
            presence: None,
            places: BTreeMap::new(),
            here: Vec::new(),
            agents_here: false,
            agent: None,
            told: Told::default(),
            bucket: Bucket::new(POSTS_A_MINUTE, POSTS_A_MINUTE),
            catch: Bucket::new(POSTS_KEPT as u32, POSTS_A_MINUTE),
            catch_to: 0,
            wants: Bucket::new(6, 6),
            asked: None,
            need: false,
            frames: Bucket::new(FRAMES_AT_ONCE, FRAMES_A_MINUTE),
            told_mine: false,
            answer: false,
        }
    }
}

/// How a fetch goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Transfer {
    /// `fetching` or `failed`.
    pub state: &'static str,
    pub bytes: u64,
    pub why: Option<String>,
}

/// A link that was pasted for a workspace this computer is in, with what was typed beside
/// it. It is used when the host turns out not to know this computer any more.
pub(crate) struct Knock {
    pub link: InviteLink,
    pub code: String,
    pub name: String,
}

/// The task a run is at, `None` without one, and when that was told.
type Begun = (Option<(u32, u32)>, Instant);

/// One workspace as this computer holds it.
pub(crate) struct Space {
    pub rec: WorkspaceRec,
    pub me: Fingerprint,
    pub admin: Fingerprint,
    pub members: BTreeMap<Fingerprint, MemberRec>,
    pub live: HashMap<Fingerprint, Live>,
    /// The kept posts, oldest first: sequence number and record id.
    pub index: VecDeque<(i64, String)>,
    pub shared: Vec<SharedRec>,
    pub drafts: Vec<DraftRec>,
    /// What this computer last found true of itself in the first repository, and by id in
    /// the further ones that are connected here.
    pub own: Local,
    pub own_more: BTreeMap<String, Local>,
    pub own_sent: Option<Instant>,
    pub own_checked: Option<Instant>,
    /// How long the last look took to be worth it again.
    pub check_every: Duration,
    /// When a look last found something else than the one before.
    pub own_changed: Instant,
    pub places_sent: Option<Instant>,
    pub(crate) bucket: Bucket,
    /// (repository, own worktree, path, teammate) to the sequence number the overlap was
    /// first seen with.
    pub(crate) seen: BTreeMap<(String, String, String, Fingerprint), i64>,
    pub transfers: HashMap<String, Transfer>,
    /// The last `started` fact of each issue of each repository: its task, and when.
    pub started: HashMap<(String, i64), Begun>,
    pub repos: Repos,
    pub lanes: Lanes,
    pub agents: Agents,
    /// The admin's computer does not know this one: it was taken off the list while it was
    /// away. Not kept, and over when the two connect: a computer that has only just started
    /// may say so too, before it has read its lists.
    not_known: bool,
    pub knock: Option<Knock>,
}

impl Space {
    pub(crate) fn new(rec: WorkspaceRec, members: Vec<MemberRec>) -> Option<Space> {
        let me = Fingerprint::parse(&rec.me)?;
        let admin = Fingerprint::parse(&rec.admin)?;
        let members = members
            .into_iter()
            .filter_map(|member| Some((Fingerprint::parse(&member.id)?, member)))
            .collect();
        Some(Space {
            repos: Repos::of(&rec, Vec::new()),
            lanes: Lanes::default(),
            agents: Agents::default(),
            rec,
            me,
            admin,
            members,
            live: HashMap::new(),
            index: VecDeque::new(),
            shared: Vec::new(),
            drafts: Vec::new(),
            own: Local::default(),
            own_more: BTreeMap::new(),
            own_sent: None,
            own_checked: None,
            check_every: Duration::ZERO,
            own_changed: Instant::now(),
            places_sent: None,
            bucket: Bucket::new(POSTS_A_MINUTE, POSTS_A_MINUTE),
            seen: BTreeMap::new(),
            transfers: HashMap::new(),
            started: HashMap::new(),
            not_known: false,
            knock: None,
        })
    }

    /// Whether this computer is a member, as far as it knows. When not, the link of the
    /// workspace is one to join with.
    pub(crate) fn is_in(&self) -> bool {
        !self.rec.removed && !self.not_known
    }

    /// Whether this computer and the admin's are connected.
    pub(crate) fn meets_admin(&self) -> bool {
        self.live.get(&self.admin).is_some_and(|live| live.connected)
    }

    pub(crate) fn id(&self) -> &str {
        &self.rec.id
    }

    pub(crate) fn is_admin(&self) -> bool {
        self.me == self.admin && self.rec.role == ADMIN
    }

    /// Whether this computer may post, share and fetch.
    pub(crate) fn takes_part(&self) -> bool {
        !self.rec.removed && self.rec.role != VIEWER
    }

    pub(crate) fn role_of(&self, member: &Fingerprint) -> &str {
        self.members.get(member).map_or("", |m| m.role.as_str())
    }

    pub(crate) fn name_of(&self, member: &Fingerprint) -> String {
        self.members.get(member).map(|m| m.name.clone()).unwrap_or_default()
    }

    /// This computer was off the list and is let in again: the workspace goes on where the
    /// records of `old` stopped. The posts stay, and so do everybody's numbers: the others do
    /// not take a post whose number they know. What members of today offered stays with what
    /// was fetched of it, until their next list. This computer's own offers ended when it
    /// heard that it was off: its person makes them again. One that never heard it goes on.
    /// Whether the agents of members may work here is asked again when this computer was taken
    /// off: that was said to the ones who were in the workspace then.
    pub(crate) fn go_on_from(&mut self, old: &Space) {
        self.rec.last_seq = old.rec.last_seq;
        self.rec.heads = old.rec.heads.clone();
        self.rec.agents_read = old.rec.agents_read;
        self.rec.show_open = old.rec.show_open;
        self.rec.agents_here = old
            .rec
            .agents_here
            .filter(|_| !old.rec.removed && old.admin == self.admin);
        self.rec.runs_here = old.rec.runs_here && self.rec.agents_here == Some(true);
        self.rec.created_at = old.rec.created_at;
        self.index = old.index.clone();
        self.drafts = old.drafts.clone();
        let offers = old.shared.iter().filter(|shared| {
            let owner = Fingerprint::parse(&shared.member).filter(|id| *id != self.me || !old.rec.removed);
            owner.is_some_and(|id| matches!(self.role_of(&id), PARTICIPANT | ADMIN))
        });
        self.shared = offers.cloned().collect();
    }

    /// The members that are neither this computer nor gone.
    pub(crate) fn others(&self) -> impl Iterator<Item = (&Fingerprint, &MemberRec)> {
        self.members.iter().filter(|(id, m)| **id != self.me && !m.left)
    }

    /// `online`, `away` or `never`.
    pub(crate) fn state_of(&self, member: &Fingerprint, away: Duration) -> &'static str {
        let live = self.live.get(member);
        let heard = live.and_then(|l| l.heard);
        let connected = live.is_some_and(|l| l.connected);
        let seen_before = self.members.get(member).is_some_and(|m| m.last_seen.is_some());
        match heard {
            Some(at) if connected && at.elapsed() < away => "online",
            Some(_) => "away",
            None if seen_before => "away",
            None => "never",
        }
    }

    /// A member's name as a part of a ref and of a `note:` line: plain letters, and told
    /// apart from another member of the same name.
    pub(crate) fn slug_of(&self, member: &Fingerprint) -> String {
        let slug = |name: &str| match argus_projects::checkout::slug(name) {
            slug if slug.is_empty() => "member".to_string(),
            slug => slug,
        };
        let own = slug(&self.name_of(member));
        let twice = self.members.iter().any(|(id, m)| id != member && slug(&m.name) == own);
        match twice {
            true => format!("{own}-{}", &member.hex()[..6]),
            false => own,
        }
    }
}

/// A join this computer started and has not finished.
pub(crate) struct Pending {
    /// The project that stands for the first repository, empty for none.
    pub project_id: String,
    /// The user's name as it was typed.
    pub name: String,
    /// Why it could not be finished after the host admitted it.
    pub failed: Option<String>,
}

/// Whether the address the link should listen on is one of this computer's now.
pub(crate) enum LinkPlace {
    /// It is there. So it is when the link is off, and for an address the link never binds
    /// to: then the link says itself why it does not start there.
    Here,
    /// The link belongs at another address, in a network the person said yes to. It goes on
    /// there by itself.
    Moves(Address),
    /// It is gone: another Wi-Fi, a new lease, a VPN that went off. No address of now is in
    /// a network the person said yes to, and these are the ones there are.
    Gone(Vec<Address>),
}

/// A workspace this computer was admitted to and could not take: its host is told goodbye.
struct Farewell {
    workspace: String,
    host: Fingerprint,
    told: Option<Instant>,
    until: Instant,
}

/// So long the connection stays for a goodbye that was sent. A host that heard it closes the
/// connection itself; it stays longer only when the two have another workspace too, or when
/// the network is slow, and then the goodbye would be lost with it.
const HEARS: Duration = Duration::from_secs(5);

pub(crate) struct State {
    pub config: TeamConfig,
    loaded: bool,
    pub spaces: BTreeMap<String, Space>,
    pub pending: HashMap<String, Pending>,
    farewells: Vec<Farewell>,
    retry_at: Option<Instant>,
}

impl State {
    /// This computer wants into `workspace` after all: a goodbye that its host could not be
    /// told yet is no longer said. True when there was one.
    pub(crate) fn drop_farewell(&mut self, workspace: &str) -> bool {
        let before = self.farewells.len();
        self.farewells.retain(|farewell| farewell.workspace != workspace);
        self.farewells.len() != before
    }
}

pub(crate) struct Inner {
    pub link: Link,
    pub data_dir: PathBuf,
    pub pace: Pace,
    pub state: Mutex<State>,
    known: Mutex<Known>,
    events: Mutex<Option<Events>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    looker: Mutex<Option<JoinHandle<()>>>,
    pub movers: Movers,
    pub core: Core,
    pub there: There,
    /// Why nobody of a workspace answers. Taken after the state.
    pub looks: Arc<Mutex<Looks>>,
    pub firewall: Firewall,
    pub stop: AtomicBool,
    /// This computer fetches a branch. One at a time.
    pub busy: AtomicBool,
    /// How many branches the others fetch from here right now.
    pub serving: AtomicUsize,
}

/// The team workspaces of this computer. One per daemon.
///
/// [`Team::new`] binds nothing and starts no thread. [`Team::start`] reads what is stored,
/// starts the worker and, when the user's switch is on, the link. [`Team::handle`]
/// answers the local API.
pub struct Team {
    pub(crate) inner: Arc<Inner>,
}

/// Nothing of a teammate is ever written here: the texts are fixed.
pub(crate) fn complain(what: &'static str) {
    complain_of(what, "", "");
}

/// The same about one thing that has an id, with a fixed text for the reason. An id has no name
/// and no path in it.
pub(crate) fn complain_of(what: &'static str, id: &str, why: &'static str) {
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(24)
        .collect();
    let parts = [what, &id, why].into_iter().filter(|part| !part.is_empty());
    eprintln!("argus: team: {}", parts.collect::<Vec<_>>().join(": "));
}

impl Team {
    /// The team of the data folder `data_dir`, with this computer's identity (made when
    /// there is none) and the stored choices. Nothing is bound yet.
    pub fn new(data_dir: &Path) -> Result<Team> {
        Team::with_options(data_dir, TeamOptions::default())
    }

    pub fn with_options(data_dir: &Path, options: TeamOptions) -> Result<Team> {
        let identity = Identity::load_or_make(data_dir).context("the device identity of the team link")?;
        // A file that cannot be read must not shut the settings page out: the link is
        // off, and the next `POST team` writes a good file.
        let config = TeamConfig::load(data_dir).unwrap_or_else(|_| {
            complain("team.json could not be read: the link is off until its settings are saved again");
            TeamConfig::default()
        });
        let program = firewall::program(options.link.lab);
        #[cfg(test)]
        let program = options.firewall.or(program);
        let (link, events) = Link::new(identity, options.link);
        Ok(Team {
            inner: Arc::new(Inner {
                link,
                data_dir: data_dir.to_path_buf(),
                pace: options.pace,
                state: Mutex::new(State {
                    config,
                    loaded: false,
                    spaces: BTreeMap::new(),
                    pending: HashMap::new(),
                    farewells: Vec::new(),
                    retry_at: None,
                }),
                known: Mutex::new(Known::default()),
                events: Mutex::new(Some(events)),
                worker: Mutex::new(None),
                looker: Mutex::new(None),
                movers: Movers::default(),
                core: Core::default(),
                there: There::default(),
                looks: Arc::default(),
                firewall: Firewall::new(program),
                stop: AtomicBool::new(false),
                busy: AtomicBool::new(false),
                serving: AtomicUsize::new(0),
            }),
        })
    }

    /// Read the stored workspaces, start the worker thread and, when the switch is on and
    /// an address is chosen, the link. A second call does nothing.
    pub fn start(&self, host: &Arc<dyn Host>) {
        self.inner.load(&**host);
        let Some(events) = lock(&self.inner.events).take() else {
            return;
        };
        let bind = self.inner.state().config.bind();
        if let Some(bind) = bind {
            // An error stays in the link's status, and the worker tries again.
            let _ = self.inner.link.start(bind);
        }
        let (inner, to) = (self.inner.clone(), host.clone());
        let worker = std::thread::Builder::new()
            .name("argus-team-work".to_string())
            .spawn(move || inner.work(&to, &events));
        match worker {
            Ok(worker) => *lock(&self.inner.worker) = Some(worker),
            Err(_) => complain("the worker thread could not start"),
        }
        let (inner, host) = (self.inner.clone(), host.clone());
        let looker = std::thread::Builder::new()
            .name("argus-team-look".to_string())
            .spawn(move || inner.look(&host));
        match looker {
            Ok(looker) => *lock(&self.inner.looker) = Some(looker),
            Err(_) => complain("the thread that looks at the repositories could not start"),
        }
    }

    /// Close the link and end the worker, for a daemon about to exit.
    pub fn close(&self) {
        self.inner.stop.store(true, SeqCst);
        // The worker first: it would start a link again that stopped.
        if let Some(worker) = lock(&self.inner.worker).take() {
            let _ = worker.join();
        }
        // The looker sees the sign as soon as its program is done. In a long history that can
        // take half a minute, and it only reads: nobody waits longer than this for it.
        if let Some(looker) = lock(&self.inner.looker).take() {
            let until = Instant::now() + LOOKER_ENDS;
            while !looker.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            if looker.is_finished() {
                let _ = looker.join();
            }
        }
        self.inner.close_core();
        self.inner.close_lanes();
        self.inner.link.stop();
    }

    /// The link below, for the daemon's own looks at it.
    pub fn link(&self) -> &Link {
        &self.inner.link
    }
}

impl Drop for Team {
    fn drop(&mut self) {
        self.close();
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn role_known(role: &str) -> bool {
    matches!(role, ADMIN | PARTICIPANT | VIEWER)
}

/// The name of a worktree's folder as it is told: no path, and one line.
pub(crate) fn tree_name(name: &str) -> String {
    clean_line(name.rsplit(['/', '\\']).next().unwrap_or_default(), 120)
}

/// What a computer says of itself, as it is sent and as it is taken: names only, no path
/// out of the repository, and no more than the limits.
pub(crate) fn clean_local(local: &Local) -> Local {
    let worktree = |tree: &Worktree| {
        let branch = match check_branch(&tree.branch) {
            Ok(()) => tree.branch.clone(),
            Err(_) => String::new(),
        };
        let mut changed: Vec<String> = tree.changed_files.iter().filter_map(|p| clean_path(p)).collect();
        changed.sort();
        changed.dedup();
        changed.truncate(CHANGED_FILES);
        Worktree {
            name: tree_name(&tree.name),
            branch,
            head: if is_commit_id(&tree.head) {
                tree.head.clone()
            } else {
                String::new()
            },
            dirty: tree.dirty,
            changed_count: tree.changed_count.clamp(changed.len(), 1_000_000),
            changed_files: changed,
            lane: tree.lane.clone().filter(|lane| crate::lanes::is_lane_id(lane)),
            open: tree.open,
        }
    };
    let running = |run: &Running| Running {
        issue: run.issue.clamp(0, i64::from(u32::MAX)),
        agent: run.agent,
        task: run.task.min(10_000),
        of: run.of.min(10_000),
    };
    Local {
        worktrees: local.worktrees.iter().take(WORKTREES_MAX).map(worktree).collect(),
        running: local.running.iter().take(RUNNING_MAX).map(running).collect(),
    }
}

/// The message `of(n)` with the largest `n` up to `most` with which it fits one frame. The
/// link takes nothing larger, and nobody would hear of a message that was dropped. `of(0)`
/// is taken to fit.
pub(crate) fn fitting(most: usize, of: impl Fn(usize) -> Msg) -> Msg {
    let fits = |msg: &Msg| wire::encode(msg).is_ok();
    let whole = of(most);
    if fits(&whole) {
        return whole;
    }
    // `low` fits and `high` does not.
    let (mut low, mut high) = (0, most);
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        match fits(&of(middle)) {
            true => low = middle,
            false => high = middle,
        }
    }
    of(low)
}

impl Inner {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// What the looker found. Never held together with a wait; taken after the state.
    pub(crate) fn known(&self) -> MutexGuard<'_, Known> {
        lock(&self.known)
    }

    pub(crate) fn me(&self) -> Fingerprint {
        self.link.fingerprint()
    }

    /// Waits for `time` on a thread that may wait. False when the daemon is about to exit.
    pub(crate) fn pause(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while !self.stop.load(SeqCst) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        false
    }

    /// Read the workspaces from the store, once.
    pub(crate) fn load(&self, host: &dyn Host) {
        let mut st = self.state();
        if st.loaded {
            return;
        }
        st.loaded = true;
        let rows = Rows(host.store());
        let me = self.me();
        let Ok(workspaces) = rows.workspaces() else {
            complain("the stored workspaces could not be read");
            return;
        };
        for mut rec in workspaces {
            let members = rows.members(&rec.id).unwrap_or_default();
            // A workspace of another identity of this computer: the others do not know this one.
            if rec.me != me.hex() {
                rec.removed = true;
            }
            let Some(mut space) = Space::new(rec, members) else {
                continue;
            };
            let posts = rows.posts(space.id(), i64::MIN).unwrap_or_default();
            space.index = posts
                .iter()
                .map(|post| (post.seq, crate::records::post_id(space.id(), &post.author, post.n)))
                .collect();
            for post in &posts {
                space.agents.heard(post);
                space.note_named(post);
            }
            space.shared = rows.shared(space.id()).unwrap_or_default();
            space.drafts = rows.drafts(space.id()).unwrap_or_default();
            self.load_life(host, &mut space);
            self.allow(&space);
            st.spaces.insert(space.id().to_string(), space);
        }
        if rows.sweep().is_err() {
            complain("what is left of workspaces that are gone could not be deleted");
        }
        self.cut_doubles(host, &mut st);
        // What a transfer that was cut left behind.
        let _ = std::fs::remove_dir_all(self.data_dir.join(crate::identity::FOLDER).join("tmp"));
    }

    /// Read what belongs to this life of the workspace: its repositories, its rules and its
    /// branches.
    pub(crate) fn load_life(&self, host: &dyn Host, space: &mut Space) {
        let (rows, life) = (Rows(host.store()), space.rec.life());
        space.repos = Repos::of(&space.rec, rows.repos(&life).unwrap_or_default());
        space.agents.rules = rows.rules(&life).ok().flatten().unwrap_or_default();
        space.lanes = self.load_lanes(host, &space.rec);
    }

    /// Where to dial a member: where it was last seen, then what the admin's list says.
    pub(crate) fn dial(&self, member: &MemberRec) -> Vec<SocketAddr> {
        let lab = self.link.lab();
        let mut out: Vec<SocketAddr> = Vec::new();
        for text in member.seen.iter().chain(&member.addresses) {
            let Ok(address) = text.parse::<SocketAddr>() else {
                continue;
            };
            if net::is_private_source(address.ip(), lab) && address.port() != 0 && !out.contains(&address) {
                out.push(address);
            }
        }
        out.truncate(4);
        out
    }

    /// Tell the link who may connect for `space`.
    pub(crate) fn allow(&self, space: &Space) {
        if space.rec.removed {
            self.link.drop_workspace(space.id());
            return;
        }
        let members = space
            .others()
            .map(|(id, member)| Member {
                fingerprint: *id,
                addresses: self.dial(member),
            })
            .collect();
        self.link.set_workspace(space.id(), members);
    }

    /// One message to every member of `space` that is connected.
    pub(crate) fn broadcast(&self, space: &Space, msg: &Msg) {
        for (id, _) in space.others() {
            let _ = self.link.send(id, msg);
        }
    }

    /// The connected members of `space` whose Argus knows every message of this one. An
    /// earlier Argus drops a message it does not know, but it need not get it at all.
    pub(crate) fn knowing(&self, space: &Space) -> Vec<Fingerprint> {
        let knows = |id: &Fingerprint| space.live.get(id).is_some_and(|l| l.connected && l.told.v >= LANES);
        space.others().map(|(id, _)| *id).filter(knows).collect()
    }

    /// One message to every member of [`Inner::knowing`].
    pub(crate) fn broadcast_known(&self, space: &Space, msg: &Msg) {
        for member in self.knowing(space) {
            let _ = self.link.send(&member, msg);
        }
    }

    /// The member list as the admin sends it.
    pub(crate) fn wire_members(&self, space: &Space) -> Vec<WireMember> {
        let own = self.link.status().bound.map(|bound| bound.to_string());
        space
            .members
            .iter()
            .filter(|(_, member)| !member.left)
            .map(|(id, member)| WireMember {
                id: member.id.clone(),
                name: member.name.clone(),
                role: member.role.clone(),
                addresses: match *id == space.me {
                    true => own.iter().cloned().collect(),
                    false => self.dial(member).iter().map(SocketAddr::to_string).collect(),
                },
            })
            .collect()
    }

    pub(crate) fn members_msg(&self, space: &Space) -> Msg {
        Msg::Members {
            w: space.id().to_string(),
            name: space.rec.name.clone(),
            members: self.wire_members(space),
        }
    }

    /// What this computer offers in `space`, the newest first. A list that is too long for
    /// one message is told without its oldest offers.
    pub(crate) fn shares_msg(space: &Space) -> Msg {
        let me = space.me.hex();
        let mut own: Vec<&SharedRec> = space.shared.iter().filter(|shared| shared.member == me).collect();
        own.sort_by_key(|shared| std::cmp::Reverse(shared.shared_at));
        let offer = |shared: &&SharedRec| WireShared {
            sid: shared.sid.clone(),
            branch: shared.branch.clone(),
            head: shared.head.clone(),
            files: shared.files,
            shared_at: shared.shared_at,
        };
        fitting(own.len(), |count| Msg::Shares {
            w: space.id().to_string(),
            list: own.iter().take(count).map(offer).collect(),
        })
    }

    /// What this computer tells of itself in `space`: a viewer only that it is there. Many
    /// worktrees with many changed files do not fit one message: then each of them names
    /// fewer files, and still says how many there are.
    pub(crate) fn presence_msg(space: &Space) -> Msg {
        let local = match space.rec.role == VIEWER {
            true => Local::default(),
            false => clean_local(&space.own),
        };
        fitting(CHANGED_FILES, |names| {
            let mut worktrees = local.worktrees.clone();
            for tree in &mut worktrees {
                tree.changed_files.truncate(names);
            }
            Msg::Presence {
                w: space.id().to_string(),
                worktrees,
                running: local.running.clone(),
            }
        })
    }

    // -----------------------------------------------------------------------------------
    // The worker
    // -----------------------------------------------------------------------------------

    fn work(self: &Arc<Inner>, host: &Arc<dyn Host>, events: &Events) {
        let mut ticked = Instant::now();
        while !self.stop.load(SeqCst) {
            if let Some(event) = events.recv_timeout(self.pace.tick.min(Duration::from_millis(250))) {
                self.on_event(host, event);
            }
            if ticked.elapsed() >= self.pace.tick {
                ticked = Instant::now();
                self.tick();
                self.tick_lanes(host);
                self.tick_core(host);
                self.pay_all();
            }
        }
    }

    fn on_event(self: &Arc<Inner>, host: &Arc<dyn Host>, event: Event) {
        match event {
            Event::MemberConnected { member, address } => self.connected(&**host, member, address),
            Event::MemberGone { member, why } => self.gone(&**host, member, why),
            Event::Frame { from, frame } => {
                if let Ok(msg) = serde_json::from_value::<Msg>(frame) {
                    self.on_msg(&**host, from, msg);
                }
            }
            Event::Stream { from, header, stream } => self.on_stream(host, from, header, stream),
            Event::JoinResult { id, state } => {
                if let crate::JoinState::Joined { data } = state {
                    self.joined(&**host, &id, data);
                }
            }
            // One that waits for the click is shown from the link's own list when the app
            // asks. For the others the click was made with the invite.
            Event::JoinRequest(request) => self.let_in(&**host, &request),
            Event::Stopped { .. } => {}
        }
    }

    /// The first frame of a stream says what the member wants. One this version does not know
    /// is refused by letting go of the stream.
    fn on_stream(self: &Arc<Inner>, host: &Arc<dyn Host>, from: Fingerprint, header: Value, stream: Stream) {
        match header.get("t").and_then(Value::as_str) {
            Some("lane") => {
                if let Ok(ask) = serde_json::from_value::<LaneFetch>(header) {
                    self.serve_lane(host, from, ask, stream);
                }
            }
            Some("changes") => {
                if let Ok(ask) = serde_json::from_value::<ChangesAsk>(header) {
                    self.serve_changes(host, from, ask, stream);
                }
            }
            Some("core") => {
                if let Ok(ask) = serde_json::from_value::<CoreAsk>(header) {
                    self.serve_core(host, from, ask, stream);
                }
            }
            _ => self.serve_fetch(host, from, header, stream),
        }
    }

    /// What is due on the worker: the link that should be on, goodbyes, questions that were
    /// not answered. This computer's own state is the looker's work, which asks git.
    pub(crate) fn tick(&self) {
        self.keep_link_on();
        self.firewall.watch(self.link.status().since, self.pace.firewall);
        self.look_for_the_lost();
        self.finish_farewells();
        for member in self.link.take_not_known() {
            self.not_known(member);
        }
        {
            let mut st = self.state();
            let known: Vec<String> = self.link.joins().into_iter().map(|join| join.id).collect();
            st.pending.retain(|id, _| known.contains(id));
        }
        self.say_here();
        self.ask_again();
    }

    /// Tell every workspace again and again that this computer is there, in the message an
    /// earlier Argus knows too. The looker tells what changed, but it waits for git: in a large
    /// repository for longer than the others wait until they call a member away.
    fn say_here(&self) {
        let mut st = self.state();
        for space in st.spaces.values_mut().filter(|space| !space.rec.removed) {
            if space.own_sent.is_none_or(|at| at.elapsed() >= self.pace.repeat) {
                space.own_sent = Some(Instant::now());
                self.broadcast(space, &Inner::presence_msg(space));
            }
        }
    }

    /// Store the workspace's own record.
    pub(crate) fn keep(&self, host: &dyn Host, space: &Space) {
        let stored = workspace_record(&space.rec, host.now()).and_then(|record| Rows(host.store()).put(&[record]));
        if stored.is_err() {
            complain("a workspace could not be stored");
        }
    }

    pub(crate) fn keep_member(&self, host: &dyn Host, space: &Space, member: &Fingerprint) {
        let Some(rec) = space.members.get(member) else {
            return;
        };
        let stored = member_record(space.id(), rec, host.now()).and_then(|record| Rows(host.store()).put(&[record]));
        if stored.is_err() {
            complain("a member could not be stored");
        }
    }

    pub(crate) fn link_place(&self, config: &TeamConfig) -> LinkPlace {
        let bindable = config.bind().filter(|bind| net::may_bind(bind.ip(), self.link.lab()));
        let Some(bind) = bindable else {
            return LinkPlace::Here;
        };
        let now = self.link.addresses();
        match config.place(&now) {
            Some(place) if place.ip == bind.ip() => LinkPlace::Here,
            Some(place) => LinkPlace::Moves(place.clone()),
            None => LinkPlace::Gone(now),
        }
    }

    /// The link is on, and at the address it belongs to, when the user's switch says so. One
    /// that stopped by itself, or could not be bound, is tried again. One whose address is
    /// gone goes on in a network the person said yes to, and in no other.
    fn keep_link_on(&self) {
        let mut st = self.state();
        if self.stop.load(SeqCst) {
            return;
        }
        let status = self.link.status();
        match self.link_place(&st.config) {
            // A socket on an address this computer no longer has hears nobody and says
            // nothing. Closed, it is bound again as soon as the address is back.
            LinkPlace::Gone(_) => {
                drop(st);
                if status.listening {
                    self.link.stop();
                }
                return;
            }
            LinkPlace::Moves(address) => {
                st.config.address = Some(address.ip);
                st.retry_at = None;
                self.keep_config(&st.config);
            }
            LinkPlace::Here => {}
        }
        let Some(bind) = st.config.bind() else {
            // The switch went off while the link was being bound.
            drop(st);
            if status.listening {
                self.link.stop();
            }
            return;
        };
        if status.bound.map(|at| (at.ip(), at.port())) == Some((bind.ip(), bind.port())) {
            if st.config.networks.is_empty() {
                self.remember_first(&mut st.config);
            }
            return;
        }
        // Without a port that is bound: again, but not all the time. Bound somewhere else:
        // the address changed a moment ago.
        let waits = st.retry_at.is_some_and(|at| Instant::now() < at);
        if waits && !status.listening {
            return;
        }
        st.retry_at = Some(Instant::now() + self.pace.restart);
        drop(st);
        let _ = self.link.rebind(bind);
    }

    /// An earlier Argus did not write down the network its link was turned on in. The person
    /// said yes to it there and then.
    fn remember_first(&self, config: &mut TeamConfig) {
        let now = self.link.addresses();
        if let Some(address) = now.iter().find(|address| Some(address.ip) == config.address) {
            config.remember(address);
            self.keep_config(config);
        }
    }

    fn keep_config(&self, config: &TeamConfig) {
        if config.save(&self.data_dir).is_err() {
            complain("the settings of the team link could not be stored");
        }
    }

    fn finish_farewells(&self) {
        let mut st = self.state();
        let now = Instant::now();
        let over = |f: &Farewell| f.told.is_some_and(|at| at.elapsed() >= HEARS) || now >= f.until;
        let (done, kept): (Vec<Farewell>, Vec<Farewell>) = st.farewells.drain(..).partition(over);
        st.farewells = kept;
        for farewell in done {
            if !st.spaces.get(&farewell.workspace).is_some_and(Space::is_in) {
                self.link.drop_workspace(&farewell.workspace);
            }
        }
    }

    /// Connect to `host` only to say that this computer does not take the workspace, or
    /// has left it while `host` could not be told.
    pub(crate) fn farewell(&self, st: &mut State, workspace: &str, host: Fingerprint, addresses: Vec<SocketAddr>) {
        self.open_for(workspace, host, addresses);
        // At once when the two are connected already, through another workspace: no
        // `connected` event will come for it. Else when the connection is there.
        let bye = Msg::Bye {
            w: workspace.to_string(),
        };
        let told = self.link.send(&host, &bye).is_ok().then(Instant::now);
        Self::keep_farewell(st, workspace, host, told);
    }

    /// The host was sent a goodbye on the connection that is there: it stays until it is heard.
    pub(crate) fn let_hear(&self, st: &mut State, workspace: &str, host: Fingerprint, addresses: Vec<SocketAddr>) {
        self.open_for(workspace, host, addresses);
        Self::keep_farewell(st, workspace, host, Some(Instant::now()));
    }

    /// Of `workspace` only the connection to `host` is left.
    fn open_for(&self, workspace: &str, host: Fingerprint, addresses: Vec<SocketAddr>) {
        let host = Member {
            fingerprint: host,
            addresses,
        };
        self.link.set_workspace(workspace, vec![host]);
    }

    fn keep_farewell(st: &mut State, workspace: &str, host: Fingerprint, told: Option<Instant>) {
        st.farewells.push(Farewell {
            workspace: workspace.to_string(),
            host,
            told,
            until: Instant::now() + Duration::from_secs(30),
        });
    }

    // -----------------------------------------------------------------------------------
    // What the link tells
    // -----------------------------------------------------------------------------------

    fn connected(&self, host: &dyn Host, member: Fingerprint, address: SocketAddr) {
        let mut st = self.state();
        for farewell in st.farewells.iter_mut().filter(|f| f.host == member && f.told.is_none()) {
            let bye = Msg::Bye {
                w: farewell.workspace.clone(),
            };
            farewell.told = self.link.send(&member, &bye).is_ok().then(Instant::now);
        }
        for space in st.spaces.values_mut() {
            self.meet(host, space, member, address, false);
        }
    }

    /// `member` is connected at `address`: when it belongs to `space`, note that and tell
    /// it what a member is told first. The link says "connected" once for a connection,
    /// whatever the number of workspaces two computers share, so this is also called for
    /// a workspace or a member that comes later, with `later`: the other computer may not
    /// have the workspace yet at that moment, and its next hello is answered once more.
    fn meet(&self, host: &dyn Host, space: &mut Space, member: Fingerprint, address: SocketAddr, later: bool) {
        let known = space.members.get(&member).is_some_and(|m| !m.left);
        if space.rec.removed || !known || member == space.me {
            return;
        }
        if member == space.admin {
            (space.not_known, space.knock) = (false, None);
        }
        let live = space.live.entry(member).or_default();
        // What it told on an earlier connection is over; what it tells on this one, through
        // another workspace too, stays.
        if !later || !live.connected {
            live.told = Told::default();
            live.places.clear();
        }
        live.connected = true;
        live.heard = Some(Instant::now());
        live.answer = later;
        let seen = Some(address.to_string());
        let moved = space.members.get(&member).is_some_and(|m| m.seen != seen);
        if let Some(rec) = space.members.get_mut(&member) {
            rec.seen = seen;
            rec.last_seen = Some(host.now());
        }
        self.keep_member(host, space, &member);
        self.greet(space, member, moved);
    }

    /// The computer of `member` does not know this one. When it is the admin's, this
    /// computer was taken off the list while it was away. Nothing is lost here by that word,
    /// but from now on the workspace's link asks to be let in, and one that was pasted a
    /// moment ago ([`Inner::found_again`]) does so at once.
    fn not_known(&self, member: Fingerprint) {
        let mut st = self.state();
        let mut knocks: Vec<(String, Knock)> = Vec::new();
        let theirs = |space: &&mut Space| space.admin == member && !space.rec.removed;
        for space in st.spaces.values_mut().filter(theirs) {
            space.not_known = true;
            if let Some(knock) = space.knock.take() {
                knocks.push((space.rec.project_id.clone(), knock));
            }
        }
        for (project_id, knock) in knocks {
            if let Ok(id) = self.link.join(&knock.link, &knock.code, &knock.name) {
                let (name, failed) = (knock.name, None);
                st.pending.insert(
                    id,
                    Pending {
                        project_id,
                        name,
                        failed,
                    },
                );
            }
        }
    }

    /// What a member is told first: how far its posts are known here, the member list
    /// (from the admin; to everybody when the member `moved`), the branches this
    /// computer shares and its own state.
    fn greet(&self, space: &Space, member: Fingerprint, moved: bool) {
        let hello = Msg::Hello {
            w: space.id().to_string(),
            heads: space.rec.heads.clone(),
            v: KNOWS,
        };
        let _ = self.link.send(&member, &hello);
        if space.is_admin() {
            let list = self.members_msg(space);
            if moved {
                // Everybody learns where it is now.
                self.broadcast(space, &list);
            } else {
                let _ = self.link.send(&member, &list);
            }
        }
        if space.takes_part() {
            let _ = self.link.send(&member, &Inner::shares_msg(space));
        }
        let _ = self.link.send(&member, &Inner::presence_msg(space));
    }

    /// The rest of [`Inner::greet`], for a member that said it knows these words.
    fn greet_more(&self, space: &mut Space, member: Fingerprint) {
        self.greet_repos(space, member);
        self.greet_agents(space, member);
        self.tell_places(space, Some(member), &[]);
        self.greet_lanes(space, member);
    }

    /// [`Inner::meet`] for the members of `space` (all, or those in `only`) that the link
    /// is connected to already, through another workspace.
    pub(crate) fn meet_connected(&self, host: &dyn Host, space: &mut Space, only: Option<&[Fingerprint]>) {
        for peer in self.link.status().peers.iter().filter(|peer| peer.connected) {
            if only.is_none_or(|only| only.contains(&peer.member)) {
                self.meet(host, space, peer.member, peer.address, true);
            }
        }
    }

    fn gone(&self, host: &dyn Host, member: Fingerprint, why: &'static str) {
        let mut st = self.state();
        for farewell in st.farewells.iter_mut().filter(|f| f.host == member) {
            match why == CUT_BY_THE_OTHER_SIDE {
                // It heard the goodbye.
                true => farewell.until = Instant::now(),
                // What was on its way is lost: it is said again on the next connection.
                false => farewell.told = None,
            }
        }
        for space in st.spaces.values_mut() {
            if !space.members.contains_key(&member) || member == space.me {
                continue;
            }
            if let Some(live) = space.live.get_mut(&member) {
                live.connected = false;
                live.told = Told::default();
            }
            self.lanes_gone(space, member);
            if let Some(rec) = space.members.get_mut(&member) {
                rec.last_seen = Some(host.now());
            }
            self.keep_member(host, space, &member);
            // The admin's link closed the door: this computer is off its list.
            let admin_left = space.members.get(&member).is_some_and(|m| m.left);
            if member == space.admin && why == CUT_BY_THE_OTHER_SIDE && !admin_left && !space.rec.removed {
                space.rec.removed = true;
                self.keep(host, space);
                self.allow(space);
            }
        }
    }

    fn on_msg(&self, host: &dyn Host, from: Fingerprint, msg: Msg) {
        let mut st = self.state();
        let Some(space) = st.spaces.get_mut(msg.workspace()) else {
            return;
        };
        // Every message: is the sender a member of this workspace, and what may it do?
        let Some(sender) = space.members.get(&from) else {
            // It was taken off this list while it was away, and is connected through another
            // workspace: nothing else tells it. A list without it does, and names nobody
            // but the admin.
            if space.is_admin() && matches!(msg, Msg::Hello { .. }) {
                let admin = WireMember {
                    id: space.me.hex(),
                    role: ADMIN.to_string(),
                    ..WireMember::default()
                };
                let list = Msg::Members {
                    w: space.id().to_string(),
                    name: String::new(),
                    members: vec![admin],
                };
                let _ = self.link.send(&from, &list);
            }
            return;
        };
        if space.rec.removed || sender.left || from == space.me || !role_known(&sender.role) {
            return;
        }
        let role = sender.role.clone();
        let now = Instant::now();
        let live = space.live.entry(from).or_default();
        live.heard = Some(now);
        // A post has limits of its own: 30 new ones a minute, and what was missed. Every
        // other frame of a member shares one limit, and what is over it is dropped.
        if !matches!(msg, Msg::Post { .. }) && !live.frames.take(now) {
            return;
        }
        match msg {
            Msg::Hello { heads, v, .. } => self.on_hello(host, space, from, &heads, v),
            Msg::Members { name, members, .. } => {
                if from == space.admin && role == ADMIN {
                    self.on_members(host, space, &name, members);
                }
            }
            Msg::Presence { worktrees, running, .. } => {
                // A viewer says only that it is there.
                let local = match role == VIEWER {
                    true => Local::default(),
                    false => clean_local(&Local { worktrees, running }),
                };
                if let Some(live) = space.live.get_mut(&from) {
                    live.presence = Some(local);
                }
                if space.note_overlaps() {
                    self.keep(host, space);
                }
            }
            Msg::Post {
                n,
                at,
                kind,
                text,
                by,
                agent,
                refs,
                ..
            } => {
                if role == PARTICIPANT || role == ADMIN {
                    let post = PostRec {
                        seq: 0,
                        author: from.hex(),
                        n,
                        at,
                        kind,
                        text,
                        by,
                        agent,
                        name: String::new(),
                        refs,
                    };
                    self.on_post(host, space, from, post);
                }
            }
            Msg::Want { after, .. } => self.on_want(host, space, from, after),
            Msg::Caught { head, .. } => {
                if role == PARTICIPANT || role == ADMIN {
                    self.on_caught(host, space, from, head);
                }
            }
            Msg::Shares { list, .. } => {
                if role == PARTICIPANT || role == ADMIN {
                    self.on_shares(host, space, from, list);
                }
            }
            Msg::Bye { .. } => self.on_bye(host, space, from),
            // A viewer changes nothing for the others and has nothing to tell.
            _ if role == VIEWER => {}
            Msg::Repos {
                list,
                here,
                agents_here,
                ..
            } => {
                self.on_repos(host, space, from, list, here);
                if let Some(live) = space.live.get_mut(&from) {
                    live.agents_here = agents_here;
                }
            }
            Msg::Lanes { list, .. } => self.on_lanes(host, space, from, list),
            Msg::Heads { rid, list, .. } => self.on_heads(host, space, from, rid, list),
            Msg::Places {
                rid,
                worktrees,
                running,
                copies,
                guests,
                ..
            } => {
                let local = Local { worktrees, running };
                let told = Place { local, copies, guests };
                self.on_places(host, space, from, rid, told);
            }
            Msg::Agent { told, .. } => self.on_agent(space, from, told),
            Msg::Rules { rules, .. } => self.on_rules(host, space, from, rules),
            Msg::Ended { turn, why, .. } => self.on_ended(from, &turn, &why),
        }
    }

    fn on_hello(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, heads: &BTreeMap<String, u64>, v: u32) {
        let theirs = heads.get(&from.hex()).copied().unwrap_or(0);
        let known = space.rec.heads.get(&from.hex()).copied().unwrap_or(0);
        if theirs > known && matches!(space.role_of(&from), PARTICIPANT | ADMIN) {
            self.ask(space, from, theirs);
        }
        let may_post = matches!(space.role_of(&from), PARTICIPANT | ADMIN);
        let live = space.live.entry(from).or_default();
        let (answer, told_before) = (std::mem::take(&mut live.answer), live.told_mine);
        live.told_mine |= may_post;
        // It says which messages it knows. From now on it gets those of this version.
        let first = live.told.v < LANES && v >= LANES;
        live.told.v = v;
        if v < LANES {
            // Its user went back to an earlier Argus, which has no agent for this.
            (live.agent, live.here, live.agents_here) = (None, Vec::new(), false);
            live.places.clear();
        }
        if let Some(rec) = space.members.get_mut(&from).filter(|rec| rec.version != v) {
            rec.version = v;
            self.keep_member(host, space, &from);
        }
        if answer {
            // It was told while it may not have had this workspace: once more, now that it has.
            self.greet(space, from, false);
        }
        if first || answer && v >= LANES {
            self.greet_more(space, from);
        }
        // It knows a later post of this computer than this computer does (its records were
        // lost, or put back from a copy): no number is given out twice. Only a participant
        // or the admin is believed, and each of them once.
        let me = space.me.hex();
        let of_me = heads.get(&me).copied().unwrap_or(0);
        let mine = space.rec.heads.get(&me).copied().unwrap_or(0);
        if may_post && !told_before && of_me > mine && of_me - mine <= 1_000_000 {
            space.rec.heads.insert(me, of_me);
            self.keep(host, space);
        }
    }

    /// The admin's list replaces the stored one.
    fn on_members(&self, host: &dyn Host, space: &mut Space, name: &str, list: Vec<WireMember>) {
        if list.is_empty() || list.len() > MEMBERS_MAX {
            return;
        }
        let lab = self.link.lab();
        let mut next: BTreeMap<Fingerprint, MemberRec> = BTreeMap::new();
        for entry in list {
            let Some(id) = Fingerprint::parse(&entry.id) else {
                return;
            };
            // One admin, and it is the one this computer joined.
            if !role_known(&entry.role) || (entry.role == ADMIN) != (id == space.admin) {
                return;
            }
            let private = |text: &&String| {
                let address = text.parse::<SocketAddr>();
                address.is_ok_and(|a| net::is_private_source(a.ip(), lab) && a.port() != 0)
            };
            let old = space.members.get(&id);
            let name = match clean_line(&entry.name, NAME_CHARS) {
                name if name.is_empty() => "Member".to_string(),
                name => name,
            };
            let rec = MemberRec {
                id: id.hex(),
                name,
                role: entry.role,
                addresses: entry.addresses.iter().filter(private).take(4).cloned().collect(),
                seen: old.and_then(|m| m.seen.clone()),
                last_seen: old.and_then(|m| m.last_seen),
                left: false,
                version: old.map_or(0, |m| m.version),
            };
            if next.insert(id, rec).is_some() {
                return;
            }
        }
        if !next.contains_key(&space.admin) {
            return;
        }
        let (now, rows) = (host.now(), Rows(host.store()));
        let Some(me) = next.get(&space.me) else {
            // This computer is not on the list any more.
            space.rec.removed = true;
            self.keep(host, space);
            self.allow(space);
            return;
        };
        let let_in = space.rec.role == VIEWER && me.role != VIEWER;
        space.rec.role = me.role.clone();
        let name = clean_line(name, NAME_CHARS);
        if !name.is_empty() {
            space.rec.name = name;
        }
        space.rec.closed = false;
        let dropped: Vec<Fingerprint> = space
            .members
            .keys()
            .filter(|id| !next.contains_key(id))
            .copied()
            .collect();
        for id in &dropped {
            let _ = rows.delete_member(space.id(), &id.hex());
            space.live.remove(id);
            self.lanes_gone(space, *id);
            self.forget_shares(host, space, id);
        }
        // What a viewer shared is no longer on offer, and its work is not shown.
        let viewers: Vec<Fingerprint> = next
            .iter()
            .filter(|(_, m)| m.role == VIEWER)
            .map(|(id, _)| *id)
            .collect();
        for id in &viewers {
            self.forget_shares(host, space, id);
            self.shows_nothing(space, id);
        }
        let records: Result<Vec<_>> = next.values().map(|m| member_record(space.id(), m, now)).collect();
        let stored = records.and_then(|mut records| {
            records.push(workspace_record(&space.rec, now)?);
            rows.put(&records)
        });
        if stored.is_err() {
            complain("a member list could not be stored");
        }
        let came = |id: &&Fingerprint| space.members.get(*id).is_none_or(|old| old.left);
        let fresh: Vec<Fingerprint> = next.keys().filter(came).copied().collect();
        space.members = next;
        self.allow(space);
        // No new connection comes for one that is connected through another workspace.
        self.meet_connected(host, space, Some(&fresh));
        if let_in {
            // As a viewer it told the others nothing of this.
            space.own_sent = None;
            for member in self.knowing(space) {
                self.greet_more(space, member);
            }
        }
        if space.note_overlaps() {
            self.keep(host, space);
        }
    }

    /// `member` only reads from now on: nothing of its computer is shown any more.
    pub(crate) fn shows_nothing(&self, space: &mut Space, member: &Fingerprint) {
        if let Some(live) = space.live.get_mut(member) {
            live.presence = None;
            live.places.clear();
            live.here = Vec::new();
            live.agent = None;
        }
        self.lanes_gone(space, *member);
    }

    /// Drop what `member` shared: it is no longer there to give it.
    pub(crate) fn forget_shares(&self, host: &dyn Host, space: &mut Space, member: &Fingerprint) {
        let (hex, rows) = (member.hex(), Rows(host.store()));
        for shared in space.shared.iter().filter(|s| s.member == hex) {
            let _ = rows.delete_shared(space.id(), &shared.id());
        }
        space.shared.retain(|s| s.member != hex);
    }

    /// The whole list of what `from` shares replaces what was known of it.
    fn on_shares(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, list: Vec<WireShared>) {
        let (hex, now, rows) = (from.hex(), host.now(), Rows(host.store()));
        let mut next: Vec<SharedRec> = Vec::new();
        for entry in list.into_iter().take(SHARED_MAX) {
            let plain = entry.sid.len() == 16 && entry.sid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if !plain || check_branch(&entry.branch).is_err() || !is_commit_id(&entry.head) {
                continue;
            }
            if next.iter().any(|s| s.sid == entry.sid || s.branch == entry.branch) {
                continue;
            }
            let old = space.shared.iter().find(|s| s.member == hex && s.sid == entry.sid);
            next.push(SharedRec {
                sid: entry.sid,
                member: hex.clone(),
                branch: entry.branch,
                head: entry.head,
                files: entry.files.min(1_000_000),
                shared_at: entry.shared_at.clamp(0, now + 300),
                fetched: old.and_then(|s| s.fetched.clone()),
                worktree: old.and_then(|s| s.worktree.clone()),
            });
        }
        for old in space.shared.iter().filter(|s| s.member == hex) {
            if !next.iter().any(|s| s.sid == old.sid) {
                let _ = rows.delete_shared(space.id(), &old.id());
                space.transfers.remove(&old.id());
            }
        }
        let records: Result<Vec<_>> = next.iter().map(|s| shared_record(space.id(), s, now)).collect();
        if records.and_then(|records| rows.put(&records)).is_err() {
            complain("a list of shared branches could not be stored");
        }
        space.shared.retain(|s| s.member != hex);
        space.shared.extend(next);
    }

    fn on_bye(&self, host: &dyn Host, space: &mut Space, from: Fingerprint) {
        if space.is_admin() {
            // The list is this computer's: the member goes off it, and everybody hears.
            let name = space.name_of(&from);
            self.drop_member(host, space, &from);
            let text = format!("{name} left.");
            let _ = self.post_own(host, space, "left", &text, "argus", None, Refs::default());
            return;
        }
        if let Some(rec) = space.members.get_mut(&from) {
            rec.left = true;
        }
        self.keep_member(host, space, &from);
        // Its limits stay: leaving and coming back gives no fresh ones.
        self.shows_nothing(space, &from);
        if let Some(live) = space.live.get_mut(&from) {
            live.connected = false;
        }
        if from == space.admin {
            // Nobody can change the list from now on.
            space.rec.closed = true;
            self.keep(host, space);
        }
        self.allow(space);
    }

    /// The admin takes `member` off the list: its connection ends before this returns.
    pub(crate) fn drop_member(&self, host: &dyn Host, space: &mut Space, member: &Fingerprint) {
        space.members.remove(member);
        space.live.remove(member);
        self.lanes_gone(space, *member);
        let _ = Rows(host.store()).delete_member(space.id(), &member.hex());
        self.forget_shares(host, space, member);
        // It was told "joined" once. When it asks again it is a newcomer.
        self.link.forget_answer(space.id(), member);
        // The list without it, once to the member itself before the door closes: a
        // computer that stays connected through another workspace learns it from this.
        let list = self.members_msg(space);
        let _ = self.link.send(member, &list);
        self.allow(space);
        self.broadcast(space, &list);
        if space.note_overlaps() {
            self.keep(host, space);
        }
    }
}
