//! The agent of this computer in all its workspaces: what is known of each, and the worker
//! that looks once a second for something to do.
//!
//! The worker decides, and what may take long is a [`Job`] on a thread of its own. The state
//! is copied out of its lock before the host is asked for anything.

use crate::host::{Host, Level, NotReady, Post, Ready, Reason, Space, Standing, Told, View};
use crate::queue::{self, Busy, Look, Next, Outlook, Running};
use crate::records::{self, Asker, Kept, Kind, Rights, State, Talk, Turn, Waiting};
use crate::words;
use anyhow::Result;
use argus_providers::Use;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(1);
/// Who and what is in a workspace is asked for again after so many seconds, and at once when
/// a post came or one waits.
const VIEW_AGE: i64 = 5;
/// Whether the program can run is looked at again after so many seconds: soon when it cannot,
/// as the user may be signing in right now.
const READY_AGE: i64 = 600;
const NOT_READY_AGE: i64 = 60;
/// What was in the way of a turn is tried again after so many seconds.
pub(crate) const AGAIN: i64 = 20;
/// The rows of so many turns are kept, in memory only.
const TURNS_WITH_ITEMS: usize = 20;
const ITEMS_MAX: usize = 400;

/// How many turns go on, and in how many workspaces posts wait for the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub working: usize,
    pub needs: usize,
}

/// The agent of this computer. One per daemon.
#[derive(Default)]
pub struct Mate {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Default)]
pub(crate) struct Inner {
    state: Mutex<Known>,
    wake: Condvar,
    /// Held while records are written, so that the newest state is the one that is written
    /// last. Never together with the state's lock while the database works.
    writing: Mutex<()>,
}

#[derive(Default)]
pub(crate) struct Known {
    started: bool,
    pub closed: bool,
    poked: bool,
    /// When the worker looked last, and whether the team link was on then.
    now: i64,
    linked: bool,
    /// What there is to do since the start, for the first round.
    first: Vec<Job>,
    /// The program that was chosen last on this computer: it holds in every workspace where
    /// the user did not choose yet. `None`: it is not read yet.
    pub last: Option<Option<Use>>,
    /// By the id of the workspace.
    pub lives: BTreeMap<String, Life>,
    /// What the last turns did, the newest turn last.
    pub items: VecDeque<(String, Vec<Value>)>,
}

/// What is known of the agent in one workspace.
#[derive(Default)]
pub(crate) struct Life {
    pub owner: String,
    /// It was among the workspaces when the host was asked last.
    pub here: bool,
    pub space: Space,
    pub view: View,
    view_at: i64,
    pub rights: Rights,
    pub talk: Talk,
    pub turns: Vec<Turn>,
    pub active: Vec<Active>,
    /// Turns whose answer is being posted right now.
    pub posting: BTreeSet<String>,
    ready: Option<Looked>,
    looking: bool,
    told: Option<Told>,
    /// Branches whose conflict could not be begun with: when that is tried again, and how
    /// often it was tried.
    pub settle_later: BTreeMap<String, (i64, u32)>,
}

/// A turn that goes on.
#[derive(Default)]
pub(crate) struct Active {
    pub turn: String,
    pub kind: Kind,
    pub branch: Option<String>,
    /// What it answers, to be put back when it cannot begin.
    pub posts: Vec<Waiting>,
    /// The copies it works in.
    pub folders: Vec<PathBuf>,
    /// The user wants it to end.
    pub stop: bool,
}

/// Whether the program can run, as it was seen last.
struct Looked {
    at: i64,
    pick: Option<Use>,
    said: Result<Ready, NotReady>,
}

/// What may take long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Job {
    Turn {
        workspace: String,
        turn: String,
    },
    /// Its answer is not in the chat yet.
    Post {
        workspace: String,
        turn: String,
    },
    Look {
        workspace: String,
        pick: Option<Use>,
    },
    /// Tell the members that a turn ended early.
    Early {
        workspace: String,
        branch: Option<String>,
        changes: bool,
        there: Option<String>,
    },
    /// A conflict is for the user from now on.
    Leave {
        workspace: String,
        branch: String,
        repo: String,
    },
}

impl Life {
    pub fn is_on(&self) -> bool {
        self.here && self.space.takes_part && self.rights.level != Level::Off
    }

    pub fn turn(&mut self, id: &str) -> Option<&mut Turn> {
        self.turns.iter_mut().rev().find(|turn| turn.id == id)
    }

