//! From a target to the two versions that are compared.
//!
//! A pull request and two branches are compared from their merge base, as
//! GitHub does, so that what happened on the base branch meanwhile is not
//! taken for a part of the change. Two commits are compared as they are.

use crate::git::Repo;
use crate::github::{GitHub, Pull};
use crate::process::Cancel;
use crate::review::{Scope, Target};
use crate::text::{one_line, plural};
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};

/// Two versions to compare, and what the review is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub scope: Scope,
    pub title: String,
    /// The change is already in the base branch (or the default branch).
    pub merged: bool,
}

fn short(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// The checkout of the project `path` names; nothing else is ever read.
pub(crate) fn worktree(project: &ProjectInfo, path: &str) -> Result<PathBuf> {
    let asked = Path::new(path);
    let asked = asked.canonicalize().unwrap_or_else(|_| asked.to_path_buf());
    let same = |p: &&PathBuf| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()) == asked;
    project
        .worktrees
        .iter()
        .chain([&project.root])
        .find(same)
        .cloned()
        .ok_or_else(|| anyhow!("that folder is not a worktree of {}", project.name))
}

/// The `base` of two commits: a commit, or with one `^` at its end its first
/// parent, which is how the app asks for a single commit. A root commit has
/// none and is compared with no files at all.
fn commits_base(repo: &Repo, base: &str) -> Result<String> {
    let Some(child) = base.trim().strip_suffix('^') else {
        return repo.resolve(base);
    };
    match repo.first_parent(&repo.resolve(child)?)? {
        Some(parent) => Ok(parent),
        None => repo.empty_tree(),
    }
}

/// What two commits are called; one commit is called by its subject.
fn commits_title(repo: &Repo, base: &str, head: &str) -> Result<String> {
    let single = match repo.first_parent(head) {
        Ok(Some(parent)) => parent == base,
        Ok(None) => !repo.has_commit(base),
        Err(_) => false,
    };
    if !single {
        return Ok(format!("{} to {}", short(base), short(head)));
    }
    let subject = repo.log(head, None, 1)?.pop().map(|c| c.subject).unwrap_or_default();
    Ok(format!("{} {}", short(head), one_line(&subject, 200)))
}

/// Resolve a target that needs no network.
pub(crate) fn local(repo: &Repo, project: &ProjectInfo, target: &Target) -> Result<Resolved> {
    let default = project.default_branch.as_ref().map(|(_, reference)| reference.as_str());
    let merged = |commit: &str| {
        let tip = default.and_then(|d| repo.resolve(d).ok());
        tip.is_some_and(|tip| repo.contains(&tip, commit))
    };
    match target {
        Target::Pr { .. } => bail!("a pull request is resolved through GitHub"),
        Target::Branches { base, head } => {
            let (tip, head_commit) = (repo.resolve(base)?, repo.resolve(head)?);
            let Some(start) = repo.merge_base(&tip, &head_commit)? else {
                bail!("{base} and {head} have no common commit");
            };
            let already = start == head_commit;
            Ok(Resolved {
                title: format!("{head} into {base}"),
                merged: already,
                scope: Scope {
                    base: start,
                    head: head_commit.clone(),
                    head_commit,
                    base_name: base.clone(),
                    head_name: head.clone(),
                    ..Scope::default()
                },
            })
        }
        Target::Commits { base, head } => {
            let (base, head) = (commits_base(repo, base)?, repo.resolve(head)?);
            Ok(Resolved {
                title: commits_title(repo, &base, &head)?,
                merged: merged(&head),
                scope: Scope {
                    base_name: match repo.has_commit(&base) {
                        true => short(&base).to_string(),
                        false => "no files (the first commit)".to_string(),
                    },
                    head_name: short(&head).to_string(),
                    base,
                    head: head.clone(),
                    head_commit: head,
                    ..Scope::default()
                },
            })
        }
        Target::Worktree { path } => {
            let folder = worktree(project, path)?;
            let here = Repo::new(&folder, repo.cancel.clone());
            let (head_commit, branch) = here.head()?;
            let base = match default.and_then(|d| here.resolve(d).ok()) {
                Some(tip) => here.merge_base(&tip, &head_commit)?.unwrap_or(head_commit.clone()),
                None => head_commit.clone(),
            };
            let snapshot = here.snapshot()?;
            let name = folder_name(&folder);
            let head_name = branch.unwrap_or_else(|| short(&head_commit).to_string());
            let (head, uncommitted) = snapshot.unwrap_or((head_commit.clone(), 0));
            Ok(Resolved {
                title: match uncommitted {
                    0 => format!("{head_name} in {name}"),
                    n => format!("{head_name} in {name}, with {} not committed", plural(n, "file")),
                },
                merged: false,
                scope: Scope {
                    base,
                    head,
                    head_commit,
                    base_name: default.unwrap_or("the last commit").to_string(),
                    head_name,
                    uncommitted,
                    ..Scope::default()
                },
            })
        }
    }
}

fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Resolve a pull request, fetching the commits this repository does not have.
pub(crate) fn of_pull(repo: &Repo, github: &dyn GitHub, number: u64) -> Result<(Resolved, Pull)> {
    let pull = github.pull(number)?;
    if !repo.has_commit(&pull.head_sha) {
        // Only the objects are fetched: no branch, no tag.
        let fetched = repo.fetch(&format!("pull/{number}/head"));
        repo.cancel.check()?;
        if !repo.has_commit(&pull.head_sha) {
            let why = match fetched {
                Err(e) => format!("{e:#}"),
                Ok(()) => "its last commit was not among them; it may just have been pushed".to_string(),
            };
            bail!("the commits of pull request #{number} could not be fetched: {why}");
        }
    }
    if !repo.has_commit(&pull.base_sha) {
        let fetched = repo.fetch(&pull.base_sha).or_else(|_| repo.fetch(&pull.base));
        repo.cancel.check()?;
        if !repo.has_commit(&pull.base_sha) {
            let why = fetched.err().map_or_else(String::new, |e| format!(": {e:#}"));
            bail!("the base of pull request #{number} could not be fetched{why}");
        }
    }
    let Some(mut base) = repo.merge_base(&pull.base_sha, &pull.head_sha)? else {
        bail!("pull request #{number} has no commit in common with {}", pull.base);
    };
    // After a merge the base may hold the change already; what it was before
    // the merge is the first parent of the merge commit.
    if base == pull.head_sha {
        let merge = pull.merge_commit.as_deref().filter(|m| repo.has_commit(m));
        if let Some(before) = merge.and_then(|m| repo.first_parent(m).ok().flatten()) {
            base = repo.merge_base(&before, &pull.head_sha)?.unwrap_or(base);
        }
    }
    let merged = pull.state == "MERGED";
    let resolved = Resolved {
        title: format!("#{number} {}", one_line(&pull.title, 200)),
        merged,
        scope: Scope {
            base,
            head: pull.head_sha.clone(),
            head_commit: pull.head_sha.clone(),
            merge_commit: pull.merge_commit.clone().filter(|_| merged),
            base_name: pull.base.clone(),
            head_name: pull.head.clone(),
            uncommitted: 0,
        },
    };
    Ok((resolved, pull))
}

