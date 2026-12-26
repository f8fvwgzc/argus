//! Every column and key of a statement in a program stands on a line of that
//! program. Every project here is invented.

use argus_core::schema::SchemaOp;
use argus_index::parse_file;

/// The lines of what a file says, as `name:line`. A key has the name of its kind.
fn lines(path: &str, src: &str) -> Vec<String> {
    let parsed = parse_file(path, "shop", src.as_bytes(), "h").unwrap().unwrap();
    let mut out = Vec::new();
    for site in &parsed.schema {
        match &site.op {
            SchemaOp::CreateTable(table) => {
                out.push(format!("{}:{}", table.name, site.line));
                out.extend(table.columns.iter().map(|c| format!("{}:{}", c.name, c.line)));
                out.extend(table.keys.iter().map(|k| format!("{:?}:{}", k.kind, k.line)));
            }
            SchemaOp::AddKey { key, .. } => out.push(format!("{:?}:{}", key.kind, key.line)),
            SchemaOp::AddColumn { column, .. } => out.push(format!("{}:{}", column.name, column.line)),
            _ => {}
        }
    }
    out
}

const EXPECTED: [&str; 7] = [
    "orders:4",
    "id:5",
    "buyer_id:6",
    "Primary:5",
    "Foreign:6",
    "Unique:7",
    "Index:9",
];

const STATEMENTS: &str = "CREATE TABLE orders (
  id INTEGER PRIMARY KEY,
  buyer_id INTEGER REFERENCES buyers (id),
  UNIQUE (buyer_id, id)
);
CREATE INDEX orders_buyer ON orders (buyer_id);";

#[test]
fn a_text_over_several_lines_gives_the_lines_of_the_file() {
    let sql = format!("\n\n\n{STATEMENTS}\n");
    assert_eq!(lines("db/001_orders.sql", &sql), EXPECTED, "sql");
    let go =
        format!("package store\nimport \"database/sql\"\nfunc open(db *sql.DB) {{\n\tdb.Exec(`{STATEMENTS}`)\n}}\n")
            .replace("{\n\tdb", "{ db")
            .replace("sql\"\nfunc", "sql\"\n\nfunc");
    assert_eq!(lines("store/open.go", &go), EXPECTED, "go");
    let rust = format!(
        "use rusqlite::Connection;\n\nfn open(db: &Connection) {{\n    db.execute_batch(\"{STATEMENTS}\");\n}}\n"
    );
    assert_eq!(lines("src/store.rs", &rust), EXPECTED, "rust");
    let java = format!(
        "package shop;\nimport java.sql.Statement;\nclass Store {{ void open(Statement s) throws Exception {{ s.execute(\"\"\"\n{STATEMENTS}\"\"\"); }} }}\n"
    );
    assert_eq!(lines("src/Store.java", &java), EXPECTED, "java");
    let csharp = format!(
        "using Dapper;\nusing System.Data;\nclass Store {{ void Open(IDbConnection db) {{\n db.Execute(@\"{STATEMENTS}\"); }} }}\n"
    );
    assert_eq!(lines("src/Store.cs", &csharp), EXPECTED, "c#");
    let python = format!("import sqlite3\n\ndef open(db):\n    db.executescript(\"\"\"{STATEMENTS}\"\"\")\n");
    assert_eq!(lines("shop/store.py", &python), EXPECTED, "python");
    let typescript = format!(
        "import {{ db }} from './db';\n\nexport async function open() {{\n  await db.exec(`{STATEMENTS}`);\n}}\n"
    );
    assert_eq!(lines("src/store.ts", &typescript), EXPECTED, "typescript");
}

const OF_KUZU: &str = "CREATE NODE TABLE Buyer(id INT64 PRIMARY KEY);
CREATE NODE TABLE Order (
  id INT64,
  total DOUBLE,
  PRIMARY KEY (id)
);
CREATE REL TABLE Bought(
  FROM Buyer TO Order,
  since DATE
);
ALTER TABLE Order ADD note STRING;";

