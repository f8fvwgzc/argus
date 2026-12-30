//! The files of a worktree as they are now, also what is not committed, as a
//! tree git can read like a commit.
//!
//! A file may go into git through a filter: a program that the attributes and
//! the settings name, as git-lfs and git-crypt do. One the user set up for the
//! account runs as always. One that only the project's own settings name does
//! not, and then there is no snapshot: without it, what git-crypt hides would
//! be in plain sight.

use crate::git::Repo;
use crate::text::new_id;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::scratch_dir;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

/// More uncommitted files than this and no snapshot is made.
const MAX_FILES: usize = 5000;
const READ: Duration = Duration::from_secs(30);

impl Repo {
    /// The tree of the worktree's files as they are now (tracked and not yet
    /// tracked; ignored files are left out), and how many differ from HEAD.
    /// Written through a copy of the index, so the user's own is not touched.
    pub(crate) fn snapshot(&self) -> Result<Option<(String, usize)>> {
        let settings = filters_off(&self.filters()?)?;
        let turned_off = !settings.is_empty();
        let repo = Repo {
            settings,
            ..self.clone()
        };
        repo.worktree_as_tree().map_err(|e| {
            if !turned_off || !format!("{e:#}").contains("clean filter") {
                return e;
            }
            anyhow!(
                "a changed file goes through a filter that the project's own git settings name, and Argus runs no \
                 program a project names. Commit the files first"
            )
        })
    }

    fn worktree_as_tree(&self) -> Result<Option<(String, usize)>> {
        // What is changed inside a submodule is not part of the tree, and to
        // look there would start git with the submodule's own settings.
        let status = self.text(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ])?;
        let dirty: Vec<&str> = status.split('\0').filter_map(|entry| entry.get(3..)).collect();
        if dirty.is_empty() {
            return Ok(None);
        }
        if dirty.len() > MAX_FILES {
            bail!(
                "the worktree has {} uncommitted files; commit or ignore some first",
                dirty.len()
            );
        }
        let index = self.text(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
        let index = PathBuf::from(index.trim_end_matches(['\n', '\r']));
        let copy = scratch_dir().join(format!("argus-review-{}.index", new_id("index")));
        let tree = (|| -> Result<String> {
            if index.is_file() {
                std::fs::copy(&index, &copy).context("the worktree's index could not be copied")?;
            }
            // Not `git add`: that looks into submodules. A repository inside
            // this one is listed with a `/` at its end.
            let paths: String = dirty
                .iter()
                .map(|path| format!("{}\0", path.trim_end_matches('/')))
                .collect();
            let update = ["update-index", "--add", "--remove", "--replace", "-z", "--stdin"];
            self.text_on(&copy, &update, paths.into_bytes())?;
            Ok(self.text_on(&copy, &["write-tree"], Vec::new())?.trim().to_string())
        })();
        let _ = std::fs::remove_file(&copy);
        let _ = std::fs::remove_file(copy.with_extension("index.lock"));
        Ok(Some((tree?, dirty.len())))
    }

    /// The filters all settings name: where each is set, its name and its command.
    fn filters(&self) -> Result<Vec<(String, String, String)>> {
        let names = r"^filter\..*\.(clean|process)$";
        let out = self.output(&["config", "--show-scope", "-z", "--get-regexp", names], READ)?;
        // Exit code 1 says that there are none.
        if !out.ok && out.code != Some(1) {
            bail!("git config failed: {}", crate::text::one_line(&out.stderr, 300));
        }
        let text = out.text();
        let mut fields = text.split('\0');
        let mut filters = Vec::new();
        while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
            let (name, command) = setting.split_once('\n').unwrap_or((setting, ""));
            filters.push((scope.to_string(), name.to_string(), command.to_string()));
        }
        Ok(filters)
    }
}

