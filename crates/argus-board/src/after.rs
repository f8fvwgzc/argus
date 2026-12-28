//! What the work of an issue has come to (`GET board/issues/<id>/after`): how
//! much its worktree changed, whether it merges with the default branch, its
//! pull request, the newest review of it and the newest flame-graph recording
//! of its repository. The app shows them once a run is over.
//!
//! The call only reads. Git is asked at most every [`LOCAL_FOR`] seconds per
//! issue, as the app asks with each of its polls, and every [`LOCAL_AT_WORK`]
//! while a run changes the files there: each look writes the changed files into
//! the object store of the repository. GitHub is asked only when the caller says
//! so (`remote=1`), and then at most every [`PULL_EVERY`] seconds per issue; in
//! between the last answer is given again. Whatever cannot be found
//! is `null`, never an error. Nothing of the issue's title, text or plan is in
//! the answer.

use crate::rows::Rows;
use crate::{lock, Host, ProjectInfo};
use anyhow::Result;
use argus_projects::after::{local, pull_request, Local, Pull};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Seconds between two questions to GitHub about one issue.
pub(crate) const PULL_EVERY: i64 = 60;
/// Seconds for which what git said about a worktree is given again.
pub(crate) const LOCAL_FOR: i64 = 5;
/// The same while a run works in that worktree.
pub(crate) const LOCAL_AT_WORK: i64 = 30;
/// Longest `gh` may take.
const GH_WAIT: Duration = Duration::from_secs(20);

/// The work of an issue, for whoever looks for a review of it.
#[derive(Debug, Clone, Copy)]
pub struct Work<'a> {
    pub project_id: &'a str,
    /// The number of its pull request, when one is known.
    pub pull_request: Option<u64>,
    /// As the issue names it; the folder may be gone.
    pub worktree: Option<&'a Path>,
    /// Empty without one.
    pub branch: &'a str,
}

/// A review of the Reviewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewed {
    pub id: String,
    /// As the Reviewer names it: `running`, `idle`, `failed` or `stopped`.
    pub state: String,
    /// Its findings that were not dismissed.
    pub findings: usize,
    /// Unix seconds.
    pub made_at: i64,
}

/// A flame-graph recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub id: String,
    pub name: String,
    /// Unix seconds.
    pub recorded_at: i64,
}

/// What git said about the worktree of an issue.
struct Looked {
    /// Unix seconds.
    checked_at: i64,
    worktree: PathBuf,
    default: Option<(String, String)>,
    local: Local,
}

/// What GitHub said about the branch of an issue.
struct Asked {
    /// Unix seconds, of the last question.
    at: i64,
    branch: String,
    /// The pull request, and the question that found it.
    found: Option<(Pull, i64)>,
}

/// The answers that are kept, by issue.
#[derive(Default)]
pub(crate) struct Afters {
    looked: Mutex<HashMap<String, Looked>>,
    asked: Mutex<HashMap<String, Asked>>,
}

