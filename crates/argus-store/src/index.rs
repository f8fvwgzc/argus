//! What the indexer writes and the resolver reads: files, symbols and the
//! staged call, import, fact and schema sites.

use crate::nodes::{distinct, insert, ID_CHUNK};
use crate::values::{
    col_b, col_i, col_s, count, each, int, json_list, parse_json_list, rows, st, strings, take_s, Prepared, Row,
};
use crate::vectors::EMBEDDED_COLS;
use anyhow::{anyhow, Context, Result};
use argus_core::schema::SchemaSite;
use argus_core::{
    fact, property, service_id, CallSite, FactSite, FileInfo, FileRec, ImportSite, ParsedFile, ResolveInput, SymbolRec,
};
use lbug::{Connection, Value};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Columns of a fact site, in the order [`fact_site`] expects them.
const FACT_COLS: &str = "x.id, x.symbol_id, x.file_path, x.kind, x.key, x.detail, x.line, x.end_line, x.literal, \
     x.target";

fn fact_site(mut r: Row) -> FactSite {
    FactSite {
        id: take_s(&mut r, 0),
        symbol_id: take_s(&mut r, 1),
        file_path: take_s(&mut r, 2),
        kind: take_s(&mut r, 3),
        key: take_s(&mut r, 4),
        detail: take_s(&mut r, 5),
        line: col_i(&r, 6),
        end_line: col_i(&r, 7),
        literal: col_b(&r, 8),
        target: take_s(&mut r, 9),
    }
}

/// Columns of a schema site, in the order [`schema_site`] expects them.
const SCHEMA_COLS: &str = "x.id, x.symbol_id, x.file_path, x.line, x.end_line, x.seq, x.source, x.certain, x.step, \
     x.after, x.op";

/// A statement that does not read is an error: left out, the tables would come
/// out as if nobody had written it.
fn schema_site(r: &Row) -> Result<SchemaSite> {
    let file_path = col_s(r, 2);
    let damaged = || {
        format!(
            "what the graph holds about the database in {file_path} cannot be read; `argus index --force` reads the \
             file again"
        )
    };
    Ok(SchemaSite {
        id: col_s(r, 0),
        symbol_id: col_s(r, 1),
        line: col_i(r, 3),
        end_line: col_i(r, 4),
        seq: col_i(r, 5),
        source: serde_json::from_str(&col_s(r, 6)).with_context(damaged)?,
        certain: col_b(r, 7),
        step: col_s(r, 8),
        after: parse_json_list(&col_s(r, 9)),
        op: serde_json::from_str(&col_s(r, 10)).with_context(damaged)?,
        file_path,
    })
}

/// Source order: by file, then line, with the id as the last word so the order is total.
fn sort_facts(facts: &mut [FactSite]) {
    facts.sort_by(|a, b| (&a.file_path, a.line, &a.id).cmp(&(&b.file_path, b.line, &b.id)));
}

/// Files written per transaction by a bulk insert. A commit costs a few
/// milliseconds, so batching is what makes a first index of a large
/// repository fast; the batch is small enough to keep a transaction short.
pub(crate) const BULK_BATCH: usize = 200;
/// So many paths are compared with each row. More are joined.
const FEW_PATHS: usize = 8;

pub(crate) fn file_hashes(conn: &Connection) -> Result<HashMap<String, (String, String)>> {
    let mut out = HashMap::new();
    let files = "MATCH (f:File) RETURN f.path, f.service, f.content_hash;";
    each(conn, files, vec![], |mut r| {
        out.insert(take_s(&mut r, 0), (take_s(&mut r, 1), take_s(&mut r, 2)));
        Ok(())
    })?;
    Ok(out)
}

