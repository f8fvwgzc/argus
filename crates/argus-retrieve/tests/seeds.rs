//! Where a request starts: at the names it writes as code, and otherwise at
//! what the search finds.
use argus_core::{kind, FileRec, ParsedFile, SymbolRec};
use argus_retrieve::*;
use argus_store::{GraphStore, Store};

/// A graph of these files.
fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

const SHOP: &[(&str, &str)] = &[
    (
        "src/words.ts",
        "export function filter(words: string[]) {\n  return words.filter(Boolean);\n}\nexport function g() {\n  return 1;\n}\n",
    ),
    (
        "src/projects/ProjectList.tsx",
        "/** The list of projects with its search field. */\nexport function ProjectList() {\n  return <ul />;\n}\n",
    ),
    (
        "src/ui/Button.tsx",
        "export function Button() {\n  return <button />;\n}\n",
    ),
    (
        "src/payments/paypal.ts",
        "export class PaypalProvider {\n  refund() {\n    return 1;\n  }\n  capture() {\n    return 1;\n  }\n}\n",
    ),
    (
        "src/payments/stripe.ts",
        "export class StripeProvider {\n  refund() {\n    return 2;\n  }\n  capture() {\n    return 2;\n  }\n}\n",
    ),
    (
        "README.md",
        "# Shop\n\n## Button\n\nHow a button looks.\n\n## Projects list\n\nWhat the list of projects shows.\n",
    ),
];

/// The names of the starting points, `*` behind those the request names.
fn starts(store: &Store, task: &str) -> Vec<String> {
    let opts = SeedOptions {
        max_seeds: 4,
        ..SeedOptions::default()
    };
    let sign = |s: Seed| {
        let owner = s.hit.qualified_name.rsplit('.').nth(1).unwrap_or("").to_string();
        let owner = if owner.ends_with("Provider") {
            owner + "."
        } else {
            String::new()
        };
        format!("{owner}{}{}", s.hit.name, if s.exact { "*" } else { "" })
    };
    find_seeds(store, task, &opts).unwrap().into_iter().map(sign).collect()
}

#[test]
fn a_plain_word_names_nothing_though_a_function_is_called_so() {
    let (_dir, store) = indexed(SHOP);
    // `filter` is only what the search finds, so it does not push the list out.
    let found = starts(&store, "add a filter for the project list");
    assert!(found.contains(&"ProjectList".to_string()), "{found:?}");
    assert!(found.iter().all(|s| !s.ends_with('*')), "{found:?}");
    for task in [
        "sort some lists, e.g. the projects",
        "users can sort/filter the projects",
    ] {
        let found = starts(&store, task);
        assert!(found.iter().all(|s| !s.ends_with('*')), "{task}: {found:?}");
    }
    // Marked as code, the same word is the function.
    for task in ["the `filter` drops the last row", "filter() drops the last row"] {
        assert_eq!(starts(&store, task)[0], "filter*", "{task}");
    }
}

#[test]
fn a_capital_inside_a_sentence_names_a_component_and_no_heading() {
    let (_dir, store) = indexed(SHOP);
    let named = |task: &str| -> Vec<String> {
        let mut found = starts(&store, task);
        found.retain(|s| s.ends_with('*'));
        found
    };
    assert_eq!(
        named("the Button has no label"),
        ["Button*"],
        "the heading `Button` is not meant"
    );
    assert!(
        named("Button has no label").is_empty(),
        "every sentence starts with a capital"
    );
}

#[test]
fn the_owner_that_is_written_decides_between_symbols_of_one_name() {
    let (_dir, store) = indexed(SHOP);
    for task in [
        "StripeProvider.refund pays too much",
        "`StripeProvider::refund()` pays too much",
    ] {
        let found = starts(&store, task);
        assert_eq!(found[0], "StripeProvider.refund*", "{task}: {found:?}");
        assert!(
            !found.iter().any(|s| s == "PaypalProvider.refund*"),
            "{task}: {found:?}"
        );
    }
    // An owner that nothing has: the name alone.
    let found = starts(&store, "GiftCard.refund pays too much");
    assert!(found.contains(&"PaypalProvider.refund*".to_string()), "{found:?}");
}

