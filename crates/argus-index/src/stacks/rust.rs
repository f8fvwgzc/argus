//! Rust: the routes of axum, actix-web, rocket, warp and poem, the tables of
//! diesel and sea-orm, SQL text (sqlx, rusqlite, tokio-postgres and others),
//! Cypher (neo4rs, kuzu, lbug), HTTP calls (reqwest, ureq, hyper) and queues
//! (rdkafka, lapin, async-nats).
//!
//! A route belongs to the function that registers it and names its handler in
//! `FactSite::target`, also when the handler is in the same file: only so does a
//! prefix given somewhere else (`.nest("/api", orders::router())`) reach it. A
//! target is written as the `use` declarations of the file spell it out.

mod calls;
mod diesel;
mod graph;
mod macros;
mod names;
mod routes;
mod sea_orm;
mod sql;
mod text;
mod tree;

use super::{schema_site, Found, Source};
use crate::facts::{fact_about, fact_site};
use argus_core::schema::{SchemaOp, SchemaSource};
use argus_core::{kind, FactSite};
use names::Names;
// The same in Python.
pub(crate) use sql::is_called_to_run;
use text::Strings;
use tree::{At, Chain, Tree};

/// Words one of which is in every file that has something for [`read`].
const WORDS: &[&str] = &[
    "axum",
    "actix_web",
    "awc",
    "rocket",
    "poem",
    "warp",
    "utoipa",
    "sqlx",
    "rusqlite",
    "postgres",
    "duckdb",
    "libsql",
    "mysql",
    "diesel",
    "sea_orm",
    "sea_query",
    "table!",
    "neo4rs",
    "kuzu",
    "lbug",
    "reqwest",
    "ureq",
    "hyper",
    "http::",
    "rdkafka",
    "lapin",
    "nats",
    // SQL in a file that names none of the crates.
    "SELECT ",
    "SELECT\n",
    "select ",
    "select\n",
    "INSERT OR ",
    "insert or ",
    "INSERT INTO ",
    "insert into ",
    "UPDATE ",
    "update ",
    "DELETE FROM ",
    "delete from ",
    "CREATE TABLE ",
    "create table ",
];

/// Whether the text can have anything for [`read`].
pub(crate) fn may_have(text: &str) -> bool {
    WORDS.iter().any(|word| text.contains(word))
}

pub(crate) fn read(src: &Source) -> Found {
    read_with(src, crate::ddl::statements)
}

fn read_with(src: &Source, statements: sql::Ddl) -> Found {
    let written = Tree::of(src);
    let opened = macros::open(src, &written);
    let again = opened.as_ref().map(|(text, parsed)| Source {
        text,
        root: parsed.root_node(),
        ..*src
    });
    let src = again.as_ref().unwrap_or(src);
    let tree = if opened.is_some() { Tree::of(src) } else { written };
    let names = Names::of(&tree);
    let mut file = File {
        src,
        strings: Strings::new(&tree, &names),
        chains: names.tops.iter().map(|top| tree.chain(*top)).collect(),
        roots: sql::roots(&tree),
        owners: owners(src),
        tree: &tree,
        names: &names,
    };
    sql::note_messages(&mut file);
    let mut out = Out::default();
    routes::read(&file, &mut out);
    sql::read(&file, statements, &mut out);
    graph::read(&file, &mut out);
    diesel::read(&file, &mut out);
    sea_orm::read(&file, &mut out);
    calls::read(&file, &mut out);
    out.found(&file)
}

/// One file with everything the readers below share.
struct File<'a> {
    src: &'a Source<'a>,
    tree: &'a Tree<'a>,
    names: &'a Names,
    strings: Strings<'a, 'a>,
    /// Every chain of calls, longest first only: no chain is a part of another.
    chains: Vec<Chain<'a>>,
    roots: Vec<(At, sql::Place)>,
    /// For each line the innermost symbol, as a place in `Source::symbols`.
    owners: Vec<usize>,
}

impl File<'_> {
    fn owner(&self, line: i64) -> &str {
        usize::try_from(line)
            .ok()
            .and_then(|l| self.owners.get(l))
            .and_then(|s| self.src.symbols.get(*s))
            .map_or("", |s| s.id.as_str())
    }

    /// A path as the `use` declarations spell it out.
    fn path(&self, at: At) -> String {
        self.names.expand(self.tree, self.tree.text(at), at)
    }
}

