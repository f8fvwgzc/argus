//! Git state of the indexed root: the commit an index run belongs to, and the
//! files that differ from that commit.

use crate::checkout::submodules;
use crate::SKIP_DIRS;
use anyhow::{Context, Result};
use git2::{ErrorCode, IndexEntry, Repository, Status, StatusOptions};
use rayon::prelude::*;
use std::path::Path;

/// The repository that contains `root`, or `None` when there is none.
fn discover(root: &Path) -> Result<Option<Repository>> {
    match Repository::discover(root) {
        Ok(repo) => Ok(Some(repo)),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("open git repository at {}", root.display())),
    }
}

/// A checkout with files below some root: the one that holds the root, or a submodule.
struct Checkout {
    repo: Repository,
    /// What the paths of git that are below the root start with.
    inside: String,
    /// What stands in front of the rest of them, seen from the root.
    before: String,
}

impl Checkout {
    /// A path as git writes it, relative to the root. `None` for one that is not below it.
    fn seen_from_root(&self, path: &[u8]) -> Option<String> {
        let path = String::from_utf8_lossy(path);
        path.strip_prefix(&self.inside)
            .map(|rest| format!("{}{rest}", self.before))
    }

    /// The files below the root that are not what `HEAD` has, relative to the root.
    fn changed(&self) -> Result<Vec<String>> {
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .include_ignored(false)
            // Each is a checkout of its own here.
            .exclude_submodules(true);
        let statuses = self.repo.statuses(Some(&mut opts)).context("git status")?;
        let differs = statuses.iter().filter(|entry| entry.status().intersects(changed()));
        Ok(differs
            .filter_map(|entry| self.seen_from_root(entry.path_bytes()))
            .collect())
    }
}

/// The checkout that holds `root`, and the submodules below `root` that a scan goes to.
/// Empty outside a git repository, and for one without working files.
fn checkouts(root: &Path) -> Result<Vec<Checkout>> {
    let Some(repo) = discover(root)? else {
        return Ok(Vec::new());
    };
    let Some(top) = repo.workdir().map(Path::to_path_buf) else {
        return Ok(Vec::new());
    };
    let inside = root_prefix(root, &top)?;
    let mut all = vec![Checkout {
        repo,
        inside,
        before: String::new(),
    }];
    for submodule in submodules(&top.canonicalize()?) {
        // One that git cannot open is as if it was not checked out.
        let (Ok(before), Ok(repo)) = (root_prefix(&submodule, root), Repository::open(&submodule)) else {
            continue;
        };
        if before.split('/').any(|f| f.starts_with('.') || SKIP_DIRS.contains(&f)) {
            continue;
        }
        all.push(Checkout {
            repo,
            inside: String::new(),
            before,
        });
    }
    Ok(all)
}

/// The files below `root` that git tracks, also those of submodules, relative to `root`. A
/// link is not among them. Empty where git has nothing to say.
pub(crate) fn tracked_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for checkout in checkouts(root).unwrap_or_default() {
        let Ok(index) = checkout.repo.index() else { continue };
        let tracked = index.iter().filter(is_file);
        files.extend(tracked.filter_map(|entry| checkout.seen_from_root(&entry.path)));
    }
    files
}

/// True when git tracks the file at `path`, or a file in the folder there.
pub(crate) fn tracks(path: &Path) -> bool {
    let tracked = || {
        let path = path.canonicalize().ok()?;
        let repo = discover(path.parent()?).ok()??;
        let inside = root_prefix(&path, repo.workdir()?).ok()?;
        let index = repo.index().ok()?;
        let entry = index.get_path(Path::new(inside.strip_suffix('/')?), 0);
        Some(entry.is_some_and(|entry| is_file(&entry)) || index.find_prefix(inside).is_ok())
    };
    tracked().unwrap_or(false)
}

/// Not a link, and not a submodule.
fn is_file(entry: &IndexEntry) -> bool {
    entry.mode & 0o170000 == 0o100000
}

/// Id of the commit `HEAD` points at. `None` outside a git repository and in a
/// repository that has no commit yet.
pub fn head_commit(root: &Path) -> Option<String> {
    head_of(&discover(root).ok()??)
}

fn head_of(repo: &Repository) -> Option<String> {
    let commit = repo.head().ok()?.peel_to_commit().ok()?;
    Some(commit.id().to_string())
}

/// Paths under `root` that differ from `HEAD`: modified, added, deleted and
/// untracked files, staged or not, also those of submodules. Ignored files are left
/// out. Paths are relative to `root` with forward slashes and sorted; `root` may be a
/// subdirectory of the repository. Outside a git repository the result is empty.
pub fn changed_files(root: &Path) -> Result<Vec<String>> {
    Ok(look(root)?.changed)
}

