//! One thread for each connected repository that has a branch of the workspace: it runs the
//! rule for each of them, writes down where they stand, and tells the others.
//!
//! It is the only one that moves the refs of the branches. Whoever needs something done there
//! wakes it ([`Inner::poke`]) or waits until it has been there ([`Mover::settled`]).

use super::copies::{Key, Use, Uses};
use super::pulls::Job;
use super::world::{refs_of, Brought, Cache, Folder, GitWorld, Outside};
use super::{sentence, wire_keeper, wire_stuck, CopyAt, Now, OfGuest, RepoHere, Settler, Whom, TRIES};
use crate::host::Host;
use crate::proto::{WireHead, WireStuck};
use crate::records::Refs;
use crate::rule::{self, Keeper, Memory, View, Waits, Whose};
use crate::streams::Coming;
use crate::team::{complain, complain_of, Inner, Space};
use crate::Fingerprint;
use anyhow::{anyhow, bail, Result};
use argus_projects::lane::{self, Lane};
use argus_projects::ProjectInfo;
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Two passes are never closer than this: many messages at one moment make one pass.
const GAP: Duration = Duration::from_millis(100);
/// How often a state that did not change is told again, in looks of [`crate::Pace::check`]:
/// every minute.
const AGAIN: u32 = 12;
/// How long somebody who clicked waits for a pass.
pub(crate) const PASS: Duration = Duration::from_secs(30);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The threads that move the branches, and what they share. [`Inner::movers`] holds it. Each
/// lock in it is held for a moment only, and none while the state is taken.
pub(crate) struct Movers {
    began: Instant,
    all: Mutex<HashMap<(String, String), Arc<Mover>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    pub uses: Arc<Uses>,
    /// Commits that are on their way from other computers.
    pub coming: Coming,
    /// By workspace, branch and repository: pull requests that are being opened, or that
    /// could not be.
    pub jobs: Mutex<HashMap<(String, String, String), Job>>,
}

impl Default for Movers {
    fn default() -> Movers {
        Movers {
            began: Instant::now(),
            all: Mutex::default(),
            threads: Mutex::default(),
            uses: Arc::default(),
            coming: Coming::default(),
            jobs: Mutex::default(),
        }
    }
}

impl Movers {
    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    pub(crate) fn of(&self, workspace: &str, rid: &str) -> Option<Arc<Mover>> {
        let key = (workspace.to_string(), rid.to_string());
        lock(&self.all).get(&key).cloned()
    }

    pub(crate) fn poke_all(&self) {
        let all: Vec<Arc<Mover>> = lock(&self.all).values().cloned().collect();
        for mover in all {
            mover.poke();
        }
    }
}

/// The thread of one repository in one workspace.
pub(crate) struct Mover {
    pub workspace: String,
    pub rid: String,
    news: Mutex<News>,
    bell: Condvar,
}

#[derive(Default)]
struct News {
    /// How often it was woken, and up to which of these a pass has been over.
    asked: u64,
    done: u64,
    stop: bool,
}

impl Mover {
    pub(crate) fn poke(&self) {
        lock(&self.news).asked += 1;
        self.bell.notify_all();
    }

