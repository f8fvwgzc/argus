//! What SQL text says about a schema: `CREATE TABLE`, `ALTER TABLE`, ...
//!
//! PostgreSQL first, and the words of MySQL, SQLite, SQL Server and Oracle where
//! they say the same. The text is cut into statements, each statement is read by
//! its shape, and everything that is no statement about tables is stepped over.
//!
//! What it does not read, on purpose:
//! * The body of a function, a procedure or a trigger, unless the same text
//!   calls it: creating it changes no table.
//! * Temporary tables and views, and what is said about them in the same text.
//! * `SELECT ... INTO t`, composite types, domains, sequences and grants.

mod change;
mod control;
mod cursor;
mod lex;
mod marks;
mod table;
#[cfg(test)]
mod tests;

use argus_core::schema::{ColumnDef, KeyKind, SchemaOp};
use std::collections::{HashMap, HashSet};

pub(crate) use marks::is_way_back;

/// One statement about the schema.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Statement {
    pub op: SchemaOp,
    /// First and last line in the file.
    pub lines: (i64, i64),
    pub certain: bool,
}

impl Statement {
    /// Keeps every line inside of `lines`, the place of the string in the file:
    /// a line break written as `\n` is none in the file.
    pub(crate) fn within(mut self, lines: (i64, i64)) -> Statement {
        let inside = |line: i64| line.min(lines.1).max(lines.0);
        self.lines = (inside(self.lines.0), inside(self.lines.1));
        for_each_line(&mut self.op, |line| *line = inside(*line));
        self
    }
}

/// Visits the line of every column and key an operation has.
pub(crate) fn for_each_line(op: &mut SchemaOp, mut change: impl FnMut(&mut i64)) {
    match op {
        SchemaOp::CreateTable(table) => {
            table.columns.iter_mut().for_each(|c| change(&mut c.line));
            table.keys.iter_mut().for_each(|k| change(&mut k.line));
        }
        SchemaOp::AddColumn { column, .. } => change(&mut column.line),
        SchemaOp::AddKey { key, .. } => change(&mut key.line),
        _ => {}
    }
}

/// The statements of a SQL text in order, the ones about the schema only. Any
/// text can be given: one that is not SQL gives nothing. `first_line` is the
/// line of the file the text starts on (a string inside code).
///
/// A part that the program fills in stands as a hole: `${...}`, `{...}`, `%s`.
/// A table behind an unknown schema (`${schema}.orders`) is known, one with an
/// unknown part in its name is not.
#[allow(dead_code, reason = "called by the readers")]
pub(crate) fn statements(sql: &str, first_line: i64) -> Vec<Statement> {
    if !may_be_about_tables(sql) {
        return Vec::new();
    }
    let mut reader = Reader::new(false);
    reader.read(sql, first_line, lex::Place::Program, 0);
    reader.finish()
}

/// [`statements`] of a whole SQL file: nobody asks whether it is SQL, and a
/// statement that is not understood is reported as one.
pub(crate) fn file_statements(sql: &str) -> Vec<Statement> {
    // Data alone can fill a large file.
    if !may_be_about_tables(sql) {
        return Vec::new();
    }
    let mut reader = Reader::new(true);
    reader.read(sql, 1, lex::Place::File, 0);
    reader.finish()
}

/// Cheap test that keeps ordinary strings away from the tokenizer.
fn may_be_about_tables(text: &str) -> bool {
    ["create", "alter", "drop", "rename", "comment"]
        .iter()
        .any(|w| lex::contains_word(text, w))
}