pub(crate) fn file_info(conn: &Connection, path: &str) -> Result<Option<FileInfo>> {
    let found = rows(
        conn,
        "MATCH (f:File) WHERE f.path = $p \
         RETURN f.id, f.path, f.service, f.lang, f.content_hash, f.indexed_commit, f.indexed_at;",
        vec![("p", st(path))],
    )?;
    Ok(found.first().map(|r| FileInfo {
        id: col_s(r, 0),
        path: col_s(r, 1),
        service: col_s(r, 2),
        lang: col_s(r, 3),
        content_hash: col_s(r, 4),
        indexed_commit: col_s(r, 5),
        indexed_at: col_i(r, 6),
    }))
}

/// Remove files and everything extracted from them. Must run inside a transaction.
///
/// The paths are joined against each table, which is read once however many
/// there are: no column but the id has an index, so one statement per file
/// reads every table once per file.
///
/// A Service that has no file left is removed too, unless it is `keep_service`
/// (the service the caller is about to write a file back into).
pub(crate) fn delete_files(conn: &Connection, paths: &[String], keep_service: Option<&str>) -> Result<()> {
    let paths = distinct(paths);
    if paths.is_empty() {
        return Ok(());
    }
    let p = || vec![("paths", strings(&paths))];
    let services: HashSet<String> = rows(
        conn,
        "UNWIND $paths AS p MATCH (f:File) WHERE f.path = p RETURN DISTINCT f.service;",
        p(),
    )?
    .iter()
    .map(|r| col_s(r, 0))
    .collect();
    delete_sites(conn, &paths)?;
    for q in [
        // DETACH also removes every edge that touches the file's symbols.
        "UNWIND $paths AS p MATCH (s:Symbol) WHERE s.file_path = p DETACH DELETE s;",
        "UNWIND $paths AS p MATCH (f:File) WHERE f.path = p DETACH DELETE f;",
    ] {
        rows(conn, q, p())?;
    }
    for service in services.iter().filter(|s| Some(s.as_str()) != keep_service) {
        let left = count(
            conn,
            "MATCH (f:File) WHERE f.service = $s RETURN count(f);",
            vec![("s", st(service))],
        )?;
        if left == 0 {
            rows(
                conn,
                "MATCH (s:Service) WHERE s.id = $id DETACH DELETE s;",
                vec![("id", st(&service_id(service)))],
            )?;
        }
    }
    Ok(())
}

/// The tables with the calls, imports, facts and statements about databases of the
/// files, which are their sites, with their columns in the order of [`site_rows`].
/// The id and the path of the file come first.
const SITES: [(&str, &[&str]); 4] = [
    (
        "CallSite",
        &["id", "file_path", "caller_id", "name", "receiver", "line"],
    ),
    ("ImportSite", &["id", "file_path", "module", "name", "alias"]),
    (
        "FactSite",
        &[
            "id",
            "file_path",
            "symbol_id",
            "kind",
            "key",
            "detail",
            "line",
            "end_line",
            "literal",
            "target",
        ],
    ),
    (
        "SchemaSite",
        &[
            "id",
            "file_path",
            "symbol_id",
            "line",
            "end_line",
            "seq",
            "source",
            "certain",
            "step",
            "after",
            "op",
        ],
    ),
];

/// The sites of a file, for each table of [`SITES`].
fn site_rows(parsed: &ParsedFile) -> Result<[Vec<Row>; SITES.len()]> {
    let calls = parsed.calls.iter().map(|c| {
        vec![
            st(&c.id),
            st(&c.file_path),
            st(&c.caller_id),
            st(&c.name),
            st(&c.receiver),
            int(c.line),
        ]
    });
    let imports = parsed
        .imports
        .iter()
        .map(|i| vec![st(&i.id), st(&i.file_path), st(&i.module), st(&i.name), st(&i.alias)]);
    let facts = parsed.facts.iter().map(|f| {
        vec![
            st(&f.id),
            st(&f.file_path),
            st(&f.symbol_id),
            st(&f.kind),
            st(&f.key),
            st(&f.detail),
            int(f.line),
            int(f.end_line),
            Value::Bool(f.literal),
            st(&f.target),
        ]
    });
    let schema = parsed.schema.iter().map(|s| {
        Ok(vec![
            st(&s.id),
            st(&s.file_path),
            st(&s.symbol_id),
            int(s.line),
            int(s.end_line),
            int(s.seq),
            st(&serde_json::to_string(&s.source)?),
            Value::Bool(s.certain),
            st(&s.step),
            st(&json_list(&s.after)),
            st(&serde_json::to_string(&s.op)?),
        ])
    });
    let mut sites = [
        calls.collect(),
        imports.collect(),
        facts.collect(),
        schema.collect::<Result<Vec<Row>>>()?,
    ];
    // Of two with the same id the first is kept.
    for rows in &mut sites {
        let mut seen = HashSet::new();
        rows.retain(|r| seen.insert(col_s(r, 0)));
    }
    Ok(sites)
}

