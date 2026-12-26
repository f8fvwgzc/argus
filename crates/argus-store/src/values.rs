//! Conversions between `lbug::Value` and plain Rust values, and the two small
//! query helpers every module uses.
//!
//! Reading never panics: a missing column or an unexpected type gives the
//! empty value, so a row from an older or damaged database cannot bring the
//! process down.

use anyhow::{Context, Result};
use lbug::{Connection, LogicalType, PreparedStatement, QueryResult, Value};

pub(crate) type Row = Vec<Value>;

pub(crate) fn vs(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null(_) => String::new(),
        o => o.to_string(),
    }
}

pub(crate) fn vi(v: &Value) -> i64 {
    match v {
        Value::Int64(i) => *i,
        Value::Int32(i) => i64::from(*i),
        Value::Int16(i) => i64::from(*i),
        Value::Int8(i) => i64::from(*i),
        Value::UInt32(i) => i64::from(*i),
        Value::UInt16(i) => i64::from(*i),
        Value::UInt8(i) => i64::from(*i),
        Value::UInt64(i) => i64::try_from(*i).unwrap_or(i64::MAX),
        _ => 0,
    }
}

pub(crate) fn vb(v: &Value) -> bool {
    matches!(v, Value::Bool(true))
}

pub(crate) fn vf(v: &Value) -> f64 {
    match v {
        Value::Double(f) => *f,
        Value::Float(f) => f64::from(*f),
        o => vi(o) as f64,
    }
}

/// A `STRING[]` column as a vector. Anything else reads as empty.
pub(crate) fn vlist(v: &Value) -> Vec<String> {
    match v {
        Value::List(_, items) | Value::Array(_, items) => items.iter().map(vs).collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn col_s(row: &[Value], i: usize) -> String {
    row.get(i).map(vs).unwrap_or_default()
}

/// As [`col_s`], and the row is left without it: a text of a big table is not
/// there twice while the table is read.
pub(crate) fn take_s(row: &mut [Value], i: usize) -> String {
    match row.get_mut(i) {
        Some(Value::String(s)) => std::mem::take(s),
        Some(other) => vs(other),
        None => String::new(),
    }
}

pub(crate) fn col_i(row: &[Value], i: usize) -> i64 {
    row.get(i).map(vi).unwrap_or(0)
}

pub(crate) fn col_b(row: &[Value], i: usize) -> bool {
    row.get(i).map(vb).unwrap_or(false)
}

pub(crate) fn col_f(row: &[Value], i: usize) -> f64 {
    row.get(i).map(vf).unwrap_or(0.0)
}

pub(crate) fn col_list(row: &[Value], i: usize) -> Vec<String> {
    row.get(i).map(vlist).unwrap_or_default()
}

/// A text. A zero byte in it becomes a space: a full-text index takes a word in up to
/// its zero byte and looks for another one when the row goes, which then never can
/// (`FTS index 'sym_fts' is inconsistent: term 'x' is missing during delete`).
pub(crate) fn st(s: &str) -> Value {
    Value::String(s.replace('\0', " "))
}

pub(crate) fn int(i: i64) -> Value {
    Value::Int64(i)
}

/// A `STRING[]` parameter. The element type is passed explicitly so that an
/// empty list still binds as a list of strings.
pub(crate) fn strings<S: AsRef<str>>(items: &[S]) -> Value {
    Value::List(LogicalType::String, items.iter().map(|s| st(s.as_ref())).collect())
}

/// A `STRING[][]` parameter of (a, b) pairs; a query reads one as `p[1]`, `p[2]`.
pub(crate) fn pairs<A: AsRef<str>, B: AsRef<str>>(items: &[(A, B)]) -> Value {
    let pair = |(a, b): &(A, B)| Value::List(LogicalType::String, vec![st(a.as_ref()), st(b.as_ref())]);
    let of_strings = LogicalType::List {
        child_type: Box::new(LogicalType::String),
    };
    Value::List(of_strings, items.iter().map(pair).collect())
}

pub(crate) fn ints(items: &[i64]) -> Value {
    Value::List(LogicalType::Int64, items.iter().map(|i| Value::Int64(*i)).collect())
}

/// A `FLOAT[]` parameter: one embedding.
pub(crate) fn floats(items: &[f32]) -> Value {
    Value::List(LogicalType::Float, items.iter().map(|f| Value::Float(*f)).collect())
}

/// A list of strings as the JSON text a STRING column stores.
pub(crate) fn json_list<S: AsRef<str>>(items: &[S]) -> String {
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    // Serializing strings cannot fail; the empty list is what a failure would mean.
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}

/// One string as it stands inside the text [`json_list`] writes, quotes included.
pub(crate) fn json_text(item: &str) -> String {
    serde_json::to_string(item).unwrap_or_else(|_| "\"\"".to_string())
}

/// The list a JSON column holds. Text that is not a JSON list of strings
/// reads as empty, like any other value of an unexpected shape.
pub(crate) fn parse_json_list(text: &str) -> Vec<String> {
    serde_json::from_str(text).unwrap_or_default()
}

/// Run a statement without parameters and drop its result.
pub(crate) fn run(conn: &Connection, q: &str) -> Result<()> {
    conn.query(q).with_context(|| format!("query failed: {q}"))?;
    Ok(())
}

/// Run a statement with parameters and collect its rows.
pub(crate) fn rows(conn: &Connection, q: &str, params: Vec<(&str, Value)>) -> Result<Vec<Row>> {
    Prepared::new(conn, q)?.rows(params)
}

/// Run a statement with parameters and hand over its rows one after another, for
/// an answer that can be big. LadybugDB keeps the answer in its own pages, and only
/// the row that is read is there besides.
pub(crate) fn each(
    conn: &Connection,
    q: &str,
    params: Vec<(&str, Value)>,
    take: impl FnMut(Row) -> Result<()>,
) -> Result<()> {
    Prepared::new(conn, q)?.each(params, take)
}

/// First column of the first row as an integer; 0 when there is no row.
pub(crate) fn count(conn: &Connection, q: &str, params: Vec<(&str, Value)>) -> Result<i64> {
    Ok(rows(conn, q, params)?.first().map(|r| col_i(r, 0)).unwrap_or(0))
}

/// A prepared statement bound to its connection, so a loop can run it many
/// times without planning it again.
pub(crate) struct Prepared<'c, 'db> {
    conn: &'c Connection<'db>,
    stmt: PreparedStatement,
    /// Kept for error messages.
    query: String,
}

impl<'c, 'db> Prepared<'c, 'db> {
    pub(crate) fn new(conn: &'c Connection<'db>, query: &str) -> Result<Self> {
        let stmt = conn
            .prepare(query)
            .with_context(|| format!("prepare failed: {query}"))?;
        Ok(Prepared {
            conn,
            stmt,
            query: query.to_string(),
        })
    }

    fn execute(&mut self, params: Vec<(&str, Value)>) -> Result<QueryResult<'db>> {
        let found = self.conn.execute(&mut self.stmt, params);
        found.with_context(|| format!("query failed: {}", self.query))
    }

    pub(crate) fn rows(&mut self, params: Vec<(&str, Value)>) -> Result<Vec<Row>> {
        Ok(self.execute(params)?.collect())
    }

    /// As [`each`].
    pub(crate) fn each(&mut self, params: Vec<(&str, Value)>, take: impl FnMut(Row) -> Result<()>) -> Result<()> {
        self.execute(params)?.try_for_each(take)
    }

    pub(crate) fn run(&mut self, params: Vec<(&str, Value)>) -> Result<()> {
        self.execute(params).map(drop)
    }
}
