//! The index pipeline: scan, hash, parse, store, resolve. This is the only place
//! that calls both the indexer and the resolver.

use anyhow::{Context, Result};
use argus_core::{AppRecord, EdgeStats, IndexRun, NodeLabel, ParsedFile};
use argus_index::ScannedFile;
use argus_store::GraphStore;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Metadata;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct IndexOptions {
    /// 0 = the root is one service, 1 = each top-level directory is a service.
    pub service_depth: usize,
    /// Read every file again and make all edges again, even when nothing changed.
    pub force_resolve: bool,
}

impl Default for IndexOptions {
    fn default() -> Self {
        IndexOptions {
            service_depth: 1,
            force_resolve: false,
        }
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct IndexReport {
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
    /// Files that could not be read or parsed, with the reason. They are skipped.
    pub failed: Vec<(String, String)>,
    /// Edge counts of the resolve step; `None` when nothing changed.
    pub stats: Option<EdgeStats>,
    /// Derived views (rank, communities, generated pages) that could not be
    /// refreshed. The graph itself is complete; these catch up on the next run.
    pub warnings: Vec<String>,
    /// HEAD of the repository, "" outside git.
    pub commit: String,
    pub seconds: f64,
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Bring the graph in line with the files under `root`. Only new, changed and
/// deleted files are processed; edges are resolved again for the whole
/// repository, so an incremental run and a full run give the same graph.
pub fn index_repo(store: &dyn GraphStore, root: &Path, opts: &IndexOptions) -> Result<IndexReport> {
    index_repo_with(store, root, opts, &|_| {})
}

/// [`index_repo`] that tells when the stored graph is not whole. A changed
/// file is taken out and written back in transactions of its own, and the
/// edges of the graph are resolved and replaced after that: between the
/// first of those writes and the commit of the edges, the symbols of the
/// changed files have no edges, and for a moment the files have no symbols.
/// `writing(true)` is called right before the first such write (every file
/// is read and parsed by then) and `writing(false)` once the edges are
/// stored. A reader on another thread must not present what it reads in
/// between as the graph. A run that changes nothing calls neither, and a
/// run that fails after `writing(true)` does not call `writing(false)`.
pub fn index_repo_with(
    store: &dyn GraphStore,
    root: &Path,
    opts: &IndexOptions,
    writing: &dyn Fn(bool),
) -> Result<IndexReport> {
    let started = Instant::now();
    let now = unix_now();
    let whole = store.last_run()?.is_none_or(|r| r.status == FINISHED);
    let run = store.begin_run(now)?;
    let result = index_inner(store, root, opts, whole, now, writing);
    let (status, changed) = match &result {
        Ok(r) => (FINISHED, (r.indexed + r.removed) as i64),
        Err(_) => ("failed", 0),
    };
    // The run record must not hide the real error.
    let finished = store.finish_run(&run, unix_now(), status, changed);
    // A process stopped from here on leaves no log behind, whose rows would
    // be missing from the search index. A run is as good without it.
    let _ = store.checkpoint();
    let mut report = result?;
    finished?;
    report.seconds = started.elapsed().as_secs_f64();
    Ok(report)
}

/// A copied graph pays when fewer than one in this many files differ: each of
/// those is taken out of it and read again.
const COPIED_WHEN_ONE_IN: usize = 4;

/// Let the graph of `root`, which has none yet, start at `db` from the one of
/// another checkout of the same code. [`index_repo`] brings it in line with the
/// files under `root` then, and leaves the graph it would have made from nothing.
/// False when too many files differ, or when the other graph cannot be used, and
/// nothing was written.
pub fn start_from_copy(other: &dyn GraphStore, db: &Path, root: &Path, opts: &IndexOptions) -> Result<bool> {
    if !made_with_these_rules(other) {
        return Ok(false);
    }
    let files = argus_index::scan(root, opts.service_depth)?;
    let stored = other.file_hashes()?;
    let nodes = other.nodes_by_label(NodeLabel::File, stored.len())?;
    let services: HashMap<String, String> = nodes.into_iter().map(|n| (n.file_path, n.service)).collect();
    let (mut held, mut differ) = (0, 0);
    for f in &files {
        let Some((_, hash)) = stored.get(&f.rel_path) else {
            differ += 1;
            continue;
        };
        held += 1;
        if !argus_index::hash_file(&f.abs_path).is_ok_and(|(_, now)| now == *hash) {
            differ += 1;
        } else if services.get(&f.rel_path) != Some(&f.service) {
            // A file that is the same is not read again, and its service would
            // stay that of the other checkout.
            return Ok(false);
        }
    }
    differ += stored.len() - held;
    if differ * COPIED_WHEN_ONE_IN >= files.len() {
        return Ok(false);
    }
    other.copy_code(db, GRAPH_RECORDS, unix_now())
}

/// The status of a run that stored everything it found.
const FINISHED: &str = "ok";

/// The last run, when it stored everything it found: what the graph holds then
/// is what the files said when it started. Its id tells a graph that was
/// written again from one that was not.
pub fn finished_run(store: &dyn GraphStore) -> Result<Option<IndexRun>> {
    Ok(store.last_run()?.filter(|r| r.status == FINISHED))
}

/// `whole` is false when the run before this one was stopped or failed: all files
/// can be stored then, and the edges of some of them not.
fn index_inner(
    store: &dyn GraphStore,
    root: &Path,
    opts: &IndexOptions,
    whole: bool,
    now: i64,
    writing: &dyn Fn(bool),
) -> Result<IndexReport> {
    let root = root
        .canonicalize()
        .with_context(|| format!("cannot open {}", root.display()))?;
    let commit = argus_index::git::head_commit(&root).unwrap_or_default();
    store.set_repository(&root.to_string_lossy(), &commit)?;

    let scanned = argus_index::scan(&root, opts.service_depth)?;
    let known = store.file_hashes()?;
    // A file is read again when it changed, and also once when this Argus takes
    // something else out of files or makes other edges than the one that stored it.
    let current = !opts.force_resolve && made_with_these_rules(store);
    let mut report = IndexReport {
        commit: commit.clone(),
        ..IndexReport::default()
    };

    // Nothing is written before every file is read and parsed: the stored
    // graph stays whole for as long as it can.
    let seen: HashSet<&str> = scanned.iter().map(|f| f.rel_path.as_str()).collect();
    let removed: Vec<String> = known.keys().filter(|p| !seen.contains(p.as_str())).cloned().collect();
    drop(seen);

    let mut changed: Vec<ScannedFile> = Vec::new();
    // The files that end up with nothing in the graph, and what they held.
    let mut unread: BTreeMap<String, String> = BTreeMap::new();
    for f in scanned {
        match argus_index::hash_file(&f.abs_path) {
            Ok((_, hash)) if current && known.get(&f.rel_path).is_some_and(|(_, h)| *h == hash) => {
                report.unchanged += 1
            }
            Ok((_, hash)) => {
                unread.insert(f.rel_path.clone(), hash);
                changed.push(f);
            }
            Err(e) => {
                unread.insert(f.rel_path.clone(), String::new());
                report.failed.push((f.rel_path.clone(), e.to_string()));
            }
        }
    }

    let mut parsed: Vec<ParsedFile> = Vec::new();
    for (path, result) in argus_index::parse_many(&changed) {
        match result {
            Ok(p) => {
                unread.remove(&path);
                parsed.push(p);
            }
            Err(e) => report.failed.push((path, e.to_string())),
        }
    }
    // What is stored of a changed file is no longer in it, also when the file as
    // it is now cannot be parsed.
    report.removed = removed.len();
    let mut outdated = removed;
    let changed = changed.into_iter().map(|f| f.rel_path);
    outdated.extend(changed.filter(|path| known.contains_key(path)));
    let writes = !outdated.is_empty() || !parsed.is_empty();
    if writes {
        writing(true);
    }
    store.delete_files(&outdated)?;
    store.insert_parsed_bulk(&parsed, &commit, now)?;
    report.indexed = parsed.len();

    if writes || !current || !whole {
        report.stats = Some(resolve_edges(store, &commit, now)?);
        if !current {
            note(store, RULES_RECORD, rules(), now);
        }
        if writes {
            writing(false);
        }
        // Derived state may lag: a failure here must not fail the index run.
        if let Err(e) = crate::report::refresh_graph_views(store, now) {
            report.warnings.push(format!("graph views not refreshed: {e}"));
        }
    }
    if unread != files_not_read(store) {
        note(store, UNREAD_RECORD, serde_json::to_string(&unread)?, now);
    }
    Ok(report)
}

/// The kind of the records that say how the stored graph was made.
const GRAPH_RECORDS: &str = "graph";

/// The record that says which rules the stored graph was made with.
const RULES_RECORD: (&str, &str) = (GRAPH_RECORDS, "rules");

fn rules() -> String {
    format!(
        "{{\"index\":{},\"resolve\":{}}}",
        argus_index::RULES,
        argus_resolve::RULES
    )
}

fn made_with_these_rules(store: &dyn GraphStore) -> bool {
    let (kind, id) = RULES_RECORD;
    // A store without records cannot say it, and must not index everything each time.
    store
        .get_record(kind, id)
        .map_or(true, |r| r.is_some_and(|r| r.data == rules()))
}

/// The record of the files the last run found and took nothing out of (no
/// permission, a language that is not read): path -> hash, "" for one that could
/// not be opened.
const UNREAD_RECORD: (&str, &str) = (GRAPH_RECORDS, "unread");

fn files_not_read(store: &dyn GraphStore) -> BTreeMap<String, String> {
    let (kind, id) = UNREAD_RECORD;
    let record = store.get_record(kind, id).ok().flatten();
    record
        .and_then(|r| serde_json::from_str(&r.data).ok())
        .unwrap_or_default()
}

/// Written after the edges, so a run that was stopped is done again. A failure
/// costs one more full run, or a graph that is not called current, and nothing else.
fn note(store: &dyn GraphStore, (kind, id): (&str, &str), data: String, now: i64) {
    let _ = store.put_records(&[AppRecord {
        kind: kind.to_string(),
        id: id.to_string(),
        owner: String::new(),
        seq: 0,
        updated_at: now,
        data,
    }]);
}

/// Rebuild every derived node and edge from the staged sites.
pub fn resolve_edges(store: &dyn GraphStore, commit: &str, now: i64) -> Result<EdgeStats> {
    let input = store.load_resolve_input()?;
    let resolved = argus_resolve::resolve(&input);
    store.replace_edges(&resolved, commit, now)?;
    Ok(resolved.stats)
}

/// What the last freshness check saw, so the next one can be cheap.
#[derive(Debug, Default)]
pub struct Freshness {
    checked: Option<Instant>,
    seen: Tree,
    /// How long the last check took, without the index run it started.
    cost: Duration,
}

/// For [`Freshness::due_unhurried`]: a slow check is not repeated at once,
/// the next one waits this many times what the last one took, at most
/// [`SLOW_CHECK_PAUSE`].
const SLOW_CHECK_FACTOR: u32 = 4;
const SLOW_CHECK: Duration = Duration::from_millis(250);
const SLOW_CHECK_PAUSE: Duration = Duration::from_secs(30);

/// The state of a working tree as one cheap look gives it.
#[derive(Debug, Default, PartialEq)]
struct Tree {
    head: String,
    /// Inside git: changed and untracked files with their modification times.
    dirty: Vec<(String, u64)>,
    /// Outside git (a folder that holds several repositories, a plain
    /// folder): one number over the path, size and modification time of every
    /// file the index would read. No file is opened for it.
    stamp: u64,
}

impl Tree {
    fn read(root: &Path, opts: &IndexOptions) -> Tree {
        let head = argus_index::git::head_commit(root).unwrap_or_default();
        if head.is_empty() {
            return Tree {
                head,
                dirty: Vec::new(),
                stamp: stamp(root, opts),
            };
        }
        let mut dirty: Vec<(String, u64)> = argus_index::git::changed_files(root)
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.clone(), modified(&root.join(&p))))
            .collect();
        dirty.sort();
        Tree { head, dirty, stamp: 0 }
    }
}

fn stamp(root: &Path, opts: &IndexOptions) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut files: Vec<(String, u64, u64)> = argus_index::scan(root, opts.service_depth)
        .unwrap_or_default()
        .into_iter()
        .map(|f| {
            let (size, at) = std::fs::metadata(&f.abs_path)
                .map(|m| {
                    let at = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(0);
                    (m.len(), at)
                })
                .unwrap_or((0, 0));
            (f.rel_path, size, at)
        })
        .collect();
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut h);
    // Never 0: that is "not read yet".
    h.finish() | 1
}

