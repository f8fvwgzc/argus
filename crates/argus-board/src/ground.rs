//! Where an issue will be worked on, and what its project is missing for that.
//!
//! Work on an issue happens in a worktree of a git repository. A project can be made over any
//! folder, so that a board can be planned before there is a repository. [`Shared::place_of`]
//! says what there is now: the repository and the branch that the work will make, or what to do
//! first. A person does it with one click ([`Shared::settle_by_hand`]): the folder becomes a
//! repository, or another one is taken. When only one repository can be meant, the work takes
//! that one by itself ([`Shared::settle`]).
//!
//! An issue stays in its project when its work is in a repository in the folder of that
//! project: the issue names the repository ([`Issue::works_in`]) and keeps its number, its
//! column and its contexts. Only for a folder that lies elsewhere it goes to the project of
//! that one.

use crate::model::Issue;
use crate::route::Names;
use crate::rows::Rows;
use crate::{issue_json, lock, Host, Shared};
use anyhow::{anyhow, bail, Result};
use argus_projects::checkout;
use argus_projects::setup::{self, Ground, Inside};
use argus_projects::ProjectInfo;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The project of `issue`, unless its folder is gone or Argus knows it under no such id.
fn project_of(host: &dyn Host, issue: &Issue) -> Option<ProjectInfo> {
    host.projects().into_iter().find(|p| p.id == issue.project_id)
}

/// The project that the work on `issue` is in: the repository it was given, else its own.
fn work_of(host: &dyn Host, issue: &Issue) -> Option<ProjectInfo> {
    let mut all = host.projects();
    let at = |id: &str| all.iter().position(|p| !id.is_empty() && p.id == id);
    let at = at(&issue.repository).or_else(|| at(&issue.project_id))?;
    Some(all.swap_remove(at))
}

/// Whether the repository the work on `issue` has begun in is not listed any more: its folder is
/// gone, or has another name or place.
fn is_lost(host: &dyn Host, issue: &Issue) -> bool {
    let begun = issue.worktree.is_some() && !issue.repository.is_empty();
    begun && !host.projects().iter().any(|p| p.id == issue.repository)
}

/// The project that a run on `issue` works in.
pub(crate) fn to_work(host: &dyn Host, issue: &Issue) -> Result<ProjectInfo> {
    if is_lost(host, issue) {
        bail!("the folder of the repository this issue is worked on in is gone: choose on its page where it is now");
    }
    work_of(host, issue).ok_or_else(|| anyhow!("no such project: {}", issue.project_id))
}

/// Whether a folder that is chosen for `issue` is taken for its whole project, with all its
/// issues, and not only for this one. `own`: what the folder of the project is, `None` when it
/// is not listed.
fn for_all(issue: &Issue, own: Option<&Ground>) -> bool {
    match own {
        None | Some(Ground::Gone) => true,
        // It has a repository of its own among them.
        _ if !issue.repository.is_empty() => false,
        // The others may be for another one of them.
        Some(Ground::Plain { inside }) => inside.len() < 2,
        // That one is only the wrong one for this issue.
        Some(Ground::Ready { .. }) => false,
        Some(Ground::Empty { .. } | Ground::Shut(_)) => true,
    }
}

/// Connect the worktree of `issue` with the repository at `root`, where it is now.
fn reconnected(issue: &Issue, root: &Path) -> Result<()> {
    let tree = issue.worktree.as_deref().map(Path::new).filter(|tree| tree.is_dir());
    if tree.is_some_and(|tree| !checkout::reconnect(root, &[tree])) {
        bail!(
            "the work on this issue began in another repository than {}",
            root.display()
        );
    }
    Ok(())
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The repository in a folder of several that an issue is for: the only one there is, or the
/// one its service lies in.
fn meant<'a>(inside: &'a [Inside], service: &str) -> Option<&'a Inside> {
    let lies_in = |one: &&Inside| Path::new(service).starts_with(&one.name);
    match inside {
        [only] => Some(only),
        several => several.iter().find(lies_in),
    }
}

/// What the folder `service` of the project folder `from` is called in the folder `to`, ""
/// when it is not in there.
fn service_in(from: Option<&Path>, to: &Path, service: &str) -> String {
    if service.is_empty() {
        return String::new();
    }
    let to = real(to);
    if let Some(from) = from {
        if let Ok(rest) = real(from).join(service).strip_prefix(&to) {
            return rest.to_string_lossy().into_owned();
        }
    }
    match to.join(service).is_dir() {
        true => service.to_string(),
        false => String::new(),
    }
}

