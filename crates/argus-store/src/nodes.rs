//! Nodes of any label in the common [`NodeRec`] shape.
//!
//! The mapping from each table to `NodeRec` follows the table in the doc
//! comment on `argus_core::NodeRec`.

use crate::values::{col_b, col_i, col_s, rows, st, strings, Prepared, Row};
use anyhow::Result;
use argus_core::{file_id, NodeLabel, NodeRec};
use lbug::{Connection, Value};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Ids looked up per query. A list parameter of a few thousand strings is
/// cheap; chunking keeps one statement bounded however many ids are asked for.
pub(crate) const ID_CHUNK: usize = 2000;

/// The ids without repeats, in their original order.
pub(crate) fn distinct(ids: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    ids.iter().map(String::as_str).filter(|id| seen.insert(*id)).collect()
}

/// Columns read for a label, in the order [`node`] expects them.
fn columns(label: NodeLabel) -> &'static str {
    match label {
        NodeLabel::Symbol => {
            "n.id, n.name, n.qualified_name, n.kind, n.signature, n.doc, n.file_path, n.service, n.start_line, \
             n.end_line, n.is_test"
        }
        NodeLabel::File => "n.id, n.path, n.lang, n.service",
        NodeLabel::Service => "n.id, n.name, n.root",
        NodeLabel::Repository => "n.id, n.path, n.head_commit",
        NodeLabel::ApiEndpoint => "n.id, n.name, n.route, n.method, n.service, n.file_path, n.start_line, n.end_line",
        NodeLabel::DbTable => "n.id, n.name, n.database, n.service, n.file_path, n.start_line, n.end_line",
        NodeLabel::Queue => "n.id, n.name, n.kind, n.service, n.file_path, n.start_line, n.end_line",
    }
}

/// Listing order of a label: by name, with the id as the last word so the
/// order is total.
fn order(label: NodeLabel) -> &'static str {
    match label {
        NodeLabel::Symbol => "n.qualified_name, n.id",
        NodeLabel::File | NodeLabel::Repository => "n.path, n.id",
        NodeLabel::ApiEndpoint => "n.route, n.method, n.id",
        NodeLabel::Service | NodeLabel::DbTable | NodeLabel::Queue => "n.name, n.id",
    }
}

fn node(label: NodeLabel, r: &Row) -> NodeRec {
    let id = col_s(r, 0);
    let name = col_s(r, 1);
    match label {
        NodeLabel::Symbol => NodeRec {
            id,
            label,
            name,
            qualified_name: col_s(r, 2),
            kind: col_s(r, 3),
            signature: col_s(r, 4),
            doc: col_s(r, 5),
            file_path: col_s(r, 6),
            service: col_s(r, 7),
            start_line: col_i(r, 8),
            end_line: col_i(r, 9),
            is_test: col_b(r, 10),
        },
        // name and qualified name are the path, kind is the language
        NodeLabel::File => NodeRec {
            file_path: name.clone(),
            service: col_s(r, 3),
            ..NodeRec::bare(&id, label, &name, &name, &col_s(r, 2))
        },
        // qualified name is the root directory
        NodeLabel::Service => NodeRec {
            service: name.clone(),
            ..NodeRec::bare(&id, label, &name, &col_s(r, 2), "")
        },
        // name and qualified name are the path, kind is the head commit
        NodeLabel::Repository => NodeRec::bare(&id, label, &name, &name, &col_s(r, 2)),
        // qualified name is the normalized route, kind is the HTTP method
        NodeLabel::ApiEndpoint => located(NodeRec::bare(&id, label, &name, &col_s(r, 2), &col_s(r, 3)), r, 4),
        // kind is the id of the database
        NodeLabel::DbTable => located(NodeRec::bare(&id, label, &name, &name, &col_s(r, 2)), r, 3),
        // kind is queue, exchange or topic
        NodeLabel::Queue => located(NodeRec::bare(&id, label, &name, &name, &col_s(r, 2)), r, 3),
    }
}

/// Fill service, file and lines of a derived node from four columns starting at `at`.
fn located(n: NodeRec, r: &Row, at: usize) -> NodeRec {
    NodeRec {
        service: col_s(r, at),
        file_path: col_s(r, at + 1),
        start_line: col_i(r, at + 2),
        end_line: col_i(r, at + 3),
        ..n
    }
}

/// Nodes of any label by id, through the primary-key index of each table.
/// Unknown ids are skipped. Nearly all ids are of symbols, so these are looked for first,
/// and the other tables are only asked for the ids that are left: to ask all seven takes
/// twice as long for a thousand ids and five times as long for one.
pub(crate) fn by_ids(conn: &Connection, ids: &[String]) -> Result<Vec<NodeRec>> {
    let mut left = distinct(ids);
    let mut out: Vec<NodeRec> = Vec::new();
    let others = NodeLabel::ALL.into_iter().filter(|label| *label != NodeLabel::Symbol);
    for label in std::iter::once(NodeLabel::Symbol).chain(others) {
        if left.is_empty() {
            break;
        }
        let found = of_label(conn, label, &left)?;
        let known: HashSet<&str> = found.iter().map(|n| n.id.as_str()).collect();
        left.retain(|id| !known.contains(id));
        out.extend(found);
    }
    out.sort_by_key(|n| n.label);
    Ok(out)
}