/// A quick check of a target before its review starts, so that a mistake is
/// answered at once. Returns what the review is called until it is resolved.
pub(crate) fn precheck(project: &ProjectInfo, target: &Target) -> Result<String> {
    let repo = Repo::new(&project.root, Cancel::default());
    Ok(match target {
        Target::Pr { number: 0 } => bail!("a pull request has a number"),
        Target::Pr { number } => format!("#{number}"),
        Target::Branches { base, head } => {
            repo.resolve(base)?;
            repo.resolve(head)?;
            format!("{head} into {base}")
        }
        Target::Commits { base, head } => {
            let base = commits_base(&repo, base)?;
            commits_title(&repo, &base, &repo.resolve(head)?)?
        }
        Target::Worktree { path } => folder_name(&worktree(project, path)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::support::{git, repository};

    fn project(root: &Path) -> ProjectInfo {
        ProjectInfo {
            id: "p".into(),
            name: "p".into(),
            root: root.to_path_buf(),
            git: true,
            default_branch: Some(("main".into(), "main".into())),
            worktrees: vec![root.to_path_buf()],
        }
    }

    fn commits(base: &str, head: &str) -> Target {
        Target::Commits {
            base: base.into(),
            head: head.into(),
        }
    }

    #[test]
    fn branches_start_at_their_merge_base_and_commits_do_not() {
        let dir = repository(&[("a.txt", "1\n")]);
        let root = dir.path();
        let start = git(root, &["rev-parse", "HEAD"]);
        git(root, &["checkout", "-qb", "feat/x"]);
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "b"]);
        git(root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("a.txt"), "2\n").unwrap();
        git(root, &["commit", "-qam", "a"]);
        let repo = Repo::new(root, Cancel::default());
        let target = Target::Branches {
            base: "main".into(),
            head: "feat/x".into(),
        };
        let found = local(&repo, &project(root), &target).unwrap();
        assert_eq!((found.scope.base.as_str(), found.merged), (start.as_str(), false));
        assert_eq!(repo.changes(&found.scope.base, &found.scope.head).unwrap().len(), 1);
        let found = local(&repo, &project(root), &commits("main", "feat/x")).unwrap();
        assert_eq!(repo.changes(&found.scope.base, &found.scope.head).unwrap().len(), 2);
        let main = git(root, &["rev-parse", "main"]);
        assert!(local(&repo, &project(root), &commits(&start, &main)).unwrap().merged);
    }

    #[test]
    fn one_caret_after_the_base_of_commits_means_its_first_parent() {
        let dir = repository(&[("a.txt", "1\n")]);
        let root = dir.path();
        let first = git(root, &["rev-parse", "HEAD"]);
        git(root, &["checkout", "-qb", "side"]);
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "side"]);
        git(root, &["checkout", "-q", "main"]);
        git(root, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
        let merge = git(root, &["rev-parse", "HEAD"]);
        let repo = Repo::new(root, Cancel::default());
        let project = project(root);

        let found = local(&repo, &project, &commits(&format!("{merge}^"), &merge)).unwrap();
        assert_eq!(found.scope.base, first);
        assert_eq!(found.title, format!("{} Merge side", &merge[..8]));
        // A root commit is compared with no files at all.
        let found = local(&repo, &project, &commits(&format!("{first}^"), &first)).unwrap();
        let changes = repo.changes(&found.scope.base, &found.scope.head).unwrap();
        assert_eq!((changes.len(), changes[0].status), (1, 'A'));
        assert_eq!(
            repo.diff(&found.scope.base, &found.scope.head, &changes[0], 3)
                .unwrap()
                .len(),
            2
        );
        assert!(precheck(&project, &commits(&format!("{first}^"), &first)).is_ok());

        // Only one, only there, and only at the end.
        for (base, head) in [
            (format!("{merge}^^"), merge.clone()),
            (format!("{merge}^2"), merge.clone()),
            (format!("^{merge}"), merge.clone()),
            (format!("{merge}~1"), merge.clone()),
            ("^".to_string(), merge.clone()),
            ("--all^".to_string(), merge.clone()),
            (first.clone(), format!("{merge}^")),
        ] {
            assert!(precheck(&project, &commits(&base, &head)).is_err(), "{base} {head}");
        }
        let branches = Target::Branches {
            base: "main^".into(),
            head: "side".into(),
        };
        assert!(precheck(&project, &branches).is_err());
    }

    #[test]
    fn the_edge_of_a_shallow_clone_is_not_a_root_commit() {
        let dir = repository(&[("a.txt", "1\n")]);
        std::fs::write(dir.path().join("a.txt"), "2\n").unwrap();
        git(dir.path(), &["commit", "-qam", "two"]);
        let place = tempfile::tempdir().unwrap();
        let clone = place.path().join("clone");
        let from = format!("file://{}", dir.path().display());
        git(
            place.path(),
            &["clone", "-q", "--depth", "1", &from, clone.to_str().unwrap()],
        );
        let head = git(&clone, &["rev-parse", "HEAD"]);
        let refused = precheck(&project(&clone), &commits(&format!("{head}^"), &head)).unwrap_err();
        assert!(refused.to_string().contains("shallow"), "{refused}");
    }

    #[test]
    fn a_worktree_must_be_one_of_the_project() {
        let dir = repository(&[("a.txt", "1\n")]);
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("new.txt"), "x\n").unwrap();
        let repo = Repo::new(&root, Cancel::default());
        let at = |path: &str| Target::Worktree { path: path.into() };
        let found = local(&repo, &project(&root), &at(root.to_str().unwrap())).unwrap();
        assert_eq!(found.scope.uncommitted, 1);
        assert_ne!(found.scope.head, found.scope.head_commit);
        for outside in ["/", "/etc", "..", root.parent().unwrap().to_str().unwrap()] {
            assert!(local(&repo, &project(&root), &at(outside)).is_err(), "{outside}");
            assert!(precheck(&project(&root), &at(outside)).is_err(), "{outside}");
        }
    }

    #[test]
    fn a_mistake_is_found_before_the_review_starts() {
        let dir = repository(&[("a.txt", "1\n")]);
        let project = project(dir.path());
        for (base, head) in [
            ("main", "nothing"),
            ("--all", "main"),
            ("main", "-x"),
            ("main..main", "main"),
        ] {
            let target = Target::Branches {
                base: base.into(),
                head: head.into(),
            };
            assert!(precheck(&project, &target).is_err(), "{base} {head}");
        }
        assert!(precheck(&project, &Target::Pr { number: 0 }).is_err());
    }
}