impl Shared {
    /// Answer `GET board/issues/<id>/place`. Nothing is changed or kept.
    pub(crate) fn place_of(&self, host: &dyn Host, id: &str) -> Result<Value> {
        let issue = Rows(host.store()).issue(id)?;
        let home = host.home();
        let ground = |project: &ProjectInfo| setup::ground(&project.root, home.as_deref());
        let rows = |inside: &[Inside]| -> Vec<Value> {
            let row = |one: &Inside| json!({ "name": one.name, "root": one.root, "on": one.on });
            inside.iter().map(row).collect()
        };
        let work = work_of(host, &issue).filter(|_| !is_lost(host, &issue));
        let work = work.map(|project| (ground(&project), project));
        // With a repository of its own the folder of its project is another one.
        let own = || project_of(host, &issue).map(|project| ground(&project));
        let (ground, project) = match work {
            Some((ground, project)) if !matches!(ground, Ground::Gone) => (ground, project),
            gone => {
                let own = own();
                // One of those in the folder of its project may be it, under another name.
                let inside = match &own {
                    Some(Ground::Plain { inside }) if !issue.repository.is_empty() => rows(inside),
                    _ => Vec::new(),
                };
                return Ok(json!({
                    "state": "gone", "root": gone.map(|(_, project)| project.root), "on": "", "why": "",
                    "inside": inside, "takes": "", "set_up": false, "branch": "", "from": "",
                    "alone": !for_all(&issue, own.as_ref()),
                }));
            }
        };
        let alone = match issue.repository.is_empty() {
            true => !for_all(&issue, Some(&ground)),
            false => !for_all(&issue, own().as_ref()),
        };
        let (state, on, mut why, inside) = match ground {
            Ground::Ready { on } => ("ready", on, String::new(), Vec::new()),
            Ground::Empty { on } => ("empty", on, String::new(), Vec::new()),
            Ground::Plain { inside } => ("folder", String::new(), String::new(), inside),
            Ground::Gone => ("gone", String::new(), String::new(), Vec::new()),
            Ground::Shut(why) => ("shut", String::new(), why, Vec::new()),
        };
        let takes = meant(&inside, &issue.service);
        let repository = match (state, takes) {
            ("ready", _) => Some(setup::info_at(&project.id, &project.name, &project.root)),
            (_, Some(one)) => Some(setup::info_at("", &one.name, &one.root)),
            _ => None,
        };
        let next = repository.map(|repository| {
            let front = issue.number.to_string();
            checkout::next_worktree(&repository, &host.data_dir(), &front, &issue.title, &issue.branch)
        });
        let (branch, from) = match next {
            Some(Ok(next)) => next,
            Some(Err(e)) => {
                why = format!("{e:#}");
                Default::default()
            }
            None => Default::default(),
        };
        let can = matches!(state, "empty" | "folder") && inside.is_empty();
        let set_up = can.then(|| setup::may_set_up(&project.root, home.as_deref()));
        if let Some(Err(e)) = &set_up {
            why = format!("{e:#}");
        }
        Ok(json!({
            "state": state, "root": project.root, "on": on, "why": why, "inside": rows(&inside),
            "takes": takes.map(|one| one.name.as_str()).unwrap_or_default(),
            "set_up": set_up.is_some_and(|can| can.is_ok()), "branch": branch, "from": from,
            "alone": alone,
        }))
    }

    /// Answer `POST board/issues/<id>/place`, what the user clicked: `{"do": "init"}` makes the
    /// folder of the project a repository with a first commit, `{"do": "use", "root"}` takes the
    /// repository or folder `root` for the project, or for this issue alone.
    pub(crate) fn settle_by_hand(&self, host: &Arc<dyn Host>, id: &str, body: &Value) -> Result<Value> {
        let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or_default();
        let issue = Rows(host.store()).issue(id)?;
        let (issue, said, left_out) = match text("do") {
            "init" => {
                let project = work_of(&**host, &issue);
                let project =
                    project.ok_or_else(|| anyhow!("the folder of this project is gone, choose another one"))?;
                // Before it is a repository: the project would have another id then.
                host.open_project(&project.id);
                let done = setup::set_up(&project.root, host.home().as_deref())?;
                host.look_again();
                (issue, done.text(&project.name), done.kept_out())
            }
            "use" => {
                let root = Path::new(text("root").trim());
                if !root.is_absolute() {
                    bail!("`root` must be the folder, as an absolute path");
                }
                let (moved, project) = self.take_folder(&**host, &issue, root)?;
                let issue = Rows(host.store()).issue(id)?;
                let said = match moved {
                    _ if issue.repository == project.id => {
                        format!("The work on this issue is in {} now.", project.name)
                    }
                    0 | 1 => format!("This issue is in {} now.", project.name),
                    n => format!("{n} issues are in {} now.", project.name),
                };
                (issue, said, 0)
            }
            _ => bail!("`do` is init or use"),
        };
        let shown = self.runs.shown(id);
        Ok(json!({
            "issue": issue_json(&Names::of(&**host), &issue, &shown, &self.engine), "text": said,
            "left_out": left_out,
        }))
    }