/// What `Source::symbol_at` says for every line, found in one pass.
fn owners(src: &Source) -> Vec<usize> {
    let last = src.symbols.iter().map(|s| s.end_line).max().unwrap_or(0).max(0) as usize;
    let mut order: Vec<usize> = (0..src.symbols.len()).collect();
    order.sort_by_key(|i| {
        let s = &src.symbols[*i];
        let size = s.end_line - s.start_line;
        (
            s.start_line,
            std::cmp::Reverse(size),
            s.kind != kind::MODULE,
            std::cmp::Reverse(*i),
        )
    });
    let mut out = vec![usize::MAX; last + 1];
    let mut open: Vec<usize> = Vec::new();
    let mut next = 0;
    for (line, owner) in out.iter_mut().enumerate() {
        let line = line as i64;
        while next < order.len() && src.symbols[order[next]].start_line <= line {
            open.push(order[next]);
            next += 1;
        }
        while open.last().is_some_and(|s| src.symbols[*s].end_line < line) {
            open.pop();
        }
        if let Some(s) = open.last() {
            *owner = *s;
        }
    }
    out
}

/// One statement about the schema, with its place in the tree: the readers find
/// them in turn, and they are given in the order of the text.
struct Site {
    at: At,
    lines: (i64, i64),
    source: SchemaSource,
    certain: bool,
    op: SchemaOp,
}

#[derive(Default)]
struct Out {
    facts: Vec<FactSite>,
    sites: Vec<Site>,
}

impl Out {
    fn fact(&mut self, file: &File, lines: (i64, i64), kind: &str, key: &str, detail: &str, literal: bool) {
        self.fact_for(file, lines, kind, key, detail, literal, "");
    }

    #[allow(clippy::too_many_arguments, reason = "the fields of a fact")]
    fn fact_for(
        &mut self,
        file: &File,
        lines: (i64, i64),
        kind: &str,
        key: &str,
        detail: &str,
        literal: bool,
        target: &str,
    ) {
        self.fact_on(file, lines.0, lines, kind, key, detail, literal, target);
    }

    /// A fact of the symbol on line `owner`, written on `lines`: an attribute
    /// stands above the function it is about.
    #[allow(clippy::too_many_arguments, reason = "the fields of a fact")]
    fn fact_on(
        &mut self,
        file: &File,
        owner: i64,
        lines: (i64, i64),
        kind: &str,
        key: &str,
        detail: &str,
        literal: bool,
        target: &str,
    ) {
        let fact = fact_site(file.src.path, file.owner(owner), kind, key, detail, lines, literal);
        self.facts.push(fact_about(target, fact));
    }

