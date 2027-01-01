//! The agents of members at work here.
//!
//! A member whose computer does not have a repository lets its agent work at one who has it. The
//! model runs on the member's own computer; only its tools reach into a folder here, one after
//! the other over the link ([`session`]). This computer decides at each of them whether that
//! member may still work here, and nothing it sends is ever started here.
//!
//! A guest that writes has a copy of the branch of its own, as this computer's agent has one
//! ([`crate::lanes::copies`]). One that only reads and has no branch shares a folder with the
//! others that read. Both are Argus' own folders, never one of the user's.

pub(crate) mod session;

use crate::host::Host;
use crate::lanes::copies::{Key, Use};
use crate::lanes::CopyRec;
use crate::records::{workspace_record, GuestsRec, Rows};
use crate::rule::{Guest, Whose};
use crate::team::{complain, lock, Inner, Space};
use crate::text::rfc3339;
use crate::Fingerprint;
use anyhow::{anyhow, bail, Result};
use argus_projects::{lane, ProjectInfo};
use serde_json::{json, Value};
use session::{Session, Tools};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// After so long it is tried again to take a folder away that has work nobody sent.
const HOLDS_WORK: Duration = Duration::from_secs(600);
/// How long the end of the program waits for the thread that takes folders away.
const TIDY_ENDS: Duration = Duration::from_secs(5);

/// What this computer has of the agents that are guests here.
#[derive(Default)]
pub(crate) struct Core {
    /// Made up anew each time this program starts, see [`crate::proto::CoreAsk::boot`].
    pub boot: Boot,
    /// By key. This lock and the next ones are held for a moment only, and whoever has one of
    /// them never takes the state.
    pub sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    /// The folders of all copies of guests, also those of workspaces that are over.
    pub folders: Mutex<BTreeSet<PathBuf>>,
    /// The folders to read in, by name. The lock of one is held while git makes it, and only
    /// those who need the same folder wait for it.
    reading: Mutex<BTreeMap<String, Arc<Mutex<ReadBy>>>>,
    tidier: Mutex<Option<JoinHandle<()>>>,
    tidied: Mutex<Option<Instant>>,
    /// Copies that could not go, and when that was tried.
    held: Mutex<HashMap<PathBuf, Instant>>,
    /// Commands of all guests that run now.
    pub commands: AtomicUsize,
    #[cfg(test)]
    pub make_tools: Mutex<Option<MakeTools>>,
    #[cfg(test)]
    pub no_room: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
pub(crate) type MakeTools = fn(&Path, bool) -> Box<dyn Tools>;

/// A word nobody can guess.
pub(crate) struct Boot(String);

impl Default for Boot {
    fn default() -> Boot {
        Boot(crate::text::random_hex::<8>())
    }
}

impl std::ops::Deref for Boot {
    type Target = String;

    fn deref(&self) -> &String {
        &self.0
    }
}

#[derive(Default)]
struct ReadBy {
    sessions: u32,
    at: String,
}

/// A folder to read in, while a session has it. Nothing moves or removes it meanwhile.
pub(crate) struct Reading {
    pub folder: PathBuf,
    /// The commit that is in it.
    pub at: String,
    by: Arc<Mutex<ReadBy>>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        lock(&self.by).sessions -= 1;
    }
}

/// Why something is not done here: a word of a fixed list, and a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refused {
    pub why: &'static str,
    pub text: String,
}

pub(crate) fn refusal(why: &'static str) -> Refused {
    let text = match why {
        "closed_here" => "The agents of members may not work on this computer.",
        "no" => "This member may not do this here.",
        "busy" => "Somebody works in this folder now, or this computer is busy. Try it again in a moment.",
        "held" => {
            "The folder there has changes that nobody sent. The person at that computer has to send or remove them."
        }
        "conflict" => "A conflict in this branch is for the person at that computer to settle.",
        "closed" => "This branch is closed.",
        "none" => "This repository is not here, or it is not in this branch.",
        "full" => "Too many agents work on this computer now. Try it again later.",
        "disk" => "This computer has too little room on its disk.",
        "paused" => "All agents of the workspace are paused.",
        "stopped" => "The person at that computer stopped this work.",
        "over" => "This work is over.",
        _ => "This could not be done.",
    };
    Refused {
        why,
        text: text.to_string(),
    }
}

