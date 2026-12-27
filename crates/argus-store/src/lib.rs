//! Storage for the code graph: the [`GraphStore`] contract and its LadybugDB
//! adapter. No other crate talks to `lbug` directly.

mod copy;
mod databases;
mod graph_store;
mod index;
mod log;
mod memory;
mod meta;
mod metrics;
mod nodes;
mod pages;
mod records;
mod resolved;
mod room;
mod schema;
mod search;
mod sites;
mod traverse;
mod usage;
mod values;
mod vectors;

pub use graph_store::GraphStore;
pub use schema::SCHEMA_VERSION;
pub use search::tokens;

use anyhow::{bail, ensure, Context, Result};
use argus_core::schema::{Schema, SchemaSite};
use argus_core::{
    AppRecord, CallSite, Direction, EdgeRec, EdgeType, FactSite, FileInfo, HandoffNote, Hit, ImportSite, IndexRun,
    MemoryRec, NodeLabel, NodeRec, PageRec, ParsedFile, ResolveInput, Resolved, SymbolMetrics, UsageRecord,
    VectorTable,
};
use lbug::{Connection, Database, SystemConfig};
use resolved::EdgeLoad;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError};
use std::time::{Duration, Instant};

/// Database files that are open in this process.
///
/// LadybugDB locks its file against other processes only. A second `Database`
/// on the same file in the same process is let in, does not see what the first
/// one commits, and the two overwrite each other's pages. The store refuses
/// the second open instead.
static OPEN_FILES: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The entry of one open database file in [`OPEN_FILES`], removed when dropped.
/// `None` for an in-memory database, which is never shared.
struct FileClaim(Option<PathBuf>);

impl FileClaim {
    fn new(path: &Path) -> Result<Self> {
        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Ok(FileClaim(None));
        }
        let key = canonical(path);
        let mut open = OPEN_FILES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !open.insert(key.clone()) {
            bail!(
                "the database at {} is already open in this process; share the one store instead of opening it again",
                path.display()
            );
        }
        Ok(FileClaim(Some(key)))
    }
}

impl Drop for FileClaim {
    fn drop(&mut self) {
        if let Some(key) = &self.0 {
            OPEN_FILES
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(key);
        }
    }
}

/// One spelling per file, so `a/../graph.lbug`, a relative path and a symlink
/// to the directory all name the same claim. The file itself may not exist yet.
fn canonical(path: &Path) -> PathBuf {
    if let Ok(found) = path.canonicalize() {
        return found;
    }
    match (folder_of(path).canonicalize(), path.file_name()) {
        (Ok(dir), Some(name)) => dir.join(name),
        _ => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// The folder that a file is in, `.` for a name alone.
fn folder_of(file: &Path) -> &Path {
    let folder = file.parent().filter(|folder| !folder.as_os_str().is_empty());
    folder.unwrap_or(Path::new("."))
}

fn cannot_open(path: &Path) -> String {
    format!("cannot open the database at {}", path.display())
}

/// Whether a store did not open because another process has it open.
pub fn is_in_use(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|e| e.to_string().contains("Could not set lock on file"))
}

/// The LadybugDB adapter. One process owns the database file.
pub struct LadybugStore {
    db: Database,
    damaged_log: Option<PathBuf>,
    /// True when the LadybugDB `fts` extension is loaded (BM25 search).
    /// Interior, because `install_fts` takes `&self`.
    fts: AtomicBool,
    /// LadybugDB allows one write transaction at a time. Writers queue here
    /// instead of failing when two threads share the store.
    write: Mutex<()>,
    /// Edges the last `replace_edges` call left out because an endpoint was missing.
    skipped_edges: AtomicUsize,
    /// Edges the last `replace_edges` call deleted and wrote.
    edge_changes: AtomicUsize,
    /// Why the last `replace_edges` call could not load its edges in bulk, if it could not.
    bulk_load_error: Mutex<Option<String>>,
    /// Rows of a bulk load are in the memory of this process alone: the checkpoint after
    /// its commit has failed ([`EdgeLoad`]).
    unsaved: AtomicBool,
    /// Tables that have a full-text index while the extension that maintains
    /// it is not loaded. LadybugDB then refuses to add or delete their rows
    /// and to change an indexed column; the store refuses first, in words
    /// that say what to do. Columns outside the index (metrics, embeddings)
    /// are still written.
    frozen: Mutex<BTreeSet<String>>,
    /// Held for reading by every connection, so that [`GraphStore::checkpoint`]
    /// runs only when nothing else uses the database. The checkpoints that
    /// LadybugDB makes by itself (after a bulk load, or when the log is large)
    /// do not ask for it.
    in_use: RwLock<()>,
    /// Declared after `db`, so the file is released only once the database is closed.
    claim: FileClaim,
}

/// A connection, and the mark that the database is in use while it exists.
pub(crate) struct Connected<'a> {
    conn: Connection<'a>,
    _in_use: RwLockReadGuard<'a, ()>,
}

