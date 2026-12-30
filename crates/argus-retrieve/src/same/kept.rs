//! The functions of a repository, kept in memory between two questions.
//!
//! They are worked out from the files on disk: which files there are, and
//! whether one has changed, is asked of the graph. The first question about a
//! repository starts to read it; one that cannot wait until that is done goes
//! without an answer, and the reading goes on for the next one. After that only
//! what has changed is read.
//!
//! A table in the database would save that first reading after each start of
//! the daemon, and would cost every repository a new index, more to write at each
//! one, and a load of the whole table before the first comparison all the same.

use super::function::{is_code, read_file, without_functions, FileKept};
use anyhow::{bail, Result};
use argus_core::inside::read_inside;
use argus_store::GraphStore;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// Repositories kept at a time. A person works on few.
const SHELVES: usize = 4;
/// A larger repository is not read: it would take too much of the memory.
const MOST_FILES: usize = 30_000;

/// The last used one is the last.
static SHELF: Mutex<Vec<(PathBuf, Arc<Shelf>)>> = Mutex::new(Vec::new());

#[derive(Default)]
struct Shelf {
    state: Mutex<State>,
    done: Condvar,
}

#[derive(Default)]
struct State {
    files: BTreeMap<String, Kept>,
    reading: bool,
}

struct Kept {
    file: Arc<FileKept>,
    /// The content hash the graph had when the file was read. The file itself can
    /// be newer already.
    of_graph: String,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn shelf_of(root: &Path) -> Arc<Shelf> {
    let mut shelves = locked(&SHELF);
    let shelf = match shelves.iter().position(|(r, _)| r == root) {
        Some(at) => shelves.remove(at).1,
        None => Arc::default(),
    };
    shelves.push((root.to_path_buf(), shelf.clone()));
    if shelves.len() > SHELVES {
        shelves.remove(0);
    }
    shelf
}

/// The files of the repository `root` with their functions, by path: those the
/// graph has, and `asked`, which are read again when they are not what they
/// were. `None` when they could not all be read in time.
pub(super) fn files(
    store: &dyn GraphStore,
    root: &Path,
    asked: &[String],
    until: Instant,
) -> Result<Option<Vec<Arc<FileKept>>>> {
    let known = store.file_hashes()?;
    if known.len() > MOST_FILES {
        bail!(
            "the repository has {} files; functions are compared in up to {MOST_FILES}",
            known.len()
        );
    }
    let asked: HashSet<&String> = asked.iter().filter(|p| is_code(p) && is_inside(p)).collect();
    let shelf = shelf_of(root);
    let mut state = locked(&shelf.state);
    loop {
        while state.reading {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = shelf
                .done
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        state
            .files
            .retain(|path, _| known.contains_key(path) || asked.contains(path));
        let mut missing: Vec<(String, String)> = known
            .iter()
            .filter(|(path, (_, hash))| {
                is_code(path)
                    && state
                        .files
                        .get(*path)
                        .is_none_or(|k| k.of_graph != *hash && k.file.hash != *hash)
            })
            .map(|(path, (_, hash))| (path.clone(), hash.clone()))
            .collect();
        let others: Vec<&String> = asked
            .iter()
            .copied()
            .filter(|p| !missing.iter().any(|(m, _)| m == *p))
            .collect();
        for path in others {
            let of_graph = known.get(path).map_or(String::new(), |(_, hash)| hash.clone());
            let is_now = |hash: &str| state.files.get(path).is_some_and(|k| k.file.hash == hash);
            match read_inside(root, path) {
                Ok(src) if is_now(&argus_core::content_hash(&src)) => {}
                Ok(_) => missing.push((path.clone(), of_graph)),
                Err(_) => {
                    let file = Arc::new(without_functions(path, String::new()));
                    state.files.insert(path.clone(), Kept { file, of_graph });
                }
            }
        }
        if missing.is_empty() {
            return Ok(Some(state.files.values().map(|k| k.file.clone()).collect()));
        }
        state.reading = true;
        let (shelf, root) = (shelf.clone(), root.to_path_buf());
        std::thread::Builder::new()
            .name("argus-same".to_string())
            .spawn(move || read_all(&shelf, &root, missing))?;
    }
}

/// A path that stays in the repository.
fn is_inside(path: &str) -> bool {
    let path = Path::new(path);
    path.is_relative() && path.components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Ends the reading also when a thread of it panics.
struct Reading<'a>(&'a Shelf);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        locked(&self.0.state).reading = false;
        self.0.done.notify_all();
    }
}

fn read_all(shelf: &Shelf, root: &Path, missing: Vec<(String, String)>) {
    let _reading = Reading(shelf);
    super::parallel::each(&missing, |(path, of_graph)| {
        // A file that is gone, or that breaks the reader, has no functions.
        let src = read_inside(root, path).unwrap_or_default();
        let file = std::panic::catch_unwind(|| read_file(path, &src))
            .unwrap_or_else(|_| without_functions(path, argus_core::content_hash(&src)));
        let kept = Kept {
            file: Arc::new(file),
            of_graph: of_graph.clone(),
        };
        locked(&shelf.state).files.insert(path.clone(), kept);
    });
}
