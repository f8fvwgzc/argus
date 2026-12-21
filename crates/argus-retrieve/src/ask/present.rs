//! The graph without the files that are gone.
//!
//! An answer may come from a graph that is older than the files. A use in a
//! file that was deleted since is no use any more, whatever the graph holds,
//! so nothing that stood in such a file is read: not by a rule, not by the
//! check of its proof and not by a count.

use anyhow::{bail, Result};
use argus_core::{
    CallSite, Direction, EdgeRec, EdgeType, FileInfo, HandoffNote, Hit, ImportSite, IndexRun, NodeLabel, NodeRec,
    ParsedFile, ResolveInput, Resolved, UsageRecord,
};
use argus_store::GraphStore;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// A graph that is only read, and keeps quiet about what stood in `gone`.
pub(super) struct Present<'a> {
    pub graph: &'a dyn GraphStore,
    pub gone: &'a HashSet<String>,
}

impl Present<'_> {
    fn is_here(&self, path: &str) -> bool {
        !self.gone.contains(path)
    }

    /// The nodes that are left. An endpoint stands where its first handler
    /// does; another handler of it may be left. A table and a queue stand in no
    /// file: they are left as long as something names them.
    fn left(&self, nodes: Vec<NodeRec>, all: bool) -> Result<Vec<NodeRec>> {
        let data = |n: &NodeRec| all && matches!(n.label, NodeLabel::DbTable | NodeLabel::Queue);
        let ids: Vec<String> = nodes
            .iter()
            .filter(|n| data(n) || (n.label == NodeLabel::ApiEndpoint && !self.is_here(&n.file_path)))
            .map(|n| n.id.clone())
            .collect();
        let mut named: HashSet<String> = HashSet::new();
        let mut handled: HashMap<String, (String, i64, i64)> = HashMap::new();
        if !ids.is_empty() {
            for e in self.edges(&ids, &[], Direction::In)? {
                if e.edge_type == EdgeType::ExposesApi {
                    let at = (e.evidence_file, e.start_line, e.end_line);
                    let first = handled.entry(e.to).or_insert_with(|| at.clone());
                    if at < *first {
                        *first = at;
                    }
                } else {
                    named.insert(e.to);
                }
            }
        }
        Ok(nodes
            .into_iter()
            .filter_map(|mut n| {
                if data(&n) {
                    return named.contains(&n.id).then_some(n);
                }
                if self.is_here(&n.file_path) {
                    return Some(n);
                }
                (n.file_path, n.start_line, n.end_line) = handled.remove(&n.id)?;
                Some(n)
            })
            .collect())
    }

    fn hits(&self, mut hits: Vec<Hit>) -> Vec<Hit> {
        hits.retain(|h| self.is_here(&h.file_path));
        hits
    }
}

/// What the methods say that would write.
const READ_ONLY: &str = "a question only reads the graph";