#[test]
fn a_table_of_a_graph_gives_the_lines_of_the_file() {
    let expected = [
        ":Buyer:4",
        "id:4",
        "Primary:4",
        ":Order:5",
        "id:6",
        "total:7",
        "Primary:8",
        "[:Bought]:10",
        "since:12",
        "Foreign:11",
        "Foreign:11",
        "note:14",
    ];
    assert_eq!(
        lines("db/001_orders.cypher", &format!("\n\n\n{OF_KUZU}\n")),
        expected,
        "cypher"
    );
    let python = format!("import kuzu\n\ndef open(db: kuzu.Connection):\n    db.execute(\"\"\"{OF_KUZU}\"\"\")\n");
    assert_eq!(lines("shop/graph.py", &python), expected, "python");
    let rust = format!("use kuzu::Connection;\n\npub fn open(db: &Connection) {{\n    db.query(\"{OF_KUZU}\");\n}}\n");
    assert_eq!(lines("src/graph.rs", &rust), expected, "rust");
    // A constraint of Neo4j is on the line where its statement starts.
    let neo4j = "// first\nCREATE CONSTRAINT order_id IF NOT EXISTS\nFOR (o:Order) REQUIRE o.id IS UNIQUE;\n\nCREATE INDEX FOR (o:Order) ON (o.total);\n";
    let expected = [":Order:2", "id:2", "Unique:2", ":Order:5", "total:5", "Index:5"];
    assert_eq!(lines("db/002_keys.cypher", neo4j), expected);
}

/// `\n` inside of quotes makes a line of SQL and no line of the file.
#[test]
fn a_line_break_that_is_only_written_is_no_line_of_the_file() {
    let sql = STATEMENTS.replace('\n', "\\n");
    let all_on = |line: usize| -> Vec<String> {
        EXPECTED
            .iter()
            .map(|e| format!("{}:{line}", e.split(':').next().unwrap()))
            .collect()
    };
    let go = format!("package store\nimport \"database/sql\"\nfunc open(db *sql.DB) {{\n\tdb.Exec(\"{sql}\")\n}}\n");
    assert_eq!(lines("store/open.go", &go), all_on(4), "go");
    let rust =
        format!("use rusqlite::Connection;\n\nfn open(db: &Connection) {{\n    db.execute_batch(\"{sql}\");\n}}\n");
    assert_eq!(lines("src/store.rs", &rust), all_on(4), "rust");
    let java = format!(
        "package shop;\nimport java.sql.Statement;\nclass Store {{ void open(Statement s) throws Exception {{\n s.execute(\"{sql}\"); }} }}\n"
    );
    assert_eq!(lines("src/Store.java", &java), all_on(4), "java");
    let csharp = format!(
        "using Dapper;\nusing System.Data;\nclass Store {{ void Open(IDbConnection db) {{\n db.Execute(\"{sql}\"); }} }}\n"
    );
    assert_eq!(lines("src/Store.cs", &csharp), all_on(4), "c#");
    let python = format!("import sqlite3\n\ndef open(db):\n    db.executescript(\"{sql}\")\n");
    assert_eq!(lines("shop/store.py", &python), all_on(4), "python");
    let typescript =
        format!("import {{ db }} from './db';\n\nexport async function open() {{\n  await db.exec(\"{sql}\");\n}}\n");
    assert_eq!(lines("src/store.ts", &typescript), all_on(4), "typescript");
}

/// What a test makes for itself is no table of the program.
#[test]
fn a_table_of_a_test_is_no_table_of_the_program() {
    let rust = "use rusqlite::Connection;

pub fn open(db: &Connection) {
    db.execute_batch(\"CREATE TABLE orders (id INTEGER PRIMARY KEY)\");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(db: &Connection) {
        db.execute_batch(\"CREATE TABLE sample (id INTEGER PRIMARY KEY)\");
    }

    #[test]
    fn opens() {
        Connection::open_in_memory().unwrap().execute_batch(\"CREATE TABLE other (id INTEGER PRIMARY KEY)\");
    }
}
";
    assert_eq!(lines("src/store.rs", rust), ["orders:4", "id:4", "Primary:4"]);
}