/// What git says about the files below a root. When it says the same at another moment,
/// only a file of `changed` can have other bytes than then.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// `HEAD` of the repository, and of each submodule below the root. "" for one
    /// without a commit. Empty outside a git repository.
    pub heads: Vec<String>,
    /// See [`changed_files`].
    pub changed: Vec<String>,
}

/// One look at the repository that holds `root` and at its submodules, all at once.
pub fn look(root: &Path) -> Result<State> {
    let looked: Result<Vec<_>> = checkouts(root)?
        .into_par_iter()
        .map(|checkout| Ok((head_of(&checkout.repo).unwrap_or_default(), checkout.changed()?)))
        .collect();
    let (heads, changed): (Vec<_>, Vec<_>) = looked?.into_iter().unzip();
    let mut changed: Vec<String> = changed.into_iter().flatten().collect();
    changed.sort();
    changed.dedup();
    Ok(State { heads, changed })
}

/// Every status that means "the file is not what `HEAD` has".
fn changed() -> Status {
    Status::INDEX_NEW
        | Status::INDEX_MODIFIED
        | Status::INDEX_DELETED
        | Status::INDEX_RENAMED
        | Status::INDEX_TYPECHANGE
        | Status::WT_NEW
        | Status::WT_MODIFIED
        | Status::WT_DELETED
        | Status::WT_RENAMED
        | Status::WT_TYPECHANGE
        | Status::CONFLICTED
}

/// `root` relative to the working directory, as the prefix git paths under it
/// start with: `""` for the working directory itself, `"services/api/"` below it.
fn root_prefix(root: &Path, workdir: &Path) -> Result<String> {
    // Both are made canonical so a symlinked temp directory compares equal.
    let root = root.canonicalize().context("root path")?;
    let workdir = workdir.canonicalize().context("git working directory")?;
    let rel = root
        .strip_prefix(&workdir)
        .context("root is outside the git working directory")?;
    let mut prefix = rel.to_string_lossy().replace('\\', "/");
    if !prefix.is_empty() {
        prefix.push('/');
    }
    Ok(prefix)
}

/// One commit of the repository's history.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitInfo {
    pub sha: String,
    /// Unix seconds.
    pub time: i64,
    /// First line of the message.
    pub subject: String,
    /// Paths it changed under `root`, relative to `root`.
    pub files: Vec<String>,
    /// More than one parent: a merge, usually a merged pull request.
    pub merge: bool,
}

