//! What the tools say of a name that several things have, and who uses a thing.
use argus_mcp::Server;
use argus_retrieve::IndexOptions;
use argus_store::Store;
use serde_json::{json, Value};
use std::time::Duration;

fn server(files: &[(&str, &str)]) -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let mut server = Server::new(Box::new(store), &root, IndexOptions::default());
    server.fresh_for = Duration::ZERO;
    server.listing_for = Duration::ZERO;
    (dir, server)
}

/// The answer of a tool without the line that names the commit.
fn ask(server: &mut Server, tool: &str, args: Value) -> String {
    let message =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    let mut out = Vec::new();
    server.serve(format!("{message}\n").as_bytes(), &mut out).unwrap();
    let answer: Value = serde_json::from_slice(&out).unwrap();
    let result = &answer["result"];
    assert_eq!(result["isError"], false, "{tool}: {result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    let is_commit = |l: &str| l.starts_with("commit ");
    let lines = text.lines().filter(|l| !is_commit(l));
    lines.map(|l| format!("{l}\n")).collect()
}

fn impact(server: &mut Server, target: &str) -> String {
    ask(server, "analyze_change_impact", json!({ "target": target }))
}

fn flow(server: &mut Server, symbol: &str) -> String {
    ask(server, "trace_execution_flow", json!({ "symbol": symbol }))
}

fn source(server: &mut Server, name: &str) -> String {
    ask(server, "get_relevant_source", json!({ "symbols": [name] }))
}

fn dependencies(server: &mut Server, target: &str) -> String {
    ask(server, "find_dependencies", json!({ "target": target }))
}

fn search(server: &mut Server, query: &str) -> String {
    ask(server, "search_symbols", json!({ "query": query }))
}

const CART: &str = "\
class Cart:
    def total(self):
        return rounded(1)


def rounded(value):
    return round(value, 2)
";
const INVOICE: &str = "\
class Invoice:
    def total(self):
        return 2
";
const CHECKOUT: &str = "\
from shop.cart import Cart


def check_out():
    return Cart().total()
";
const MAIL: &str = "\
from shop.invoice import Invoice


def send_invoice():
    return Invoice().total()


def remind():
    return Invoice().total()
";
/// A fake with the method of the same name.
const TEST: &str = "\
class FakeCart:
    def total(self):
        return 0


def test_total():
    assert FakeCart().total() == 0
";

#[test]
fn a_name_of_two_things_gets_an_answer_for_each() {
    let (_dir, mut server) = server(&[
        ("shop/cart.py", CART),
        ("shop/invoice.py", INVOICE),
        ("shop/checkout.py", CHECKOUT),
        ("shop/mail.py", MAIL),
        ("shop/reminders.py", MAIL),
        ("tests/test_cart.py", TEST),
    ]);
    assert_eq!(
        impact(&mut server, "total"),
        "`total` names 2 things, each is answered on its own. 1 more in tests are left out.\n\
         # Impact of changing shop/invoice.py: Invoice.total\n\
         4 symbol(s) affected in 3 file(s), 1 service(s); 0 test(s).\n\
         ## Affected code (4)\n\
         hop 1 shop/mail.py: remind 8-9 at 9, send_invoice 4-5 at 5\n\
         hop 1 shop/reminders.py: remind 8-9 at 9, send_invoice 4-5 at 5\n\
         services: shop\n\
         # Impact of changing shop/cart.py: Cart.total\n\
         1 symbol(s) affected in 2 file(s), 1 service(s); 0 test(s).\n\
         ## Affected code (1)\n\
         hop 1 shop/checkout.py: check_out 4-5 at 5\n\
         services: shop\n"
    );
    assert_eq!(
        flow(&mut server, "total"),
        "`total` names 2 things, each is answered on its own. 1 more in tests are left out.\n\
         # Flow: what runs after shop/invoice.py:2-3  method Invoice.total\n\
         No steps found in the graph.\n\
         # Flow: what runs after shop/cart.py:2-3  method Cart.total\n\
         hop 1 shop/cart.py: rounded 6-7 at 3\n"
    );
    assert_eq!(
        source(&mut server, "total"),
        "shop/invoice.py:2-3  method shop.invoice.Invoice.total\n\
         used by 2 files (shop/mail.py, shop/reminders.py)\n\
         ```\ndef total(self):\n        return 2\n```\n\
         shop/cart.py:2-3  method shop.cart.Cart.total\n\
         used by 1 file (shop/checkout.py)\n\
         ```\ndef total(self):\n        return rounded(1)\n```\n\
         1 more called `total` in tests are left out.\n"
    );
    let text = dependencies(&mut server, "total");
    assert!(
        text.starts_with("`total` names 2 things, each is answered on its own. 1 more in tests are left out.\n# Dependencies of shop/invoice.py:2-3")
            && text.contains("\n# Dependencies of shop/cart.py:2-3"),
        "{text}"
    );
    // Asked for one of them, the other is not in the answer. The last one is the title of an answer.
    for one in [
        "Cart.total",
        "shop/cart.py::total",
        "shop/cart.py::Cart.total",
        "shop/cart.py: Cart.total",
    ] {
        let text = impact(&mut server, one);
        assert!(
            text.starts_with("# Impact of changing shop/cart.py: Cart.total\n1 symbol(s) affected"),
            "{one}: {text}"
        );
    }
    // Two that are listed on purpose are one change.
    let text = ask(
        &mut server,
        "analyze_change_impact",
        json!({ "targets": ["Cart.total", "Invoice.total"] }),
    );
    assert!(
        text.contains("\n5 symbol(s) affected in 5 file(s)") && !text.contains("names 2 things"),
        "{text}"
    );
    // A name that only tests have is answered.
    let text = impact(&mut server, "FakeCart");
    assert!(text.contains("tests/test_cart.py: FakeCart\n"), "{text}");
}

#[test]
fn of_many_things_with_one_name_each_gets_a_line_that_can_be_asked_for() {
    let module = |n: usize| {
        let users: String = (0..n)
            .map(|i| format!("\n\ndef use_{i}():\n    return Shelf{n:02}().close_it()\n"))
            .collect();
        format!("class Shelf{n:02}:\n    def close_it(self):\n        return {n}\n{users}")
    };
    let user = |n: usize| {
        format!("from shop.shelf_{n:02} import Shelf{n:02}\n\n\ndef tidy():\n    Shelf{n:02}().close_it()\n")
    };
    let mut files: Vec<(String, String)> = (1..=4).map(|n| (format!("shop/shelf_{n:02}.py"), module(n))).collect();
    files.push(("shop/tidy.py".to_string(), user(3)));
    files.push(("shop/tidy_too.py".to_string(), user(3)));
    files.push(("shop/clean.py".to_string(), user(2)));
    let listed = |files: &[(String, String)]| {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        server(&files)
    };
    let (_dir, mut server) = listed(&files);
    let rows = "\
- `Shelf03.close_it`  shop/shelf_03.py:2  used by 2 files
- `Shelf02.close_it`  shop/shelf_02.py:2  used by 1 file
- `Shelf01.close_it`  shop/shelf_01.py:2  used in its own file
- `Shelf04.close_it`  shop/shelf_04.py:2  used in its own file
";
    let list = format!("`close_it` names 4 things. Ask again with one of them.\n{rows}");
    assert_eq!(impact(&mut server, "close_it"), list);
    assert_eq!(flow(&mut server, "close_it"), list);
    // Who uses the first ones is told, and the others stand apart from that.
    let text = dependencies(&mut server, "close_it");
    let headings: Vec<&str> = text.lines().filter(|l| l.starts_with('#')).collect();
    assert_eq!(
        headings,
        [
            "# Dependencies of shop/shelf_03.py:2-3  method Shelf03.close_it  def close_it(self)",
            "## Used by (5)",
            "# Dependencies of shop/shelf_02.py:2-3  method Shelf02.close_it  def close_it(self)",
            "## Used by (3)",
            "# Dependencies of shop/shelf_01.py:2-3  method Shelf01.close_it  def close_it(self)",
            "## Used by (1)",
            "# `close_it` names 4 things; the 3 with the most users are shown. The others:",
        ]
    );
    assert!(
        text.ends_with(":\n- `Shelf04.close_it`  shop/shelf_04.py:2  used in its own file\n"),
        "{text}"
    );
    let text = impact(&mut server, "Shelf02.close_it");
    assert!(
        text.starts_with("# Impact of changing shop/shelf_02.py: Shelf02.close_it\n"),
        "{text}"
    );

    files.extend((5..=20).map(|n| {
        (
            format!("shop/shelf_{n:02}.py"),
            module(0).replace("00", &format!("{n:02}")),
        )
    }));
    let (_dir, mut server) = listed(&files);
    let text = impact(&mut server, "close_it");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 14, "{text}");
    assert_eq!(lines[0], "`close_it` names 20 things. Ask again with one of them.");
    assert_eq!(
        lines[12],
        "- `Shelf12.close_it`  shop/shelf_12.py:2  the graph knows no user"
    );
    assert_eq!(lines[13], "8 more are not listed; search_symbols finds them.");
    // The source of the most used ones is given, and the others are named.
    let text = source(&mut server, "close_it");
    let headings: Vec<&str> = text.lines().filter(|l| l.contains("  method ")).collect();
    assert_eq!(
        headings,
        [
            "shop/shelf_03.py:2-3  method shop.shelf_03.Shelf03.close_it",
            "shop/shelf_02.py:2-3  method shop.shelf_02.Shelf02.close_it",
            "shop/shelf_01.py:2-3  method shop.shelf_01.Shelf01.close_it",
            "shop/shelf_04.py:2-3  method shop.shelf_04.Shelf04.close_it",
        ]
    );
    assert!(
        text.contains("```\n`close_it` names 20 things; the 4 with the most users are shown. The others:\n- `Shelf05.close_it`  shop/shelf_05.py:2  the graph knows no user\n"),
        "{text}"
    );
}

