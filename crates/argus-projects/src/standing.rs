//! How a worktree stands, for what is told to other people of it.

use crate::place::Place;
use crate::quiet::Quiet;
use anyhow::Result;
use std::path::Path;
use std::time::Duration;

/// For calls that only look.
const LOOK: Duration = Duration::from_secs(10);

/// What is checked out in a worktree and what is changed in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// `None` when no branch is checked out.
    pub branch: Option<String>,
    /// The last commit, `None` before the first one.
    pub head: Option<String>,
    /// The files with changes that no commit has, new ones among them. A renamed file is listed
    /// under its new name and its old one.
    pub changed: Vec<String>,
    /// Those of them that git knows already.
    pub tracked: Vec<String>,
}

/// Look at the worktree `folder` of the repository in `root`. An error when the repository has no
/// note of it, and when the file `.git` in it leads somewhere else: whoever works there can write
/// it, and the names of files in another folder of the user's would be told as if they were
/// changed here.
pub fn standing(root: &Path, folder: &Path) -> Result<Standing> {
    let git = Quiet::for_a_look(&Place::for_a_look(root, folder)?, LOOK)?;
    let status = git.status(&["--no-renames", "--untracked-files=all"])?;
    let is_known = status.entries.iter().map(|entry| !entry.starts_with(b"?? "));
    let tracked = status.changed.iter().zip(is_known).filter(|(_, known)| *known);
    Ok(Standing {
        tracked: tracked.map(|(path, _)| path.clone()).collect(),
        branch: status.branch,
        head: status.oid,
        changed: status.changed,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::git;

    #[test]
    fn a_worktree_is_looked_at_only_where_its_repository_says_that_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
        let run = |dir: &Path, args: &[&str]| git::run(dir, &[&me, args].concat()).unwrap();
        let (repo, own, copy) = (root.join("cart-demo"), root.join("diary"), root.join("copy"));
        for repo in [&repo, &own] {
            run(&root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        }
        let empty = standing(&repo, &repo).unwrap();
        assert_eq!((empty.branch.as_deref(), &empty.head), (Some("main"), &None));
        for (repo, file) in [(&repo, "cart.py"), (&own, "monday.txt")] {
            std::fs::write(repo.join(file), "one\n").unwrap();
            run(repo, &["add", file]);
            run(repo, &["commit", "-q", "-m", "First"]);
        }
        run(&repo, &["worktree", "add", "-q", "-b", "fix", copy.to_str().unwrap()]);
        git::copies::watch(&copy);
        std::fs::write(copy.join("cart.py"), "two\n").unwrap();
        std::fs::write(copy.join("new.py"), "new\n").unwrap();
        let before = git::copies::started();
        let seen = standing(&repo, &copy).unwrap();
        assert!(git::copies::started() - before <= 3, "it is asked every few seconds");
        assert_eq!(seen.branch.as_deref(), Some("fix"));
        assert_eq!(seen.head, standing(&repo, &repo).unwrap().head);
        assert_eq!((seen.changed.len(), seen.tracked), (2, vec!["cart.py".to_string()]));

        // Who works in the copy points it to a folder of the user's.
        std::fs::write(copy.join(".git"), format!("gitdir: {}\n", own.join(".git").display())).unwrap();
        let why = standing(&repo, &copy).unwrap_err().to_string();
        assert!(why.contains("somebody changed the file .git"), "{why}");
        assert!(standing(&repo, &own).is_err() && standing(&repo, &root).is_err());
    }
}
