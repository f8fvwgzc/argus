//! The graph does not know how it was made: one run over all files, or a run
//! after each change, leave the same nodes, edges and tables.

use argus_core::schema::Schema;
use argus_core::{AppRecord, Direction, EdgeRec, EdgeType, Hit, MemoryRec, NodeLabel, NodeRec, PageRec, SymbolMetrics};
use argus_retrieve::{
    index_repo, is_current, refresh_if_stale, start_from_copy, Freshness, IndexOptions, GRAPH_PAGE_KIND,
};
use argus_store::{GraphStore, Store};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// All that a run leaves of the files, without the times of the runs.
#[derive(Debug, PartialEq)]
struct Graph {
    nodes: Vec<NodeRec>,
    edges: Vec<EdgeRec>,
    schema: Schema,
    /// The rows of what is read out of the files, column by column.
    read: Vec<String>,
    ranks: Vec<SymbolMetrics>,
    pages: Vec<(String, String)>,
    found: Vec<Vec<Hit>>,
}

/// The columns of the tables that [`NodeRec`] does not hold.
const READ: &[(&str, &str)] = &[
    ("File", "id content_hash"),
    ("Symbol", "id body search_text"),
    ("CallSite", "id caller_id file_path name receiver line"),
    ("ImportSite", "id file_path module name alias"),
    (
        "FactSite",
        "id symbol_id file_path kind key detail line end_line literal target",
    ),
    (
        "SchemaSite",
        "id symbol_id file_path line end_line seq source certain step after op",
    ),
];

/// Words that symbols of the files here are found by.
const WORDS: [&str; 4] = ["orders", "load session", "invoices billing", "save total names"];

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

    fn git(&self, args: &[&str]) {
        git(&self.root(), args);
    }

    fn store(&mut self) -> Store {
        self.stores += 1;
        Store::open(&self.dir.path().join(format!("{}.lbug", self.stores))).unwrap()
    }

    /// The graph that one run over all files leaves.
    fn at_once(&mut self) -> Graph {
        let store = self.store();
        index_repo(&store, &self.root(), &IndexOptions::default()).unwrap();
        graph(&store)
    }
}

fn git(dir: &Path, args: &[&str]) {
    // The last one is for submodules that are cloned from a folder.
    let settings = [
        "user.name=dev",
        "user.email=dev@example.com",
        "protocol.file.allow=always",
    ];
    let out = std::process::Command::new("git")
        .args(settings.iter().flat_map(|setting| ["-c", setting]))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
    let read = READ.iter().map(|(table, columns)| {
        let columns: Vec<String> = columns.split(' ').map(|c| format!("n.{c}")).collect();
        let columns = columns.join(", ");
        store
            .raw(&format!("MATCH (n:{table}) RETURN {columns} ORDER BY n.id;"))
            .unwrap()
    });
    let pages = store
        .list_pages()
        .unwrap()
        .into_iter()
        .filter(|p| p.kind == GRAPH_PAGE_KIND);
    Graph {
        read: read.collect(),
        ranks: store.metrics(&ids).unwrap(),
        pages: pages.map(|p| (p.slug, p.body)).collect(),
        found: WORDS.map(|w| found_by(store, w)).to_vec(),
        nodes,
        edges,
        schema: store.schema().unwrap(),
    }
}

/// The engine keeps the mean length of a text by adding and taking away, so the last
/// bit of a score can be another one after some edits.
fn found_by(store: &Store, words: &str) -> Vec<Hit> {
    let mut hits = store.search(words, 50).unwrap();
    hits.iter_mut().for_each(|h| h.score = (h.score * 1e9).round());
    hits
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
            "baskets READS_FROM baskets static",
            "empty WRITES_TO baskets static",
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
            "a file that makes a client of Prisma",
            "web/src/db.ts",
            Some("import { PrismaClient } from \"@prisma/client\";\n\nexport const db = new PrismaClient();\n"),
        ),
        (
            "a file that uses it",
            "web/src/baskets.ts",
            Some(
                "import { db } from \"./db\";\n\n\
                 export async function baskets() {\n  return db.basket.findMany();\n}\n",
            ),
        ),
        (
            "a client that is something else now",
            "web/src/db.ts",
            Some("export const db = connect();\n"),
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
    folder.remove("web/src/db.ts");
    for (path, text) in FILES {
        folder.write(path, text);
    }
    index(&store, &folder.root());
    assert_eq!(graph(&store), folder.at_once(), "everything as it was");
}