/// `wipe` of five classes, and two calls of it on an object of unknown type.
#[test]
fn what_all_things_of_a_list_share_is_told_once_behind_it() {
    let shelf = |n: usize| format!("class Shelf{n}:\n    def wipe(self):\n        return {n}\n");
    let shelves: Vec<(String, String)> = (1..=5).map(|n| (format!("shop/shelf_{n}.py"), shelf(n))).collect();
    let mut files: Vec<(&str, &str)> = shelves
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    files.push((
        "shop/app.py",
        "def first(tool):\n    tool.wipe()\n\n\ndef second(tool):\n    tool.wipe()\n",
    ));
    files.push(("docs/shelves.md", "# Shelves\n\n## wipe\n\nTakes all off.\n"));
    let (_dir, mut server) = server(&files);
    let row = |n: usize| format!("- `Shelf{n}.wipe`  shop/shelf_{n}.py:2  the graph knows no user\n");
    let rows = |from: usize| (from..=5).map(row).collect::<String>();
    let behind = "2 calls of `wipe` have no known target: each may be a call of one of these.\n";
    let list = format!(
        "`wipe` names 5 things. Ask again with one of them. 1 part of a document (a heading, a key) has this name too.\n\
         {}{behind}",
        rows(1)
    );
    assert_eq!(impact(&mut server, "wipe"), list);
    assert_eq!(flow(&mut server, "wipe"), list);
    // The first three are answered, and the list is of the other two.
    let text = dependencies(&mut server, "wipe");
    assert!(
        text.contains(&format!("are shown. The others:\n{}{behind}", rows(4))),
        "{text}"
    );
    // Of the heading no users are told.
    let found = search(&mut server, "wipe");
    let rows: Vec<&str> = found.lines().collect();
    assert_eq!(
        rows[..2],
        [
            "section docs.shelves.shelves.md.wipe  docs/shelves.md:3-5",
            "method shop.shelf_1.Shelf1.wipe  shop/shelf_1.py:2-3  the graph knows no user",
        ]
    );
    assert_eq!(rows.last(), Some(&behind.trim_end()), "{found}");
    assert_eq!(found.matches("known target").count(), 1, "{found}");
    // A call can mean only one thing here, and nothing is left to be told.
    let (_dir, mut server) = self::server(&files[4..]);
    assert_eq!(
        search(&mut server, "wipe").lines().nth(1),
        Some("method shop.shelf_5.Shelf5.wipe  shop/shelf_5.py:2-3  perhaps used by 1 file")
    );
}

