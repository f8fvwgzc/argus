//! The index pipeline: scan, hash, parse, store, resolve. This is the only place
//! that calls both the indexer and the resolver.

use crate::report::{basis, rank_symbols, write_pages, Ranked};
use anyhow::{Context, Result};
use argus_core::{AppRecord, EdgeStats, IndexRun, ParsedFile};
use argus_index::git::{self, State};
use argus_index::{free_cores, ScannedFile};
use argus_store::GraphStore;
use std::collections::{BTreeMap, HashSet};
use std::fs::Metadata;
use std::path::{Path, PathBuf};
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
    /// Files that could not be read or parsed, and folders that could not be opened
    /// (their path ends with `/`), with the reason. They are skipped.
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

/// [`index_repo`] that tells when the stored graph is not whole. The files
/// that changed are written in transactions of their own, and the edges of the
/// graph are resolved and replaced after that: between the first of those writes
/// and the commit of the edges, the new symbols of the changed files have no
/// edges, and the edges of the others are those of the files as they were.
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
    Ok(index_telling(store, root, opts, writing)?.0)
}

/// [`index_repo_with`] that tells what it went by and git does not report, as it lay on the
/// disk before a file was read.
fn index_telling(
    store: &dyn GraphStore,
    root: &Path,
    opts: &IndexOptions,
    writing: &dyn Fn(bool),
) -> Result<(IndexReport, Marked)> {
    let started = Instant::now();
    let now = unix_now();
    let whole = store.last_run()?.is_none_or(|r| r.status == FINISHED);
    let run = store.begin_run(now)?;
    let result = index_inner(store, root, opts, whole, now, writing);
    let (status, changed) = match &result {
        Ok((r, _)) => (FINISHED, (r.indexed + r.removed) as i64),
        Err(_) => ("failed", 0),
    };
    // The run record must not hide the real error.
    let finished = store.finish_run(&run, unix_now(), status, changed);
    // A process stopped from here on leaves no log behind, whose rows would
    // be missing from the search index. A run is as good without it.
    let _ = store.checkpoint();
    let (mut report, unreported) = result?;
    finished?;
    report.seconds = started.elapsed().as_secs_f64();
    Ok((report, unreported))
}

