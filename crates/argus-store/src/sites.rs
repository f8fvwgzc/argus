//! What the source says at its call sites, before resolution, and how many
//! symbols of each kind there are: what an answer needs to say what the graph
//! does *not* know. The resolver drops a call to a name that is too common to
//! be matched by the name alone; its call site stays.

use crate::nodes::{distinct, ID_CHUNK};
use crate::values::{col_b, col_i, col_s, rows, strings, Prepared, Row};
use anyhow::Result;
use argus_core::{CallSite, ImportSite};
use lbug::Connection;

const CALL_COLS: &str = "c.id, c.caller_id, c.file_path, c.name, c.receiver, c.line";

const IMPORT_COLS: &str = "i.id, i.file_path, i.module, i.name, i.alias";

fn import_site(r: &Row) -> ImportSite {
    ImportSite {
        id: col_s(r, 0),
        file_path: col_s(r, 1),
        module: col_s(r, 2),
        name: col_s(r, 3),
        alias: col_s(r, 4),
    }
}

fn sort_imports(sites: &mut [ImportSite]) {
    sites.sort_by(|a, b| {
        (&a.file_path, &a.module, &a.name, &a.alias, &a.id).cmp(&(&b.file_path, &b.module, &b.name, &b.alias, &b.id))
    });
}

fn call_site(r: &Row) -> CallSite {
    CallSite {
        id: col_s(r, 0),
        caller_id: col_s(r, 1),
        file_path: col_s(r, 2),
        name: col_s(r, 3),
        receiver: col_s(r, 4),
        line: col_i(r, 5),
    }
}

/// Call sites whose `column` is one of `keys`, in source order, at most `most`
/// of them. One scan of the table per chunk of keys, however many keys there are.
fn call_sites(conn: &Connection, column: &str, keys: &[String], most: usize) -> Result<Vec<CallSite>> {
    let keys = distinct(keys);
    let mut out: Vec<CallSite> = Vec::new();
    if keys.is_empty() || most == 0 {
        return Ok(out);
    }
    let q = format!(
        "MATCH (c:CallSite) WHERE c.{column} IN $keys RETURN {CALL_COLS} \
         ORDER BY c.file_path, c.line, c.id LIMIT {most};"
    );
    let mut stmt = Prepared::new(conn, &q)?;
    for chunk in keys.chunks(ID_CHUNK) {
        out.extend(stmt.rows(vec![("keys", strings(chunk))])?.iter().map(call_site));
    }
    out.sort_by(|a, b| (&a.file_path, a.line, &a.id).cmp(&(&b.file_path, b.line, &b.id)));
    out.truncate(most);
    Ok(out)
}

pub(crate) fn calls_named(conn: &Connection, names: &[String], most: usize) -> Result<Vec<CallSite>> {
    call_sites(conn, "name", names, most)
}

pub(crate) fn calls_made_by(conn: &Connection, callers: &[String], most: usize) -> Result<Vec<CallSite>> {
    call_sites(conn, "caller_id", callers, most)
}

pub(crate) fn imports_of(conn: &Connection, paths: &[String]) -> Result<Vec<ImportSite>> {
    let paths = distinct(paths);
    let mut out: Vec<ImportSite> = Vec::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let q = format!("MATCH (i:ImportSite) WHERE i.file_path IN $paths RETURN {IMPORT_COLS};");
    let mut stmt = Prepared::new(conn, &q)?;
    for chunk in paths.chunks(ID_CHUNK) {
        out.extend(stmt.rows(vec![("paths", strings(chunk))])?.iter().map(import_site));
    }
    sort_imports(&mut out);
    Ok(out)
}

/// The imports whose name in the file is not the one that the thing has. In Rust the name can
/// have `pub` or a module in front.
pub(crate) fn renamed_imports(conn: &Connection) -> Result<Vec<ImportSite>> {
    let q = format!(
        "MATCH (i:ImportSite) WHERE i.name <> '' AND i.name <> '*' AND i.alias <> '' AND i.alias <> i.name \
         AND NOT i.alias ENDS WITH concat(' ', i.name) AND NOT i.alias ENDS WITH concat('::', i.name) \
         RETURN {IMPORT_COLS};"
    );
    let mut out: Vec<ImportSite> = rows(conn, &q, vec![])?.iter().map(import_site).collect();
    sort_imports(&mut out);
    Ok(out)
}

pub(crate) fn symbol_counts(conn: &Connection) -> Result<Vec<(String, bool, i64)>> {
    let found = rows(
        conn,
        "MATCH (s:Symbol) WHERE s.kind <> 'unresolved' RETURN s.kind, s.is_test, count(*) ORDER BY s.kind, s.is_test;",
        vec![],
    )?;
    Ok(found.iter().map(|r| (col_s(r, 0), col_b(r, 1), col_i(r, 2))).collect())
}