impl Core {
    #[cfg(test)]
    pub(crate) fn tidied(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        lock(&self.tidied)
    }

    fn room(&self) -> u64 {
        #[cfg(test)]
        if self.no_room.load(SeqCst) {
            return u64::MAX;
        }
        session::ROOM
    }

    fn tools(
        &self,
        project: &ProjectInfo,
        folder: &Path,
        start: Option<&str>,
        began: &str,
        write: bool,
    ) -> Result<Box<dyn Tools>> {
        #[cfg(test)]
        if let Some(make) = *lock(&self.make_tools) {
            return Ok(make(folder, write));
        }
        // Only the agent of this member works in the folder: a new file in it is of a turn of its
        // own that was cut.
        let hands = argus_projects::hands::Hands::new(project, folder, start, began, write)?;
        Ok(Box::new(hands.goes_on()?))
    }

    /// The folder with what the default branch of a repository has now. It stands still while
    /// somebody reads in it.
    fn read_in(&self, data_dir: &Path, project: &ProjectInfo, workspace: &str, rid: &str) -> Result<Reading> {
        let name = reading_name(workspace, rid);
        let by = lock(&self.reading).entry(name.clone()).or_default().clone();
        let mut now = lock(&by);
        if now.sessions == 0 {
            let at = lane::start_point(project, None)?;
            lane::ready_to_read(project, data_dir, &name, &at)?;
            now.at = at;
        }
        now.sessions += 1;
        let at = now.at.clone();
        drop(now);
        Ok(Reading {
            folder: lane::reading_folder(data_dir, &name),
            at,
            by,
        })
    }
}

/// The ids of both are made of letters, digits and `_`.
fn reading_name(workspace: &str, rid: &str) -> String {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-');
    format!("{workspace}-{rid}").chars().filter(|c| plain(*c)).collect()
}

impl Space {
    /// Whether the user of this computer has to say if the agents of members may work here: only
    /// whoever made the workspace is asked, and only while somebody's agent waits for it.
    fn asks(&self) -> Vec<Fingerprint> {
        let is_open = self.rec.agents_here.is_none() && self.is_admin() && self.is_in();
        if !is_open || self.connected().is_empty() {
            return Vec::new();
        }
        let waits = |id: &Fingerprint| {
            let live = self.live.get(id).filter(|live| live.connected);
            let told = live.and_then(|live| live.agent.as_ref());
            self.has_a_part(id) && told.and_then(|told| told.why.as_deref()) == Some("core_closed")
        };
        self.others().map(|(id, _)| *id).filter(waits).collect()
    }

    /// 1 while [`Space::asks`] waits for the user.
    pub(crate) fn core_needs(&self) -> usize {
        usize::from(!self.asks().is_empty())
    }
}