#[test]
fn every_written_name_gets_a_place_before_one_gets_two() {
    let (_dir, store) = indexed(SHOP);
    assert_eq!(
        starts(&store, "`refund` and `capture` must log the amount for stripe"),
        [
            "StripeProvider.refund*",
            "StripeProvider.capture*",
            "PaypalProvider.refund*",
            "PaypalProvider.capture*"
        ],
        "and the words of the request say which of a name is likelier"
    );
}

#[test]
fn a_document_comes_first_only_when_the_request_is_about_documents() {
    let (_dir, store) = indexed(SHOP);
    assert_eq!(starts(&store, "sort the projects list by name")[0], "ProjectList");
    assert_eq!(
        starts(&store, "explain the projects list in the readme")[0],
        "Projects list"
    );
}

#[test]
fn a_test_leads_to_the_code_it_calls() {
    let (_dir, store) = indexed(&[
        (
            "shop/pay.py",
            "def settle(order):\n    return order\n\n\ndef cents(x):\n    return x\n",
        ),
        (
            "tests/test_pay.py",
            "from shop.pay import settle\n\n\ndef test_a_lost_parcel_is_paid_back():\n    assert settle(1) == 1\n\n\ndef test_a_parcel_has_a_label():\n    assert True\n",
        ),
    ]);
    // Only the name of the test says what `settle` is for.
    assert_eq!(
        starts(&store, "a customer whose parcel was lost gets paid back"),
        ["settle"]
    );
    // A test that calls nothing stands for itself, and so does one that is asked for.
    assert_eq!(
        starts(&store, "print a label for a parcel"),
        ["test_a_parcel_has_a_label"]
    );
    // It comes before the code that it calls.
    assert_eq!(
        starts(&store, "the test of a lost parcel that is paid back fails"),
        ["test_a_lost_parcel_is_paid_back", "settle"]
    );
    // Here the word is part of something else, and the code is what is meant.
    assert_eq!(
        starts(&store, "after a test run the lost parcel is not paid back")[0],
        "settle"
    );
}

#[test]
fn headings_of_a_name_do_not_hide_the_code_of_that_name() {
    let page = |title: &str| format!("# {title}\n\n## refunds\n\nA text.\n");
    let pages: Vec<(String, String)> = (0..6)
        .map(|n| (format!("docs/{n}.md"), page(&format!("Part {n}"))))
        .collect();
    let mut files: Vec<(&str, &str)> = pages.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    files.push(("shop/pay.py", "def refunds(order):\n    return order\n"));
    let (_dir, store) = indexed(&files);
    assert_eq!(starts(&store, "`refunds` rounds too early"), ["refunds*"]);
    let first = |task: &str| {
        let mut found = find_seeds(&store, task, &SeedOptions::default()).unwrap();
        found.swap_remove(0).hit.file_path
    };
    assert_eq!(first("`refunds` rounds too early"), "shop/pay.py");
    // Who speaks of the documents means them.
    assert_eq!(first("the `refunds` part of the docs is out of date"), "docs/0.md");
}

#[test]
fn a_value_stands_behind_functions_and_classes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let symbol = |name: &str, kind: &str, line: i64| SymbolRec {
        id: name.to_string(),
        name: name.to_string(),
        qualified_name: format!("src.orders.{name}"),
        kind: kind.to_string(),
        signature: name.to_string(),
        file_path: "src/orders.ts".to_string(),
        start_line: line,
        end_line: line,
        ..SymbolRec::default()
    };
    let file = ParsedFile {
        file: Some(FileRec {
            path: "src/orders.ts".to_string(),
            ..FileRec::default()
        }),
        symbols: vec![
            symbol("orderSchema", kind::CONSTANT, 1),
            symbol("parseOrder", kind::FUNCTION, 2),
            symbol("orderRows", kind::CONSTANT, 3),
            symbol("order_rows_of", kind::FUNCTION, 4),
        ],
        ..ParsedFile::default()
    };
    store.insert_parsed(&file, "", 0).unwrap();
    let found = starts(&store, "`orderSchema` is wrong in `parseOrder`");
    assert_eq!(found[..2], ["parseOrder*", "orderSchema*"]);
    assert_eq!(starts(&store, "which order rows are shown")[0], "order_rows_of");
}

