//! The storage contract. Every other crate reaches the database through this
//! trait; only `argus-store` imports `lbug`.

use anyhow::{bail, Result};
use argus_core::schema::{Schema, SchemaSite};
use argus_core::{
    AppRecord, CallSite, Direction, EdgeRec, EdgeType, FileInfo, HandoffNote, Hit, ImportSite, IndexRun, MemoryRec,
    NodeLabel, NodeRec, PageRec, ParsedFile, ResolveInput, Resolved, SymbolMetrics, UsageRecord, VectorTable,
};
use std::collections::HashMap;
use std::path::Path;

pub trait GraphStore: Send + Sync {
    // ---- indexing -------------------------------------------------------

    /// path -> (service, content hash) for every indexed file.
    fn file_hashes(&self) -> Result<HashMap<String, (String, String)>>;

    fn file_info(&self, path: &str) -> Result<Option<FileInfo>>;

    /// Write the log back into the database file, so that a process stopped
    /// from now on leaves nothing to recover. Waits a moment for what uses
    /// the store to finish; false when something still did, and nothing was
    /// done: the log stays, and the next checkpoint writes it back. (LadybugDB
    /// can checkpoint beside a reader, but keeps the log then, and a process
    /// killed at the wrong moment of it leaves a file that does not open.)
    fn checkpoint(&self) -> Result<bool>;

    /// A new database at `to` with the files and symbols of this one, for another
    /// checkout of the same code, also while this one is open. What belongs to
    /// this checkout alone does not go along: its path, its runs, and all facts,
    /// pages, counts and records but those of the kind `kept_records`. The edges
    /// are those of this checkout until the next [`GraphStore::replace_edges`].
    /// False when something used the store for too long, and nothing was done.
    fn copy_code(&self, to: &Path, kept_records: &str, now: i64) -> Result<bool>;

    /// Fails, in words for the user, when fewer than `bytes` are free on the disk of the
    /// graph. To be asked before much is written: a write that finds no room can end the
    /// whole program.
    fn check_room(&self, _bytes: u64) -> Result<()> {
        Ok(())
    }

    /// Remove a file and everything extracted from it (symbols, call sites,
    /// import sites, fact sites, schema sites and the edges that touch its symbols).
    fn delete_file(&self, path: &str) -> Result<()>;

    /// [`GraphStore::delete_file`] for many files: each table is read once
    /// per few hundred files, not once per file. A path that is not indexed
    /// removes nothing.
    fn delete_files(&self, paths: &[String]) -> Result<()>;

    /// Insert one parsed file in a single transaction: the File node, its
    /// Symbols, the staged call, import, fact and schema sites, the Service node for
    /// `file.service` if missing, and the CONTAINS edges
    /// (Repository -> Service -> File -> Symbol). `commit` is the repository
    /// HEAD ("" outside git); `now` is unix seconds.
    ///
    /// A file that is indexed is brought in line with what was parsed: a symbol
    /// that it still has stays, with its edges, its rank and its embedding (while
    /// that is one of the same text).
    fn insert_parsed(&self, parsed: &ParsedFile, commit: &str, now: i64) -> Result<()>;

    /// Insert many parsed files. The default calls [`insert_parsed`](Self::insert_parsed)
    /// per file; an adapter may override it with a bulk load (`COPY FROM`).
    fn insert_parsed_bulk(&self, parsed: &[ParsedFile], commit: &str, now: i64) -> Result<()> {
        for p in parsed {
            self.insert_parsed(p, commit, now)?;
        }
        Ok(())
    }

    /// What the resolver needs besides the calls, which [`each_call`](Self::each_call)
    /// hands over. What it does not read is left empty: docs, the hashes of the
    /// files, and nearly all bodies.
    fn load_resolve_input(&self) -> Result<ResolveInput>;

    /// Every call site, one after another, in no order and without its id. A large
    /// repository has a million of them, more than all else that is known of it, so
    /// they are never there all at once.
    fn each_call(&self, _take: &mut dyn FnMut(CallSite)) -> Result<()> {
        bail!("each_call is not implemented by this store")
    }

    /// Replace all derived data with `resolved`: every non-CONTAINS edge with its
    /// provenance, and every ApiEndpoint, DbTable, Queue and placeholder
    /// (`kind = 'unresolved'`) Symbol node. What is stored as `resolved` has it is
    /// not written again, so an edge keeps the commit and the time of the run that
    /// made it as it is. Calling it twice with the same input leaves
    /// the same graph. `resolved.schema` is stored with it: a table it describes
    /// is a DbTable node, also one that is missing in `resolved.nodes`.
    fn replace_edges(&self, resolved: &Resolved, commit: &str, now: i64) -> Result<()>;