/// A copied graph pays when fewer than one in this many files differ: each of
/// those is read again and brought in line on its own.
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
    let (mut held, mut differ) = (0, 0);
    for (f, now) in files.iter().zip(argus_index::hash_many(&files, free_cores())) {
        let Some((service, hash)) = stored.get(&f.rel_path) else {
            differ += 1;
            continue;
        };
        held += 1;
        if !now.is_ok_and(|now| now == *hash) {
            differ += 1;
        } else if *service != f.service {
            // Another project, or one that is cut into services in another way.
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
) -> Result<(IndexReport, Marked)> {
    let root = root
        .canonicalize()
        .with_context(|| format!("cannot open {}", root.display()))?;
    let commit = git::head_commit(&root).unwrap_or_default();
    let is_new_commit = store.repository()?.is_none_or(|(_, last)| last != commit);
    store.set_repository(&root.to_string_lossy(), &commit)?;

    let argus_index::Scan {
        files: scanned,
        closed,
        unreported,
    } = argus_index::scan_telling(&root, opts.service_depth)?;
    let unreported = marks_of(unreported);
    let known = store.file_hashes()?;
    // A file is read again when it changed or is in another service now, and also once when
    // this Argus takes something else out of files or makes other edges than the one that
    // stored it.
    let current = !opts.force_resolve && made_with_these_rules(store);
    let mut report = IndexReport {
        commit: commit.clone(),
        failed: closed,
        ..IndexReport::default()
    };

    // Nothing is written before every file is read and parsed: the stored
    // graph stays whole for as long as it can.
    let seen: HashSet<&str> = scanned.iter().map(|f| f.rel_path.as_str()).collect();
    let removed: Vec<String> = known.keys().filter(|p| !seen.contains(p.as_str())).cloned().collect();
    drop(seen);

    let mut changed: Vec<ScannedFile> = Vec::new();
    // The files that cannot be opened.
    let mut closed: Vec<ScannedFile> = Vec::new();
    // The files that end up with nothing in the graph, and what they held.
    let mut unread: BTreeMap<String, String> = BTreeMap::new();
    let hashes = argus_index::hash_many(&scanned, free_cores());
    let is_stored = |f: &ScannedFile, now: &str| {
        let stored = known.get(&f.rel_path);
        stored.is_some_and(|(service, hash)| *service == f.service && hash == now)
    };
    for (f, hash) in scanned.into_iter().zip(hashes) {
        match hash {
            Ok(hash) if current && is_stored(&f, &hash) => report.unchanged += 1,
            Ok(hash) => {
                unread.insert(f.rel_path.clone(), hash);
                changed.push(f);
            }
            Err(e) => {
                unread.insert(f.rel_path.clone(), String::new());
                report.failed.push((f.rel_path.clone(), e.to_string()));
                closed.push(f);
            }
        }
    }

    if !(changed.is_empty() && removed.is_empty() && whole) {
        store.check_room(room_for(&changed, removed.len(), known.is_empty()))?;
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
    // What is stored of a file that cannot be opened or parsed as it is now is no longer
    // in it. One that is in another service now is taken out too: the store could do that
    // when it writes the file, but reads every table for each one then.
    report.removed = removed.len();
    let mut outdated = removed;
    let is_outdated = |f: &ScannedFile| {
        let stored = known.get(&f.rel_path);
        stored.is_some_and(|(service, _)| unread.contains_key(&f.rel_path) || *service != f.service)
    };
    let changed = changed.into_iter().chain(closed).filter(is_outdated);
    outdated.extend(changed.map(|f| f.rel_path));
    let writes = !outdated.is_empty() || !parsed.is_empty();
    if writes {
        writing(true);
    }
    store.delete_files(&outdated)?;
    store.insert_parsed_bulk(&parsed, &commit, now)?;
    report.indexed = parsed.len();

    if writes || !current || !whole {
        let (stats, links) = resolve(store, &commit, now)?;
        report.stats = Some(stats);
        if !current {
            note(store, RULES_RECORD, rules(), now);
        }
        if writes {
            writing(false);
        }
        // Derived state may lag: a failure here must not fail the index run.
        if let Err(e) = refresh_views(store, links, current, now) {
            report.warnings.push(format!("graph views not refreshed: {e}"));
        }
    } else if is_new_commit {
        // The pages say which commit they are about.
        if let Err(e) = refresh_pages(store, now) {
            report.warnings.push(format!("graph pages not refreshed: {e}"));
        }
    }
    if unread != files_not_read(store) {
        note(store, UNREAD_RECORD, serde_json::to_string(&unread)?, now);
    }
    Ok((report, unreported))
}

const MB: u64 = 1 << 20;

/// The bytes that a run which reads `files` and forgets `removed` ones can need on the
/// disk. What it writes goes to the log first, and each page of the graph that differs is
/// kept a second time while the log is written back: many small files take more than their
/// size says, until most pages differ. The tables of a new graph take some too.
fn room_for(files: &[ScannedFile], removed: usize, is_new: bool) -> u64 {
    let sizes = files.iter().filter_map(|f| f.abs_path.metadata().ok()).map(|m| m.len());
    let begin = if is_new { 26 * MB } else { 2 * MB };
    let differ = (files.len() + removed).min(500) as u64;
    begin + differ * MB / 10 + 6 * sizes.sum::<u64>()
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

/// Whether another version of Argus made the graph, one that reads files or finds links in
/// another way: the graph is not current then, also when no file has changed.
pub(crate) fn is_of_another_version(store: &dyn GraphStore) -> bool {
    let (kind, id) = RULES_RECORD;
    let record = store.get_record(kind, id).ok().flatten();
    record.is_some_and(|r| r.data != rules())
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

/// The record of the last ranking ([`Ranked`]).
const RANKED_RECORD: (&str, &str) = (GRAPH_RECORDS, "ranked");

/// Rank the symbols of a graph whose links have this [`basis`] and rebuild the
/// generated pages. The ranks stay when the links are those they were computed
/// from, unless `keep` is false.
fn refresh_views(store: &dyn GraphStore, links: String, keep: bool, now: i64) -> Result<()> {
    let ranked = match last_ranking(store)?.filter(|last| keep && last.basis == links) {
        Some(last) if store.ranked_symbols()? == last.symbols => last,
        _ => {
            // Not there while the ranks are written. When that is stopped, the ranks
            // are not those the record speaks of, and a later run must not trust it.
            let (kind, id) = RANKED_RECORD;
            store.delete_record(kind, id)?;
            let ranked = rank_symbols(store, links)?;
            note(store, RANKED_RECORD, serde_json::to_string(&ranked)?, now);
            ranked
        }
    };
    write_pages(store, &ranked.communities, now)
}

fn last_ranking(store: &dyn GraphStore) -> Result<Option<Ranked>> {
    let (kind, id) = RANKED_RECORD;
    let last = store.get_record(kind, id)?;
    Ok(last.and_then(|r| serde_json::from_str(&r.data).ok()))
}

/// Rebuild the generated pages of a graph that stays as it is. Without a ranking the
/// next run makes both.
fn refresh_pages(store: &dyn GraphStore, now: i64) -> Result<()> {
    match last_ranking(store)? {
        Some(last) => write_pages(store, &last.communities, now),
        None => Ok(()),
    }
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

/// Bring every derived node and edge in line with the staged sites.
pub fn resolve_edges(store: &dyn GraphStore, commit: &str, now: i64) -> Result<EdgeStats> {
    Ok(resolve(store, commit, now)?.0)
}

/// [`resolve_edges`], and the [`basis`] of the ranks of this graph.
fn resolve(store: &dyn GraphStore, commit: &str, now: i64) -> Result<(EdgeStats, String)> {
    let input = store.load_resolve_input()?;
    let resolved = argus_resolve::resolve_with(&input, free_cores(), |take| store.each_call(take))?;
    // The edges are written without it.
    drop(input);
    store.replace_edges(&resolved, commit, now)?;
    let links = basis(&resolved.edges);
    Ok((resolved.stats, links))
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
    /// Inside git: the commit of the repository, and of each submodule.
    heads: Vec<String>,
    /// Inside git: changed and untracked files, as they lie on the disk.
    dirty: Vec<(String, Mark)>,
    /// What the last run went by and git does not report ([`argus_index::Scan::unreported`]).
    unreported: Marked,
    /// Outside git (a folder that holds several repositories, a plain
    /// folder), and where git cannot tell: one number over the path and the
    /// mark of every file the index would read. No file is opened for it.
    stamp: u64,
}

impl Tree {
    /// `last` is what was seen before this look.
    fn read(root: &Path, opts: &IndexOptions, last: &Tree) -> Tree {
        let unreported = marks_of(last.unreported.iter().map(|(_, path)| path.clone()));
        let has_commit = |state: &State| state.heads.first().is_some_and(|head| !head.is_empty());
        // Git says nothing at all when it comes to a folder that it cannot open.
        let Some(state) = git::look(root).ok().filter(has_commit) else {
            return Tree {
                heads: git::head_commit(root).into_iter().collect(),
                dirty: Vec::new(),
                unreported,
                stamp: stamp(root, opts),
            };
        };
        let marked = |path: String| {
            let mark = Mark::of(&root.join(&path));
            (path, mark)
        };
        Tree {
            heads: state.heads,
            dirty: state.changed.into_iter().map(marked).collect(),
            unreported,
            stamp: 0,
        }
    }
}

/// Files as they lie on the disk.
type Marked = Vec<(Mark, PathBuf)>;

fn marks_of(paths: impl IntoIterator<Item = PathBuf>) -> Marked {
    paths.into_iter().map(|path| (Mark::of(&path), path)).collect()
}

/// What the disk says about a file that is not opened, all zero for one that is not
/// there. Its size and the time of the last write do not tell it from every other one:
/// `cp -p` and an unpacked archive keep an old time. When it was put in its place is
/// written by the system alone.
#[derive(Debug, Default, PartialEq, Eq, Hash)]
struct Mark {
    bytes: u64,
    /// In nanoseconds, as the next one.
    written: u128,
    placed: i128,
}

impl Mark {
    fn of(path: &Path) -> Mark {
        let Ok(m) = std::fs::metadata(path) else {
            return Mark::default();
        };
        let written = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        Mark {
            bytes: m.len(),
            written: written.map_or(0, |d| d.as_nanos()),
            #[cfg(unix)]
            placed: {
                use std::os::unix::fs::MetadataExt;
                i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec())
            },
            #[cfg(not(unix))]
            placed: 0,
        }
    }
}

fn stamp(root: &Path, opts: &IndexOptions) -> u64 {
    use std::hash::{Hash, Hasher};
    let files = argus_index::scan(root, opts.service_depth).unwrap_or_default();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // They are sorted.
    for f in files {
        Mark::of(&f.abs_path).hash(&mut h);
        f.rel_path.hash(&mut h);
    }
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
    /// What git does not report is followed from the next run on.
    pub fn of(root: &Path, opts: &IndexOptions) -> Freshness {
        let started = Instant::now();
        let seen = Tree::read(root, opts, &Tree::default());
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
    let mut fresh = Freshness::of(root, opts);
    let (report, unreported) = index_telling(store, root, opts, &|_| {})?;
    fresh.seen.unreported = unreported;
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
/// sizes and times, those of submodules too, and the same of the files that the last run
/// went by and git does not report; outside git (a folder of several
/// repositories) it is the size and the times of every file. Either way an unchanged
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
    let seen = Tree::read(root, opts, &state.seen);
    state.cost = started.elapsed();
    let first = state.checked.is_none();
    if seen == state.seen && !first {
        state.checked = Some(Instant::now());
        return Ok(None);
    }
    let result = index_telling(store, root, opts, writing);
    state.checked = Some(Instant::now());
    let (report, unreported) = result?;
    state.seen = Tree { unreported, ..seen };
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

    #[test]
    fn a_small_edit_asks_for_little_room_and_a_new_graph_for_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.py");
        std::fs::write(&path, "x".repeat(MB as usize)).unwrap();
        let file = ScannedFile {
            rel_path: "a.py".into(),
            abs_path: path,
            service: String::new(),
            lang: argus_core::lang::PYTHON,
        };
        let asked = |files: &[ScannedFile], removed, is_new| room_for(files, removed, is_new) / MB;
        assert_eq!(asked(std::slice::from_ref(&file), 0, false), 8);
        assert_eq!(asked(&[file], 0, true), 32);
        assert_eq!(asked(&[], 100, false), 12);
        assert_eq!(asked(&[], 9_000, false), 52);
    }
}