/// The places of the starting points, `*` behind those that are surely meant.
fn places(store: &Store, task: &str) -> Vec<String> {
    let opts = SeedOptions {
        max_seeds: 4,
        ..SeedOptions::default()
    };
    let sign = |s: Seed| {
        let owner = s.hit.qualified_name.rsplit('.').nth(1).unwrap_or("").to_string();
        format!("{owner}.{}{}", s.hit.name, if s.exact { "*" } else { "" })
    };
    find_seeds(store, task, &opts).unwrap().into_iter().map(sign).collect()
}

/// Six kinds of things that can be saved. Orders are saved in three places, stamps nowhere.
fn savings() -> (tempfile::TempDir, Store) {
    savings_and(&[])
}

/// The same with these files beside them.
fn savings_and(more: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let names = ["Order", "Letter", "Parcel", "Refund", "Stamp", "Customer"];
    let model = |name: &&str| {
        let text = format!("class {name}:\n    note: str\n\n    def save(self):\n        return 1\n");
        (format!("shop/{}.py", name.to_lowercase()), text)
    };
    let mut files: Vec<(String, String)> = names.iter().map(model).collect();
    let uses = (1..=3).map(|n| format!("def step_{n}(order: Order):\n    return order.save()\n\n\n"));
    files.push((
        "shop/steps.py".to_string(),
        "from shop.order import Order\n\n\n".to_string() + &uses.collect::<String>(),
    ));
    files.push((
        "shop/run.py".to_string(),
        "import subprocess\n\n\ndef print_labels():\n    subprocess.run([\"lp\"])\n".to_string(),
    ));
    let mut files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    files.extend(more);
    let (dir, store) = indexed(&files);
    // How much each of them is used.
    refresh_graph_views(&store, 0).unwrap();
    (dir, store)
}

#[test]
fn of_many_things_of_a_name_the_request_tells_which() {
    let (_dir, store) = savings();
    // One of six is about a parcel, and nothing else is a start beside it.
    assert_eq!(places(&store, "`save` of a parcel loses the note"), ["Parcel.save*"]);
    let opts = SeedOptions::default();
    let found = find_seeds(&store, "`save` of a parcel loses the note", &opts).unwrap();
    let alike = found[0].alike.clone().unwrap();
    assert_eq!((alike.name.as_str(), alike.things, alike.is_member), ("save", 6, false));
    // No other word tells which: the most used comes first, and none is surely meant.
    let found = places(&store, "`save` is slow");
    assert_eq!((found.len(), found[0].as_str()), (4, "Order.save"), "{found:?}");
    // This is a call of something else, of which nothing is known.
    let found = find_seeds(&store, "`subprocess.save()` is slow", &opts).unwrap();
    assert!(found.iter().all(|s| !s.exact && s.alike.is_none()), "{found:?}");
}

#[test]
fn of_two_classes_of_a_name_that_one_leads_whose_methods_are_used() {
    let steps = (1..=3).map(|n| format!("def step_{n}(line: Line):\n    return line.save()\n\n\n"));
    let steps = "from shop.edge import Line\n\n\n".to_string() + &steps.collect::<String>();
    let ask =
        "class Edge:\n    name: str\n\n\ndef ask(edge: Edge):\n    return 1\n\n\ndef tell(edge: Edge):\n    return 2\n";
    let shop = "class Edge:\n    def save(self):\n        return 1\n\n\nclass Line(Edge):\n    size: int\n";
    let (_dir, store) = indexed(&[("ask/edge.py", ask), ("shop/edge.py", shop), ("shop/steps.py", &steps)]);
    let found = find_seeds(&store, "`Edge` is wrong", &SeedOptions::default()).unwrap();
    let files: Vec<&str> = found.iter().map(|s| s.hit.file_path.as_str()).collect();
    assert_eq!(files[..2], ["shop/edge.py", "ask/edge.py"]);
}