#[test]
fn what_does_not_fit_is_asked_for_by_the_name_of_the_one() {
    let callers = |class: &str| {
        let calls: String = (0..80)
            .map(|i| format!("\n\ndef close_the_{class}_of_customer_{i}():\n    return {class}().total()\n"))
            .collect();
        format!("class {class}:\n    def total(self):\n        return 1\n{calls}")
    };
    let (_dir, mut server) = server(&[("shop/cart.py", &callers("Cart")), ("shop/till.py", &callers("Till"))]);
    let text = impact(&mut server, "total");
    assert_eq!(text.matches(" not shown").count(), 2, "{text}");
    assert_eq!(
        text.matches("Ask for this one alone to see more.\n").count(),
        2,
        "{text}"
    );
    assert!(!text.contains("Ask with a budget"), "{text}");
    let text = impact(&mut server, "Cart.total");
    assert!(
        text.contains("close_the_Cart_of_customer_79") && !text.contains(" not shown"),
        "{text}"
    );
}

#[test]
fn a_target_that_was_typed_wrong_gets_the_close_ones_of_its_kind() {
    let (_dir, mut server) = server(&[
        ("db/1.sql", "CREATE TABLE memory_units (id BIGINT);\n"),
        ("shop/tables.py", "TABLES = 1\n\n\ndef table_memory():\n    return TABLES\n"),
        (
            "shop/api.py",
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/v1/shops\")\ndef shops():\n    return []\n",
        ),
    ]);
    for (target, similar) in [
        ("table memory_unit", "; similar: table memory_units\n"),
        ("GET /v1/shop", "; similar: endpoint GET /v1/shops\n"),
        ("table invoices", "; search_symbols finds a name from part of it.\n"),
    ] {
        let text = server.call("find_dependencies", &json!({ "target": target })).unwrap();
        assert!(text.ends_with(&format!(" is called `{target}`{similar}")), "{text}");
    }
}

#[test]
fn a_long_section_of_the_overview_hides_no_other() {
    let endpoints = (0..80).map(|i| format!("\n\n@app.get(\"/things/{i}\")\ndef thing_{i}():\n    return {i}\n"));
    let api = format!(
        "from fastapi import FastAPI\n\napp = FastAPI()\n{}",
        endpoints.collect::<String>()
    );
    let tables: String = (10..40)
        .map(|i| format!("CREATE TABLE shelf_{i} (id INTEGER);\n"))
        .collect();
    let load = |i: usize, by: &str| {
        format!("\n\ndef load_shelf_{i}_{by}(db):\n    return db.execute(\"SELECT id FROM shelf_{i}\")\n")
    };
    let loads: String = (10..40)
        .flat_map(|i| ["for_a_customer", "for_a_dealer"].map(|by| load(i, by)))
        .collect();
    let loads = loads + &load(31, "for_all");
    let (_dir, mut server) = server(&[
        ("shop/api.py", &api),
        ("db/1.sql", &tables),
        ("shop/shelves.py", &loads),
    ]);
    let mut asked = |budget: usize| ask(&mut server, "get_architecture_context", json!({ "budget": budget }));
    let text = asked(900);
    assert!(
        text.starts_with("# Architecture\n\n## Tables (30), the most used first\nshelf_31, shelf_10, shelf_11, "),
        "{text}"
    );
    for part in [
        ", shelf_39\n- shelf_31  read by load_shelf_31_for_a_customer, load_shelf_31_for_a_dealer, load_shelf_31_for_all\n",
        "\n## Services\n- db: depends on nothing; used by nothing\n",
        "\n## Endpoints (80), the most used first\nGET /things/0, GET /things/1, ",
        " more\n\n# Repository map",
        "\nNot all of it is shown. Ask with a budget of about ",
        " tokens to see all. With the name of a service as `service` it is about that one only.\n",
    ] {
        assert!(text.contains(part), "{part}\n---\n{text}");
    }
    let (_, budget) = text.split_once("with a budget of about ").unwrap();
    let whole = asked(budget.split_once(' ').unwrap().0.parse().unwrap());
    assert!(
        whole.contains("\n- GET /things/79  handled by shop.api.thing_79\n"),
        "{whole}"
    );
    assert!(
        whole.contains("\n- shelf_39  read by shop.shelves.load_shelf_39_") && !whole.contains("Not all of it"),
        "{whole}"
    );
}

#[test]
fn the_budget_that_an_answer_names_shows_all_of_it() {
    let calls: String = (0..80)
        .map(|i| format!("\n\ndef close_the_cart_of_customer_{i}():\n    return Cart().total()\n"))
        .collect();
    let cart =
        format!("class Cart:\n    def total(self):\n        return tax(1)\n\n\ndef tax(n):\n    return n\n{calls}");
    let (_dir, mut server) = server(&[("shop/cart.py", &cart)]);
    // The flow is told both ways, and each way has a half of the budget.
    for (tool, named) in [
        ("analyze_change_impact", "target"),
        ("find_dependencies", "target"),
        ("trace_execution_flow", "symbol"),
    ] {
        let mut asked = |budget: usize| {
            let args = json!({ (named): "Cart.total", "direction": "both", "budget": budget });
            ask(&mut server, tool, args)
        };
        let small = asked(300);
        let named = small.split_once(" not shown").and_then(|(_, rest)| {
            let (_, rest) = rest.split_once("Ask with a budget of about ")?;
            rest.split_once(" tokens to see all.")?.0.parse().ok()
        });
        let budget: usize = named.unwrap_or_else(|| panic!("{tool}: {small}"));
        assert!((500..5000).contains(&budget), "{tool}: {budget}");
        assert!(!asked(budget).contains(" not shown"), "{tool}: {budget}");
        assert!(asked(budget * 2 / 3).contains(" not shown"), "{tool}: {budget}");
    }
}

