//! The repositories of a workspace: the list every member has a copy of, and which project of
//! this computer stands for each of them.
//!
//! The list has no owner. Every computer tells all of it when it meets another one and when
//! something changed, and of two entries for one repository the newer one holds, so an entry
//! travels over whoever is there. A repository that was taken out stays in the list as gone:
//! else a computer that was away would bring it back.
//!
//! The first repository is the one an earlier Argus knows: its first commit and its project
//! are in the workspace's own record. It has an entry here like the others, so that it can
//! have a name; as long as nobody gave it one that entry is not sent.

use crate::host::Host;
use crate::proto::{Msg, WireRepo};
use crate::records::{repo_record, Refs, RemoteRec, RepoRec, Rows, WorkspaceRec};
use crate::team::{complain, Inner, Space, State};
use crate::text::{clean_line, NAME_CHARS};
use crate::{repo, Fingerprint};
use anyhow::{anyhow, bail, Result};
use argus_projects::bundle::is_commit_id;
use argus_projects::{Call, ProjectInfo};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a repository can be called beside its name.
pub const KINDS: [&str; 5] = ["frontend", "backend", "service", "deployment", "library"];
/// Repositories of one workspace.
pub const REPOS_MAX: usize = 40;
/// Entries that are kept, those that are gone among them.
const ENTRIES_MAX: usize = 120;
/// The longest name of a repository.
const REPO_CHARS: usize = 60;

/// The repositories of one workspace on this computer.
#[derive(Default)]
pub(crate) struct Repos {
    /// The id of the first one.
    first: String,
    /// By id. The first one is always there.
    pub all: BTreeMap<String, RepoRec>,
}

/// The id of the repository whose first commit is `root`, the same on every computer.
pub(crate) fn repo_id(workspace: &str, root: &str) -> String {
    let hash = blake3::hash(format!("{workspace}:{root}").as_bytes());
    format!("r_{}", &hash.to_hex()[..16])
}