/// Six files with a function of this name in each, and one more file.
fn six_and_one(folder: &str, name: &str, path: &str, text: &str) -> (tempfile::TempDir, Store) {
    let files: Vec<(String, String)> = ["bank", "door", "letter", "page", "stamp", "till"]
        .iter()
        .map(|file| {
            (
                format!("{folder}_{file}.py"),
                format!("def {name}():\n    return \"{file}\"\n"),
            )
        })
        .collect();
    let mut files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    files.push((path, text));
    indexed(&files)
}

#[test]
fn a_name_that_many_things_have_leaves_half_of_the_places_to_the_search() {
    let text = "def read_config_file(path):\n    return open(path)\n";
    let (_dir, store) = six_and_one("shop/at", "config", "shop/start.py", text);
    let found = starts(&store, "`config` is not read");
    assert_eq!(found[..3], ["config", "config", "read_config_file"], "{found:?}");
}

#[test]
fn what_only_tests_have_of_a_name_leads_nothing() {
    let text = "class ShopClient:\n    def close(self):\n        return 1\n";
    let (_dir, store) = six_and_one("tests/test", "client", "shop/client.py", text);
    let found = starts(&store, "`client` is closed too early");
    assert!(!found.is_empty() && !found.contains(&"client".to_string()), "{found:?}");
    assert_eq!(
        starts(&store, "the `client` of the tests is closed too early")[0],
        "client"
    );
}

#[test]
fn who_wants_a_test_for_a_name_starts_at_its_code() {
    let calls =
        "def recall(text):\n    return text\n\n\ndef test_a():\n    recall(1)\n\n\ndef test_b():\n    recall(2)\n";
    let (_dir, store) = indexed(&[
        ("shop/till.py", "def recall():\n    return 1\n"),
        ("tests/test_till.py", calls),
    ]);
    let found = find_seeds(&store, "add a test for `recall`", &SeedOptions::default()).unwrap();
    assert_eq!(found[0].hit.file_path, "shop/till.py", "{found:?}");
}

#[test]
fn the_rest_of_an_address_or_an_option_is_hardly_a_name() {
    let text = "def health_endpoint():\n    \"\"\"Answers 503 without a database.\"\"\"\n    return 503\n";
    let (_dir, store) = six_and_one("shop/at", "health", "shop/pages.py", text);
    for task in [
        "GET /health answers 503",
        "`/health` answers 503",
        "`--health` answers 503",
    ] {
        assert_eq!(starts(&store, task)[0], "health_endpoint", "{task}");
    }
    assert_eq!(starts(&store, "`health` answers 503")[0], "health");
    // One of a few can be meant. What the search finds stays beside them.
    let (_dir, store) = indexed(&[
        ("shop/bank.py", "def health():\n    return 1\n"),
        ("shop/door.py", "def health():\n    return 2\n"),
        ("shop/till.py", "def health():\n    return 3\n"),
        ("shop/pages.py", text),
    ]);
    let found = starts(&store, "GET /health answers 503");
    assert_eq!(found, ["health*", "health*", "health*", "health_endpoint"]);
}

#[test]
fn a_field_of_many_types_starts_nothing_without_a_word_of_one() {
    let (_dir, store) = savings();
    assert_eq!(places(&store, "`note` of a letter is cut"), ["letter.Letter*"]);
    let found = places(&store, "`note` is cut");
    assert!(found.iter().all(|s| !s.ends_with('*')), "{found:?}");
}

#[test]
fn a_name_of_two_letters_counts_where_it_is_written_as_code() {
    let (_dir, store) = indexed(&[
        ("src/ui/cn.ts", "export function cn(a: string) {\n  return a;\n}\n"),
        ("src/ui/eg.ts", "export function g(a: string) {\n  return a;\n}\n"),
    ]);
    for task in ["`cn` drops a class", "why does cn() drop a class"] {
        assert_eq!(starts(&store, task)[0], "cn*", "{task}");
    }
    let found = starts(&store, "drop a class, e.g. the first cn");
    assert!(found.iter().all(|s| !s.ends_with('*')), "{found:?}");
}

