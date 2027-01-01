//! The copies of this computer: folders in which a person or an agent works on a branch of the
//! workspace, each with a local branch of its own. For a branch and repository there is one for the
//! person, one for the person's agent, and one for the agent of each member who works here as a
//! guest ([`crate::core`]). Each is made when somebody begins to work there.
//!
//! A copy belongs to whoever works in it ([`Uses`]): while a turn runs there, or somebody
//! sends or settles, nothing else moves it. A turn that did not end well is never sent. Its
//! files stay where they are, and the next turn is told.

use super::mover::{lock, Mover, PASS};
use super::world::our_words;
use super::{sentence, CopyRec, NoWork, RepoHere, Sent, Work, WorkCopy, CLOSED, TRIES};
use crate::host::Host;
use crate::records::LaneRec;
use crate::rule::{self, place, CopyNow, Guest, Place, Whose};
use crate::team::{complain, Inner, Space};
use crate::text::{clean_line, NAME_CHARS};
use crate::Fingerprint;
use anyhow::{anyhow, bail, Result};
use argus_projects::commit::{commit_all, Author, Committed, LeftOut};
use argus_projects::lane::{self, Copy, Settling};
use argus_projects::quiet::{self, Held};
use argus_projects::ProjectInfo;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long somebody waits for a copy that is moved, or that another click works in.
const FREE: Duration = Duration::from_secs(20);
/// A look into the copies takes this part of the time at most.
const SHARE: u32 = 5;
const RARELY: Duration = Duration::from_secs(60);
/// So many rounds after the last change nothing goes on in a copy any more: two minutes. It is
/// looked at every 20 seconds then, and not every five.
const LATELY: u32 = 24;
const SELDOM: u32 = 4;
/// So long the end of a turn waits for its repository, and this long at a time.
const END: Duration = Duration::from_secs(5 * 60);
/// How often it is looked whether somebody has begun a branch.
const LOOK: Duration = Duration::from_millis(500);
const SLICE: Duration = Duration::from_secs(2);
/// Why an agent does not begin with a conflict in a picture, or in a file that one side changed
/// and the other one took out. Nothing in such a file says whether it is settled, so a person has
/// to say that for each one.
const FOR_A_PERSON: &str = "the conflict has files without marks";

/// What somebody does in a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// It goes on to the newest state.
    Moves,
    /// A turn of the agent.
    Turn,
    /// A click: something is sent, settled or removed.
    Click,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Key {
    pub workspace: String,
    pub lid: String,
    pub rid: String,
    pub whose: Whose,
}

/// Who works in which copy now. Nothing of it is stored.
#[derive(Default)]
pub(crate) struct Uses {
    all: Mutex<HashMap<Key, Use>>,
    /// How often a click or a turn had each copy.
    times: Mutex<HashMap<Key, u64>>,
    bell: Condvar,
}

impl Uses {
    pub(crate) fn of(&self, key: &Key) -> Option<Use> {
        lock(&self.all).get(key).copied()
    }

    pub(crate) fn times(&self) -> HashMap<Key, u64> {
        lock(&self.times).clone()
    }

    /// The copy for `what`, waited for at most `wait`. `after` is woken when it is given back.
    pub(crate) fn take(
        self: &Arc<Self>,
        key: Key,
        what: Use,
        after: Option<Arc<Mover>>,
        wait: Duration,
    ) -> Option<InUse> {
        let until = Instant::now() + wait;
        let mut all = lock(&self.all);
        while all.contains_key(&key) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let waited = self.bell.wait_timeout(all, left);
            all = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        all.insert(key.clone(), what);
        if what != Use::Moves {
            *lock(&self.times).entry(key.clone()).or_default() += 1;
        }
        drop(all);
        Some(InUse {
            uses: self.clone(),
            key,
            after,
        })
    }
}

/// A copy that belongs to somebody until this is dropped.
pub(crate) struct InUse {
    uses: Arc<Uses>,
    key: Key,
    after: Option<Arc<Mover>>,
}

impl Drop for InUse {
    fn drop(&mut self) {
        lock(&self.uses.all).remove(&self.key);
        self.uses.bell.notify_all();
        if let Some(mover) = &self.after {
            mover.poke();
        }
    }
}

/// A copy as the looker saw it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CopySeen {
    /// The changed files that a send would take, and their names.
    pub dirty: u32,
    pub paths: Vec<String>,
    /// Those that are never sent, such as `.env`. They wait for nobody.
    pub stays: Vec<LeftOut>,
    /// Another branch is checked out in it.
    pub other_branch: Option<String>,
    /// Files with the marks of a conflict that is being settled there.
    pub marked: Vec<String>,
    /// A turn or a run of the user's works in it.
    pub working: bool,
    /// Why nobody can look into it: its repository was moved, or its branch is gone. What lies
    /// in it is not known then.
    pub lost: Option<String>,
}

impl CopySeen {
    pub(crate) fn state(&self) -> &'static str {
        match self {
            _ if self.working => "working",
            _ if self.dirty > 0 || self.lost.is_some() => "changed",
            _ => "same",
        }
    }
}

/// When the looker was in a copy.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Looked {
    at: Instant,
    /// When it last found something else there than the time before.
    changed: Instant,
    /// An agent worked in it.
    working: bool,
}

impl Looked {
    /// Whether the copy is looked at again. Each look starts git, so it comes with every round
    /// only while something goes on: when somebody works there or reads the changes
    /// (`followed`), and for a while after a change.
    fn is_due(&self, now: Instant, check: Duration, followed: bool) -> bool {
        let lately = now.saturating_duration_since(self.changed) < check * LATELY;
        let every = match followed || self.working || lately {
            true => check,
            false => check * SELDOM,
        };
        now.saturating_duration_since(self.at) >= every
    }
}