/// Remove the sites of files. Like [`delete_files`] it reads each table once,
/// however many files there are.
fn delete_sites(conn: &Connection, paths: &[&str]) -> Result<()> {
    for (table, _) in SITES {
        let q = format!("UNWIND $paths AS p MATCH (x:{table}) WHERE x.file_path = p DELETE x;");
        rows(conn, &q, vec![("paths", strings(paths))])?;
    }
    Ok(())
}

/// True when the file sits under a directory named after its service
/// (`orders_api/routes.py`). That directory is then the service's root;
/// otherwise the whole repository is one service and its root is "".
fn in_service_dir(service: &str, file_path: &str) -> bool {
    !service.is_empty()
        && file_path
            .strip_prefix(service)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Make the root of each service what its files say: a file that was outside of the
/// directory of its service can be gone.
pub(crate) fn settle_service_roots(conn: &Connection) -> Result<()> {
    let outside = rows(
        conn,
        "MATCH (f:File) WHERE NOT f.path STARTS WITH concat(f.service, '/') RETURN DISTINCT f.service;",
        vec![],
    )?;
    let outside: HashSet<String> = outside.iter().map(|r| col_s(r, 0)).collect();
    for service in rows(conn, "MATCH (s:Service) RETURN s.id, s.name, s.root;", vec![])? {
        let name = col_s(&service, 1);
        let root = if outside.contains(&name) { "" } else { &name };
        if col_s(&service, 2) != root {
            let set = "MATCH (s:Service {id:$id}) SET s.root = $root;";
            rows(conn, set, vec![("id", st(&col_s(&service, 0))), ("root", st(root))])?;
        }
    }
    Ok(())
}

/// Writes parsed files inside the caller's transaction. The statements are
/// prepared once, so a bulk insert pays for planning once per batch.
pub(crate) struct FileWriter<'c, 'db> {
    conn: &'c Connection<'db>,
    commit: &'c str,
    now: i64,
    /// What [`clear_sites`](Self::clear_sites) has left of a file, by its path: the
    /// ids of the sites that are stored as they should be, for each table.
    kept: HashMap<String, [HashSet<String>; SITES.len()]>,
    file_exists: Prepared<'c, 'db>,
    service_root: Prepared<'c, 'db>,
    file: Prepared<'c, 'db>,
    file_again: Prepared<'c, 'db>,
    service_file: Prepared<'c, 'db>,
    symbol: Prepared<'c, 'db>,
    file_symbol: Prepared<'c, 'db>,
    stored_symbols: Prepared<'c, 'db>,
    symbol_gone: Prepared<'c, 'db>,
    no_embedding: Prepared<'c, 'db>,
    /// What sets one column of a symbol, by the column.
    symbol_column: HashMap<&'static str, Prepared<'c, 'db>>,
    /// What writes a site, for each table.
    site: [Prepared<'c, 'db>; SITES.len()],
}

impl<'c, 'db> FileWriter<'c, 'db> {
    pub(crate) fn new(conn: &'c Connection<'db>, commit: &'c str, now: i64) -> Result<Self> {
        let prepare = |q: &str| Prepared::new(conn, q);
        Ok(FileWriter {
            conn,
            commit,
            now,
            kept: HashMap::new(),
            file_exists: prepare("MATCH (f:File {id:$id}) RETURN f.path, f.service;")?,
            service_root: prepare("MATCH (s:Service {id:$id}) RETURN s.root;")?,
            file: prepare(
                "CREATE (:File {id:$id, path:$path, service:$service, lang:$lang, content_hash:$hash, \
                 indexed_commit:$commit, indexed_at:$at});",
            )?,
            file_again: prepare(
                "MATCH (f:File {id:$id}) SET f.lang = $lang, f.content_hash = $hash, f.indexed_commit = $commit, \
                 f.indexed_at = $at;",
            )?,
            service_file: prepare("MATCH (s:Service {id:$s}), (f:File {id:$f}) CREATE (s)-[:CONTAINS]->(f);")?,
            // rank, community and degree start at their column defaults: not computed yet.
            symbol: prepare(&insert("Symbol", &SYMBOL_COLS))?,
            file_symbol: prepare("MATCH (f:File {id:$f}), (s:Symbol {id:$s}) CREATE (f)-[:CONTAINS]->(s);")?,
            stored_symbols: prepare(&format!(
                "MATCH (f:File {{id:$f}})-[:CONTAINS]->(s:Symbol) RETURN {};",
                SYMBOL_COLS.map(|c| format!("s.{c}")).join(", ")
            ))?,
            symbol_gone: prepare("MATCH (s:Symbol {id:$id}) DETACH DELETE s;")?,
            no_embedding: prepare("MATCH (s:Symbol {id:$id}) SET s.embedding = NULL;")?,
            symbol_column: HashMap::new(),
            site: [
                prepare(&insert(SITES[0].0, SITES[0].1))?,
                prepare(&insert(SITES[1].0, SITES[1].1))?,
                prepare(&insert(SITES[2].0, SITES[2].1))?,
                prepare(&insert(SITES[3].0, SITES[3].1))?,
            ],
        })
    }

    /// Delete the sites that are no longer in those of the files that are indexed.
    /// [`write`](Self::write) adds the new ones; it would read these tables for
    /// every file.
    pub(crate) fn clear_sites(&mut self, files: &[ParsedFile]) -> Result<()> {
        let ids: Vec<&str> = files.iter().flat_map(|p| &p.file).map(|f| f.id.as_str()).collect();
        let indexed = rows(
            self.conn,
            "UNWIND $ids AS x MATCH (f:File {id:x}) RETURN DISTINCT f.path;",
            vec![("ids", strings(&ids))],
        )?;
        if indexed.is_empty() {
            return Ok(());
        }
        let paths: Vec<String> = indexed.iter().map(|r| col_s(r, 0)).collect();
        let mut wanted: [HashMap<String, Row>; SITES.len()] = Default::default();
        for parsed in files {
            for (wanted, rows) in wanted.iter_mut().zip(site_rows(parsed)?) {
                wanted.extend(rows.into_iter().map(|r| (col_s(&r, 0), r)));
            }
        }
        self.kept.extend(paths.iter().map(|p| (p.clone(), Default::default())));
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        for (at, ((table, columns), wanted)) in SITES.iter().zip(wanted).enumerate() {
            let mut gone = Vec::new();
            let columns = columns.iter().map(|c| format!("x.{c}")).collect::<Vec<_>>().join(", ");
            // For the few files of an edit a comparison takes less time than a join.
            let of_these = match paths.len() <= FEW_PATHS {
                true => format!("MATCH (x:{table}) WHERE list_contains($paths, x.file_path)"),
                false => format!("UNWIND $paths AS p MATCH (x:{table}) WHERE x.file_path = p"),
            };
            let q = format!("{of_these} RETURN {columns};");
            each(self.conn, &q, vec![("paths", strings(&paths))], |row| {
                let id = col_s(&row, 0);
                let same = wanted.get(&id) == Some(&row);
                match self.kept.get_mut(&col_s(&row, 1)).filter(|_| same) {
                    Some(kept) => _ = kept[at].insert(id),
                    None => gone.push(id),
                }
                Ok(())
            })?;
            if !gone.is_empty() {
                let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
                let q = format!("UNWIND $ids AS i MATCH (x:{table} {{id:i}}) DELETE x;");
                rows(self.conn, &q, vec![("ids", strings(&gone))])?;
            }
        }
        Ok(())
    }

    /// Write one parsed file: the File node, its Service, its Symbols with
    /// their bodies, the CONTAINS edges and the staged sites. A file that is
    /// already indexed is brought in line with it.
    pub(crate) fn write(&mut self, parsed: &ParsedFile) -> Result<()> {
        let file = parsed
            .file
            .as_ref()
            .ok_or_else(|| anyhow!("parsed file without FileRec"))?;
        let mut kept = self.kept.remove(&file.path);
        let mut indexed = false;
        for old in self.file_exists.rows(vec![("id", st(&file.id))])? {
            indexed = col_s(&old, 1) == file.service;
            if !indexed {
                delete_files(self.conn, &[col_s(&old, 0)], Some(&file.service))?;
                kept = None;
            } else if kept.is_none() {
                // Written before in the same go.
                self.clear_sites(std::slice::from_ref(parsed))?;
                kept = self.kept.remove(&file.path);
            }
        }
        let mut columns = vec![
            ("id", st(&file.id)),
            ("lang", st(&file.lang)),
            ("hash", st(&file.content_hash)),
            ("commit", st(self.commit)),
            ("at", int(self.now)),
        ];
        if indexed {
            self.file_again.run(columns)?;
        } else {
            self.ensure_service(file)?;
            columns.extend([("path", st(&file.path)), ("service", st(&file.service))]);
            self.file.run(columns)?;
            self.service_file
                .run(vec![("s", st(&service_id(&file.service))), ("f", st(&file.id))])?;
        }
        self.write_symbols(file, parsed, indexed)?;

        let sites = SITES.iter().zip(site_rows(parsed)?);
        for (((_, columns), rows), (site, kept)) in sites.zip(self.site.iter_mut().zip(kept.unwrap_or_default())) {
            for row in rows.into_iter().filter(|r| !kept.contains(&col_s(r, 0))) {
                site.run(columns.iter().copied().zip(row).collect())?;
            }
        }
        Ok(())
    }

    /// Make the symbols of a file the parsed ones. A symbol that is there already
    /// keeps its row, and with it what others have written at it: its edges, its
    /// rank, and its embedding while that is one of the same text.
    fn write_symbols(&mut self, file: &FileRec, parsed: &ParsedFile, indexed: bool) -> Result<()> {
        let mut stored: BTreeMap<String, Row> = BTreeMap::new();
        if indexed {
            let found = self.stored_symbols.rows(vec![("f", st(&file.id))])?;
            stored.extend(found.into_iter().map(|r| (col_s(&r, 0), r)));
        }
        let rationale = rationale_words(parsed);
        // Of two with the same id (a redefinition, an overload) the first is kept.
        let mut seen: HashSet<&str> = HashSet::new();
        for s in parsed.symbols.iter().filter(|s| seen.insert(s.id.as_str())) {
            let words = rationale.get(s.id.as_str()).map(Vec::as_slice).unwrap_or_default();
            let row = symbol_row(s, words);
            match stored.remove(&s.id) {
                Some(old) => self.update_symbol(&s.id, old, row)?,
                None => {
                    self.symbol.run(SYMBOL_COLS.into_iter().zip(row).collect())?;
                    self.file_symbol.run(vec![("f", st(&file.id)), ("s", st(&s.id))])?;
                }
            }
        }
        for id in stored.keys() {
            self.symbol_gone.run(vec![("id", st(id))])?;
        }
        Ok(())
    }

    /// Write the columns of a stored symbol that are others now.
    fn update_symbol(&mut self, id: &str, old: Row, new: Row) -> Result<()> {
        let mut embedded = true;
        for ((column, old), new) in SYMBOL_COLS.into_iter().zip(old).zip(new) {
            if old == new {
                continue;
            }
            let set = match self.symbol_column.entry(column) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    let q = format!("MATCH (s:Symbol {{id:$id}}) SET s.{column} = $value;");
                    e.insert(Prepared::new(self.conn, &q)?)
                }
            };
            set.run(vec![("id", st(id)), ("value", new)])?;
            embedded &= !EMBEDDED_COLS.contains(&column);
        }
        if !embedded {
            self.no_embedding.run(vec![("id", st(id))])?;
        }
        Ok(())
    }

    /// Create the Service of a file if it is missing and hang it under the
    /// Repository when one is recorded.
    fn ensure_service(&mut self, file: &FileRec) -> Result<()> {
        let id = service_id(&file.service);
        let under_own_dir = in_service_dir(&file.service, &file.path);
        match self.service_root.rows(vec![("id", st(&id))])?.first() {
            None => {
                let root = if under_own_dir { file.service.as_str() } else { "" };
                rows(
                    self.conn,
                    "CREATE (:Service {id:$id, name:$name, root:$root});",
                    vec![("id", st(&id)), ("name", st(&file.service)), ("root", st(root))],
                )?;
                rows(
                    self.conn,
                    "MATCH (r:Repository), (s:Service {id:$id}) MERGE (r)-[:CONTAINS]->(s);",
                    vec![("id", st(&id))],
                )?;
            }
            // A file outside the directory shows the service is not confined to it.
            Some(row) if !under_own_dir && !col_s(row, 0).is_empty() => {
                rows(
                    self.conn,
                    "MATCH (s:Service {id:$id}) SET s.root = '';",
                    vec![("id", st(&id))],
                )?;
            }
            Some(_) => {}
        }
        Ok(())
    }
}