/// The nodes of one label with these ids, each of which is given once.
fn of_label(conn: &Connection, label: NodeLabel, ids: &[&str]) -> Result<Vec<NodeRec>> {
    let q = format!(
        "UNWIND $ids AS x MATCH (n:{} {{id:x}}) RETURN {};",
        label.as_str(),
        columns(label)
    );
    let mut stmt = Prepared::new(conn, &q)?;
    let mut out = Vec::new();
    for chunk in ids.chunks(ID_CHUNK) {
        out.extend(stmt.rows(vec![("ids", strings(chunk))])?.iter().map(|r| node(label, r)));
    }
    Ok(out)
}

/// Up to `limit` nodes of one label, ordered by name. Placeholders (kind
/// `unresolved`) are nodes of their label and are included.
pub(crate) fn by_label(conn: &Connection, label: NodeLabel, limit: usize) -> Result<Vec<NodeRec>> {
    let q = format!(
        "MATCH (n:{}) RETURN {} ORDER BY {} LIMIT {limit};",
        label.as_str(),
        columns(label),
        order(label)
    );
    Ok(rows(conn, &q, vec![])?.iter().map(|r| node(label, r)).collect())
}

/// The statement that writes one row of a node table. Its parameters are named
/// like the columns.
pub(crate) fn insert(table: &str, columns: &[&str]) -> String {
    let columns: Vec<String> = columns.iter().map(|c| format!("{c}:${c}")).collect();
    format!("CREATE (:{table} {{{}}});", columns.join(", "))
}

