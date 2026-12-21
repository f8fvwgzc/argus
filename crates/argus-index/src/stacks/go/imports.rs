//! The packages a file imports, and which of them this reader knows.

use super::syntax::children;
use std::collections::HashMap;
use tree_sitter::Node;

/// A package the reader knows, by what it is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Library {
    Http,
    Gin,
    Echo,
    Fiber,
    Chi,
    Mux,
    Sql,
    Sqlx,
    Pgx,
    /// A package that only comes with a database: a driver, a scanner of rows.
    Database,
    Gorm,
    Bun,
    Xorm,
    Squirrel,
    Resty,
    Kafka,
    Sarama,
    Nats,
    Amqp,
    /// Runs migrations written in Go.
    Migrations,
    /// The driver of Neo4j, which takes Cypher (also of Memgraph).
    Neo4j,
    /// Kuzu, a graph database in the program, which takes Cypher too; also
    /// LadybugDB, which grew out of it.
    Kuzu,
    Fmt,
    Strings,
    /// Any other package of the standard library.
    Standard,
    /// A package of the project, or one the reader does not know.
    Other,
}

/// Packages by the start of their path. The name is the one the package has in
/// code when the last part of its path is another one.
const KNOWN: &[(&str, &str, Library)] = &[
    ("net/http", "", Library::Http),
    ("github.com/gin-gonic/gin", "", Library::Gin),
    ("github.com/labstack/echo", "", Library::Echo),
    ("github.com/gofiber/fiber", "", Library::Fiber),
    ("github.com/go-chi/chi", "", Library::Chi),
    ("github.com/gorilla/mux", "", Library::Mux),
    ("database/sql", "", Library::Sql),
    ("github.com/jmoiron/sqlx", "", Library::Sqlx),
    ("github.com/jackc/pgx", "", Library::Pgx),
    ("github.com/jackc/pgconn", "", Library::Database),
    ("github.com/lib/pq", "", Library::Database),
    ("github.com/go-sql-driver/mysql", "", Library::Database),
    ("github.com/mattn/go-sqlite3", "sqlite3", Library::Database),
    ("modernc.org/sqlite", "", Library::Database),
    ("github.com/georgysavva/scany", "", Library::Database),
    ("gorm.io/gorm", "", Library::Gorm),
    ("github.com/jinzhu/gorm", "", Library::Gorm),
    ("github.com/uptrace/bun", "", Library::Bun),
    ("xorm.io/xorm", "", Library::Xorm),
    ("github.com/go-xorm/xorm", "", Library::Xorm),
    ("github.com/masterminds/squirrel", "", Library::Squirrel),
    ("gopkg.in/masterminds/squirrel", "", Library::Squirrel),
    ("github.com/go-resty/resty", "", Library::Resty),
    ("resty.dev", "resty", Library::Resty),
    ("github.com/segmentio/kafka-go", "kafka", Library::Kafka),
    ("github.com/ibm/sarama", "", Library::Sarama),
    ("github.com/shopify/sarama", "", Library::Sarama),
    ("github.com/nats-io/nats.go", "nats", Library::Nats),
    ("github.com/streadway/amqp", "", Library::Amqp),
    ("github.com/rabbitmq/amqp091-go", "amqp091", Library::Amqp),
    ("github.com/pressly/goose", "", Library::Migrations),
    ("github.com/go-gormigrate/gormigrate", "", Library::Migrations),
    ("github.com/neo4j/neo4j-go-driver/v6/neo4j", "", Library::Neo4j),
    ("github.com/neo4j/neo4j-go-driver/v5/neo4j", "", Library::Neo4j),
    ("github.com/neo4j/neo4j-go-driver/v4/neo4j", "", Library::Neo4j),
    ("github.com/neo4j/neo4j-go-driver/neo4j", "", Library::Neo4j),
    ("github.com/kuzudb/go-kuzu", "kuzu", Library::Kuzu),
    ("github.com/ladybugdb/go-ladybug", "lbug", Library::Kuzu),
    ("fmt", "", Library::Fmt),
    ("strings", "", Library::Strings),
];

/// Packages below a known one that are something else: middleware, plugins.
/// Their types and functions are not those of the framework.
const OWN_PACKAGES: &[&str] = &["pgxpool", "jetstream"];

#[derive(Debug, Clone, Copy)]
pub(super) struct Import<'a> {
    pub library: Library,
    pub path: &'a str,
}

/// The imports of a file by the name they have in it.
#[derive(Debug, Default)]
pub(super) struct Imports<'a> {
    named: HashMap<&'a str, Import<'a>>,
    libraries: Vec<Library>,
}