    fn found(mut self, file: &File) -> Found {
        self.sites.sort_by_key(|s| s.at);
        let mut found = Found {
            facts: self.facts,
            ..Found::default()
        };
        for site in self.sites {
            let seq = found.schema.len() as i64;
            let owner = file.owner(site.lines.0);
            // What a test makes for itself is no table of the program.
            if file.src.symbols.iter().any(|s| s.is_test && s.id == owner) {
                continue;
            }
            found.schema.push(schema_site(
                file.src.path,
                owner,
                site.lines,
                seq,
                site.source,
                site.certain,
                site.op,
            ));
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ddl::Statement;

    /// Stands in for the reader of SQL: a statement starts on a line of its own
    /// and ends with a `;` or with the text.
    fn statements(sql: &str, first: i64) -> Vec<Statement> {
        let mut found = Vec::new();
        let mut line = first;
        for part in sql.split_inclusive(';') {
            let blank = part.len() - part.trim_start().len();
            let start = line + part[..blank].matches('\n').count() as i64;
            line += part.matches('\n').count() as i64;
            let words: Vec<&str> = part
                .split(|c: char| c.is_whitespace() || c == ';')
                .filter(|w| !w.is_empty())
                .collect();
            let op = match words.as_slice() {
                ["CREATE", "TABLE", name, ..] => SchemaOp::CreateTable(argus_core::schema::TableDef {
                    name: name.to_string(),
                    ..Default::default()
                }),
                ["ALTER", "TABLE", table, "DROP", "COLUMN", column] => SchemaOp::DropColumn {
                    table: table.to_string(),
                    column: column.to_string(),
                },
                ["DROP", "TABLE", table] => SchemaOp::DropTable {
                    table: table.to_string(),
                },
                _ => continue,
            };
            found.push(Statement {
                op,
                lines: (start, line),
                certain: true,
            });
        }
        found
    }

    /// `source certain? first-last what @symbol` for each statement.
    fn schema(text: &str) -> Vec<String> {
        let parsed = crate::parse_file("src/store.rs", "shop", text.as_bytes(), "h")
            .unwrap()
            .unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_rust::LANGUAGE.into()).unwrap();
        let tree = parser.parse(text, None).unwrap();
        let src = Source {
            path: "src/store.rs",
            lang: "rust",
            text,
            root: tree.root_node(),
            symbols: &parsed.symbols,
        };
        let found = read_with(&src, statements).schema;
        found
            .iter()
            .map(|site| {
                let what = match &site.op {
                    SchemaOp::CreateTable(table) => format!("create {}", table.name),
                    SchemaOp::DropColumn { table, column } => format!("drop {table}.{column}"),
                    SchemaOp::DropTable { table } => format!("drop {table}"),
                    other => format!("{other:?}"),
                };
                let owner = parsed
                    .symbols
                    .iter()
                    .find(|s| s.id == site.symbol_id)
                    .expect("a symbol");
                let guess = if site.certain { "" } else { "?" };
                format!(
                    "{guess}{:?} {}-{} {what} @{}",
                    site.source, site.line, site.end_line, owner.name
                )
            })
            .collect()
    }

    #[test]
    fn a_constant_that_only_creates_is_the_schema_as_it_is() {
        let text = r#"
use rusqlite::Connection;
const SCHEMA: &str = "
CREATE TABLE orders (
    id INTEGER
);
CREATE TABLE items (id INTEGER);
";
fn open(c: &Connection) { c.execute_batch(SCHEMA); }
"#;
        assert_eq!(
            schema(text),
            ["Snapshot 4-6 create orders @store", "Snapshot 7-7 create items @store"]
        );
        // Nobody here is seen to run it.
        let text = text.replace("use rusqlite::Connection;", "");
        assert_eq!(
            schema(&text),
            [
                "?Snapshot 4-6 create orders @store",
                "?Snapshot 7-7 create items @store"
            ]
        );
    }

    #[test]
    fn steps_that_lead_to_the_schema() {
        let text = r#"
use rusqlite_migration::{Migrations, M};
const FIRST: &str = "CREATE TABLE orders (id INTEGER)";
fn steps() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(FIRST),
        M::up("CREATE TABLE items (id INTEGER)").down("DROP TABLE items"),
        M::up("ALTER TABLE orders DROP COLUMN old"),
    ])
}
fn down(c: &Connection) { c.execute("DROP TABLE orders", []); }
"#;
        assert_eq!(
            schema(text),
            [
                "Migration 3-3 create orders @store",
                "Migration 7-7 create items @steps",
                "Migration 8-8 drop orders.old @steps",
            ]
        );
    }

    #[test]
    fn what_is_not_known_is_marked() {
        let text = r#"
use sqlx::PgPool;
const TABLE: &str = "orders";
async fn up(pool: &PgPool, name: &str) {
    sqlx::query(&format!("CREATE TABLE {TABLE} (id INTEGER)")).execute(pool).await;
    sqlx::query(&format!("CREATE TABLE {name} (id INTEGER)")).execute(pool).await;
    if old {
        sqlx::query("ALTER TABLE orders DROP COLUMN old").execute(pool).await;
    }
    println!("CREATE TABLE printed (id INTEGER)");
    assert_eq!(text, "DROP TABLE compared");
    // CREATE TABLE commented (id INTEGER)
}
"#;
        assert_eq!(
            schema(text),
            [
                "Migration 5-5 create orders @up",
                "?Migration 6-6 create ${name} @up",
                "?Migration 8-8 drop orders.old @up",
            ]
        );
    }
}