    fn said(&self) -> Option<&Result<Ready, NotReady>> {
        self.ready.as_ref().map(|ready| &ready.said)
    }

    /// The program that would run, as far as it is known.
    pub fn program(&self) -> (Option<String>, String) {
        let (program, label) = match self.said() {
            Some(Ok(ready)) => (ready.program.clone(), ready.label.clone()),
            Some(Err(not)) => (not.program.clone(), not.label.clone()),
            None => Default::default(),
        };
        (Some(program).filter(|program| !program.is_empty()), label)
    }

    fn look(&self, busy: Busy, linked: bool, now: i64, offset: i64) -> Outlook {
        let running: Vec<Running> = self
            .active
            .iter()
            .map(|active| Running {
                turn: active.turn.clone(),
                kind: active.kind,
                branch: active.branch.clone(),
            })
            .collect();
        queue::look(&Look {
            now,
            offset,
            linked,
            space: &self.space,
            view: &self.view,
            rights: &self.rights,
            talk: &self.talk,
            turns: &self.turns,
            running: &running,
            busy,
            ready: self.said(),
            settle_later: &self.settle_later,
        })
    }

    /// Put posts back that a turn could not begin to answer. Work that was announced is over
    /// when the agent may not change code any more.
    pub fn put_back(&mut self, posts: Vec<Waiting>) {
        let may_work = self.rights.level >= Level::Changes;
        let posts = posts.into_iter().filter(|waiting| waiting.work.is_none() || may_work);
        for waiting in posts.rev() {
            if !self.talk.waiting.iter().any(|known| known.post == waiting.post) {
                self.talk.waiting.insert(0, waiting);
            }
        }
    }

    /// The turn that is shown when two go on: the one in a branch.
    pub fn shown(&self) -> Option<&Turn> {
        let in_branch = self.active.iter().find(|active| active.branch.is_some());
        let active = in_branch.or(self.active.first())?;
        self.turns.iter().rev().find(|turn| turn.id == active.turn)
    }

    /// What the members and the user are shown.
    fn tell(&self, out: &Outlook) -> Told {
        let turn = self.shown();
        let says_why = matches!(out.standing, Standing::Waiting | Standing::NotReady);
        Told {
            level: self.rights.level,
            by: self.program().0,
            standing: out.standing,
            branch: turn.and_then(|turn| turn.branch.clone()),
            since: turn.map(|turn| turn.at),
            until: out.until,
            why: out.code.filter(|_| says_why).map(|code| code.id().to_string()),
        }
    }
}

impl Known {
    /// When the worker looked last.
    pub fn now(&self) -> i64 {
        self.now
    }

    pub fn busy(&self) -> Busy {
        let mut busy = Busy::default();
        for active in self.lives.values().flat_map(|life| &life.active) {
            busy.take(active.kind);
        }
        busy
    }

    /// How it stands in one workspace.
    pub fn look(&self, life: &Life, now: i64, offset: i64) -> Outlook {
        life.look(self.busy(), self.linked, now, offset)
    }

    fn active(&mut self, turn: &str) -> Option<&mut Active> {
        let active = self.lives.values_mut().flat_map(|life| &mut life.active);
        active.into_iter().find(|active| active.turn == turn)
    }
}

/// A new id of a turn: no two are alike, on any computer.
fn turn_id(owner: &str, now: i64) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let hash = blake3::hash(format!("{owner}/{now}/{count}/{nanos}/{}", std::process::id()).as_bytes());
    format!("t_{}", &hash.to_hex()[..12])
}

impl Mate {
    pub fn new() -> Mate {
        Mate::default()
    }

    /// Start the worker, once: a second call does nothing. The host is held weakly, and the
    /// worker ends with it. What the user chose is known when this returns.
    pub fn start(&self, host: Weak<dyn Host>) {
        {
            let mut known = self.inner.known();
            if known.started || known.closed {
                return;
            }
            known.started = true;
        }
        if let Some(host) = host.upgrade() {
            // When this fails, the first round does it.
            let _ = catch_unwind(AssertUnwindSafe(|| self.inner.prepare(host.as_ref())));
        }
        let inner = Arc::downgrade(&self.inner);
        let worker = std::thread::Builder::new().name("argus-mate".to_string());
        if worker.spawn(move || work(inner, host)).is_err() {
            self.inner.known().started = false;
        }
    }