#[test]
fn the_most_used_thing_gets_the_room_that_the_others_leave() {
    let calls: String = (0..40)
        .map(|i| format!("\n\ndef close_the_cart_of_customer_{i}():\n    return Cart().total()\n"))
        .collect();
    let cart = format!("class Cart:\n    def total(self):\n        return 1\n{calls}");
    let (_dir, mut server) = server(&[("shop/cart.py", &cart), ("shop/invoice.py", INVOICE)]);
    let mut asked = |target: &str, budget: usize| {
        let args = json!({ "target": target, "budget": budget });
        ask(&mut server, "analyze_change_impact", args)
    };
    let alone = asked("Cart.total", 1500);
    assert!(
        alone.contains("close_the_cart_of_customer_39") && !alone.contains(" not shown"),
        "{alone}"
    );
    // It needs more than the half of this budget, and `Invoice.total` nearly nothing.
    let both = asked("total", 900);
    assert!(asked("Cart.total", 450).contains(" not shown"));
    assert!(both.contains(&alone), "{both}");
    let titles: Vec<&str> = both.lines().filter(|l| l.starts_with("# ")).collect();
    assert_eq!(
        titles,
        [
            "# Impact of changing shop/cart.py: Cart.total",
            "# Impact of changing shop/invoice.py: Invoice.total",
        ]
    );
}

#[test]
fn the_code_of_a_name_comes_before_the_headings_and_keys_that_have_it() {
    let heading = "# Guide\n\n## Tenants\n\nWhat it does.\n";
    let files = [
        ("shop/tenants.py", "class Tenants:\n    pass\n"),
        (
            "shop/app.py",
            "from shop.tenants import Tenants\n\n\ndef start():\n    return Tenants()\n",
        ),
        ("docs/a.md", heading),
        ("docs/b.md", heading),
        ("settings.json", "{\n  \"Tenants\": {\n    \"most\": 3\n  }\n}\n"),
        ("docs/c.md", "# Shipping\n\nBy train.\n"),
        ("docs/d.md", "# Shipping\n\nBy ship.\n"),
    ];
    let (_dir, mut server) = server(&files);
    assert_eq!(
        impact(&mut server, "Tenants"),
        "`Tenants` names one thing outside documents. 3 parts of documents (a heading, a key) have this name too.\n\
         # Impact of changing shop/tenants.py: Tenants\n\
         1 symbol(s) affected in 2 file(s), 1 service(s); 0 test(s).\n\
         ## Affected code (1)\n\
         hop 1 shop/app.py: start 4-5 at 5\n\
         services: shop\n"
    );
    assert_eq!(
        source(&mut server, "Tenants"),
        "shop/tenants.py:1-2  class shop.tenants.Tenants\n\
         used by 1 file (shop/app.py)\n\
         ```\nclass Tenants:\n    pass\n```\n\
         3 parts of documents (a heading, a key) have the name `Tenants` too.\n"
    );
    // A name that only documents have is told as before.
    let text = source(&mut server, "Shipping");
    assert!(text.contains("By train.") && text.contains("By ship."), "{text}");
    assert!(!text.contains("parts of documents"), "{text}");
}