/// The words of the rationale comments (`NOTE:`, `WHY:`, ...) of a file, by
/// the symbol they sit in: a comment that says why is searched for by its
/// words and found as the symbol it explains.
fn rationale_words(parsed: &ParsedFile) -> HashMap<&str, Vec<String>> {
    let mut out: HashMap<&str, Vec<String>> = HashMap::new();
    // The same facts that are staged: a repeated id counts once.
    let mut seen: HashSet<&str> = HashSet::new();
    let staged = parsed.facts.iter().filter(|f| seen.insert(f.id.as_str()));
    for f in staged.filter(|f| f.kind == fact::RATIONALE) {
        out.entry(f.symbol_id.as_str())
            .or_default()
            .extend(argus_core::split_words(&f.key));
    }
    out
}

/// What the full-text index reads for a symbol besides its raw columns: the
/// words of its names, path, signature and doc, followed by those of its
/// rationale comments and by the ones its comment has besides.
fn search_text(s: &SymbolRec, rationale: &[String]) -> String {
    // That something is a property is no word of it.
    let signature = property::without_mark(&s.signature);
    let mut text = argus_core::search_text(&s.name, &s.qualified_name, &s.file_path, signature, &s.doc);
    let mut add = |word: &str| {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    };
    rationale.iter().for_each(|word| add(word));
    if !s.prose.is_empty() {
        let known: HashSet<String> = text.split(' ').map(str::to_string).collect();
        for word in s.prose.split(' ').filter(|word| !known.contains(*word)) {
            text.push(' ');
            text.push_str(word);
        }
    }
    text
}