#[test]
fn beside_a_thing_that_is_named_stands_only_what_the_request_is_about_too() {
    let (_dir, store) = indexed(&[
        ("shop/book.py", "def lend(book, reader):\n    return book\n"),
        (
            "shop/late.py",
            "def late_fee_of_reader(days):\n    \"\"\"What a reader pays who is late.\"\"\"\n    return days\n",
        ),
        (
            "shop/door.py",
            "def open_door():\n    \"\"\"Asks the reader for a card.\"\"\"\n    return 1\n",
        ),
    ]);
    // `open_door` has one word of the request, in its text.
    assert_eq!(
        starts(&store, "`lend` must check the late fee of the reader"),
        ["lend*", "late_fee_of_reader"]
    );
    assert_eq!(starts(&store, "`lend` must greet the reader"), ["lend*"]);
    assert_eq!(starts(&store, "`lend` must ask for a card"), ["lend*"]);
    // Nothing here is called `Fee`, so that is a word like any other.
    assert_eq!(
        starts(&store, "`lend` must check the `Fee`"),
        ["lend*", "late_fee_of_reader"]
    );
}

#[test]
fn a_file_tells_which_thing_of_a_name_is_meant() {
    let run = |n: usize| format!("pub fn run() -> usize {{\n    {n}\n}}\n");
    let (_dir, store) = indexed(&[
        ("src/git.rs", &run(1)),
        ("src/cargo.rs", &run(2)),
        ("src/npm.rs", &run(3)),
    ]);
    let opts = SeedOptions::default();
    for task in ["fix `src/cargo.rs::run`", "`run` in src/cargo.rs is slow"] {
        let found = find_seeds(&store, task, &opts).unwrap();
        let files: Vec<&str> = found.iter().map(|s| s.hit.file_path.as_str()).collect();
        assert_eq!(files, ["src/cargo.rs"], "{task}");
    }
}

#[test]
fn the_work_starts_in_the_file_that_is_named() {
    let pages = "def show_pages():\n    return 1\n\n\ndef first():\n    return show_pages()\n\n\n\
                 def second():\n    return show_pages()\n";
    let (_dir, store) = savings_and(&[
        ("shop/pages.py", pages),
        ("tests/shop/test_parcel.py", "def test_weight():\n    assert 1\n"),
    ]);
    // No word of the request is in it: it starts at what is used most there.
    for name in [
        "shop/pages.py",
        "pages.py:6",
        "shop/pages.py:6:12",
        "`pages.py:6`",
        "pages.py#L6",
    ] {
        assert_eq!(
            places(&store, &format!("`save` in {name} is slow"))[0],
            "pages.show_pages",
            "{name}"
        );
    }
    // It has no `save`, and that all lie in the folder `shop` does not tell which is meant.
    let found = places(&store, "`save` in shop/pages.py is slow");
    assert_eq!(found[0], "pages.show_pages");
    assert!(found.iter().all(|s| !s.ends_with('*')), "{found:?}");
    // Another word of the request tells which.
    assert_eq!(
        places(&store, "move `save` of a parcel to shop/pages.py")[..2],
        ["Parcel.save*", "pages.show_pages"]
    );
    // The name of a test says what it tests, and its folders do not.
    assert_eq!(
        places(&store, "`save` fails in tests/shop/test_parcel.py")[0],
        "Parcel.save*"
    );
    // The file only tells which `save` it is, and nothing else of it is a start.
    assert_eq!(places(&store, "`save` in shop/order.py is slow"), ["Order.save*"]);
}

#[test]
fn a_file_of_code_comes_before_a_text_that_is_named_too() {
    let (_dir, store) = indexed(&[
        ("shop/pages.py", "def show_pages():\n    return 1\n"),
        ("AGENTS.md", "# Rules\n\nWrite short texts.\n"),
    ]);
    let found = starts(&store, "shop/pages.py writes the same line twice into AGENTS.md");
    assert_eq!(found, ["show_pages", "AGENTS.md*"]);
    assert_eq!(starts(&store, "fix the typo in AGENTS.md")[0], "AGENTS.md*");
}

#[test]
fn a_heading_is_meant_by_a_name_in_back_ticks_and_by_no_product_of_a_sentence() {
    let (_dir, store) = indexed(&[
        ("guide/keys.md", "# Keys\n\n## OpenAI\n\nWrite your key here.\n"),
        ("shop/send.py", "def send_path(text):\n    return text\n"),
    ]);
    assert_eq!(starts(&store, "the OpenAI path is slow"), ["send_path"]);
    assert_eq!(starts(&store, "`OpenAI` has no key"), ["OpenAI*"]);
    assert_eq!(starts(&store, "the OpenAI part of the docs is old"), ["OpenAI*"]);
}