pub(crate) fn is_repo_id(text: &str) -> bool {
    let hex = text.strip_prefix("r_").unwrap_or_default();
    hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `typed` as the name of a repository: one word that can stand in a text, a list and the
/// line `Work on: #branch in name` without a doubt where it ends.
pub(crate) fn plain_name(typed: &str) -> Option<String> {
    let mut name = String::new();
    for c in clean_line(typed, NAME_CHARS).chars() {
        match c {
            c if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') => name.push(c),
            c if c.is_whitespace() || c == '/' => name.push('-'),
            _ => {}
        }
    }
    let name: String = name.trim_matches(['.', '-', '_']).chars().take(REPO_CHARS).collect();
    let name = name.trim_end_matches(['.', '-', '_']);
    (!name.is_empty()).then(|| name.to_string())
}

impl Repos {
    /// The stored list of the workspace `rec`, with the first repository in it.
    pub(crate) fn of(rec: &WorkspaceRec, stored: Vec<RepoRec>) -> Repos {
        let first = repo_id(&rec.id, &rec.root);
        let mut all: BTreeMap<String, RepoRec> = stored.into_iter().map(|repo| (repo.told.rid.clone(), repo)).collect();
        let entry = all.entry(first.clone()).or_default();
        if entry.told.rid.is_empty() {
            entry.told = WireRepo {
                rid: first.clone(),
                root: rec.root.clone(),
                added_by: rec.admin.clone(),
                at: rec.created_at,
                ..WireRepo::default()
            };
        }
        entry.told.gone = false;
        entry.project_id = None;
        Repos { first, all }
    }
}

/// Which of two entries for one repository holds: the later one. The rest of the order only
/// makes sure that every computer picks the same.
fn is_newer(new: &WireRepo, old: &WireRepo) -> bool {
    let key = |repo: &WireRepo| {
        let (by, name, kind) = (repo.by.clone(), repo.name.clone(), repo.kind.clone());
        (repo.ver, by, repo.at, repo.gone, name, kind)
    };
    key(new) > key(old)
}

impl Space {
    pub(crate) fn first_repo(&self) -> &str {
        &self.repos.first
    }

    /// Take an entry of another computer into the list. The id of its repository when it is
    /// newer than what is here.
    fn take_repo(&mut self, entry: WireRepo, now: i64) -> Option<String> {
        let told = clean_repo(self, entry, now)?;
        let rid = told.rid.clone();
        let full = self.repos.all.len() >= ENTRIES_MAX;
        match self.repos.all.get_mut(&rid) {
            Some(old) if !is_newer(&told, &old.told) => return None,
            Some(old) => old.told = told,
            None if full => return None,
            None => {
                let repo = RepoRec {
                    told,
                    ..RepoRec::default()
                };
                self.repos.all.insert(rid.clone(), repo);
            }
        }
        Some(rid)
    }

    /// The project here that stands for the repository `rid`, `None` when it is not connected.
    pub(crate) fn project_of(&self, rid: &str) -> Option<&str> {
        let project = match rid == self.repos.first {
            true => Some(self.rec.project_id.as_str()),
            false => {
                let repo = self.repos.all.get(rid).filter(|repo| !repo.told.gone)?;
                repo.project_id.as_deref()
            }
        };
        project.filter(|id| !id.is_empty())
    }

    /// The project of the first repository, for what an earlier Argus knows too: sharing a
    /// branch, fetching and opening one.
    pub(crate) fn first_project(&self) -> Result<String> {
        match self.rec.project_id.as_str() {
            "" => bail!(
                "The repository {} is not connected on this computer.",
                self.repo_name(&self.repos.first)
            ),
            id => Ok(id.to_string()),
        }
    }

    /// The repository of this workspace that `project_id` stands for. A project without an id is
    /// none: two workspaces without a project have nothing in common.
    pub(crate) fn repo_of(&self, project_id: &str) -> Option<&str> {
        if project_id.is_empty() {
            return None;
        }
        if self.rec.project_id == project_id {
            return Some(&self.repos.first);
        }
        let mut repos = self.repos.all.values().filter(|repo| !repo.told.gone);
        let found = repos.find(|repo| repo.project_id.as_deref() == Some(project_id))?;
        Some(&found.told.rid)
    }

    /// The repositories that are connected here with their projects, the first one first.
    pub(crate) fn connected(&self) -> Vec<(String, String)> {
        let more = self.repos.all.keys().filter(|rid| **rid != self.repos.first);
        let all = std::iter::once(&self.repos.first).chain(more);
        all.filter_map(|rid| Some((rid.clone(), self.project_of(rid)?.to_string())))
            .collect()
    }

    /// The repositories that are in the workspace: the first one, then in the order they came.
    pub(crate) fn repos_now(&self) -> Vec<&RepoRec> {
        let mut now: Vec<&RepoRec> = self.repos.all.values().filter(|repo| !repo.told.gone).collect();
        now.sort_by_key(|repo| (repo.told.rid != self.repos.first, repo.told.at, repo.told.rid.clone()));
        now
    }

    /// The name of every repository, one plain word each and no two alike but for capitals.
    /// Two that got the same name on two computers at one moment are told apart in the same
    /// way everywhere. The first one has the workspace's name until somebody names it.
    pub(crate) fn repo_names(&self) -> BTreeMap<String, String> {
        let mut taken: Vec<String> = Vec::new();
        let mut names = BTreeMap::new();
        let mut all: Vec<&RepoRec> = self.repos.all.values().collect();
        all.sort_by_key(|repo| {
            (
                repo.told.gone,
                repo.told.rid != self.repos.first,
                repo.told.at,
                repo.told.rid.clone(),
            )
        });
        for repo in all {
            let typed = match repo.told.name.is_empty() {
                true => &self.rec.name,
                false => &repo.told.name,
            };
            let name = free_name(&plain_name(typed).unwrap_or_else(|| "repository".to_string()), &taken);
            taken.push(name.to_lowercase());
            names.insert(repo.told.rid.clone(), name);
        }
        names
    }

    pub(crate) fn repo_name(&self, rid: &str) -> String {
        self.repo_names().remove(rid).unwrap_or_default()
    }

    /// Whether the repository `rid` was taken out of the workspace.
    pub(crate) fn is_gone(&self, rid: &str) -> bool {
        self.repos.all.get(rid).is_some_and(|repo| repo.told.gone)
    }

    /// `repo` and `what` of a fact of the kind `repo` as a sentence.
    pub(crate) fn repo_fact(&self, refs: &Refs) -> Option<String> {
        let rid = refs.repo.as_ref()?;
        let name = refs.name.clone().unwrap_or_else(|| self.repo_name(rid));
        if name.is_empty() {
            return None;
        }
        match (refs.what.as_deref()?, &refs.was) {
            ("added", _) => Some(format!("Added the repository {name}.")),
            ("renamed", Some(was)) => Some(format!("Renamed the repository {was} to {name}.")),
            ("removed", _) => Some(format!("Removed the repository {name}. Its branches are closed.")),
            _ => None,
        }
    }

    pub(crate) fn repos_msg(&self) -> Msg {
        let all = self.repos.all.values().filter(|repo| repo.told.ver > 0);
        Msg::Repos {
            w: self.id().to_string(),
            list: all.map(|repo| repo.told.clone()).collect(),
            here: match self.takes_part() {
                true => self.connected().into_iter().map(|(rid, _)| rid).collect(),
                false => Vec::new(),
            },
            agents_here: self.takes_part() && self.rec.agents_here == Some(true),
        }
    }

    /// Whether the repository is connected on the computer of `member`, as it said last. An
    /// earlier Argus has the first one: it could not join without it.
    pub(crate) fn has_repo(&self, member: &Fingerprint, rid: &str) -> bool {
        let says = self
            .live
            .get(member)
            .is_some_and(|live| live.here.iter().any(|one| one == rid));
        let earlier = self.members.get(member).is_some_and(|rec| rec.version == 1);
        says || earlier && rid == self.repos.first
    }

    /// Whether this computer's user may take the repository out: the admin and who put it in.
    fn may_remove(&self, repo: &RepoRec) -> bool {
        let me = self.me.hex();
        repo.told.rid != self.repos.first && (self.is_admin() || self.takes_part() && repo.told.added_by == me)
    }
}

/// `name`, or `name-2` and so on when it is among `taken`, which are in small letters.
fn free_name(name: &str, taken: &[String]) -> String {
    let is_free = |name: &str| !taken.contains(&name.to_lowercase());
    if is_free(name) {
        return name.to_string();
    }
    let numbered = (2..).map(|n| format!("{name}-{n}"));
    numbered.into_iter().find(|name| is_free(name)).unwrap_or_default()
}

impl State {
    /// The one place that says to which workspace a project belongs, and as which repository.
    /// What the workspace's own record says comes first: an earlier Argus knows nothing else,
    /// and may have made a workspace for a project that is a further repository of another.
    pub(crate) fn place_of(&self, project_id: &str) -> Option<(&Space, &str)> {
        if project_id.is_empty() {
            return None;
        }
        let first = self.spaces.values().find(|space| space.rec.project_id == project_id);
        let any = || self.spaces.values().find(|space| space.repo_of(project_id).is_some());
        let space = first.or_else(any)?;
        Some((space, space.repo_of(project_id)?))
    }

    /// Refused when `project_id` is in another workspace than `but`.
    pub(crate) fn is_free(&self, project_id: &str, but: &str) -> Result<()> {
        match self.place_of(project_id) {
            Some((space, _)) if space.id() != but => {
                bail!("It is in the workspace {} already.", space.rec.name)
            }
            _ => Ok(()),
        }
    }
}

/// Without a first commit nobody can tell which repository it is.
#[derive(Debug)]
struct NoCommit;

impl std::fmt::Display for NoCommit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("It has no commit yet.")
    }
}