/// What a function calls, without the module in front, and how that is known.
fn calls(graph: &Graph, caller: &str) -> Vec<String> {
    let node = |id: &str| graph.nodes.iter().find(|n| n.id == id);
    let of_caller = |e: &&EdgeRec| e.edge_type == EdgeType::Calls && node(&e.from).is_some_and(|n| n.name == caller);
    let mut found: Vec<String> = graph
        .edges
        .iter()
        .filter(of_caller)
        .map(|e| {
            let name = node(&e.to).map_or("?", |n| n.qualified_name.as_str());
            let from = name.rmatch_indices('.').nth(1).map_or(0, |(at, _)| at + 1);
            format!("{} {}", &name[from..], e.method)
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_call_follows_what_another_file_puts_in_an_object() {
    let mut folder = Folder::new();
    folder.write(
        "src/stores.ts",
        "export class Orders {\n  listAll() {}\n}\n\nexport class Users {\n  listAll() {}\n}\n",
    );
    folder.write(
        "src/page.ts",
        "import { store, useCart } from \"./api\";\n\nexport function page() {\n  store.listAll();\n  \
         const { addItem } = useCart();\n  addItem();\n}\n",
    );
    let store = folder.store();
    for (value, handed, listed) in [
        ("new Orders()", "first", "Orders.listAll static"),
        ("new Users()", "second", "Users.listAll static"),
        // It can be anything.
        ("make()", "first", "listAll unresolved"),
        ("new Orders()", "second", "Orders.listAll static"),
    ] {
        let api = format!(
            "import {{ Orders, Users }} from \"./stores\";\n\nexport const store = {value};\n\n\
             export function useCart() {{\n  function first() {{}}\n  function second() {{}}\n  \
             return {{ addItem: {handed} }};\n}}\n"
        );
        folder.write("src/api.ts", &api);
        index(&store, &folder.root());
        let now = graph(&store);
        let handed = format!("useCart.{handed} static");
        let mut called = [listed, "api.useCart static", &handed];
        called.sort();
        assert_eq!(calls(&now, "page"), called, "{value}");
        assert_eq!(now, folder.at_once(), "{value}");
    }
}

/// `load GET /api/orders` for each request that is seen to go to an endpoint.
fn requests(graph: &Graph) -> Vec<String> {
    let name = |id: &str| graph.nodes.iter().find(|n| n.id == id).map_or("?", |n| n.name.as_str());
    let sent = graph.edges.iter().filter(|e| e.edge_type == EdgeType::CallsApi);
    let mut found: Vec<String> = sent.map(|e| format!("{} {}", name(&e.from), name(&e.to))).collect();
    found.sort();
    found
}

#[test]
fn a_request_follows_what_other_files_say_of_its_address() {
    let mut folder = Folder::new();
    folder.write(
        "server/app.ts",
        "import express from \"express\";\n\nconst app = express();\n\
         app.get(\"/api/orders\", list);\napp.get(\"/v2/orders\", list);\n\nfunction list() {}\n",
    );
    folder.write(
        "web/page.ts",
        "import { api } from \"./api\";\nimport { ORDERS } from \"./urls\";\nimport { send } from \"./send\";\n\n\
         export async function byClient() {\n  return api.get(\"/orders\");\n}\n\n\
         export async function byAddress() {\n  return fetch(ORDERS);\n}\n\n\
         export async function bySender() {\n  return send(\"/orders\");\n}\n",
    );
    folder.write(
        "web/api.ts",
        "import axios from \"axios\";\nimport { BASE } from \"./urls\";\n\n\
         export const api = axios.create({ baseURL: BASE });\n",
    );
    folder.write(
        "web/send.ts",
        "import { BASE } from \"./urls\";\n\nexport async function send(path: string) {\n  \
         return fetch(BASE + path);\n}\n",
    );
    let store = folder.store();
    for (base, asked) in [
        ("\"/api\"", "GET /api/orders"),
        ("\"/v2\"", "GET /v2/orders"),
        // Only the running program knows it, and no endpoint is `/orders`.
        ("process.env.API_URL", ""),
        ("\"/api\"", "GET /api/orders"),
    ] {
        let urls = format!("export const BASE = {base};\nexport const ORDERS = `${{BASE}}/orders`;\n");
        folder.write("web/urls.ts", &urls);
        index(&store, &folder.root());
        let now = graph(&store);
        let by = ["byAddress", "byClient", "bySender"].map(|by| format!("{by} {asked}"));
        let expected = if asked.is_empty() { Vec::new() } else { by.to_vec() };
        assert_eq!(requests(&now), expected, "{base}");
        assert_eq!(now, folder.at_once(), "{base}");
    }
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

/// Pieces of files, by the end of the path. They call each other across files, in
/// every order: a name that is defined twice, a base that is gone, a table that no
/// migration makes, and a language that is not read.
const PIECES: &[(&str, &[&str])] = &[
    (
        ".py",
        &[
            "from shop.repo import load, save\n",
            "import shop.cart as carts\n",
            "def load(db):\n    return db.execute(\"SELECT total FROM orders\").fetchall()\n",
            "def load(db, again):\n    return save(db, again)\n",
            "def save(db, total):\n    db.execute(\"INSERT INTO orders (total) VALUES (?)\", (total,))\n    load(db)\n",
            "class Basket:\n    \"\"\"Things to buy.\"\"\"\n\n    def total(self, items):\n        return carts.sum_up(items)\n",
            "class Cart(Basket):\n    def add(self, item):\n        return self.total([item])\n",
            "def sum_up(items):\n    return Cart().add(load(items))\n",
            "@app.get(\"/orders/{id}\")\ndef get_order(id):\n    return load(id)\n",
            "def test_total():\n    assert Cart().total([]) == 0\n",
            "# Rounded on purpose.\n",
            "\n\n",
        ],
    ),
    (
        ".ts",
        &[
            "import { total } from \"./cart\";\n",
            "export function total(items: Item[]) {\n  return items.length;\n}\n",
            "export interface Item {\n  price: number;\n}\n",
            "export class Basket implements Item {\n  price = 0;\n\n  sum(items: Item[]) {\n    return total(items);\n  }\n}\n",
            "export async function order(id: number) {\n  return fetch(`/orders/${id}`).then(total);\n}\n",
            "// Nothing is bought twice.\n",
        ],
    ),
    (
        ".sql",
        &[
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, total INTEGER);\n",
            "ALTER TABLE orders ADD COLUMN paid BOOLEAN;\n",
            "ALTER TABLE orders DROP COLUMN total;\n",
            "DROP TABLE orders;\n",
            "-- What is bought.\n",
        ],
    ),
    (
        ".m",
        &[
            "@implementation Plot\n- (void)draw {\n  [self load];\n}\n@end\n",
            // MATLAB, which is not read.
            "function y = plot(x)\n  y = x;\nend\n",
        ],
    ),
];

const EDITED: [&str; 8] = [
    "shop/repo.py",
    "shop/cart.py",
    "shop/tests/test_cart.py",
    "shop/migrations/0001_orders.sql",
    "shop/migrations/0002_paid.sql",
    "web/src/cart.ts",
    "web/src/orders.ts",
    "draw/plot.m",
];

/// Numbers that follow no rule, and are the same in every run of the test.
struct Dice(u64);

impl Dice {
    fn below(&mut self, sides: usize) -> usize {
        for (left, by) in [(true, 13), (false, 7), (true, 17)] {
            self.0 ^= if left { self.0 << by } else { self.0 >> by };
        }
        (self.0 % sides as u64) as usize
    }
}

/// Pieces of components, whose names other files know by an import, by the folders of
/// Nuxt, by what an app registers, or by the file beside them.
const PIECES_OF_COMPONENTS: &[(&str, &[&str])] = &[
    (
        ".vue",
        &[
            "<script setup lang=\"ts\">\nimport Card from \"~/components/media/Card.vue\";\nconst { total } = useCart();\n</script>\n",
            "<script>\nexport default {\n  methods: { save() { this.load(); }, load() {} },\n};\n</script>\n",
            "<template>\n  <Card />\n  <MediaCard @click=\"save\">{{ formatTotal(total) }}</MediaCard>\n</template>\n",
            "<template><base-button v-for=\"card in cards\">{{ card.total }}</base-button></template>\n",
            "<style scoped>\nb { color: red; }\n</style>\n",
            "<!-- What is bought. -->\n",
        ],
    ),
    (
        ".svelte",
        &[
            "<script>\n  import Card from \"$lib/Card.svelte\";\n  let { data } = $props();\n  const save = () => data.total;\n</script>\n",
            "<script module>\n  export const size = () => 1;\n</script>\n",
            "{#each data.orders as order (order.id)}\n  <Card {order} onclick={save} />\n{/each}\n",
            "<form method=\"POST\" action=\"?/create\"><Card /></form>\n",
            "<!-- What is bought. -->\n",
        ],
    ),
    (
        ".astro",
        &[
            "---\nimport Card from \"../../../kit/src/lib/Card.svelte\";\nconst total = () => 1;\n---\n",
            "<main><Card client:load>{total()}</Card></main>\n",
            "<script>\n  const save = () => 1;\n  save();\n</script>\n",
        ],
    ),
    (
        ".ts",
        &[
            "export const useCart = () => ({ total: 1 });\n",
            "export function formatTotal(total: number) {\n  return total;\n}\n",
            "export default function () {\n  return useCart();\n}\n",
            "import Card from \"../components/media/Card.vue\";\napp.component(\"BaseButton\", Card);\n",
            "export const load = async () => ({ orders: [] });\n",
            "export const actions = { create: async () => load() };\n",
        ],
    ),
    (
        ".json",
        &[
            "{ \"dependencies\": { \"nuxt\": \"3\" } }\n",
            "{ \"dependencies\": { \"vue\": \"3\" } }\n",
        ],
    ),
];

const EDITED_COMPONENTS: [&str; 10] = [
    "web/package.json",
    "web/components/BaseButton.vue",
    "web/components/media/Card.vue",
    "web/pages/index.vue",
    "web/composables/cart.ts",
    "web/plugins/ui.ts",
    "kit/src/lib/Card.svelte",
    "kit/src/routes/+page.svelte",
    "kit/src/routes/+page.server.ts",
    "site/src/pages/index.astro",
];

/// The files of a project, and the pieces that they are made of.
struct Project {
    edited: &'static [&'static str],
    pieces: &'static [(&'static str, &'static [&'static str])],
}

