//! Writing the resolver's output: derived nodes and every edge with its provenance.
//! What is stored already as it should be is left alone.

use crate::databases;
use crate::nodes::set_rows;
use crate::schema::{quoted, rel_pairs};
use crate::values::{each, int, run, st, take_s, Prepared, Row};
use anyhow::{bail, Context, Result};
use argus_core::{kind, method, EdgeRec, EdgeType, NodeLabel, NodeRec, Resolved};
use lbug::{Connection, Value};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// From this many edges of one type on, a bulk load (`COPY FROM`) pays for its file.
/// One statement per edge costs about 45 microseconds; a bulk load writes
/// 150,000 edges in a third of a second.
pub(crate) const BULK_EDGES: usize = 2_000;

/// A bulk load writes all edges of a type again. That pays when more than one in
/// this many of them differs.
const BULK_WHEN_ONE_IN: usize = 8;

/// How the edges are written.
///
/// LadybugDB has the rows of a `COPY FROM` in no log. They are on the disk when the
/// checkpoint that follows the commit has gone well, and until then the log says only
/// that the edges they replace are deleted.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum EdgeLoad {
    /// The edges of a type of which many differ are written anew, with one
    /// `COPY FROM`, and the others by statements.
    Bulk,
    /// The same, but only for a type of which no edge is stored: for a disk on which
    /// that checkpoint can fail.
    BulkOfNew,
    /// One statement per edge, whatever their number.
    Statements,
}

/// What [`replace`] did with the edges.
pub(crate) struct Replaced {
    /// Not stored, because an endpoint does not exist (or because they were
    /// CONTAINS edges, which the indexer owns).
    pub skipped: usize,
    /// Deleted and written, together: an edge that is another one now counts for both.
    pub changes: usize,
}

/// Replace all derived data with `resolved`. Must run inside a transaction,
/// so a failure leaves the previous graph in place.
///
/// An edge that is stored as it should be stays, and says since when it is known:
/// its commit and its time are those of the run that wrote it. A run follows every
/// edited file, and all but a few edges are the same after it.
pub(crate) fn replace(
    conn: &Connection,
    resolved: &Resolved,
    commit: &str,
    now: i64,
    load: EdgeLoad,
) -> Result<Replaced> {
    check(resolved)?;
    // Before the edges are compared: those of a node that goes away go with it.
    set_nodes(conn, &resolved.nodes)?;
    databases::replace(conn, resolved)?;
    let wanted = storable(conn, &resolved.edges)?;
    let mut done = Replaced {
        skipped: resolved.edges.len() - wanted.values().map(Vec::len).sum::<usize>(),
        changes: 0,
    };
    for edge_type in EdgeType::ALL {
        let Some((from, to)) = endpoints(edge_type) else {
            continue;
        };
        let table = EdgeTable {
            conn,
            edge_type,
            from,
            to,
            commit,
            now,
        };
        done.changes += table.set(wanted.get(&edge_type).map_or(&[], Vec::as_slice), load)?;
    }
    Ok(done)
}

/// Refuse input that would break a rule of the graph before anything is deleted.
fn check(resolved: &Resolved) -> Result<()> {
    for n in &resolved.nodes {
        let derived = match n.label {
            NodeLabel::ApiEndpoint | NodeLabel::DbTable | NodeLabel::Queue => true,
            NodeLabel::Symbol => n.kind == kind::UNRESOLVED,
            NodeLabel::Repository | NodeLabel::Service | NodeLabel::File => false,
        };
        if !derived {
            bail!(
                "{} node {} ({}) is not a derived node; only ApiEndpoint, DbTable, Queue and placeholder \
                 Symbols are written by replace_edges",
                n.label.as_str(),
                n.id,
                n.name
            );
        }
    }
    // Every edge keeps its provenance; an edge without a known method has none.
    for e in &resolved.edges {
        if ![method::STATIC, method::INFERRED, method::UNRESOLVED].contains(&e.method.as_str()) {
            bail!(
                "{} edge {} -> {} has unknown method '{}'",
                e.edge_type,
                e.from,
                e.to,
                e.method
            );
        }
    }
    Ok(())
}

