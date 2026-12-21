//! The databases the files describe, as the resolver put them together
//! ([`Schema`]), stored so that they read back exactly as they were.
//!
//! Each table is a DbTable node that holds its definition. What a database
//! says as a whole is one DbSchema row, which also keeps the order of its tables.

use crate::nodes::ID_CHUNK;
use crate::values::{col_s, int, json_list, parse_json_list, rows, run, st, strings, Prepared, Row};
use anyhow::{anyhow, Context, Result};
use argus_core::schema::{Database, EnumDef, Extension, Schema, Table};
use argus_core::{table_id_in, NodeLabel, Resolved};
use lbug::{Connection, Value};
use serde_json::to_string as json;
use std::collections::{HashMap, HashSet};

/// The columns of a table in the order of its rows here, the id first.
const TABLE_COLS: &[&str] = &[
    "id",
    "name",
    "database",
    "def",
    "comment",
    "service",
    "file_path",
    "start_line",
    "end_line",
];
const DATABASE_COLS: &[&str] = &["id", "seq", "name", "source", "tables", "enums", "unread"];

/// Make the stored tables and databases those of `resolved`. The edges of the
/// tables must be gone. Must run inside a transaction.
pub(crate) fn replace(conn: &Connection, resolved: &Resolved) -> Result<()> {
    set_rows(conn, "DbTable", TABLE_COLS, &table_rows(resolved)?)?;
    set_rows(conn, "DbSchema", DATABASE_COLS, &database_rows(&resolved.schema)?)
}

/// One row for each table: the nodes the resolver gives, with the definition of
/// those that a file describes, and the described ones it gives no node for.
/// Of two with one id the first is written.
fn table_rows(resolved: &Resolved) -> Result<Vec<Row>> {
    let mut in_order: Vec<(String, String, &Table)> = Vec::new();
    for database in &resolved.schema.databases {
        let of = database.id();
        let tables = database.tables.iter();
        in_order.extend(tables.map(|t| (table_id_in(&of, &t.name), of.clone(), t)));
    }
    let mut described: HashMap<&str, (&str, &Table)> = HashMap::new();
    for (id, database, table) in &in_order {
        described.entry(id).or_insert((database, table));
    }

    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    let nodes = resolved.nodes.iter().filter(|n| n.label == NodeLabel::DbTable);
    for n in nodes.filter(|n| seen.insert(n.id.as_str())) {
        let (database, def, comment) = match described.get(n.id.as_str()) {
            Some((database, table)) => (*database, json(table)?, table.comment.as_str()),
            None => (n.kind.as_str(), String::new(), ""),
        };
        out.push(vec![
            st(&n.id),
            st(&n.name),
            st(database),
            st(&def),
            st(comment),
            st(&n.service),
            st(&n.file_path),
            int(n.start_line),
            int(n.end_line),
        ]);
    }
    for (id, database, table) in in_order.iter().filter(|(id, _, _)| seen.insert(id.as_str())) {
        out.push(vec![
            st(id),
            st(&table.name),
            st(database),
            st(&json(table)?),
            st(&table.comment),
            st(""),
            st(&table.place.file),
            int(table.place.line),
            int(table.place.line),
        ]);
    }
    Ok(out)
}

fn database_rows(schema: &Schema) -> Result<Vec<Row>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for database in &schema.databases {
        let id = database.id();
        if !seen.insert(id.clone()) {
            continue;
        }
        let mut of_this: HashSet<String> = HashSet::new();
        let tables = database.tables.iter().map(|t| table_id_in(&id, &t.name));
        let tables: Vec<String> = tables.filter(|t| of_this.insert(t.clone())).collect();
        out.push(vec![
            st(&id),
            int(out.len() as i64),
            st(&database.name),
            st(&json(&database.source)?),
            st(&json_list(&tables)),
            st(&enums_column(database)?),
            st(&json(&database.unread)?),
        ]);
    }
    Ok(out)
}

