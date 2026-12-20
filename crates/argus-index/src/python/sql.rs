//! SQL in the strings of a Python file: which tables it names, also where the
//! name is put in (`f"UPDATE {table('books')} SET ..."`), and how sure it is
//! that the statement runs.

use super::given::{Given, Reader};
use super::strings::{filled_text_of, filled_with, text_of, Text};
use super::{lines, text, Ctx, Scope};
use crate::facts::{self, Piece};
use crate::run::{is_only_data, By};
use argus_core::{described, fact};
use tree_sitter::Node;

/// Packages that send SQL to a database. In a file that imports one of them a
/// method called `execute` is that of a connection.
const LIBRARIES: &[&str] = &[
    "MySQLdb",
    "aiomysql",
    "aioodbc",
    "aiosqlite",
    "alembic",
    "apsw",
    "asyncmy",
    "asyncpg",
    "clickhouse_connect",
    "clickhouse_driver",
    "cx_Oracle",
    "databases",
    "django.db",
    "duckdb",
    "flask_sqlalchemy",
    "google.cloud.bigquery",
    "libsql",
    "libsql_client",
    "libsql_experimental",
    "mysql",
    "oracledb",
    "peewee",
    "pg8000",
    "psycopg",
    "psycopg2",
    "psycopg_pool",
    "pymssql",
    "pymysql",
    "pyodbc",
    "pyspark",
    "redshift_connector",
    "snowflake",
    "sqlalchemy",
    "sqlite3",
    "sqlmodel",
    "tortoise",
    "trino",
];

/// Whether an import brings in a package that sends SQL to a database.
pub(super) fn is_of_database(import: Node, src: &[u8]) -> bool {
    let of = import.child_by_field_name("module_name").map_or("", |m| text(m, src));
    let is_library = |name: &str| {
        let mut libraries = LIBRARIES.iter().filter_map(|l| name.strip_prefix(l));
        libraries.any(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    let mut c = import.walk();
    let mut names = import.children_by_field_name("name", &mut c).map(|name| {
        let name = name.child_by_field_name("name").unwrap_or(name);
        match of {
            "" => text(name, src).to_string(),
            of => format!("{of}.{}", text(name, src)),
        }
    });
    names.any(|name| is_library(&name)) || is_library(of)
}

/// A string that stands alone as a statement is documentation, not a query.
pub(super) fn skip_docstring(statement: Node, ctx: &mut Ctx) {
    if statement.named_child_count() != 1 {
        return;
    }
    let Some(expression) = statement
        .named_child(0)
        .filter(|e| matches!(e.kind(), "string" | "concatenated_string"))
    else {
        return;
    };
    if let Some(t) = text_of(expression, ctx.src) {
        ctx.sql_seen.extend(t.nodes);
    }
}

/// Facts from SQL in a string, an f-string, a concatenation or a text that is
/// formatted, and from a constant that is formatted here.
pub(super) fn text_facts(node: Node, ctx: &mut Ctx, scope: &Scope) {
    if ctx.sql_seen.contains(&node.id()) {
        return;
    }
    if let Some(text) = filled_text_of(node, ctx.src) {
        ctx.sql_seen.extend(text.nodes.iter().copied());
        let by = text.nodes.iter().filter_map(|n| ctx.running.get(n)).min().copied();
        // A message about a statement uses no table.
        if by.is_some() || !is_only_data(node, ctx.src) {
            add_tables(&text, node, by, ctx, scope);
        }
    } else if let Some(constant) = formatted_name(node, ctx.src) {
        // `BOOKS_SQL.format(table("books"))`. Reached through a name, so nothing
        // of it is taken as written here.
        let name = text(constant, ctx.src);
        let held = ctx.reader(node).held(name, constant.start_byte());
        let filled = held.and_then(|held| filled_with(held, node, ctx.src));
        if let Some(text) = filled.filter(|filled| may_be_sql(&filled.pieces)) {
            add_tables(&text, node, None, ctx, scope);
        }
    }
}

/// Facts from SQL that a constant of the module holds and that `argument` hands
/// on. Reached through a variable, so nothing of it is taken as written here.
pub(super) fn constant_facts(argument: Node, name: &str, ctx: &mut Ctx, scope: &Scope) {
    if !ctx.module.string(name).is_some_and(|p| may_be_sql(p)) {
        return;
    }
    let held = ctx.reader(argument).held(name, 0);
    if let Some(text) = held.and_then(|held| filled_text_of(held, ctx.src)) {
        add_tables(&text, argument, None, ctx, scope);
    }
}

fn may_be_sql(pieces: &[Piece]) -> bool {
    pieces
        .iter()
        .any(|p| matches!(p, Piece::Text(text) if facts::may_be_sql(text)))
}

/// The name in `NAME.format(...)` and `NAME % ...`.
fn formatted_name<'t>(node: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let name = match node.kind() {
        "call" => node.child_by_field_name("function")?.child_by_field_name("object"),
        _ => {
            let sign = node.child_by_field_name("operator")?;
            node.child_by_field_name("left").filter(|_| text(sign, src) == "%")
        }
    };
    name.filter(|n| n.kind() == "identifier")
}

