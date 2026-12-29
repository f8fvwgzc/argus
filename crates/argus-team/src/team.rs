//! The workspaces of this computer: what is kept, the one thread that reads the link's
//! events, and what each message of a teammate does.
//!
//! Nothing a message does goes beyond this crate's own records and the link: a post is
//! stored, a member list replaces the stored one, presence is kept in memory. Who sent a
//! message is the certificate of its connection. Whether that member belongs to the
//! workspace the message names, and whether its role allows the message, is checked for
//! every one of them, here.

use crate::host::{Host, Local, Running, Worktree, CHANGED_FILES};
use crate::proto::{Msg, WireMember, WireShared};
use crate::records::{
    member_record, post_record, shared_record, workspace_record, DraftRec, MemberRec, PostRec, Refs, Rows, SharedRec,
    WorkspaceRec,
};
use crate::text::{clean_line, clean_path, clean_text, NAME_CHARS, POST_CHARS};
use crate::{net, Event, Events, Fingerprint, Identity, Link, Member, Options, TeamConfig};
use anyhow::{Context, Result};
use argus_projects::bundle::{check_branch, is_commit_id};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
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
/// How long the answer to a question for posts may take before it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(2);
/// Frames of one member in one workspace that are no posts: so many in a minute (about 20
/// a second), and so many at once. Posts have limits of their own.
const FRAMES_A_MINUTE: u32 = 1_200;
const FRAMES_AT_ONCE: u32 = 40;

pub(crate) const ADMIN: &str = "admin";
pub(crate) const PARTICIPANT: &str = "participant";
pub(crate) const VIEWER: &str = "viewer";

/// When the workspace layer does what.
#[derive(Debug, Clone)]
pub struct Pace {
    /// How often the worker looks at its lists.
    pub tick: Duration,
    /// How often this computer's own state is looked at; a change is told at once.
    pub check: Duration,
    /// How often it is told without a change.
    pub repeat: Duration,
    /// A member nobody heard for this long is away.
    pub away: Duration,
    /// How long to wait before a link that stopped by itself is started again.
    pub restart: Duration,
    /// A branch that is on its way for longer than this is given up, on both computers.
    pub transfer: Duration,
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
        }
    }
}