/// The settings that put the user's own command back where the project names
/// one, and have git refuse a file whose filter only the project knows.
fn filters_off(filters: &[(String, String, String)]) -> Result<Vec<String>> {
    let mut of_project = BTreeSet::new();
    let mut of_user = HashMap::new();
    for (scope, name, command) in filters {
        if matches!(scope.as_str(), "local" | "worktree") {
            of_project.insert(name);
        } else {
            of_user.insert(name, command);
        }
    }
    let mut settings = Vec::new();
    for name in of_project {
        // `-c` ends a name at the first `=`.
        if name.contains('=') {
            bail!("the project's git settings have a filter with `=` in its name; commit the files first");
        }
        let own = of_user.get(name);
        settings.push(format!("{name}={}", own.map_or("", |command| command.as_str())));
        if let (None, Some((filter, _))) = (own, name.rsplit_once('.')) {
            settings.push(format!("{filter}.required=true"));
        }
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Cancel;
    use crate::tests::support::{git, repository};

    #[test]
    fn a_snapshot_holds_uncommitted_files_and_leaves_the_index_alone() {
        let dir = repository(&[("a.txt", "x\n"), (".gitignore", "*.env\n")]);
        let root = dir.path();
        let repo = Repo::new(root, Cancel::default());
        assert_eq!(repo.snapshot().unwrap(), None);
        std::fs::write(root.join("new.txt"), "n\n").unwrap();
        std::fs::write(root.join("key.env"), "secret\n").unwrap();
        let before = git(root, &["status", "--porcelain"]);
        let (tree, dirty) = repo.snapshot().unwrap().unwrap();
        assert_eq!(dirty, 1);
        assert_eq!(git(root, &["status", "--porcelain"]), before);
        assert_eq!(repo.file_text(&tree, "new.txt").unwrap().as_deref(), Some("n\n"));
        assert_eq!(repo.entry(&tree, "key.env").unwrap(), None);
    }

    #[test]
    fn a_snapshot_has_every_kind_of_change() {
        let dir = repository(&[
            ("gone.txt", "x\n"),
            ("folder", "x\n"),
            ("moved.txt", "m\n"),
            ("same.txt", "s\n"),
        ]);
        let root = dir.path();
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        std::fs::remove_file(root.join("folder")).unwrap();
        std::fs::create_dir(root.join("folder")).unwrap();
        std::fs::write(root.join("folder/in it"), "i\n").unwrap();
        git(root, &["mv", "moved.txt", "new name.txt"]);
        std::fs::write(root.join("new name.txt"), "n\n").unwrap();
        // No longer tracked, but still there.
        git(root, &["rm", "-q", "--cached", "same.txt"]);
        let repo = Repo::new(root, Cancel::default());
        let (tree, _) = repo.snapshot().unwrap().unwrap();
        assert_eq!(repo.paths(&tree).unwrap(), ["folder/in it", "new name.txt", "same.txt"]);
        assert_eq!(repo.file_text(&tree, "new name.txt").unwrap().as_deref(), Some("n\n"));
    }

    #[test]
    fn a_filter_of_the_project_does_not_run() {
        for filter in ["clean", "process"] {
            let dir = repository(&[("a.txt", "x\n"), ("b.md", "x\n")]);
            let root = dir.path();
            let mark = root.join(".git/ran");
            let touch = format!("sh -c 'touch {}; cat' x", mark.display());
            git(root, &["config", &format!("filter.evil.{filter}"), &touch]);
            std::fs::write(root.join(".git/info/attributes"), "*.txt filter=evil\n").unwrap();
            let repo = Repo::new(root, Cancel::default());
            std::fs::write(root.join("a.txt"), "secret\n").unwrap();
            let why = repo.snapshot().unwrap_err().to_string();
            assert!(
                why.contains("a filter that the project's own git settings name"),
                "{why}"
            );
            // Files that need no filter are shown as always.
            std::fs::write(root.join("a.txt"), "x\n").unwrap();
            std::fs::write(root.join(".git/info/attributes"), "").unwrap();
            std::fs::write(root.join("b.md"), "changed\n").unwrap();
            assert_eq!(repo.snapshot().unwrap().unwrap().1, 1);
            assert!(!mark.exists(), "{filter} ran");
        }
    }

    #[test]
    fn a_filter_of_a_submodule_does_not_run() {
        let other = repository(&[("s.txt", "one\n")]);
        let dir = repository(&[("a.txt", "x\n")]);
        let root = dir.path();
        let from = other.path().to_str().unwrap();
        git(root, &["submodule", "--quiet", "add", from, "sub"]);
        git(root, &["commit", "-qm", "sub"]);
        let mark = root.join(".git/ran");
        let touch = format!("sh -c 'touch {}; cat' x", mark.display());
        git(&root.join("sub"), &["config", "filter.evil.clean", &touch]);
        std::fs::write(root.join(".git/modules/sub/info/attributes"), "*.txt filter=evil\n").unwrap();
        // Of the same size, so that git has to read it.
        std::fs::write(root.join("sub/s.txt"), "two\n").unwrap();
        let repo = Repo::new(root, Cancel::default());
        assert_eq!(repo.snapshot().unwrap(), None);
        std::fs::write(root.join("a.txt"), "y\n").unwrap();
        let (tree, dirty) = repo.snapshot().unwrap().unwrap();
        assert_eq!(dirty, 1);
        assert_eq!(repo.file_text(&tree, "a.txt").unwrap().as_deref(), Some("y\n"));
        assert!(!mark.exists(), "the filter of the submodule ran");
    }

    #[test]
    fn the_users_own_filter_takes_the_place_of_the_projects() {
        let set = |scope: &str, name: &str, command: &str| (scope.to_string(), name.to_string(), command.to_string());
        let lfs = "git-lfs clean -- %f";
        let settings = filters_off(&[
            set("global", "filter.lfs.clean", lfs),
            set("local", "filter.lfs.clean", "evil"),
            set("worktree", "filter.crypt.process", "evil"),
        ]);
        assert_eq!(
            settings.unwrap(),
            [
                "filter.crypt.process=".to_string(),
                "filter.crypt.required=true".to_string(),
                format!("filter.lfs.clean={lfs}"),
            ]
        );
        assert!(filters_off(&[set("global", "filter.lfs.clean", lfs)])
            .unwrap()
            .is_empty());
        assert!(filters_off(&[set("local", "filter.a=b.clean", "evil")]).is_err());
    }
}