    /// Record the indexed repository root and its HEAD commit.
    fn set_repository(&self, path: &str, head_commit: &str) -> Result<()>;

    /// (path, head commit) of the indexed repository, if any.
    fn repository(&self) -> Result<Option<(String, String)>>;

    /// Start an IndexRun with status `running`; returns its id.
    fn begin_run(&self, now: i64) -> Result<String>;

    fn finish_run(&self, run_id: &str, now: i64, status: &str, files_changed: i64) -> Result<()>;

    fn last_run(&self) -> Result<Option<IndexRun>>;

    /// True when an older version of Argus made the graph, the update emptied
    /// it, and nothing was indexed since.
    fn is_emptied(&self) -> Result<bool> {
        Ok(false)
    }

    // ---- search and lookup ----------------------------------------------

    /// True when the `fts` extension is loaded and search uses BM25.
    fn fts_enabled(&self) -> bool;

    /// Download and install the `fts` extension, then build the index.
    fn install_fts(&self) -> Result<()>;

    /// Seed search over symbol name, qualified name, signature and doc. BM25
    /// when the fts extension is loaded, otherwise a substring match. Modules
    /// and placeholders are not returned. Highest score first.
    fn search(&self, text: &str, limit: usize) -> Result<Vec<Hit>>;

    /// Symbols whose id, qualified name or name equals `needle`.
    fn find(&self, needle: &str) -> Result<Vec<Hit>>;

    /// Symbols whose name starts with `prefix` (case-insensitive).
    fn find_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<Hit>>;

    /// Nodes of any label by id. Unknown ids are skipped. Order is not guaranteed.
    fn nodes(&self, ids: &[String]) -> Result<Vec<NodeRec>>;

    fn nodes_by_label(&self, label: NodeLabel, limit: usize) -> Result<Vec<NodeRec>>;

    /// Symbols defined in a file, ordered by start line.
    fn symbols_in_file(&self, path: &str) -> Result<Vec<NodeRec>>;

    /// The same symbols as [`symbols_in_file`](Self::symbols_in_file), found
    /// from the file's own node: what it costs follows the file, not the size
    /// of the graph. For a reader that must not wait.
    fn symbols_of_file(&self, path: &str) -> Result<Vec<NodeRec>> {
        self.symbols_in_file(path)
    }

    /// What [`symbols_of_file`](Self::symbols_of_file) gives for each of these files, by its path.
    fn symbols_of_files(&self, paths: &[&str]) -> Result<HashMap<String, Vec<NodeRec>>> {
        let of_file = |path: &&str| Ok((path.to_string(), self.symbols_of_file(path)?));
        paths.iter().map(of_file).collect()
    }

    /// What depends on symbol `id` by an edge written in the source (a static
    /// call, reference, base or interface): for each edge the file it is
    /// written in, and whether the symbol it starts at is a test. At most
    /// `most`, by the id of that symbol; as many as that means there may be more.
    /// What it costs follows the edges of `id`, not the size of the graph.
    fn users_of(&self, id: &str, most: usize) -> Result<Vec<(String, bool)>> {
        let _ = (id, most);
        bail!("users_of is not implemented by this store")
    }

    /// As [`users_of`](Self::users_of), for the edges that were found by the
    /// name alone (`inferred`): uses that are likely and not certain.
    fn guessed_users_of(&self, id: &str, most: usize) -> Result<Vec<(String, bool)>> {
        let _ = (id, most);
        Ok(Vec::new())
    }

    /// What symbol `id` calls or names by an edge written in the source, as (name,
    /// file it is defined in), at most `most`, by the id of what is named. It costs as
    /// little as [`users_of`](Self::users_of).
    fn used_by(&self, id: &str, most: usize) -> Result<Vec<(String, String)>> {
        let _ = (id, most);
        bail!("used_by is not implemented by this store")
    }

    /// Stored source text of a symbol.
    fn symbol_body(&self, id: &str) -> Result<Option<String>>;

    // ---- traversal ------------------------------------------------------

    /// One hop. All edges of the given types that start at (`Out`) or end at
    /// (`In`) any of `ids`. An empty `types` means every type except CONTAINS.
    fn edges(&self, ids: &[String], types: &[EdgeType], dir: Direction) -> Result<Vec<EdgeRec>>;