    /// Look for new posts now instead of within a second.
    pub fn poke(&self) {
        self.inner.poke();
    }

    /// No turn starts any more. It does not wait for those that run: the daemon ends their
    /// programs. One that is not done by then is marked as cut at the next start.
    pub fn close(&self) {
        self.inner.known().closed = true;
        self.inner.poke();
    }

    /// For `GET status`. From memory only.
    pub fn counts(&self) -> Counts {
        let known = self.inner.known();
        let working = known.lives.values().map(|life| life.active.len()).sum();
        let ids: Vec<String> = known.lives.keys().cloned().collect();
        drop(known);
        Counts {
            working,
            needs: ids.iter().filter(|id| self.needs(id)).count(),
        }
    }

    /// Whether posts wait in this workspace for something the user has to do.
    pub fn needs(&self, workspace: &str) -> bool {
        let known = self.inner.known();
        let life = known.lives.get(workspace).filter(|life| life.here);
        life.is_some_and(|life| queue::needs(&known.look(life, known.now, 0)))
    }

    /// Who works in the folder `dir` now, as the beginning of a sentence: `your agent works
    /// there`.
    pub fn works_in(&self, dir: &Path) -> Option<String> {
        let known = self.inner.known();
        let mut active = known.lives.values().flat_map(|life| &life.active);
        let works = active.any(|active| active.folders.iter().any(|folder| dir.starts_with(folder)));
        works.then(|| "your agent works there".to_string())
    }

    /// The workspace was left, or closed for this computer: nothing of the agent stays. To be
    /// told by the daemon, never guessed from a list without it.
    pub fn forget(&self, host: &dyn Host, workspace: &str) -> Result<()> {
        let life = self.inner.known().lives.remove(workspace);
        for active in life.iter().flat_map(|life| &life.active) {
            host.stop(&active.turn);
        }
        let _one = self.inner.write();
        records::forget_all(host.store(), workspace)
    }

    /// What an agent of the board wrote for the team (`program`: `codex` or `claude`). True
    /// when it was posted; false when it stays with the user, who has to post it.
    pub fn board_note(&self, host: &dyn Host, project_id: &str, program: &str, note: &str) -> bool {
        self.inner.board_note(host, project_id, program, note)
    }
}

/// The worker. A panic in one round costs that round and not the agent.
fn work(inner: Weak<Inner>, host: Weak<dyn Host>) {
    loop {
        let Some(mate) = inner.upgrade() else { return };
        if !mate.sleep() {
            return;
        }
        let Some(host) = host.upgrade() else { return };
        let jobs = catch_unwind(AssertUnwindSafe(|| mate.tick(host.as_ref()))).unwrap_or_else(|_| {
            eprintln!("argus: the workspace agent's worker failed in one round");
            Vec::new()
        });
        for job in jobs {
            let (its, at) = (mate.clone(), host.clone());
            let thread = std::thread::Builder::new().name("argus-mate-turn".to_string());
            let begun = job.clone();
            if thread.spawn(move || its.run(at.as_ref(), begun)).is_err() {
                mate.not_begun(host.as_ref(), &job);
            }
        }
    }
}

/// All posts above `after`: the host may give them in parts. All or none, so that nobody goes
/// on behind one that could not be read.
pub(crate) fn posts_after(host: &dyn Host, workspace: &str, after: i64) -> Result<Vec<Post>> {
    let mut all: Vec<Post> = Vec::new();
    loop {
        let last = all.last().map_or(after, |post| post.seq);
        let more = host.posts(workspace, last)?;
        // The second one keeps a host that repeats itself from being asked for ever.
        if more.is_empty() || more.last().is_some_and(|post| post.seq <= last) {
            return Ok(all);
        }
        all.extend(more);
    }
}