#[test]
fn a_key_of_many_settings_does_not_hide_the_types_with_such_a_field() {
    let settings: Vec<(String, String)> = (0..6)
        .map(|n| (format!("deploy/{n}.yaml"), format!("kind: Service\nport: 80{n}\n")))
        .collect();
    let mut files: Vec<(&str, &str)> = settings.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    files.push(("shop/parcel.py", "class Parcel:\n    kind: str\n    weight: int\n"));
    let (_dir, store) = indexed(&files);
    assert_eq!(places(&store, "make `kind` optional")[0], "parcel.Parcel*");
    // Who speaks of the settings means them.
    let found = find_seeds(&store, "the `kind` in the yaml files is wrong", &SeedOptions::default()).unwrap();
    assert_eq!(found[0].hit.file_path, "deploy/0.yaml");
}

#[test]
fn a_table_starts_where_it_is_made_and_where_it_is_written() {
    let (_dir, store) = indexed(&[
        ("db/schema.sql", "CREATE TABLE nodes (\n  id int,\n  kind text\n);\n"),
        (
            "shop/store.py",
            "def add_node(db):\n    db.execute(\"INSERT INTO nodes (id, kind) VALUES (1, 'a')\")\n\n\ndef drop_old(db):\n    db.execute(\"DELETE FROM nodes\")\n",
        ),
        // Types that have a field of that name.
        (
            "shop/plans.py",
            "class TablePlan:\n    nodes: list\n\n\nclass ColumnPlan:\n    nodes: list\n",
        ),
        ("shop/page.py", "class Page:\n    author: str\n"),
    ]);
    for task in [
        // Not the page, which has an author too.
        "add `author` to the nodes table",
        "add a column to the `nodes` table",
        "add a column to the nodes table",
        "the table nodes needs a column for the author",
    ] {
        assert_eq!(starts(&store, task), ["table nodes*", "add_node*"], "{task}");
    }
    // Who writes no table means what has such a field.
    let found = starts(&store, "`TablePlan.nodes` is empty");
    assert_eq!(found[0], "TablePlan*");
}

#[test]
fn a_table_on_a_page_starts_at_the_page_and_not_at_the_database() {
    let table = "export function OrdersTable({ rows }: { rows: string[] }) {\n  return <table>{rows}</table>;\n}\n";
    let page = "import { OrdersTable } from \"./OrdersTable\";\n\nexport function OrdersPage() {\n  \
                return <OrdersTable rows={[]} />;\n}\n";
    let (_dir, store) = indexed(&[
        (
            "db/schema.sql",
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, placed_at TEXT);\n",
        ),
        (
            "src/orders.py",
            "def save_order(db, at):\n    db.execute(\"INSERT INTO orders (placed_at) VALUES (?)\", [at])\n",
        ),
        ("web/OrdersTable.tsx", table),
        ("web/OrdersPage.tsx", page),
    ]);
    let on_the_page = starts(&store, "sort the orders table on the orders page by date");
    assert_eq!(on_the_page[0], "OrdersPage");
    assert!(!on_the_page.iter().any(|name| name.ends_with('*')), "{on_the_page:?}");
    let in_the_database = starts(&store, "add a column for the region to the orders table");
    assert_eq!(in_the_database[..2], ["table orders*", "save_order*"]);
}

#[test]
fn a_copy_of_a_file_starts_nothing_and_is_named() {
    let text = "CREATE TABLE orders (\n  id int\n);\n\nCREATE TABLE order_lines (\n  id int\n);\n";
    let (_dir, store) = indexed(&[("db/schema.sql", text), ("deploy/db/schema.sql", text)]);
    let found = find_seeds(&store, "the orders have no lines", &SeedOptions::default()).unwrap();
    let files: Vec<&str> = found.iter().map(|s| s.hit.file_path.as_str()).collect();
    assert!(!files.contains(&"deploy/db/schema.sql"), "{files:?}");
    assert_eq!(found[0].copies, ["deploy/db/schema.sql"]);
}