impl GraphStore for Present<'_> {
    fn file_hashes(&self) -> Result<HashMap<String, (String, String)>> {
        let mut files = self.graph.file_hashes()?;
        files.retain(|path, _| self.is_here(path));
        Ok(files)
    }
    fn file_info(&self, path: &str) -> Result<Option<FileInfo>> {
        Ok(self.graph.file_info(path)?.filter(|_| self.is_here(path)))
    }
    fn repository(&self) -> Result<Option<(String, String)>> {
        self.graph.repository()
    }
    fn last_run(&self) -> Result<Option<IndexRun>> {
        self.graph.last_run()
    }
    fn fts_enabled(&self) -> bool {
        self.graph.fts_enabled()
    }
    fn search(&self, text: &str, limit: usize) -> Result<Vec<Hit>> {
        Ok(self.hits(self.graph.search(text, limit)?))
    }
    fn find(&self, needle: &str) -> Result<Vec<Hit>> {
        Ok(self.hits(self.graph.find(needle)?))
    }
    fn find_prefix(&self, prefix: &str, limit: usize) -> Result<Vec<Hit>> {
        Ok(self.hits(self.graph.find_prefix(prefix, limit)?))
    }
    fn nodes(&self, ids: &[String]) -> Result<Vec<NodeRec>> {
        self.left(self.graph.nodes(ids)?, false)
    }
    fn nodes_by_label(&self, label: NodeLabel, limit: usize) -> Result<Vec<NodeRec>> {
        self.left(self.graph.nodes_by_label(label, limit)?, true)
    }
    fn symbols_in_file(&self, path: &str) -> Result<Vec<NodeRec>> {
        if self.is_here(path) {
            self.graph.symbols_in_file(path)
        } else {
            Ok(Vec::new())
        }
    }
    fn symbols_of_file(&self, path: &str) -> Result<Vec<NodeRec>> {
        if self.is_here(path) {
            self.graph.symbols_of_file(path)
        } else {
            Ok(Vec::new())
        }
    }
    fn symbol_body(&self, id: &str) -> Result<Option<String>> {
        self.graph.symbol_body(id)
    }
    fn edges(&self, ids: &[String], types: &[EdgeType], dir: Direction) -> Result<Vec<EdgeRec>> {
        let mut edges = self.graph.edges(ids, types, dir)?;
        edges.retain(|e| self.is_here(&e.evidence_file));
        Ok(edges)
    }
    fn calls_named(&self, names: &[String], most: usize) -> Result<Vec<CallSite>> {
        let mut calls = self.graph.calls_named(names, most)?;
        calls.retain(|c| self.is_here(&c.file_path));
        Ok(calls)
    }
    fn calls_made_by(&self, symbol_ids: &[String], most: usize) -> Result<Vec<CallSite>> {
        let mut calls = self.graph.calls_made_by(symbol_ids, most)?;
        calls.retain(|c| self.is_here(&c.file_path));
        Ok(calls)
    }
    fn imports_of(&self, paths: &[String]) -> Result<Vec<ImportSite>> {
        let mut imports = self.graph.imports_of(paths)?;
        imports.retain(|i| self.is_here(&i.file_path));
        Ok(imports)
    }
    fn symbols_named(&self, names: &[String], most: usize) -> Result<Vec<NodeRec>> {
        let mut found = self.graph.symbols_named(names, most)?;
        found.retain(|n| self.is_here(&n.file_path));
        Ok(found)
    }
    fn symbol_counts(&self) -> Result<Vec<(String, bool, i64)>> {
        let mut counts: BTreeMap<(String, bool), i64> = BTreeMap::new();
        for (kind, is_test, n) in self.graph.symbol_counts()? {
            *counts.entry((kind, is_test)).or_default() += n;
        }
        for path in self.gone {
            for n in self.graph.symbols_of_file(path)? {
                *counts.entry((n.kind, n.is_test)).or_default() -= 1;
            }
        }
        Ok(counts
            .into_iter()
            .map(|((kind, is_test), n)| (kind, is_test, n))
            .collect())
    }

    // What a question does not need.
    fn checkpoint(&self) -> Result<bool> {
        bail!(READ_ONLY)
    }
    fn copy_code(&self, _: &Path, _: &str, _: i64) -> Result<bool> {
        bail!(READ_ONLY)
    }
    fn delete_file(&self, _: &str) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn delete_files(&self, _: &[String]) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn insert_parsed(&self, _: &ParsedFile, _: &str, _: i64) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn load_resolve_input(&self) -> Result<ResolveInput> {
        bail!(READ_ONLY)
    }
    fn replace_edges(&self, _: &Resolved, _: &str, _: i64) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn set_repository(&self, _: &str, _: &str) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn begin_run(&self, _: i64) -> Result<String> {
        bail!(READ_ONLY)
    }
    fn finish_run(&self, _: &str, _: i64, _: &str, _: i64) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn install_fts(&self) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn callers(&self, _: &str, _: u8) -> Result<Vec<Hit>> {
        bail!(READ_ONLY)
    }
    fn unresolved_out(&self, _: &str) -> Result<i64> {
        bail!(READ_ONLY)
    }
    fn stats(&self) -> Result<Vec<(String, i64)>> {
        bail!(READ_ONLY)
    }
    fn raw(&self, _: &str) -> Result<String> {
        bail!(READ_ONLY)
    }
    fn put_usage(&self, _: &UsageRecord) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn list_usage(&self, _: i64) -> Result<Vec<UsageRecord>> {
        bail!(READ_ONLY)
    }
    fn get_usage(&self, _: &str) -> Result<Option<UsageRecord>> {
        bail!(READ_ONLY)
    }
    fn put_handoff(&self, _: &HandoffNote) -> Result<()> {
        bail!(READ_ONLY)
    }
    fn latest_handoffs(&self, _: usize) -> Result<Vec<HandoffNote>> {
        bail!(READ_ONLY)
    }
}