/// One repository of a branch on this computer, for a click or a turn.
pub(crate) struct At {
    pub workspace: String,
    pub lid: String,
    pub rid: String,
    /// The names of the branch and of the repository.
    pub name: String,
    pub repo: String,
    pub project: ProjectInfo,
    pub mover: Arc<Mover>,
}

impl At {
    pub(crate) fn key(&self, whose: Whose) -> Key {
        Key {
            workspace: self.workspace.clone(),
            lid: self.lid.clone(),
            rid: self.rid.clone(),
            whose,
        }
    }
}

/// What the record and the last pass say of a branch in one repository.
pub(crate) struct Stand {
    pub here: RepoHere,
    pub line: Option<String>,
    /// Commits that wait on this computer: the person's, the agent's and those of guests.
    pub stuck: Vec<Waits>,
    /// The agent of this computer's user settles what is its own.
    pub by_agent: bool,
    /// The guests whose agents settle their own conflicts, and can do it now.
    pub trying: Vec<Guest>,
    /// Why the branch cannot be brought up to date here.
    pub trouble: Option<String>,
}

/// A commit that does not fit into the branch, and the guest whose copy it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waits {
    pub commit: String,
    pub guest: Option<Guest>,
}

/// What git's side makes. The copy of a guest has a function of its own there.
fn of(whose: Whose) -> lane::Whose {
    match whose {
        Whose::Own => lane::Whose::Own,
        Whose::Agent | Whose::Guest(_) => lane::Whose::Agent,
    }
}