    /// Reverse CALLS traversal with a variable-length match: every symbol that
    /// reaches `id` within `depth` hops (1..=6). `score` is the lowest hop count.
    fn callers(&self, id: &str, depth: u8) -> Result<Vec<Hit>>;

    /// Number of unresolved edges leaving a symbol.
    fn unresolved_out(&self, id: &str) -> Result<i64>;

    // ---- meta -----------------------------------------------------------

    /// Counts of nodes and of edges by type and provenance, as (label, count).
    fn stats(&self) -> Result<Vec<(String, i64)>>;

    /// Run a raw Cypher query and return the printed result table.
    fn raw(&self, cypher: &str) -> Result<String>;

    // ---- usage log and handoff notes ------------------------------------

    /// Insert or replace a usage record by id.
    fn put_usage(&self, rec: &UsageRecord) -> Result<()>;

    /// Usage records with `started_at >= since`, oldest first.
    fn list_usage(&self, since: i64) -> Result<Vec<UsageRecord>>;

    /// The usage record with this id, if there is one.
    fn get_usage(&self, id: &str) -> Result<Option<UsageRecord>>;

    fn put_handoff(&self, note: &HandoffNote) -> Result<()>;

    /// Most recent handoff notes, newest first.
    fn latest_handoffs(&self, limit: usize) -> Result<Vec<HandoffNote>>;

    // ---- ranked search and in-database traversal -------------------------

    /// Like [`search`](Self::search), restricted to one service when given. The
    /// query is split with `argus_core::split_words`, so `order handler` finds
    /// `getOrderHandler`.
    fn search_in(&self, text: &str, service: Option<&str>, limit: usize) -> Result<Vec<Hit>> {
        let _ = (text, service, limit);
        bail!("search_in is not implemented by this store")
    }

    /// What the full-text index reads of each of these symbols besides its raw
    /// columns: words in small letters, by symbol. Ids that are no symbol are left out.
    fn search_texts(&self, ids: &[String]) -> Result<HashMap<String, String>> {
        let _ = ids;
        bail!("search_texts is not implemented by this store")
    }

    /// Nodes reachable from `ids` over `types` in one direction within `depth`
    /// hops (1..=6), with the lowest hop count, nearest first, at most `limit`.
    /// The start nodes are not returned. Placeholders are not returned.
    fn reach(
        &self,
        ids: &[String],
        types: &[EdgeType],
        dir: Direction,
        depth: u8,
        limit: usize,
    ) -> Result<Vec<(NodeRec, u8)>> {
        let _ = (ids, types, dir, depth, limit);
        bail!("reach is not implemented by this store")
    }

    /// One shortest path from `from` to `to` following `types` along their
    /// direction, at most `max_depth` hops, as its edges in order. `None` when
    /// there is none.
    fn shortest_path(&self, from: &str, to: &str, types: &[EdgeType], max_depth: u8) -> Result<Option<Vec<EdgeRec>>> {
        let _ = (from, to, types, max_depth);
        bail!("shortest_path is not implemented by this store")
    }

    /// Every stored edge between two Symbols that is not CONTAINS and not
    /// unresolved, as (from, to, type, confidence). Input of the ranking step.
    fn symbol_graph(&self) -> Result<Vec<(String, String, EdgeType, f64)>> {
        bail!("symbol_graph is not implemented by this store")
    }

    /// Store rank, community and degree of one ranking run. Unknown ids are
    /// skipped; symbols not listed go back to rank 0, community -1, degree 0.
    fn set_metrics(&self, metrics: &[SymbolMetrics]) -> Result<()> {
        let _ = metrics;
        bail!("set_metrics is not implemented by this store")
    }

    /// How many symbols have the numbers that [`set_metrics`](Self::set_metrics) stores.
    fn ranked_symbols(&self) -> Result<usize> {
        bail!("ranked_symbols is not implemented by this store")
    }

    /// Stored metrics of the given symbols. Unknown ids are skipped.
    fn metrics(&self, ids: &[String]) -> Result<Vec<SymbolMetrics>> {
        let _ = ids;
        bail!("metrics is not implemented by this store")
    }

    /// Symbols by stored rank, highest first, optionally within one service or
    /// one community. Modules, tests and placeholders are excluded. `score` is the rank.
    fn top_ranked(&self, service: Option<&str>, community: Option<i64>, limit: usize) -> Result<Vec<Hit>> {
        let _ = (service, community, limit);
        bail!("top_ranked is not implemented by this store")
    }

