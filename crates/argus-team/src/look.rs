//! The looker: one thread that asks git and the daemon what the answers of the local API and
//! the messages to the others hold, so that neither ever waits for a program. It changes
//! nothing in a repository.

use crate::handles::AGENT;
use crate::host::{Host, Local, CHANGED_FILES};
use crate::lanes::{is_lane_id, lane_id, LanesSeen};
use crate::proto::{Msg, WireCopy, WireGuest};
use crate::repo;
use crate::repos::is_repo_id;
use crate::team::{clean_local, fitting, Inner, Place, Space};
use crate::text::clean_path;
use crate::Fingerprint;
use argus_projects::ProjectInfo;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a project without a commit is not looked at again for its first one.
const NO_ROOT_AGAIN: Duration = Duration::from_secs(60);
/// How much of a round goes to the first commits of the projects. The one that is looked at then
/// is looked at to its end.
const ROOTS_FOR: Duration = Duration::from_secs(1);
/// A round over the worktrees of a workspace may take this part of the time at most: with
/// many of them it comes less often.
const SHARE: u32 = 5;
/// But never less often than this.
const RARELY: Duration = Duration::from_secs(60);
/// So many rounds after the last change nothing goes on in the worktrees of a workspace any
/// more: two minutes. They are looked at every 30 seconds then, and not every five.
const LATELY: u32 = 24;
const SELDOM: u32 = 6;
/// How often what the others know already is told once more, see [`crate::proto`].
const PLACES_AGAIN: Duration = Duration::from_secs(60);
/// Copies of branches one member can have in one repository.
const COPIES_MAX: usize = 64;

/// The repositories of a workspace that are connected here, each with its project.
type Connected = Vec<(String, String)>;

/// What the looker found last. Held only to copy something in or out, never while a program
/// runs. Whoever needs it together with the state takes the state first.
#[derive(Default)]
pub(crate) struct Known {
    pub projects: Vec<ProjectInfo>,
    /// The first commits of each project here, looked for once.
    roots: BTreeMap<String, (Vec<String>, Instant)>,
    /// The state of the main folder of each connected project.
    pub folders: BTreeMap<String, FolderSeen>,
    /// The name to offer this computer's user.
    pub person: Option<String>,
    /// When the daemon was asked who works in the folders of the workspaces.
    asked_who_works: Option<Instant>,
    pub lanes: LanesSeen,
}

/// How the main folder of a project stands, for the agent that answers from it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderSeen {
    /// Empty on no branch.
    pub branch: String,
    /// `origin/main`, or the local default branch without a remote.
    pub against: Option<String>,
    /// Commits of `against` that the folder does not have.
    pub behind: u32,
    /// Changed files, new ones counted.
    pub dirty: u32,
}

impl Known {
    pub(crate) fn project(&self, id: &str) -> Option<&ProjectInfo> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// The projects here whose history began with the commit `root`.
    pub(crate) fn with_root(&self, root: &str) -> Vec<&ProjectInfo> {
        let has = |project: &&ProjectInfo| {
            let roots = self.roots.get(&project.id);
            roots.is_some_and(|(roots, _)| roots.iter().any(|one| one == root))
        };
        self.projects.iter().filter(has).collect()
    }

    /// Whether the first commits of some project here were not looked for yet: until then nobody
    /// can say that a repository is not on this computer.
    pub(crate) fn looks_for_roots(&self) -> bool {
        let is_open = |project: &ProjectInfo| project.git && !self.roots.contains_key(&project.id);
        self.projects.iter().any(is_open)
    }
}

/// How long after a look at the worktrees the next one comes. Each starts some gits for every
/// worktree: never sooner than it is `worth`, and less often where nothing changed for a while
/// (`quiet`) and nobody `works`.
fn pace(check: Duration, worth: Duration, quiet: Duration, works: bool) -> Duration {
    let least = match works || quiet < check * LATELY {
        true => check,
        false => check * SELDOM,
    };
    worth.max(least)
}

