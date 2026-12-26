//! Numbers the ranking step computes over the whole symbol graph and stores
//! on the symbols: rank, community and degree.
//!
//! They live on the Symbol row, so they go with the symbol. A new one starts at
//! "not computed", and those of the others are as the last ranking left them until
//! the next one: writing a file again or its edges does not touch them.

use crate::nodes::{distinct, ID_CHUNK};
use crate::search::{hit, HIT_COLS};
use crate::values::{col_f, col_i, col_s, count, each, int, rows, st, strings, take_s, Prepared};
use anyhow::Result;
use argus_core::{Hit, SymbolMetrics};
use lbug::{Connection, LogicalType, Value};
use std::collections::HashMap;

/// One metrics row as a struct, so a whole chunk travels as one list parameter.
fn metrics_row(m: &SymbolMetrics) -> Value {
    Value::Struct(vec![
        ("id".to_string(), st(&m.id)),
        ("rank".to_string(), Value::Double(m.rank)),
        ("community".to_string(), int(m.community)),
        ("degree".to_string(), int(m.degree)),
    ])
}

fn metrics_row_type() -> LogicalType {
    LogicalType::Struct {
        fields: vec![
            ("id".to_string(), LogicalType::String),
            ("rank".to_string(), LogicalType::Double),
            ("community".to_string(), LogicalType::Int64),
            ("degree".to_string(), LogicalType::Int64),
        ],
    }
}

/// Store rank, community and degree of one ranking run. Must run inside a
/// transaction, so the metrics of one ranking run are stored together.
///
/// Unknown ids and placeholders are skipped. Symbols that are not listed go
/// back to rank 0, community -1 and degree 0: the run left them out because no
/// edge touches them any more, and what an earlier run gave them is no longer
/// so. Of two rows for the same id the later one counts.
pub(crate) fn set_metrics(conn: &Connection, metrics: &[SymbolMetrics]) -> Result<()> {
    let wanted: HashMap<&str, &SymbolMetrics> = metrics.iter().map(|m| (m.id.as_str(), m)).collect();
    // One link more or less moves every rank a little and hardly a community, and
    // to write one column takes a third of the time that all of them take.
    let mut other_ranks = Vec::new();
    let mut others = Vec::new();
    let q = "MATCH (s:Symbol) WHERE s.kind <> 'unresolved' RETURN s.id, s.rank, s.community, s.degree;";
    each(conn, q, vec![], |mut r| {
        let id = take_s(&mut r, 0);
        let (rank, community, degree) = wanted
            .get(id.as_str())
            .map_or((0.0, -1, 0), |m| (m.rank, m.community, m.degree));
        let new = SymbolMetrics {
            id,
            rank,
            community,
            degree,
        };
        if (col_i(&r, 2), col_i(&r, 3)) != (community, degree) {
            others.push(new);
        } else if col_f(&r, 1).to_bits() != rank.to_bits() {
            other_ranks.push(new);
        }
        Ok(())
    })?;
    write(conn, "s.rank = r.rank", &other_ranks)?;
    let all = "s.rank = r.rank, s.community = r.community, s.degree = r.degree";
    write(conn, all, &others)
}

/// One statement per chunk: the rows are joined to the symbols through the
/// primary-key index and updated in one pass.
fn write(conn: &Connection, set: &str, metrics: &[SymbolMetrics]) -> Result<()> {
    if metrics.is_empty() {
        return Ok(());
    }
    let q = format!("UNWIND $rows AS r MATCH (s:Symbol {{id:r.id}}) SET {set};");
    let mut stmt = Prepared::new(conn, &q)?;
    for chunk in metrics.chunks(ID_CHUNK) {
        let list = Value::List(metrics_row_type(), chunk.iter().map(metrics_row).collect());
        stmt.run(vec![("rows", list)])?;
    }
    Ok(())
}

/// Number of symbols that a ranking run gave a community, which it gives to every
/// symbol that it is given.
pub(crate) fn ranked(conn: &Connection) -> Result<usize> {
    let found = count(
        conn,
        "MATCH (s:Symbol) WHERE s.community <> -1 RETURN count(s);",
        vec![],
    )?;
    Ok(usize::try_from(found).unwrap_or(0))
}

/// Stored metrics of the given symbols, in the order they were asked for.
/// Unknown ids and placeholders are skipped.
pub(crate) fn metrics(conn: &Connection, ids: &[String]) -> Result<Vec<SymbolMetrics>> {
    let ids = distinct(ids);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = Prepared::new(
        conn,
        "UNWIND $ids AS x MATCH (s:Symbol {id:x}) WHERE s.kind <> 'unresolved' \
         RETURN s.id, s.rank, s.community, s.degree;",
    )?;
    let mut found: HashMap<String, SymbolMetrics> = HashMap::new();
    for chunk in ids.chunks(ID_CHUNK) {
        for r in stmt.rows(vec![("ids", strings(chunk))])? {
            let m = SymbolMetrics {
                id: col_s(&r, 0),
                rank: col_f(&r, 1),
                community: col_i(&r, 2),
                degree: col_i(&r, 3),
            };
            found.insert(m.id.clone(), m);
        }
    }
    Ok(ids.iter().filter_map(|id| found.remove(*id)).collect())
}

/// Symbols by stored rank, highest first and then by qualified name,
/// optionally within one service or one community. Modules, tests and
/// placeholders are left out. `score` is the rank.
///
/// It is asked first which rank the last of them has, then which symbols these are, and only then
/// for everything about them. To sort all symbols with everything about them takes three times as
/// long (measured for 400 of 74,000: 41 ms and not 14).
pub(crate) fn top_ranked(
    conn: &Connection,
    service: Option<&str>,
    community: Option<i64>,
    limit: usize,
) -> Result<Vec<Hit>> {
    let mut conditions = vec!["s.kind <> 'module'", "s.kind <> 'unresolved'", "s.is_test = false"];
    let mut params = Vec::new();
    if let Some(service) = service {
        conditions.push("s.service = $service");
        params.push(("service", st(service)));
    }
    if let Some(community) = community {
        conditions.push("s.community = $community");
        params.push(("community", int(community)));
    }
    let of_these = format!("MATCH (s:Symbol) WHERE {}", conditions.join(" AND "));
    let ranks = format!("{of_these} RETURN s.rank ORDER BY s.rank DESC LIMIT {limit};");
    let ranks = rows(conn, &ranks, params.clone())?;
    let Some(last) = ranks.last() else {
        return Ok(Vec::new());
    };
    params.push(("least", Value::Double(col_f(last, 0))));
    let order = "ORDER BY s.rank DESC, s.qualified_name, s.id";
    let ids = format!("{of_these} AND s.rank >= $least RETURN s.id {order} LIMIT {limit};");
    let ids: Vec<String> = rows(conn, &ids, params)?.iter().map(|r| col_s(r, 0)).collect();
    let q = format!("UNWIND $ids AS x MATCH (s:Symbol {{id:x}}) RETURN {HIT_COLS}, s.rank {order};");
    let found = rows(conn, &q, vec![("ids", strings(&ids))])?;
    Ok(found.iter().map(|r| hit(r, col_f(r, 9))).collect())
}
