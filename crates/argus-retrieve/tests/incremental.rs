//! The graph does not know how it was made: one run over all files, or a run
//! after each change, leave the same nodes, edges and tables.

use argus_core::schema::Schema;
use argus_core::{AppRecord, Direction, EdgeRec, EdgeType, MemoryRec, NodeLabel, NodeRec, PageRec};
use argus_retrieve::{index_repo, is_current, start_from_copy, IndexOptions};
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

/// A main checkout with the files of [`FILES`] and one outside of every service,
/// its graph, and a worktree of it in a folder with another name.
fn with_worktree() -> (Folder, Store, Folder) {
    let mut main = Folder::new();
    let tree = Folder::new();
    for folder in [&main, &tree] {
        for (path, text) in FILES {
            folder.write(path, text);
        }
        folder.write("setup.py", "def install():\n    return 1\n");
    }
    let own = main.root().join(".git/worktrees/fast");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    tree.write(".git", &format!("gitdir: {}\n", own.display()));
    let renamed = tree.dir.path().join("fast");
    std::fs::rename(tree.root(), &renamed).unwrap();
    std::os::unix::fs::symlink(&renamed, tree.root()).unwrap();
    let store = main.store();
    index(&store, &main.root());
    (main, store, tree)
}

#[test]
fn the_graph_of_a_worktree_that_starts_as_a_copy_is_that_of_a_first_run() {
    let (_main, store, mut tree) = with_worktree();
    // What was learned and counted in the main checkout.
    let fact = MemoryRec {
        id: "m1".into(),
        kind: "fact".into(),
        text: "Orders are saved by shop/repo.py".into(),
        ..MemoryRec::default()
    };
    store.put_memory(&fact).unwrap();
    let page = PageRec {
        id: "p1".into(),
        slug: "orders".into(),
        title: "Orders".into(),
        ..PageRec::default()
    };
    store.put_page(&page).unwrap();
    let record = AppRecord {
        kind: "note".into(),
        id: "n1".into(),
        ..AppRecord::default()
    };
    store.put_records(&[record]).unwrap();

    // Two of eleven files differ.
    tree.write(
        "shop/repo.py",
        "from shop.models import Order\n\n\ndef load(session, id):\n    return session.query(Order).filter(Order.id == id).one()\n\n\n\
         def remove(db, id):\n    db.execute(\"DELETE FROM orders WHERE id = ?\", (id,))\n",
    );
    tree.remove("reports/report.py");
    let at = tree.dir.path().join("copied.lbug");
    let options = IndexOptions::default();
    let before = graph(&store);
    assert!(start_from_copy(&store, &at, &tree.root(), &options).unwrap());
    assert_eq!(graph(&store), before, "the main checkout keeps its graph");

    let copy = Store::open(&at).unwrap();
    assert!(!is_current(&copy, &tree.root()).unwrap(), "not before its index");
    let report = index_repo(&copy, &tree.root(), &options).unwrap();
    assert_eq!((report.indexed, report.removed, report.unchanged), (1, 1, 9));
    assert!(is_current(&copy, &tree.root()).unwrap());
    let found = graph(&copy);
    assert!(found != before);
    assert_eq!(found, tree.at_once());
    assert!(copy.recent_memories(None, &[], 10).unwrap().is_empty());
    assert!(copy.get_page("orders").unwrap().is_none());
    assert!(copy.get_record("note", "n1").unwrap().is_none());
    // Only what is here is found by its words.
    let names = |words: &str| -> Vec<String> { copy.search(words, 5).unwrap().into_iter().map(|h| h.name).collect() };
    assert!(names("remove").contains(&"remove".to_string()));
    assert!(!names("totals").contains(&"totals".to_string()));
    assert!(!tree.dir.path().join("copied.lbug.copying").exists());
}

#[test]
fn a_worktree_without_a_change_gets_the_graph_of_a_first_run_from_a_copy_too() {
    let (_main, store, mut tree) = with_worktree();
    let at = tree.dir.path().join("copied.lbug");
    assert!(start_from_copy(&store, &at, &tree.root(), &IndexOptions::default()).unwrap());
    let copy = Store::open(&at).unwrap();
    index(&copy, &tree.root());
    assert_eq!(graph(&copy), tree.at_once());
}

#[test]
fn a_graph_is_copied_only_for_nearly_the_same_files() {
    let (main, store, tree) = with_worktree();
    let at = tree.dir.path().join("copied.lbug");
    let copied = |root: &Path| {
        let copied = start_from_copy(&store, &at, root, &IndexOptions::default()).unwrap();
        assert_eq!(at.exists(), copied);
        if copied {
            std::fs::remove_file(&at).unwrap();
        }
        copied
    };
    // Two of twelve files: one is changed and one is new.
    tree.write("setup.py", "def install():\n    return 2\n");
    tree.write("extra/a.py", "A = 1\n");
    assert!(copied(&tree.root()));
    // A third one is gone: more than a quarter of the eleven that are left.
    tree.remove("reports/report.py");
    assert!(!copied(&tree.root()));
    // The same files in a folder that is no worktree: another service.
    let clone = Folder::new();
    for (path, text) in FILES {
        clone.write(path, text);
    }
    clone.write("setup.py", "def install():\n    return 1\n");
    std::fs::rename(clone.root(), clone.dir.path().join("other")).unwrap();
    assert!(!copied(&clone.dir.path().join("other")));
    // Made with other rules: every file would be read again.
    store.delete_records("graph", "").unwrap();
    assert!(!copied(&main.root()));
}

/// Argus 0.1.0 follows its own rules, says nothing about them, and leaves the
/// record of the rules as it finds it. Its graphs have version 3, so none of them
/// is taken over, whatever that record says.
#[test]
fn a_graph_that_0_1_0_wrote_into_is_made_again_as_a_whole() {
    let mut folder = Folder::new();
    for (path, text) in FILES {
        folder.write(path, text);
    }
    let whole = folder.at_once();
    let store = folder.store();
    let path = folder.dir.path().join(format!("{}.lbug", folder.stores));
    index(&store, &folder.root());
    assert!(is_current(&store, &folder.root()).unwrap());
    for old in [
        // Links and names of older rules, and a run of its own.
        "MATCH ()-[r:READS_FROM]->() DELETE r;",
        "MATCH (s:Symbol) WHERE s.name = 'load' SET s.name = 'load_old', s.qualified_name = 'shop.load_old';",
        "CREATE (:IndexRun {id: 'old', seq: 99, started_at: 5, finished_at: 6, status: 'ok', files_changed: 1, schema_version: 3});",
        "MATCH (m:Meta) WHERE m.key = 'schema_version' SET m.value = '3';",
    ] {
        store.raw(old).unwrap();
    }
    assert!(graph(&store) != whole);
    assert!(store.get_record("graph", "rules").unwrap().is_some(), "0.1.0 leaves it");
    drop(store);

    let store = Store::open(&path).unwrap();
    assert!(!is_current(&store, &folder.root()).unwrap());
    let report = index_repo(&store, &folder.root(), &IndexOptions::default()).unwrap();
    assert_eq!((report.indexed, report.unchanged), (FILES.len(), 0));
    assert_eq!(graph(&store), whole);
}