    /// Before work starts on `issue`: when its project is a folder outside git and only one
    /// repository can be meant, the work is for that one.
    pub(crate) fn settle(&self, host: &dyn Host, id: &str) -> Result<()> {
        let issue = Rows(host.store()).issue(id)?;
        let project = work_of(host, &issue);
        let Some(project) = project.filter(|p| !p.git && issue.worktree.is_none()) else {
            return Ok(());
        };
        match setup::ground(&project.root, host.home().as_deref()) {
            Ground::Plain { inside } => match meant(&inside, &issue.service) {
                Some(one) => self.take_folder(host, &issue, &one.root).map(|_| ()),
                None => Ok(()),
            },
            // It became one a moment ago.
            Ground::Ready { .. } | Ground::Empty { .. } => {
                host.look_again();
                Ok(())
            }
            Ground::Gone | Ground::Shut(_) => Ok(()),
        }
    }

    /// Take the folder `root` for the work on `issue`. When it lies in the folder of the
    /// project, only the issue notes it. Else the issue goes to the project over that folder,
    /// alone or with all issues and contexts of its project (see [`for_all`]). How many issues
    /// went, and where they are.
    fn take_folder(&self, host: &dyn Host, issue: &Issue, root: &Path) -> Result<(usize, ProjectInfo)> {
        let from = issue.project_id.as_str();
        // The list may still have a folder that got another name a moment ago.
        let there = |p: &ProjectInfo| p.root.is_dir();
        let begun = issue.worktree.is_some() && !is_lost(host, issue);
        if begun && work_of(host, issue).as_ref().is_some_and(there) {
            bail!("this issue has a branch and a worktree already, so its repository stays");
        }
        let old: Option<PathBuf> = project_of(host, issue).filter(there).map(|p| p.root);
        let ground = old.as_deref().map(|old| setup::ground(old, host.home().as_deref()));
        // A repository in the home folder is no part of a project over that folder.
        let holds = |old: &PathBuf| setup::is_part(&real(root), &real(old), host.home().as_deref());
        if matches!(ground, Some(Ground::Plain { .. })) && old.as_ref().is_some_and(holds) {
            return self.take_inside(host, issue, root);
        }
        let whole = for_all(issue, ground.as_ref());
        if let Ground::Shut(why) = setup::ground(root, host.home().as_deref()) {
            bail!("nobody can work in {}: {why}", root.display());
        }
        // Git is asked here, so no lock is held.
        let name = if whole {
            host.project_name_given(from)
        } else {
            String::new()
        };
        let to = host.project_over(root, &name)?;
        if to.id == from {
            return self.note_repository(host, issue, to);
        }
        if !whole {
            reconnected(issue, &to.root)?;
        }
        let rows = Rows(host.store());
        let (moved, out_of) = {
            let _writes = lock(&self.writes);
            let mut moving = match whole {
                true => rows.issues(from)?,
                // A second click finds it there already.
                false => Some(rows.issue(&issue.id)?)
                    .filter(|i| i.project_id == from)
                    .into_iter()
                    .collect(),
            };
            // A run that starts now reads its issue after this, in the new project.
            if moving.iter().any(|i| self.runs.running(&i.id)) {
                bail!("a model works on an issue of this project, stop the run first");
            }
            // They are in `to` now, and the repository in it is looked for when work starts. Work
            // that began in another one of a folder that is gone keeps its name: the page of
            // that issue asks for its place.
            let is_in_it = |i: &Issue| i.worktree.is_none() || (to.git && i.repository == issue.repository);
            let mut out_of = Vec::new();
            for one in moving.iter_mut().filter(|i| !i.repository.is_empty() && is_in_it(i)) {
                out_of.push(one.clone());
                one.repository.clear();
            }
            let service = |service: &str| service_in(old.as_deref(), &to.root, service);
            (rows.hand_over(moving, from, &to.id, whole, &service)?, out_of)
        };
        for one in &out_of {
            self.moved(host, std::slice::from_ref(one), one.works_in(), &to.id, false);
        }
        self.moved(host, &moved, from, &to.id, whole);
        host.open_project(&to.id);
        if whole {
            host.retire_project(from);
        }
        // The folder of their repository may have got another name: work goes on in them.
        let trees = moved.iter().filter_map(|i| i.worktree.as_deref()).map(Path::new);
        let trees: Vec<&Path> = trees.filter(|tree| tree.is_dir()).collect();
        if !trees.is_empty() && !checkout::reconnect(&to.root, &trees) {
            eprintln!("argus: a worktree of an issue does not belong to {}", to.root.display());
        }
        host.prepare(&to.root);
        Ok((moved.len(), to))
    }