const ORDERS: &str = "\
def orders(db):
    return db.execute(\"SELECT id FROM orders\").fetchall()


def show(db):
    return orders(db)


def add(db):
    db.execute(\"INSERT INTO orders (id) VALUES (1)\")
";
const TABLE: &str = "CREATE TABLE orders (\n  id INT PRIMARY KEY\n);\n";

#[test]
fn a_table_or_a_service_of_the_name_is_one_of_the_things_and_stands_first() {
    let heading = "# orders\n\nHow they are kept.\n";
    let mut files = vec![
        ("db/1.sql", TABLE),
        ("shop/app.py", ORDERS),
        ("docs/a.md", heading),
        ("mail/run.py", "def mail():\n    return 1\n"),
    ];
    let (_dir, mut server) = server(&files);
    assert_eq!(
        impact(&mut server, "orders"),
        "`orders` names 2 things, each is answered on its own. 1 part of a document (a heading, a key) has this name too.\n\
         # Impact of changing table orders\n\
         3 symbol(s) affected in 1 file(s), 2 service(s); 0 test(s).\n\
         ## Affected code (3)\n\
         hop 1 shop/app.py: add 9-10 at 10, orders 1-2 at 2\n\
         hop 2 shop/app.py: show 5-6\n\
         services: db, shop\n\
         # Impact of changing shop/app.py: orders\n\
         1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).\n\
         ## Affected code (1)\n\
         hop 1 shop/app.py: show 5-6 at 6\n\
         services: shop\n"
    );
    // A table has no source: it is told behind that of the function.
    assert_eq!(
        source(&mut server, "orders"),
        "shop/app.py:1-2  function shop.app.orders\n\
         used in its own file\n\
         ```\ndef orders(db):\n    return db.execute(\"SELECT id FROM orders\").fetchall()\n```\n\
         Also called `orders`: `table orders`  db/1.sql:1  written by 1 file, read by 1 file\n\
         1 part of a document (a heading, a key) has the name `orders` too.\n"
    );
    assert_eq!(
        source(&mut server, "table orders"),
        "`table orders` is not a symbol; give a file and line range instead.\n\
         `table orders`  db/1.sql:1  written by 1 file, read by 1 file\n"
    );
    let titles = |text: &str| -> Vec<String> {
        let titles = text.lines().filter(|l| l.starts_with("# ") || l.starts_with('`'));
        titles.map(str::to_string).collect()
    };
    assert_eq!(
        titles(&dependencies(&mut server, "mail")),
        [
            "`mail` names 2 things, each is answered on its own.",
            "# Dependencies of service mail",
            "# Dependencies of mail/run.py:1-2  function mail  def mail()",
        ]
    );
    // The source of a test is shown when nothing else has the name of the table.
    let only_a_test = [
        ("db/1.sql", TABLE),
        (
            "tests/test_shop.py",
            "def orders():\n    return []\n\n\ndef test_it():\n    assert orders() == []\n",
        ),
    ];
    let (_shop, mut shop) = self::server(&only_a_test);
    assert_eq!(
        source(&mut shop, "orders"),
        "tests/test_shop.py:1-2  function tests.test_shop.orders\n\
         ```\ndef orders():\n    return []\n```\n\
         Also called `orders`: `table orders`  db/1.sql:1  the graph knows no code that uses it\n"
    );
    // No flow starts at a service.
    assert_eq!(
        titles(&flow(&mut server, "mail")),
        ["# Flow: what runs after mail/run.py:1-2  function mail"]
    );
    // Asked for with its kind, the table alone is meant, and `Cart.orders` is none of it.
    assert_eq!(
        titles(&impact(&mut server, "table orders")),
        ["# Impact of changing table orders"]
    );

    let cart = "class Cart:\n    def orders(self):\n        return 1\n";
    let more = ["a", "b", "c"].map(|shop| format!("{shop}/cart.py"));
    files.extend(more.iter().map(|path| (path.as_str(), cart)));
    let (_dir, mut server) = self::server(&files);
    assert_eq!(
        impact(&mut server, "orders"),
        "`orders` names 5 things. Ask again with one of them. 1 part of a document (a heading, a key) has this name too.\n\
         - `table orders`  db/1.sql:1  written by 1 file, read by 1 file\n\
         - `shop/app.py::orders`  shop/app.py:1  used in its own file\n\
         - `a/cart.py::Cart.orders`  a/cart.py:2  the graph knows no user\n\
         - `b/cart.py::Cart.orders`  b/cart.py:2  the graph knows no user\n\
         - `c/cart.py::Cart.orders`  c/cart.py:2  the graph knows no user\n"
    );
    let text = impact(&mut server, "Cart.orders");
    assert!(
        text.starts_with("`Cart.orders` names 3 things, each") && !text.contains("table orders"),
        "{text}"
    );
}

/// A project with a schema for each database that it can work with: a line of code means one of
/// the tables, and does not say which.
#[test]
fn tables_of_one_name_in_two_schemas_are_told_as_one_and_each_user_once() {
    let mut files = vec![
        ("db/mysql/schema.sql", TABLE),
        ("db/postgres/schema.sql", TABLE),
        ("shop/app.py", ORDERS),
    ];
    let (_dir, mut server) = server(&files);
    let table = "# Dependencies of table orders\n\
         2 schemas have a table `orders`: db/mysql/schema.sql:1, db/postgres/schema.sql:1. This is about all of them.\n\
         ## Read by (1)\n\
         READS_FROM shop/app.py [inferred 0.50]: orders 1-2 at 2\n\
         ## Written by (1)\n\
         WRITES_TO shop/app.py [inferred 0.50]: add 9-10 at 10\n";
    assert_eq!(dependencies(&mut server, "table orders"), table);
    let text = dependencies(&mut server, "orders");
    assert!(
        text.contains(table) && text.contains("# Dependencies of shop/app.py:1-2  function orders"),
        "{text}"
    );
    let all =
        "2 schemas have a table `orders`: db/mysql/schema.sql:1, db/postgres/schema.sql:1. This is about all of them.";
    let text = impact(&mut server, "table orders");
    assert!(
        text.starts_with(&format!(
            "# Impact of changing table orders\n{all}\n3 symbol(s) affected"
        )),
        "{text}"
    );
    assert_eq!(
        flow(&mut server, "table orders"),
        format!(
            "note: `orders` is a table, where a flow ends; this is what leads to it.\n\
             # Flow: what leads to table orders\n{all}\n\
             hop 1 shop/app.py [inferred 0.50]: add 9-10 at 10, orders 1-2 at 2\n\
             hop 2 shop/app.py [inferred 0.50]: show 5-6 at 6\n"
        )
    );
    // Each stands where it is written, and a table of another name is none of them.
    let rows = search(&mut server, "orders");
    assert!(
        rows.contains("table orders  db/mysql/schema.sql:1") && rows.contains("table orders  db/postgres/schema.sql:1"),
        "{rows}"
    );
    let cart = "class Cart:\n    def orders(self):\n        return 1\n";
    files.extend([("a/cart.py", cart), ("b/cart.py", cart)]);
    files[1] = (
        "db/postgres/schema.sql",
        "CREATE TABLE orders (id INT);\nCREATE TABLE old_orders (id INT);\n",
    );
    let (_dir, mut server) = self::server(&files);
    let text = impact(&mut server, "orders");
    let line = "- `table orders`  db/mysql/schema.sql:1 and in 1 more schema  perhaps written by 1 file, perhaps read by 1 file\n";
    assert!(
        text.starts_with("`orders` names 4 things. ") && text.contains(line),
        "{text}"
    );
    let text = dependencies(&mut server, "table old_orders");
    assert_eq!(text, "# Dependencies of table old_orders\nNo edges in the graph.\n");
}

#[test]
fn a_node_label_is_found_without_its_colon_and_does_not_stand_before_a_class() {
    let queries = "\
def add(tx):
    tx.run(\"CREATE (p:Person {name: $name})\")


def all_of(tx):
    return tx.run(\"MATCH (p:Person)-[:KNOWS]->(q:Person) RETURN p.name\")
";
    let mut files = vec![("shop/people.py", queries)];
    let (_dir, mut server) = server(&files);
    for asked in ["Person", ":Person", "table :Person"] {
        let text = impact(&mut server, asked);
        assert!(
            text.starts_with("# Impact of changing table :Person\n2 symbol(s) affected"),
            "{asked}: {text}"
        );
    }
    let text = impact(&mut server, "KNOWS");
    assert!(text.starts_with("# Impact of changing table [:KNOWS]\n"), "{text}");
    assert!(impact(&mut server, "person").starts_with("Nothing in the graph of "));

    files.push(("shop/model.py", "class Person:\n    pass\n"));
    let (_dir, mut server) = self::server(&files);
    let text = impact(&mut server, "Person");
    assert!(
        text.starts_with("# Impact of changing shop/model.py: Person\n"),
        "{text}"
    );
}

#[test]
fn a_search_finds_tables_labels_and_services_by_their_name_and_by_a_word_of_it() {
    let model = "from dataclasses import dataclass\n\n\n@dataclass\nclass Cart:\n    order_items: int\n";
    let people = "def add(tx):\n    tx.run(\"CREATE (p:Person {name: $name})\")\n";
    let more = "CREATE TABLE order_items (id INT);\nCREATE TABLE borders (id INT);\n";
    let (_dir, mut server) = server(&[
        ("db/1.sql", TABLE),
        ("db/2.sql", more),
        ("shop/app.py", ORDERS),
        ("shop/model.py", model),
        ("shop/people.py", people),
    ]);
    let mut first = |query: &str, rows: usize| -> Vec<String> {
        let text = ask(&mut server, "search_symbols", json!({ "query": query }));
        text.lines().take(rows).map(str::to_string).collect()
    };
    let orders = "table orders  db/1.sql:1  written by 1 file, read by 1 file";
    let of_orders = "function shop.app.orders  shop/app.py:1-2  used in its own file";
    let items = "table order_items  db/2.sql:1  the graph knows no code that uses it";
    assert_eq!(first("orders", 2), [orders, of_orders]);
    assert_eq!(first("table orders", 1), [orders]);
    // The table comes before the field of its name.
    assert_eq!(
        first("order_items", 2),
        [items, "order_items, a field of class Cart  shop/model.py:6"]
    );
    // A word of the name is enough, a part of a word is not: `borders` is no order.
    assert_eq!(first("items", 1), [items]);
    assert_eq!(first("order", 3)[..2], [orders, items]);
    assert!(first("order", 20).iter().all(|row| !row.starts_with("table borders")));
    let person = "table :Person  perhaps written by 1 file";
    assert_eq!(
        (first("Person", 1), first(":Person", 1)),
        (vec![person.to_string()], vec![person.to_string()])
    );
    assert_eq!(
        first("shop", 1),
        ["service shop  shop/  the graph knows no service that uses it"]
    );
}

const BUTTON: &str = "\
export interface ButtonProps {
  label: string;
}

export function Button({ label }: ButtonProps) {
  return <button>{label}</button>;
}
";

#[test]
fn a_component_and_its_file_of_one_name_are_one_thing() {
    let page =
        "import { Button } from './Button';\n\nexport function Cart() {\n  return <Button label=\"pay\" />;\n}\n";
    let (_dir, mut server) = server(&[
        ("src/Button.tsx", BUTTON),
        ("src/Cart.tsx", page),
        ("src/index.ts", "export * from './Button';\n"),
    ]);
    let text = flow(&mut server, "Button");
    assert!(
        text.starts_with("# Flow: what runs after src/Button.tsx:5-7  function Button\n"),
        "{text}"
    );
    let text = impact(&mut server, "Button");
    assert!(
        text.starts_with("# Impact of changing src/Button.tsx, Button\n")
            && text.contains("hop 1 src/Cart.tsx: Cart 3-5 at 4 (Button)\n")
            && text.contains("hop 1: src/index.ts\n"),
        "{text}"
    );
    // The file is small, so its whole text is given once, with the props.
    assert_eq!(
        source(&mut server, "Button"),
        format!(
            "src/Button.tsx:1-8  module src.Button\nused by 2 files (src/Cart.tsx, src/index.ts)\n```\n{BUTTON}```\n"
        )
    );
    let text = dependencies(&mut server, "Button");
    assert!(
        text.starts_with("# Dependencies of src/Button.tsx:1-8  module src.Button\n"),
        "{text}"
    );
    assert_eq!(text.matches("# Dependencies").count(), 1, "{text}");
}

#[test]
fn a_component_in_a_large_file_of_its_name_is_shown_without_the_rest_of_the_file() {
    let more: String = (0..70).map(|n| format!("export const width{n} = {n};\n")).collect();
    let (_dir, mut server) = server(&[("src/Button.tsx", &format!("{BUTTON}\n{more}"))]);
    let text = source(&mut server, "Button");
    assert!(
        text.starts_with("src/Button.tsx:5-7  function src.Button.Button\n"),
        "{text}"
    );
    assert!(!text.contains("width1"), "{text}");
}

#[test]
fn a_class_and_its_constructor_are_one_thing_as_are_a_constant_and_its_type() {
    let (_dir, mut server) = server(&[
        (
            "shop/Cart.java",
            "package shop;\n\nclass Cart {\n    Cart(int lines) {\n    }\n\n    int total() {\n        return 1;\n    }\n}\n",
        ),
        (
            "shop/Till.java",
            "package shop;\n\nclass Till {\n    int open() {\n        return new Cart(3).total();\n    }\n}\n",
        ),
        (
            "src/order.ts",
            "import { z } from 'zod';\n\nexport const Order = z.object({ id: z.string() });\nexport type Order = z.infer<typeof Order>;\n",
        ),
        (
            "src/api.ts",
            "import { Order } from './order';\n\nexport function read(text: string): Order {\n  return Order.parse(text);\n}\n",
        ),
    ]);
    let text = impact(&mut server, "Cart");
    assert!(
        text.starts_with("# Impact of changing shop/Cart.java, Cart\n1 symbol(s) affected")
            && text.contains("Till.open"),
        "{text}"
    );
    let text = impact(&mut server, "Order");
    assert!(
        text.starts_with("# Impact of changing src/order.ts: Order\n") && text.contains("src/api.ts: read"),
        "{text}"
    );
}

#[test]
fn a_search_says_who_uses_each_hit_and_puts_tests_last() {
    let (_dir, mut server) = server(&[
        ("a_tests/test_cart.py", "from shop.cart import rounded\n\n\ndef test_rounded():\n    assert rounded(1) == 1\n\n\ndef total():\n    return 3\n"),
        ("shop/cart.py", CART),
        ("shop/checkout.py", CHECKOUT),
        ("shop/money.py", "def total_due(cart):\n    return cart.lines\n"),
        ("shop/routes.py", "from fastapi import APIRouter\n\nrouter = APIRouter()\n\n\n@router.get(\"/total\")\ndef total_now():\n    return 1\n"),
    ]);
    assert_eq!(
        search(&mut server, "total"),
        "method shop.cart.Cart.total  shop/cart.py:2-3  used by 1 file\n\
         function a_tests.test_cart.total  a_tests/test_cart.py:8-9  [test]\n\
         function shop.money.total_due  shop/money.py:1-2  the graph knows no user\n\
         function shop.routes.total_now  shop/routes.py:6-8  handles `GET /total`\n"
    );
    let text = search(&mut server, "rounded");
    assert!(
        text.starts_with("function shop.cart.rounded  shop/cart.py:6-7  used in its own file and by tests in 1 file\n"),
        "{text}"
    );
}

#[test]
fn a_change_of_a_thing_without_a_user_names_the_lines_with_its_name() {
    let (_dir, mut server) = server(&[
        ("shop/labels.py", "def shipping_label(order):\n    return order\n\n\ndef box_label(order):\n    return order\n\n\ndef id_of(order):\n    return order\n"),
        ("shop/other.py", "def shipping_label(order, copies):\n    return shipping_label(order, copies - 1)\n"),
        ("templates/order.html", "<p>{% shipping_label order %}</p>\n<p>{{ my_shipping_label_text }}</p>\n"),
        ("jobs.yaml", "print:\n  run: shop.labels:shipping_label\n"),
        ("tests/test_labels.py", "from shop.labels import shipping_label, box_label\n\n\ndef test_box_label():\n    assert box_label(1) == 1\n"),
    ]);
    let head = |name: &str, tests: usize| {
        format!("# Impact of changing shop/labels.py: {name}\n0 symbol(s) affected in 1 file(s), 1 service(s); {tests} test(s).\n")
    };
    // A longer name is another one, and a thing of the same name elsewhere is no user.
    assert_eq!(
        impact(&mut server, "shop/labels.py::shipping_label"),
        head("shipping_label", 0)
            + "services: shop\n\
               The graph knows no user of `shipping_label`, but 4 other line(s) have its name:\n\
               - jobs.yaml:2: run: shop.labels:shipping_label\n\
               - shop/other.py:2: return shipping_label(order, copies - 1)\n\
               - templates/order.html:1: <p>{% shipping_label order %}</p>\n\
               - tests/test_labels.py:1: from shop.labels import shipping_label, box_label\n"
    );
    // The test that uses it is told already.
    let text = impact(&mut server, "box_label");
    assert!(
        text.starts_with(&head("box_label", 1))
            && text.ends_with(
                "The graph knows no user of `box_label` but tests, and no other line of the files has its name.\n"
            ),
        "{text}"
    );
    // So short a name is a part of everything.
    let text = impact(&mut server, "id_of");
    assert!(
        text.ends_with("The graph knows no user of `id_of`, and no other line of the files has its name.\n"),
        "{text}"
    );
}

/// In Rust the tests stand in the file of the code, and there is no link from who passes a
/// function on.
#[test]
fn a_line_of_the_code_is_told_though_a_test_stands_in_the_same_file() {
    let labels = "pub fn plain_label(text: &str) -> &str {\n    text\n}\n\n\
                  pub fn print_all(rows: &[&str]) {\n    each(rows, plain_label);\n}\n\n\
                  #[cfg(test)]\nmod tests {\n    use super::plain_label;\n\n\
                  \x20   #[test]\n    fn is_plain() {\n        assert_eq!(plain_label(\"a\"), \"a\");\n    }\n}\n";
    let (_dir, mut server) = server(&[("src/labels.rs", labels)]);
    let text = impact(&mut server, "plain_label");
    assert!(
        text.ends_with(
            "The graph knows no user of `plain_label` but tests, but 1 other line(s) have its name:\n\
             - src/labels.rs:6: each(rows, plain_label);\n"
        ),
        "{text}"
    );
}

/// No link leads to a property from who reads it.
#[test]
fn a_property_is_told_as_one_and_not_as_without_a_user() {
    let cart = "class Cart:\n    @property\n    def total_due(self):\n        return 1\n\n    def close_it(self):\n        return 2\n";
    let page = "def show(cart):\n    return cart.total_due\n";
    let (_dir, mut server) = server(&[("shop/cart.py", cart), ("shop/page.py", page)]);
    let text = impact(&mut server, "Cart.total_due");
    assert!(
        text.ends_with(
            "services: shop\n\
             `total_due` is a property, and the graph knows no reader of it, but 1 other line(s) have its name:\n\
             - shop/page.py:2: return cart.total_due\n"
        ),
        "{text}"
    );
    assert_eq!(
        dependencies(&mut server, "Cart.total_due"),
        "# Dependencies of shop/cart.py:2-4  method Cart.total_due  @property def total_due(self)\n\
         It is a property, and the graph does not know who reads it.\n"
    );
    let text = dependencies(&mut server, "Cart.close_it");
    assert!(text.ends_with("\nNo edges in the graph.\n"), "{text}");
}

/// The largest source of a project calls the most. What was not read is not said to be read.
#[test]
fn a_line_of_a_large_source_is_found_and_a_file_that_was_not_read_is_said() {
    let labels = "def box_label(order):\n    return order\n\n\ndef bag_label(order):\n    return order\n";
    let filler = "ROWS.append(1)  # one of many rows\n";
    let large = filler.repeat(12_000) + "PRINT = box_label\n";
    assert!(large.len() > 400 * 1024);
    let data = "\"a\", \"b\", \"c\"\n".repeat(200_000);
    assert!(data.len() > 2 * 1024 * 1024);
    let mut files = vec![("shop/labels.py", labels), ("shop/rows.py", large.as_str())];
    let last = |server: &mut Server, name: &str| {
        let text = impact(server, name);
        text.split_once("services: shop\n").expect(&text).1.to_string()
    };
    let (_dir, mut server) = self::server(&files);
    assert_eq!(
        last(&mut server, "box_label"),
        "The graph knows no user of `box_label`, but 1 other line(s) have its name:\n\
         - shop/rows.py:12001: PRINT = box_label\n"
    );
    assert_eq!(
        last(&mut server, "bag_label"),
        "The graph knows no user of `bag_label`, and no other line of the files has its name.\n"
    );
    files.push(("data/rows.csv", &data));
    let (_dir, mut server) = self::server(&files);
    assert_eq!(
        last(&mut server, "bag_label"),
        "The graph knows no user of `bag_label`, and no other line of the code has its name.\n"
    );
    let huge = filler.repeat(70_000);
    files.push(("shop/more.py", &huge));
    let (_dir, mut server) = self::server(&files);
    assert_eq!(
        last(&mut server, "bag_label"),
        "The graph knows no user of `bag_label`. No other line with its name was found, but not all files were read.\n"
    );
}

#[test]
fn the_other_definitions_of_a_function_are_no_lines_that_use_it() {
    let (_dir, mut server) = server(&[
        (
            "shop/setting.py",
            "from typing import overload\n\n\n@overload\ndef setting(name: str) -> str: ...\n@overload\n\
             def setting(name: str, other: str) -> str: ...\ndef setting(name, other=None):\n    return name\n",
        ),
        ("shop/names.py", "NAMES = {\"box\": \"setting\"}\n"),
    ]);
    let text = impact(&mut server, "setting");
    assert!(
        text.ends_with(
            "The graph knows no user of `setting`, but 1 other line(s) have its name:\n\
             - shop/names.py:1: NAMES = {\"box\": \"setting\"}\n"
        ),
        "{text}"
    );
}

#[test]
fn a_name_that_is_a_word_like_any_other_is_not_listed() {
    let words: String = (0..60).map(|n| format!("The order {n} is open.\n")).collect();
    let (_dir, mut server) = server(&[
        ("shop/a.py", "def order():\n    return 1\n\n\ndef now():\n    return 2\n\n\nclass Till:\n    def __enter__(self):\n        return self\n"),
        ("notes.txt", &words),
    ]);
    let text = impact(&mut server, "order");
    assert!(
        text.ends_with("The graph knows no user of `order`, but more than 50 other lines have its name.\n"),
        "{text}"
    );
    let text = impact(&mut server, "now");
    assert!(
        text.ends_with("services: shop\nThe graph knows no user of `now`.\n"),
        "{text}"
    );
    let text = impact(&mut server, "Till.__enter__");
    assert!(
        text.ends_with(
            "The graph knows no user of `__enter__`. Python runs it itself, without a line that names it.\n"
        ),
        "{text}"
    );
}

const CARD: &str = "\
<script setup lang=\"ts\">
import { money } from \"~/utils/money\";
const props = defineProps<{ cents: number }>();
function open() {
  return props.cents;
}
</script>

<template>
  <b @click=\"open\">{{ money(cents) }}</b>
</template>
";

#[test]
fn a_component_is_read_like_other_code_and_found_by_its_tag() {
    let (_dir, mut server) = server(&[
        ("package.json", "{ \"dependencies\": { \"nuxt\": \"3\" } }\n"),
        ("components/media/Card.vue", CARD),
        (
            "pages/shop.vue",
            "<template>\n  <MediaCard :cents=\"3\" />\n</template>\n",
        ),
        (
            "utils/money.ts",
            "export const money = (cents: number) => cents / 100;\n",
        ),
    ]);
    let outline = ask(
        &mut server,
        "get_file_outline",
        json!({ "file": "components/media/Card.vue" }),
    );
    assert_eq!(
        outline,
        "components/media/Card.vue: 11 lines, 2 symbols\n\
         1-11  function components.media.Card.Card  component Card: const props = defineProps<{ cents: number }>()\n\
         4-6  function components.media.Card.Card.open  function open()\n"
    );
    let card = "function components.media.Card.Card  components/media/Card.vue:1-11  perhaps used by 1 file\n";
    assert_eq!(search(&mut server, "MediaCard"), card);
    assert!(search(&mut server, "media-card").starts_with(card));
    assert_eq!(
        source(&mut server, "MediaCard"),
        format!(
            "components/media/Card.vue:1-11  function components.media.Card.Card\nperhaps used by 1 file (pages/shop.vue)\n\
             ```\n{CARD}```\n"
        )
    );
    assert_eq!(
        source(&mut server, "Card.open"),
        "components/media/Card.vue:4-6  function components.media.Card.Card.open\nused in its own file\n\
         ```\nfunction open() {\n  return props.cents;\n}\n```\n"
    );
}

#[test]
fn a_name_that_only_another_file_has_for_a_thing_is_answered_about_the_thing() {
    let (_dir, mut server) = server(&[
        (
            "ui/button.tsx",
            "export function BaseButton() {\n  return <button />;\n}\nexport { BaseButton as Button };\n",
        ),
        (
            "ui/till.tsx",
            "import { Button } from \"./button\";\nexport function Till() {\n  return <Button />;\n}\n",
        ),
    ]);
    let said = "`Button` is another name of `BaseButton` (ui/button.tsx:4).";
    let first = |text: String| text.lines().next().unwrap_or_default().to_string();
    let found = search(&mut server, "Button");
    let rows: Vec<&str> = found.lines().take(2).collect();
    assert_eq!(
        rows,
        [said, "function ui.button.BaseButton  ui/button.tsx:1-3  used by 1 file"]
    );
    let answers = [
        impact(&mut server, "Button"),
        dependencies(&mut server, "Button"),
        source(&mut server, "Button"),
    ];
    for text in answers {
        assert!(text.contains("BaseButton"), "{text}");
        assert_eq!(first(text), format!("note: {said}"));
    }
}
