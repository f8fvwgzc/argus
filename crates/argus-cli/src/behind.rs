//! What is said beside the answer of a graph in a repository. Such a graph changes only when it is
//! indexed again, so it can be behind the files.

use anyhow::Result;
use argus_retrieve::{is_current, is_of_another_version};
use argus_store::{GraphStore, Store};
use std::path::{Path, PathBuf};

const FILES_CHANGED: &str = "the graph does not hold the files as they are now, so this can be out of date.";
const ANOTHER_VERSION: &str = "another version of Argus made this graph, so what this one finds can be missing.";

/// Let `answer` print what the graph `store` at `db` says, and say on stderr when it is behind.
/// The files are looked at meanwhile: with many of them that takes longer than most answers.
pub fn say_so_after(answer: impl FnOnce() -> Result<()>, store: &Store, db: &Path, repo: &Path) -> Result<()> {
    std::thread::scope(|scope| {
        let look = scope.spawn(|| why_behind(store, db, repo));
        let answered = answer();
        // Also when there is no answer, as this can be why.
        if let Ok(Some(why)) = look.join() {
            eprintln!("argus: {why} Run `argus index` to bring it up to date.");
        }
        answered
    })
}

/// Why the graph is not as this Argus would make it now, as far as that can be told.
fn why_behind(store: &Store, db: &Path, repo: &Path) -> Option<&'static str> {
    if is_of_another_version(store) {
        return Some(ANOTHER_VERSION);
    }
    let folder = folder_of(store, db, repo)?;
    let is_behind = is_current(store, &folder).is_ok_and(|current| !current);
    is_behind.then_some(FILES_CHANGED)
}

/// The folder whose files the graph should hold: the one it was made of. A graph in `repo` can have
/// been moved or copied with it, and names the old place then: it is about `repo` now. None when the
/// folder is gone; the graph is still read.
fn folder_of(store: &Store, db: &Path, repo: &Path) -> Option<PathBuf> {
    let made_of = match store.repository().ok().flatten() {
        Some((folder, _)) => PathBuf::from(folder),
        None => return Some(repo.to_path_buf()),
    };
    let is_in_repo = db.canonicalize().is_ok_and(|db| db.starts_with(repo));
    let was_taken_along = || is_in_repo && !made_of.starts_with(repo) && has_the_files(store, repo);
    if was_taken_along() {
        return Some(repo.to_path_buf());
    }
    made_of.is_dir().then_some(made_of)
}

/// Whether most of the files that the graph names are in `folder`.
fn has_the_files(store: &Store, folder: &Path) -> bool {
    let named = store.file_hashes().unwrap_or_default();
    let there = named.keys().filter(|file| folder.join(file).is_file()).count();
    there * 2 > named.len()
}
