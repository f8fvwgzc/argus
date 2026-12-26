//! What a pack says of its starting points: how many things have a name, which table is
//! meant and who uses it, how one of them leads to the other, and no line twice.
use argus_retrieve::*;
use argus_store::Store;
use std::collections::BTreeSet;

/// A graph of these files.
fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

fn pack(store: &Store, task: &str, budget: usize) -> String {
    let opts = PackOptions {
        budget,
        ..PackOptions::default()
    };
    let pack = evidence_pack(store, task, &opts).unwrap();
    assert!(pack.tokens <= budget, "{} of {budget}", pack.tokens);
    pack.text
}

/// The lines of a section up to the next blank line, without its title.
fn section<'a>(text: &'a str, title: &str) -> Vec<&'a str> {
    let after = text.split_once(&format!("\n{title}")).map_or("", |(_, after)| after);
    after.lines().skip(1).take_while(|line| !line.is_empty()).collect()
}

/// The sentences under `In short`.
fn in_short(text: &str) -> Vec<&str> {
    let lines = section(text, "## In short").into_iter();
    lines.filter_map(|line| line.strip_prefix("- ")).collect()
}

#[test]
fn a_name_of_many_things_says_how_many_are_shown() {
    let names = ["order", "letter", "parcel", "refund", "stamp", "customer"];
    let files: Vec<(String, String)> = names
        .iter()
        .map(|name| {
            (
                format!("shop/{name}.py"),
                format!("def save():\n    return \"{name}\"\n"),
            )
        })
        .collect();
    let mut files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    files.push(("shop/pages.py", "def show_pages():\n    return 1\n"));
    let (_dir, store) = indexed(&files);
    for (task, said) in [
        // Two of them lead, and the search finds two more.
        ("`save` is slow", "`save` can mean 6 things, and 4 of them are shown."),
        (
            "`save` of a parcel is slow",
            "`save` can mean 6 things, and 1 of them is shown.",
        ),
        (
            "`save` in shop/pages.py is slow",
            "`save` can mean 6 things, and none of them is in a file that this request names.",
        ),
        // It is clear where this starts, and not which of them is to be called.
        (
            "`show_pages` must call `save`",
            "`save` can mean 6 things, and none of them is shown.",
        ),
    ] {
        let ask = "Ask for one by its class or its file.";
        assert_eq!(
            in_short(&pack(&store, task, 1500))[0],
            format!("{said} {ask}"),
            "{task}"
        );
    }
    // The file says which.
    let one = pack(&store, "`save` in shop/parcel.py is slow", 1500);
    assert!(!one.contains("can mean"), "{one}");
}

#[test]
fn many_common_names_share_one_sentence() {
    let text = |n: usize| {
        let names = ["save", "load", "send", "close"];
        let functions = names.map(|name| format!("def {name}():\n    return {n}\n"));
        functions.join("\n\n")
    };
    let files: Vec<(String, String)> = (0..5).map(|n| (format!("shop/part{n}.py"), text(n))).collect();
    let mut files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    files.push(("shop/pages.py", "def show_pages():\n    return 1\n"));
    let (_dir, store) = indexed(&files);
    let said = |task: &str| in_short(&pack(&store, task, 1500))[0].to_string();
    assert_eq!(
        said("`show_pages` must call `save` and `load`"),
        "`save` and `load` can mean many things each, and none of them is shown. Ask for one by its class or its file."
    );
    assert_eq!(
        said("`show_pages` must call `save`, `load`, `send` and `close`"),
        "`save`, `load`, `send` and 1 more name can mean many things each, and none of them is shown. \
         Ask for one by its class or its file."
    );
    assert_eq!(
        said("`save` and `load` are slow"),
        "`save` can mean 5 things, and 2 of them are shown. `load` can mean 5 things, and 2 of them are shown. \
         Ask for one by its class or its file."
    );
}

const ORDERS: &[(&str, &str)] = &[
    (
        "db/schema.sql",
        "CREATE TABLE orders (\n  id int,\n  total int\n);\n\nCREATE TABLE door_events (\n  id int\n);\n",
    ),
    (
        "shop/store.py",
        "class Orders:\n    def save(self, db):\n        db.execute(\"INSERT INTO orders (id) VALUES (1)\")\n\n    def get(self, db):\n        return db.execute(\"SELECT total FROM orders\")\n\n    def count(self, db):\n        return db.execute(\"SELECT count(*) FROM orders\")\n",
    ),
    (
        "tests/test_store.py",
        "def test_an_order_is_kept(db):\n    db.execute(\"INSERT INTO orders (id) VALUES (2)\")\n",
    ),
];

