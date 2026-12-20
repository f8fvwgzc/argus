//! The graph does not know how it was made: one run over all files, or a run
//! after each change, leave the same nodes, edges and tables.

use argus_core::schema::Schema;
use argus_core::{Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_retrieve::{index_repo, IndexOptions};
use argus_store::{GraphStore, Store};
use std::path::{Path, PathBuf};

/// Services with migrations, classes that stand for tables, and code that reads
/// and writes. `ledger_db` has nothing but a database, which `billing` uses, and
/// `reports` reads a table of another service.
const FILES: &[(&str, &str)] = &[
    (
        "shop/migrations/0001_init.sql",
        "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\
         CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers (id));\n\
         CREATE TABLE audit.orders (id INTEGER);\n",
    ),
    (
        "shop/migrations/0002_total.sql",
        "ALTER TABLE orders ADD COLUMN total NUMERIC(10, 2) NOT NULL DEFAULT 0;\n",
    ),
    (
        "shop/models.py",
        "from sqlalchemy import Column, ForeignKey, Integer\n\
         from sqlalchemy.orm import declarative_base\n\n\
         Base = declarative_base()\n\n\n\
         class Customer(Base):\n    __tablename__ = \"customers\"\n    id = Column(Integer, primary_key=True)\n\n\n\
         class Order(Base):\n    __tablename__ = \"orders\"\n    id = Column(Integer, primary_key=True)\n    \
         customer_id = Column(Integer, ForeignKey(\"customers.id\"))\n",
    ),
    (
        "shop/repo.py",
        "from shop.models import Customer, Order\n\n\n\
         def load(session, id):\n    return session.query(Order).filter(Order.id == id).one()\n\n\n\
         def save(db, total):\n    db.execute(\"INSERT INTO orders (total) VALUES (?)\", (total,))\n\n\n\
         def names(db):\n    return db.execute(\"SELECT name FROM customers\").fetchall()\n\n\n\
         def audit(db):\n    return db.execute(\"SELECT id FROM audit.orders\").fetchall()\n",
    ),
    (
        "web/prisma/migrations/20240101000000_init/migration.sql",
        "CREATE TABLE \"baskets\" (\"id\" SERIAL NOT NULL, \"created_at\" TIMESTAMP(3) NOT NULL);\n",
    ),
    (
        "web/prisma/schema.prisma",
        "model Basket {\n  id        Int      @id @default(autoincrement())\n  \
         createdAt DateTime @map(\"created_at\")\n\n  @@map(\"baskets\")\n}\n",
    ),
    (
        "web/src/baskets.ts",
        "import { PrismaClient } from \"@prisma/client\";\n\nconst prisma = new PrismaClient();\n\n\
         export async function baskets() {\n  return prisma.basket.findMany();\n}\n\n\
         export async function empty(id: number) {\n  await prisma.basket.delete({ where: { id } });\n}\n",
    ),
    (
        "ledger_db/V1__init.sql",
        "CREATE TABLE invoices (id BIGINT PRIMARY KEY);\n",
    ),
    (
        "billing/main.go",
        "package main\n\nimport \"database/sql\"\n\nfunc invoices(db *sql.DB) (*sql.Rows, error) {\n\
         \treturn db.Query(\"SELECT id FROM invoices\")\n}\n",
    ),
    (
        "reports/report.py",
        "def totals(db):\n    return db.execute(\"SELECT total FROM orders\").fetchall()\n",
    ),
];

#[derive(Debug, PartialEq)]
struct Graph {
    nodes: Vec<NodeRec>,
    edges: Vec<EdgeRec>,
    schema: Schema,
}

struct Folder {
    dir: tempfile::TempDir,
    stores: usize,
}

impl Folder {
    fn new() -> Folder {
        let folder = Folder {
            dir: tempfile::tempdir().unwrap(),
            stores: 0,
        };
        std::fs::create_dir_all(folder.root()).unwrap();
        folder
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.root().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.root().join(path)).unwrap();
    }

    fn store(&mut self) -> Store {
        self.stores += 1;
        Store::open(&self.dir.path().join(format!("{}.lbug", self.stores))).unwrap()
    }

    /// The graph that one run over all files leaves.
    fn at_once(&mut self) -> Graph {
        let store = self.store();
        index(&store, &self.root());
        graph(&store)
    }
}

fn index(store: &Store, root: &Path) {
    let report = index_repo(store, root, &IndexOptions::default()).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
}

fn graph(store: &Store) -> Graph {
    let mut nodes: Vec<NodeRec> = Vec::new();
    for label in NodeLabel::ALL {
        nodes.extend(store.nodes_by_label(label, 10_000).unwrap());
    }
    nodes.sort_by(|a, b| (a.label, &a.id).cmp(&(b.label, &b.id)));
    let ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
    let mut edges = store.edges(&ids, &EdgeType::ALL, Direction::Out).unwrap();
    edges.sort_by(|a, b| (a.edge_type, &a.from, &a.to).cmp(&(b.edge_type, &b.from, &b.to)));
    Graph {
        nodes,
        edges,
        schema: store.schema().unwrap(),
    }
}