impl Space {
    /// Whether this computer's own state has to be looked at again, when somebody `works` in one
    /// of the worktrees or nobody does.
    fn is_due(&self, check: Duration, works: bool) -> bool {
        let every = pace(check, self.check_every, self.own_changed.elapsed(), works);
        !self.rec.removed && self.own_checked.is_none_or(|at| at.elapsed() >= every)
    }

    /// The branch of this workspace that a worktree on `branch` is a copy of. Argus names
    /// the branch in its copies after it: `argus/login`, and `argus/login-agent` in the one
    /// of the agent.
    fn lane_of_copy(&self, branch: &str) -> Option<String> {
        let name = branch.strip_prefix("argus/")?;
        let known = |name: &str| Some(lane_id(self.id(), name)).filter(|lid| self.lanes.all.contains_key(lid));
        known(name).or_else(|| known(name.strip_suffix(AGENT)?))
    }

    /// Whether the others may look at the open changes here: the switch is on, and who set it
    /// still takes part.
    fn shows_open(&self) -> bool {
        self.rec.show_open && self.takes_part()
    }

    /// Whether they may look into the folder `name` now: it was told as one of those, and
    /// nothing of that changed since.
    pub(crate) fn shows(&self, rid: &str, name: &str) -> bool {
        let is_open = |local: &Local| local.worktrees.iter().any(|tree| tree.open && tree.name == name);
        self.shows_open() && self.own_in(rid).is_some_and(is_open)
    }

    /// What this computer tells of the repository `rid`, which is not the first one.
    fn places_msg(&self, rid: &str) -> Msg {
        let local = self.own_more.get(rid).cloned().unwrap_or_default();
        let (copies, guests) = self.copies_told(rid);
        fitting(CHANGED_FILES, |names| {
            let mut worktrees = local.worktrees.clone();
            for tree in &mut worktrees {
                tree.changed_files.truncate(names);
            }
            let mut copies = copies.clone();
            let mut guests = guests.clone();
            for copy in copies.iter_mut().chain(guests.iter_mut().map(|guest| &mut guest.copy)) {
                copy.paths.truncate(names);
            }
            Msg::Places {
                w: self.id().to_string(),
                rid: rid.to_string(),
                worktrees,
                running: local.running.clone(),
                copies,
                guests,
            }
        })
    }
}

impl Inner {
    pub(crate) fn look(self: &Arc<Inner>, host: &Arc<dyn Host>) {
        let person = host.person();
        self.known().person = person;
        while !self.stop.load(SeqCst) {
            self.look_once(host);
            if !self.pause(self.pace.tick) {
                return;
            }
        }
    }

    /// One round: the worktrees that are due, projects whose first commit is not known yet, and
    /// the branches.
    fn look_once(self: &Arc<Inner>, host: &Arc<dyn Host>) {
        let check = self.pace.check;
        let ask = {
            let mut known = self.known();
            let ask = known.asked_who_works.is_none_or(|at| at.elapsed() >= check);
            if ask {
                known.asked_who_works = Some(Instant::now());
            }
            ask
        };
        // Each with whether its time has come, or has only if somebody works there.
        let mut due: Vec<(String, Connected, bool)> = {
            let st = self.state();
            let spaces = st.spaces.values().filter(|space| space.is_due(check, ask));
            spaces
                .map(|space| (space.id().to_string(), space.connected(), space.is_due(check, false)))
                .collect()
        };
        due.retain(|(_, connected, due)| *due || self.is_worked_in(&**host, connected));
        if !due.is_empty() {
            // Outside the lock: the daemon may ask git.
            let projects = host.projects();
            self.known().projects = projects.clone();
            for (workspace, connected, _) in due {
                self.look_at_places(&**host, &projects, &workspace, &connected);
            }
        }
        self.look_for_roots();
        self.look_at_lanes(host);
    }