/// The columns of a symbol that come from its file, in the order of [`symbol_row`].
const SYMBOL_COLS: [&str; 13] = [
    "id",
    "name",
    "qualified_name",
    "kind",
    "signature",
    "doc",
    "body",
    "file_path",
    "service",
    "start_line",
    "end_line",
    "is_test",
    "search_text",
];

fn symbol_row(s: &SymbolRec, rationale: &[String]) -> Row {
    vec![
        st(&s.id),
        st(&s.name),
        st(&s.qualified_name),
        st(&s.kind),
        st(&s.signature),
        st(&s.doc),
        st(&s.body),
        st(&s.file_path),
        st(&s.service),
        int(s.start_line),
        int(s.end_line),
        Value::Bool(s.is_test),
        st(&search_text(s, rationale)),
    ]
}

/// Everything the resolver needs but the calls ([`each_call`]), in a fixed order
/// so that the same database always gives the resolver the same input. Of symbols
/// only the bodies of interfaces, of names for other types and of what names a
/// crate or a package are loaded, which are few and say what no other symbol does,
/// and no docs. Placeholders are left out: they are the resolver's own output.
pub(crate) fn load_resolve_input(conn: &Connection) -> Result<ResolveInput> {
    let mut input = ResolveInput::default();
    let files = "MATCH (f:File) RETURN f.id, f.path, f.service, f.lang;";
    each(conn, files, vec![], |mut r| {
        input.files.push(FileRec {
            id: take_s(&mut r, 0),
            path: take_s(&mut r, 1),
            service: take_s(&mut r, 2),
            lang: take_s(&mut r, 3),
            content_hash: String::new(),
        });
        Ok(())
    })?;
    let symbols = "MATCH (s:Symbol) WHERE s.kind <> 'unresolved' \
         RETURN s.id, s.name, s.qualified_name, s.kind, s.signature, s.file_path, s.service, \
         s.start_line, s.end_line, s.is_test, \
         CASE WHEN s.kind IN ['interface', 'type'] \
         OR (s.name IN ['package', 'lib'] AND s.file_path ENDS WITH 'Cargo.toml') \
         OR (s.name = 'name' AND s.file_path ENDS WITH 'package.json') THEN s.body ELSE '' END;";
    each(conn, symbols, vec![], |mut r| {
        input.symbols.push(SymbolRec {
            id: take_s(&mut r, 0),
            name: take_s(&mut r, 1),
            qualified_name: take_s(&mut r, 2),
            kind: take_s(&mut r, 3),
            signature: take_s(&mut r, 4),
            doc: String::new(),
            prose: String::new(),
            body: take_s(&mut r, 10),
            file_path: take_s(&mut r, 5),
            service: take_s(&mut r, 6),
            start_line: col_i(&r, 7),
            end_line: col_i(&r, 8),
            is_test: col_b(&r, 9),
        });
        Ok(())
    })?;
    let imports = "MATCH (i:ImportSite) RETURN i.id, i.file_path, i.module, i.name, i.alias;";
    each(conn, imports, vec![], |mut r| {
        input.imports.push(ImportSite {
            id: take_s(&mut r, 0),
            file_path: take_s(&mut r, 1),
            module: take_s(&mut r, 2),
            name: take_s(&mut r, 3),
            alias: take_s(&mut r, 4),
        });
        Ok(())
    })?;
    each(conn, &format!("MATCH (x:FactSite) RETURN {FACT_COLS};"), vec![], |r| {
        input.facts.push(fact_site(r));
        Ok(())
    })?;
    input.schema = schema_sites(conn)?;
    input.files.sort_by(|a, b| a.path.cmp(&b.path));
    input
        .symbols
        .sort_by(|a, b| (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id)));
    input.imports.sort_by(|a, b| {
        (&a.file_path, &a.module, &a.name, &a.alias, &a.id).cmp(&(&b.file_path, &b.module, &b.name, &b.alias, &b.id))
    });
    sort_facts(&mut input.facts);
    Ok(input)
}