impl Inner {
    pub fn known(&self) -> MutexGuard<'_, Known> {
        // What a panic left behind is whole: nothing is changed in steps that need each other.
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn write(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn poke(&self) {
        self.known().poked = true;
        self.wake.notify_all();
    }

    /// Until the next round, or until somebody pokes. False: there is none.
    fn sleep(&self) -> bool {
        let until = Instant::now() + TICK;
        let mut known = self.known();
        while !known.poked && !known.closed {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let woken = self.wake.wait_timeout(known, left);
            known = woken.map_or_else(|poisoned| poisoned.into_inner().0, |(known, _)| known);
        }
        known.poked = false;
        !known.closed
    }

    /// What time it is, and whether the team link is on.
    fn look_up(&self, host: &dyn Host) -> i64 {
        let (now, linked) = (host.now(), host.is_linked());
        let mut known = self.known();
        known.now = now;
        known.linked = linked;
        now
    }

    /// Read what is kept, before the first call is answered: without it the user would be told
    /// for a moment that nothing was chosen yet.
    fn prepare(&self, host: &dyn Host) {
        let mut jobs = Vec::new();
        let now = self.look_up(host);
        self.learn(host, &host.spaces(), now, &mut jobs);
        self.known().first = jobs;
    }

    /// One round: what is new, what can start, what the others are told.
    pub fn tick(&self, host: &dyn Host) -> Vec<Job> {
        let mut jobs = std::mem::take(&mut self.known().first);
        let now = self.look_up(host);
        self.learn(host, &host.spaces(), now, &mut jobs);
        self.read(host, now);
        self.look_again(now, &mut jobs);
        self.decide(host, now, &mut jobs);
        self.tell(host, now);
        jobs
    }

    /// Look at the workspaces now, for one that is new.
    pub fn know(&self, host: &dyn Host) {
        let mut jobs = Vec::new();
        let now = self.look_up(host);
        self.learn(host, &host.spaces(), now, &mut jobs);
        for job in jobs {
            self.run(host, job);
        }
    }

    /// The workspaces of this computer. What is kept of one is read when it is seen first.
    fn learn(&self, host: &dyn Host, spaces: &[Space], now: i64, jobs: &mut Vec<Job>) {
        let mut new = Vec::new();
        {
            let mut known = self.known();
            for (id, life) in &mut known.lives {
                life.here = spaces.iter().any(|space| space.id == *id);
            }
            for space in spaces {
                let owner = records::owner(space);
                match known.lives.get_mut(&space.id).filter(|life| life.owner == owner) {
                    Some(life) => life.space = space.clone(),
                    None => new.push((space, owner)),
                }
            }
        }
        for (space, owner) in new {
            // It was left and joined again: turns of the first time are over.
            let old = self.known().lives.remove(&space.id);
            for active in old.iter().flat_map(|life| &life.active) {
                host.stop(&active.turn);
            }
            let kept = {
                let _one = self.write();
                // Before what is left of an earlier time in this workspace is deleted: it can be
                // the only place where the program stands.
                self.learn_last(host, now)
                    .and_then(|_| records::load(host.store(), space))
            };
            // Tried again with the next round.
            let Ok(kept) = kept else { continue };
            self.begin(host, space, owner, kept, now, jobs);
        }
    }

    /// Read once which program was chosen last. The caller holds [`Inner::write`].
    fn learn_last(&self, host: &dyn Host, now: i64) -> Result<()> {
        if self.known().last.is_none() {
            let last = records::last(host.store(), now)?;
            self.known().last.get_or_insert(last);
        }
        Ok(())
    }

    /// What is kept of a workspace, after a start of the daemon: a turn that was not over
    /// then is cut. It counts and is not repeated.
    fn begin(&self, host: &dyn Host, space: &Space, owner: String, kept: Kept, now: i64, jobs: &mut Vec<Job>) {
        let mut life = Life {
            owner,
            here: true,
            space: space.clone(),
            rights: kept.rights,
            talk: kept.talk,
            turns: kept.turns,
            ..Life::default()
        };
        let mut cut = Vec::new();
        for turn in life.turns.iter_mut().filter(|turn| turn.state == State::Working) {
            turn.state = State::Cut;
            turn.ended = Some(now);
            turn.why = Some(words::RESTART.to_string());
            cut.push(turn.clone());
        }
        {
            let mut known = self.known();
            // A call of the app can have come first.
            if known
                .lives
                .get(&space.id)
                .is_some_and(|there| there.owner == life.owner)
            {
                return;
            }
            if !life.rights.chosen {
                life.rights.pick = known.last.clone().flatten();
            }
            known.lives.insert(space.id.clone(), life);
        }
        for turn in &cut {
            jobs.push(Job::Early {
                workspace: space.id.clone(),
                branch: turn.branch.clone(),
                changes: turn.kind.writes(),
                there: turn.there.as_ref().map(|there| there.member.clone()),
            });
        }
        if !cut.is_empty() {
            let cut: Vec<String> = cut.into_iter().map(|turn| turn.id).collect();
            let _ = self.save(host, &space.id, &cut);
        }
    }

    /// New posts, for every workspace where the agent is on.
    fn read(&self, host: &dyn Host, now: i64) {
        let on: Vec<(String, i64, i64, bool)> = self
            .known()
            .lives
            .values()
            .filter(|life| life.is_on())
            .map(|life| {
                let waits = !life.talk.waiting.is_empty() || now - life.view_at >= VIEW_AGE;
                (life.space.id.clone(), life.talk.read, life.space.last_seq, waits)
            })
            .collect();
        for (workspace, read, newest, waits) in on {
            let is_new = newest > read;
            if !is_new && !waits {
                continue;
            }
            // Without it nobody can say whom a post names: they are read in the next round.
            let Some(view) = host.view(&workspace) else { continue };
            let posts = match is_new {
                true => posts_after(host, &workspace, read),
                false => Ok(Vec::new()),
            };
            // The host has said so in the log. They are read in the next round.
            let Ok(posts) = posts else { continue };
            let changed = {
                let mut known = self.known();
                let Some(life) = known.lives.get_mut(&workspace).filter(|life| life.is_on()) else {
                    continue;
                };
                life.view = view;
                life.view_at = now;
                let view = &life.view;
                let has_conflict = |id: &str| view.branch(id).is_some_and(|branch| !branch.conflicts.is_empty());
                life.settle_later.retain(|branch, _| has_conflict(branch));
                // The user can have switched it off and on in between.
                if is_new && life.talk.read == read {
                    queue::take_in(&mut life.talk, &life.view, &posts, now);
                    // Up to there Argus itself said something, and that is no post.
                    if posts.is_empty() {
                        life.talk.read = newest;
                    }
                }
                queue::sweep(&mut life.talk, &life.view, now) || life.talk.read != read
            };
            if changed {
                let _ = self.save(host, &workspace, &[]);
            }
        }
    }

    /// Whether the program can run, and answers that are not in the chat yet.
    fn look_again(&self, now: i64, jobs: &mut Vec<Job>) {
        let mut known = self.known();
        if known.closed {
            return;
        }
        for (workspace, life) in &mut known.lives {
            // While the agent is off once is enough, so that the user sees what would run.
            let is_off = !life.is_on();
            if is_off && (life.ready.is_some() || !life.here || !life.space.takes_part) {
                continue;
            }
            let is_fresh = life.ready.as_ref().is_some_and(|ready| {
                let age = match ready.said {
                    Ok(_) => READY_AGE,
                    Err(_) => NOT_READY_AGE,
                };
                ready.pick == life.rights.pick && (0..age).contains(&(now - ready.at))
            });
            if !is_fresh && !life.looking {
                life.looking = true;
                jobs.push(Job::Look {
                    workspace: workspace.clone(),
                    pick: life.rights.pick.clone(),
                });
            }
            let posting = &life.posting;
            for turn in life.turns.iter_mut().filter(|turn| !posting.contains(&turn.id)) {
                let Some(pending) = turn.pending.as_mut().filter(|pending| now >= pending.later) else {
                    continue;
                };
                pending.later = now + AGAIN;
                jobs.push(Job::Post {
                    workspace: workspace.clone(),
                    turn: turn.id.clone(),
                });
            }
        }
    }

    /// Start what can start. The workspace whose agent waited longest goes first.
    fn decide(&self, host: &dyn Host, now: i64, jobs: &mut Vec<Job>) {
        let offset = host.offset(now);
        let mut begun: Vec<(String, Vec<String>)> = Vec::new();
        let mut again = Vec::new();
        {
            let mut known = self.known();
            if known.closed {
                return;
            }
            // A run that was told to end before it could hear it is told again.
            again.extend(
                known
                    .lives
                    .values()
                    .flat_map(|life| &life.active)
                    .filter(|active| active.stop)
                    .map(|active| active.turn.clone()),
            );
            let (mut busy, linked) = (known.busy(), known.linked);
            let mut order: Vec<(i64, String)> = known
                .lives
                .iter()
                .filter(|(_, life)| life.is_on())
                .map(|(id, life)| (life.turns.last().map_or(0, |turn| turn.at), id.clone()))
                .collect();
            order.sort();
            for (_, id) in order {
                let Some(life) = known.lives.get_mut(&id) else { continue };
                let out = life.look(busy, linked, now, offset);
                for (branch, repo) in out.leave {
                    if let Some(settled) = life.talk.settled.get_mut(&queue::settled_key(&branch, &repo)) {
                        settled.left = true;
                    }
                    jobs.push(Job::Leave {
                        workspace: id.clone(),
                        branch,
                        repo,
                    });
                }
                let turns: Vec<String> = out
                    .next
                    .into_iter()
                    .map(|next| {
                        busy.take(next.kind);
                        life.start(next, now)
                    })
                    .collect();
                if !turns.is_empty() {
                    begun.push((id, turns));
                }
            }
        }
        for turn in again {
            host.stop(&turn);
        }
        for (workspace, turns) in begun {
            // It is written down before it runs: what a restart finds is a turn that was cut,
            // and never one that nobody knows of.
            let kept = catch_unwind(AssertUnwindSafe(|| self.save(host, &workspace, &turns)));
            let is_kept = matches!(kept, Ok(Ok(())));
            for turn in turns {
                let job = Job::Turn {
                    workspace: workspace.clone(),
                    turn,
                };
                match is_kept {
                    true => jobs.push(job),
                    false => self.not_begun(host, &job),
                }
            }
        }
    }

    /// Tell the host how it stands, where that is new.
    fn tell(&self, host: &dyn Host, now: i64) {
        let offset = host.offset(now);
        let mut news = Vec::new();
        {
            let mut known = self.known();
            let (busy, linked) = (known.busy(), known.linked);
            for (id, life) in known.lives.iter_mut().filter(|(_, life)| life.here) {
                let told = life.tell(&life.look(busy, linked, now, offset));
                if life.told.as_ref() != Some(&told) {
                    life.told = Some(told.clone());
                    news.push((id.clone(), told));
                }
            }
        }
        for (workspace, told) in news {
            host.told(&workspace, told);
        }
    }

    /// Do a job, on the thread of the caller.
    pub fn run(&self, host: &dyn Host, job: Job) {
        match job {
            Job::Turn { workspace, turn } => self.turn(host, &workspace, &turn),
            Job::Post { workspace, turn } => self.post(host, &workspace, &turn),
            Job::Look { workspace, pick } => {
                let said = catch_unwind(AssertUnwindSafe(|| host.ready(pick.as_ref())));
                // Without an answer it would be asked again at once, and for ever.
                let failed = |_| {
                    Err(NotReady {
                        program: String::new(),
                        label: String::new(),
                        reason: Reason::Other(words::NOT_LOOKED.to_string()),
                    })
                };
                self.looked(&workspace, pick, Some(said.unwrap_or_else(failed)), host.now());
            }
            Job::Early {
                workspace,
                branch,
                changes,
                there,
            } => host.ended_early(&workspace, branch.as_deref(), changes, there.as_deref()),
            Job::Leave {
                workspace,
                branch,
                repo,
            } => host.leave_conflict(&workspace, &branch, &repo),
        }
        self.poke();
    }

    /// Note whether the program can run.
    pub fn looked(&self, workspace: &str, pick: Option<Use>, said: Option<Result<Ready, NotReady>>, now: i64) {
        let mut known = self.known();
        let Some(life) = known.lives.get_mut(workspace) else {
            return;
        };
        life.looking = false;
        if let Some(said) = said {
            life.ready = Some(Looked { at: now, pick, said });
        }
    }

    /// A job got no thread, or could not be written down: nothing of it happened.
    fn not_begun(&self, host: &dyn Host, job: &Job) {
        match job {
            Job::Turn { workspace, turn } => {
                let later = host.now() + 3 * AGAIN;
                self.undo(host, workspace, turn, |waiting| {
                    waiting.code = None;
                    waiting.why = None;
                    waiting.later = later;
                });
            }
            Job::Look { workspace, pick } => self.looked(workspace, pick.clone(), None, 0),
            _ => {}
        }
    }

    /// Take a turn back that did not begin: its posts wait again, and it does not count.
    pub fn undo(&self, host: &dyn Host, workspace: &str, turn: &str, change: impl Fn(&mut Waiting)) {
        {
            let mut known = self.known();
            let Some(life) = known.lives.get_mut(workspace) else {
                return;
            };
            let Some(at) = life.active.iter().position(|active| active.turn == turn) else {
                return;
            };
            let mut active = life.active.remove(at);
            active.posts.iter_mut().for_each(change);
            life.turns.retain(|known| known.id != turn);
            // The user switched it off meanwhile: nothing waits any more.
            if life.is_on() {
                life.put_back(active.posts);
            }
        }
        // The posts first: a turn too many is told as cut, a post too few would be lost.
        let _ = self.save(host, workspace, &[]);
        let _one = self.write();
        let _ = records::delete_turn(host.store(), turn);
    }

    /// Write down what waits in a workspace, with these turns. What is written is the state
    /// at the time of writing, so the last one to write writes the newest.
    pub fn save(&self, host: &dyn Host, workspace: &str, turns: &[String]) -> Result<()> {
        let _one = self.write();
        let now = host.now();
        let (records, outdated) = {
            let mut known = self.known();
            let Some(life) = known.lives.get_mut(workspace) else {
                return Ok(());
            };
            let mut records = vec![records::of_talk(&life.owner, &life.talk, now)?];
            for turn in life.turns.iter().filter(|turn| turns.contains(&turn.id)) {
                records.push(records::of_turn(&life.owner, turn, now)?);
            }
            let outdated = match turns.is_empty() {
                true => Vec::new(),
                false => records::outdated(&mut life.turns, now),
            };
            (records, outdated)
        };
        host.store().put_records(&records)?;
        outdated
            .iter()
            .try_for_each(|turn| records::delete_turn(host.store(), turn))
    }

    /// Whether the user, or a change of what the agent may do, ended this turn.
    pub fn is_stopped(&self, turn: &str) -> bool {
        let mut known = self.known();
        known.active(turn).is_none_or(|active| active.stop)
    }

    pub fn works_in(&self, turn: &str, folders: Vec<PathBuf>) {
        if let Some(active) = self.known().active(turn) {
            active.folders = folders;
        }
    }

    /// End turns of one workspace, or of all.
    pub fn stop(&self, host: &dyn Host, workspace: Option<&str>) {
        let mut turns = Vec::new();
        {
            let mut known = self.known();
            for (_, life) in known
                .lives
                .iter_mut()
                .filter(|(id, _)| workspace.is_none_or(|only| only == id.as_str()))
            {
                for active in &mut life.active {
                    active.stop = true;
                    turns.push(active.turn.clone());
                }
            }
        }
        turns.iter().for_each(|turn| host.stop(turn));
    }

    /// A row of what a turn does: a new one, or one that changed.
    pub fn hear(&self, turn: &str, item: Value) {
        let mut known = self.known();
        if !known.items.iter().any(|(id, _)| id == turn) {
            known.items.push_back((turn.to_string(), Vec::new()));
            if known.items.len() > TURNS_WITH_ITEMS {
                known.items.pop_front();
            }
        }
        let Some((_, items)) = known.items.iter_mut().find(|(id, _)| id == turn) else {
            return;
        };
        let same = |known: &&mut Value| known["seq"] == item["seq"] && !item["seq"].is_null();
        match items.iter_mut().rev().find(same) {
            Some(known) => *known = item,
            None => {
                items.push(item);
                // The first one is the run itself.
                if items.len() > ITEMS_MAX {
                    items.remove(1);
                }
            }
        }
    }
}

impl Life {
    /// Begin a turn: its posts wait no more.
    fn start(&mut self, next: Next, now: i64) -> String {
        let id = turn_id(&self.owner, now);
        let (posts, waiting): (Vec<Waiting>, Vec<Waiting>) = std::mem::take(&mut self.talk.waiting)
            .into_iter()
            .partition(|waiting| next.posts.contains(&waiting.post));
        self.talk.waiting = waiting;
        let mut asked_by: Vec<Asker> = Vec::new();
        for waiting in &posts {
            let asker = Asker {
                member: waiting.author.clone(),
                name: waiting.name.clone(),
                agent: waiting.by_agent,
            };
            if !asked_by.contains(&asker) {
                asked_by.push(asker);
            }
        }
        self.turns.push(Turn {
            id: id.clone(),
            kind: next.kind,
            at: now,
            posts: next.posts,
            asked_by,
            branch: next.branch.clone(),
            repos: next.repos,
            there: next.there,
            counts: next.follows.is_none(),
            follows: next.follows,
            ..Turn::default()
        });
        self.active.push(Active {
            turn: id.clone(),
            kind: next.kind,
            branch: next.branch,
            posts,
            ..Active::default()
        });
        id
    }
}
