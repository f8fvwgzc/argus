//! Records of the desktop app ([`AppRecord`]): one table, told apart by kind.

use crate::values::{col_i, col_s, int, rows, st, Prepared, Row};
use anyhow::Result;
use argus_core::AppRecord;
use lbug::Connection;

const COLS: &str = "r.kind, r.id, r.owner, r.seq, r.updated_at, r.data";

fn record(r: &Row) -> AppRecord {
    AppRecord {
        kind: col_s(r, 0),
        id: col_s(r, 1),
        owner: col_s(r, 2),
        seq: col_i(r, 3),
        updated_at: col_i(r, 4),
        data: col_s(r, 5),
    }
}

/// The primary key: two kinds may use the same id.
fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// Insert or replace records by kind and id.
pub(crate) fn put(conn: &Connection, records: &[AppRecord]) -> Result<()> {
    let mut stmt = Prepared::new(
        conn,
        "MERGE (r:AppRecord {key:$key}) SET r.kind = $kind, r.id = $id, r.owner = $owner, r.seq = $seq, \
         r.updated_at = $updated_at, r.data = $data;",
    )?;
    for r in records {
        stmt.run(vec![
            ("key", st(&key(&r.kind, &r.id))),
            ("kind", st(&r.kind)),
            ("id", st(&r.id)),
            ("owner", st(&r.owner)),
            ("seq", int(r.seq)),
            ("updated_at", int(r.updated_at)),
            ("data", st(&r.data)),
        ])?;
    }
    Ok(())
}

pub(crate) fn get(conn: &Connection, kind: &str, id: &str) -> Result<Option<AppRecord>> {
    let q = format!("MATCH (r:AppRecord {{key:$key}}) RETURN {COLS};");
    Ok(rows(conn, &q, vec![("key", st(&key(kind, id)))])?.first().map(record))
}

/// Records of `kind` with a `seq` above `after`, of one owner or ("") of all,
/// ordered by owner, `seq` and id.
pub(crate) fn list(conn: &Connection, kind: &str, owner: &str, after: i64) -> Result<Vec<AppRecord>> {
    let q = format!(
        "MATCH (r:AppRecord) WHERE r.kind = $kind AND ($owner = '' OR r.owner = $owner) AND r.seq > $after \
         RETURN {COLS} ORDER BY r.owner, r.seq, r.id;"
    );
    let params = vec![("kind", st(kind)), ("owner", st(owner)), ("after", int(after))];
    Ok(rows(conn, &q, params)?.iter().map(record).collect())
}

pub(crate) fn delete(conn: &Connection, kind: &str, id: &str) -> Result<()> {
    rows(
        conn,
        "MATCH (r:AppRecord {key:$key}) DELETE r;",
        vec![("key", st(&key(kind, id)))],
    )?;
    Ok(())
}

pub(crate) fn delete_of(conn: &Connection, kind: &str, owner: &str) -> Result<()> {
    rows(
        conn,
        "MATCH (r:AppRecord) WHERE r.kind = $kind AND r.owner = $owner DELETE r;",
        vec![("kind", st(kind)), ("owner", st(owner))],
    )?;
    Ok(())
}