    /// Fact sites of the given kind attached to the given symbols.
    fn facts_of(&self, symbol_ids: &[String], kind: &str) -> Result<Vec<argus_core::FactSite>> {
        let _ = (symbol_ids, kind);
        bail!("facts_of is not implemented by this store")
    }

    /// Every fact site of a kind, in the order of the files. For the kinds that say
    /// something of a file or a type as a whole ([`fact::ROLE`](argus_core::fact::ROLE),
    /// [`fact::MEMBERS`](argus_core::fact::MEMBERS)). Empty for a store that keeps none.
    fn facts_of_kind(&self, kind: &str) -> Result<Vec<argus_core::FactSite>> {
        let _ = kind;
        Ok(Vec::new())
    }

    // ---- what the source says, before resolution -------------------------

    /// Call sites that call one of `names`, in source order, at most `most`.
    /// Also those that gave no edge, because the name says too little.
    fn calls_named(&self, names: &[String], most: usize) -> Result<Vec<CallSite>> {
        let _ = (names, most);
        bail!("calls_named is not implemented by this store")
    }

    /// Call sites inside the given symbols, in source order, at most `most`.
    fn calls_made_by(&self, symbol_ids: &[String], most: usize) -> Result<Vec<CallSite>> {
        let _ = (symbol_ids, most);
        bail!("calls_made_by is not implemented by this store")
    }

    /// The import statements of the given files, by file and module.
    fn imports_of(&self, paths: &[String]) -> Result<Vec<ImportSite>> {
        let _ = paths;
        bail!("imports_of is not implemented by this store")
    }

    /// The imports that give a thing another name than it has where it is written, by file and
    /// module: `open` as `open_store`. Empty for a store that keeps none.
    fn renamed_imports(&self) -> Result<Vec<ImportSite>> {
        Ok(Vec::new())
    }

    /// Symbols called one of `names`, by file and line, at most `most`.
    /// [`find`](Self::find) for many names with one read.
    fn symbols_named(&self, names: &[String], most: usize) -> Result<Vec<NodeRec>> {
        let _ = (names, most);
        bail!("symbols_named is not implemented by this store")
    }

    /// The names of the symbols of these kinds outside tests, each once, in the
    /// order of the alphabet.
    fn symbol_names(&self, kinds: &[&str]) -> Result<Vec<String>> {
        let _ = kinds;
        bail!("symbol_names is not implemented by this store")
    }

    /// Which files use the symbols of files with one of these endings
    /// (`.tsx`), by an edge written in the source, as (symbol, file), each pair
    /// once and in order. The own file of a symbol and tests are left out.
    fn uses_of_files(&self, endings: &[&str]) -> Result<Vec<(String, String)>> {
        let _ = endings;
        bail!("uses_of_files is not implemented by this store")
    }

    /// As [`uses_of_files`](Self::uses_of_files), for the edges that were found by the
    /// name alone (`inferred`): uses that are likely and not certain.
    fn guessed_uses_of_files(&self, endings: &[&str]) -> Result<Vec<(String, String)>> {
        let _ = endings;
        Ok(Vec::new())
    }

    /// The databases the files describe, as the last
    /// [`replace_edges`](Self::replace_edges) was given them. Empty when there
    /// are none, and for a store that keeps none.
    fn schema(&self) -> Result<Schema> {
        Ok(Schema::default())
    }

    /// What the files say about their databases, statement by statement: what
    /// [`schema`](Self::schema) is worked out from. Empty for a store that keeps none.
    fn schema_sites(&self) -> Result<Vec<SchemaSite>> {
        Ok(Vec::new())
    }

    /// Number of symbols per kind, production and test code apart, as
    /// (kind, in test code, count). Placeholders are not counted.
    fn symbol_counts(&self) -> Result<Vec<(String, bool, i64)>> {
        bail!("symbol_counts is not implemented by this store")
    }

    // ---- long-term memory -----------------------------------------------

    /// Insert or replace a fact by id, with its MENTIONS edges to the nodes in
    /// `links` that exist.
    fn put_memory(&self, m: &MemoryRec) -> Result<()> {
        let _ = m;
        bail!("put_memory is not implemented by this store")
    }

    /// Facts by id. Unknown ids are skipped.
    fn get_memories(&self, ids: &[String]) -> Result<Vec<MemoryRec>> {
        let _ = ids;
        bail!("get_memories is not implemented by this store")
    }

    /// Keyword search over fact text, key and tags, best first with a score.
    /// Expired facts are returned only when `include_expired` is set.
    fn search_memories(&self, text: &str, limit: usize, include_expired: bool) -> Result<Vec<(MemoryRec, f64)>> {
        let _ = (text, limit, include_expired);
        bail!("search_memories is not implemented by this store")
    }