impl Freshness {
    /// The tree as it is now, to be taken as indexed: for a caller that
    /// runs [`index_repo`] itself, so the first check does not run it again.
    /// Take it BEFORE that index run starts (or use [`index_repo_fresh`]):
    /// a file that changes while the index runs, after it was read, is then
    /// different from what was seen here, and the next check indexes it.
    /// Taken after the run, such a file would count as indexed.
    pub fn of(root: &Path, opts: &IndexOptions) -> Freshness {
        let started = Instant::now();
        let seen = Tree::read(root, opts);
        Freshness {
            cost: started.elapsed(),
            checked: Some(Instant::now()),
            seen,
        }
    }

    /// True when the next [`refresh_if_stale`] with this interval would look
    /// at the tree. An answer about the code as it is now (a graph tool call)
    /// goes by this: past the interval the tree is looked at, however long
    /// the look takes.
    pub fn due(&self, min_interval: Duration) -> bool {
        !self.checked.is_some_and(|t| t.elapsed() < min_interval)
    }

    /// [`Freshness::due`] for a caller that can do with a graph some seconds
    /// old (context added to a request, which Codex's own reads follow): a
    /// check that took long is repeated less often, after
    /// [`SLOW_CHECK_FACTOR`] times what it took, at most [`SLOW_CHECK_PAUSE`].
    /// Not for an answer that is presented as the code as it is now.
    pub fn due_unhurried(&self, min_interval: Duration) -> bool {
        let pause = if self.cost > SLOW_CHECK {
            min_interval.max((self.cost * SLOW_CHECK_FACTOR).min(SLOW_CHECK_PAUSE))
        } else {
            min_interval
        };
        !self.checked.is_some_and(|t| t.elapsed() < pause)
    }
}