    /// Wait until a pass that began after this call is over. False when that took longer than
    /// `limit`, or the thread ended.
    pub(crate) fn settled(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        let mut news = lock(&self.news);
        news.asked += 1;
        let want = news.asked;
        self.bell.notify_all();
        while news.done < want {
            let left = until.saturating_duration_since(Instant::now());
            if news.stop || left.is_zero() {
                return false;
            }
            let waited = self.bell.wait_timeout(news, left);
            news = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }

    /// Wait until somebody wakes the thread, at most `every`. `None`: it has to end.
    fn next(&self, every: Duration) -> Option<u64> {
        let until = Instant::now() + every;
        let mut news = lock(&self.news);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if news.stop {
                return None;
            }
            if news.asked > news.done || left.is_zero() {
                return Some(news.asked);
            }
            let waited = self.bell.wait_timeout(news, left);
            news = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn over(&self, asked: u64) {
        let mut news = lock(&self.news);
        news.done = news.done.max(asked);
        drop(news);
        self.bell.notify_all();
    }

    fn stop(&self) {
        lock(&self.news).stop = true;
        self.bell.notify_all();
    }
}

/// What a pass for one branch begins with. The same as after the last one: nothing to do.
#[derive(Clone, PartialEq)]
struct Input {
    view: View,
    refs: rule::Refs,
    folders: Vec<Folder>,
    heads: BTreeMap<String, String>,
    /// Whether each copy may move, and whether what it has may be offered.
    free: Vec<(bool, bool)>,
    /// The commit that is at the pull request.
    pull: Option<String>,
}

/// What the thread remembers of one branch.
#[derive(Default)]
struct Run {
    memory: Memory,
    last: Option<Input>,
    /// The line the numbers are of, and the files and commits it adds.
    numbers: Option<(String, u32, u32)>,
    /// The line, the commit of the pull request, and how many it lacks.
    behind: Option<(String, String, u32)>,
    /// What the log was told about it last.
    said: Option<(&'static str, &'static str)>,
}

impl Run {
    /// Once for each reason, and not in every pass.
    fn complain(&mut self, lid: &str, step: &'static str, error: &str) {
        let why = kind_of(error);
        if self.said.replace((step, why)) != Some((step, why)) {
            complain_of(step, lid, why);
        }
    }
}

/// A fixed text for the log in place of `error`: git's own words can hold the names of files and
/// of branches.
pub(crate) fn kind_of(error: &str) -> &'static str {
    let error = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| error.contains(word));
    match () {
        _ if has(&["no space left", "disk quota"]) => "the disk is full",
        _ if has(&["permission denied", "not permitted"]) => "the computer does not allow it",
        _ if has(&[".lock'", "another git process", "could not lock"]) => "another git works there",
        _ if has(&["took longer", "timed out"]) => "it took too long",
        _ if has(&["fsck", "damaged"]) => "git does not take these objects",
        _ if has(&["bad object", "missing", "not a valid object"]) => "a commit is missing",
        _ if has(&["no such file", "not a git repository"]) => "a folder is gone",
        _ if has(&["the connection", "the other computer"]) => "the connection was lost",
        _ => "another reason",
    }
}

/// What the user reads when a pass could not do its work. `None` for what is over by itself.
fn trouble_of(error: &str) -> Option<String> {
    let passes = ["a moment ago", "in a moment"];
    if passes.iter().any(|words| error.contains(words)) {
        return None;
    }
    // A git that was cut off leaves its lock, and nothing takes it away.
    let lock = error.split_once("Unable to create '");
    if let Some((lock, _)) = lock.and_then(|(_, rest)| rest.split_once("': File exists")) {
        return Some(format!(
            "Git cannot bring this branch up to date here because of the file {lock}. When no other git works in \
             this repository, delete that file."
        ));
    }
    let first = error.lines().next().unwrap_or_default();
    Some(format!(
        "Git cannot bring this branch up to date here: {}",
        sentence(first)
    ))
}

/// One branch, as the state says it when a pass begins.
struct Task {
    lid: String,
    view: View,
    folders: Vec<Folder>,
    pull: Option<String>,
}

impl Inner {
    /// Wakes the thread of the repository `rid`. It may be called with the state held.
    pub(crate) fn poke(&self, workspace: &str, rid: &str) {
        if let Some(mover) = self.movers.of(workspace, rid) {
            mover.poke();
        }
    }

    /// How long the rule waits, and how often a repository is looked at without a reason: both
    /// follow the pace of the other looks, so that a test can be faster.
    fn waits(&self) -> Waits {
        Waits {
            soon: self.pace.check,
            long: self.pace.check * AGAIN,
        }
    }

    /// How long a branch may have no beginning before it is said that nobody has begun it. Whoever
    /// begins it waits for [`Waits::soon`], in case that another computer does.
    pub(crate) fn begins_within(&self) -> Duration {
        self.waits().soon * 6
    }