/// The statements read so far, and what the rest of the text needs to know.
struct Reader {
    /// The text is known to be SQL.
    trusted: bool,
    out: Vec<Statement>,
    /// Places in `out` that a later statement made untrue.
    taken_back: HashSet<usize>,
    /// Where in `out` the open transaction began.
    begun: Option<usize>,
    /// Temporary tables and views, in lower case.
    not_tables: HashSet<String>,
    /// Types that are no enums, in lower case.
    other_types: HashSet<String>,
    /// Bodies of routines that touch tables, by the name of the routine in lower
    /// case: they count when something calls them.
    routines: HashMap<String, (String, i64)>,
    /// The values of the enums this text creates, by name in lower case.
    enums: HashMap<String, Vec<String>>,
    /// Types that got another name: where in `out`, the old name in lower case,
    /// the new one.
    renamed_types: Vec<(usize, String, String)>,
    /// Where in `out` it says that an unknown type has this name (lower case).
    renamed_unread: HashMap<String, usize>,
    /// A word was seen that SQLite does not have.
    not_sqlite: bool,
}

impl Reader {
    fn new(trusted: bool) -> Self {
        Reader {
            trusted,
            out: Vec::new(),
            taken_back: HashSet::new(),
            begun: None,
            not_tables: HashSet::new(),
            other_types: HashSet::new(),
            routines: HashMap::new(),
            enums: HashMap::new(),
            renamed_types: Vec::new(),
            renamed_unread: HashMap::new(),
            not_sqlite: false,
        }
    }

    fn add(&mut self, op: SchemaOp, lines: (i64, i64), certain: bool) {
        self.out.push(Statement { op, lines, certain });
    }

    /// Whether a name is a view or temporary table of this text.
    fn is_no_table(&self, name: &str) -> bool {
        self.not_tables.contains(&name.to_lowercase()) || name.rsplit('.').next().is_some_and(|n| n.starts_with('#'))
    }

    fn finish(mut self) -> Vec<Statement> {
        if !self.renamed_types.is_empty() {
            self.name_types_anew();
        }
        if self.not_sqlite {
            for statement in &mut self.out {
                keys_are_not_null(&mut statement.op);
            }
        }
        let gone = self.taken_back;
        let mut at = 0;
        self.out.retain(|_| {
            at += 1;
            !gone.contains(&(at - 1))
        });
        self.out
    }

    /// A column keeps its type when the type gets another name, so the columns
    /// made before have the new one.
    fn name_types_anew(&mut self) {
        let mut names: HashMap<&str, Vec<(usize, &str)>> = HashMap::new();
        for (at, from, to) in &self.renamed_types {
            names.entry(from).or_default().push((*at, to));
        }
        let latest = |mut at: usize, data_type: &str| {
            let (mut name, array) = match data_type.strip_suffix("[]") {
                Some(name) => (name, "[]"),
                None => (data_type, ""),
            };
            // A type that changes its name more often than this in one text is
            // no type.
            for _ in 0..8 {
                let lower = name.to_lowercase();
                let next = names
                    .get(lower.as_str())
                    .and_then(|all| all.get(all.partition_point(|(when, _)| *when <= at)));
                let Some((when, to)) = next else { break };
                (at, name) = (*when, to);
            }
            format!("{name}{array}")
        };
        for (at, statement) in self.out.iter_mut().enumerate() {
            match &mut statement.op {
                SchemaOp::CreateTable(table) => {
                    for c in &mut table.columns {
                        c.data_type = latest(at, &c.data_type);
                    }
                }
                SchemaOp::AddColumn { column, .. } => column.data_type = latest(at, &column.data_type),
                SchemaOp::ChangeColumn {
                    data_type: Some(data_type),
                    ..
                } => *data_type = latest(at, data_type),
                _ => {}
            }
        }
    }
}

/// A primary key is never null, except in SQLite, where the reader leaves it open.
fn keys_are_not_null(op: &mut SchemaOp) {
    let close = |c: &mut ColumnDef| {
        if c.nullable.is_none() && c.certain {
            c.nullable = Some(false);
        }
    };
    match op {
        SchemaOp::CreateTable(table) => {
            let keys = table.keys.iter().filter(|k| k.kind == KeyKind::Primary);
            let primary: HashSet<String> = keys.flat_map(|k| &k.columns).map(|c| c.to_lowercase()).collect();
            for c in &mut table.columns {
                if primary.contains(&c.name.to_lowercase()) {
                    close(c);
                }
            }
        }
        SchemaOp::AddColumn { column, .. } => close(column),
        _ => {}
    }
}