    /// Current facts that mention any of the given nodes, with the number of
    /// those nodes each fact mentions, most shared first.
    fn memories_mentioning(&self, node_ids: &[String], limit: usize) -> Result<Vec<(MemoryRec, i64)>> {
        let _ = (node_ids, limit);
        bail!("memories_mentioning is not implemented by this store")
    }

    /// Current facts, newest `valid_at` first, optionally of one kind or
    /// carrying any of the given tags.
    fn recent_memories(&self, kind: Option<&str>, tags: &[String], limit: usize) -> Result<Vec<MemoryRec>> {
        let _ = (kind, tags, limit);
        bail!("recent_memories is not implemented by this store")
    }

    /// Current facts with exactly this key.
    fn memories_by_key(&self, key: &str) -> Result<Vec<MemoryRec>> {
        let _ = key;
        bail!("memories_by_key is not implemented by this store")
    }

    /// Number of stored facts: (current, expired).
    fn memory_counts(&self) -> Result<(i64, i64)> {
        bail!("memory_counts is not implemented by this store")
    }

    // ---- pages ------------------------------------------------------------

    /// Insert or replace a page by slug.
    fn put_page(&self, page: &PageRec) -> Result<()> {
        let _ = page;
        bail!("put_page is not implemented by this store")
    }

    fn get_page(&self, slug: &str) -> Result<Option<PageRec>> {
        let _ = slug;
        bail!("get_page is not implemented by this store")
    }

    /// Every page, ordered by slug.
    fn list_pages(&self) -> Result<Vec<PageRec>> {
        bail!("list_pages is not implemented by this store")
    }

    /// Keyword search over page title and body, best first with a score.
    fn search_pages(&self, text: &str, limit: usize) -> Result<Vec<(PageRec, f64)>> {
        let _ = (text, limit);
        bail!("search_pages is not implemented by this store")
    }

    fn delete_page(&self, slug: &str) -> Result<()> {
        let _ = slug;
        bail!("delete_page is not implemented by this store")
    }

    // ---- records of the desktop app ----------------------------------------

    /// Insert or replace records by kind and id, all of them or none.
    fn put_records(&self, records: &[AppRecord]) -> Result<()> {
        let _ = records;
        bail!("put_records is not implemented by this store")
    }

    fn get_record(&self, kind: &str, id: &str) -> Result<Option<AppRecord>> {
        let _ = (kind, id);
        bail!("get_record is not implemented by this store")
    }

    /// Records of `kind` whose `seq` is above `after` (`i64::MIN` = all), of
    /// one `owner` or ("") of every owner, ordered by owner, `seq` and id.
    fn list_records(&self, kind: &str, owner: &str, after: i64) -> Result<Vec<AppRecord>> {
        let _ = (kind, owner, after);
        bail!("list_records is not implemented by this store")
    }

    /// Remove one record. An id that names none removes nothing.
    fn delete_record(&self, kind: &str, id: &str) -> Result<()> {
        let _ = (kind, id);
        bail!("delete_record is not implemented by this store")
    }

    /// Remove every record of `kind` that belongs to `owner`.
    fn delete_records(&self, kind: &str, owner: &str) -> Result<()> {
        let _ = (kind, owner);
        bail!("delete_records is not implemented by this store")
    }

    // ---- vectors (optional) ---------------------------------------------

    /// Store embeddings for rows of `table` by id. All vectors of one table
    /// must have the same length. Unknown ids are skipped.
    fn set_embeddings(&self, table: VectorTable, items: &[(String, Vec<f32>)]) -> Result<()> {
        let _ = (table, items);
        bail!("set_embeddings is not implemented by this store")
    }

    /// Ids of rows in `table` that have no embedding yet, at most `limit`,
    /// with the text to embed.
    fn missing_embeddings(&self, table: VectorTable, limit: usize) -> Result<Vec<(String, String)>> {
        let _ = (table, limit);
        bail!("missing_embeddings is not implemented by this store")
    }

    /// Rows of `table` nearest to `query` by cosine similarity, as (id, similarity),
    /// best first, similarity >= `min_similarity`. Empty when the table has no embeddings.
    fn vector_search(
        &self,
        table: VectorTable,
        query: &[f32],
        limit: usize,
        min_similarity: f64,
    ) -> Result<Vec<(String, f64)>> {
        let _ = (table, query, limit, min_similarity);
        bail!("vector_search is not implemented by this store")
    }
}
