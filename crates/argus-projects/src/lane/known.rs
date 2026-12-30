//! Looks at commits: where the branches of the copies stand, when commits were made, and whether a
//! commit that another computer names is one that the workspace has or this person's own.

use super::{ask, told, LOOK};
use crate::bundle::is_commit_id;
use crate::git;
use anyhow::{bail, Result};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;

/// Commits one look goes through. More than that is no branch somebody made in a workspace.
const MOST: usize = 50_000;

/// The commit each of these local branches is at. One that is not there is left out. One git for
/// all of them, and nothing of a folder is read.
pub fn heads_of(repository: &Path, branches: &[String]) -> Result<BTreeMap<String, String>> {
    if branches.is_empty() {
        return Ok(BTreeMap::new());
    }
    let names = names_of(branches);
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)"];
    args.extend(names.iter().map(String::as_str));
    Ok(heads_in(&told(repository, &args)?, branches))
}

/// The refs of these local branches.
pub(super) fn names_of(branches: &[String]) -> Vec<String> {
    branches.iter().map(|name| format!("refs/heads/{name}")).collect()
}

/// Where a list of refs says that they are.
pub(super) fn heads_in(listed: &str, branches: &[String]) -> BTreeMap<String, String> {
    let rows = listed.lines().filter_map(|row| row.split_once(' '));
    let heads = rows.filter_map(|(commit, name)| {
        let branch = name.strip_prefix("refs/heads/")?;
        // A name also finds what lies below it: `a` and `a/b`.
        branches
            .iter()
            .any(|asked| asked == branch)
            .then(|| (branch.to_string(), commit.to_string()))
    });
    heads.collect()
}

/// When each of `commits` was made, in Unix seconds. An error when one of them is not here.
pub fn dates(repository: &Path, commits: &[String]) -> Result<BTreeMap<String, i64>> {
    if commits.is_empty() {
        return Ok(BTreeMap::new());
    }
    if !commits.iter().all(|commit| is_commit_id(commit)) {
        bail!("that is no commit id");
    }
    let mut args = vec!["log", "--no-walk=unsorted", "--format=%H %ct"];
    args.extend(commits.iter().map(String::as_str));
    args.push("--");
    let listed = told(repository, &args)?;
    let rows = listed.lines().filter_map(|row| row.split_once(' '));
    Ok(rows
        .filter_map(|(commit, at)| Some((commit.to_string(), at.parse().ok()?)))
        .collect())
}

/// The last commit that `a` and `b` both have. `None`: they have nothing in common.
pub fn meets(repository: &Path, a: &str, b: &str) -> Result<Option<String>> {
    if !is_commit_id(a) || !is_commit_id(b) {
        bail!("that is no commit id");
    }
    let found = ask(repository, &["merge-base", a, b])?;
    let found = String::from_utf8_lossy(&found.stdout).trim().to_string();
    Ok(Some(found).filter(|id| is_commit_id(id)))
}

/// Whether `commit` is here and the members of `workspace` have it or can have it from somewhere
/// else: it is on the default branch, on a branch of a remote, or in one of the workspace's own
/// branches. Without a remote it is the local default branch. `given` are commits that this person
/// gave the members in another way: those and their histories are theirs too.
pub fn shared(repository: &Path, workspace: &str, commit: &str, given: &[String]) -> Result<bool> {
    let look = Look::at(repository, workspace, commit, given, &[])?;
    Ok(super::has(repository, commit) && look.beyond(&[commit], 1)?.is_empty())
}