/// Put a piece into one of the files, or take one out, or the whole file.
fn edit(project: &Project, folder: &Folder, files: &mut BTreeMap<&str, Vec<&str>>, dice: &mut Dice) {
    let path = project.edited[dice.below(project.edited.len())];
    let pieces = project.pieces.iter().find(|(end, _)| path.ends_with(end)).unwrap().1;
    let file = files.entry(path).or_default();
    let (piece, at) = (pieces[dice.below(pieces.len())], dice.below(file.len() + 1));
    match dice.below(8) {
        0 => file.clear(),
        1 | 2 if at < file.len() => drop(file.remove(at)),
        3 | 4 if at < file.len() => file[at] = piece,
        _ => file.insert(at, piece),
    }
    if !file.is_empty() {
        folder.write(path, &file.concat());
    } else if folder.root().join(path).exists() {
        folder.remove(path);
    }
}

#[test]
fn any_chain_of_edits_leaves_the_graph_that_a_first_run_would_make() {
    let project = Project {
        edited: &EDITED,
        pieces: PIECES,
    };
    compare_after_edits(&project, 4);
}

#[test]
fn any_chain_of_edits_of_components_leaves_that_graph_too() {
    let project = Project {
        edited: &EDITED_COMPONENTS,
        pieces: PIECES_OF_COMPONENTS,
    };
    compare_after_edits(&project, 2);
}