/// Make the rows of a node table the `wanted` ones, whose ids are all different.
///
/// A row that is there as it is wanted is left alone: a run follows every
/// edited file, most tables are the same after it, and the place of a deleted
/// row is not used again, so writing all of them anew would make the database
/// grow by their size with every edit.
fn set_rows(conn: &Connection, table: &str, columns: &[&str], wanted: &[Row]) -> Result<()> {
    let read: Vec<String> = columns.iter().map(|c| format!("n.{c}")).collect();
    let stored = rows(conn, &format!("MATCH (n:{table}) RETURN {};", read.join(", ")), vec![])?;
    let stored: HashMap<String, Row> = stored.into_iter().map(|r| (col_s(&r, 0), r)).collect();
    let (same, missing): (Vec<&Row>, Vec<&Row>) = wanted.iter().partition(|r| stored.get(&col_s(r, 0)) == Some(*r));
    let same: HashSet<String> = same.into_iter().map(|r| col_s(r, 0)).collect();
    let gone: Vec<&String> = stored.keys().filter(|id| !same.contains(*id)).collect();
    if !gone.is_empty() {
        let q = format!("UNWIND $ids AS x MATCH (n:{table} {{id:x}}) DELETE n;");
        let mut delete = Prepared::new(conn, &q)?;
        for chunk in gone.chunks(ID_CHUNK) {
            delete.run(vec![("ids", strings(chunk))])?;
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let written: Vec<String> = columns.iter().map(|c| format!("{c}:${c}")).collect();
    let mut create = Prepared::new(conn, &format!("CREATE (:{table} {{{}}});", written.join(", ")))?;
    for row in missing {
        let params: Vec<(&str, Value)> = columns.iter().copied().zip(row.iter().cloned()).collect();
        create.run(params)?;
    }
    Ok(())
}

/// The databases as they were given to [`replace`].
pub(crate) fn schema(conn: &Connection) -> Result<Schema> {
    // One snapshot for both reads: an index run can be writing beside this.
    run(conn, "BEGIN TRANSACTION READ ONLY;")?;
    let found = read(conn);
    // Nothing was written; either way of ending the transaction releases it.
    let _ = conn.query("COMMIT;");
    found
}

fn read(conn: &Connection) -> Result<Schema> {
    let mut tables: HashMap<String, Table> = HashMap::new();
    for r in rows(
        conn,
        "MATCH (t:DbTable) WHERE t.def <> '' RETURN t.id, t.name, t.def;",
        vec![],
    )? {
        let table = serde_json::from_str(&col_s(&r, 2));
        tables.insert(col_s(&r, 0), table.with_context(|| damaged(&col_s(&r, 1)))?);
    }
    let mut databases = Vec::new();
    for r in rows(
        conn,
        "MATCH (d:DbSchema) RETURN d.id, d.name, d.source, d.tables, d.enums, d.unread ORDER BY d.seq;",
        vec![],
    )? {
        let of = || damaged(&col_s(&r, 0));
        let own = parse_json_list(&col_s(&r, 3)).into_iter().map(|id| tables.remove(&id));
        let (enums, extensions) = read_enums_column(&col_s(&r, 4)).with_context(of)?;
        databases.push(Database {
            name: col_s(&r, 1),
            source: serde_json::from_str(&col_s(&r, 2)).with_context(of)?,
            tables: own.collect::<Option<_>>().ok_or_else(|| anyhow!(of()))?,
            enums,
            unread: serde_json::from_str(&col_s(&r, 5)).with_context(of)?,
            extensions,
        });
    }
    Ok(Schema { databases })
}

/// What the column `enums` of a DbSchema row holds: the list of enums, and for a
/// database with extensions (`CREATE EXTENSION vector`) an object with the enums
/// and the extensions. So the node table keeps its columns, and what an older
/// Argus stored reads as before.
fn enums_column(database: &Database) -> Result<String> {
    if database.extensions.is_empty() {
        return Ok(json(&database.enums)?);
    }
    let both = serde_json::json!({ "enums": database.enums, "extensions": database.extensions });
    Ok(json(&both)?)
}

/// The enums and extensions that [`enums_column`] wrote.
fn read_enums_column(text: &str) -> serde_json::Result<(Vec<EnumDef>, Vec<Extension>)> {
    match serde_json::from_str(text)? {
        serde_json::Value::Object(mut both) => {
            let mut take = |key: &str| both.remove(key).unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
            let enums = serde_json::from_value(take("enums"))?;
            Ok((enums, serde_json::from_value(take("extensions"))?))
        }
        enums => Ok((serde_json::from_value(enums)?, Vec::new())),
    }
}

/// What is stored and does not read is an error and not an empty value: the
/// caller would say that the repository has no such table.
fn damaged(what: &str) -> String {
    format!("what the graph holds about {what} cannot be read; `argus index --force` builds it again")
}
