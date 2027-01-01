//! The packages of a JavaScript project for a new copy. They are not in the repository, and to load
//! them anew takes minutes. On a Mac a folder can be cloned: it is there at once, takes no room,
//! and what is changed in one is not changed in the other.

use crate::place::Place;
use crate::quiet::Quiet;
use crate::ProjectInfo;
use std::path::Path;
use std::time::Duration;

/// How deep below the main folder the folders are looked for: `apps/web/node_modules`.
const DEPTH: usize = 3;
/// Most folders that are cloned.
const MOST: usize = 100;
const LOCKS: [&str; 6] = [
    "pnpm-lock.yaml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

/// The same for a copy that is there already. What is in it stays.
pub fn clone_later(project: &ProjectInfo, copy: &Path) -> anyhow::Result<()> {
    clone_into(project, &Place::of(&project.root, copy)?);
    Ok(())
}

/// Clone the `node_modules` folders of the project's main folder that fit into the copy: where the
/// lock file that says what is in them is the same in both. One that cannot be cloned is left out,
/// as somebody can load it.
pub(super) fn clone_into(project: &ProjectInfo, place: &Place) {
    let mut found = Vec::new();
    look_in(&project.root, Path::new(""), None, DEPTH, &mut |dir, lock| {
        let same = |lock: &std::path::PathBuf| {
            let read = |root: &Path| std::fs::read(root.join(lock)).ok();
            read(&place.folder).is_some_and(|text| read(&project.root) == Some(text))
        };
        if place.folder.join(dir).is_dir() && lock.is_some_and(same) {
            found.push(dir.join("node_modules"));
        }
    });
    found.truncate(MOST);
    let Ok(git) = Quiet::in_place(place, Duration::from_secs(20)) else {
        return;
    };
    for folder in found {
        // Else every package is a new file of the branch.
        let name = format!("{}/", folder.display());
        let ignored = git.output(&["check-ignore", "--quiet", "--", &name]);
        if ignored.is_ok_and(|said| said.ok) && !place.folder.join(&folder).exists() {
            clone_folder(&project.root.join(&folder), &place.folder.join(&folder));
        }
    }
}

/// Go through the folders below `dir` of `root` and name each that has a `node_modules` in it,
/// with the lock file that counts there: the one beside it, or the next one above.
fn look_in(
    root: &Path,
    dir: &Path,
    lock: Option<&std::path::PathBuf>,
    depth: usize,
    tell: &mut dyn FnMut(&Path, Option<&std::path::PathBuf>),
) {
    let own = LOCKS
        .iter()
        .map(|name| dir.join(name))
        .find(|file| root.join(file).is_file());
    let lock = own.as_ref().or(lock);
    let is_folder = |path: &Path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
    if is_folder(&root.join(dir).join("node_modules")) {
        tell(dir, lock);
    }
    if depth == 0 {
        return;
    }
    for entry in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let skipped = name == "node_modules" || name.to_string_lossy().starts_with('.');
        if !skipped && is_folder(&entry.path()) {
            look_in(root, &dir.join(name), lock, depth - 1, tell);
        }
    }
}

#[cfg(target_os = "macos")]
fn clone_folder(from: &Path, to: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = |path: &Path| CString::new(path.as_os_str().as_bytes());
    if let (Ok(from), Ok(to)) = (path(from), path(to)) {
        // SAFETY: both are texts that end with a NUL and live until the call is over.
        unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) };
    }
}

#[cfg(not(target_os = "macos"))]
fn clone_folder(_from: &Path, _to: &Path) {}
