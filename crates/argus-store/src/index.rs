//! What the indexer writes and the resolver reads: files, symbols and the
//! staged call, import, fact and schema sites.

use crate::nodes::{distinct, ID_CHUNK};
use crate::values::{col_b, col_i, col_s, count, int, json_list, parse_json_list, rows, st, strings, Prepared, Row};
use anyhow::{anyhow, Context, Result};
use argus_core::schema::SchemaSite;
use argus_core::{
    fact, service_id, CallSite, FactSite, FileInfo, FileRec, ImportSite, ParsedFile, ResolveInput, SymbolRec,
};
use lbug::{Connection, Value};
use std::collections::{HashMap, HashSet};

/// Columns of a fact site, in the order [`fact_site`] expects them.
const FACT_COLS: &str = "x.id, x.symbol_id, x.file_path, x.kind, x.key, x.detail, x.line, x.end_line, x.literal, \
     x.target";

fn fact_site(r: &Row) -> FactSite {
    FactSite {
        id: col_s(r, 0),
        symbol_id: col_s(r, 1),
        file_path: col_s(r, 2),
        kind: col_s(r, 3),
        key: col_s(r, 4),
        detail: col_s(r, 5),
        line: col_i(r, 6),
        end_line: col_i(r, 7),
        literal: col_b(r, 8),
        target: col_s(r, 9),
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

pub(crate) fn file_hashes(conn: &Connection) -> Result<HashMap<String, (String, String)>> {
    let mut out = HashMap::new();
    for r in rows(conn, "MATCH (f:File) RETURN f.path, f.id, f.content_hash;", vec![])? {
        out.insert(col_s(&r, 0), (col_s(&r, 1), col_s(&r, 2)));
    }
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
    for q in [
        // DETACH also removes every edge that touches the file's symbols.
        "UNWIND $paths AS p MATCH (s:Symbol) WHERE s.file_path = p DETACH DELETE s;",
        "UNWIND $paths AS p MATCH (c:CallSite) WHERE c.file_path = p DELETE c;",
        "UNWIND $paths AS p MATCH (i:ImportSite) WHERE i.file_path = p DELETE i;",
        "UNWIND $paths AS p MATCH (x:FactSite) WHERE x.file_path = p DELETE x;",
        "UNWIND $paths AS p MATCH (x:SchemaSite) WHERE x.file_path = p DELETE x;",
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

/// True when the file sits under a directory named after its service
/// (`orders_api/routes.py`). That directory is then the service's root;
/// otherwise the whole repository is one service and its root is "".
fn in_service_dir(service: &str, file_path: &str) -> bool {
    !service.is_empty()
        && file_path
            .strip_prefix(service)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Writes parsed files inside the caller's transaction. The statements are
/// prepared once, so a bulk insert pays for planning once per batch.
pub(crate) struct FileWriter<'c, 'db> {
    conn: &'c Connection<'db>,
    commit: &'c str,
    now: i64,
    file_exists: Prepared<'c, 'db>,
    service_root: Prepared<'c, 'db>,
    file: Prepared<'c, 'db>,
    service_file: Prepared<'c, 'db>,
    symbol: Prepared<'c, 'db>,
    file_symbol: Prepared<'c, 'db>,
    call: Prepared<'c, 'db>,
    import: Prepared<'c, 'db>,
    fact: Prepared<'c, 'db>,
    schema: Prepared<'c, 'db>,
}

impl<'c, 'db> FileWriter<'c, 'db> {
    pub(crate) fn new(conn: &'c Connection<'db>, commit: &'c str, now: i64) -> Result<Self> {
        let prepare = |q: &str| Prepared::new(conn, q);
        Ok(FileWriter {
            conn,
            commit,
            now,
            file_exists: prepare("MATCH (f:File {id:$id}) RETURN f.path;")?,
            service_root: prepare("MATCH (s:Service {id:$id}) RETURN s.root;")?,
            file: prepare(
                "CREATE (:File {id:$id, path:$path, service:$service, lang:$lang, content_hash:$hash, \
                 indexed_commit:$commit, indexed_at:$at});",
            )?,
            service_file: prepare("MATCH (s:Service {id:$s}), (f:File {id:$f}) CREATE (s)-[:CONTAINS]->(f);")?,
            // rank, community and degree start at their column defaults: not computed yet.
            symbol: prepare(
                "CREATE (:Symbol {id:$id, name:$name, qualified_name:$qn, kind:$kind, signature:$sig, doc:$doc, \
                 body:$body, file_path:$fp, service:$svc, start_line:$sl, end_line:$el, is_test:$t, \
                 search_text:$words});",
            )?,
            file_symbol: prepare("MATCH (f:File {id:$f}), (s:Symbol {id:$s}) CREATE (f)-[:CONTAINS]->(s);")?,
            call: prepare(
                "CREATE (:CallSite {id:$id, caller_id:$caller, file_path:$fp, name:$name, receiver:$recv, line:$line});",
            )?,
            import: prepare("CREATE (:ImportSite {id:$id, file_path:$fp, module:$m, name:$n, alias:$a});")?,
            fact: prepare(
                "CREATE (:FactSite {id:$id, symbol_id:$sym, file_path:$fp, kind:$kind, key:$key, detail:$detail, \
                 line:$line, end_line:$el, literal:$lit, target:$target});",
            )?,
            schema: prepare(
                "CREATE (:SchemaSite {id:$id, symbol_id:$sym, file_path:$fp, line:$line, end_line:$el, seq:$seq, \
                 source:$source, certain:$certain, step:$step, after:$after, op:$op});",
            )?,
        })
    }

    /// Write one parsed file: the File node, its Service, its Symbols with
    /// their bodies, the CONTAINS edges and the staged sites. A file that is
    /// already indexed is replaced.
    pub(crate) fn write(&mut self, parsed: &ParsedFile) -> Result<()> {
        let file = parsed
            .file
            .as_ref()
            .ok_or_else(|| anyhow!("parsed file without FileRec"))?;
        for old in self.file_exists.rows(vec![("id", st(&file.id))])? {
            delete_files(self.conn, &[col_s(&old, 0)], Some(&file.service))?;
        }
        self.ensure_service(file)?;
        self.file.run(vec![
            ("id", st(&file.id)),
            ("path", st(&file.path)),
            ("service", st(&file.service)),
            ("lang", st(&file.lang)),
            ("hash", st(&file.content_hash)),
            ("commit", st(self.commit)),
            ("at", int(self.now)),
        ])?;
        self.service_file
            .run(vec![("s", st(&service_id(&file.service))), ("f", st(&file.id))])?;

        // An id is a hash of what the row is, so a second row with the same id
        // is the same row (a redefinition, an overload): the first one is kept.
        let rationale = rationale_words(parsed);
        let mut seen: HashSet<&str> = HashSet::new();
        for s in parsed.symbols.iter().filter(|s| seen.insert(s.id.as_str())) {
            let words = rationale.get(s.id.as_str()).map(Vec::as_slice).unwrap_or_default();
            self.symbol.run(symbol_params(s, words))?;
            self.file_symbol.run(vec![("f", st(&file.id)), ("s", st(&s.id))])?;
        }
        seen.clear();
        for c in parsed.calls.iter().filter(|c| seen.insert(c.id.as_str())) {
            self.call.run(vec![
                ("id", st(&c.id)),
                ("caller", st(&c.caller_id)),
                ("fp", st(&c.file_path)),
                ("name", st(&c.name)),
                ("recv", st(&c.receiver)),
                ("line", int(c.line)),
            ])?;
        }
        seen.clear();
        for i in parsed.imports.iter().filter(|i| seen.insert(i.id.as_str())) {
            self.import.run(vec![
                ("id", st(&i.id)),
                ("fp", st(&i.file_path)),
                ("m", st(&i.module)),
                ("n", st(&i.name)),
                ("a", st(&i.alias)),
            ])?;
        }
        seen.clear();
        for f in parsed.facts.iter().filter(|f| seen.insert(f.id.as_str())) {
            self.fact.run(vec![
                ("id", st(&f.id)),
                ("sym", st(&f.symbol_id)),
                ("fp", st(&f.file_path)),
                ("kind", st(&f.kind)),
                ("key", st(&f.key)),
                ("detail", st(&f.detail)),
                ("line", int(f.line)),
                ("el", int(f.end_line)),
                ("lit", Value::Bool(f.literal)),
                ("target", st(&f.target)),
            ])?;
        }
        seen.clear();
        for s in parsed.schema.iter().filter(|s| seen.insert(s.id.as_str())) {
            self.schema.run(vec![
                ("id", st(&s.id)),
                ("sym", st(&s.symbol_id)),
                ("fp", st(&s.file_path)),
                ("line", int(s.line)),
                ("el", int(s.end_line)),
                ("seq", int(s.seq)),
                ("source", st(&serde_json::to_string(&s.source)?)),
                ("certain", Value::Bool(s.certain)),
                ("step", st(&s.step)),
                ("after", st(&json_list(&s.after))),
                ("op", st(&serde_json::to_string(&s.op)?)),
            ])?;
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
/// rationale comments.
fn search_text(s: &SymbolRec, rationale: &[String]) -> String {
    let mut text = argus_core::search_text(&s.name, &s.qualified_name, &s.file_path, &s.signature, &s.doc);
    for word in rationale {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    text
}

fn symbol_params(s: &SymbolRec, rationale: &[String]) -> Vec<(&'static str, Value)> {
    vec![
        ("id", st(&s.id)),
        ("name", st(&s.name)),
        ("qn", st(&s.qualified_name)),
        ("kind", st(&s.kind)),
        ("sig", st(&s.signature)),
        ("doc", st(&s.doc)),
        ("body", st(&s.body)),
        ("fp", st(&s.file_path)),
        ("svc", st(&s.service)),
        ("sl", int(s.start_line)),
        ("el", int(s.end_line)),
        ("t", Value::Bool(s.is_test)),
        ("words", st(&search_text(s, rationale))),
    ]
}

/// Everything the resolver needs, in a fixed order so that the same database
/// always gives the resolver the same input. Of symbols only the bodies of
/// interfaces, of names for other types and of what names a crate or a package are
/// loaded, which are few and say what no other symbol does. Placeholders are left
/// out: they are the resolver's own output.
pub(crate) fn load_resolve_input(conn: &Connection) -> Result<ResolveInput> {
    let mut input = ResolveInput::default();
    for r in rows(
        conn,
        "MATCH (f:File) RETURN f.id, f.path, f.service, f.lang, f.content_hash;",
        vec![],
    )? {
        input.files.push(FileRec {
            id: col_s(&r, 0),
            path: col_s(&r, 1),
            service: col_s(&r, 2),
            lang: col_s(&r, 3),
            content_hash: col_s(&r, 4),
        });
    }
    for r in rows(
        conn,
        "MATCH (s:Symbol) WHERE s.kind <> 'unresolved' \
         RETURN s.id, s.name, s.qualified_name, s.kind, s.signature, s.doc, s.file_path, s.service, \
         s.start_line, s.end_line, s.is_test, \
         CASE WHEN s.kind IN ['interface', 'type'] \
         OR (s.name IN ['package', 'lib'] AND s.file_path ENDS WITH 'Cargo.toml') \
         OR (s.name = 'name' AND s.file_path ENDS WITH 'package.json') THEN s.body ELSE '' END;",
        vec![],
    )? {
        input.symbols.push(SymbolRec {
            id: col_s(&r, 0),
            name: col_s(&r, 1),
            qualified_name: col_s(&r, 2),
            kind: col_s(&r, 3),
            signature: col_s(&r, 4),
            doc: col_s(&r, 5),
            body: col_s(&r, 11),
            file_path: col_s(&r, 6),
            service: col_s(&r, 7),
            start_line: col_i(&r, 8),
            end_line: col_i(&r, 9),
            is_test: col_b(&r, 10),
        });
    }
    for r in rows(
        conn,
        "MATCH (c:CallSite) RETURN c.id, c.caller_id, c.file_path, c.name, c.receiver, c.line;",
        vec![],
    )? {
        input.calls.push(CallSite {
            id: col_s(&r, 0),
            caller_id: col_s(&r, 1),
            file_path: col_s(&r, 2),
            name: col_s(&r, 3),
            receiver: col_s(&r, 4),
            line: col_i(&r, 5),
        });
    }
    for r in rows(
        conn,
        "MATCH (i:ImportSite) RETURN i.id, i.file_path, i.module, i.name, i.alias;",
        vec![],
    )? {
        input.imports.push(ImportSite {
            id: col_s(&r, 0),
            file_path: col_s(&r, 1),
            module: col_s(&r, 2),
            name: col_s(&r, 3),
            alias: col_s(&r, 4),
        });
    }
    let facts = rows(conn, &format!("MATCH (x:FactSite) RETURN {FACT_COLS};"), vec![])?;
    input.facts = facts.iter().map(fact_site).collect();
    input.schema = schema_sites(conn)?;
    input.files.sort_by(|a, b| a.path.cmp(&b.path));
    input
        .symbols
        .sort_by(|a, b| (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id)));
    input
        .calls
        .sort_by(|a, b| (&a.file_path, a.line, &a.id).cmp(&(&b.file_path, b.line, &b.id)));
    input.imports.sort_by(|a, b| {
        (&a.file_path, &a.module, &a.name, &a.alias, &a.id).cmp(&(&b.file_path, &b.module, &b.name, &b.alias, &b.id))
    });
    sort_facts(&mut input.facts);
    Ok(input)
}

/// Every statement about a database, in the order of the files.
pub(crate) fn schema_sites(conn: &Connection) -> Result<Vec<SchemaSite>> {
    let found = rows(conn, &format!("MATCH (x:SchemaSite) RETURN {SCHEMA_COLS};"), vec![])?;
    let mut sites = found.iter().map(schema_site).collect::<Result<Vec<_>>>()?;
    sites.sort_by(|a, b| (&a.file_path, a.seq, &a.id).cmp(&(&b.file_path, b.seq, &b.id)));
    Ok(sites)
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
        out.extend(found.iter().map(fact_site));
    }
    sort_facts(&mut out);
    Ok(out)
}
