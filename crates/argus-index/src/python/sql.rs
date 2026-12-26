//! SQL in the strings of a Python file: which tables it names, also where the
//! name is put in (`f"UPDATE {table('books')} SET ..."`), and how sure it is
//! that the statement runs.
//!
//! A string of Cypher is no SQL: it names the labels and relationship types of
//! a graph database ([`crate::cypher`]), and only where a call runs it.

use super::given::{Given, Reader};
use super::strings::{filled_text_of, filled_with, text_of, Text};
use super::{lines, text, Ctx, Scope};
use crate::cypher::cypher_uses;
use crate::facts::{self, Piece};
use crate::run::{is_only_data, who_runs_cypher, By};
use crate::sites::as_cypher;
use crate::stacks::is_called_to_run;
use argus_core::{described, fact};
use std::cell::OnceCell;
use std::collections::HashMap;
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

/// Packages that send Cypher to a graph database (Neo4j, Memgraph, Kuzu,
/// LadybugDB, FalkorDB). In a file that imports one of them a method called
/// `run` is that of a session, a transaction or a graph.
pub(super) const GRAPH_LIBRARIES: &[&str] = &[
    "falkordb",
    "gqlalchemy",
    "kuzu",
    "ladybug",
    "langchain_community.graphs",
    "langchain_neo4j",
    "mgclient",
    "neo4j",
    "neo4j_graphrag",
    "neomodel",
    "py2neo",
    "real_ladybug",
];

/// The methods that run the Cypher they are given first: `session.run`,
/// `driver.execute_query`, `db.cypher_query` of neomodel, `execute_and_fetch`
/// of gqlalchemy, `graph.query` and `ro_query` of FalkorDB and LangChain.
const RUNS_CYPHER: &[&str] = &[
    "cypher_query",
    "execute",
    "execute_and_fetch",
    "execute_query",
    "query",
    "ro_query",
    "run",
];

/// Whether an import brings in a package that sends SQL to a database.
pub(super) fn is_of_database(import: Node, src: &[u8]) -> bool {
    imports_one_of(import, src, LIBRARIES)
}