/// Whether the history of `commit` has a commit that is only this person's: on a branch, a tag, a
/// stash or another ref that the members of `workspace` do not have, or on one that is gone but
/// still in the history that git keeps of each branch.
///
/// Another computer can name such a commit without having it: the ids of the checked out ones are
/// told to the members, and a new commit can be made on top of one that is not there. Git finds
/// the parent among the owner's own objects and is content. Taken into a shared branch it would
/// go out to everybody with the next bundle. So this is asked for every commit that comes from
/// outside, before a ref is there: after that nothing says any more that it came from outside.
///
/// `given` as for [`shared`]. `env` are variables that let git see the commit when it is not among the objects here.
pub fn only_mine(
    repository: &Path,
    workspace: &str,
    commit: &str,
    given: &[String],
    env: &[(&str, &OsStr)],
) -> Result<bool> {
    let look = Look::at(repository, workspace, commit, given, env)?;
    let new = look.beyond(&[commit], MOST)?;
    if new.is_empty() {
        return Ok(false);
    }
    if new.len() >= MOST {
        return Ok(true);
    }
    let own: HashSet<String> = look.beyond(&["--all", "--reflog"], MOST)?.into_iter().collect();
    Ok(own.len() >= MOST || new.iter().any(|id| own.contains(id)))
}

/// What the members have, for looks at what is beyond it.
struct Look<'a> {
    repository: &'a Path,
    env: &'a [(&'a str, &'a OsStr)],
    shared: Vec<String>,
}