    /// Whether an agent works in a folder of these projects now. The daemon knows it without a
    /// git. No lock is held.
    fn is_worked_in(&self, host: &dyn Host, connected: &[(String, String)]) -> bool {
        let folders: Vec<PathBuf> = {
            let known = self.known();
            let projects = connected.iter().filter_map(|(_, project)| known.project(project));
            projects.flat_map(|project| project.worktrees.clone()).collect()
        };
        folders.iter().any(|folder| host.works_in(folder).is_some())
    }

    fn look_at_places(
        &self,
        host: &dyn Host,
        projects: &[ProjectInfo],
        workspace: &str,
        connected: &[(String, String)],
    ) {
        let started = Instant::now();
        let mut found: BTreeMap<String, Local> = BTreeMap::new();
        for (rid, project_id) in connected {
            if self.stop.load(SeqCst) {
                return;
            }
            if let Some(project) = projects.iter().find(|project| project.id == *project_id) {
                let mine = self.without_guests(project);
                found.insert(rid.clone(), clean_local(&host.presence(&mine)));
                let folder = repo::folder_seen(project);
                self.known().folders.insert(project_id.clone(), folder);
            }
        }
        if self.stop.load(SeqCst) {
            // The records are closed by now.
            return;
        }
        let every = (started.elapsed() * SHARE).clamp(self.pace.check, RARELY.max(self.pace.check));
        let mut st = self.state();
        let Some(space) = st.spaces.get_mut(workspace) else {
            return;
        };
        // A click can have connected another project meanwhile: that one is looked at next.
        let now = space.connected();
        found.retain(|rid, _| connected.iter().find(|(one, _)| one == rid) == now.iter().find(|(one, _)| one == rid));
        for tree in found.values_mut().flat_map(|local| &mut local.worktrees) {
            tree.lane = space.lane_of_copy(&tree.branch);
            // Into a copy everybody who takes part can look. Another folder is its owner's.
            tree.open = space.shows_open() && tree.lane.is_none();
        }
        let first = found.remove(space.first_repo()).unwrap_or_default();
        let mut changed: Vec<String> = Vec::new();
        for (rid, _) in &now {
            if space.own_more.get(rid) != found.get(rid) {
                changed.push(rid.clone());
            }
        }
        let first_changed = space.own != first;
        (space.own, space.own_more) = (first, found);
        space.check_every = every;
        if first_changed || !changed.is_empty() {
            space.own_changed = started;
        }
        space.own_checked = (now == connected).then(Instant::now);
        if (first_changed || !changed.is_empty()) && space.note_overlaps() {
            self.keep(host, space);
        }
        // The first repository is told in the message an earlier Argus knows.
        if first_changed {
            space.own_sent = Some(Instant::now());
            self.broadcast(space, &Inner::presence_msg(space));
        }
        self.tell_places(space, None, &changed);
    }

    /// The first commits of the projects that were not looked at yet. A long history takes
    /// seconds, and a computer can have many projects: at least one in a round, and the next ones
    /// while there is time.
    fn look_for_roots(&self) {
        let began = Instant::now();
        while !self.stop.load(SeqCst) {
            let next = {
                let known = self.known();
                let open = |project: &&ProjectInfo| match known.roots.get(&project.id) {
                    None => project.git,
                    Some((roots, at)) => roots.is_empty() && at.elapsed() >= NO_ROOT_AGAIN,
                };
                known.projects.iter().find(open).map(|p| (p.id.clone(), p.root.clone()))
            };
            let Some((id, folder)) = next else {
                return;
            };
            let roots = repo::root_commits(&folder);
            self.known().roots.insert(id, (roots, Instant::now()));
            if began.elapsed() >= ROOTS_FOR {
                return;
            }
        }
    }