    /// Every second, on the worker: threads begin where a repository with a branch is
    /// connected and end where none is any more, and what the others know is told again.
    pub(crate) fn tick_lanes(self: &Arc<Self>, host: &Arc<dyn Host>) {
        let mut wanted: HashSet<(String, String)> = HashSet::new();
        {
            let now = host.now();
            let mut st = self.state();
            for space in st.spaces.values_mut() {
                if !space.takes_part() || !space.is_in() {
                    continue;
                }
                for (rid, _) in space.connected() {
                    let mut lanes = space.lanes.all.values().filter(|lane| Space::is_alive(&lane.told, now));
                    if lanes.any(|lane| lane.told.repos.iter().any(|repo| repo.rid == rid)) {
                        wanted.insert((space.id().to_string(), rid));
                    }
                }
                space.lanes.clock = now;
                let late = |at: Instant| at.elapsed() >= self.pace.check * AGAIN;
                if space.lanes.told.is_none_or(late) {
                    space.lanes.told = Some(Instant::now());
                    for msg in space.told_again() {
                        self.broadcast_known(space, &msg);
                    }
                }
            }
        }
        lock(&self.movers.all).retain(|key, mover| {
            let stays = wanted.contains(key);
            if !stays {
                mover.stop();
            }
            stays
        });
        for (workspace, rid) in wanted {
            self.mover(host, &workspace, &rid);
        }
        lock(&self.movers.threads).retain(|thread| !thread.is_finished());
        self.movers.coming.tidy(false);
    }

    /// The thread of the repository `rid`, begun when there is none.
    pub(crate) fn mover(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, rid: &str) -> Arc<Mover> {
        let key = (workspace.to_string(), rid.to_string());
        let mut all = lock(&self.movers.all);
        if let Some(mover) = all.get(&key) {
            return mover.clone();
        }
        let mover = Arc::new(Mover {
            workspace: workspace.to_string(),
            rid: rid.to_string(),
            news: Mutex::new(News {
                asked: 1,
                ..News::default()
            }),
            bell: Condvar::new(),
        });
        if self.stop.load(SeqCst) {
            mover.stop();
            return mover;
        }
        let (inner, host, own) = (self.clone(), host.clone(), mover.clone());
        let thread = std::thread::Builder::new()
            .name("argus-team-branches".to_string())
            .spawn(move || inner.move_branches(&host, &own));
        match thread {
            Ok(thread) => {
                all.insert(key, mover.clone());
                drop(all);
                lock(&self.movers.threads).push(thread);
            }
            Err(_) => {
                complain("a thread for the branches of a workspace could not start");
                mover.stop();
            }
        }
        mover
    }

    /// Ends the threads that move the branches, and waits for them.
    pub(crate) fn close_lanes(&self) {
        let movers: Vec<Arc<Mover>> = lock(&self.movers.all).drain().map(|(_, mover)| mover).collect();
        for mover in movers {
            mover.stop();
        }
        let threads: Vec<JoinHandle<()>> = lock(&self.movers.threads).drain(..).collect();
        for thread in threads {
            let _ = thread.join();
        }
        self.movers.coming.tidy(true);
    }

    fn move_branches(self: &Arc<Self>, host: &Arc<dyn Host>, mover: &Arc<Mover>) {
        let mut runs: HashMap<String, Run> = HashMap::new();
        let mut cache = Cache::default();
        // Each reason is written down once and not in every pass.
        let mut said = None;
        while let Some(asked) = mover.next(self.pace.check) {
            let began = Instant::now();
            if let Err(error) = self.pass_all(host, mover, &mut runs, &mut cache) {
                let error = format!("{error:#}");
                self.all_wait(mover, &error);
                // The next pass that goes well says it of each branch.
                runs.values_mut().for_each(|run| run.last = None);
                let why = kind_of(&error);
                if said.replace(why) != Some(why) {
                    complain_of("the branches of a repository wait", &mover.rid, why);
                }
            } else {
                said = None;
            }
            mover.over(asked);
            let left = GAP.min(self.pace.check).saturating_sub(began.elapsed());
            if !left.is_zero() && !self.pause(left) {
                return;
            }
        }
    }

    /// Nothing could be read in this repository: that is so for each of its branches.
    fn all_wait(&self, mover: &Mover, error: &str) {
        let trouble = trouble_of(error);
        if let Some(space) = self.state().spaces.get_mut(&mover.workspace) {
            let here = space.lanes.now.iter_mut().filter(|((rid, _), _)| *rid == mover.rid);
            here.for_each(|(_, now)| now.trouble = trouble.clone());
        }
    }