/// [`index_repo`], and the tree as it was looked at right before the run:
/// the [`Freshness`] to start checking from. A file that changed while the
/// index ran is indexed by the next check.
pub fn index_repo_fresh(store: &dyn GraphStore, root: &Path, opts: &IndexOptions) -> Result<(IndexReport, Freshness)> {
    let fresh = Freshness::of(root, opts);
    let report = index_repo(store, root, opts)?;
    Ok((report, fresh))
}

/// Whether the graph holds the files under `root` as they are now, for a reader
/// that does not index: made by these rules in a run that came to its end, of the
/// same files, and none that was changed since that run started and has other
/// bytes than then. A file that was not touched since is not opened.
pub fn is_current(store: &dyn GraphStore, root: &Path) -> Result<bool> {
    let Some(run) = finished_run(store)?.filter(|_| made_with_these_rules(store)) else {
        return Ok(false);
    };
    let started = run.started_at.max(0) as u64;
    let known = store.file_hashes()?;
    let unread = files_not_read(store);
    let mut held = 0;
    // The depth only names the service of a file.
    for f in argus_index::scan(root, 1)? {
        let stored = known.get(&f.rel_path).map(|(_, hash)| hash);
        held += usize::from(stored.is_some());
        // Neither stored nor known to give nothing: new, however old it looks.
        let Some(then) = unread.get(&f.rel_path).or(stored) else {
            return Ok(false);
        };
        let touched = std::fs::metadata(&f.abs_path).map_or(true, |m| placed(&m) / 1000 >= started);
        if touched && argus_index::hash_file(&f.abs_path).map_or(String::new(), |(_, now)| now) != *then {
            return Ok(false);
        }
    }
    Ok(held == known.len())
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| written(&m))
}