/// The switches of a [`Team`]. The defaults are the ones the product uses.
#[derive(Debug, Clone, Default)]
pub struct TeamOptions {
    pub link: Options,
    pub pace: Pace,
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

/// What this computer knows of a member right now. Nothing of it is stored.
pub(crate) struct Live {
    pub connected: bool,
    pub heard: Option<Instant>,
    pub presence: Option<Local>,
    /// Its new posts.
    bucket: Bucket,
    /// Its posts that were missed here.
    catch: Bucket,
    /// Up to which of its posts a catch-up was asked for.
    catch_to: u64,
    /// Its questions for posts of this computer.
    wants: Bucket,
    /// When it was last asked for its posts, and whether its answer is still awaited.
    asked: Option<Instant>,
    need: bool,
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

/// A file changed in a worktree here and by teammates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Overlap {
    pub path: String,
    pub worktree: String,
    /// The branch of this computer's worktree.
    pub branch: String,
    /// Each teammate with the branch it changed the file on, and when that was first seen.
    pub members: Vec<(Fingerprint, String, i64)>,
}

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
    /// What this computer last found true of itself.
    pub own: Local,
    own_sent: Option<Instant>,
    own_checked: Option<Instant>,
    bucket: Bucket,
    /// (own worktree, path, teammate) to the sequence number the overlap was first seen with.
    seen: BTreeMap<(String, String, Fingerprint), i64>,
    pub transfers: HashMap<String, Transfer>,
    /// The last `started` fact of each issue: its task, and when.
    pub started: HashMap<i64, (Option<(u32, u32)>, Instant)>,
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
            rec,
            me,
            admin,
            members,
            live: HashMap::new(),
            index: VecDeque::new(),
            shared: Vec::new(),
            drafts: Vec::new(),
            own: Local::default(),
            own_sent: None,
            own_checked: None,
            bucket: Bucket::new(POSTS_A_MINUTE, POSTS_A_MINUTE),
            seen: BTreeMap::new(),
            transfers: HashMap::new(),
            started: HashMap::new(),
        })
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

    /// The files changed both here and by teammates, by own worktree and path.
    pub(crate) fn overlaps(&self) -> Vec<Overlap> {
        let mut found: BTreeMap<(String, String), Overlap> = BTreeMap::new();
        for (id, member) in self.others() {
            if member.role == VIEWER {
                continue;
            }
            let Some(theirs) = self.live.get(id).and_then(|live| live.presence.as_ref()) else {
                continue;
            };
            for mine in &self.own.worktrees {
                for path in &mine.changed_files {
                    let Some(tree) = theirs.worktrees.iter().find(|t| t.changed_files.contains(path)) else {
                        continue;
                    };
                    let key = (mine.name.clone(), path.clone());
                    let seq = self.seen.get(&(mine.name.clone(), path.clone(), *id));
                    let overlap = found.entry(key).or_insert_with(|| Overlap {
                        path: path.clone(),
                        worktree: mine.name.clone(),
                        branch: mine.branch.clone(),
                        members: Vec::new(),
                    });
                    overlap
                        .members
                        .push((*id, tree.branch.clone(), seq.copied().unwrap_or(0)));
                }
            }
        }
        found.into_values().collect()
    }

    /// Give every overlap that was not there before a sequence number of its own, and
    /// forget those that are over. True when the workspace's record changed.
    fn note_overlaps(&mut self) -> bool {
        let now: Vec<(String, String, Fingerprint)> = self
            .overlaps()
            .into_iter()
            .flat_map(|o| {
                let (worktree, path) = (o.worktree, o.path);
                let keys = o
                    .members
                    .into_iter()
                    .map(move |(id, _, _)| (worktree.clone(), path.clone(), id));
                keys.collect::<Vec<_>>()
            })
            .collect();
        self.seen.retain(|key, _| now.contains(key));
        let mut changed = false;
        for key in now {
            if !self.seen.contains_key(&key) {
                self.rec.last_seq += 1;
                self.seen.insert(key, self.rec.last_seq);
                changed = true;
            }
        }
        changed
    }
}

/// A join this computer started and has not finished.
pub(crate) struct Pending {
    pub project_id: String,
    /// Why it could not be finished after the host admitted it.
    pub failed: Option<String>,
}

/// A workspace this computer was admitted to and could not take: its host is told goodbye.
struct Farewell {
    workspace: String,
    host: Fingerprint,
    told: Option<Instant>,
    until: Instant,
}

pub(crate) struct State {
    pub config: TeamConfig,
    loaded: bool,
    pub spaces: BTreeMap<String, Space>,
    pub pending: HashMap<String, Pending>,
    farewells: Vec<Farewell>,
    retry_at: Option<Instant>,
}