impl std::error::Error for NoCommit {}

/// A repository that is about to be put into a workspace.
struct Found {
    project: ProjectInfo,
    root: String,
    remote: Option<RemoteRec>,
}

/// The repositories a workspace is made with, at least one.
pub(crate) struct AllFound(Vec<Found>);

impl AllFound {
    pub(crate) fn first_project(&self) -> &str {
        self.0.first().map_or("", |found| &found.project.id)
    }

    pub(crate) fn first_root(&self) -> &str {
        self.0.first().map_or("", |found| &found.root)
    }

    pub(crate) fn name_of(&self, project_id: &str) -> &str {
        let found = self.0.iter().find(|found| found.project.id == project_id);
        found.map_or("This project", |found| &found.project.name)
    }
}

impl Inner {
    /// Read the project `id` for a workspace. It asks git: no lock is held.
    fn found(host: &dyn Host, id: &str) -> Result<Found> {
        let project = Inner::project(host, id)?;
        let root = repo::root_commit(&project.root);
        Ok(Found {
            root: root.ok_or(NoCommit)?,
            remote: repo::remote_of(&project.root),
            project,
        })
    }

    /// The projects a workspace is made with, in this order. Two copies of one repository
    /// cannot be in it.
    pub(crate) fn found_all(host: &dyn Host, project_ids: &[String]) -> Result<AllFound> {
        if project_ids.is_empty() {
            bail!("Choose at least one repository.");
        }
        if project_ids.len() > REPOS_MAX {
            bail!("A workspace has at most {REPOS_MAX} repositories.");
        }
        let mut all: Vec<Found> = Vec::new();
        for id in project_ids {
            let found = Inner::found(host, id).map_err(|error| match error.is::<NoCommit>() {
                true => {
                    let project = Inner::project(host, id).map(|project| project.name);
                    let name = project.unwrap_or_else(|_| "This project".to_string());
                    anyhow!("{name} has no commit yet. Make a first commit, then create the workspace.")
                }
                false => error,
            })?;
            if let Some(same) = all.iter().find(|one| one.root == found.root) {
                bail!(
                    "{} began as a copy of {}. Both cannot be in one workspace.",
                    found.project.name,
                    same.project.name
                );
            }
            all.push(found);
        }
        Ok(AllFound(all))
    }