/// The graph after some edits is the one that a first run makes, in each of the `chains`.
fn compare_after_edits(project: &Project, chains: u64) {
    for seed in 1..=chains {
        let mut dice = Dice(seed * 0x9E37_79B9);
        let mut folder = Folder::new();
        let mut files = BTreeMap::new();
        for _ in 0..25 {
            edit(project, &folder, &mut files, &mut dice);
        }
        let store = folder.store();
        let options = IndexOptions::default();
        index_repo(&store, &folder.root(), &options).unwrap();
        for run in 1..=12 {
            for _ in 0..=dice.below(3) {
                edit(project, &folder, &mut files, &mut dice);
            }
            index_repo(&store, &folder.root(), &options).unwrap();
            if run % 4 == 0 {
                let anew = folder.store();
                index_repo(&anew, &folder.root(), &options).unwrap();
                let (found, anew) = (graph(&store), graph(&anew));
                assert!(found.edges.len() > 15, "{} edges", found.edges.len());
                assert_eq!(found, anew, "chain {seed}, run {run}: {files:#?}");
            }
        }
    }
}

/// Most edits change no link, and a run follows each of them.
#[test]
fn an_edit_that_changes_no_link_writes_none_and_ranks_nothing_again() {
    let mut folder = Folder::new();
    for (path, text) in FILES {
        folder.write(path, text);
    }
    let store = folder.store();
    index(&store, &folder.root());
    assert!(store.last_edge_changes() > 0);
    let (path, text) = FILES[3];
    assert_eq!(path, "shop/repo.py");
    // A rank that no run gives is there until they are computed again.
    let mark = || store.raw("MATCH (s:Symbol {name: 'save'}) SET s.rank = 9.0;").unwrap();
    let marked = || {
        let found = store.raw("MATCH (s:Symbol {name: 'save'}) RETURN s.rank;").unwrap();
        found.contains("9.0")
    };
    mark();
    assert!(marked());
    // And a page has the time of the run that wrote it.
    store.raw("MATCH (p:Page) SET p.updated_at = 7;").unwrap();
    let old_pages = || {
        let pages = store.list_pages().unwrap();
        pages.iter().filter(|p| p.updated_at == 7).count()
    };
    assert_eq!(old_pages(), 2);

    folder.write(path, &format!("{text}# Orders are never deleted.\n"));
    index(&store, &folder.root());
    assert_eq!(store.last_edge_changes(), 0, "a comment at the end");
    assert!(marked());
    // One at the top moves every line, and an edge says on which line it was found.
    let links = || {
        let edges = graph(&store).edges.into_iter();
        edges.filter(|e| e.edge_type != EdgeType::Contains).collect::<Vec<_>>()
    };
    let before = links();
    folder.write(path, &format!("# Orders are never deleted.\n{text}"));
    index(&store, &folder.root());
    let moved = links().iter().filter(|e| !before.contains(e)).count();
    assert_eq!(
        (store.last_edge_changes(), moved),
        (10, 5),
        "each is taken out and written"
    );
    assert!(marked());
    assert_eq!(old_pages(), 1, "the overview names lines");

    let more = format!("{text}\n\ndef both(session, db):\n    return load(session, 1), names(db)\n");
    folder.write(path, &more);
    index(&store, &folder.root());
    assert!(!marked(), "a function more, and what it calls");
    assert_eq!(graph(&store), folder.at_once());

    // Ranks that are not those of the last run, as after one that was stopped.
    for lost in ["MATCH (s:Symbol {name: 'names'}) SET s.community = -1;", ""] {
        mark();
        if lost.is_empty() {
            store.delete_record("graph", "ranked").unwrap();
        } else {
            store.raw(lost).unwrap();
        }
        folder.write(path, &format!("{more}# {lost}\n"));
        index(&store, &folder.root());
        assert!(!marked());
        assert_eq!(graph(&store), folder.at_once());
    }
}