    /// One pass over the branches of one repository. When nothing changed it costs one short
    /// git, whatever the number of branches.
    fn pass_all(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        mover: &Arc<Mover>,
        runs: &mut HashMap<String, Run>,
        cache: &mut Cache,
    ) -> Result<()> {
        let merges = lane::can_merge();
        let now = host.now();
        // Before anything is read of the copies.
        let used = self.movers.uses.times();
        let (project_id, tasks, given) = {
            let st = self.state();
            let Some(space) = st.spaces.get(&mover.workspace).filter(|space| space.is_in()) else {
                return Ok(());
            };
            let Some(project_id) = space.project_of(&mover.rid).map(str::to_string) else {
                return Ok(());
            };
            let me = space.me.hex();
            // Each member may fetch these, as from an Argus without branches of a workspace.
            let shares = space.shared.iter().filter(|shared| shared.member == me);
            let given: Vec<String> = shares.map(|shared| shared.head.clone()).collect();
            (project_id, tasks_of(space, &mover.rid, merges, now), given)
        };
        if tasks.is_empty() {
            return Ok(());
        }
        let project = self.project_here(&**host, &project_id)?;
        let folders = tasks.iter().flat_map(|task| &task.folders);
        let branches: Vec<String> = folders.map(|folder| folder.copy.branch.clone()).collect();
        let (refs, heads) = lane::refs_and_heads(&project.root, &mover.workspace, &branches)?;
        cache.trim();
        runs.retain(|lid, _| tasks.iter().any(|task| task.lid == *lid));
        // What this computer can tell another one that it has: nothing that is only its own.
        let mut have: Vec<String> = Vec::new();
        for refs in refs.values() {
            have.extend(refs.line.clone());
            have.extend(refs.open.iter().map(|(_, commit)| commit.clone()));
        }
        for task in tasks {
            if self.stop.load(SeqCst) {
                break;
            }
            let run = runs.entry(task.lid.clone()).or_default();
            let heads: BTreeMap<String, String> = task
                .folders
                .iter()
                .filter_map(|folder| heads.get_key_value(&folder.copy.branch))
                .map(|(branch, head)| (branch.clone(), head.clone()))
                .collect();
            let mut outside = Here {
                inner: self,
                host,
                mover,
                lid: &task.lid,
                have: &have,
                given: &given,
                used: &used,
                project: &project,
                folders: task
                    .folders
                    .iter()
                    .map(|folder| (folder.whose, folder.copy.path.clone()))
                    .collect(),
            };
            let input = Input {
                free: task
                    .folders
                    .iter()
                    .map(|folder| (outside.free(folder.whose), outside.quiet(folder.whose)))
                    .collect(),
                refs: refs_of(refs.get(&task.lid)),
                view: task.view,
                folders: task.folders,
                heads,
                pull: task.pull,
            };
            if run.last.as_ref() == Some(&input) && !run.memory.due(self.movers.now(), self.waits()) {
                continue;
            }
            if let Err(error) = self.pass_one(host, mover, &task.lid, &project, input, run, cache, outside) {
                run.last = None;
                run.complain(&task.lid, "a branch waits", &format!("{error:#}"));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pass_one(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        mover: &Arc<Mover>,
        lid: &str,
        project: &ProjectInfo,
        input: Input,
        run: &mut Run,
        cache: &mut Cache,
        outside: Here,
    ) -> Result<()> {
        let lane = Lane::new(&mover.workspace, lid).ok_or_else(|| anyhow!("that is no id of a branch"))?;
        let mut world = GitWorld {
            project,
            workspace: &mover.workspace,
            lane: &lane,
            folders: input.folders.clone(),
            heads: input.heads.clone(),
            cache,
            outside,
            missing: HashSet::new(),
        };
        let refs = input.refs.clone();
        let passed = rule::pass(&input.view, refs, &mut run.memory, &mut world, self.waits());
        let mut copies: BTreeMap<Whose, CopyAt> = BTreeMap::new();
        for folder in &world.folders {
            let Some(head) = world.heads.get(&folder.copy.branch).cloned() else {
                continue;
            };
            let line = passed.refs.line.as_deref();
            let has = |line: &str| world.cache.contains(&project.root, line, &head).unwrap_or(false);
            let in_line = line.is_some_and(has);
            let stays = line.and_then(|line| run.memory.stays(folder.whose, &head, line));
            let at = CopyAt {
                stays: stays.map(str::to_string),
                in_line,
                head,
            };
            copies.insert(folder.whose, at);
        }
        let of_guests = of_guests(
            project,
            &input.view.me,
            &passed.refs,
            &world.folders,
            &copies,
            world.cache,
        );
        let made_at = passed
            .refs
            .line
            .as_deref()
            .map_or(0, |line| rule::World::date(&mut world, line));
        let (folders, heads) = (world.folders, world.heads);
        let (files, ahead) = self.count(project, &passed.refs, &passed.keeper, run);
        let behind = count_behind(project, passed.refs.line.as_deref(), input.pull.as_deref(), run);
        match &passed.trouble {
            Some((step, error)) => run.complain(lid, step, error),
            None => run.said = None,
        }
        let failed = passed.trouble.is_some();
        let trouble = passed.trouble.as_ref().and_then(|(_, error)| trouble_of(error));
        let refused = passed.refused.as_ref();
        let trouble = trouble.or_else(|| {
            let why = refused?;
            Some(format!(
                "This computer does not take the newest commit of this branch: {why}."
            ))
        });
        let keeps = passed.keeper.keeper.as_deref() == Some(input.view.me.as_str());
        let told = of_guests.iter().map(|of| {
            let id = if of.gave_up { "" } else { of.guest.id() };
            (of.commit.clone(), id.to_string())
        });
        let now = Now {
            row: WireHead {
                lid: lid.to_string(),
                can: passed.row.can,
                line: passed.row.line,
                open: passed.row.open,
                stuck: Vec::new(),
                files,
                ahead,
                guests: told.collect(),
            },
            behind,
            at: made_at,
            copies,
            of_guests,
            waits: BTreeMap::new(),
            trouble,
        };
        self.passed(host, mover, lid, now, &passed.row.stuck, keeps);
        run.last = (!failed).then_some(Input {
            view: View {
                keeper: passed.keeper,
                ..input.view
            },
            refs: passed.refs,
            folders,
            heads,
            free: input.free,
            pull: input.pull,
        });
        Ok(())
    }

    /// Files the line changes and commits it adds, against where it left the default branch.
    fn count(&self, project: &ProjectInfo, refs: &rule::Refs, keeper: &Keeper, run: &mut Run) -> (u32, u32) {
        let Some(line) = refs.line.as_deref() else {
            return (0, 0);
        };
        if let Some((_, files, ahead)) = run.numbers.as_ref().filter(|(of, _, _)| of == line) {
            return (*files, *ahead);
        }
        let base = lane::base_of(project, line)
            .ok()
            .flatten()
            .or_else(|| keeper.start.clone());
        let numbers = base
            .and_then(|base| lane::numbers(project, &base, line).ok())
            .unwrap_or_default();
        run.numbers = Some((line.to_string(), numbers.files, numbers.ahead));
        (numbers.files, numbers.ahead)
    }

    /// Write down where the branch stands, tell the others when that is new, and the chat when
    /// a conflict began or ended.
    fn passed(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        mover: &Mover,
        lid: &str,
        mut now: Now,
        stuck: &[rule::Stuck],
        keeps: bool,
    ) {
        let rid = mover.rid.as_str();
        let mut st = self.state();
        let Some(space) = st.spaces.get_mut(&mover.workspace) else {
            return;
        };
        // Disconnected or left while the pass went on.
        if space.project_of(rid).is_none() || !space.lanes.all.contains_key(lid) {
            return;
        }
        let key = (rid.to_string(), lid.to_string());
        let old = space.lanes.now.insert(key.clone(), now.clone());
        // Whose conflict it is stands in what was just written down.
        now.row.stuck = stuck.iter().map(|stuck| wire_stuck(space, rid, lid, stuck)).collect();
        now.waits = waits_of(space, rid, lid, &now.row.stuck);
        space.lanes.now.insert(key, now.clone());
        if old.as_ref().is_none_or(|old| old.row != now.row) && space.takes_part() {
            for msg in space.heads_msg_of(rid, vec![now.row.clone()]) {
                self.broadcast_known(space, &msg);
            }
        }
        if let Some(line) = now.row.line.as_deref() {
            if old.as_ref().is_none_or(|old| old.row.line != now.row.line) {
                self.push_by_itself(host, space, rid, lid, line);
            }
        }
        if keeps {
            self.conflict_over(&**host, space, rid, lid);
        }
        // After a start nothing is known of before: the conflicts there are were told.
        let Some(old) = old.filter(|_| keeps) else {
            return;
        };
        let members: BTreeSet<&Whom> = old.waits.keys().chain(now.waits.keys()).collect();
        for whom in members {
            let (id, guest) = whom;
            let what = match (old.waits.get(whom), now.waits.get(whom)) {
                (None, Some((files, agent))) => Refs {
                    files: Some(*files),
                    member: guest.or_else(|| space.member_of(id)).map(|member| member.hex()),
                    what: Some(if *agent { "agent" } else { "person" }.to_string()),
                    ..Refs::default()
                },
                // The agent of the guest gave it up, and it is still there.
                (Some(_), None) if guest.is_some() && now.waits.contains_key(&(id.clone(), None)) => continue,
                (Some(_), None) => Refs {
                    what: Some("settled".to_string()),
                    ..Refs::default()
                },
                _ => continue,
            };
            let refs = Refs {
                repo: Some(rid.to_string()),
                ..what
            };
            self.lane_happened(&**host, space, "conflict", lid, refs);
        }
    }

    /// The project `id` as the looker knows it, else as the daemon does. No lock is held.
    pub(crate) fn project_here(&self, host: &dyn Host, id: &str) -> Result<ProjectInfo> {
        let known = self.known().project(id).cloned();
        known.map_or_else(|| Inner::project(host, id), Ok)
    }
}

/// For each conflict who has to settle it, how many files it is in, and whether an agent does it.
fn waits_of(space: &Space, rid: &str, lid: &str, stuck: &[WireStuck]) -> BTreeMap<Whom, (u32, bool)> {
    let one = |stuck: &WireStuck| {
        let member = space.member_of(&stuck.member);
        let settler = member.map(|member| space.settler(rid, lid, &member, &stuck.commit));
        let guest = match settler {
            Some(Settler::Guest(guest)) => Some(guest),
            Some(Settler::Itself | Settler::Person) | None => None,
        };
        ((stuck.member.clone(), guest), (stuck.files.len() as u32, stuck.agent))
    };
    stuck.iter().filter(|stuck| stuck.why.is_none()).map(one).collect()
}

/// The commits of `me` that wait to be taken into the line and that came from the copy of a guest.
fn of_guests(
    project: &ProjectInfo,
    me: &str,
    refs: &rule::Refs,
    folders: &[Folder],
    copies: &BTreeMap<Whose, CopyAt>,
    cache: &mut Cache,
) -> Vec<OfGuest> {
    let mut out = Vec::new();
    for (_, commit) in refs.open.iter().filter(|(member, _)| member == rule::short(me)) {
        for folder in folders {
            let (Some(guest), Some(at)) = (folder.whose.guest(), copies.get(&folder.whose)) else {
                continue;
            };
            // Also while it settles the conflict: the commit with the marks has it.
            if !at.in_line && cache.contains(&project.root, &at.head, commit).unwrap_or(false) {
                out.push(OfGuest {
                    commit: commit.clone(),
                    guest,
                    gave_up: folder.gave_up,
                });
                break;
            }
        }
    }
    out
}

/// Commits of the line that the pull request does not have.
fn count_behind(project: &ProjectInfo, line: Option<&str>, pull: Option<&str>, run: &mut Run) -> u32 {
    let (Some(line), Some(pull)) = (line, pull) else {
        return 0;
    };
    if line == pull {
        return 0;
    }
    if let Some((_, _, behind)) = run.behind.as_ref().filter(|(a, b, _)| a == line && b == pull) {
        return *behind;
    }
    let numbers = match lane::has(&project.root, pull) {
        true => lane::numbers(project, pull, line).ok(),
        false => None,
    };
    let behind = numbers.map_or(0, |numbers| numbers.ahead);
    run.behind = Some((line.to_string(), pull.to_string(), behind));
    behind
}

/// The branches of the repository `rid` the rule runs for. A closed one is among them: what
/// was offered before it was closed still comes together, and it can be opened again.
fn tasks_of(space: &Space, rid: &str, merges: bool, now: i64) -> Vec<Task> {
    let mut tasks = Vec::new();
    for (lid, lane) in &space.lanes.all {
        let Some(view) = space
            .lane_view_for_rule(rid, lid, merges)
            .filter(|_| Space::is_alive(&lane.told, now))
        else {
            continue;
        };
        let mut folders = Vec::new();
        for (whose, rec) in lane.here.repos.get(rid).into_iter().flat_map(RepoHere::copies) {
            folders.push(Folder {
                whose,
                copy: rec.copy(),
                settle: rec.settle.as_ref().map(|settle| settle.merged.clone()),
                cut: rec.turn,
                gave_up: rec.tries >= TRIES,
            });
        }
        let pull = space.lane_repo(rid, lid).and_then(|repo| repo.p.as_ref());
        tasks.push(Task {
            lid: lid.clone(),
            view,
            folders,
            pull: pull.map(|pull| pull.head.clone()),
        });
    }
    // The newest first: with many of them, what people work on now does not wait.
    tasks.sort_by_key(|task| {
        let told = &space.lanes.all[&task.lid].told;
        (!told.open, std::cmp::Reverse(told.at))
    });
    tasks
}

/// What the rule needs of this computer beside git.
struct Here<'a> {
    inner: &'a Arc<Inner>,
    host: &'a Arc<dyn Host>,
    mover: &'a Arc<Mover>,
    lid: &'a str,
    /// Commits another computer need not send.
    have: &'a [String],
    /// What this computer's user shares in the workspace beside its branches.
    given: &'a [String],
    /// How often somebody had each copy when the pass began.
    used: &'a HashMap<Key, u64>,
    project: &'a ProjectInfo,
    folders: BTreeMap<Whose, PathBuf>,
}

impl Here<'_> {
    fn key(&self, whose: Whose) -> Key {
        Key {
            workspace: self.mover.workspace.clone(),
            lid: self.lid.to_string(),
            rid: self.mover.rid.clone(),
            whose,
        }
    }

    /// A program of the user's works in this folder: a run of the board, or an agent in the
    /// app's own terminal.
    fn busy(&self, whose: Whose) -> bool {
        let folder = self.folders.get(&whose);
        folder.is_some_and(|folder| self.host.works_in(folder).is_some())
    }

    /// Change the branch in the record, and nothing when that cannot be stored.
    fn store(&self, change: impl FnOnce(&mut Space) -> Result<()>) -> Result<()> {
        let mut st = self.inner.state();
        change(crate::act::space_mut(&mut st, &self.mover.workspace)?)
    }
}

impl Outside for Here<'_> {
    fn now(&self) -> Duration {
        self.inner.movers.now()
    }