    /// Put `found` into a workspace that was just made, and give the records to store. Nobody
    /// is told: there is nobody yet.
    pub(crate) fn fill(&self, space: &mut Space, found: &AllFound, now: i64) -> Result<Vec<argus_core::AppRecord>> {
        let me = space.me.hex();
        let mut records = Vec::new();
        for (n, one) in found.0.iter().enumerate() {
            let rid = repo_id(space.id(), &one.root);
            let name = plain_name(&one.project.name).unwrap_or_else(|| "repository".to_string());
            let repo = RepoRec {
                told: WireRepo {
                    name: free_name(&name, &names_now(space, &rid)),
                    root: one.root.clone(),
                    ver: 1,
                    by: me.clone(),
                    added_by: me.clone(),
                    at: now,
                    rid: rid.clone(),
                    ..WireRepo::default()
                },
                project_id: (n > 0).then(|| one.project.id.clone()),
                remote: one.remote.clone(),
                remote_noted: true,
            };
            records.push(repo_record(&space.rec.life(), &repo, now)?);
            space.repos.all.insert(rid, repo);
            self.know(one);
        }
        Ok(records)
    }

    /// The looker comes by only every few seconds: what a click just connected is known at once.
    fn know(&self, found: &Found) {
        let mut known = self.known();
        if known.project(&found.project.id).is_none() {
            known.projects.push(found.project.clone());
        }
    }

    pub(crate) fn keep_repo(&self, host: &dyn Host, space: &Space, rid: &str) {
        self.keep_repos(host, space, &[rid]);
    }

    /// Several at once: the state is held while they are written.
    fn keep_repos(&self, host: &dyn Host, space: &Space, rids: &[&str]) {
        let repos = rids.iter().filter_map(|rid| space.repos.all.get(*rid));
        let rows: Result<Vec<_>> = repos
            .map(|repo| repo_record(&space.rec.life(), repo, host.now()))
            .collect();
        let stored = rows.and_then(|rows| match rows.is_empty() {
            true => Ok(()),
            false => Rows(host.store()).put(&rows),
        });
        if stored.is_err() {
            complain("a repository of a workspace could not be stored");
        }
    }