/// The project gets another name, a second package or fewer files outside of its folders.
#[test]
fn a_file_that_did_not_change_is_in_the_service_that_a_first_run_gives_it() {
    let folder = Folder::new();
    folder.write("setup.py", "def install():\n    return 1\n");
    folder.write("api/app.py", "def app():\n    return 1\n");
    folder.write("web/app.ts", &functions(&["page"]));
    let store = Store::open(&folder.dir.path().join("graph.lbug")).unwrap();
    let mut runs = 0;
    let mut services = |root: &Path, service_depth: usize| {
        let options = IndexOptions {
            service_depth,
            ..IndexOptions::default()
        };
        index_repo(&store, root, &options).unwrap();
        runs += 1;
        let first = Store::open(&folder.dir.path().join(format!("first-{runs}.lbug"))).unwrap();
        index_repo(&first, root, &options).unwrap();
        let now = graph(&store);
        assert_eq!(now, graph(&first), "run {runs}");
        let services = now.nodes.into_iter().filter(|n| n.label == NodeLabel::Service);
        let mut services: Vec<_> = services.map(|n| (n.name, n.qualified_name)).collect();
        services.sort();
        services
    };
    let named = |name: &str, dir: &str| (name.to_string(), dir.to_string());
    assert_eq!(services(&folder.root(), 0), [named("work", "")]);
    let by_folder = [named("api", "api"), named("web", "web"), named("work", "")];
    assert_eq!(services(&folder.root(), 1), by_folder);

    let renamed = folder.dir.path().join("api");
    std::fs::rename(folder.root(), &renamed).unwrap();
    assert_eq!(services(&renamed, 1), [named("api", ""), named("web", "web")]);
    std::fs::remove_file(renamed.join("setup.py")).unwrap();
    assert_eq!(services(&renamed, 1), [named("api", "api"), named("web", "web")]);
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

/// A graph that is brought up to date by nothing but the check before an answer.
struct Followed {
    store: Store,
    fresh: Freshness,
}

impl Followed {
    fn new(folder: &mut Folder) -> Followed {
        Followed {
            store: folder.store(),
            fresh: Freshness::default(),
        }
    }

    /// The functions that an answer would know now. The graph must be the one of a first
    /// run, and the check after that must find nothing to do.
    fn functions(&mut self, folder: &mut Folder, when: &str) -> Vec<String> {
        let root = folder.root();
        let opts = IndexOptions::default();
        let mut check = || refresh_if_stale(&self.store, &root, &opts, &mut self.fresh, Duration::ZERO).unwrap();
        check();
        assert!(check().is_none(), "{when}: nothing changed since");
        let graph = graph(&self.store);
        assert_eq!(graph, folder.at_once(), "{when}");
        assert!(is_current(&self.store, &root).unwrap(), "{when}");
        let functions = graph.nodes.iter().filter(|n| n.kind == "function");
        let mut names: Vec<String> = functions.map(|n| n.name.clone()).collect();
        names.sort();
        names
    }
}

#[test]
fn a_file_that_git_tracks_is_followed_although_a_gitignore_names_it() {
    let mut folder = Folder::new();
    let text = "export function cn(a: string) {\n  return a;\n}\n";
    folder.write(".gitignore", "lib/\n");
    folder.write(
        "web/app.ts",
        "import { cn } from \"./lib/text\";\n\nexport function title() {\n  return cn(\"a\");\n}\n",
    );
    folder.write("web/lib/text.ts", text);
    folder.write("web/lib/own.ts", "export function own() {\n  return 1;\n}\n");
    folder.git(&["init", "-q"]);
    folder.git(&["add", "."]);
    folder.git(&["commit", "-q", "-m", "first"]);
    let mut graph = Followed::new(&mut folder);
    assert_eq!(graph.functions(&mut folder, "ignored"), ["title"]);

    folder.git(&["add", "--force", "web/lib/text.ts"]);
    assert_eq!(graph.functions(&mut folder, "added"), ["cn", "title"]);
    let title = vec![graph.store.find("title").unwrap()[0].id.clone()];
    let calls = graph.store.edges(&title, &[EdgeType::Calls], Direction::Out).unwrap();
    assert_eq!(calls[0].to, graph.store.find("cn").unwrap()[0].id);
    folder.git(&["commit", "-q", "-m", "second"]);
    assert_eq!(graph.functions(&mut folder, "committed"), ["cn", "title"]);

    folder.write("web/lib/text.ts", &format!("{text}{}", text.replace("cn", "cx")));
    assert_eq!(graph.functions(&mut folder, "changed"), ["cn", "cx", "title"]);
    folder.remove("web/lib/text.ts");
    assert_eq!(graph.functions(&mut folder, "deleted"), ["title"]);
    folder.git(&["checkout", "-q", "web/lib/text.ts"]);
    assert_eq!(graph.functions(&mut folder, "back"), ["cn", "title"]);
    folder.git(&["rm", "-q", "--cached", "web/lib/text.ts"]);
    assert_eq!(graph.functions(&mut folder, "taken out of git"), ["title"]);
}

/// Forbids or allows to open a file or a folder, as for one that belongs to another user.
#[cfg(unix)]
fn allow(path: &Path, is_allowed: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if is_allowed { 0o755 } else { 0o000 };
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn what_cannot_be_opened_is_not_in_the_graph_until_it_can() {
    for in_git in [false, true] {
        let mut folder = Folder::new();
        folder.write("shop/cart.py", "def total():\n    return tax()\n");
        folder.write("shop/tax.py", "def tax():\n    return 1\n");
        folder.write("data/seed.py", "def seed():\n    return 1\n");
        if in_git {
            folder.git(&["init", "-q"]);
            folder.git(&["add", "shop"]);
            folder.git(&["commit", "-q", "-m", "first"]);
        }
        let mut graph = Followed::new(&mut folder);
        assert_eq!(graph.functions(&mut folder, "at first"), ["seed", "tax", "total"]);
        let closed = [folder.root().join("data"), folder.root().join("shop/tax.py")];
        closed.iter().for_each(|path| allow(path, false));
        assert_eq!(graph.functions(&mut folder, "closed"), ["total"], "in git: {in_git}");
        folder.write(
            "shop/cart.py",
            "def total():\n    return 1\n\n\ndef clear():\n    return 0\n",
        );
        assert_eq!(
            graph.functions(&mut folder, "changed"),
            ["clear", "total"],
            "in git: {in_git}"
        );
        closed.iter().for_each(|path| allow(path, true));
        let all = ["clear", "seed", "tax", "total"];
        assert_eq!(graph.functions(&mut folder, "open again"), all, "in git: {in_git}");
    }
}

/// A file with one function for each name.
fn functions(names: &[&str]) -> String {
    let function = |name: &&str| format!("export function {name}() {{\n  return 1;\n}}\n");
    names.iter().map(function).collect()
}

/// Where some teams keep the code that their projects share.
#[test]
fn what_is_done_in_a_submodule_is_followed() {
    let mut folder = Folder::new();
    let place = folder.dir.path().to_path_buf();
    for (name, submodules) in [("deep", vec![]), ("gone", vec![]), ("shared", vec!["deep"])] {
        let dir = place.join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("index.ts"), functions(&[name])).unwrap();
        git(&dir, &["init", "-q"]);
        for submodule in submodules {
            git(&dir, &["submodule", "--quiet", "add", &format!("../{submodule}")]);
        }
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "first"]);
    }
    folder.write("app.ts", &functions(&["app"]));
    folder.git(&["init", "-q"]);
    for submodule in ["shared", "gone"] {
        folder.git(&["submodule", "--quiet", "add", &format!("../{submodule}")]);
    }
    folder.git(&["submodule", "--quiet", "update", "--init", "--recursive"]);
    folder.git(&["add", "."]);
    folder.git(&["commit", "-q", "-m", "first"]);
    // One that is not checked out.
    folder.git(&["submodule", "--quiet", "deinit", "--force", "gone"]);

    let mut graph = Followed::new(&mut folder);
    assert_eq!(graph.functions(&mut folder, "at first"), ["app", "deep", "shared"]);
    folder.write("shared/index.ts", &functions(&["shared", "tax"]));
    folder.write("shared/money.ts", &functions(&["cents"]));
    let all = ["app", "cents", "deep", "shared", "tax"];
    assert_eq!(graph.functions(&mut folder, "changed, and a new file"), all);
    folder.write("shared/deep/index.ts", &functions(&["deeper"]));
    std::fs::remove_file(folder.root().join("shared/money.ts")).unwrap();
    let all = ["app", "deeper", "shared", "tax"];
    assert_eq!(graph.functions(&mut folder, "further below, and deleted"), all);
    // Changed and committed before anybody looked: only the commit tells it.
    folder.write("shared/index.ts", &functions(&["shared", "fee"]));
    git(&folder.root().join("shared"), &["commit", "-q", "-a", "-m", "second"]);
    assert_eq!(
        graph.functions(&mut folder, "committed"),
        ["app", "deeper", "fee", "shared"]
    );
}