/// The derived nodes, without the tables: their label, the condition that tells
/// their rows from others of the table, and their columns in the order of [`node_row`].
const DERIVED: [(NodeLabel, &str, &[&str]); 3] = [
    (
        NodeLabel::ApiEndpoint,
        "",
        &[
            "id",
            "name",
            "method",
            "service",
            "file_path",
            "start_line",
            "end_line",
            "route",
        ],
    ),
    (
        NodeLabel::Queue,
        "",
        &["id", "name", "kind", "service", "file_path", "start_line", "end_line"],
    ),
    (
        NodeLabel::Symbol,
        "WHERE n.kind = 'unresolved'",
        &[
            "id",
            "name",
            "kind",
            "service",
            "file_path",
            "start_line",
            "end_line",
            "qualified_name",
            "signature",
            "doc",
            "is_test",
            "body",
            "search_text",
        ],
    ),
];

fn node_row(n: &NodeRec) -> Row {
    let mut row = vec![
        st(&n.id),
        st(&n.name),
        st(&n.kind),
        st(&n.service),
        st(&n.file_path),
        int(n.start_line),
        int(n.end_line),
    ];
    match n.label {
        NodeLabel::Queue => {}
        NodeLabel::ApiEndpoint => row.push(st(&n.qualified_name)),
        // A placeholder has no body and is not searched for.
        _ => row.extend([
            st(&n.qualified_name),
            st(&n.signature),
            st(&n.doc),
            Value::Bool(n.is_test),
            st(""),
            st(""),
        ]),
    }
    row
}

/// Make the stored derived nodes the wanted ones, without the tables
/// ([`databases::replace`] sees to them).
fn set_nodes(conn: &Connection, nodes: &[NodeRec]) -> Result<()> {
    for (label, which, columns) in DERIVED {
        // The same node may be derived from several facts; it is written once.
        let mut seen: HashSet<&str> = HashSet::new();
        let of_label = nodes.iter().filter(|n| n.label == label && seen.insert(&n.id));
        let wanted: Vec<Row> = of_label.map(node_row).collect();
        set_rows(conn, label.as_str(), which, columns, &wanted)?;
    }
    Ok(())
}

/// The one (from, to) table pair of an edge type; `None` for CONTAINS, which
/// is written with the files and never by the resolver.
fn endpoints(t: EdgeType) -> Option<(NodeLabel, NodeLabel)> {
    match rel_pairs(t) {
        [pair] if t != EdgeType::Contains => Some(*pair),
        _ => None,
    }
}

/// The edges whose two endpoints exist, by type. An edge to a node that is not
/// there is left out instead of failing the run: the resolver works from staged
/// sites, and a file may have been deleted since they were staged.
///
/// Must run after the derived nodes are written, so that they count.
fn storable<'a>(conn: &Connection, edges: &'a [EdgeRec]) -> Result<HashMap<EdgeType, Vec<&'a EdgeRec>>> {
    let mut known: HashMap<NodeLabel, HashSet<String>> = HashMap::new();
    let mut out: HashMap<EdgeType, Vec<&EdgeRec>> = HashMap::new();
    for e in edges {
        let Some((from, to)) = endpoints(e.edge_type) else {
            continue;
        };
        for label in [from, to] {
            if let Entry::Vacant(v) = known.entry(label) {
                let ids = v.insert(HashSet::new());
                each(
                    conn,
                    &format!("MATCH (n:{}) RETURN n.id;", label.as_str()),
                    vec![],
                    |mut r| {
                        ids.insert(take_s(&mut r, 0));
                        Ok(())
                    },
                )?;
            }
        }
        let exists = |label: NodeLabel, id: &str| known.get(&label).is_some_and(|ids| ids.contains(id));
        if exists(from, &e.from) && exists(to, &e.to) {
            out.entry(e.edge_type).or_default().push(e);
        }
    }
    Ok(out)
}

/// The stored edges of one type. They run between nodes of one label each.
struct EdgeTable<'a, 'db> {
    conn: &'a Connection<'db>,
    edge_type: EdgeType,
    from: NodeLabel,
    to: NodeLabel,
    /// What an edge that is written says of the run.
    commit: &'a str,
    now: i64,
}