    /// `POST …/repos`: put the project `project_id` into the workspace as one more repository.
    /// One that is in it already is connected instead. Returns its id.
    pub(crate) fn add_repo(
        &self,
        host: &dyn Host,
        workspace: &str,
        project_id: &str,
        name: Option<&str>,
        kind: Option<&str>,
    ) -> Result<String> {
        let kind = checked_kind(kind.unwrap_or_default())?;
        {
            let st = self.state();
            let space = space_in(&st, workspace)?;
            space.may_act()?;
            st.is_free(project_id, workspace)?;
        }
        let found = Inner::found(host, project_id)?;
        let mut st = self.state();
        // Git took its time: once more, now that nothing can come between.
        st.is_free(project_id, workspace)?;
        let space = crate::act::space_mut(&mut st, workspace)?;
        space.may_act()?;
        let rid = repo_id(space.id(), &found.root);
        if let Some(there) = space.repo_of(project_id) {
            if there == rid {
                return Ok(rid);
            }
            bail!("{} is in this workspace already.", found.project.name);
        }
        let old = space.repos.all.get(&rid);
        if old.is_some_and(|old| !old.told.gone) {
            if space.project_of(&rid).is_some() {
                let name = space.repo_name(&rid);
                bail!("It began as a copy of {name}. Both cannot be in one workspace.");
            }
            self.set_project(host, space, &rid, Some(&found));
            return Ok(rid);
        }
        if space.repos_now().len() >= REPOS_MAX {
            bail!("A workspace has at most {REPOS_MAX} repositories.");
        }
        // One that was in it before has its entry already.
        if old.is_none() && space.repos.all.len() >= ENTRIES_MAX {
            bail!("This workspace has had {ENTRIES_MAX} repositories, and more do not fit. Make a new workspace.");
        }
        let wanted = name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&found.project.name);
        let name = plain_name(wanted).ok_or_else(|| anyhow!("Use letters and digits for the name."))?;
        let (now, me) = (host.now(), space.me.hex());
        let told = WireRepo {
            rid: rid.clone(),
            name: free_name(&name, &names_now(space, &rid)),
            kind,
            root: found.root.clone(),
            ver: old.map_or(1, |old| old.told.ver + 1),
            by: me.clone(),
            added_by: me,
            gone: false,
            at: now,
        };
        let name = told.name.clone();
        let repo = RepoRec {
            told,
            ..RepoRec::default()
        };
        space.repos.all.insert(rid.clone(), repo);
        self.set_project(host, space, &rid, Some(&found));
        self.repo_told(host, space, &rid, "added", &name, None);
        Ok(rid)
    }

    /// Note which project stands for `rid` here, and tell the others that it is here.
    fn set_project(&self, host: &dyn Host, space: &mut Space, rid: &str, found: Option<&Found>) {
        let project = found.map(|found| found.project.id.clone());
        let first = rid == space.repos.first;
        if first {
            space.rec.project_id = project.clone().unwrap_or_default();
            self.keep(host, space);
        }
        if let Some(repo) = space.repos.all.get_mut(rid) {
            repo.project_id = project.filter(|_| !first);
            repo.remote = found.and_then(|found| found.remote.clone());
            repo.remote_noted = found.is_some();
        }
        self.keep_repo(host, space, rid);
        if let Some(found) = found {
            self.know(found);
        } else if first {
            space.own = crate::Local::default();
        } else {
            space.own_more.remove(rid);
        }
        // What is there is told as soon as the looker was there.
        space.own_checked = None;
        self.broadcast_known(space, &space.repos_msg());
        self.lanes_connected(space, rid);
    }

    /// A fact for the chat, behind the list it is about.
    fn repo_told(&self, host: &dyn Host, space: &mut Space, rid: &str, what: &str, name: &str, was: Option<String>) {
        self.broadcast_known(space, &space.repos_msg());
        let refs = Refs {
            repo: Some(rid.to_string()),
            what: Some(what.to_string()),
            name: Some(name.to_string()),
            was,
            ..Refs::default()
        };
        self.fact(host, space, "repo", refs);
    }

    /// `POST …/repos/<rid>` with `project_id`: this project here stands for the repository, or
    /// none does any more.
    fn connect_repo(&self, host: &dyn Host, workspace: &str, rid: &str, project_id: Option<&str>) -> Result<()> {
        let root = {
            let st = self.state();
            let space = space_in(&st, workspace)?;
            space.may_act()?;
            let repo = space
                .repos
                .all
                .get(rid)
                .filter(|repo| !repo.told.gone)
                .ok_or_else(no_repo)?;
            if let Some(project_id) = project_id {
                st.is_free(project_id, workspace)?;
                if space.project_of(rid) == Some(project_id) {
                    return Ok(());
                }
            }
            repo.told.root.clone()
        };
        let found = match project_id {
            None => None,
            Some(id) => {
                let found = Inner::found(host, id)?;
                if found.root != root && !repo::has_commit(&found.project.root, &root) {
                    let name = space_in(&self.state(), workspace)?.repo_name(rid);
                    bail!("This folder is not {name}: it does not have its first commit.");
                }
                Some(found)
            }
        };
        let mut st = self.state();
        if let Some(project_id) = project_id {
            st.is_free(project_id, workspace)?;
        }
        let space = crate::act::space_mut(&mut st, workspace)?;
        space.may_act()?;
        if space.repos.all.get(rid).is_none_or(|repo| repo.told.gone) {
            return Err(no_repo());
        }
        let elsewhere = project_id
            .and_then(|id| space.repo_of(id))
            .filter(|other| *other != rid);
        if let Some(other) = elsewhere {
            bail!("It is connected as {} already.", space.repo_name(other));
        }
        self.set_project(host, space, rid, found.as_ref());
        Ok(())
    }

    /// `POST …/repos/<rid>` with `name` or `kind`: for everybody.
    fn rename_repo(
        &self,
        host: &dyn Host,
        workspace: &str,
        rid: &str,
        name: Option<&str>,
        kind: Option<&str>,
    ) -> Result<()> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, workspace)?;
        space.may_act()?;
        let was = space.repo_name(rid);
        let taken = names_now(space, rid);
        let me = space.me.hex();
        let repo = space
            .repos
            .all
            .get_mut(rid)
            .filter(|repo| !repo.told.gone)
            .ok_or_else(no_repo)?;
        let mut told = repo.told.clone();
        if let Some(kind) = kind {
            told.kind = checked_kind(kind)?;
        }
        if let Some(name) = name {
            let name = plain_name(name).ok_or_else(|| anyhow!("Use letters and digits for the name."))?;
            if taken.contains(&name.to_lowercase()) {
                bail!("There is a repository with this name. Take another one.");
            }
            told.name = name;
        } else if told.name.is_empty() {
            // From now on everybody hears of this entry: it has the name it is shown with here.
            told.name = was.clone();
        }
        if (&told.name, &told.kind) == (&repo.told.name, &repo.told.kind) {
            return Ok(());
        }
        (told.ver, told.by) = (told.ver + 1, me);
        let now_called = told.name.clone();
        repo.told = told;
        self.keep_repo(host, space, rid);
        match now_called == was {
            true => self.broadcast_known(space, &space.repos_msg()),
            false => self.repo_told(host, space, rid, "renamed", &now_called, Some(was)),
        }
        Ok(())
    }

    /// `POST …/repos/<rid>` with `remove`: nothing is deleted on any computer.
    fn remove_repo(&self, host: &dyn Host, workspace: &str, rid: &str) -> Result<()> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, workspace)?;
        space.may_act()?;
        if rid == space.repos.first {
            bail!("The first repository of a workspace stays in it.");
        }
        let repo = space
            .repos
            .all
            .get(rid)
            .filter(|repo| !repo.told.gone)
            .ok_or_else(no_repo)?;
        if !space.may_remove(repo) {
            bail!("Only the admin and the member who added a repository can remove it.");
        }
        let (name, me) = (space.repo_name(rid), space.me.hex());
        if let Some(repo) = space.repos.all.get_mut(rid) {
            repo.told = WireRepo {
                gone: true,
                ver: repo.told.ver + 1,
                by: me,
                at: host.now(),
                ..repo.told.clone()
            };
        }
        self.set_project(host, space, rid, None);
        self.close_nowhere(host, space);
        self.repo_told(host, space, rid, "removed", &name, None);
        Ok(())
    }

    /// What a member knows of the repositories. Each entry that is newer than the one here
    /// replaces it, and the others hear of it from here too: not everybody meets everybody.
    pub(crate) fn on_repos(
        &self,
        host: &dyn Host,
        space: &mut Space,
        from: Fingerprint,
        list: Vec<WireRepo>,
        here: Vec<String>,
    ) {
        let now = host.now();
        let mut here: Vec<String> = here
            .into_iter()
            .filter(|rid| is_repo_id(rid))
            .take(ENTRIES_MAX)
            .collect();
        here.sort();
        here.dedup();
        if let Some(live) = space.live.get_mut(&from) {
            // What it told of a repository that is not connected there any more is over.
            live.places.retain(|rid, _| here.contains(rid));
            live.here = here;
            live.told.lanes.repos = true;
        }
        let list = list.into_iter().take(ENTRIES_MAX);
        let changed: Vec<String> = list.filter_map(|entry| space.take_repo(entry, now)).collect();
        let is_over = |rid: &&str| {
            let repo = space.repos.all.get(*rid);
            repo.is_some_and(|repo| repo.told.gone && repo.project_id.is_some())
        };
        let (over, other): (Vec<&str>, Vec<&str>) = changed.iter().map(String::as_str).partition(is_over);
        self.keep_repos(host, space, &other);
        for rid in other {
            self.lanes_connected(space, rid);
        }
        for rid in over {
            // It stores the entry too.
            self.set_project(host, space, rid, None);
        }
        if !changed.is_empty() {
            let msg = space.repos_msg();
            for member in self.knowing(space).into_iter().filter(|member| *member != from) {
                let _ = self.link.send(&member, &msg);
            }
        }
    }

    /// An earlier Argus makes a workspace for a project without knowing that it stands for a
    /// further repository of another one. What the workspace's own record says holds: the
    /// project is not connected in the other one any more.
    pub(crate) fn cut_doubles(&self, host: &dyn Host, st: &mut State) {
        let firsts: Vec<String> = st.spaces.values().map(|space| space.rec.project_id.clone()).collect();
        for space in st.spaces.values_mut() {
            let doubled = |repo: &&RepoRec| repo.project_id.as_ref().is_some_and(|id| firsts.contains(id));
            let rids: Vec<String> = space
                .repos
                .all
                .values()
                .filter(doubled)
                .map(|r| r.told.rid.clone())
                .collect();
            for rid in rids {
                if let Some(repo) = space.repos.all.get_mut(&rid) {
                    (repo.project_id, repo.remote, repo.remote_noted) = (None, None, false);
                }
                self.keep_repo(host, space, &rid);
            }
        }
    }

    /// The list for one member that said it knows the word.
    pub(crate) fn greet_repos(&self, space: &Space, member: Fingerprint) {
        let _ = self.link.send(&member, &space.repos_msg());
    }

    /// `repos` of `GET team/workspaces/<id>`.
    pub(crate) fn repos_json(&self, st: &State, space: &Space, known: &crate::look::Known) -> Value {
        let names = space.repo_names();
        let shown = space.repos_now().into_iter().map(|repo| {
            let rid = &repo.told.rid;
            let project = space.project_of(rid);
            let path = project.and_then(|id| known.project(id)).map(|p| p.root.to_string_lossy().to_string());
            let candidates: Vec<Value> = match project {
                Some(_) => Vec::new(),
                None => {
                    let found = known.with_root(&repo.told.root);
                    let one = |p: &ProjectInfo| json!({ "project_id": p.id, "name": p.name, "path": p.root.to_string_lossy() });
                    found.into_iter().filter(|p| st.place_of(&p.id).is_none()).map(one).collect()
                }
            };
            let mut here: Vec<String> = space.others().filter(|(id, _)| space.has_repo(id, rid)).map(|(id, _)| id.hex()).collect();
            if project.is_some() {
                here.insert(0, space.me.hex());
            }
            let looking = project.is_none() && candidates.is_empty() && known.looks_for_roots();
            json!({
                "id": rid,
                "name": names.get(rid),
                "kind": repo.told.kind,
                "first": *rid == space.repos.first,
                "project_id": project,
                "path": path,
                "candidates": candidates,
                "looking": looking,
                "here": here,
                "can_remove": space.may_remove(repo),
                "elsewhere": crate::there::elsewhere_json(space, rid),
            })
        });
        shown.collect()
    }

    /// `repos` of one workspace in `GET team`.
    pub(crate) fn repos_short_json(&self, space: &Space) -> Value {
        let names = space.repo_names();
        let short = space.repos_now().into_iter().map(|repo| {
            let rid = &repo.told.rid;
            json!({ "id": rid, "name": names.get(rid), "kind": repo.told.kind, "project_id": space.project_of(rid) })
        });
        short.collect()
    }

    /// The calls below `team/workspaces/<w>/repos`. `None`: there is no such call.
    pub(crate) fn repo_call(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        rest: &[&str],
        call: &Call,
    ) -> Option<Result<Value>> {
        let (all, host) = (host, &**host);
        let word = |key: &str| call.body.get(key).and_then(Value::as_str);
        let done = match (call.method, rest) {
            ("POST", []) => match word("project_id") {
                None => Err(anyhow!("`project_id` is missing.")),
                Some(id) => {
                    let added = self.add_repo(host, workspace, id, word("name"), word("kind"));
                    let open = call.body.get("open").and_then(Value::as_bool);
                    added.and_then(|_| open.map_or(Ok(()), |open| self.open_here(all, workspace, Some(open), None)))
                }
            },
            ("POST", [rid]) => match (call.body.get("project_id"), call.body.get("remove")) {
                (Some(Value::Null), _) => self.connect_repo(host, workspace, rid, None),
                (Some(Value::String(id)), _) => self.connect_repo(host, workspace, rid, Some(id)),
                (Some(_), _) => Err(anyhow!("`project_id` is a text or null.")),
                (None, Some(Value::Bool(true))) => self.remove_repo(host, workspace, rid),
                (None, Some(_)) => Err(anyhow!("`remove` is true.")),
                (None, None) => self.rename_repo(host, workspace, rid, word("name"), word("kind")),
            },
            _ => return None,
        };
        Some(done.and_then(|()| self.workspace_json(host, workspace)))
    }
}