    fn given(&self) -> &[String] {
        self.given
    }

    fn bring(&mut self, from: &str, commit: &str) -> Brought {
        let owner: Option<Fingerprint> = {
            let st = self.inner.state();
            let space = st.spaces.get(&self.mover.workspace);
            space.and_then(|space| space.member_of(from))
        };
        match owner {
            Some(owner) => self
                .inner
                .bring(self.mover, self.lid, owner, commit, self.have, self.project),
            None => Brought::No,
        }
    }

    fn free(&mut self, whose: Whose) -> bool {
        self.quiet(whose) && !self.busy(whose)
    }

    fn quiet(&mut self, whose: Whose) -> bool {
        let (key, uses) = (self.key(whose), &self.inner.movers.uses);
        uses.of(&key).is_none() && uses.times().get(&key) == self.used.get(&key)
    }

    fn claim(&mut self, whose: Whose) -> Option<Box<dyn Any>> {
        let claimed = self
            .inner
            .movers
            .uses
            .take(self.key(whose), Use::Moves, None, Duration::ZERO)?;
        match self.busy(whose) {
            true => None,
            false => Some(Box::new(claimed)),
        }
    }

    fn settle_over(&mut self, whose: Whose) -> Result<()> {
        self.store(|space| {
            self.inner.change_lane(&**self.host, space, self.lid, |lane| {
                let here = lane.here.repos.entry(self.mover.rid.clone()).or_default();
                if let Some(copy) = here.copy_mut(whose) {
                    copy.settle = None;
                }
            })
        })
    }

    fn take_over(&mut self, keeper: &Keeper) -> Result<()> {
        self.store(|space| {
            let known = space.lane_repo(&self.mover.rid, self.lid).map(|repo| repo.k.ver);
            if known.is_none_or(|ver| ver >= keeper.ver) {
                bail!("somebody else keeps this branch by now");
            }
            self.inner.change_lane(&**self.host, space, self.lid, |lane| {
                let repo = lane.told.repos.iter_mut().find(|repo| repo.rid == self.mover.rid);
                if let Some(repo) = repo {
                    repo.k = wire_keeper(keeper);
                }
            })?;
            self.inner.tell_lane(space, self.lid);
            Ok(())
        })
    }
}