impl Look<'_> {
    fn at<'a>(
        repository: &'a Path,
        workspace: &str,
        commit: &str,
        given: &[String],
        env: &'a [(&'a str, &'a OsStr)],
    ) -> Result<Look<'a>> {
        if !is_commit_id(commit) {
            bail!("that is no commit id");
        }
        if !super::is_id(workspace, "w_") {
            bail!("that is no workspace");
        }
        let mut shared = vec!["--not".to_string(), "--remotes".to_string()];
        shared.push(format!("--glob={}{workspace}/*", super::WORKSPACE_REFS));
        // What a member gave as in 0.8.0.
        shared.push("--glob=refs/argus/team/*".to_string());
        // One that is not in this repository is left out by git.
        shared.extend(given.iter().filter(|commit| is_commit_id(commit)).cloned());
        // The local one only without a remote: else it can have commits nobody pushed.
        if told(repository, &["remote"])?.is_empty() {
            shared.extend(git::default_branch(&git::refs(repository)).map(|(_, name)| name));
        }
        Ok(Look {
            repository,
            env,
            shared,
        })
    }

    /// The commits of `what` and their histories that the members do not have, at most `most`.
    fn beyond(&self, what: &[&str], most: usize) -> Result<Vec<String>> {
        let most = format!("--max-count={most}");
        let mut args = vec!["rev-list", "--ignore-missing", &most];
        args.extend(what);
        args.extend(self.shared.iter().map(String::as_str));
        args.push("--");
        let said = git::output_from(self.repository, &args, self.env, Stdio::null(), LOOK)?;
        let listed = said.good(&args)?;
        Ok(String::from_utf8_lossy(&listed).lines().map(str::to_string).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(dir)
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args);
        for (name, value) in [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "Bat"),
            ("GIT_AUTHOR_EMAIL", "bat@example.com"),
            ("GIT_COMMITTER_NAME", "Bat"),
            ("GIT_COMMITTER_EMAIL", "bat@example.com"),
            ("GIT_COMMITTER_DATE", "1700000000 +0000"),
        ] {
            command.env(name, value);
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, name: &str) -> String {
        std::fs::write(dir.join(name), name).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-qm", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn repository() -> (tempfile::TempDir, PathBuf, String) {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("cart-demo");
        std::fs::create_dir(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let first = commit(&dir, "a.txt");
        (home, dir, first)
    }

    #[test]
    fn the_branches_of_copies_and_the_dates_of_commits_are_read_at_once() {
        let (_home, dir, first) = repository();
        git(&dir, &["branch", "argus/fix-login"]);
        git(&dir, &["branch", "argus/fix-login-agent/x"]);
        let asked = ["argus/fix-login", "argus/fix-login-agent", "argus/gone"].map(String::from);
        let heads = heads_of(&dir, &asked).unwrap();
        assert_eq!(heads, BTreeMap::from([("argus/fix-login".to_string(), first.clone())]));
        assert_eq!(heads_of(&dir, &[]).unwrap(), BTreeMap::new());
        let dates_ = dates(&dir, std::slice::from_ref(&first)).unwrap();
        assert_eq!(dates_, BTreeMap::from([(first, 1_700_000_000)]));
        assert!(dates(&dir, &["f".repeat(40)]).is_err());
        assert!(dates(&dir, &["--all".to_string()]).is_err());
    }

    #[test]
    fn a_commit_that_only_this_person_has_is_found_also_under_another_one() {
        let (_home, dir, first) = repository();
        let mine = |commit: &str| only_mine(&dir, "w_1", commit, &[], &[]).unwrap();
        let shared = |commit: &str| shared(&dir, "w_1", commit, &[]).unwrap();
        assert!(!mine(&first), "the default branch is everybody's");
        assert!(shared(&first));
        git(&dir, &["checkout", "-qb", "diary"]);
        let private = commit(&dir, "diary.txt");
        assert!(mine(&private) && !shared(&private));
        // Somebody who knows only its id makes a commit on top of it.
        let tree = git(&dir, &["rev-parse", "main^{tree}"]);
        let on_top = git(&dir, &["commit-tree", &tree, "-p", &private, "-m", "x"]);
        assert!(mine(&on_top) && !shared(&on_top));
        // Once a ref of the workspace has it, it is the workspace's.
        let name = "refs/argus/ws/w_1/b_1/open/aaaaaaaaaaaaaaaa/x";
        git(&dir, &["update-ref", name, &on_top]);
        assert!(!mine(&on_top) && shared(&on_top));
        git(&dir, &["update-ref", "-d", name]);
        // Thrown away it still lies in the repository.
        git(&dir, &["checkout", "-q", "main"]);
        git(&dir, &["branch", "-qD", "diary"]);
        assert!(mine(&on_top));
        // One that comes from somebody else and that nobody has here is nobody's secret.
        let other = git(&dir, &["commit-tree", &tree, "-p", &first, "-m", "y"]);
        assert!(!mine(&other));
        assert!(!shared(&"f".repeat(40)));
        assert!(only_mine(&dir, "w_1", "main", &[], &[]).is_err());
        assert!(only_mine(&dir, "w_1/../w_2", &first, &[], &[]).is_err());
    }

    #[test]
    fn what_another_workspace_has_is_not_this_ones() {
        let (_home, dir, first) = repository();
        let tree = git(&dir, &["rev-parse", "main^{tree}"]);
        let theirs = git(&dir, &["commit-tree", &tree, "-p", &first, "-m", "x"]);
        git(&dir, &["update-ref", "refs/argus/ws/w_2/b_1/line", &theirs]);
        assert!(!shared(&dir, "w_1", &theirs, &[]).unwrap());
        assert!(only_mine(&dir, "w_1", &theirs, &[], &[]).unwrap());
        // Unless this person gave it to the members in another way. An id from elsewhere is no harm.
        let given = [theirs.clone(), "f".repeat(40)];
        assert!(!only_mine(&dir, "w_1", &theirs, &given, &[]).unwrap());
        assert!(shared(&dir, "w_1", &theirs, &given).unwrap());
        assert!(shared(&dir, "w_2", &theirs, &[]).unwrap());
    }

    #[test]
    fn with_a_remote_its_branches_are_everybodys_and_the_local_ones_are_not() {
        let (_home, dir, first) = repository();
        git(&dir, &["update-ref", "refs/remotes/origin/main", &first]);
        let ahead = commit(&dir, "b.txt");
        assert!(
            only_mine(&dir, "w_1", &ahead, &[], &[]).unwrap(),
            "main has a commit nobody pushed"
        );
        git(&dir, &["update-ref", "refs/remotes/origin/feature", &ahead]);
        assert!(!only_mine(&dir, "w_1", &ahead, &[], &[]).unwrap());
        assert!(shared(&dir, "w_1", &ahead, &[]).unwrap());
    }
}
