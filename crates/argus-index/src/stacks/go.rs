//! Go: net/http, gin, echo, fiber, chi, gorilla/mux; database/sql, sqlx, pgx,
//! GORM, bun, xorm, squirrel; net/http and resty as clients; kafka-go, sarama,
//! NATS and RabbitMQ.
//!
//! A file counts for a library when it imports it. What a name stands for is
//! followed inside the file: through the blocks of a function, the constants
//! and variables of the package, the fields of its structs and the results of
//! its functions. Nothing is known about other files of the package.
//!
//! * [`imports`]: the packages, by the name they have in the file
//! * [`types`]: the types the file declares and names
//! * [`walk`]: the way through the functions, and what each expression is
//! * [`texts`]: strings and what is put together from them
//! * [`routes`], [`data`], [`messages`]: what the calls say
//! * [`models`]: structs that stand for a table
//! * [`statements`]: the schema in strings

mod data;
mod imports;
mod messages;
mod models;
mod naming;
mod routes;
mod statements;
mod syntax;
mod texts;
mod types;
mod walk;

pub(crate) use imports::name_in_code;

use super::{schema_site, Found, Source};
use argus_core::kind;
use argus_core::schema::{SchemaOp, SchemaSource};
use std::collections::HashMap;
use syntax::{children, field};
use tree_sitter::Node;
use types::Types;
use walk::{Function, Reader};

/// One thing the file says about the schema, before it has its place in the order.
#[derive(Debug)]
struct Site {
    /// Where it starts in the file, in bytes.
    start: usize,
    lines: (i64, i64),
    owner: String,
    source: SchemaSource,
    certain: bool,
    op: SchemaOp,
}

/// What a file has that says something here: the path of a package, a struct
/// tag, or a statement about tables.
const SIGNS: &[&str] = &[
    "net/http",
    "gin-gonic/gin",
    "labstack/echo",
    "gofiber/fiber",
    "go-chi/chi",
    "gorilla/mux",
    "database/sql",
    "jmoiron/sqlx",
    "jackc/pg",
    "lib/pq",
    "go-sql-driver/mysql",
    "go-sqlite3",
    "modernc.org/sqlite",
    "georgysavva/scany",
    "gorm",
    "uptrace/bun",
    "bun.BaseModel",
    "xorm",
    "quirrel",
    "resty",
    "segmentio/kafka-go",
    "sarama",
    "nats-io/",
    "/amqp",
    "pressly/goose",
    "neo4j-go-driver",
    "kuzudb/go-kuzu",
    "go-ladybug",
    "CREATE TABLE",
    "create table",
    "ALTER TABLE",
    "alter table",
];

/// Calls that run SQL, in a file that gets its database from another one.
const RUNS: &[&str] = &[
    ".Exec(",
    ".ExecContext(",
    ".Query(",
    ".QueryContext(",
    ".QueryRow(",
    ".QueryRowContext(",
    ".Prepare(",
    ".PrepareContext(",
];

/// Whether the text can have anything for [`read`].
pub(crate) fn may_have(text: &str) -> bool {
    let has = |signs: &[&str]| signs.iter().any(|s| text.contains(s));
    has(SIGNS) || has(RUNS)
}

pub(crate) fn read(src: &Source) -> Found {
    let mut found = Found::default();
    let is_test = src.symbols.first().is_none_or(|module| module.is_test);
    // The routes and tables of a test are none of the project.
    if is_test || src.path.ends_with("_test.go") {
        return found;
    }
    let Some(mut reader) = read_file(src) else { return found };
    reader.route_facts();
    reader.open_statements();
    let mut sites = reader.models();
    sites.extend(reader.statements());
    sites.sort_by_key(|s| s.start);
    found.facts = std::mem::take(&mut reader.facts);
    for site in sites {
        let seq = found.schema.len() as i64;
        found.schema.push(schema_site(
            src.path,
            &site.owner,
            site.lines,
            seq,
            site.source,
            site.certain,
            site.op,
        ));
    }
    found
}

/// Goes through a file: its types first, then what its functions do.
fn read_file<'a>(src: &Source<'a>) -> Option<Reader<'a>> {
    let module = src.symbols.first()?;
    let top = children(src.root);
    let of_kind = |kind: &str| top.iter().copied().filter(|n| n.kind() == kind).collect::<Vec<_>>();
    let mut types = Types {
        text: src.text,
        ..Types::default()
    };
    for declaration in of_kind("import_declaration") {
        types.imports.add(declaration, src.text);
    }
    types.declare(&of_kind("type_declaration"));

    let mut reader = Reader::new(src.path, types, module);
    // A method is named after its type: `shop.file.Store.Get`.
    let mut functions = HashMap::new();
    let mut methods = HashMap::new();
    for symbol in src.symbols {
        match symbol.kind.as_str() {
            kind::FUNCTION => {
                functions.entry(symbol.name.as_str()).or_insert(symbol);
            }
            kind::METHOD => {
                let mut parts = symbol.qualified_name.rsplit('.').skip(1);
                if let Some(of) = parts.next() {
                    methods.entry((of, symbol.name.as_str())).or_insert(symbol);
                }
            }
            kind::CLASS => {
                reader.classes.entry(symbol.name.as_str()).or_insert(symbol);
            }
            _ => {}
        }
    }
    let name_of = |node: Node<'a>| field(node, "name").map_or("", |n| src.text(n));
    for node in of_kind("function_declaration") {
        let name = name_of(node);
        if let Some(symbol) = functions.get(name) {
            reader.functions.entry(name).or_insert(Function { node, symbol });
        }
    }
    for node in of_kind("method_declaration") {
        let key = (reader.receiver_type(node).unwrap_or(""), name_of(node));
        if let Some(symbol) = methods.get(&key) {
            reader.methods.entry(key).or_insert(Function { node, symbol });
        }
    }
    reader.read(src.root);
    Some(reader)
}