impl Inner {
    /// Whether the agent of `member` may work here now, in these repositories (each with the
    /// project that stood for it). It looks into the memory only: every call asks it anew.
    pub(crate) fn may_work_here(
        &self,
        member: &Fingerprint,
        workspace: &str,
        life: &str,
        repos: &[(String, String)],
    ) -> Result<(), &'static str> {
        let st = self.state();
        if !st.config.on || self.stop.load(SeqCst) {
            return Err("over");
        }
        let space = st.spaces.get(workspace).ok_or("no")?;
        let both = space.is_in() && space.takes_part() && *member != space.me && space.has_a_part(member);
        if !both || space.rec.life() != life {
            return Err("no");
        }
        if space.rec.agents_here != Some(true) {
            return Err("closed_here");
        }
        if space.agents.rules.paused {
            return Err("paused");
        }
        let is_here =
            |(rid, project): &(String, String)| !space.is_gone(rid) && space.project_of(rid) == Some(project.as_str());
        match repos.iter().all(is_here) {
            true => Ok(()),
            false => Err("none"),
        }
    }

    /// Whether the agents of members may run commands here too.
    pub(crate) fn may_run_here(&self, workspace: &str) -> bool {
        let st = self.state();
        let space = st.spaces.get(workspace);
        space.is_some_and(|space| space.rec.agents_here == Some(true) && space.rec.runs_here)
    }

    /// What a turn asks for as it begins: its repositories with their projects, and the life of
    /// the workspace.
    #[allow(clippy::type_complexity)]
    fn may_begin_here(
        &self,
        member: &Fingerprint,
        ask: &crate::proto::CoreAsk,
    ) -> Result<(Vec<(String, String)>, String), Refused> {
        let life = {
            let st = self.state();
            st.spaces.get(&ask.w).map(|space| space.rec.life())
        };
        let life = life.ok_or_else(|| refusal("no"))?;
        self.may_work_here(member, &ask.w, &life, &[]).map_err(refusal)?;
        let st = self.state();
        let space = st.spaces.get(&ask.w).ok_or_else(|| refusal("no"))?;
        if let Some(lid) = &ask.lid {
            let lane = space.lanes.all.get(lid).ok_or_else(|| refusal("none"))?;
            if ask.write && !lane.told.open {
                return Err(refusal("closed"));
            }
            if !ask.rids.iter().all(|rid| space.lane_repo(rid, lid).is_some()) {
                return Err(refusal("none"));
            }
        }
        let project = |rid: &String| {
            let project = space.project_of(rid).filter(|_| !space.is_gone(rid));
            Some((rid.clone(), project?.to_string()))
        };
        let repos: Option<Vec<(String, String)>> = ask.rids.iter().map(project).collect();
        Ok((repos.ok_or_else(|| refusal("none"))?, life))
    }

    pub(crate) fn my_name_in(&self, workspace: &str) -> String {
        let st = self.state();
        let space = st.spaces.get(workspace);
        space
            .map(|space| space.my_name(&st.config.device_name))
            .unwrap_or_default()
    }

    // ------------------------------------------------------------------- clicks

    /// The two switches: the user lets the agents of members work on the repositories that are
    /// connected here, and lets them run commands too, or does not. Off ends what they do now.
    pub(crate) fn open_here(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        open: Option<bool>,
        runs: Option<bool>,
    ) -> Result<()> {
        if runs == Some(true) && !host.runs_commands() {
            bail!("Commands of other members' agents can be run only on macOS.");
        }
        let may_run = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            let open = open.or(space.rec.agents_here);
            if runs == Some(true) && open != Some(true) {
                bail!("Let the agents of members work on this computer first.");
            }
            if open == Some(true) {
                space.may_act()?;
                if space.connected().is_empty() {
                    bail!("Connect a repository on this computer first.");
                }
            }
            let mut rec = space.rec.clone();
            rec.agents_here = open;
            rec.runs_here = open == Some(true) && runs.unwrap_or(rec.runs_here);
            Rows(host.store()).put(&[workspace_record(&rec, host.now())?])?;
            space.rec = rec;
            self.broadcast_known(space, &space.repos_msg());
            space.rec.runs_here
        };
        if !may_run {
            let all: Vec<Arc<Session>> = lock(&self.core.sessions).values().cloned().collect();
            let its = all.iter().filter(|one| one.workspace == workspace);
            its.for_each(|one| one.stop_commands());
        }
        self.look_at_sessions(host);
        Ok(())
    }

    /// The calls below `team/workspaces/<w>/core`. `None`: there is no such call.
    pub(crate) fn core_call(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        rest: &[&str],
        call: &argus_projects::Call,
    ) -> Option<Result<Value>> {
        let done = match (call.method, rest) {
            ("POST", []) => {
                let word = |key: &str| match call.body.get(key) {
                    None => Ok(None),
                    Some(said) => said
                        .as_bool()
                        .map(Some)
                        .ok_or_else(|| anyhow!("`{key}` is true or false.")),
                };
                match (word("open"), word("runs")) {
                    (Ok(None), Ok(None)) => Err(anyhow!("`open` is true or false.")),
                    (Ok(open), Ok(runs)) => self.open_here(host, workspace, open, runs),
                    (Err(error), _) | (_, Err(error)) => Err(error),
                }
            }
            ("POST", ["stop"]) => self.stop_guest(host, workspace, call.body),
            _ => return None,
        };
        Some(done.and_then(|()| self.workspace_json(&**host, workspace)))
    }

    fn stop_guest(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, body: &Value) -> Result<()> {
        let id = body.get("id").and_then(Value::as_str);
        let id = id.ok_or_else(|| anyhow!("`id` is missing."))?;
        let found = {
            let all = lock(&self.core.sessions);
            let mut all = all.values().filter(|one| one.workspace == workspace && one.is_live());
            all.find(|one| one.id == id).cloned()
        };
        // It can have ended by itself a moment ago.
        if let Some(session) = found {
            self.end_soon(host, &session, "stopped");
        }
        Ok(())
    }

    /// `core` of a workspace, from memory: whether the agents of members may work here, who waits
    /// for that, and who works now. `null` without a repository here.
    pub(crate) fn core_json(&self, space: &Space) -> Value {
        if space.connected().is_empty() {
            return Value::Null;
        }
        let asks = space.asks().into_iter();
        let asks = asks.map(|id| json!({ "member": id.hex(), "name": space.name_of(&id) }));
        let mut now: Vec<Arc<Session>> = lock(&self.core.sessions).values().cloned().collect();
        now.retain(|one| one.workspace == space.id() && one.is_at_work());
        now.sort_by_key(|one| (one.since, one.id.clone()));
        let works = now.iter().map(|one| {
            json!({
                "id": one.id,
                "member": one.member.hex(),
                "name": space.name_of(&one.member),
                "agent": space.agent_of(&one.member).and_then(|told| told.by.clone()),
                "branch": one.lid,
                "repos": one.repos.iter().map(|(rid, _)| rid).collect::<Vec<_>>(),
                "since": rfc3339(one.since),
                "files": one.files.load(SeqCst),
                "write": one.write,
                "command": one.command(),
            })
        });
        json!({
            "open": space.rec.agents_here,
            "runs": space.rec.agents_here == Some(true) && space.rec.runs_here,
            "asks": asks.collect::<Vec<_>>(),
            "works": works.collect::<Vec<_>>(),
        })
    }

    // ------------------------------------------------------------------- what is over

    /// Each tick: sessions whose member may not work here any more, is gone for long or does
    /// nothing, and now and then the folders nobody needs.
    pub(crate) fn tick_core(self: &Arc<Self>, host: &Arc<dyn Host>) {
        self.look_at_sessions(host);
        lock(&self.core.sessions).retain(|_, one| !one.is_forgotten());
        let mut tidier = lock(&self.core.tidier);
        let due = lock(&self.core.tidied).is_none_or(|at| at.elapsed() >= self.pace.tidy);
        if !due || self.stop.load(SeqCst) || tidier.as_ref().is_some_and(|one| !one.is_finished()) {
            return;
        }
        *lock(&self.core.tidied) = Some(Instant::now());
        let (inner, host) = (self.clone(), host.clone());
        let spawned = std::thread::Builder::new()
            .name("argus-team-tidy".to_string())
            .spawn(move || {
                inner.tidy_reading(&*host);
                inner.tidy_copies(&host);
            });
        *tidier = spawned.ok();
    }

    fn look_at_sessions(self: &Arc<Self>, host: &Arc<dyn Host>) {
        let all: Vec<Arc<Session>> = lock(&self.core.sessions).values().cloned().collect();
        for session in all.into_iter().filter(|one| one.is_live()) {
            let may = self.may_work_here(&session.member, &session.workspace, session.life(), &session.repos);
            let connected = {
                let st = self.state();
                let space = st.spaces.get(&session.workspace);
                space.is_some_and(|space| space.is_connected(&session.member))
            };
            let old = session.is_too_old(connected, &self.pace).then_some("over");
            if let Some(why) = may.err().or(old).or_else(|| session.over()) {
                self.end_soon(host, &session, why);
            }
        }
    }

    /// The program ends: every folder is let go of as it is. The next turn hears that this one
    /// was cut.
    pub(crate) fn close_core(&self) {
        let all: Vec<Arc<Session>> = std::mem::take(&mut *lock(&self.core.sessions)).into_values().collect();
        all.iter().for_each(|one| one.let_go());
        if let Some(tidier) = lock(&self.core.tidier).take() {
            let until = Instant::now() + TIDY_ENDS;
            while !tidier.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            if tidier.is_finished() {
                let _ = tidier.join();
            }
        }
    }

    /// Folders to read in of repositories that are not open for the agents of members any more.
    fn tidy_reading(&self, host: &dyn Host) {
        let wanted: BTreeSet<String> = {
            let st = self.state();
            let open = |space: &&Space| space.is_in() && space.takes_part() && space.rec.agents_here == Some(true);
            let open = st.spaces.values().filter(open);
            open.flat_map(|space| {
                let here = space.connected().into_iter();
                here.map(|(rid, _)| reading_name(space.id(), &rid)).collect::<Vec<_>>()
            })
            .collect()
        };
        for name in lane::readings(&self.data_dir) {
            if wanted.contains(&name) || self.stop.load(SeqCst) {
                continue;
            }
            let by = lock(&self.core.reading).entry(name.clone()).or_default().clone();
            // While somebody has it or makes it, it is for the next time.
            let Ok(now) = by.try_lock() else {
                continue;
            };
            if now.sessions > 0 {
                continue;
            }
            match lane::remove_reading(&self.data_dir, &name) {
                Ok(_) => host.folder_gone(&lane::reading_folder(&self.data_dir, &name)),
                Err(_) => complain("a folder to read in could not be removed"),
            }
        }
    }

    /// Copies of guests of branches that were closed and of workspaces that this computer left or
    /// was taken out of. One with work that nobody sent stays, and it stays known.
    fn tidy_copies(self: &Arc<Self>, host: &Arc<dyn Host>) {
        let Ok(all) = Rows(host.store()).guests() else {
            return;
        };
        for (life, rec) in all {
            for (rid, copies) in &rec.repos {
                for (guest, copy) in copies {
                    if self.stop.load(SeqCst) {
                        return;
                    }
                    let Some(guest) = Guest::of(guest) else {
                        continue;
                    };
                    self.tidy_copy(host, &life, &rec.lid, rid, guest, copy);
                }
            }
        }
    }

    pub(crate) fn tidy_copy(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        life: &str,
        lid: &str,
        rid: &str,
        guest: Guest,
        copy: &CopyRec,
    ) {
        // The workspace, the newest commit of the branch, when it goes on, and whether this
        // computer still is in that workspace.
        let (workspace, line, is_in) = {
            let st = self.state();
            let space = st.spaces.values().find(|space| space.rec.life() == life);
            let lane = space.and_then(|space| space.lanes.all.get(lid));
            if space.is_some_and(Space::is_in) && lane.is_some_and(|lane| lane.told.open) && !copy.making {
                return;
            }
            let now = space.and_then(|space| space.lanes.now.get(&(rid.to_string(), lid.to_string())));
            let line = now.and_then(|now| now.row.line.clone());
            (
                space.map(|space| space.id().to_string()),
                line,
                space.is_some_and(Space::is_in),
            )
        };
        let Some(root) = copy.root.as_ref() else {
            return;
        };
        let tried = lock(&self.core.held).get(&copy.path).copied();
        if tried.is_some_and(|at| at.elapsed() < HOLDS_WORK) {
            return;
        }
        // It stays. Without the workspace nothing shows it but the list of the project.
        let stays = || {
            lock(&self.core.held).insert(copy.path.clone(), Instant::now());
            if !is_in && lane::leave_copy(root, &copy.copy()).is_err() {
                complain("a folder that stays could not be put into the list of its project");
            }
        };
        if copy.settle.is_some() {
            stays();
            return;
        }
        let key = workspace.as_ref().map(|workspace| Key {
            workspace: workspace.clone(),
            lid: lid.to_string(),
            rid: rid.to_string(),
            whose: Whose::Guest(guest),
        });
        let held = key
            .clone()
            .map(|key| self.movers.uses.take(key, Use::Click, None, Duration::ZERO));
        if matches!(held, Some(None)) {
            return;
        }
        // Somebody may have worked in it since the list was read, and a copy that is made to its
        // end by now is not taken away like a part of one.
        let now = Rows(host.store()).guests().unwrap_or_default();
        let mut now = now.iter().filter(|(of, rec)| of == life && rec.lid == lid);
        let is_same = now.any(|(_, rec)| {
            let copies = rec.repos.get(rid);
            copies.and_then(|copies| copies.get(guest.id())) == Some(copy)
        });
        if !is_same {
            return;
        }
        let known = self
            .known()
            .projects
            .iter()
            .find(|project| project.root == *root)
            .cloned();
        let project = known.unwrap_or_else(|| ProjectInfo {
            id: String::new(),
            name: String::new(),
            root: root.clone(),
            git: true,
            default_branch: None,
            worktrees: Vec::new(),
        });
        let gone = match copy.seen.as_deref().filter(|_| copy.making) {
            Some(began) => lane::take_back_copy(&project, &copy.copy(), began),
            None => lane::remove_copy(&project, &copy.copy(), line.as_deref()),
        };
        if gone.is_err() {
            stays();
            return;
        }
        host.folder_gone(&copy.path);
        let mut st = self.state();
        let space = st.spaces.values_mut().find(|space| space.rec.life() == life);
        let is_known = |space: &&mut Space| space.lanes.all.contains_key(lid);
        let written = match space.filter(is_known) {
            Some(space) => {
                space
                    .lanes
                    .seen
                    .remove(&(rid.to_string(), lid.to_string(), Whose::Guest(guest)));
                self.change_lane(&**host, space, lid, |lane| {
                    if let Some(here) = lane.here.repos.get_mut(rid) {
                        here.set_copy(Whose::Guest(guest), None);
                    }
                })
            }
            None => forget_copy(&**host, life, lid, rid, guest),
        };
        drop(st);
        match written {
            Ok(()) => drop(lock(&self.core.folders).remove(&copy.path)),
            Err(_) => complain("a copy of a guest could not be forgotten"),
        }
    }

    /// `project` without the folders in which the agents of members work: they are no work of
    /// this computer's user, and the others are told of them by the names of those members.
    pub(crate) fn without_guests(&self, project: &ProjectInfo) -> ProjectInfo {
        let guests = lock(&self.core.folders).clone();
        let reading = lane::reading_folder(&self.data_dir, "x");
        let reading = reading.parent().and_then(|dir| dir.parent());
        let reading = reading.and_then(|dir| dir.canonicalize().ok());
        let mut project = project.clone();
        project.worktrees.retain(|folder| {
            let is_reading = reading.as_ref().is_some_and(|reading| folder.starts_with(reading));
            !is_reading && !guests.contains(folder)
        });
        project
    }
}

/// Take a copy out of the record of a workspace that is not here any more.
fn forget_copy(host: &dyn Host, life: &str, lid: &str, rid: &str, guest: Guest) -> Result<()> {
    let rows = Rows(host.store());
    let all = rows.guests()?.into_iter();
    let mut all = all.filter(|(of, rec)| of == life && rec.lid == lid);
    let Some((_, mut rec)): Option<(String, GuestsRec)> = all.next() else {
        return Ok(());
    };
    if let Some(copies) = rec.repos.get_mut(rid) {
        copies.remove(guest.id());
    }
    rec.repos.retain(|_, copies| !copies.is_empty());
    match rec.repos.is_empty() {
        true => rows.delete_guests(life, lid),
        false => rows.put_guests(life, &rec, host.now()),
    }
}