pub(crate) struct Inner {
    pub link: Link,
    pub data_dir: PathBuf,
    pub pace: Pace,
    pub state: Mutex<State>,
    events: Mutex<Option<Events>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    stop: AtomicBool,
    /// A branch is on its way, in or out. One at a time.
    pub busy: AtomicBool,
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
    eprintln!("argus: team: {what}");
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
                events: Mutex::new(Some(events)),
                worker: Mutex::new(None),
                stop: AtomicBool::new(false),
                busy: AtomicBool::new(false),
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
        let (inner, host) = (self.inner.clone(), host.clone());
        let worker = std::thread::Builder::new()
            .name("argus-team-work".to_string())
            .spawn(move || inner.work(&host, &events));
        match worker {
            Ok(worker) => *lock(&self.inner.worker) = Some(worker),
            Err(_) => complain("the worker thread could not start"),
        }
    }

    /// Close the link and end the worker, for a daemon about to exit.
    pub fn close(&self) {
        self.inner.stop.store(true, SeqCst);
        // The worker first: it would start a link again that stopped.
        if let Some(worker) = lock(&self.inner.worker).take() {
            let _ = worker.join();
        }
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

/// What a computer says of itself, as it is sent and as it is taken: names only, no path
/// out of the repository, and no more than the limits.
pub(crate) fn clean_local(local: &Local) -> Local {
    let worktree = |tree: &Worktree| {
        let name = tree.name.rsplit(['/', '\\']).next().unwrap_or_default();
        let branch = match check_branch(&tree.branch) {
            Ok(()) => tree.branch.clone(),
            Err(_) => String::new(),
        };
        let mut changed: Vec<String> = tree.changed_files.iter().filter_map(|p| clean_path(p)).collect();
        changed.sort();
        changed.dedup();
        changed.truncate(CHANGED_FILES);
        Worktree {
            name: clean_line(name, 120),
            branch,
            head: if is_commit_id(&tree.head) {
                tree.head.clone()
            } else {
                String::new()
            },
            dirty: tree.dirty,
            changed_count: tree.changed_count.clamp(changed.len(), 1_000_000),
            changed_files: changed,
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

impl Inner {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub(crate) fn me(&self) -> Fingerprint {
        self.link.fingerprint()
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
            space.shared = rows.shared(space.id()).unwrap_or_default();
            space.drafts = rows.drafts(space.id()).unwrap_or_default();
            self.allow(&space);
            st.spaces.insert(space.id().to_string(), space);
        }
        // What a transfer that was cut left behind.
        let _ = std::fs::remove_dir_all(self.data_dir.join(crate::identity::FOLDER).join("tmp"));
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

    pub(crate) fn shares_msg(space: &Space) -> Msg {
        let me = space.me.hex();
        let list = space
            .shared
            .iter()
            .filter(|shared| shared.member == me)
            .map(|shared| WireShared {
                sid: shared.sid.clone(),
                branch: shared.branch.clone(),
                head: shared.head.clone(),
                files: shared.files,
                shared_at: shared.shared_at,
            })
            .collect();
        Msg::Shares {
            w: space.id().to_string(),
            list,
        }
    }

    /// What this computer tells of itself in `space`: a viewer only that it is there.
    fn presence_msg(space: &Space) -> Msg {
        let local = match space.rec.role == VIEWER {
            true => Local::default(),
            false => clean_local(&space.own),
        };
        Msg::Presence {
            w: space.id().to_string(),
            worktrees: local.worktrees,
            running: local.running,
        }
    }

    /// Keep `post` as the next one of `space` and trim the channel to what is kept. A post
    /// that was `caught` up (missed here and sent again) takes the place of the oldest post
    /// of its own author when the channel is full: what one member sends late never pushes
    /// out what the others wrote. A new post lets the oldest of all go.
    pub(crate) fn store_post(
        &self,
        host: &dyn Host,
        space: &mut Space,
        mut post: PostRec,
        caught: bool,
    ) -> Result<PostRec> {
        let (now, rows) = (host.now(), Rows(host.store()));
        let mut rec = space.rec.clone();
        rec.last_seq += 1;
        post.seq = rec.last_seq;
        let head = rec.heads.entry(post.author.clone()).or_insert(0);
        *head = (*head).max(post.n);
        rows.put(&[post_record(&rec.id, &post, now)?, workspace_record(&rec, now)?])?;
        space.rec = rec;
        let id = crate::records::post_id(space.id(), &post.author, post.n);
        let own = format!("{}:{}:", space.id(), post.author);
        while space.index.len() >= POSTS_KEPT {
            let of_author = || space.index.iter().position(|(_, id)| id.starts_with(&own));
            let at = if caught { of_author().unwrap_or(0) } else { 0 };
            if let Some((_, oldest)) = space.index.remove(at) {
                let _ = rows.delete_post(&oldest);
            }
        }
        space.index.push_back((post.seq, id));
        Ok(post)
    }

    /// A post of this computer: kept, then sent to everybody who is connected. The others
    /// get it by catching up.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn post_own(
        &self,
        host: &dyn Host,
        space: &mut Space,
        kind: &str,
        text: &str,
        by: &str,
        agent: Option<&str>,
        refs: Refs,
    ) -> Result<PostRec> {
        if space.rec.removed {
            anyhow::bail!("You are no longer a member of this workspace.");
        }
        if space.rec.role == VIEWER {
            anyhow::bail!("A viewer reads only. Ask the admin for the participant role to post.");
        }
        let text = clean_text(text);
        if text.is_empty() {
            anyhow::bail!("A post needs a text.");
        }
        if text.chars().count() > POST_CHARS {
            anyhow::bail!("A post has at most 4,000 characters.");
        }
        if !space.bucket.take(Instant::now()) {
            anyhow::bail!("That is more than {POSTS_A_MINUTE} posts in a minute. Wait a moment.");
        }
        let me = space.me.hex();
        let post = PostRec {
            seq: 0,
            n: space.rec.heads.get(&me).copied().unwrap_or(0).saturating_add(1),
            name: space.name_of(&space.me),
            author: me,
            at: host.now(),
            kind: kind.to_string(),
            text,
            by: by.to_string(),
            agent: agent.map(str::to_string),
            refs,
        };
        let post = self.store_post(host, space, post, false)?;
        self.broadcast(space, &post_msg(space.id(), &post));
        Ok(post)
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
                self.tick(&**host);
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
            Event::Stream { from, header, stream } => self.serve_fetch(host, from, header, stream),
            Event::JoinResult { id, state } => {
                if let crate::JoinState::Joined { data } = state {
                    self.joined(&**host, &id, data);
                }
            }
            // Shown from the link's own lists when the app asks.
            Event::JoinRequest(_) | Event::Stopped { .. } => {}
        }
    }

    /// What is due: the link that should be on, goodbyes, and this computer's own state.
    pub(crate) fn tick(&self, host: &dyn Host) {
        self.keep_link_on();
        self.finish_farewells();
        let due: Vec<(String, String)> = {
            let mut st = self.state();
            let known: Vec<String> = self.link.joins().into_iter().map(|join| join.id).collect();
            st.pending.retain(|id, _| known.contains(id));
            let check = self.pace.check;
            let due = |space: &&Space| !space.rec.removed && space.own_checked.is_none_or(|at| at.elapsed() >= check);
            let spaces = st.spaces.values().filter(due);
            spaces.map(|s| (s.id().to_string(), s.rec.project_id.clone())).collect()
        };
        self.ask_again();
        if due.is_empty() {
            return;
        }
        // Outside the lock: the daemon may ask git.
        let projects = host.projects();
        for (workspace, project_id) in due {
            let local = match projects.iter().find(|p| p.id == project_id) {
                Some(project) => clean_local(&host.presence(project)),
                None => Local::default(),
            };
            let mut st = self.state();
            let Some(space) = st.spaces.get_mut(&workspace) else {
                continue;
            };
            let changed = space.own != local;
            space.own = local;
            space.own_checked = Some(Instant::now());
            if changed && space.note_overlaps() {
                self.keep(host, space);
            }
            if changed || space.own_sent.is_none_or(|at| at.elapsed() >= self.pace.repeat) {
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

    fn keep_member(&self, host: &dyn Host, space: &Space, member: &Fingerprint) {
        let Some(rec) = space.members.get(member) else {
            return;
        };
        let stored = member_record(space.id(), rec, host.now()).and_then(|record| Rows(host.store()).put(&[record]));
        if stored.is_err() {
            complain("a member could not be stored");
        }
    }

    /// Whether the link is switched on for an address that is not one of this computer's
    /// any more: another Wi-Fi, a new lease, a VPN that went off. An address the link
    /// never binds to is not meant: the link says itself why it does not start there.
    pub(crate) fn address_gone(&self, config: &TeamConfig) -> bool {
        let Some(ip) = config.address.filter(|_| config.on) else {
            return false;
        };
        net::may_bind(ip, self.link.lab()) && !self.link.addresses().iter().any(|address| address.ip == ip)
    }

    /// The link is on when the user's switch says so: one that stopped by itself, or could
    /// not be bound, is tried again.
    fn keep_link_on(&self) {
        let mut st = self.state();
        let Some(bind) = st.config.bind() else {
            return;
        };
        let listening = self.link.status().listening;
        if self.address_gone(&st.config) {
            // A socket on an address this computer no longer has hears nobody and says
            // nothing. Closed, it is bound again as soon as the address is back.
            drop(st);
            if listening && !self.stop.load(SeqCst) {
                self.link.stop();
            }
            return;
        }
        let waits = st.retry_at.is_some_and(|at| Instant::now() < at);
        if self.stop.load(SeqCst) || listening || waits {
            return;
        }
        st.retry_at = Some(Instant::now() + self.pace.restart);
        drop(st);
        let _ = self.link.start(bind);
    }

    fn finish_farewells(&self) {
        let mut st = self.state();
        let now = Instant::now();
        let over = |f: &Farewell| f.told.is_some_and(|at| at.elapsed() >= Duration::from_millis(300)) || now >= f.until;
        let (done, kept): (Vec<Farewell>, Vec<Farewell>) = st.farewells.drain(..).partition(over);
        st.farewells = kept;
        for farewell in done {
            if !st.spaces.contains_key(&farewell.workspace) {
                self.link.drop_workspace(&farewell.workspace);
            }
        }
    }

    /// Connect to `host` only to say that this computer does not take the workspace, or
    /// has left it while `host` could not be told.
    pub(crate) fn farewell(&self, st: &mut State, workspace: &str, host: Fingerprint, addresses: Vec<SocketAddr>) {
        self.link.set_workspace(
            workspace,
            vec![Member {
                fingerprint: host,
                addresses,
            }],
        );
        // At once when the two are connected already, through another workspace: no
        // `connected` event will come for it. Else when the connection is there.
        let bye = Msg::Bye {
            w: workspace.to_string(),
        };
        let told = self.link.send(&host, &bye).is_ok().then(Instant::now);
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
            let _ = self.link.send(&member, &bye);
            farewell.told = Some(Instant::now());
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
        let live = space.live.entry(member).or_default();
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

    /// What a member is told first: how far its posts are known here, the member list
    /// (from the admin; to everybody when the member `moved`), the branches this
    /// computer shares and its own state.
    fn greet(&self, space: &Space, member: Fingerprint, moved: bool) {
        let hello = Msg::Hello {
            w: space.id().to_string(),
            heads: space.rec.heads.clone(),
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
        for space in st.spaces.values_mut() {
            if !space.members.contains_key(&member) || member == space.me {
                continue;
            }
            if let Some(live) = space.live.get_mut(&member) {
                live.connected = false;
            }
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
            Msg::Hello { heads, .. } => self.on_hello(host, space, from, &heads),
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
        }
    }

    /// Ask the members again whose answer to a question for their posts did not come.
    fn ask_again(&self) {
        let mut st = self.state();
        for space in st.spaces.values_mut().filter(|space| !space.rec.removed) {
            let late =
                |live: &Live| live.connected && live.need && live.asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN);
            let whom: Vec<Fingerprint> = space
                .live
                .iter()
                .filter(|(_, live)| late(live))
                .map(|(id, _)| *id)
                .collect();
            for member in whom {
                self.ask(space, member, 0);
            }
        }
    }

    /// Ask `member` for its posts after the newest one known here, up to `to`. Its answer
    /// ends with `caught`; until then the question is asked again from time to time.
    fn ask(&self, space: &mut Space, member: Fingerprint, to: u64) {
        let known = space.rec.heads.get(&member.hex()).copied().unwrap_or(0);
        let workspace = space.id().to_string();
        let live = space.live.entry(member).or_default();
        live.catch_to = live.catch_to.max(to);
        live.need = true;
        if live.asked.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        live.asked = Some(Instant::now());
        let want = Msg::Want {
            w: workspace,
            after: known,
        };
        let _ = self.link.send(&member, &want);
    }

    fn on_hello(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, heads: &BTreeMap<String, u64>) {
        let theirs = heads.get(&from.hex()).copied().unwrap_or(0);
        let known = space.rec.heads.get(&from.hex()).copied().unwrap_or(0);
        if theirs > known && matches!(space.role_of(&from), PARTICIPANT | ADMIN) {
            self.ask(space, from, theirs);
        }
        let may_post = matches!(space.role_of(&from), PARTICIPANT | ADMIN);
        let live = space.live.entry(from).or_default();
        let (answer, told_before) = (std::mem::take(&mut live.answer), live.told_mine);
        live.told_mine |= may_post;
        if answer {
            // It was told while it may not have had this workspace: once more, now that it has.
            self.greet(space, from, false);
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

    fn on_post(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, mut post: PostRec) {
        let by_kind = match post.kind.as_str() {
            "say" => "person",
            "note" => "agent",
            "started" | "done" | "shared" => "argus",
            // Who came and who went is for the admin to say.
            "joined" | "left" if from == space.admin => "argus",
            _ => return,
        };
        if post.by != by_kind || post.n == 0 {
            return;
        }
        post.agent = post
            .agent
            .filter(|agent| post.by == "agent" && matches!(agent.as_str(), "codex" | "claude"));
        post.refs = clean_refs(std::mem::take(&mut post.refs));
        post.text = match post.kind.as_str() {
            // A fact of Argus holds no word its sender chose: its sentence is written
            // here, from the checked numbers and names it points to, or it is dropped.
            "started" | "done" | "shared" => match fact_text(&post.kind, &post.refs) {
                Some(text) => text,
                None => return,
            },
            _ => clean_text(&post.text),
        };
        if post.text.is_empty() || post.text.chars().count() > POST_CHARS {
            return;
        }
        let rows = Rows(host.store());
        let known = space.rec.heads.get(&post.author).copied().unwrap_or(0);
        if post.n <= known && !matches!(rows.post(space.id(), &post.author, post.n), Ok(None)) {
            return;
        }
        let now = Instant::now();
        let live = space.live.entry(from).or_default();
        // One of the posts that were missed here and asked for, or the next new one.
        let missed = post.n <= known || post.n <= live.catch_to;
        if !missed && post.n != known.saturating_add(1) {
            // Posts between the last known one and this one never arrived: all of them are
            // asked for, this one among them, so that an author's posts stay in order.
            self.ask(space, from, post.n);
            return;
        }
        let room = match missed {
            true => live.catch.take(now),
            false => live.bucket.take(now),
        };
        if !room {
            return;
        }
        post.at = post.at.clamp(0, host.now() + 300);
        post.name = space.name_of(&from);
        if self.store_post(host, space, post, missed).is_err() {
            complain("a post could not be stored");
        }
    }

    fn on_want(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, after: u64) {
        let live = space.live.entry(from).or_default();
        if !live.wants.take(Instant::now()) {
            return;
        }
        let me = space.me.hex();
        let Ok(posts) = Rows(host.store()).posts(space.id(), i64::MIN) else {
            return;
        };
        let mut mine: Vec<&PostRec> = posts.iter().filter(|p| p.author == me && p.n > after).collect();
        mine.sort_by_key(|post| post.n);
        for post in mine {
            if self.link.send(&from, &post_msg(space.id(), post)).is_err() {
                return;
            }
        }
        let caught = Msg::Caught {
            w: space.id().to_string(),
            head: space.rec.heads.get(&me).copied().unwrap_or(0),
        };
        let _ = self.link.send(&from, &caught);
    }

    /// The answer to a question for posts is complete: what did not come is not there any more.
    fn on_caught(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, head: u64) {
        let Some(live) = space.live.get_mut(&from).filter(|live| live.need) else {
            return;
        };
        live.need = false;
        let known = space.rec.heads.get(&from.hex()).copied().unwrap_or(0);
        live.catch_to = known.max(head);
        if head > known {
            space.rec.heads.insert(from.hex(), head);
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
            if let Some(live) = space.live.get_mut(id) {
                live.presence = None;
            }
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
        if space.note_overlaps() {
            self.keep(host, space);
        }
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
        if let Some(live) = space.live.get_mut(&from) {
            live.connected = false;
            live.presence = None;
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
        let _ = Rows(host.store()).delete_member(space.id(), &member.hex());
        self.forget_shares(host, space, member);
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

pub(crate) fn post_msg(workspace: &str, post: &PostRec) -> Msg {
    Msg::Post {
        w: workspace.to_string(),
        n: post.n,
        at: post.at,
        kind: post.kind.clone(),
        text: post.text.clone(),
        by: post.by.clone(),
        agent: post.agent.clone(),
        refs: post.refs.clone(),
    }
}

/// The sentence of a fact of Argus (`started`, `done` or `shared`), made from what the
/// post points to and from nothing else. The computer that posts a fact and every
/// computer that gets it call this with the checked refs ([`clean_refs`]), so a fact
/// reads the same everywhere and holds no word its sender chose. `None` when the refs do
/// not suffice for the kind.
pub(crate) fn fact_text(kind: &str, refs: &Refs) -> Option<String> {
    let on = refs
        .branch
        .as_ref()
        .map(|branch| format!(" on {branch}"))
        .unwrap_or_default();
    let files = |files: u32| match files {
        1 => "1 file changed".to_string(),
        n => format!("{n} files changed"),
    };
    let task = refs.task.zip(refs.of);
    match kind {
        "started" => {
            let with = refs
                .agent
                .as_ref()
                .map(|agent| format!(" with {agent}"))
                .unwrap_or_default();
            let task = task.map(|(n, of)| format!(", task {n} of {of}")).unwrap_or_default();
            Some(format!("Started issue {}{on}{with}{task}.", refs.issue?))
        }
        "done" => {
            let (issue, files) = (refs.issue?, files(refs.files?));
            Some(match task {
                Some((n, of)) => format!("Task {n} of {of} of issue {issue} is done{on}, {files}."),
                None => format!("The run on issue {issue} is done{on}, {files}."),
            })
        }
        "shared" => {
            refs.shared.as_ref()?;
            Some(format!(
                "Shared the branch {}: {}.",
                refs.branch.as_ref()?,
                files(refs.files?)
            ))
        }
        _ => None,
    }
}

/// What a post points to, with everything dropped that is not what it should be.
pub(crate) fn clean_refs(refs: Refs) -> Refs {
    let shared = |id: &String| {
        let hex = id.strip_prefix("s_").unwrap_or("");
        hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    };
    Refs {
        branch: refs.branch.filter(|branch| check_branch(branch).is_ok()),
        issue: refs.issue.filter(|issue| (0..=i64::from(u32::MAX)).contains(issue)),
        task: refs.task.filter(|task| *task <= 10_000),
        of: refs.of.filter(|of| *of <= 10_000),
        files: refs.files.filter(|files| *files <= 1_000_000),
        shared: refs.shared.filter(shared),
        agent: refs.agent.filter(|agent| matches!(agent.as_str(), "codex" | "claude")),
    }
}