/// How many calls are read at once. LadybugDB keeps the whole answer of a query in its
/// own memory, and does not give that back.
const CALLS_AT_ONCE: usize = 250_000;

/// Every call, in no order and without its id, which only tells two of them apart.
pub(crate) fn each_call(conn: &Connection, take: &mut dyn FnMut(CallSite)) -> Result<()> {
    let rows = count(conn, "MATCH (c:CallSite) RETURN max(offset(id(c))) + 1;", vec![])?;
    let mut calls = Prepared::new(
        conn,
        "MATCH (c:CallSite) WHERE offset(id(c)) >= $from AND offset(id(c)) < $to \
         RETURN c.caller_id, c.file_path, c.name, c.receiver, c.line;",
    )?;
    for from in (0..rows).step_by(CALLS_AT_ONCE) {
        let range = vec![("from", int(from)), ("to", int(from + CALLS_AT_ONCE as i64))];
        calls.each(range, |mut r| {
            take(CallSite {
                id: String::new(),
                caller_id: take_s(&mut r, 0),
                file_path: take_s(&mut r, 1),
                name: take_s(&mut r, 2),
                receiver: take_s(&mut r, 3),
                line: col_i(&r, 4),
            });
            Ok(())
        })?;
    }
    Ok(())
}

/// Every statement about a database, in the order of the files.
pub(crate) fn schema_sites(conn: &Connection) -> Result<Vec<SchemaSite>> {
    let mut sites = Vec::new();
    each(
        conn,
        &format!("MATCH (x:SchemaSite) RETURN {SCHEMA_COLS};"),
        vec![],
        |r| {
            sites.push(schema_site(&r)?);
            Ok(())
        },
    )?;
    sites.sort_by(|a, b| (&a.file_path, a.seq, &a.id).cmp(&(&b.file_path, b.seq, &b.id)));
    Ok(sites)
}