#[test]
fn a_table_that_is_named_says_who_writes_and_reads_it() {
    let (_dir, store) = indexed(ORDERS);
    for task in [
        "add a column to the orders table",
        "`orders` needs a column for the note",
    ] {
        let text = pack(&store, task, 1500);
        assert_eq!(
            section(&text, "## Already there"),
            [
                "The table this request names:",
                "- orders(id, total) db/schema.sql:1, written by Orders.save, read by Orders.get, .count",
                "Use or extend what fits before you add another one.",
            ],
            "{text}"
        );
    }
}

#[test]
fn a_table_of_two_schema_files_is_one_line_and_its_users_are_said_once() {
    let mut files = ORDERS.to_vec();
    files.push(("deploy/db/schema.sql", ORDERS[0].1));
    files.push(("mobile/db/schema.sql", "CREATE TABLE orders (\n  id int\n);\n"));
    let (_dir, store) = indexed(&files);
    let text = pack(&store, "add a column to the orders table", 1500);
    let lines = section(&text, "## Already there");
    assert_eq!(
        lines[1..3],
        [
            "- orders(id, total) db/schema.sql:1 and deploy/db/schema.sql:1",
            "- orders(id) mobile/db/schema.sql:1",
        ],
        "{text}"
    );
    assert!(
        lines[3].starts_with("- orders, whichever of these it is: maybe written by Orders.save, maybe read by "),
        "{text}"
    );
}

#[test]
fn a_label_of_a_graph_is_named_like_a_table() {
    let episodes =
        "def save_episode(session, uuid):\n    session.run(\"MERGE (e:Episodic {uuid: $uuid})\", uuid=uuid)\n\n\n\
                    def read_episodes(session):\n    return session.run(\"MATCH (e:Episodic) RETURN e.uuid\")\n";
    let schema = "INDEXES = [\"CREATE INDEX episode_uuid IF NOT EXISTS FOR (e:Episodic) ON (e.uuid)\"]\n\n\n\
                  def build(session):\n    for query in INDEXES:\n        session.run(query)\n";
    let (_dir, store) = indexed(&[("lib/episodes.py", episodes), ("lib/schema.py", schema)]);
    for task in [
        "add a property for the author to the label Episodic",
        "`:Episodic` needs a property for the author",
    ] {
        let text = pack(&store, task, 1500);
        assert_eq!(
            section(&text, "## Already there")[1],
            "- :Episodic(uuid) lib/schema.py:1, written by save_episode, read by read_episodes",
            "{text}"
        );
        let first = section(&text, "## Start here")[0];
        assert_eq!(first, "lib/episodes.py:1-2  function save_episode", "{text}");
    }
}

#[test]
fn a_word_within_a_name_asks_for_no_tables() {
    let (_dir, store) = indexed(ORDERS);
    for task in [
        "rename `get_db_path` to `path_of`",
        "fix the typo in get_db_path",
        "move the sqlite tests to another folder",
        "yes, the same in the sqlite store",
    ] {
        let text = pack(&store, task, 1500);
        assert!(!text.contains("## Already there"), "{task}: {text}");
    }
    let text = pack(&store, "save the visits of a reader in the database", 1500);
    assert_eq!(
        section(&text, "## Already there")[0],
        "Tables: door_events, orders",
        "{text}"
    );
}

const LIBRARY: &[(&str, &str)] = &[
    (
        "lib/book.py",
        "def lend(book):\n    return check(book)\n\n\ndef check(book):\n    return book\n",
    ),
    ("lib/label.py", "def make_label(book):\n    return str(book)\n"),
];

#[test]
fn who_asks_for_a_way_is_told_when_there_is_none() {
    let (_dir, store) = indexed(LIBRARY);
    let text = pack(&store, "how does `lend` get to `make_label`", 1500);
    assert_eq!(
        in_short(&text)[0],
        "The graph knows no way from `lend` to `make_label`.",
        "{text}"
    );
    // Nobody asked for one, and here there is one.
    for task in ["`lend` must log like `make_label`", "how does `lend` get to `check`"] {
        let text = pack(&store, task, 1500);
        assert!(!text.contains("knows no way"), "{task}: {text}");
    }
}

#[test]
fn of_several_starting_points_it_is_said_which_is_used() {
    let (_dir, store) = indexed(&[
        ("lib/book.py", "def lend(book):\n    return book\n\n\ndef give_back(book):\n    return book\n"),
        (
            "lib/desk.py",
            "from lib.book import give_back, lend\n\n\ndef open_desk():\n    return lend(1)\n\n\ndef close_desk():\n    return give_back(1)\n",
        ),
    ]);
    let used_by = |task: &str| section(&pack(&store, task, 1500), "## Used by")[0].to_string();
    assert_eq!(
        used_by("`lend` and `give_back` are slow"),
        "hop 1 lib/desk.py: close_desk 8-9 at 9 (uses give_back), open_desk 4-5 at 5 (uses lend)"
    );
    assert_eq!(used_by("`lend` is slow"), "hop 1 lib/desk.py: open_desk 4-5 at 5");
}