impl<'a> std::ops::Deref for Connected<'a> {
    type Target = Connection<'a>;

    fn deref(&self) -> &Connection<'a> {
        &self.conn
    }
}

/// How long a checkpoint waits for the database to be out of use.
const CHECKPOINT_WAIT: Duration = Duration::from_secs(2);

/// The name the other crates use.
pub type Store = LadybugStore;

impl std::fmt::Debug for LadybugStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LadybugStore")
            .field("fts", &self.fts_enabled())
            .finish_non_exhaustive()
    }
}

/// The largest a database may grow: 64 GiB. LadybugDB reserves this much
/// address space for every open database. Its default, 8 TiB, lets only about
/// a dozen be open in one process on a Mac (`Mmap for size 8796093022208
/// failed`), and the daemon keeps one graph open per folder, Codex worktrees
/// included. A graph of a large repository is a few GB, and this ceiling lets
/// about 2,000 be open at once.
pub const MAX_DB_SIZE: u64 = 1 << 36;

impl LadybugStore {
    /// Open or create the database at `path`, migrate an older schema, and
    /// load the `fts` extension when it is installed.
    ///
    /// A database file can be open once per process: the store is `Send + Sync`
    /// and is meant to be shared.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, true, SCHEMA_VERSION)
    }

    /// Open or create a database of records, facts and pages that never holds a
    /// graph, such as the usage log. Argus 0.1.0 can open it too.
    pub fn open_records(path: &Path) -> Result<Self> {
        Self::open_with(path, true, schema::RECORDS_VERSION)
    }

    /// Open as on a machine where the `fts` extension is not installed: it is
    /// not loaded, and search uses the substring scorer. For tests of that path.
    #[doc(hidden)]
    pub fn open_without_fts(path: &Path) -> Result<Self> {
        Self::open_with(path, false, SCHEMA_VERSION)
    }

    fn open_with(path: &Path, load_fts: bool, version: i64) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let claim = FileClaim::new(path)?;
        // Asked before the open, which takes the rows of the log back in.
        let recovered = log::is_left(path);
        if recovered {
            room::check(path, room::FOR_A_LOG)?;
        }
        log::mend(path)?;
        let config = SystemConfig::default().max_db_size(MAX_DB_SIZE);
        let (db, damaged_log) = match Database::new(path, config.clone()) {
            Ok(db) => (db, None),
            Err(e) => {
                let error = anyhow::Error::new(e).context(cannot_open(path));
                // What LadybugDB says of a log that is not whole depends on the byte
                // it ends at, so any error can be about the log when there is one.
                if !recovered || is_in_use(&error) {
                    return Err(error);
                }
                let log = log::keep(path).context("cannot keep a copy of the damaged log")?;
                let without_the_end = config.throw_on_wal_replay_failure(false);
                (Database::new(path, without_the_end).map_err(|_| error)?, Some(log))
            }
        };
        let store = LadybugStore {
            db,
            damaged_log,
            in_use: RwLock::new(()),
            fts: AtomicBool::new(false),
            write: Mutex::new(()),
            skipped_edges: AtomicUsize::new(0),
            edge_changes: AtomicUsize::new(0),
            bulk_load_error: Mutex::new(None),
            unsaved: AtomicBool::new(false),
            frozen: Mutex::new(BTreeSet::new()),
            claim,
        };
        {
            let conn = store.conn()?;
            // The extension must have been installed once with `argus setup`.
            // It is loaded before the schema is touched: a table that has a
            // full-text index cannot be written or dropped without it.
            let fts = load_fts && conn.query("LOAD fts;").is_ok();
            schema::prepare(&conn, fts, version)?;
            schema::settle_fts_indexes(&conn, fts, recovered)
                .context("cannot bring the full-text indexes up to date")?;
            if !fts {
                let indexed = schema::fts_indexes(&conn)?;
                store.frozen().extend(indexed.into_iter().map(|(table, _, _)| table));
            }
            store.fts.store(fts, Ordering::Relaxed);
            // What the open itself logged (loading the extension alone does)
            // is written back, so a log found later holds rows that were
            // written after it. Nobody else has the database yet: nothing to
            // wait for, and a failure only leaves the log where it is.
            if log::is_left(path) {
                let _ = values::run(&conn, "CHECKPOINT;");
            }
        }
        Ok(store)
    }

    /// The copy of the log this open found damaged, as a process leaves it that
    /// is killed in the middle of a write. The rows in front of the damage are
    /// there again; what came after it, the write that was not finished, is not.
    pub fn damaged_log(&self) -> Option<&Path> {
        self.damaged_log.as_deref()
    }

    fn frozen(&self) -> MutexGuard<'_, BTreeSet<String>> {
        // The set is only added to or cleared, so a thread that panicked left it whole.
        self.frozen.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Fail before a transaction starts when the rows of an indexed table
    /// cannot be added, deleted or re-worded in this process.
    fn check_writable(&self, index: &schema::FtsIndex) -> Result<()> {
        if self.frozen().contains(index.table) {
            bail!(
                "the {} table of this database has a full-text index, but the fts extension is not loaded in this \
                 process, so its rows cannot be changed; install the extension with `argus setup` (a program must be \
                 linked with -rdynamic to load it) or use a new database",
                index.table
            );
        }
        Ok(())
    }

    /// Build the full-text index of a table that was just written to, unless
    /// it is there. An index is not built for an empty table (see
    /// [`schema::ensure_fts_indexes`]), so the first write builds it.
    fn index_table(&self, index: &schema::FtsIndex) -> Result<()> {
        if self.fts_enabled() {
            self.write(|conn| schema::ensure_fts_index(conn, index))?;
        }
        Ok(())
    }

    /// Number of edges the last [`GraphStore::replace_edges`] call did not
    /// store because one of their endpoints does not exist.
    pub fn last_skipped_edges(&self) -> usize {
        self.skipped_edges.load(Ordering::Relaxed)
    }

    /// Number of edges the last [`GraphStore::replace_edges`] call deleted and
    /// wrote, together: an edge that is another one now counts for both. 0 when all
    /// of them were stored already.
    pub fn last_edge_changes(&self) -> usize {
        self.edge_changes.load(Ordering::Relaxed)
    }

    /// Why the last [`GraphStore::replace_edges`] call fell back from the bulk
    /// load to one statement per edge, or `None` when it did not. The graph is
    /// the same either way; the fallback is only slower.
    pub fn last_bulk_load_error(&self) -> Option<String> {
        self.bulk_load_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn conn(&self) -> Result<Connected<'_>> {
        let in_use = self.in_use.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(Connected {
            conn: Connection::new(&self.db).context("cannot connect to the database")?,
            _in_use: in_use,
        })
    }

    pub(crate) fn write_lock(&self) -> MutexGuard<'_, ()> {
        // The lock guards no data, so a writer that panicked leaves nothing broken behind.
        self.write.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Nobody else reads or writes the database while this is held. `None` when
    /// something still used it after [`CHECKPOINT_WAIT`].
    fn alone(&self) -> Option<(MutexGuard<'_, ()>, RwLockWriteGuard<'_, ()>)> {
        let writer = self.write_lock();
        let deadline = Instant::now() + CHECKPOINT_WAIT;
        // Tried, never queued for: a reader that asks for a second connection
        // must not wait behind it.
        loop {
            match self.in_use.try_write() {
                Ok(alone) => return Some((writer, alone)),
                Err(TryLockError::Poisoned(poisoned)) => return Some((writer, poisoned.into_inner())),
                Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// For a caller that is [`alone`](Self::alone).
    fn write_log_back(&self) -> Result<()> {
        let conn = Connection::new(&self.db).context("cannot connect to the database")?;
        values::run(&conn, "CHECKPOINT;")?;
        self.unsaved.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Run `f` as the only writer, on its own connection, without a transaction.
    ///
    /// Not on a full disk: when the log of LadybugDB 0.22.3 finds no room for a commit, the
    /// next one waits for ever, and everything that is asked of the store after it.
    pub(crate) fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let _writer = self.write_lock();
        self.check_room(room::FOR_A_WRITE)?;
        f(&*self.conn()?)
    }

    /// Run `f` as the only writer inside one transaction: all of it is stored, or none.
    ///
    /// A full-text index that does not say what its table says refuses every change of
    /// the rows it is wrong about, for good. `f` runs once more without the index, which
    /// is then made anew from the table.
    pub(crate) fn write_txn<T>(&self, f: impl Fn(&Connection) -> Result<T>) -> Result<T> {
        self.write(|conn| {
            let mut dropped = Vec::new();
            let done = loop {
                let done = in_transaction(conn, &f);
                let wrong = done.as_ref().err().and_then(schema::inconsistent_index);
                match wrong.filter(|index| self.fts_enabled() && !dropped.contains(index)) {
                    Some(index) => schema::drop_fts_index(conn, index.table, index.name)?,
                    None => break done,
                }
                dropped.extend(wrong);
            };
            // Stopped or failed here, the index is missing, and the next open makes it.
            let made = dropped
                .iter()
                .try_for_each(|index| schema::ensure_fts_index(conn, index));
            let done = done?;
            made.context("cannot make a full-text index again")?;
            Ok(done)
        })
    }
}

fn in_transaction<T>(conn: &Connection, f: impl Fn(&Connection) -> Result<T>) -> Result<T> {
    values::run(conn, "BEGIN TRANSACTION;")?;
    match f(conn) {
        Ok(v) => {
            values::run(conn, "COMMIT;")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.query("ROLLBACK;");
            Err(e)
        }
    }
}

impl GraphStore for LadybugStore {
    fn file_hashes(&self) -> Result<HashMap<String, (String, String)>> {
        index::file_hashes(&*self.conn()?)
    }

    fn file_info(&self, path: &str) -> Result<Option<FileInfo>> {
        index::file_info(&*self.conn()?, path)
    }

    fn checkpoint(&self) -> Result<bool> {
        let Some(_alone) = self.alone() else {
            return Ok(false);
        };
        self.write_log_back()?;
        Ok(true)
    }

    fn copy_code(&self, to: &Path, kept_records: &str, now: i64) -> Result<bool> {
        let Some(from) = &self.claim.0 else {
            bail!("a database in memory has no file to copy");
        };
        let draft = {
            let Some(_alone) = self.alone() else {
                return Ok(false);
            };
            self.write_log_back()?;
            copy::copy_file(from, to)?
        };
        draft.finish(to, kept_records, now)?;
        Ok(true)
    }

    fn check_room(&self, bytes: u64) -> Result<()> {
        self.claim.0.as_deref().map_or(Ok(()), |file| room::check(file, bytes))
    }

    fn delete_file(&self, path: &str) -> Result<()> {
        self.delete_files(&[path.to_string()])
    }

    fn delete_files(&self, paths: &[String]) -> Result<()> {
        self.check_writable(&schema::SYMBOL_FTS)?;
        for batch in paths.chunks(index::BULK_BATCH) {
            self.write_txn(|conn| index::delete_files(conn, batch, None))?;
        }
        Ok(())
    }

    fn insert_parsed(&self, parsed: &ParsedFile, commit: &str, now: i64) -> Result<()> {
        self.insert_parsed_bulk(std::slice::from_ref(parsed), commit, now)
    }

    /// Same rows as the per-file path, with fewer commits: files are written
    /// in batches, one transaction per batch.
    fn insert_parsed_bulk(&self, parsed: &[ParsedFile], commit: &str, now: i64) -> Result<()> {
        self.check_writable(&schema::SYMBOL_FTS)?;
        for batch in parsed.chunks(index::BULK_BATCH) {
            self.write_txn(|conn| {
                let mut writer = index::FileWriter::new(conn, commit, now)?;
                writer.clear_sites(batch)?;
                batch.iter().try_for_each(|p| writer.write(p))
            })?;
        }
        if parsed.iter().any(|p| !p.symbols.is_empty()) {
            self.index_table(&schema::SYMBOL_FTS)?;
        }
        Ok(())
    }

    fn load_resolve_input(&self) -> Result<ResolveInput> {
        index::load_resolve_input(&*self.conn()?)
    }

    fn each_call(&self, take: &mut dyn FnMut(CallSite)) -> Result<()> {
        index::each_call(&*self.conn()?, take)
    }

    fn replace_edges(&self, resolved: &Resolved, commit: &str, now: i64) -> Result<()> {
        self.check_writable(&schema::SYMBOL_FTS)?;
        let write = |load| {
            self.write_txn(|conn| {
                let done = resolved::replace(conn, resolved, commit, now, load)?;
                index::settle_service_roots(conn)?;
                // A node that went away may be there again: the facts that
                // mention it are linked back.
                memory::restore_mentions(conn)?;
                Ok(done)
            })
        };
        let load = match &self.claim.0 {
            Some(file) if !room::is_ample(file) => EdgeLoad::BulkOfNew,
            _ => EdgeLoad::Bulk,
        };
        let mut bulk_error = None;
        let done = match write(load) {
            Ok(done) => done,
            // The bulk load is only the faster way. If it fails (no room or no
            // rights for its files, say), the transaction was rolled back and
            // the edges are written by statements, which need the database alone.
            // If only the checkpoint after it failed, nothing is left to write here.
            Err(e) if resolved.edges.len() >= resolved::BULK_EDGES => {
                bulk_error = Some(format!("{e:#}"));
                self.unsaved.store(true, Ordering::Relaxed);
                write(EdgeLoad::Statements)?
            }
            Err(e) => return Err(e),
        };
        *self
            .bulk_load_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = bulk_error;
        self.skipped_edges.store(done.skipped, Ordering::Relaxed);
        self.edge_changes.store(done.changes, Ordering::Relaxed);
        // They are stored once they are on the disk. A run that ends well is not done
        // again, and the next process would find the old edges deleted and no new ones.
        if self.unsaved.load(Ordering::Relaxed) {
            let saved = self
                .checkpoint()
                .context("the edges cannot be written to the file of the graph")?;
            ensure!(
                saved,
                "the edges are not in the file of the graph yet: it is still being read"
            );
        }
        if self.fts_enabled() {
            self.write(schema::ensure_fts_indexes)?;
        }
        Ok(())
    }

    fn set_repository(&self, path: &str, head_commit: &str) -> Result<()> {
        self.write_txn(|conn| meta::set_repository(conn, path, head_commit))
    }

    fn repository(&self) -> Result<Option<(String, String)>> {
        meta::repository(&*self.conn()?)
    }

    fn begin_run(&self, now: i64) -> Result<String> {
        self.write_txn(|conn| meta::begin_run(conn, now))
    }

    fn finish_run(&self, run_id: &str, now: i64, status: &str, files_changed: i64) -> Result<()> {
        self.write(|conn| meta::finish_run(conn, run_id, now, status, files_changed))
    }

    fn last_run(&self) -> Result<Option<IndexRun>> {
        meta::last_run(&*self.conn()?)
    }

    fn is_emptied(&self) -> Result<bool> {
        schema::is_emptied(&*self.conn()?)
    }

    fn fts_enabled(&self) -> bool {
        self.fts.load(Ordering::Relaxed)
    }

    fn install_fts(&self) -> Result<()> {
        self.write(|conn| {
            values::run(conn, "INSTALL fts;")?;
            values::run(conn, "LOAD fts;")?;
            schema::ensure_fts_indexes(conn)
        })?;
        self.fts.store(true, Ordering::Relaxed);
        self.frozen().clear();
        Ok(())
    }

    fn search(&self, text: &str, limit: usize) -> Result<Vec<Hit>> {
        self.search_in(text, None, limit)
    }

    fn find(&self, needle: &str) -> Result<Vec<Hit>> {
        search::find(&*self.conn()?, needle)
    }

    fn find_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<Hit>> {
        search::find_prefix(&*self.conn()?, prefix, limit)
    }

    fn nodes(&self, ids: &[String]) -> Result<Vec<NodeRec>> {
        nodes::by_ids(&*self.conn()?, ids)
    }

    fn nodes_by_label(&self, label: NodeLabel, limit: usize) -> Result<Vec<NodeRec>> {
        nodes::by_label(&*self.conn()?, label, limit)
    }

    fn symbols_in_file(&self, path: &str) -> Result<Vec<NodeRec>> {
        nodes::symbols_in_file(&*self.conn()?, path)
    }

    fn symbols_of_file(&self, path: &str) -> Result<Vec<NodeRec>> {
        nodes::symbols_of_file(&*self.conn()?, path)
    }

    fn symbols_of_files(&self, paths: &[&str]) -> Result<HashMap<String, Vec<NodeRec>>> {
        nodes::symbols_of_files(&*self.conn()?, paths)
    }

    fn users_of(&self, id: &str, most: usize) -> Result<Vec<(String, bool)>> {
        traverse::users_of(&*self.conn()?, id, most)
    }

    fn guessed_users_of(&self, id: &str, most: usize) -> Result<Vec<(String, bool)>> {
        traverse::guessed_users_of(&*self.conn()?, id, most)
    }

    fn used_by(&self, id: &str, most: usize) -> Result<Vec<(String, String)>> {
        traverse::used_by(&*self.conn()?, id, most)
    }

    fn symbol_body(&self, id: &str) -> Result<Option<String>> {
        nodes::symbol_body(&*self.conn()?, id)
    }

    fn edges(&self, ids: &[String], types: &[EdgeType], dir: Direction) -> Result<Vec<EdgeRec>> {
        traverse::edges(&*self.conn()?, ids, types, dir)
    }

    fn callers(&self, id: &str, depth: u8) -> Result<Vec<Hit>> {
        traverse::callers(&*self.conn()?, id, depth)
    }

    fn unresolved_out(&self, id: &str) -> Result<i64> {
        traverse::unresolved_out(&*self.conn()?, id)
    }

    fn stats(&self) -> Result<Vec<(String, i64)>> {
        meta::stats(&*self.conn()?)
    }

    fn raw(&self, cypher: &str) -> Result<String> {
        // The query may write, so it waits its turn like any other writer. Most only read,
        // which a full disk is no reason against.
        let _writer = self.write_lock();
        Ok(self.conn()?.query(cypher)?.to_string())
    }

    fn put_usage(&self, rec: &UsageRecord) -> Result<()> {
        self.write(|conn| usage::put_usage(conn, rec))
    }

    fn list_usage(&self, since: i64) -> Result<Vec<UsageRecord>> {
        usage::list_usage(&*self.conn()?, since)
    }

    fn get_usage(&self, id: &str) -> Result<Option<UsageRecord>> {
        usage::get_usage(&*self.conn()?, id)
    }

    fn put_handoff(&self, note: &HandoffNote) -> Result<()> {
        self.write(|conn| usage::put_handoff(conn, note))
    }

    fn latest_handoffs(&self, limit: usize) -> Result<Vec<HandoffNote>> {
        usage::latest_handoffs(&*self.conn()?, limit)
    }

    fn search_in(&self, text: &str, service: Option<&str>, limit: usize) -> Result<Vec<Hit>> {
        search::search_in(&*self.conn()?, self.fts_enabled(), text, service, limit)
    }

    fn reach(
        &self,
        ids: &[String],
        types: &[EdgeType],
        dir: Direction,
        depth: u8,
        limit: usize,
    ) -> Result<Vec<(NodeRec, u8)>> {
        traverse::reach(&*self.conn()?, ids, types, dir, depth, limit)
    }

    fn shortest_path(&self, from: &str, to: &str, types: &[EdgeType], max_depth: u8) -> Result<Option<Vec<EdgeRec>>> {
        traverse::shortest_path(&*self.conn()?, from, to, types, max_depth)
    }

    fn symbol_graph(&self) -> Result<Vec<(String, String, EdgeType, f64)>> {
        traverse::symbol_graph(&*self.conn()?)
    }

    fn set_metrics(&self, metrics: &[SymbolMetrics]) -> Result<()> {
        self.write_txn(|conn| metrics::set_metrics(conn, metrics))
    }

    fn ranked_symbols(&self) -> Result<usize> {
        metrics::ranked(&*self.conn()?)
    }

    fn metrics(&self, ids: &[String]) -> Result<Vec<SymbolMetrics>> {
        metrics::metrics(&*self.conn()?, ids)
    }

    fn top_ranked(&self, service: Option<&str>, community: Option<i64>, limit: usize) -> Result<Vec<Hit>> {
        metrics::top_ranked(&*self.conn()?, service, community, limit)
    }

    fn facts_of(&self, symbol_ids: &[String], kind: &str) -> Result<Vec<FactSite>> {
        index::facts_of(&*self.conn()?, symbol_ids, kind)
    }

    fn facts_of_kind(&self, kind: &str) -> Result<Vec<FactSite>> {
        index::facts_of_kind(&*self.conn()?, kind)
    }

    fn calls_named(&self, names: &[String], most: usize) -> Result<Vec<CallSite>> {
        sites::calls_named(&*self.conn()?, names, most)
    }

    fn calls_made_by(&self, symbol_ids: &[String], most: usize) -> Result<Vec<CallSite>> {
        sites::calls_made_by(&*self.conn()?, symbol_ids, most)
    }

    fn imports_of(&self, paths: &[String]) -> Result<Vec<ImportSite>> {
        sites::imports_of(&*self.conn()?, paths)
    }

    fn renamed_imports(&self) -> Result<Vec<ImportSite>> {
        sites::renamed_imports(&*self.conn()?)
    }

    fn symbols_named(&self, names: &[String], most: usize) -> Result<Vec<NodeRec>> {
        nodes::symbols_named(&*self.conn()?, names, most)
    }

    fn search_texts(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        search::search_texts(&*self.conn()?, ids)
    }

    fn symbol_names(&self, kinds: &[&str]) -> Result<Vec<String>> {
        nodes::symbol_names(&*self.conn()?, kinds)
    }

    fn uses_of_files(&self, endings: &[&str]) -> Result<Vec<(String, String)>> {
        traverse::uses_of_files(&*self.conn()?, endings)
    }

    fn guessed_uses_of_files(&self, endings: &[&str]) -> Result<Vec<(String, String)>> {
        traverse::guessed_uses_of_files(&*self.conn()?, endings)
    }

    fn schema(&self) -> Result<Schema> {
        databases::schema(&*self.conn()?)
    }

    fn schema_sites(&self) -> Result<Vec<SchemaSite>> {
        index::schema_sites(&*self.conn()?)
    }

    fn symbol_counts(&self) -> Result<Vec<(String, bool, i64)>> {
        sites::symbol_counts(&*self.conn()?)
    }

    fn put_memory(&self, m: &MemoryRec) -> Result<()> {
        self.check_writable(&schema::MEMORY_FTS)?;
        self.write_txn(|conn| memory::put(conn, m))?;
        self.index_table(&schema::MEMORY_FTS)
    }

    fn get_memories(&self, ids: &[String]) -> Result<Vec<MemoryRec>> {
        memory::get(&*self.conn()?, ids)
    }

    fn search_memories(&self, text: &str, limit: usize, include_expired: bool) -> Result<Vec<(MemoryRec, f64)>> {
        memory::search(&*self.conn()?, self.fts_enabled(), text, limit, include_expired)
    }

    fn memories_mentioning(&self, node_ids: &[String], limit: usize) -> Result<Vec<(MemoryRec, i64)>> {
        memory::mentioning(&*self.conn()?, node_ids, limit)
    }

    fn recent_memories(&self, kind: Option<&str>, tags: &[String], limit: usize) -> Result<Vec<MemoryRec>> {
        memory::recent(&*self.conn()?, kind, tags, limit)
    }

    fn memories_by_key(&self, key: &str) -> Result<Vec<MemoryRec>> {
        memory::by_key(&*self.conn()?, key)
    }

    fn memory_counts(&self) -> Result<(i64, i64)> {
        memory::counts(&*self.conn()?)
    }

    fn put_page(&self, page: &PageRec) -> Result<()> {
        self.check_writable(&schema::PAGE_FTS)?;
        self.write_txn(|conn| pages::put(conn, page))?;
        self.index_table(&schema::PAGE_FTS)
    }

    fn get_page(&self, slug: &str) -> Result<Option<PageRec>> {
        pages::get(&*self.conn()?, slug)
    }

    fn list_pages(&self) -> Result<Vec<PageRec>> {
        pages::list(&*self.conn()?)
    }

    fn search_pages(&self, text: &str, limit: usize) -> Result<Vec<(PageRec, f64)>> {
        pages::search(&*self.conn()?, self.fts_enabled(), text, limit)
    }

    fn delete_page(&self, slug: &str) -> Result<()> {
        self.check_writable(&schema::PAGE_FTS)?;
        self.write_txn(|conn| pages::delete(conn, slug))
    }

    fn put_records(&self, items: &[AppRecord]) -> Result<()> {
        self.write_txn(|conn| records::put(conn, items))
    }

    fn get_record(&self, kind: &str, id: &str) -> Result<Option<AppRecord>> {
        records::get(&*self.conn()?, kind, id)
    }

    fn list_records(&self, kind: &str, owner: &str, after: i64) -> Result<Vec<AppRecord>> {
        records::list(&*self.conn()?, kind, owner, after)
    }

    fn delete_record(&self, kind: &str, id: &str) -> Result<()> {
        self.write_txn(|conn| records::delete(conn, kind, id))
    }

    fn delete_records(&self, kind: &str, owner: &str) -> Result<()> {
        self.write_txn(|conn| records::delete_of(conn, kind, owner))
    }

    fn set_embeddings(&self, table: VectorTable, items: &[(String, Vec<f32>)]) -> Result<()> {
        self.write_txn(|conn| vectors::set_embeddings(conn, table, items))
    }

    fn missing_embeddings(&self, table: VectorTable, limit: usize) -> Result<Vec<(String, String)>> {
        vectors::missing(&*self.conn()?, table, limit)
    }

    fn vector_search(
        &self,
        table: VectorTable,
        query: &[f32],
        limit: usize,
        min_similarity: f64,
    ) -> Result<Vec<(String, f64)>> {
        vectors::search(&*self.conn()?, table, query, limit, min_similarity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkpoint_does_not_run_beside_a_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.lbug");
        let store = Store::open_without_fts(&path).unwrap();
        store
            .write(|conn| values::run(conn, "CREATE (:Meta {key: 'a', value: 'b'});"))
            .unwrap();
        let reading = store.conn().unwrap();
        assert!(!store.checkpoint().unwrap());
        assert!(log::is_left(&path), "the log stays");
        drop(reading);
        assert!(store.checkpoint().unwrap());
        assert!(!log::is_left(&path));
    }

    /// The disk behind `/dev` of a Mac is always full.
    #[cfg(target_os = "macos")]
    #[test]
    fn nothing_is_written_on_a_full_disk_and_all_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_without_fts(&dir.path().join("graph.lbug")).unwrap();
        store.set_repository("/shop", "c0ffee1").unwrap();
        let elsewhere = FileClaim(Some(PathBuf::from("/dev/graph.lbug")));
        let claim = std::mem::replace(&mut store.claim, elsewhere);
        let error = store.set_repository("/shop", "c0ffee2").unwrap_err().to_string();
        let said = "the disk is nearly full: this can need 1 MB beside /dev/graph.lbug, and 0 MB are free";
        assert!(error.starts_with(said), "{error}");
        let stored = Some(("/shop".to_string(), "c0ffee1".to_string()));
        assert_eq!(store.repository().unwrap(), stored);
        assert!(store
            .raw("MATCH (r:Repository) RETURN r.path;")
            .unwrap()
            .contains("/shop"));
        store.claim = claim;
        store.set_repository("/shop", "c0ffee2").unwrap();
    }
}