/// What the stored edges say of a wanted one.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    /// Nothing so far.
    Missing,
    /// It is there as it is wanted.
    Stored,
    /// There is another one between the two nodes, or more than one.
    Differs,
}

/// What makes the stored edges the wanted ones.
struct Difference<'e> {
    /// The ends of stored edges that have to go.
    gone: Vec<(String, String)>,
    missing: Vec<&'e EdgeRec>,
}

impl EdgeTable<'_, '_> {
    /// Make the stored edges the `wanted` ones. Returns the number of
    /// [`changes`](Replaced::changes).
    fn set(&self, wanted: &[&EdgeRec], load: EdgeLoad) -> Result<usize> {
        let Difference { gone, missing } = self.compare(wanted)?;
        let changes = gone.len() + missing.len();
        let few = changes < BULK_EDGES || changes < wanted.len() / BULK_WHEN_ONE_IN;
        let none_stored = gone.is_empty() && missing.len() == wanted.len();
        let by_statement = match load {
            EdgeLoad::Bulk => few,
            EdgeLoad::BulkOfNew => few || !none_stored,
            EdgeLoad::Statements => true,
        };
        if by_statement {
            self.delete(&gone)?;
            self.insert(&missing)?;
        } else {
            // Few enough edges to be written one by one are left when many go away.
            run(
                self.conn,
                &format!("MATCH ()-[r:{}]->() DELETE r;", self.edge_type.as_str()),
            )?;
            match wanted.len() < BULK_EDGES {
                true => self.insert(wanted)?,
                false => self.copy(wanted)?,
            }
        }
        Ok(changes)
    }