#[test]
fn a_method_that_has_its_own_lines_is_left_out_of_its_class() {
    let method = |name: &str| -> String {
        let lines = (0..60).map(|i| format!("        self.{name}_{i} = self.move_the_book(book, shelf, {i})\n"));
        format!("\n    def {name}(self, book, shelf):\n{}", lines.collect::<String>())
    };
    let methods = ["sort_shelf", "clean_shelf", "close_shelf"].map(method).concat();
    let (_dir, store) = indexed(&[("lib/library.py", &format!("class Library:\n{methods}"))]);
    let shown = pack(&store, "`Library` and `Library.clean_shelf` move the book twice", 3000);
    let code: Vec<&str> = shown.lines().filter(|l| l.contains("self.move_the_book(")).collect();
    let each: BTreeSet<&str> = code.iter().copied().collect();
    assert_eq!(code.len(), each.len(), "{shown}");
    // Both are shown in part: the class without the lines of the method.
    let of = |name: &str| code.iter().filter(|l| l.contains(name)).count();
    assert!(of("sort_shelf") > 10 && of("clean_shelf") > 10, "{shown}");
}

#[test]
fn two_values_of_one_name_are_told_apart_by_their_files() {
    let (_dir, store) = indexed(&[
        ("py/config.py", "SECRET_KEY = \"hunter2\"\n"),
        ("py/settings.py", "DEBUG = True\nSECRET_KEY = \"hunter2\"\n"),
    ]);
    let text = pack(&store, "read SECRET_KEY from the environment", 1500);
    let sentence = in_short(&text)[0];
    assert!(
        sentence.contains("SECRET_KEY (py/config.py)") && sentence.contains("SECRET_KEY (py/settings.py)"),
        "{text}"
    );
    // Each stands in one line, and what is missing in it is said once.
    assert!(!text.contains("hunter2"), "{text}");
    assert_eq!(text.matches(ABOUT_NOT_SHOWN).count(), 1, "{text}");
}

#[test]
fn a_file_that_is_there_twice_is_shown_once() {
    let text = "def lend(book):\n    return book\n";
    let (_dir, store) = indexed(&[("lib/book.py", text), ("old/lib/book.py", text)]);
    let text = pack(&store, "`lend` is slow", 1500);
    assert_eq!(
        section(&text, "## Start here")[..2],
        [
            "lib/book.py:1-2  function lend",
            "  note: old/lib/book.py has the same content",
        ],
        "{text}"
    );
    assert_eq!(text.matches("def lend").count(), 1, "{text}");
}

#[test]
fn what_an_index_file_has_is_named_without_its_folder() {
    let (_dir, store) = indexed(&[
        (
            "src/index.ts",
            "export class Library {\n  close() {\n    return 1;\n  }\n}\n",
        ),
        ("src/desk/index.ts", "export function openDesk() {\n  return 1;\n}\n"),
    ]);
    let text = pack(&store, "`Library.close` and `openDesk` are slow", 1500);
    for line in [
        "src/index.ts:2-4  method Library.close\n",
        "src/desk/index.ts:1-3  function openDesk\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[test]
fn a_small_pack_is_never_larger_than_it_may_be() {
    let given = [
        "customer",
        "street",
        "city",
        "country",
        "region",
        "telephone",
        "warehouse",
        "carrier",
    ];
    let given: Vec<String> = given
        .iter()
        .map(|name| format!("{name}: Optional[str] = None"))
        .collect();
    let steps: String = (0..60)
        .map(|n| format!("    order.step_{n}(customer, street, city)\n"))
        .collect();
    let orders = format!(
        "from typing import Optional\n\n\ndef enrich_order(order, {}) -> Optional[dict]:\n    \
         \"\"\"Fill in all that is known of the customer, the street, the city and the carrier of an order.\"\"\"\n\
         {steps}    return order\n\n\ndef strip_marks(text):\n    return text.strip(\"#\")\n",
        given.join(", ")
    );
    let kinds = [
        "customer",
        "warehouse",
        "carrier",
        "country",
        "region",
        "parcel",
        "letter",
        "refund",
    ];
    let send = |kind: &&str| {
        format!(
            "\n\ndef send_the_order_of_a_{kind}(order):\n    enrich_order(order)\n    return strip_marks(order.text)\n"
        )
    };
    let send: String = kinds.iter().map(send).collect();
    let send = format!("from shop.orders import enrich_order, strip_marks\n{send}");
    let (_dir, store) = indexed(&[("shop/orders.py", orders.as_str()), ("shop/send.py", send.as_str())]);
    // The longer line of the one takes no room of the source of the other, whatever is left.
    for budget in 245..262 {
        pack(&store, "`enrich_order` and `strip_marks` lose a mark", budget);
    }
}