/// So many facts are found by their ids, and more are read in one go.
const FEW_FACTS: usize = 4_000;

/// Every fact site of one kind, in the order of the files.
///
/// First only the ids are read. To read all of every site for the few of one kind takes
/// three times as long (measured for 500 of 100,000: 21 ms and not 7).
pub(crate) fn facts_of_kind(conn: &Connection, kind: &str) -> Result<Vec<FactSite>> {
    let of_kind = |columns: &str| {
        let q = format!("MATCH (x:FactSite) WHERE x.kind = $kind RETURN {columns};");
        rows(conn, &q, vec![("kind", st(kind))])
    };
    let ids: Vec<String> = of_kind("x.id")?.iter().map(|r| col_s(r, 0)).collect();
    let mut found: Vec<Row> = Vec::new();
    if ids.len() > FEW_FACTS {
        found = of_kind(FACT_COLS)?;
    } else if !ids.is_empty() {
        let q = format!("UNWIND $ids AS i MATCH (x:FactSite {{id:i}}) RETURN {FACT_COLS};");
        let mut stmt = Prepared::new(conn, &q)?;
        for chunk in ids.chunks(ID_CHUNK) {
            found.extend(stmt.rows(vec![("ids", strings(chunk))])?);
        }
    }
    let mut out: Vec<FactSite> = found.into_iter().map(fact_site).collect();
    sort_facts(&mut out);
    Ok(out)
}

/// Fact sites of one kind attached to the given symbols, in source order.
///
/// The ids are joined against the staged table instead of being tested row by
/// row, so the cost is one scan per chunk however many ids are asked for.
pub(crate) fn facts_of(conn: &Connection, symbol_ids: &[String], kind: &str) -> Result<Vec<FactSite>> {
    let ids = distinct(symbol_ids);
    let mut out = Vec::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let q =
        format!("UNWIND $ids AS id MATCH (x:FactSite) WHERE x.symbol_id = id AND x.kind = $kind RETURN {FACT_COLS};");
    let mut stmt = Prepared::new(conn, &q)?;
    for chunk in ids.chunks(ID_CHUNK) {
        let found = stmt.rows(vec![("ids", strings(chunk)), ("kind", st(kind))])?;
        out.extend(found.into_iter().map(fact_site));
    }
    sort_facts(&mut out);
    Ok(out)
}