    /// Tell the members that know the word what is true in the further repositories: all of
    /// them to `only`, else what `changed` or was not told for long.
    pub(crate) fn tell_places(&self, space: &mut Space, only: Option<Fingerprint>, changed: &[String]) {
        if !space.takes_part() {
            return;
        }
        let rids: Vec<String> = space.connected().into_iter().map(|(rid, _)| rid).collect();
        let late = space.places_sent.is_none_or(|at| at.elapsed() >= PLACES_AGAIN);
        if only.is_none() && late {
            space.places_sent = Some(Instant::now());
            // What is told once can be lost: a computer that hears of a new role a moment later
            // than its member drops what that member says until then.
            for member in self.knowing(space) {
                self.greet_repos(space, member);
                self.greet_agents(space, member);
            }
        }
        // The first repository is among them for the copies there. A list that is empty by now
        // is told too: else the others show for ever what was in it.
        for rid in &rids {
            if only.is_some() || late || changed.contains(rid) {
                let msg = space.places_msg(rid);
                match only {
                    Some(member) => drop(self.link.send(&member, &msg)),
                    None => self.broadcast_known(space, &msg),
                }
            }
        }
    }

    /// What a member says is true on its computer in the repository `rid`.
    pub(crate) fn on_places(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, rid: String, told: Place) {
        let Place { local, copies, guests } = told;
        if !is_repo_id(&rid) || !space.repos.all.contains_key(&rid) {
            return;
        }
        let copy = |mut copy: WireCopy| {
            let state = matches!(copy.state.as_str(), "same" | "changed" | "working");
            copy.paths = copy
                .paths
                .iter()
                .filter_map(|path| clean_path(path))
                .take(CHANGED_FILES)
                .collect();
            copy.files = copy.files.clamp(copy.paths.len() as u32, 1_000_000);
            (state && is_lane_id(&copy.lid)).then_some(copy)
        };
        let place = Place {
            local: match rid == space.first_repo() {
                true => Local::default(),
                false => clean_local(&local),
            },
            guests: guests
                .into_iter()
                .filter(|guest| Fingerprint::parse(&guest.member).is_some_and(|id| id != from && space.has_a_part(&id)))
                .filter_map(|guest| {
                    Some(WireGuest {
                        copy: copy(guest.copy)?,
                        ..guest
                    })
                })
                .take(COPIES_MAX)
                .collect(),
            copies: copies.into_iter().filter_map(copy).take(COPIES_MAX).collect(),
        };
        if let Some(live) = space.live.get_mut(&from) {
            live.places.insert(rid, place);
        }
        if space.note_overlaps() {
            self.keep(host, space);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktrees_in_which_nothing_goes_on_are_looked_at_less_often() {
        let seconds = Duration::from_secs;
        let every = |worth, quiet, works| pace(seconds(5), seconds(worth), seconds(quiet), works).as_secs();
        assert_eq!(
            (every(1, 0, false), every(1, 119, false)),
            (5, 5),
            "it changed a moment ago"
        );
        assert_eq!(
            (every(1, 120, false), every(1, 120, true)),
            (30, 5),
            "but not while somebody works"
        );
        assert_eq!(
            (every(12, 0, true), every(60, 120, false)),
            (12, 60),
            "a long look comes seldom"
        );
    }

    #[test]
    fn it_looks_for_a_repository_until_every_project_here_was_looked_at() {
        let project = |id: &str, git: bool| ProjectInfo {
            id: id.to_string(),
            name: id.to_string(),
            root: PathBuf::from("/src").join(id),
            git,
            default_branch: None,
            worktrees: Vec::new(),
        };
        let mut known = Known {
            projects: vec![project("p1", true), project("p2", true), project("p3", false)],
            ..Known::default()
        };
        assert!(known.looks_for_roots());
        known
            .roots
            .insert("p1".to_string(), (vec!["a".repeat(40)], Instant::now()));
        assert!(known.looks_for_roots());
        // One without a commit was looked at too, and a folder without git has none to look for.
        known.roots.insert("p2".to_string(), (Vec::new(), Instant::now()));
        assert!(!known.looks_for_roots());
    }
}