impl Inner {
    /// The branch `lid` in the repository `rid`, when this computer's user can work there.
    pub(crate) fn at(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, lid: &str, rid: &str) -> Result<At> {
        let (project_id, name, repo) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            let lane = space.lanes.all.get(lid);
            let lane = lane.ok_or_else(|| anyhow!("This branch is not in the workspace."))?;
            let repo = space.repo_name(rid);
            if !lane.told.repos.iter().any(|known| known.rid == rid) {
                bail!("The branch is not in this repository.");
            }
            let project = space.project_of(rid).map(str::to_string);
            let project = project.ok_or_else(|| anyhow!("{repo} is not connected on this computer."))?;
            (project, lane.told.name.clone(), repo)
        };
        Ok(At {
            workspace: workspace.to_string(),
            lid: lid.to_string(),
            rid: rid.to_string(),
            name,
            repo,
            project: self.project_here(&**host, &project_id)?,
            mover: self.mover(host, workspace, rid),
        })
    }

    pub(crate) fn stand(&self, at: &At) -> Result<Stand> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &at.workspace)?;
        let me = space.me.hex();
        let now = space.lanes.now.get(&(at.rid.clone(), at.lid.clone()));
        let stuck = space.stuck_now(&at.rid, &at.lid).iter();
        let stuck = stuck.filter(|stuck| stuck.member == rule::short(&me) && stuck.why.is_none());
        let guest = |commit: &str| {
            let mut all = now.into_iter().flat_map(|now| &now.of_guests);
            all.find(|of| of.commit == commit).map(|of| of.guest)
        };
        let stuck = stuck.map(|stuck| Waits {
            commit: stuck.commit.clone(),
            guest: guest(&stuck.commit),
        });
        let here = space.repo_here(&at.rid, &at.lid).cloned().unwrap_or_default();
        let guests = here.copies().filter(|(_, rec)| rec.tries < TRIES);
        let trying = guests.filter_map(|(whose, _)| whose.guest()).filter(|guest| {
            let member = space.member_of(guest.id());
            member.is_some_and(|member| space.settles_there(&member) && space.is_connected(&member))
        });
        Ok(Stand {
            trying: trying.collect(),
            here,
            line: now.and_then(|now| now.row.line.clone()),
            stuck: stuck.collect(),
            by_agent: space.settles_itself(&space.me, &at.rid, &at.lid),
            trouble: now.and_then(|now| now.trouble.clone()),
        })
    }

    /// Change what this computer notes of the branch in one repository.
    pub(crate) fn note(&self, host: &dyn Host, at: &At, change: impl FnOnce(&mut RepoHere)) -> Result<()> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &at.workspace)?;
        self.change_lane(host, space, &at.lid, |lane| {
            change(lane.here.repos.entry(at.rid.clone()).or_default());
        })
    }

    fn note_copy(&self, host: &dyn Host, at: &At, whose: Whose, change: impl FnOnce(&mut CopyRec)) -> Result<()> {
        self.note(host, at, |here| {
            if let Some(copy) = here.copy_mut(whose) {
                change(copy);
            }
        })
    }

    /// Whose name a commit in the copy of `whose` gets when git knows none on this computer. One
    /// of a guest always has the name of that member.
    pub(crate) fn author(&self, workspace: &str, whose: Whose) -> Author {
        let st = self.state();
        let space = st.spaces.get(workspace);
        let name = space.map(|space| match whose.guest() {
            None => space.my_name(&st.config.device_name),
            Some(guest) => {
                let member = space.member_of(guest.id());
                clean_line(&member.map(|id| space.name_of(&id)).unwrap_or_default(), NAME_CHARS)
            }
        });
        let name = name
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| if whose.guest().is_some() { "Member" } else { "Argus" }.to_string());
        let short: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
        Author {
            email: format!("{}@argus.invalid", short.to_lowercase()),
            name,
            agent: whose.is_agents(),
            always: whose.guest().is_some(),
        }
    }

    /// Wait until the computer of `member` has the branch in each of these repositories, at most
    /// until `until`. A branch that was made on a computer without the repository has no commit
    /// yet: one that has the repository begins it some seconds later, see [`crate::rule`], and the
    /// others fetch it from there. An agent is faster than that.
    pub(crate) fn until_begun(
        &self,
        workspace: &str,
        member: &Fingerprint,
        rids: &[String],
        lid: &str,
        until: Instant,
    ) {
        let until = until.min(Instant::now() + self.begins_within());
        let begun = || {
            let st = self.state();
            let space = st.spaces.get(workspace);
            space.is_none_or(|space| space.has_begun(member, rids, lid))
        };
        while !begun() && Instant::now() < until && self.pause(LOOK) {}
    }

    /// The copy of the branch there, made when there is none.
    pub(crate) fn copy_at(&self, host: &dyn Host, at: &At, whose: Whose) -> Result<(CopyRec, bool)> {
        let stand = self.stand(at)?;
        if let Some(rec) = stand.here.copy(whose) {
            if rec.path.is_dir() {
                return Ok((rec.clone(), false));
            }
        }
        let stand = match (&stand.line, &stand.trouble) {
            (None, None) => {
                let (rids, until) = (std::slice::from_ref(&at.rid), Instant::now() + self.begins_within());
                self.until_begun(&at.workspace, &self.me(), rids, &at.lid, until);
                self.stand(at)?
            }
            _ => stand,
        };
        let line = stand.line.ok_or_else(|| match stand.trouble {
            // It was begun, and what came of it cannot be taken here.
            Some(trouble) => anyhow!("{trouble}"),
            None => anyhow!(
                "Nobody who is online has begun #{} in {} yet. Try it again when one of them is there.",
                at.name,
                at.repo
            ),
        })?;
        let guest = whose
            .guest()
            .map(|guest| (guest, self.guest_slug(&at.workspace, guest)));
        let called = self.guest_name(at, whose);
        let half = |copy: &Copy| CopyRec {
            path: copy.path.clone(),
            branch: copy.branch.clone(),
            seen: Some(line.clone()),
            root: Some(at.project.root.clone()),
            making: true,
            name: called.clone(),
            ..CopyRec::default()
        };
        let made = match &guest {
            None => lane::make_copy(&at.project, &self.data_dir, &at.name, of(whose), &line),
            Some((guest, name)) => {
                let left = stand.here.guests.get(guest.id()).filter(|copy| copy.making);
                if let Some((left, began)) = left.and_then(|left| Some((left, left.seen.as_deref()?))) {
                    lane::take_back_copy(&at.project, &left.copy(), began)?;
                }
                let keep = |copy: &Copy| self.note(host, at, |here| here.set_copy(whose, Some(half(copy))));
                let made = lane::make_guest_copy(&at.project, &self.data_dir, &at.name, name, &line, &keep);
                if made.is_err() {
                    // Git took back what there was of it. What it could not is still known.
                    self.note(host, at, |here| {
                        if here.guests.get(guest.id()).is_some_and(|copy| !copy.path.exists()) {
                            here.set_copy(whose, None);
                        }
                    })?;
                }
                made
            }
        };
        let Copy { path, branch } = made.map_err(|why| {
            // To git a branch is a file: beside `argus` there is no place for a folder of that name.
            let own = lane::heads_of(&at.project.root, &["argus".to_string()]).unwrap_or_default();
            let end = match (&guest, whose) {
                (Some((_, name)), _) => format!("-{name}-agent"),
                (None, Whose::Own) => String::new(),
                (None, _) => "-agent".to_string(),
            };
            match own.is_empty() {
                true => why,
                false => anyhow!(
                    "In this repository a branch is called argus, so git cannot make argus/{}{end}. Rename that \
                     branch first.",
                    at.name
                ),
            }
        })?;
        let rec = CopyRec {
            path,
            branch,
            seen: Some(line),
            root: guest.is_some().then(|| at.project.root.clone()),
            name: called.clone(),
            ..CopyRec::default()
        };
        let made = rec.clone();
        // A folder nobody has noted would stay for ever.
        if let Err(error) = self.note(host, at, |here| here.set_copy(whose, Some(made))) {
            let _ = lane::remove_copy(&at.project, &rec.copy(), None);
            return Err(error);
        }
        Ok((rec, true))
    }

    /// The name of the member whose agent works in the copy.
    fn guest_name(&self, at: &At, whose: Whose) -> Option<String> {
        let st = self.state();
        let space = st.spaces.get(&at.workspace)?;
        Some(space.name_of(&space.member_of(whose.guest()?.id())?))
    }

    /// What stands for a member in the names of the folder and the branch of its copy.
    fn guest_slug(&self, workspace: &str, guest: Guest) -> String {
        let st = self.state();
        let space = st.spaces.get(workspace);
        let member = space.and_then(|space| Some((space, space.member_of(guest.id())?)));
        let name = member.map(|(space, member)| space.slug_of(&member));
        let name = name.filter(|name| lane::is_slug(name));
        // A name of digits alone, or one that nobody knows any more.
        name.unwrap_or_else(|| format!("m{}", &guest.id()[..6]))
    }

    // ------------------------------------------------------------------- turns of an agent

    pub(crate) fn begin_work(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        rids: &[String],
        whose: Whose,
        write: bool,
    ) -> Result<Work, NoWork> {
        let failed = no_work;
        let open = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace).map_err(failed)?;
            space.lanes.all.get(lid).map(|lane| lane.told.open)
        };
        match open {
            Some(true) => {}
            // A closed one can still be read.
            Some(false) if !write => {}
            Some(false) => return Err(NoWork::Closed),
            None => return Err(NoWork::Failed("This branch is not in the workspace.".to_string())),
        }
        if rids.is_empty() {
            return Err(NoWork::Failed("No repository of this branch was named.".to_string()));
        }
        let mut work = Work {
            copies: Vec::new(),
            cut: false,
            workspace: workspace.to_string(),
            lid: lid.to_string(),
            whose,
            write,
            began: Vec::new(),
            held: Vec::new(),
        };
        let mut places: Vec<At> = Vec::new();
        for rid in rids {
            places.push(self.at(host, workspace, lid, rid).map_err(failed)?);
        }
        for at in &places {
            let held = (self.movers.uses).take(at.key(whose), Use::Turn, Some(at.mover.clone()), FREE);
            work.held.push(held.ok_or(NoWork::Busy)?);
            // With what the others sent until now.
            at.mover.settled(PASS);
            self.begin_in(&**host, at, write, &mut work)?;
        }
        if write {
            for at in &places {
                self.note_copy(&**host, at, whose, |copy| copy.turn = true)
                    .map_err(failed)?;
            }
        }
        Ok(work)
    }

    fn begin_in(self: &Arc<Self>, host: &dyn Host, at: &At, write: bool, work: &mut Work) -> Result<(), NoWork> {
        let failed = no_work;
        let whose = work.whose;
        let (mut rec, _) = self.copy_at(host, at, whose).map_err(failed)?;
        let copy = rec.copy();
        if let Some(settle) = rec.settle.clone().filter(|_| rec.by_agent) {
            // Somebody else settled it while the turn for it was cut.
            let line = self.stand(at).map_err(failed)?.line;
            let has = |line: &str| lane::contains(&at.project.root, line, &settle.offered).unwrap_or(false);
            if line.as_deref().is_some_and(has) {
                lane::settle_stop(&at.project, &copy, &settle).map_err(|_| NoWork::Held)?;
                self.note_copy(host, at, whose, |copy| {
                    copy.settle = None;
                    copy.turn = false;
                })
                .map_err(failed)?;
                (rec.settle, rec.turn) = (None, false);
            }
        }
        // A file that is never sent waits for nobody, so it does not keep the agent from its work.
        let (seen, _) = lane::look_sorted(&at.project, &copy, lane::Whose::Agent).map_err(failed)?;
        if let Some(other) = seen.other_branch {
            // A guest is not told where its folder lies.
            let folder = match whose.guest() {
                None => format!(" ({})", rec.path.display()),
                Some(_) => String::new(),
            };
            return Err(NoWork::Failed(format!(
                "{other} is checked out in the agent's copy of #{}{folder}, and not its own branch {}.",
                at.name, rec.branch
            )));
        }
        let waits =
            seen.paths.iter().any(|path| !rec.left_out.contains(path)) || seen.dirty as usize > seen.paths.len();
        let mut conflict = None;
        // Where the work of this copy begins that the branch does not have.
        let mut from = None;
        if let Some(settle) = &rec.settle {
            // The agent of a guest that gave it up leaves it to the person who has the folder.
            if !rec.by_agent || whose.guest().is_some() && rec.tries >= TRIES {
                return Err(NoWork::Conflict);
            }
            // The turn that was to settle it was cut.
            work.cut = true;
            conflict = Some(settle.files.clone());
        } else if waits && !rec.turn && write {
            return Err(NoWork::Held);
        } else {
            let stand = self.stand(at).map_err(failed)?;
            if let Some(line) = stand.line.as_deref().filter(|_| rec.turn) {
                // The agent of the turn before may have committed by itself.
                let left = lane::meets(&at.project.root, line, &seen.head).map_err(failed)?;
                from = left.filter(|left| *left != seen.head);
            }
            work.cut |= rec.turn && (waits || from.is_some());
            if write && !stand.stuck.is_empty() {
                conflict = self.begin_to_settle(host, at, whose, &rec, &stand, waits)?;
            }
            if conflict.is_none() {
                if let Some(line) = &stand.line {
                    // It stays where it is when something of the agent's own would be lost.
                    lane::forward(&at.project, &copy, line).map_err(failed)?;
                }
            }
        }
        let head = lane::look(&at.project, &copy).map_err(failed)?.head;
        work.copies.push(WorkCopy {
            rid: at.rid.clone(),
            project_id: at.project.id.clone(),
            dir: rec.path.clone(),
            moved: rec.seen.as_ref().is_some_and(|seen| *seen != head),
            conflict,
        });
        work.began.push(from.unwrap_or(head));
        Ok(())
    }

    /// The conflict that waits for the agent of `whose`, in its copy. `None`: it is not one of
    /// its commits, and the turn goes on without it.
    fn begin_to_settle(
        self: &Arc<Self>,
        host: &dyn Host,
        at: &At,
        whose: Whose,
        rec: &CopyRec,
        stand: &Stand,
        waits: bool,
    ) -> Result<Option<Vec<String>>, NoWork> {
        let failed = no_work;
        let root = &at.project.root;
        let head = lane::look(&at.project, &rec.copy()).map_err(failed)?.head;
        let Some(line) = stand.line.as_deref() else {
            return Ok(None);
        };
        let does = match whose.guest() {
            None => stand.by_agent,
            Some(guest) => stand.trying.contains(&guest),
        };
        let mine = stand.stuck.iter().filter(|stuck| does && stuck.guest == whose.guest());
        let mine: Vec<&String> = mine.map(|stuck| &stuck.commit).collect();
        if mine.is_empty() {
            // It is for a person, or for the agent of another copy. When it is a commit of this
            // copy the agent cannot go on.
            let its_own = stand
                .stuck
                .iter()
                .any(|stuck| lane::contains(root, &head, &stuck.commit).unwrap_or(false));
            return match its_own {
                true => Err(NoWork::Conflict),
                false => Ok(None),
            };
        }
        if waits {
            return Ok(None);
        }
        let now = [CopyNow {
            whose,
            head,
            settle: None,
            free: true,
            sends: true,
        }];
        for stuck in mine {
            let mut contains = |newer: &str, older: &str| lane::contains(root, newer, older);
            let found = place(&now, &[whose], stuck, line, &mut contains).map_err(failed)?;
            let Some(Place::Copy(_, offered)) = found else {
                continue;
            };
            return match self.settle_in(host, at, whose, rec, line, &offered, true) {
                Ok(Ok(settling)) => Ok(Some(settling.files)),
                // The next pass puts them together.
                Ok(Err(why)) if why == lane::FIT => Ok(None),
                Ok(Err(why)) => Err(NoWork::Failed(sentence(&why))),
                Err(error) if error.to_string() == FOR_A_PERSON => {
                    match whose.guest() {
                        None => self.leave_conflict(host, &at.workspace, &at.lid, &at.rid),
                        Some(guest) => note_failed(self.left_by_guest(host, at, guest)),
                    }
                    Err(NoWork::Conflict)
                }
                Err(error) => Err(failed(error)),
            };
        }
        Ok(None)
    }

    /// The agent of `guest` does not settle its conflict any more. The next pass tells everybody
    /// whose it is now.
    pub(crate) fn left_by_guest(&self, host: &dyn Host, at: &At, guest: Guest) -> Result<()> {
        self.note_copy(host, at, Whose::Guest(guest), |copy| copy.tries = TRIES)?;
        at.mover.poke();
        Ok(())
    }

    /// Put the line and the commit together in the copy, with git's marks. The inner error is
    /// the reason why the copy stays as it is.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_in(
        &self,
        host: &dyn Host,
        at: &At,
        whose: Whose,
        rec: &CopyRec,
        line: &str,
        offered: &str,
        by_agent: bool,
    ) -> Result<Result<Settling, String>> {
        let mut keep = |settling: &Settling| {
            if by_agent && !settling.choose.is_empty() {
                bail!(FOR_A_PERSON);
            }
            self.note_copy(host, at, whose, |copy| {
                copy.settle = Some(settling.clone());
                copy.by_agent = by_agent;
            })
        };
        let begun = lane::settle_start(&at.project, &rec.copy(), line, offered, &mut keep);
        if !matches!(begun, Ok(Ok(_))) {
            // The folder did not move, so the note is about nothing. Should the record not take
            // that now, the next pass sees it.
            let _ = self.note_copy(host, at, whose, |copy| copy.settle = None);
        }
        begun
    }

    pub(crate) fn end_work(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        work: Work,
        message: &str,
        ended_well: bool,
    ) -> Vec<Sent> {
        let mut out = Vec::new();
        if work.write {
            for (copy, began) in work.copies.iter().zip(&work.began) {
                let at = self.at(host, &work.workspace, &work.lid, &copy.rid);
                let sent = at.and_then(|at| match ended_well {
                    true => {
                        let _held = self.hold_for_the_end(&at);
                        self.send_turn(&**host, &at, work.whose, began, message)
                    }
                    false => self.left_in(&**host, &at, work.whose, began),
                });
                out.push(sent.unwrap_or_else(|error| Sent {
                    rid: copy.rid.clone(),
                    why: Some(sentence(&format!("{error:#}"))),
                    ..Sent::default()
                }));
            }
        }
        let places: Vec<(String, String)> = work
            .copies
            .iter()
            .map(|copy| (work.workspace.clone(), copy.rid.clone()))
            .collect();
        self.look_again();
        // The copies may move again, and what was sent is on its way when this returns.
        drop(work);
        for mover in places
            .iter()
            .filter_map(|(workspace, rid)| self.movers.of(workspace, rid))
        {
            mover.settled(PASS);
        }
        out
    }

    /// The repository for the end of a turn. Another step can have it for minutes, as when a
    /// large copy is made, and what the agent did would wait for the next turn then.
    fn hold_for_the_end(&self, at: &At) -> Option<Held> {
        let until = Instant::now() + END;
        loop {
            let began = Instant::now();
            let held = quiet::hold(&at.project.root, SLICE);
            // At once and without it: there is no repository.
            let is_over = began.elapsed() < SLICE || Instant::now() >= until || self.stop.load(SeqCst);
            if held.is_some() || is_over {
                return held;
            }
        }
    }

    /// What a turn that did not end well leaves in the copy of its agent, files and commits alike.
    /// Nothing of it is sent.
    fn left_in(&self, host: &dyn Host, at: &At, whose: Whose, began: &str) -> Result<Sent> {
        let rec = self.stand(at)?.here.copy(whose).cloned();
        let rec = rec.ok_or_else(|| anyhow!("The agent's copy is gone."))?;
        let (seen, _) = lane::look_sorted(&at.project, &rec.copy(), lane::Whose::Agent)?;
        let new = seen.paths.iter().filter(|path| !rec.left_out.contains(path)).count();
        let more = (seen.dirty as usize).saturating_sub(seen.paths.len());
        let committed = match seen.head == began || rec.settle.is_some() {
            true => 0,
            false => lane::numbers(&at.project, began, &seen.head).map_or(0, |numbers| numbers.files),
        };
        if new + more == 0 && seen.head == began && rec.settle.is_none() {
            // Nothing, as of one that did not start. What somebody puts there now is not its work.
            self.note_copy(host, at, whose, |copy| copy.turn = false)?;
        }
        Ok(Sent {
            rid: at.rid.clone(),
            files: (new + more) as u32 + committed,
            ..Sent::default()
        })
    }

    /// Commit what a turn that ended well left in the copy of its agent.
    fn send_turn(&self, host: &dyn Host, at: &At, whose: Whose, began: &str, message: &str) -> Result<Sent> {
        let stand = self.stand(at)?;
        let rec = stand
            .here
            .copy(whose)
            .cloned()
            .ok_or_else(|| anyhow!("The agent's copy is gone."))?;
        let mut sent = Sent {
            rid: at.rid.clone(),
            ..Sent::default()
        };
        let left_out: Vec<String>;
        if let Some(settling) = &rec.settle {
            let marked = lane::settle_left(&rec.copy(), settling)?;
            let settled = match marked.is_empty() {
                true => self.settle_out(host, at, whose, &rec, settling, &[], message)?,
                false => Err(marked),
            };
            match settled {
                Ok(commit) => {
                    sent.files = settling.files.len() as u32;
                    sent.commit = Some(commit);
                    // What the run before left out lies there still, beside what this one did.
                    let seen = lane::look_sorted(&at.project, &rec.copy(), lane::Whose::Agent);
                    let stays = seen.map(|(_, stays)| stays).unwrap_or_default();
                    let mut all = rec.left_out.clone();
                    all.extend(stays.into_iter().map(|left| left.path));
                    all.sort();
                    all.dedup();
                    left_out = all;
                }
                Err(marked) => {
                    sent.marked = marked;
                    match whose.guest() {
                        None => self.note(host, at, |here| here.tries += 1)?,
                        Some(_) => self.note_copy(host, at, whose, |copy| copy.tries += 1)?,
                    }
                    return Ok(sent);
                }
            }
        } else {
            let done = self.commit_in(at, &rec, message, whose)?;
            left_out = done.left_out.iter().map(|left| left.path.clone()).collect();
            sent.left_out = done.left_out.into_iter().map(|left| (left.path, left.why)).collect();
            let head = lane::look(&at.project, &rec.copy())?.head;
            // The agent may have committed by itself.
            if head != began {
                sent.files =
                    lane::numbers(&at.project, began, &head).map_or(done.files as u32, |numbers| numbers.files);
                sent.commit = Some(head);
            }
        }
        let head = lane::look(&at.project, &rec.copy())?.head;
        self.note_copy(host, at, whose, |copy| {
            copy.turn = false;
            copy.seen = Some(head);
            copy.left_out = left_out;
        })?;
        Ok(sent)
    }

    fn commit_in(&self, at: &At, rec: &CopyRec, message: &str, whose: Whose) -> Result<Committed> {
        let author = self.author(&at.workspace, whose);
        let message = match message.trim() {
            "" => format!("Changes in {}", at.name),
            message => message.to_string(),
        };
        commit_all(&at.project, &rec.copy(), &self.data_dir, &message, &author)
    }

    // ------------------------------------------------------------------------ clicks

    /// `…/copy`: the user's own copy of the branch.
    pub(crate) fn click_copy(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At) -> Result<Value> {
        let _held = self.claim(at, Whose::Own)?;
        at.mover.settled(PASS);
        let (rec, _) = self.copy_at(&**host, at, Whose::Own)?;
        self.look_again();
        Ok(json!({
            "worktree": rec.path.display().to_string(),
            "branch": rec.branch,
            "notice": null,
        }))
    }

    /// The copy for one click. Refused while somebody else works in it.
    pub(crate) fn claim(&self, at: &At, whose: Whose) -> Result<InUse> {
        let taken = self
            .movers
            .uses
            .take(at.key(whose), Use::Click, Some(at.mover.clone()), FREE);
        taken.ok_or_else(|| match self.movers.uses.of(&at.key(whose)) {
            Some(Use::Turn) if whose.guest().is_some() => {
                anyhow!("The agent of a member works in this copy now. Stop it, or wait until it is done.")
            }
            Some(Use::Turn) => anyhow!("Your agent works in this copy now. Stop it, or wait until it is done."),
            _ => anyhow!("Argus works in this copy now. Try it again in a moment."),
        })
    }

    /// `…/remove_copy`: the folder goes when nothing in it would be lost.
    pub(crate) fn click_remove(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At, whose: Whose) -> Result<()> {
        // What it has hangs on the branch before it goes.
        at.mover.settled(PASS);
        let _held = self.claim(at, whose)?;
        let stand = self.stand(at)?;
        let Some(rec) = stand.here.copy(whose) else {
            bail!("There is no copy of this branch.");
        };
        if rec.settle.is_some() {
            bail!("A conflict is being fixed in this copy. Finish or stop that first.");
        }
        // Also when somebody threw the folder away: its branch and git's note of it go as well.
        lane::remove_copy(&at.project, &rec.copy(), stand.line.as_deref())?;
        host.folder_gone(&rec.path);
        self.note(&**host, at, |here| here.set_copy(whose, None))?;
        let mut st = self.state();
        if let Some(space) = st.spaces.get_mut(&at.workspace) {
            let key = (at.rid.clone(), at.lid.clone(), whose);
            space.lanes.seen.remove(&key);
            self.tell_places(space, None, std::slice::from_ref(&at.rid));
        }
        Ok(())
    }

    /// `…/send`: commit what is in the copy and offer it to the branch.
    pub(crate) fn click_send(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        at: &At,
        whose: Whose,
        message: &str,
    ) -> Result<Value> {
        self.is_open(at)?;
        let held = self.claim(at, whose)?;
        let stand = self.stand(at)?;
        let Some(rec) = stand.here.copy(whose).cloned() else {
            bail!("You have no copy of this branch.");
        };
        if rec.settle.is_some() {
            bail!("A conflict is being fixed in this copy. Finish or stop that first.");
        }
        let message = match (message.trim(), whose) {
            ("", Whose::Own) => format!("Changes of {} in {}", self.author(&at.workspace, whose).name, at.name),
            ("", _) => String::new(),
            (typed, _) => typed.to_string(),
        };
        // What an agent wrote is looked at more closely, also when the user sends it.
        let done = self.commit_in(at, &rec, &message, whose)?;
        let left_out: Vec<String> = done.left_out.iter().map(|left| left.path.clone()).collect();
        self.note_copy(&**host, at, whose, |copy| {
            copy.turn = false;
            copy.left_out = left_out;
        })?;
        drop(held);
        self.look_again();
        at.mover.settled(PASS);
        let left_out = done.left_out.iter();
        let left_out: Vec<Value> = left_out
            .map(|left| json!({"path": left.path, "why": left.why}))
            .collect();
        Ok(json!({"commit": done.commit, "files": done.files, "left_out": left_out}))
    }

    /// `…/undo`: the files of an agent's copy that nobody sent go.
    pub(crate) fn click_undo(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At, whose: Whose) -> Result<()> {
        let _held = self.claim(at, whose)?;
        let stand = self.stand(at)?;
        let Some(rec) = stand.here.copy(whose).cloned() else {
            bail!("The agent has no copy of this branch.");
        };
        let stay = match &rec.settle {
            Some(settling) => {
                lane::settle_stop(&at.project, &rec.copy(), settling)?;
                Vec::new()
            }
            None => {
                let back = match rec.turn {
                    true => self.back_to_given(at, &rec)?,
                    false => None,
                };
                let stay = lane::undo(&at.project, &rec.copy(), back.is_some())?;
                if let Some(step) = back {
                    lane::settle_stop(&at.project, &rec.copy(), &step)?;
                }
                stay
            }
        };
        self.note_copy(&**host, at, whose, |copy| {
            copy.settle = None;
            copy.turn = false;
            copy.left_out = stay;
        })?;
        self.look_again();
        Ok(())
    }

    /// What the agent committed by itself in a turn that did not end well goes as well: only
    /// what the others were given stays in the copy. The step back to that, when there is one.
    /// The undo before it keeps what goes.
    fn back_to_given(&self, at: &At, rec: &CopyRec) -> Result<Option<Settling>> {
        let root = &at.project.root;
        let heads = lane::heads_of(root, std::slice::from_ref(&rec.branch))?;
        let Some(head) = heads.get(&rec.branch) else {
            bail!("The branch of this copy is gone.");
        };
        let (line, offered) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, &at.workspace)?;
            let me = space.me.hex();
            let now = space.lanes.now.get(&(at.rid.clone(), at.lid.clone()));
            let row = now.map(|now| now.row.clone()).unwrap_or_default();
            let mine = row.open.into_iter().filter(|(member, _)| member == rule::short(&me));
            (row.line, mine.map(|(_, commit)| commit).collect::<Vec<String>>())
        };
        let mut back = match &line {
            Some(line) => lane::meets(root, line, head)?,
            None => None,
        };
        for commit in offered {
            let newer = match &back {
                Some(back) => lane::contains(root, &commit, back)?,
                None => true,
            };
            if newer && lane::contains(root, head, &commit)? {
                back = Some(commit);
            }
        }
        let Some(back) = back.filter(|back| back != head) else {
            return Ok(None);
        };
        // The step that ends a settling does this: back to a commit, and an error when a
        // change that nobody committed would be lost.
        Ok(Some(Settling {
            offered: head.clone(),
            line: back.clone(),
            merged: head.clone(),
            back,
            files: Vec::new(),
            choose: Vec::new(),
        }))
    }

    pub(crate) fn is_open(&self, at: &At) -> Result<()> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &at.workspace)?;
        match space.lanes.all.get(&at.lid).is_some_and(|lane| lane.told.open) {
            true => Ok(()),
            false => bail!(CLOSED),
        }
    }

    // ------------------------------------------------------------------------ the looker

    /// The copies are looked at in the next round, and not when their time has come.
    pub(crate) fn look_again(&self) {
        let mut known = self.known();
        known.lanes.next_look = None;
        known.lanes.looked.clear();
        known.lanes.asked += 1;
    }

    /// Whether it is time to look into this copy again. No lock is held.
    fn is_copy_due(&self, host: &dyn Host, now: Instant, key: &Key, rec: &CopyRec) -> bool {
        let me = self.me();
        let (looked, read) = {
            let known = self.known();
            let looked = known.lanes.looked.get(key).copied();
            (looked, known.lanes.changes.are_read(&me, key))
        };
        looked.is_none_or(|looked| {
            let followed = || read || self.movers.uses.of(key).is_some() || host.works_in(&rec.path).is_some();
            looked.is_due(now, self.pace.check, false) || looked.is_due(now, self.pace.check, true) && followed()
        })
    }

    /// Every round of the looker: git may be asked, nothing is changed. What it finds is told
    /// to the others and stands in the answers of the local API.
    pub(crate) fn look_at_lanes(self: &Arc<Self>, host: &Arc<dyn Host>) {
        let began = Instant::now();
        let asked = {
            let mut known = self.known();
            if known.lanes.next_look.is_some_and(|at| began < at) {
                return;
            }
            // A click that comes from now on is seen in the round after this one.
            known.lanes.next_look = Some(began + self.pace.check);
            known.lanes.asked
        };
        let mut copies: Vec<(Key, String, CopyRec)> = Vec::new();
        {
            let st = self.state();
            for space in st.spaces.values().filter(|space| space.takes_part()) {
                for (rid, project) in space.connected() {
                    let lanes = space
                        .lanes
                        .all
                        .values()
                        .filter(|lane| Space::is_alive(&lane.told, host.now()));
                    for lane in lanes {
                        copies.extend(copies_of(space.id(), &rid, &project, lane));
                    }
                }
            }
        }
        let here: HashSet<Key> = copies.iter().map(|(key, _, _)| key.clone()).collect();
        self.known().lanes.looked.retain(|key, _| here.contains(key));
        let mut changed: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (key, project, rec) in copies {
            if !self.is_copy_due(&**host, began, &key, &rec) {
                continue;
            }
            let project = self.project_here(&**host, &project);
            let found = self.look_into(&**host, project, &key, &rec);
            if self.stop.load(SeqCst) {
                // The records are closed by now.
                return;
            }
            let mut st = self.state();
            let Some(space) = st.spaces.get_mut(&key.workspace) else {
                continue;
            };
            let at = (key.rid.clone(), key.lid.clone(), key.whose);
            let is_lost = found.as_ref().is_some_and(|(_, head)| head.is_none());
            // A click can take it away in this moment. The next round sees what became of it.
            let now = space
                .repo_here(&key.rid, &key.lid)
                .and_then(|here| here.copy(key.whose));
            let is_there = now.is_some_and(|now| now.path == rec.path);
            if is_lost && (!is_there || self.movers.uses.of(&key).is_some()) {
                continue;
            }
            let head = found.as_ref().and_then(|(_, head)| head.clone());
            let known = space
                .lanes
                .now
                .get(&(key.rid.clone(), key.lid.clone()))
                .and_then(|now| now.copies.get(&key.whose));
            // Somebody committed in the folder by hand, or the folder went.
            let moved = !is_lost && head.as_ref() != known.map(|known| &known.head);
            if moved {
                self.poke(&key.workspace, &key.rid);
            }
            let seen = found.map(|(seen, _)| seen);
            let old = match seen.clone() {
                Some(seen) => space.lanes.seen.insert(at, seen),
                None => space.lanes.seen.remove(&at),
            };
            let is_new = old != seen;
            let mut known = self.known();
            // What this look saw can be older than a click that came meanwhile.
            if known.lanes.asked == asked {
                let before = known.lanes.looked.get(&key).map(|looked| looked.changed);
                let looked = Looked {
                    at: began,
                    changed: before.filter(|_| !is_new && !moved).unwrap_or(began),
                    working: seen.is_some_and(|seen| seen.working),
                };
                known.lanes.looked.insert(key.clone(), looked);
            }
            drop(known);
            if is_new {
                changed.entry(key.workspace).or_default().push(key.rid);
            }
        }
        for (workspace, rids) in changed {
            if let Some(space) = self.state().spaces.get_mut(&workspace) {
                self.tell_places(space, None, &rids);
            }
        }
        if self.stop.load(SeqCst) {
            return;
        }
        self.look_at_remotes(host);
        let wait = (began.elapsed() * SHARE).min(RARELY);
        let mut known = self.known();
        if let Some(next) = known.lanes.next_look.as_mut() {
            *next = (*next).max(began + wait);
        }
    }

    /// The copy as it is now, and where its branch is, which nobody knows of one that is
    /// [`CopySeen::lost`]. `None`: its folder is gone.
    fn look_into(
        &self,
        host: &dyn Host,
        project: Result<ProjectInfo>,
        key: &Key,
        rec: &CopyRec,
    ) -> Option<(CopySeen, Option<String>)> {
        if !rec.path.is_dir() {
            return None;
        }
        let copy = rec.copy();
        let turn = self.movers.uses.of(key) == Some(Use::Turn);
        let working = turn || host.works_in(&rec.path).is_some();
        let seen = match project {
            Ok(project) => lane::look_sorted(&project, &copy, of(key.whose)),
            Err(_) => Err(anyhow!(
                "the repository of this copy cannot be found on this computer now. Your files are still in {}",
                rec.path.display()
            )),
        };
        let (seen, stays) = match seen {
            Ok(seen) => seen,
            Err(error) => {
                let lost = CopySeen {
                    working,
                    lost: Some(sentence(our_words(&format!("{error:#}")))),
                    ..CopySeen::default()
                };
                return Some((lost, None));
            }
        };
        let marked = rec.settle.as_ref().map(|settling| lane::settle_left(&copy, settling));
        let found = CopySeen {
            dirty: seen.dirty,
            paths: seen.paths,
            stays,
            other_branch: seen.other_branch,
            marked: marked.and_then(Result::ok).unwrap_or_default(),
            working,
            lost: None,
        };
        Some((found, Some(seen.head)))
    }
}

