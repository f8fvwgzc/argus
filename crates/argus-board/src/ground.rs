//! Where an issue will be worked on, and what its project is missing for that.
//!
//! Work on an issue happens in a worktree of a git repository. A project can be made over any
//! folder, so that a board can be planned before there is a repository. [`Shared::place_of`]
//! says what there is now: the repository and the branch that the work will make, or what to do
//! first. A person does it with one click ([`Shared::settle_by_hand`]): the folder becomes a
//! repository, or the issues go to the project of the folder that has it. When only one
//! repository can be meant, the work takes that one by itself ([`Shared::settle`]).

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
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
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
        let Some(project) = project_of(host, &issue) else {
            return Ok(json!({
                "state": "gone", "root": null, "on": "", "why": "", "inside": [], "takes": "",
                "set_up": false, "branch": "", "from": "",
            }));
        };
        let ground = setup::ground(&project.root, home.as_deref());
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
        let inside: Vec<Value> = inside
            .iter()
            .map(|one| json!({ "name": one.name, "root": one.root, "on": one.on }))
            .collect();
        Ok(json!({
            "state": state, "root": project.root, "on": on, "why": why, "inside": inside,
            "takes": takes.map(|one| one.name.as_str()).unwrap_or_default(),
            "set_up": set_up.is_some_and(|can| can.is_ok()), "branch": branch, "from": from,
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
                let project = project_of(&**host, &issue);
                let project =
                    project.ok_or_else(|| anyhow!("the folder of this project is gone, choose another one"))?;
                // Before it is a repository: the project would have another id then.
                host.keep_project(&project.id);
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
                let said = match moved {
                    0 | 1 => format!("This issue is in {} now.", project.name),
                    n => format!("{n} issues are in {} now.", project.name),
                };
                (Rows(host.store()).issue(id)?, said, 0)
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
        let project = project_of(host, &issue);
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

    /// Take the folder `root` for the project of `issue`: all its issues and contexts go to the
    /// project over that folder. From a folder that holds several repositories only this issue
    /// goes, as the others may be for another one, and so it does from a repository that can be
    /// worked in: that one is only the wrong one for this issue. How many issues went, and where
    /// they are.
    fn take_folder(&self, host: &dyn Host, issue: &Issue, root: &Path) -> Result<(usize, ProjectInfo)> {
        let from = issue.project_id.as_str();
        // The list may still have a folder that got another name a moment ago.
        let before = project_of(host, issue).filter(|p| p.root.is_dir());
        if before.is_some() && issue.worktree.is_some() {
            bail!("this issue has a branch and a worktree already, so its repository stays");
        }
        let old: Option<PathBuf> = before.map(|p| p.root);
        let ground = old.as_deref().map(|old| setup::ground(old, host.home().as_deref()));
        let whole = match &ground {
            Some(Ground::Plain { inside }) => inside.len() < 2,
            Some(Ground::Ready { .. }) => false,
            _ => true,
        };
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
            return Ok((0, to));
        }
        let rows = Rows(host.store());
        let moved = {
            let _writes = lock(&self.writes);
            let moving = match whole {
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
            let service = |service: &str| service_in(old.as_deref(), &to.root, service);
            rows.hand_over(moving, from, &to.id, whole, &service)?
        };
        self.moved(host, &moved, from, &to.id, whole);
        host.keep_project(&to.id);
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

    /// Let what is kept beside the board follow issues that went to another project. They are
    /// there already: what fails here is said in the log and no more.
    fn moved(&self, host: &dyn Host, issues: &[Issue], from: &str, to: &str, whole: bool) {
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