/// When a file was written, in milliseconds.
fn written(m: &Metadata) -> u64 {
    let at = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    at.map_or(0, |d| d.as_millis() as u64)
}

/// When a file was written, or put in its place: `mv`, `cp -p` and an unpacked
/// archive keep the time of an older write.
#[cfg(unix)]
fn placed(m: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    written(m).max(m.ctime().max(0) as u64 * 1000)
}

#[cfg(not(unix))]
fn placed(m: &Metadata) -> u64 {
    written(m)
}

/// Re-index when the working tree changed since the last check. Inside git
/// the check is `HEAD` plus the modified and untracked files with their
/// modification times; outside git (a folder of several repositories) it is
/// the size and modification time of every file. Either way an unchanged
/// tree costs no hashing and no index run. The interval is counted from the
/// end of a check, so calls that queued behind one do not each repeat it.
/// Returns the report when an index run happened.
pub fn refresh_if_stale(
    store: &dyn GraphStore,
    root: &Path,
    opts: &IndexOptions,
    state: &mut Freshness,
    min_interval: Duration,
) -> Result<Option<IndexReport>> {
    refresh_if_stale_with(store, root, opts, state, min_interval, &|_| {})
}

/// [`refresh_if_stale`] with the `writing` calls of [`index_repo_with`].
pub fn refresh_if_stale_with(
    store: &dyn GraphStore,
    root: &Path,
    opts: &IndexOptions,
    state: &mut Freshness,
    min_interval: Duration,
    writing: &dyn Fn(bool),
) -> Result<Option<IndexReport>> {
    if !state.due(min_interval) {
        return Ok(None);
    }
    let started = Instant::now();
    let seen = Tree::read(root, opts);
    state.cost = started.elapsed();
    let first = state.checked.is_none();
    if seen == state.seen && !first {
        state.checked = Some(Instant::now());
        return Ok(None);
    }
    let result = index_repo_with(store, root, opts, writing);
    state.checked = Some(Instant::now());
    let report = result?;
    state.seen = seen;
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_check_is_put_off_only_for_a_caller_that_asks_for_it() {
        // The last look at the tree took two seconds and ended a second ago.
        let fresh = Freshness {
            checked: Instant::now().checked_sub(Duration::from_secs(1)),
            seen: Tree::default(),
            cost: Duration::from_secs(2),
        };
        assert!(fresh.checked.is_some());
        let interval = Duration::from_millis(250);
        // A graph tool call looks again: its answer is read as the code as it is now.
        assert!(fresh.due(interval));
        // Context for a request can wait four times the cost of the look.
        assert!(!fresh.due_unhurried(interval));
        let quick = Freshness {
            cost: Duration::from_millis(20),
            ..fresh
        };
        assert!(quick.due(interval) && quick.due_unhurried(interval));
    }
}