fn no_repo() -> anyhow::Error {
    anyhow!("There is no such repository in this workspace.")
}

fn space_in<'a>(st: &'a State, workspace: &str) -> Result<&'a Space> {
    let space = st.spaces.get(workspace);
    space.ok_or_else(|| anyhow!("There is no such workspace on this computer."))
}

/// The names that are taken in `space`, in small letters, without the one of `rid`.
fn names_now(space: &Space, rid: &str) -> Vec<String> {
    let mut names = space.repo_names();
    names.retain(|other, _| other != rid && space.repos.all.get(other).is_some_and(|repo| !repo.told.gone));
    names.into_values().map(|name| name.to_lowercase()).collect()
}

fn checked_kind(kind: &str) -> Result<String> {
    if kind.is_empty() || KINDS.contains(&kind) {
        return Ok(kind.to_string());
    }
    bail!("A repository is {} or nothing of these.", KINDS.join(", "))
}

/// An entry as it is taken from another computer, `None` when it is none.
fn clean_repo(space: &Space, mut entry: WireRepo, now: i64) -> Option<WireRepo> {
    let is_member_id = |id: &str| Fingerprint::parse(id).is_some();
    let known_ver = space.repos.all.get(&entry.rid).map_or(0, |repo| repo.told.ver);
    let fits = is_commit_id(&entry.root)
        && entry.rid == repo_id(space.id(), &entry.root)
        && (1..=known_ver.saturating_add(1_000_000)).contains(&entry.ver)
        && is_member_id(&entry.by)
        && is_member_id(&entry.added_by);
    if !fits {
        return None;
    }
    // Only these two may take it out, and the first one stays.
    if entry.gone && (entry.rid == space.repos.first || entry.by != entry.added_by && entry.by != space.rec.admin) {
        return None;
    }
    entry.name = plain_name(&entry.name)?;
    if !KINDS.contains(&entry.kind.as_str()) {
        entry.kind = String::new();
    }
    entry.at = entry.at.clamp(0, now + 300);
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::MemberRec;
    use crate::team::{ADMIN, PARTICIPANT};

    const NOW: i64 = 1_798_608_720;
    const COMPUTERS: usize = 4;

    /// Numbers that are the same in every run.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, most: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % most as u64) as usize
        }
    }

    /// One workspace as each of its members has it. The first of them is the admin.
    fn computers() -> Vec<Space> {
        let id = |n: usize| format!("{:02x}", 0x10 + n * 0x2f).repeat(32);
        let member = |n: usize| MemberRec {
            id: id(n),
            role: if n == 0 { ADMIN } else { PARTICIPANT }.to_string(),
            ..MemberRec::default()
        };
        let rec = |n: usize| WorkspaceRec {
            id: "w_1".to_string(),
            name: "shop".to_string(),
            role: member(n).role,
            admin: id(0),
            me: id(n),
            root: "0".repeat(40),
            created_at: NOW - 1_000,
            ..WorkspaceRec::default()
        };
        let one = |n: usize| Space::new(rec(n), (0..COMPUTERS).map(member).collect()).unwrap();
        (0..COMPUTERS).map(one).collect()
    }

    /// What `space` sends of its list.
    fn told(space: &Space) -> Vec<WireRepo> {
        match space.repos_msg() {
            Msg::Repos { list, .. } => list,
            _ => Vec::new(),
        }
    }

    /// Something a member does with the repository `root` on its own computer, as far as it may.
    fn does(space: &mut Space, root: &str, what: usize, name: &str, at: i64) {
        let rid = repo_id(space.id(), root);
        let me = space.me.hex();
        let old = space.repos.all.get(&rid).cloned();
        let there = old.as_ref().is_some_and(|repo| !repo.told.gone);
        let may_remove = old.as_ref().is_some_and(|repo| space.may_remove(repo));
        let mut told = old.map(|repo| repo.told).unwrap_or_default();
        match what {
            0 if !there => {
                (told.rid, told.root, told.added_by) = (rid.clone(), root.to_string(), me.clone());
                (told.name, told.gone, told.at) = (name.to_string(), false, at);
            }
            1 if there => told.name = name.to_string(),
            2 if there && may_remove => (told.gone, told.at) = (true, at),
            _ => return,
        }
        (told.ver, told.by) = (told.ver + 1, me);
        space.repos.all.entry(rid).or_default().told = told;
    }

    #[test]
    fn whatever_members_do_at_one_time_all_computers_end_with_one_list() {
        let roots: Vec<String> = "01234".chars().map(|c| c.to_string().repeat(40)).collect();
        let mut gone = 0;
        for seed in 1..=400_u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let mut all = computers();
            for step in 0..60 {
                let (who, root) = (dice.below(COMPUTERS), &roots[dice.below(roots.len())]);
                match dice.below(6) {
                    what @ 0..=2 => {
                        let name = ["web", "api", "deploy"][dice.below(3)];
                        does(&mut all[who], root, what, name, NOW + step);
                    }
                    // One hears a part of what another one has, in any order.
                    _ => {
                        let mut list = told(&all[dice.below(COMPUTERS)]);
                        for _ in 0..dice.below(4) {
                            if !list.is_empty() {
                                let entry = list.swap_remove(dice.below(list.len()));
                                all[who].take_repo(entry, NOW);
                            }
                        }
                    }
                }
            }
            // Then everybody is there, until nobody learns anything new.
            for round in 0.. {
                assert!(round < 8, "case {seed}: they tell each other without an end");
                let mut news = false;
                for from in 0..COMPUTERS {
                    let list = told(&all[from]);
                    for (_, space) in all.iter_mut().enumerate().filter(|(to, _)| *to != from) {
                        for entry in &list {
                            news |= space.take_repo(entry.clone(), NOW).is_some();
                        }
                    }
                }
                if !news {
                    break;
                }
            }
            let first = (told(&all[0]), all[0].repo_names());
            for space in &all[1..] {
                assert_eq!((told(space), space.repo_names()), first, "case {seed}");
            }
            let names: Vec<String> = all[0]
                .repos_now()
                .iter()
                .map(|repo| first.1[&repo.told.rid].clone())
                .collect();
            let once: std::collections::BTreeSet<&String> = names.iter().collect();
            assert_eq!(once.len(), names.len(), "case {seed}: {names:?}");
            gone += first.0.iter().filter(|repo| repo.gone).count();
        }
        assert!(gone > 100, "hardly anything was taken out: {gone}");
    }
}