/// The usual `.gitignore` for Go names `go.work`, and `go` reads the file all the same.
#[test]
fn a_go_work_and_a_go_mod_that_a_gitignore_names_are_followed() {
    let mut folder = Folder::new();
    folder.write(".gitignore", "go.mod\ngo.work\n");
    folder.write("go.work", "go 1.22\n\nuse ./app\nuse ./tax\n");
    folder.write(
        "app/go.mod",
        "module example.com/app\n\nrequire example.com/tax v1.0.0\n",
    );
    folder.write(
        "app/cart.go",
        "package app\n\nimport \"example.com/tax\"\n\nfunc Total() { tax.Rate() }\n",
    );
    folder.write("tax/go.mod", "module example.com/tax\n");
    folder.write("tax/rate.go", "package tax\n\nfunc Rate() {}\n");
    folder.git(&["init", "-q"]);
    folder.git(&["add", "."]);
    folder.git(&["commit", "-q", "-m", "first"]);
    let mut graph = Followed::new(&mut folder);
    let mut call = |folder: &mut Folder, when: &str| {
        graph.functions(folder, when);
        let total = vec![graph.store.find("Total").unwrap()[0].id.clone()];
        let calls = graph.store.edges(&total, &[EdgeType::Calls], Direction::Out).unwrap();
        calls.first().map(|call| call.method.clone())
    };
    assert_eq!(call(&mut folder, "at first").as_deref(), Some("static"));
    folder.write("go.work", "go 1.22\n\nuse ./app\n");
    assert_eq!(
        call(&mut folder, "one module less in go.work").as_deref(),
        Some("inferred")
    );
    folder.remove("go.work");
    folder.write("app/go.mod", "module example.com/app\n");
    folder.write("tax/go.mod", "module example.com/taxes\n");
    assert_eq!(call(&mut folder, "a module with another name"), None);
    // One in the root that was not there.
    folder.write("go.work", "go 1.22\n\nuse ./app\nuse ./tax\n");
    folder.write("tax/go.mod", "module example.com/tax\n");
    assert_eq!(call(&mut folder, "all as it was").as_deref(), Some("static"));
}

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_and_an_ignore_file_that_git_ignores_are_followed() {
    let mut folder = Folder::new();
    folder.write(".gitignore", ".ignore\n.kept/\n");
    folder.write("app.ts", &functions(&["app"]));
    folder.write("old/old.ts", &functions(&["old"]));
    folder.write("old/.ignore", "*\n");
    folder.write(".kept/shared.ts", &functions(&["one"]));
    let shared = folder.root().join(".kept/shared.ts");
    std::os::unix::fs::symlink(&shared, folder.root().join("shared.ts")).unwrap();
    folder.git(&["init", "-q"]);
    folder.git(&["add", "."]);
    folder.git(&["commit", "-q", "-m", "first"]);
    let mut graph = Followed::new(&mut folder);
    assert_eq!(graph.functions(&mut folder, "at first"), ["app", "one"]);

    std::fs::write(&shared, functions(&["two"])).unwrap();
    assert_eq!(graph.functions(&mut folder, "behind the link"), ["app", "two"]);
    std::fs::remove_file(&shared).unwrap();
    assert_eq!(graph.functions(&mut folder, "a link to nothing"), ["app"]);
    std::fs::write(&shared, functions(&["three"])).unwrap();
    assert_eq!(graph.functions(&mut folder, "there again"), ["app", "three"]);

    folder.remove("old/.ignore");
    let all = ["app", "old", "three"];
    assert_eq!(graph.functions(&mut folder, "nothing is ignored"), all);
    folder.write(".ignore", "old.ts\n");
    assert_eq!(graph.functions(&mut folder, "a new one in the root"), ["app", "three"]);
    folder.remove(".ignore");
    let above = folder.dir.path().join(".ignore");
    std::fs::write(above, "old.ts\n").unwrap();
    assert_eq!(graph.functions(&mut folder, "one above the root"), ["app", "three"]);
}

/// `cp -p`, `rsync` and an unpacked archive keep the time of an older write.
#[test]
fn other_bytes_in_the_place_of_a_file_are_seen_whatever_its_time_says() {
    for in_git in [false, true] {
        let mut folder = Folder::new();
        folder.write("app.ts", &functions(&["one"]));
        if in_git {
            folder.git(&["init", "-q"]);
            folder.git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        }
        let mut graph = Followed::new(&mut folder);
        assert_eq!(graph.functions(&mut folder, "at first"), ["one"]);
        let file = folder.root().join("app.ts");
        let before = std::fs::metadata(&file).unwrap();
        folder.write("app.ts", &functions(&["two"]));
        let written = std::fs::File::options().write(true).open(&file).unwrap();
        written.set_modified(before.modified().unwrap()).unwrap();
        let now = std::fs::metadata(&file).unwrap();
        assert_eq!(
            (now.len(), now.modified().unwrap()),
            (before.len(), before.modified().unwrap())
        );
        assert_eq!(graph.functions(&mut folder, "replaced"), ["two"], "in git: {in_git}");
    }
}