/// The newest `limit` commits reachable from HEAD, newest first, with the
/// files each changed (against its first parent). Commits that change nothing
/// under `root` are left out. Empty outside a repository or before the first commit.
pub fn recent_commits(root: &Path, limit: usize) -> Result<Vec<CommitInfo>> {
    let Some(repo) = discover(root)? else {
        return Ok(Vec::new());
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(Vec::new());
    };
    let prefix = root_prefix(root, workdir)?;
    let mut walk = repo.revwalk()?;
    if walk.push_head().is_err() {
        return Ok(Vec::new());
    }
    walk.set_sorting(git2::Sort::TIME)?;
    let mut out = Vec::new();
    for oid in walk.take(limit * 4) {
        if out.len() >= limit {
            break;
        }
        let commit = repo.find_commit(oid?)?;
        let tree = commit.tree()?;
        let parent_tree = commit.parent(0).ok().map(|p| p.tree()).transpose()?;
        let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
        let mut files: Vec<String> = diff
            .deltas()
            .filter_map(|d| {
                d.new_file()
                    .path()
                    .or_else(|| d.old_file().path())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            })
            .filter_map(|p| p.strip_prefix(&prefix).map(str::to_string))
            .collect();
        files.sort();
        files.dedup();
        if files.is_empty() {
            continue;
        }
        out.push(CommitInfo {
            sha: commit.id().to_string(),
            time: commit.time().seconds(),
            subject: commit
                .summary_bytes()
                .map(|b| String::from_utf8_lossy(b).to_string())
                .unwrap_or_default(),
            files,
            merge: commit.parent_count() > 1,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// Stages everything and commits it.
    fn commit_all(repo: &Repository, message: &str) -> git2::Oid {
        let mut index = repo.index().unwrap();
        index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
        // add_all does not drop files that were deleted from the working directory.
        index.update_all(["*"], None).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents).unwrap()
    }

    #[test]
    fn outside_a_repository_there_is_no_commit_and_no_change() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a.py", "x = 1\n");
        assert_eq!(head_commit(dir.path()), None);
        assert_eq!(changed_files(dir.path()).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_repository_without_commits_has_no_head_but_lists_its_files() {
        let dir = tempfile::tempdir().unwrap();
        Repository::init(dir.path()).unwrap();
        write(dir.path(), "a.py", "x = 1\n");
        assert_eq!(head_commit(dir.path()), None);
        assert_eq!(changed_files(dir.path()).unwrap(), vec!["a.py"]);
    }

    #[test]
    fn changed_files_lists_modified_added_deleted_and_untracked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let repo = Repository::init(root).unwrap();
        write(root, ".gitignore", "*.log\nignored_dir/\n");
        write(root, "api/kept.py", "x = 1\n");
        write(root, "api/modified.py", "x = 1\n");
        write(root, "api/deleted.py", "x = 1\n");
        write(root, "web/staged_change.ts", "let x = 1;\n");
        let first = commit_all(&repo, "first");

        assert_eq!(head_commit(root), Some(first.to_string()));
        assert_eq!(changed_files(root).unwrap(), Vec::<String>::new());

        write(root, "api/modified.py", "x = 2\n");
        fs::remove_file(root.join("api/deleted.py")).unwrap();
        write(root, "api/untracked.py", "y = 1\n");
        write(root, "api/new/deep/untracked.py", "y = 1\n");
        write(root, "api/debug.log", "noise\n");
        write(root, "ignored_dir/skipped.py", "y = 1\n");
        // Staged, not committed: one new file and one edit.
        write(root, "web/added.ts", "let y = 1;\n");
        write(root, "web/staged_change.ts", "let x = 2;\n");
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("web/added.ts")).unwrap();
        index.add_path(Path::new("web/staged_change.ts")).unwrap();
        index.write().unwrap();

        assert_eq!(
            changed_files(root).unwrap(),
            vec![
                "api/deleted.py",
                "api/modified.py",
                "api/new/deep/untracked.py",
                "api/untracked.py",
                "web/added.ts",
                "web/staged_change.ts",
            ]
        );
        // Nothing was committed, so HEAD has not moved.
        assert_eq!(head_commit(root), Some(first.to_string()));

        // A subdirectory as root: only its files, relative to it.
        let api = root.join("api");
        assert_eq!(head_commit(&api), Some(first.to_string()));
        assert_eq!(
            changed_files(&api).unwrap(),
            vec!["deleted.py", "modified.py", "new/deep/untracked.py", "untracked.py"]
        );
        assert_eq!(
            changed_files(&root.join("web")).unwrap(),
            vec!["added.ts", "staged_change.ts"]
        );

        // Committing everything clears the list and moves HEAD.
        let second = commit_all(&repo, "second");
        assert_ne!(first, second);
        assert_eq!(head_commit(root), Some(second.to_string()));
        assert_eq!(changed_files(root).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_submodule_is_looked_at_as_a_part_of_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let main = Repository::init(root).unwrap();
        // No scan goes to a hidden folder.
        let submodules = ["libs/shared", ".tools/lint"];
        let mut heads = Vec::new();
        for path in submodules {
            write(root, &format!("{path}/main.py"), "x = 1\n");
            let head = commit_all(&Repository::init(root.join(path)).unwrap(), "first");
            heads.push(head.to_string());
            let mut index = main.index().unwrap();
            index.add_path(Path::new(path)).unwrap();
            index.write().unwrap();
        }
        let named = submodules.map(|path| format!("[submodule \"{path}\"]\n\tpath = {path}\n"));
        write(root, ".gitmodules", &named.concat());
        heads.insert(0, commit_all(&main, "first").to_string());
        heads.truncate(2);
        let seen = |changed: &[&str]| State {
            heads: heads.clone(),
            changed: changed.iter().map(|file| file.to_string()).collect(),
        };
        assert_eq!(look(root).unwrap(), seen(&[]));

        write(root, "app.py", "x = 1\n");
        for path in submodules {
            write(root, &format!("{path}/main.py"), "x = 2\n");
            write(root, &format!("{path}/new.py"), "x = 1\n");
        }
        assert_eq!(
            look(root).unwrap(),
            seen(&["app.py", "libs/shared/main.py", "libs/shared/new.py"])
        );
        let libs = root.join("libs");
        assert_eq!(look(&libs).unwrap(), seen(&["shared/main.py", "shared/new.py"]));
        assert_eq!(changed_files(&libs.join("shared")).unwrap(), ["main.py", "new.py"]);
    }
}