impl Afters {
    /// Answer `GET board/issues/<id>/after`. `remote`: GitHub may be asked, and
    /// git is asked anew. `at_work`: whether a run changes the files of a folder.
    pub(crate) fn of(&self, host: &dyn Host, id: &str, remote: bool, at_work: &dyn Fn(&Path) -> bool) -> Result<Value> {
        let issue = Rows(host.store()).issue(id)?;
        let project = host.projects().into_iter().find(|p| p.id == issue.project_id);
        let now = host.now();
        let default = project.as_ref().and_then(|p| p.default_branch.clone());
        let worktree = issue.worktree.as_deref().map(Path::new);
        let (local, looked_at) = match worktree.filter(|dir| dir.is_dir()) {
            Some(dir) => {
                let keep = match (remote, at_work(dir)) {
                    (true, _) => 0,
                    (false, true) => LOCAL_AT_WORK,
                    (false, false) => LOCAL_FOR,
                };
                self.local(id, dir, default.as_ref(), now, keep)
            }
            None => {
                lock(&self.looked).remove(id);
                (Local::default(), now)
            }
        };
        let pull = match project.as_ref().filter(|p| p.git && !issue.branch.is_empty()) {
            Some(project) => self.pull(host, id, project, &issue.branch, now, remote),
            None => None,
        };
        let review = host.review(&Work {
            project_id: &issue.project_id,
            pull_request: pull.as_ref().map(|(pull, _)| pull.number),
            worktree,
            branch: &issue.branch,
        });
        let recording = project.as_ref().and_then(|p| host.recording(p));
        Ok(json!({
            "changes": local.changes.map(|c| json!({ "files": c.files, "added": c.added, "removed": c.removed })),
            "base": default.map(|(branch, _)| branch).unwrap_or_default(),
            "conflicts": local.conflicts.map(|files| json!({ "checked_at": looked_at, "files": files })),
            "pull_request": pull.map(|(pull, at)| json!({
                "number": pull.number, "url": pull.url, "state": pull.state, "mergeable": pull.mergeable,
                "checked_at": at,
            })),
            "review": review.map(|r| json!({
                "id": r.id, "state": r.state, "findings": r.findings, "made_at": r.made_at,
            })),
            "profile": recording.map(|r| json!({ "id": r.id, "name": r.name, "recorded_at": r.recorded_at })),
        }))
    }

    /// Nothing is kept of an issue that is deleted.
    pub(crate) fn forget(&self, id: &str) {
        lock(&self.looked).remove(id);
        lock(&self.asked).remove(id);
    }

    /// What git says about the worktree `dir`, and when it was asked: now, unless
    /// it was asked in the last `keep` seconds. The lock is not held while git
    /// runs: two callers at once both ask it.
    fn local(&self, id: &str, dir: &Path, default: Option<&(String, String)>, now: i64, keep: i64) -> (Local, i64) {
        {
            let looked = lock(&self.looked);
            let fresh = |kept: &Looked| (0..keep).contains(&(now - kept.checked_at));
            let kept = looked
                .get(id)
                .filter(|kept| fresh(kept) && kept.worktree == dir && kept.default.as_ref() == default);
            if let Some(kept) = kept {
                return (kept.local.clone(), kept.checked_at);
            }
        }
        let found = local(dir, default);
        let looked = Looked {
            checked_at: now,
            worktree: dir.to_path_buf(),
            default: default.cloned(),
            local: found.clone(),
        };
        lock(&self.looked).insert(id.to_string(), looked);
        (found, now)
    }

    /// The pull request of `branch` and when GitHub was asked for it: now, when
    /// the caller wants that and the last question is long enough ago, else as
    /// it was answered last.
    fn pull(
        &self,
        host: &dyn Host,
        id: &str,
        project: &ProjectInfo,
        branch: &str,
        now: i64,
        remote: bool,
    ) -> Option<(Pull, i64)> {
        let due = |asked: Option<&Asked>| asked.is_none_or(|a| now - a.at >= PULL_EVERY || now < a.at);
        if remote && due(lock(&self.asked).get(id)) {
            if let Some(gh) = host.gh() {
                {
                    // Noted before `gh` runs, so that a second caller does not start it as well.
                    // Until it has answered, that one gets what was known.
                    let mut asked = lock(&self.asked);
                    if !due(asked.get(id)) {
                        return known(asked.get(id), branch);
                    }
                    let found = asked.remove(id).filter(|a| a.branch == branch).and_then(|a| a.found);
                    let branch = branch.to_string();
                    asked.insert(id.to_string(), Asked { at: now, branch, found });
                }
                let found = pull_request(&project.root, &gh, branch, GH_WAIT);
                if let Some(asked) = lock(&self.asked).get_mut(id).filter(|a| a.at == now) {
                    asked.found = found.map(|pull| (pull, now));
                }
            }
        }
        known(lock(&self.asked).get(id), branch)
    }
}

/// What was answered last, if it was about `branch`.
fn known(asked: Option<&Asked>, branch: &str) -> Option<(Pull, i64)> {
    asked.filter(|a| a.branch == branch)?.found.clone()
}