/// `table.column` of every table, with a mark behind what is not certain.
fn columns(graph: &Graph) -> Vec<String> {
    let tables = graph.schema.databases.iter().flat_map(|d| &d.tables);
    let each = tables.flat_map(|t| {
        let mark = if t.certain { "" } else { "?" };
        t.columns.iter().map(move |c| format!("{}{mark}.{}", t.name, c.name))
    });
    each.collect()
}

/// Who reads and writes which table, and how that is known.
fn uses(graph: &Graph) -> Vec<String> {
    let called = |id: &str| {
        let node = graph.nodes.iter().find(|n| n.id == id);
        node.map_or("?", |n| n.name.as_str())
    };
    let of_tables = graph
        .edges
        .iter()
        .filter(|e| matches!(e.edge_type, EdgeType::ReadsFrom | EdgeType::WritesTo));
    let mut found: Vec<String> = of_tables
        .map(|e| format!("{} {} {} {}", called(&e.from), e.edge_type, called(&e.to), e.method))
        .collect();
    found.sort();
    found
}

#[test]
fn a_change_leaves_the_graph_that_a_first_run_would_make() {
    let mut folder = Folder::new();
    for (path, text) in FILES {
        folder.write(path, text);
    }
    let store = folder.store();
    index(&store, &folder.root());
    let first = graph(&store);
    assert_eq!(
        columns(&first),
        [
            "invoices.id",
            "audit.orders.id",
            "customers.id",
            "customers.name",
            "orders.id",
            "orders.customer_id",
            "orders.total",
            "baskets.id",
            "baskets.created_at",
        ]
    );
    assert_eq!(
        uses(&first),
        [
            "Customer READS_FROM customers static",
            "Customer WRITES_TO customers static",
            "Order READS_FROM orders static",
            "Order WRITES_TO orders static",
            "audit READS_FROM audit.orders static",
            "baskets READS_FROM baskets inferred",
            "empty WRITES_TO baskets inferred",
            "invoices READS_FROM invoices static",
            "load READS_FROM orders inferred",
            "names READS_FROM customers static",
            "save WRITES_TO orders static",
            "totals READS_FROM orders inferred",
        ]
    );
    assert_eq!(first, folder.at_once(), "two first runs");

    type Change = (&'static str, &'static str, Option<&'static str>);
    let changes: &[Change] = &[
        (
            "a column and a key in a migration that is there",
            "shop/migrations/0002_total.sql",
            Some(
                "ALTER TABLE orders ADD COLUMN total NUMERIC(10, 2);\n\
                 ALTER TABLE orders ADD COLUMN parent_id INTEGER REFERENCES orders (id);\n\
                 ALTER TABLE customers DROP COLUMN name;\n",
            ),
        ),
        (
            "a new migration that gives a table another name",
            "shop/migrations/0003_rename.sql",
            Some("ALTER TABLE orders RENAME TO purchases;\nDROP TABLE audit.orders;\n"),
        ),
        (
            "a class that follows it",
            "shop/models.py",
            Some(
                "from sqlalchemy import Column, Integer\n\
                 from sqlalchemy.orm import declarative_base\n\nBase = declarative_base()\n\n\n\
                 class Order(Base):\n    __tablename__ = \"purchases\"\n    id = Column(Integer, primary_key=True)\n",
            ),
        ),
        (
            "a schema with a table that no migration creates",
            "web/prisma/schema.prisma",
            Some("model Basket {\n  id Int @id\n  @@map(\"baskets\")\n}\n\nmodel Item {\n  id Int @id\n}\n"),
        ),
        (
            "the migrations of a schema are gone",
            "web/prisma/migrations/20240101000000_init/migration.sql",
            None,
        ),
        (
            "a database gets code and is that of one service",
            "ledger_db/main.py",
            Some("def check():\n    return True\n"),
        ),
        ("the first migration is gone", "shop/migrations/0001_init.sql", None),
    ];
    let mut before = first;
    for (what, path, text) in changes {
        match text {
            Some(text) => folder.write(path, text),
            None => folder.remove(path),
        }
        index(&store, &folder.root());
        let now = graph(&store);
        assert!(now != before, "{what} changes nothing");
        assert_eq!(now, folder.at_once(), "{what}");
        before = now;
    }
    // And the way back.
    folder.remove("ledger_db/main.py");
    folder.remove("shop/migrations/0003_rename.sql");
    for (path, text) in FILES {
        folder.write(path, text);
    }
    index(&store, &folder.root());
    assert_eq!(graph(&store), folder.at_once(), "everything as it was");
}

#[test]
fn files_that_come_one_by_one_leave_the_graph_of_one_run() {
    let mut whole: Option<Graph> = None;
    let mut folder = Folder::new();
    for backwards in [false, true] {
        for (path, _) in FILES {
            if folder.root().join(path).exists() {
                folder.remove(path);
            }
        }
        let store = folder.store();
        let mut files = FILES.to_vec();
        if backwards {
            files.reverse();
        }
        for (path, text) in files {
            folder.write(path, text);
            index(&store, &folder.root());
        }
        let found = graph(&store);
        let whole = whole.get_or_insert_with(|| folder.at_once());
        assert_eq!(found, *whole, "backwards: {backwards}");
    }
}