/// Whether a call is that of `format` on something.
pub(super) fn is_format(call: Node, src: &[u8]) -> bool {
    let method = call
        .child_by_field_name("function")
        .and_then(|f| f.child_by_field_name("attribute"));
    method.is_some_and(|m| text(m, src) == "format")
}

/// A fact for each table of a statement that is written at `node`. `by` says
/// who runs it, as far as that is seen.
fn add_tables(text: &Text, node: Node, by: Option<By>, ctx: &mut Ctx, scope: &Scope) {
    let at = lines(node);
    let is_of_library = match by {
        Some(By::Library) => true,
        Some(By::Word) => ctx.imports_database,
        _ => false,
    };
    // `index.query("select a book")`: English and SQL are told apart by what the
    // files describe, where nobody is seen to run it.
    let is_plain = by.is_some() && !is_of_library && !facts::is_shouted(&text.pieces);
    for found in facts::sql_refs(&text.pieces) {
        let kind = if found.write { fact::DB_WRITE } else { fact::DB_READ };
        let Some(hole) = found.hole else {
            let detail = match is_of_library && !ctx.imports_database {
                true => described::SURE,
                false if is_plain => described::COUNTS,
                false => "",
            };
            let literal = is_of_library && found.known;
            ctx.fact(scope.owner_id, kind, &found.table, detail, at, literal);
            continue;
        };
        let Some(Piece::Hole(written)) = text.pieces.get(hole) else {
            continue;
        };
        let constant = ctx.const_text(written, scope.locals);
        if let Some(table) = constant.and_then(|word| facts::table_name(&word)) {
            ctx.fact(scope.owner_id, kind, &table, "", at, false);
            continue;
        }
        let Some(expression) = text.holes.get(&hole) else {
            continue;
        };
        let (words, is_held) = ctx.reader(node).words(*expression);
        // A constant at that place of a statement that runs, in a file that works
        // with a database, is the name of a table also when no file describes one.
        let is_table = is_held && ctx.imports_database && by.is_some();
        let detail = if is_table { "" } else { described::COUNTS };
        for table in words.iter().filter_map(|word| facts::table_name(word)) {
            ctx.fact(scope.owner_id, kind, &table, detail, at, false);
        }
    }
}

impl Ctx<'_> {
    /// Reads what the names of the file are given, with any node of its tree.
    pub(super) fn reader<'t>(&mut self, node: Node<'t>) -> Reader<'t, '_> {
        let mut root = node;
        while let Some(around) = root.parent() {
            root = around;
        }
        Reader {
            root,
            src: self.src,
            given: self.given.get_or_insert_with(|| Given::of(root, self.src)),
        }
    }
}