fn copies_of(workspace: &str, rid: &str, project: &str, lane: &LaneRec) -> Vec<(Key, String, CopyRec)> {
    let here = lane.here.repos.get(rid).into_iter().flat_map(RepoHere::copies);
    let one = |(whose, rec): (Whose, &CopyRec)| {
        let key = Key {
            workspace: workspace.to_string(),
            lid: lane.told.lid.clone(),
            rid: rid.to_string(),
            whose,
        };
        (key, project.to_string(), rec.clone())
    };
    here.map(one).collect()
}

/// The folder of a copy of this branch, for what somebody asks to see.
pub(crate) fn folder_of(space: &Space, rid: &str, lid: &str, whose: Whose) -> Option<(PathBuf, String)> {
    let rec = space.repo_here(rid, lid)?.copy(whose)?;
    Some((rec.path.clone(), rec.branch.clone()))
}

/// Why a turn cannot begin, from the error of a step.
fn no_work(error: anyhow::Error) -> NoWork {
    match error.chain().any(|why| why.to_string() == quiet::BUSY) {
        true => NoWork::Busy,
        false => NoWork::Failed(sentence(&format!("{error:#}"))),
    }
}

/// For a step that has no answer of its own.
pub(crate) fn note_failed(outcome: Result<()>) {
    if outcome.is_err() {
        complain("a branch of a workspace could not be stored");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_that_finds_the_repository_busy_begins_a_moment_later() {
        let busy = || Err::<(), _>(anyhow!(quiet::BUSY));
        assert_eq!(no_work(busy().unwrap_err()), NoWork::Busy);
        let inside = anyhow::Context::context(busy(), "git could not make a copy of the branch");
        assert_eq!(no_work(inside.unwrap_err()), NoWork::Busy);
        assert_eq!(
            no_work(anyhow!("it is gone")),
            NoWork::Failed("It is gone.".to_string())
        );
    }

    #[test]
    fn a_copy_in_which_nothing_goes_on_is_looked_at_less_often() {
        let check = Duration::from_secs(5);
        let start = Instant::now();
        let after = |seconds: u64| start + Duration::from_secs(seconds);
        let looked = |at: u64, changed: u64, working: bool| Looked {
            at: after(at),
            changed: after(changed),
            working,
        };
        // It changed a moment ago: every five seconds.
        let lately = looked(100, 0, false);
        assert!(!lately.is_due(after(104), check, false) && lately.is_due(after(105), check, false));
        // Two minutes later every twenty, but not while somebody is there or reads the changes.
        let quiet = looked(200, 0, false);
        assert!(!quiet.is_due(after(219), check, false) && quiet.is_due(after(220), check, false));
        assert!(!quiet.is_due(after(204), check, true) && quiet.is_due(after(205), check, true));
        // That an agent is done is seen as soon as before.
        assert!(looked(200, 0, true).is_due(after(205), check, false));
    }
}