    fn compare<'e>(&self, wanted: &[&'e EdgeRec]) -> Result<Difference<'e>> {
        let mut places: HashMap<(&str, &str), usize> = HashMap::new();
        let mut known = vec![Known::Missing; wanted.len()];
        let mut gone = Vec::new();
        let q = format!(
            "MATCH (a:{})-[r:{}]->(b:{}) \
             RETURN a.id, b.id, r.confidence, r.method, r.evidence_file, r.start_line, r.end_line;",
            self.from.as_str(),
            self.edge_type.as_str(),
            self.to.as_str()
        );
        each(self.conn, &q, vec![], |mut row| {
            // Not made for a graph that has no edges yet.
            if places.is_empty() {
                for (i, e) in wanted.iter().enumerate() {
                    // Two that are wanted between the same nodes are both written again.
                    let first = *places.entry((&e.from, &e.to)).or_insert(i);
                    if first != i {
                        known[first] = Known::Differs;
                    }
                }
            }
            let (from, to) = (take_s(&mut row, 0), take_s(&mut row, 1));
            let place = places.get(&(from.as_str(), to.as_str())).copied();
            let same = place.is_some_and(|i| known[i] == Known::Missing && holds(&row, wanted[i]));
            if let Some(i) = place {
                known[i] = if same { Known::Stored } else { Known::Differs };
            }
            if !same {
                gone.push((from, to));
            }
            Ok(())
        })?;
        let missing = wanted.iter().zip(&known).filter(|(_, known)| **known != Known::Stored);
        Ok(Difference {
            gone,
            missing: missing.map(|(e, _)| *e).collect(),
        })
    }

    /// Delete every edge between each of the pairs.
    fn delete(&self, pairs: &[(String, String)]) -> Result<()> {
        if pairs.is_empty() {
            return Ok(());
        }
        let q = format!(
            "MATCH (a:{} {{id:$a}})-[r:{}]->(b:{} {{id:$b}}) DELETE r;",
            self.from.as_str(),
            self.edge_type.as_str(),
            self.to.as_str()
        );
        let mut delete = Prepared::new(self.conn, &q)?;
        for (from, to) in pairs {
            delete.run(vec![("a", st(from)), ("b", st(to))])?;
        }
        Ok(())
    }

    fn insert(&self, edges: &[&EdgeRec]) -> Result<()> {
        if edges.is_empty() {
            return Ok(());
        }
        let q = format!(
            "MATCH (a:{} {{id:$a}}), (b:{} {{id:$b}}) \
             CREATE (a)-[:{} {{confidence:$c, method:$m, evidence_file:$f, start_line:$sl, end_line:$el, \
             commit:$commit, created_at:$at}}]->(b);",
            self.from.as_str(),
            self.to.as_str(),
            self.edge_type.as_str()
        );
        let mut insert = Prepared::new(self.conn, &q)?;
        for e in edges {
            insert.run(vec![
                ("a", st(&e.from)),
                ("b", st(&e.to)),
                ("c", Value::Double(e.confidence)),
                ("m", st(&e.method)),
                ("f", st(&e.evidence_file)),
                ("sl", int(e.start_line)),
                ("el", int(e.end_line)),
                ("commit", st(self.commit)),
                ("at", int(self.now)),
            ])?;
        }
        Ok(())
    }

    /// Write edges with `COPY FROM`. The columns of the file are the two endpoint
    /// ids and then the provenance columns in table order.
    ///
    /// A row the CSV reader could not take back exactly (a line break inside a
    /// string, a confidence that is not a number) is written with a statement
    /// instead, so both ways store the same values.
    fn copy(&self, edges: &[&EdgeRec]) -> Result<()> {
        let scratch = Scratch::new()?;
        let path = scratch.0.join(format!("{}.csv", self.edge_type.as_str()));
        let cannot_write = || format!("cannot write {}", path.display());
        let mut file = BufWriter::new(File::create(&path).with_context(cannot_write)?);
        let mut by_statement: Vec<&EdgeRec> = Vec::new();
        let commit_ok = csv_safe(self.commit);
        let mut line = String::new();
        for e in edges {
            let texts = [&e.from, &e.to, &e.method, &e.evidence_file];
            if !commit_ok || !e.confidence.is_finite() || !texts.iter().all(|s| csv_safe(s)) {
                by_statement.push(e);
                continue;
            }
            line.clear();
            for text in [&e.from, &e.to] {
                csv_text(&mut line, text);
                line.push(',');
            }
            // `{}` prints the shortest text that reads back as the same f64.
            let _ = write!(line, "{},", e.confidence);
            for text in [&e.method, &e.evidence_file] {
                csv_text(&mut line, text);
                line.push(',');
            }
            let _ = write!(line, "{},{},", e.start_line, e.end_line);
            csv_text(&mut line, self.commit);
            let _ = writeln!(line, ",{}", self.now);
            file.write_all(line.as_bytes()).with_context(cannot_write)?;
        }
        file.flush().with_context(cannot_write)?;
        drop(file);
        // Every option is spelled out: the reader must not guess the dialect from the data.
        run(
            self.conn,
            &format!(
                "COPY {} FROM '{}' (HEADER=false, DELIM=',', QUOTE='\"', ESCAPE='\"', AUTO_DETECT=false);",
                self.edge_type.as_str(),
                quoted(&path.to_string_lossy())
            ),
        )?;
        self.insert(&by_statement)
    }
}

/// Whether a row that [`EdgeTable::compare`] reads says of the edge what `e` says,
/// its confidence bit by bit.
fn holds(row: &Row, e: &EdgeRec) -> bool {
    let [_, _, Value::Double(confidence), Value::String(method), Value::String(file), Value::Int64(start), Value::Int64(end)] =
        row.as_slice()
    else {
        return false;
    };
    confidence.to_bits() == e.confidence.to_bits()
        && (method, file) == (&e.method, &e.evidence_file)
        && (*start, *end) == (e.start_line, e.end_line)
}

/// True when the CSV reader takes the text back unchanged from a quoted
/// field. Quotes are doubled and anything else may stand as it is, except
/// control characters: the parallel reader does not accept a line break
/// inside a field.
fn csv_safe(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// Append a quoted CSV field. It is always quoted: an unquoted empty field
/// would be read as null, not as the empty string.
fn csv_text(csv: &mut String, text: &str) {
    csv.push('"');
    for c in text.chars() {
        if c == '"' {
            csv.push('"');
        }
        csv.push(c);
    }
    csv.push('"');
}

/// A private directory for the files of one bulk load, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "argus-edges-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Not `recursive`: a directory that already exists is not ours to write into.
        builder
            .create(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
