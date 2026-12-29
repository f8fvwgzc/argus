//! The few looks at a repository this crate takes itself: its first commit, whether it has
//! a commit, its worktrees as presence tells them, and the free room of a disk. Every git
//! here only reads. An id from another computer is checked before git sees it.

use crate::host::{Worktree, CHANGED_FILES};
use crate::text::clean_path;
use argus_core::process::{own_group, Collected};
use argus_core::programs::clean_env;
use argus_projects::bundle::is_commit_id;
use argus_projects::ProjectInfo;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_secs(5);
/// For the walk to the first commit of a long history.
const WALK: Duration = Duration::from_secs(30);

/// `git -C dir args`, read-only: no hook, no prompt, no program the settings name. The
/// text it printed when it ended well inside `limit`.
fn git(dir: &Path, args: &[&str], limit: Duration) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("--no-optional-locks")
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    clean_env(&mut command);
    own_group(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let printed = Collected::of(child.stdout.take(), 4 * 1024 * 1024);
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let text = String::from_utf8(printed.bytes()).ok()?;
    status.success().then(|| text.trim().to_string())
}

/// The first commit of the repository in `root`: the one its history began with. With
/// several beginnings, the one with the lowest id, so that every clone names the same.
pub fn root_commit(root: &Path) -> Option<String> {
    let listed = git(root, &["rev-list", "--max-parents=0", "HEAD"], WALK)?;
    listed.lines().filter(|id| is_commit_id(id)).min().map(str::to_string)
}

/// Whether the history of the repository in `root` has the commit `id`: the checked-out
/// commit builds on it, or the history of one of its branches began with it. A commit
/// that only lies in the repository, with no branch that leads to it, does not count.
pub fn has_commit(root: &Path, id: &str) -> bool {
    if !is_commit_id(id) || git(root, &["cat-file", "-e", &format!("{id}^{{commit}}")], LOOK).is_none() {
        return false;
    }
    if git(root, &["merge-base", "--is-ancestor", id, "HEAD"], WALK).is_some() {
        return true;
    }
    let roots = git(root, &["rev-list", "--max-parents=0", "--all"], WALK).unwrap_or_default();
    roots.lines().any(|root| root == id)
}

/// The commit a ref points to, if it is there.
#[cfg(test)]
pub(crate) fn commit_of(root: &Path, name: &str) -> Option<String> {
    let found = git(
        root,
        &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")],
        LOOK,
    )?;
    is_commit_id(&found).then_some(found)
}

/// The folder of the worktree of the repository in `root` that has the local branch
/// `branch` checked out, if there is one.
pub(crate) fn worktree_on(root: &Path, branch: &str) -> Option<String> {
    let listed = git(root, &["worktree", "list", "--porcelain"], LOOK)?;
    let wanted = format!("branch refs/heads/{branch}");
    let mut folder = None;
    for line in listed.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            folder = Some(path);
        } else if line == wanted {
            return folder.filter(|path| Path::new(path).is_dir()).map(str::to_string);
        }
    }
    None
}

/// The worktrees of `project` as presence tells them: folder name, branch, head, and the
/// names of the files git tracks that differ from the last commit, relative to the
/// repository. Files git does not track yet count in `changed_count` and `dirty` only.
pub fn worktrees_of(project: &ProjectInfo) -> Vec<Worktree> {
    if !project.git {
        return Vec::new();
    }
    let mut out = Vec::new();
    for dir in project.worktrees.iter().take(32) {
        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(branch) = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"], LOOK) else {
            continue;
        };
        let head = git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"], LOOK).unwrap_or_default();
        let mut changed = argus_projects::checkout::changed_files(dir);
        changed.sort();
        changed.dedup();
        let changed_count = changed.len();
        // A file git does not track yet is counted and not named: its name is the choice
        // of whoever made it, an agent too, and nobody clicked to send it.
        let mut tracked = argus_projects::checkout::changed_tracked_files(dir);
        tracked.sort();
        tracked.dedup();
        let changed_files: Vec<String> = tracked
            .iter()
            .filter_map(|path| clean_path(path))
            .take(CHANGED_FILES)
            .collect();
        out.push(Worktree {
            name: name.to_string(),
            // A checkout that is on no branch says `HEAD`.
            branch: if branch == "HEAD" { String::new() } else { branch },
            head: if is_commit_id(&head) { head } else { String::new() },
            dirty: changed_count > 0,
            changed_files,
            changed_count,
        });
    }
    out
}

/// The bytes a user may still write on the disk that holds `dir`.
#[cfg(unix)]
pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is a C string that lives through the call, and `stat` is room for one
    // `statvfs` that the call fills when it returns 0.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    #[allow(clippy::unnecessary_cast)]
    let (blocks, size) = (stat.f_bavail as u64, stat.f_frsize as u64);
    Some(blocks.saturating_mul(size))
}

#[cfg(not(unix))]
pub(crate) fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_says_how_much_room_it_has() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_bytes(dir.path()).unwrap() > 0);
        assert_eq!(free_bytes(&dir.path().join("not/there")), None);
    }

    #[test]
    fn an_id_that_is_no_commit_id_never_reaches_git() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_commit(dir.path(), "--help"));
        assert!(!has_commit(dir.path(), "HEAD"));
        assert_eq!(root_commit(dir.path()), None);
    }
}