/// Whether an import brings in one of `libraries`, or something of one:
/// [`GRAPH_LIBRARIES`] for the packages of graph databases.
pub(super) fn imports_one_of(import: Node, src: &[u8], libraries: &[&str]) -> bool {
    let of = import.child_by_field_name("module_name").map_or("", |m| text(m, src));
    let is_library = |name: &str| {
        let mut libraries = libraries.iter().filter_map(|l| name.strip_prefix(l));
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
/// formatted, and from a constant that is formatted here. The text of a constant is its
/// own: who reads `FIND_ORDER` uses the table in it.
pub(super) fn text_facts(node: Node, ctx: &mut Ctx, scope: &Scope) {
    if ctx.sql_seen.contains(&node.id()) {
        return;
    }
    let scope = &Scope {
        owner_id: scope.user_id,
        ..*scope
    };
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
        if let (Some(held), Some(cypher)) = (held, filled.as_ref().and_then(|f| as_cypher(&f.pieces))) {
            held_cypher_facts(&cypher, held, node, ctx, scope);
        } else if let Some(text) = filled.filter(|filled| may_be_sql(&filled.pieces)) {
            add_tables(&text, node, None, ctx, scope);
        }
    }
}

/// Facts from SQL that a constant of the module holds and that `argument` hands
/// on. Reached through a variable, so nothing of it is taken as written here.
pub(super) fn constant_facts(argument: Node, name: &str, ctx: &mut Ctx, scope: &Scope) {
    let Some(pieces) = ctx.module.string(name) else {
        return;
    };
    let cypher = as_cypher(pieces);
    if !may_be_sql(pieces) && cypher.is_none() {
        return;
    }
    let Some(held) = ctx.reader(argument).held(name, 0) else {
        return;
    };
    if let Some(cypher) = cypher {
        held_cypher_facts(&cypher, held, argument, ctx, scope);
    } else if let Some(text) = filled_text_of(held, ctx.src) {
        add_tables(&text, argument, None, ctx, scope);
    }
}

// ---------------------------------------------------------------------------
// Cypher
// ---------------------------------------------------------------------------

/// Who runs a text of Cypher, made of the strings `nodes`, where `by` runs it as
/// SQL: the same, except that of the methods named with a word that many things
/// have only `run` runs Cypher (`session.run`, `tx.run`), and `cache.get(...)` or
/// `st.text(...)` does not. Which texts run as Cypher is found out once, for the
/// first text that needs it, in `found`.
pub(super) fn cypher_runner(
    found: &OnceCell<HashMap<usize, By>>,
    root: Node,
    src: &[u8],
    nodes: &[usize],
    by: Option<By>,
) -> Option<By> {
    if by != Some(By::Word) {
        return by;
    }
    let running = found.get_or_init(|| who_runs_cypher(root, src, &is_called_to_run));
    nodes.iter().filter_map(|n| running.get(n)).min().copied()
}

/// [`cypher_runner`] in the walk of the file, with any node of its tree.
fn cypher_by(nodes: &[usize], by: Option<By>, node: Node, ctx: &Ctx) -> Option<By> {
    let mut root = node;
    while let Some(around) = root.parent() {
        root = around;
    }
    cypher_runner(&ctx.cypher_running, root, ctx.src, nodes, by)
}

/// How sure the uses of Cypher that `by` runs are, as the detail and the
/// `literal` of their facts. `None` when nothing is seen to run it: then it gives
/// nothing.
fn cypher_sureness(by: Option<By>, ctx: &Ctx) -> Option<(&'static str, bool)> {
    match by? {
        // `session.run(...)` in a file of a driver, `driver.execute_query(...)`.
        By::Library => Some((described::SURE, true)),
        By::Word if ctx.imports_graph => Some((described::SURE, true)),
        // `self.graph.run(...)` where another file has the driver.
        By::Word => Some((described::SURE, false)),
        // A function of the project that is called like one that runs it.
        By::Project => Some((described::COUNTS, false)),
    }
}

/// A fact for each label and relationship type that the Cypher at `at` reads or
/// writes, on `owner`.
fn graph_facts(cypher: &str, owner: &str, at: (i64, i64), sureness: (&str, bool), ctx: &mut Ctx) {
    let (detail, literal) = sureness;
    for (name, write) in cypher_uses(cypher) {
        let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
        ctx.fact(owner, kind, &name, detail, at, literal);
    }
}

/// Facts from Cypher that a constant holds (`held`) and that `given` hands to a
/// call: `session.run(FIND_USER)`, `session.run(QUERY.format(...))`. They count
/// when the call is one that runs Cypher and the text of the constant runs.
/// Reached through a name, so nothing of it is taken as written here.
fn held_cypher_facts(cypher: &str, held: Node, given: Node, ctx: &mut Ctx, scope: &Scope) {
    if !is_given_to_run(given, ctx.src) {
        return;
    }
    let Some(held) = filled_text_of(held, ctx.src) else {
        return;
    };
    let by = held.nodes.iter().filter_map(|n| ctx.running.get(n)).min().copied();
    let by = cypher_by(&held.nodes, by, given, ctx);
    if let Some((detail, _)) = cypher_sureness(by, ctx) {
        graph_facts(cypher, scope.owner_id, lines(given), (detail, false), ctx);
    }
}

/// Whether `argument` is given to a method that runs the Cypher it gets.
fn is_given_to_run(argument: Node, src: &[u8]) -> bool {
    let mut call = argument.parent();
    while let Some(around) = call.filter(|c| matches!(c.kind(), "argument_list" | "keyword_argument")) {
        call = around.parent();
    }
    let method = call
        .filter(|c| c.kind() == "call")
        .and_then(|c| c.child_by_field_name("function"))
        .and_then(|f| f.child_by_field_name("attribute"));
    method.is_some_and(|m| RUNS_CYPHER.contains(&text(m, src)))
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
    if let Some(cypher) = as_cypher(&text.pieces) {
        let by = cypher_by(&text.nodes, by, node, ctx);
        if let Some(sureness) = cypher_sureness(by, ctx) {
            graph_facts(&cypher, scope.owner_id, at, sureness, ctx);
        }
        return;
    }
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