/// Make the rows of a node table for which `which` holds (`WHERE n.kind = 'unresolved'`,
/// "" for all of them) the `wanted` ones, whose ids are all different. A row has
/// `columns`, the id first. The edges of a row that goes away go with it.
///
/// A row that is there as it is wanted is left alone, with its edges: a run follows
/// every edited file, and nearly all rows are the same after it. The place of a
/// deleted row is not used again, so writing all of them anew would make the
/// database grow by their size with every edit.
pub(crate) fn set_rows(conn: &Connection, table: &str, which: &str, columns: &[&str], wanted: &[Row]) -> Result<()> {
    let read: Vec<String> = columns.iter().map(|c| format!("n.{c}")).collect();
    let stored = rows(
        conn,
        &format!("MATCH (n:{table}) {which} RETURN {};", read.join(", ")),
        vec![],
    )?;
    let stored: HashMap<String, Row> = stored.into_iter().map(|r| (col_s(&r, 0), r)).collect();
    let (same, missing): (Vec<&Row>, Vec<&Row>) = wanted.iter().partition(|r| stored.get(&col_s(r, 0)) == Some(*r));
    let same: HashSet<String> = same.into_iter().map(|r| col_s(r, 0)).collect();
    let mut gone: Vec<&String> = stored.keys().filter(|id| !same.contains(*id)).collect();
    gone.sort();
    if !gone.is_empty() {
        let q = format!("UNWIND $ids AS x MATCH (n:{table} {{id:x}}) DETACH DELETE n;");
        let mut delete = Prepared::new(conn, &q)?;
        for chunk in gone.chunks(ID_CHUNK) {
            delete.run(vec![("ids", strings(chunk))])?;
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut create = Prepared::new(conn, &insert(table, columns))?;
    for row in missing {
        let params: Vec<(&str, Value)> = columns.iter().copied().zip(row.iter().cloned()).collect();
        create.run(params)?;
    }
    Ok(())
}

/// Symbols defined in a file, ordered by start line; of two symbols that start
/// on the same line the enclosing one comes first.
pub(crate) fn symbols_in_file(conn: &Connection, path: &str) -> Result<Vec<NodeRec>> {
    let q = format!(
        "MATCH (n:Symbol) WHERE n.file_path = $p AND n.kind <> 'unresolved' \
         RETURN {} ORDER BY n.start_line, n.end_line DESC, n.id;",
        columns(NodeLabel::Symbol)
    );
    Ok(rows(conn, &q, vec![("p", st(path))])?
        .iter()
        .map(|r| node(NodeLabel::Symbol, r))
        .collect())
}

/// [`symbols_in_file`] through the primary key of the file and its CONTAINS
/// edges. One file per query: a list of them is joined by reading every edge
/// of the table (measured: 0.4 ms for one file, 16 ms for ten at once, in a
/// graph of 67,000 symbols).
pub(crate) fn symbols_of_file(conn: &Connection, path: &str) -> Result<Vec<NodeRec>> {
    let q = format!(
        "MATCH (f:File {{id:$f}})-[:CONTAINS]->(n:Symbol) WHERE n.kind <> 'unresolved' \
         RETURN {} ORDER BY n.start_line, n.end_line DESC, n.id;",
        columns(NodeLabel::Symbol)
    );
    Ok(rows(conn, &q, vec![("f", st(&file_id(path)))])?
        .iter()
        .map(|r| node(NodeLabel::Symbol, r))
        .collect())
}

/// So many files are read one after the other by [`symbols_of_files`].
const FEW_FILES: usize = 32;

/// [`symbols_of_file`] for each of these files, by its path. Those of more than a few are found
/// with one look at all symbols: hundreds of files can have a type of one name.
pub(crate) fn symbols_of_files(conn: &Connection, paths: &[&str]) -> Result<HashMap<String, Vec<NodeRec>>> {
    let paths: Vec<&str> = paths.iter().copied().collect::<BTreeSet<&str>>().into_iter().collect();
    if paths.len() <= FEW_FILES {
        let of_file = |path: &str| Ok((path.to_string(), symbols_of_file(conn, path)?));
        return paths.into_iter().map(of_file).collect();
    }
    let mut found: HashMap<String, Vec<NodeRec>> = paths.iter().map(|p| (p.to_string(), Vec::new())).collect();
    let q = format!(
        "UNWIND $paths AS p MATCH (n:Symbol) WHERE n.file_path = p AND n.kind <> 'unresolved' RETURN {};",
        columns(NodeLabel::Symbol)
    );
    let mut stmt = Prepared::new(conn, &q)?;
    for chunk in paths.chunks(ID_CHUNK) {
        for r in stmt.rows(vec![("paths", strings(chunk))])? {
            let n = node(NodeLabel::Symbol, &r);
            if let Some(of_file) = found.get_mut(&n.file_path) {
                of_file.push(n);
            }
        }
    }
    let place = |n: &NodeRec| (n.start_line, Reverse(n.end_line), n.id.clone());
    found.values_mut().for_each(|of_file| of_file.sort_by_cached_key(place));
    Ok(found)
}

/// The longest list of names that [`symbols_named`] compares with the name of each symbol.
const FEW_NAMES: usize = 32;

/// Symbols called one of `names`, by file and line, at most `most`: one scan
/// per chunk of names, however many there are. A long list is joined with the symbols,
/// which takes a quarter of the time (measured with 286 names: 22 ms and not 92).
/// The scan reads only where each symbol stands. To read everything about all of them
/// for the few that are found takes twice as long.
pub(crate) fn symbols_named(conn: &Connection, names: &[String], most: usize) -> Result<Vec<NodeRec>> {
    let names = distinct(names);
    if names.is_empty() || most == 0 {
        return Ok(Vec::new());
    }
    let of_these = match names.len() <= FEW_NAMES {
        true => "MATCH (n:Symbol) WHERE n.name IN $names",
        false => "UNWIND $names AS x MATCH (n:Symbol) WHERE n.name = x",
    };
    let place = "n.file_path, n.start_line, n.id";
    let q = format!("{of_these} AND n.kind <> 'unresolved' RETURN {place} ORDER BY {place} LIMIT {most};");
    let mut stmt = Prepared::new(conn, &q)?;
    let mut places: Vec<(String, i64, String)> = Vec::new();
    for chunk in names.chunks(ID_CHUNK) {
        let found = stmt.rows(vec![("names", strings(chunk))])?;
        places.extend(found.iter().map(|r| (col_s(r, 0), col_i(r, 1), col_s(r, 2))));
    }
    places.sort_unstable();
    places.truncate(most);
    let ids: Vec<&str> = places.iter().map(|(.., id)| id.as_str()).collect();
    let mut out = of_label(conn, NodeLabel::Symbol, &ids)?;
    out.sort_by(|a, b| (&a.file_path, a.start_line, &a.id).cmp(&(&b.file_path, b.start_line, &b.id)));
    Ok(out)
}

/// The names of functions, classes, types and constants outside tests, each
/// once, in the order of the alphabet (measured: 25 ms for 9,700 names in a
/// graph of 74,000 symbols).
pub(crate) fn symbol_names(conn: &Connection, kinds: &[&str]) -> Result<Vec<String>> {
    let found = rows(
        conn,
        "MATCH (n:Symbol) WHERE NOT n.is_test AND n.kind IN $kinds RETURN DISTINCT n.name;",
        vec![("kinds", strings(kinds))],
    )?;
    let mut names: Vec<String> = found.iter().map(|r| col_s(r, 0)).collect();
    names.sort_unstable();
    Ok(names)
}

/// Stored source text of a symbol; `None` for an unknown id or a placeholder.
pub(crate) fn symbol_body(conn: &Connection, id: &str) -> Result<Option<String>> {
    let found = rows(
        conn,
        "MATCH (s:Symbol {id:$id}) WHERE s.kind <> 'unresolved' RETURN s.body;",
        vec![("id", st(id))],
    )?;
    Ok(found.first().map(|r| col_s(r, 0)))
}