    /// Note that the work on `issue` is in the repository or folder `root`, which lies in the
    /// folder of its project.
    fn take_inside(&self, host: &dyn Host, issue: &Issue, root: &Path) -> Result<(usize, ProjectInfo)> {
        if let Ground::Shut(why) = setup::ground(root, host.home().as_deref()) {
            bail!("nobody can work in {}: {why}", root.display());
        }
        let to = host.project_over(root, "")?;
        self.note_repository(host, issue, to)
    }

    /// Note that the work on `issue` is in `to`: a repository in the folder of its project, or
    /// that folder itself.
    fn note_repository(&self, host: &dyn Host, issue: &Issue, to: ProjectInfo) -> Result<(usize, ProjectInfo)> {
        let repository = if to.id == issue.project_id { "" } else { &to.id };
        if repository == issue.repository {
            return Ok((0, to));
        }
        if self.runs.running(&issue.id) {
            bail!("a model works on this issue, stop the run first");
        }
        reconnected(issue, &to.root)?;
        let own = project_of(host, issue).map(|own| real(&own.root));
        self.change_issue(host, &issue.id, |_, issue| {
            issue.repository = repository.to_string();
            // What it was about is in another repository.
            let about = own.map(|own| own.join(&issue.service));
            if about.is_some_and(|about| !about.starts_with(real(&to.root))) {
                issue.service.clear();
            }
            issue.updated_at = host.now();
            Ok(())
        })?;
        self.moved(host, std::slice::from_ref(issue), issue.works_in(), &to.id, false);
        host.prepare(&to.root);
        Ok((1, to))
    }

    /// `issue` as the one who works on it is told of it: the folder it is about is named as it
    /// is called in the repository.
    pub(crate) fn as_worked(&self, host: &dyn Host, mut issue: Issue) -> Issue {
        if issue.repository.is_empty() || issue.service.is_empty() {
            return issue;
        }
        let all = host.projects();
        let root = |id: &str| all.iter().find(|p| p.id == id).map(|p| p.root.as_path());
        if let Some(to) = root(&issue.repository) {
            issue.service = service_in(root(&issue.project_id), to, &issue.service);
        }
        issue
    }

    /// Let what is kept beside the board follow issues that went to another project. They are
    /// there already: what fails here is said in the log and no more.
    pub(crate) fn moved(&self, host: &dyn Host, issues: &[Issue], from: &str, to: &str, whole: bool) {
        let of: HashSet<&str> = issues.iter().map(|i| i.id.as_str()).collect();
        let mut done = vec![argus_memory::move_episodes(host.store(), from, to, &of)];
        if whole {
            done.push(host.providers().follow_project(from, to));
        }
        for error in done.into_iter().filter_map(Result::err) {
            eprintln!("argus: something of the project {from} could not follow to {to}: {error:#}");
        }
    }

    /// Bring home what was noted for projects that are listed under another id now (`formerly`:
    /// from the old id to the new one), and have the others keep theirs. How many issues went.
    pub(crate) fn gather(&self, host: &dyn Host, formerly: &HashMap<String, String>) -> Result<usize> {
        let rows = Rows(host.store());
        let mut count = 0;
        for from in rows.owners()? {
            let Some(to) = formerly.get(&from) else {
                host.keep_project(&from);
                continue;
            };
            let moved = {
                let _writes = lock(&self.writes);
                let moving = rows.issues(&from)?;
                if moving.iter().any(|i| self.runs.running(&i.id)) {
                    continue;
                }
                rows.hand_over(moving, &from, to, true, &|service| service.to_string())?
            };
            self.moved(host, &moved, &from, to, true);
            count += moved.len();
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str) -> Inside {
        Inside {
            name: name.to_string(),
            root: PathBuf::from("/work").join(name),
            on: "main".to_string(),
        }
    }

    #[test]
    fn the_repository_that_is_meant_is_the_only_one_or_that_of_the_service() {
        let name = |inside: &[Inside], service: &str| meant(inside, service).map(|one| one.name.clone());
        assert_eq!(name(&[], "api"), None);
        assert_eq!(name(&[one("api")], ""), Some("api".to_string()));
        assert_eq!(name(&[one("api"), one("web")], ""), None);
        assert_eq!(name(&[one("api"), one("web")], "web/shop"), Some("web".to_string()));
        assert_eq!(name(&[one("api"), one("web")], "website"), None);
    }
}