impl<'a> Imports<'a> {
    /// Adds one `import` declaration.
    pub fn add(&mut self, declaration: Node<'a>, text: &'a str) {
        let mut specs = Vec::new();
        for child in children(declaration) {
            match child.kind() {
                "import_spec" => specs.push(child),
                "import_spec_list" => specs.extend(children(child)),
                _ => {}
            }
        }
        for spec in specs.iter().filter(|s| s.kind() == "import_spec") {
            let Some(path) = spec.child_by_field_name("path") else {
                continue;
            };
            let path = text[path.byte_range()].trim_matches(['"', '`']);
            let (library, name) = known(path);
            self.libraries.push(library);
            let alias = spec.child_by_field_name("name").map(|n| &text[n.byte_range()]);
            // `_` only runs the package; `.` gives its names no package to see.
            let name = alias.unwrap_or(name);
            if !matches!(name, "_" | ".") {
                self.named.insert(name, Import { library, path });
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<Import<'a>> {
        self.named.get(name).copied()
    }

    pub fn has(&self, library: Library) -> bool {
        self.libraries.contains(&library)
    }

    /// Whether the file works with a database that takes SQL text.
    pub fn has_sql(&self) -> bool {
        use Library::*;
        [Sql, Sqlx, Pgx, Database, Gorm, Bun, Xorm, Migrations]
            .iter()
            .any(|l| self.has(*l))
    }
}

/// What a path is and the name its package has in code.
fn known(path: &str) -> (Library, &str) {
    let name = package_name(path);
    let lower = path.to_ascii_lowercase();
    for (start, given, library) in KNOWN {
        let Some(rest) = lower.strip_prefix(start) else {
            continue;
        };
        let below = rest.trim_start_matches(['.', '/']);
        let version_only = below.is_empty() || is_version(below);
        if !rest.is_empty() && !rest.starts_with(['/', '.']) {
            continue;
        }
        if version_only {
            return (*library, if given.is_empty() { name } else { given });
        }
        if OWN_PACKAGES.contains(&name) {
            return (*library, name);
        }
        // `gorm.io/gorm/clause` still says that the file works with GORM's database.
        let database = matches!(library, Library::Gorm | Library::Pgx | Library::Sqlx | Library::Bun);
        return (if database { Library::Database } else { below_known(path) }, name);
    }
    if lower.starts_with("gorm.io/driver/") || lower.starts_with("github.com/golang-migrate/") {
        return (Library::Database, name);
    }
    (below_known(path), name)
}

fn below_known(path: &str) -> Library {
    if argus_core::go::is_standard(path) {
        Library::Standard
    } else {
        Library::Other
    }
}

/// The name a package has in code, as far as its path tells.
pub(crate) fn name_in_code(path: &str) -> &str {
    known(path).1
}

/// `v5`, `v1.2`.
fn is_version(part: &str) -> bool {
    part.strip_prefix('v').is_some_and(|n| {
        n.starts_with(|c: char| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_digit() || c == '.')
    })
}

/// The last part of a path that is no version, without `.v2` behind it.
fn package_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    let last = if is_version(last) {
        parts.next().unwrap_or(last)
    } else {
        last
    };
    match last.rsplit_once('.') {
        Some((name, version)) if is_version(version) => name,
        _ => last,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_known_with_any_version_and_any_case() {
        for (path, library, name) in [
            ("github.com/go-chi/chi/v5", Library::Chi, "chi"),
            ("github.com/neo4j/neo4j-go-driver/v5/neo4j", Library::Neo4j, "neo4j"),
            (
                "github.com/neo4j/neo4j-go-driver/v5/neo4j/dbtype",
                Library::Other,
                "dbtype",
            ),
            ("github.com/kuzudb/go-kuzu", Library::Kuzu, "kuzu"),
            ("github.com/neo4j/neo4j-go-driver/v6/neo4j", Library::Neo4j, "neo4j"),
            ("github.com/LadybugDB/go-ladybug", Library::Kuzu, "lbug"),
            ("github.com/go-chi/chi", Library::Chi, "chi"),
            ("github.com/go-chi/chi/v5/middleware", Library::Other, "middleware"),
            ("github.com/go-chi/chim", Library::Other, "chim"),
            ("github.com/Masterminds/squirrel", Library::Squirrel, "squirrel"),
            ("gopkg.in/Masterminds/squirrel.v1", Library::Squirrel, "squirrel"),
            ("github.com/IBM/sarama", Library::Sarama, "sarama"),
            ("github.com/segmentio/kafka-go", Library::Kafka, "kafka"),
            ("github.com/nats-io/nats.go", Library::Nats, "nats"),
            ("github.com/nats-io/nats.go/jetstream", Library::Nats, "jetstream"),
            ("github.com/jackc/pgx/v5/pgxpool", Library::Pgx, "pgxpool"),
            ("gorm.io/gorm/clause", Library::Database, "clause"),
            ("gorm.io/driver/sqlite", Library::Database, "sqlite"),
            ("resty.dev/v3", Library::Resty, "resty"),
            ("net/http", Library::Http, "http"),
            ("net/http/httptest", Library::Standard, "httptest"),
            ("database/sql/driver", Library::Standard, "driver"),
            ("shop/users", Library::Other, "users"),
            ("example.com/shop/v2", Library::Other, "shop"),
        ] {
            assert_eq!(known(path), (library, name), "{path}");
        }
    }
}
