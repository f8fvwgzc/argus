//! What is known about the databases, as text: exact results for schemas made
//! by hand, and one real run from the files to the text.

use argus_core::schema::*;
use argus_core::{
    file_id, kind, method, symbol_id, table_id, table_id_in, EdgeRec, EdgeType, FileRec, NodeLabel, NodeRec,
    ParsedFile, Resolved, SymbolRec,
};
use argus_retrieve::schema::{known, render_found, render_table, render_tables, Known, Use};
use argus_retrieve::{index_repo, IndexOptions};
use argus_store::{GraphStore, Store};

fn place(file: &str, line: i64, what: &str) -> Place {
    Place {
        file: file.to_string(),
        line,
        what: what.to_string(),
    }
}

fn column(name: &str, data_type: &str, nullable: Option<bool>, line: i64) -> ColumnDef {
    ColumnDef {
        name: name.to_string(),
        data_type: data_type.to_string(),
        nullable,
        certain: true,
        line,
        ..ColumnDef::default()
    }
}

fn key(kind: KeyKind, columns: &[&str], line: i64) -> Key {
    Key {
        kind,
        columns: columns.iter().map(|c| c.to_string()).collect(),
        line,
        ..Key::default()
    }
}

fn foreign(column: &str, table: &str, line: i64) -> Key {
    Key {
        to: Some(Reference {
            table: table.to_string(),
            columns: vec!["id".to_string()],
            ..Reference::default()
        }),
        ..key(KeyKind::Foreign, &[column], line)
    }
}

fn table(name: &str, line: i64, columns: Vec<ColumnDef>, keys: Vec<Key>) -> Table {
    Table {
        name: name.to_string(),
        columns,
        keys,
        place: place("db/1.sql", line, ""),
        certain: true,
        ..Table::default()
    }
}

fn using(table: &str, database: &str, writes: bool, by: &str, line: i64) -> Use {
    Use {
        table: table.to_string(),
        database: database.to_string(),
        writes,
        file: "app/repo.py".to_string(),
        line,
        by: by.to_string(),
        ..Use::default()
    }
}

fn with(databases: Vec<Database>, mut uses: Vec<Use>) -> Known {
    uses.sort();
    let mut known = Known::default();
    known.schema.databases = databases;
    known.uses = uses;
    known.fresh = true;
    known
}

/// A shop: customers and their orders, and one thing of every kind in `orders`.
fn shop() -> Known {
    let customers = table(
        "customers",
        1,
        vec![column("id", "bigint", Some(false), 2)],
        vec![key(KeyKind::Primary, &["id"], 2)],
    );
    let mut orders = table(
        "orders",
        5,
        vec![
            ColumnDef {
                generated: true,
                ..column("id", "bigint", Some(false), 6)
            },
            column("customer_id", "bigint", Some(false), 7),
            ColumnDef {
                default: Some("'new'".to_string()),
                comment: "where it\n  stands".to_string(),
                ..column("state", "order_state", Some(false), 8)
            },
            ColumnDef {
                file: "db/2.sql".to_string(),
                field: "giftNote".to_string(),
                certain: false,
                ..column("gift_note", "", None, 3)
            },
            column("total", "numeric(10, 2)", Some(true), 9),
        ],
        vec![
            key(KeyKind::Primary, &["id"], 6),
            Key {
                to: Some(Reference {
                    table: "customers".to_string(),
                    columns: vec!["id".to_string()],
                    on_delete: "cascade".to_string(),
                    ..Reference::default()
                }),
                name: "orders_customer_fk".to_string(),
                ..key(KeyKind::Foreign, &["customer_id"], 7)
            },
            Key {
                condition: "total >= 0".to_string(),
                ..key(KeyKind::Check, &[], 10)
            },
            Key {
                name: "orders_open".to_string(),
                condition: "state = 'new'".to_string(),
                file: "db/2.sql".to_string(),
                ..key(KeyKind::Index, &["customer_id", "lower(state)"], 5)
            },
        ],
    );
    orders.comment = "What a customer bought".to_string();
    orders.changes = vec![place("db/2.sql", 3, ""), place("db/2.sql", 5, "an index")];
    orders.models = vec![place("app/models.py", 12, "Order")];
    let lines = table(
        "order_lines",
        14,
        vec![column("order_id", "bigint", Some(false), 15)],
        vec![Key {
            guessed: true,
            ..foreign("order_id", "orders", 15)
        }],
    );
    let database = Database {
        name: "db".to_string(),
        tables: vec![customers, lines, orders],
        enums: vec![EnumDef {
            name: "order_state".to_string(),
            values: vec!["new".to_string(), "paid".to_string()],
            place: place("db/1.sql", 4, ""),
        }],
        ..Database::default()
    };
    let of = "migrations:db";
    with(
        vec![database],
        vec![
            using("orders", of, false, "load_order", 11),
            Use {
                test: true,
                guessed: true,
                ..using("orders", of, false, "test_load", 40)
            },
            using("orders", of, true, "save_order", 5),
            using("orders", "", true, "import_orders", 30),
            // The class that stands for the table is not one of its users.
            Use {
                file: "app/models.py".to_string(),
                ..using("orders", of, false, "Order", 12)
            },
            using("letters", "", true, "send", 50),
            using("letters", "", false, "open_letter", 60),
        ],
    )
}

#[test]
fn all_tables_are_one_line_each() {
    assert_eq!(
        render_tables(&shop()),
        "\
db, read from migrations: 3 tables
  customers: 1 column  db/1.sql:1
  order_lines: 1 column, refers to orders (not certain)  db/1.sql:14
  orders: 5 columns, refers to customers  db/1.sql:5
  type order_state: new, paid  db/1.sql:4

Named by the code only, no file that was read describes it: 1 table
  a name that a query gives to a part of itself can be among them
  letters: read in 1 place, written in 1 place  app/repo.py:60
"
    );
}

#[test]
fn one_table_is_told_whole() {
    let shop = shop();
    let found = shop.find("orders");
    assert_eq!(found.len(), 1);
    assert_eq!(
        render_table(&found[0]),
        "\
orders: a table of db, read from migrations
  created  db/1.sql:5
  changed  db/2.sql:3
  changed: an index  db/2.sql:5
  comment: What a customer bought

Columns (5)
  id bigint NOT NULL, generated  db/1.sql:6
  customer_id bigint NOT NULL  db/1.sql:7
  state order_state NOT NULL, default 'new', comment: where it stands  db/1.sql:8
  gift_note (type not known), not said whether it can be NULL, in code giftNote (not certain: may not be there, or not like this)  db/2.sql:3
  total numeric(10, 2) NULL  db/1.sql:9

Keys and checks
  primary key (id)  db/1.sql:6
  check: total >= 0  db/1.sql:10
  index (customer_id, lower(state)) where state = 'new', named orders_open  db/2.sql:5

Refers to
  customer_id -> customers(id), on delete cascade, named orders_customer_fk  db/1.sql:7

Referred to by
  order_lines.order_id -> orders(id) (not certain: may not be there, or not like this)  db/1.sql:15

Types
  type order_state: new, paid  db/1.sql:4

Classes that stand for it
  Order  app/models.py:12

Read by
  load_order  app/repo.py:11
  test_load (in a test) (not certain: matched by name only)  app/repo.py:40

Written by
  save_order  app/repo.py:5
  import_orders (not certain: the code does not say in which database or schema)  app/repo.py:30
"
    );
}

#[test]
fn a_table_only_the_code_names_is_told_as_that() {
    let mut shop = shop();
    shop.fresh = false;
    assert_eq!(
        render_found(&shop.find("Letters"), &shop),
        "\
letters: only the code names this table, no file that was read describes it

Read by
  open_letter  app/repo.py:60

Written by
  send  app/repo.py:50

Files have changed since they were read.
"
    );
    shop.another_version = true;
    let text = render_found(&shop.find("Letters"), &shop);
    let last = "\nAnother version of Argus read these files, so what this one finds can be missing.\n";
    assert!(text.ends_with(last), "{text}");
}

/// A name that is no table, and what the files say about it: nobody may be told
/// that no file does.
#[test]
fn a_name_that_is_no_table_is_told_with_the_reason() {
    let tested = Use {
        test: true,
        ..using("doubles", "", false, "test_doubles", 9)
    };
    let uses = vec![
        using("active", "", false, "names", 1),
        using("active", "", true, "rename", 2),
        using("clients", "", false, "old", 3),
        using("jobs", "", true, "run", 4),
        using("samples", "", false, "show", 5),
        tested,
    ];
    let mut known = with(vec![], uses);
    let customers = || "customers".to_string();
    for (name, why, line) in [
        (
            "Active",
            WhyNoTable::View {
                reads: vec![customers(), "orders".to_string()],
            },
            4,
        ),
        ("clients", WhyNoTable::Renamed { to: customers() }, 5),
        ("doubles", WhyNoTable::Aside, 6),
        ("jobs", WhyNoTable::Dropped, 7),
        ("samples", WhyNoTable::Aside, 8),
    ] {
        known.no_tables.push(NoTable {
            name: name.to_string(),
            why,
            place: place("db/2.sql", line, ""),
        });
    }
    assert_eq!(
        render_tables(&known),
        "\
Named by the code, but no table of the databases: 4 names
  active: a view over customers, orders; read in 1 place, written in 1 place  db/2.sql:4
  clients: a table that was renamed to customers; read in 1 place  db/2.sql:5
  jobs: a table that was dropped; written in 1 place  db/2.sql:7
  samples: a table that only a test, an example or a script out of use creates; read in 1 place  db/2.sql:8
"
    );
    let found = render_table(&known.find("doubles")[0]);
    assert_eq!(
        found,
        "doubles: a table that only a test, an example or a script out of use creates  db/2.sql:6\n\n\
         Read by\n  test_doubles (in a test)  app/repo.py:9\n"
    );
}

#[test]
fn what_could_not_be_read_is_said_and_listed_up_to_five() {
    let mut shop = shop();
    let database = &mut shop.schema.databases[0];
    database.tables.truncate(1);
    database.tables[0].certain = false;
    database.enums.clear();
    shop.uses.clear();
    database.unread = (1..=5).map(|i| place("db/3.py", i, "a loop over names")).collect();
    let five = "\
db, read from migrations: 1 table, as far as the migrations could be read
  customers: 1 column (not certain: may not be there, or not like this)  db/1.sql:1
  Not read, or not the same everywhere, so more can be there or be different:
    a loop over names  db/3.py:1
    a loop over names  db/3.py:2
    a loop over names  db/3.py:3
    a loop over names  db/3.py:4
    a loop over names  db/3.py:5
";
    assert_eq!(render_tables(&shop), five);
    let one = render_table(&shop.find("customers")[0]);
    assert!(
        one.starts_with(
            "customers: a table of db, read from migrations, as far as the migrations could be read\n  \
             not certain: may not be there, or not like this\n  created  db/1.sql:1\n"
        ),
        "{one}"
    );
    assert!(
        one.contains("\nNothing that was read uses it. A use can be missed"),
        "{one}"
    );
    assert!(one.ends_with("    a loop over names  db/3.py:5\n"), "{one}");

    let unread = &mut shop.schema.databases[0].unread;
    unread.push(place("db/3.py", 6, ""));
    assert_eq!(render_tables(&shop), format!("{five}    and 1 more place\n"));
    shop.schema.databases[0].unread.push(place("db/4.py", 1, ""));
    assert_eq!(render_tables(&shop), format!("{five}    and 2 more places\n"));
    // Without a reason the place is still named.
    shop.schema.databases[0].unread = vec![place("db/4.py", 0, "")];
    assert!(render_tables(&shop).ends_with("\n    a statement  db/4.py\n"));
}

#[test]
fn tables_read_from_classes_are_how_the_code_sees_them() {
    let database = |source| Database {
        source,
        unread: vec![place("a", 1, "x")],
        tables: vec![table("notes", 3, vec![], vec![])],
        ..Database::default()
    };
    let text = |source| render_tables(&with(vec![database(source)], vec![]));
    let models = text(SchemaSource::Model);
    assert!(
        models.starts_with(
            "., read from classes: 1 table, as far as the classes could be read\n  read from classes: this is how the \
             code sees it, the database itself can be different\n  notes: 0 columns  db/1.sql:3\n"
        ),
        "{models}"
    );
    assert!(text(SchemaSource::Snapshot)
        .starts_with("., read from a schema file: 1 table, as far as the schema file could be read\n  notes:"));
    let of_models = with(vec![database(SchemaSource::Model)], vec![]);
    let one = render_table(&of_models.find("notes")[0]);
    assert!(
        one.contains("\n  read from classes: this is how the code sees it")
            && one.contains("\n  described  db/1.sql:3"),
        "{one}"
    );
}

#[test]
fn a_reference_that_leads_nowhere_is_not_certain() {
    let by_type = Key {
        to: Some(Reference {
            table: "Customer".to_string(),
            by_type: true,
            ..Reference::default()
        }),
        ..key(KeyKind::Foreign, &["customer"], 4)
    };
    let pair = Key {
        columns: vec!["a".to_string(), "b".to_string()],
        ..foreign("", "PUBLIC.notes", 6)
    };
    let notes = table("notes", 1, vec![], vec![foreign("book", "books", 3), by_type, pair]);
    let known = with(
        vec![Database {
            tables: vec![notes],
            ..Database::default()
        }],
        vec![],
    );
    let text = render_table(&known.find("notes")[0]);
    let refers = text.split_once("\nRefers to\n").unwrap().1;
    assert!(
        refers.starts_with(
            "  book -> books(id) (not certain: no file that was read describes this table)  db/1.sql:3\n  \
             customer -> the class Customer (not certain: the table of this class is not known)  db/1.sql:4\n  \
             (a, b) -> PUBLIC.notes(id)  db/1.sql:6\n\nReferred to by\n  \
             notes.(a, b) -> PUBLIC.notes(id)  db/1.sql:6\n"
        ),
        "{refers}"
    );
    let all = render_tables(&known);
    assert!(
        all.contains("notes: 0 columns, refers to books, the class Customer, PUBLIC.notes  db/1.sql:1"),
        "{all}"
    );
}

/// Three databases: two with `users`, one that refers to a table of another.
fn three() -> Known {
    let mut known = not_linked();
    let id = |database: &str, table: &str| argus_core::table_id_in(database, table);
    known.links.insert((
        id("migrations:services/mail/db", "users"),
        id("migrations:services/shop/db", "carts"),
    ));
    known
}

/// The same, where nothing says that the two belong together.
fn not_linked() -> Known {
    let database = |name: &str, source, tables| Database {
        name: name.to_string(),
        source,
        tables,
        ..Database::default()
    };
    with(
        vec![
            database(
                "services/shop/db",
                SchemaSource::Migration,
                vec![
                    table("auth.Users", 1, vec![], vec![]),
                    table("carts", 2, vec![], vec![]),
                ],
            ),
            database(
                "services/mail/db",
                SchemaSource::Migration,
                vec![table("users", 3, vec![], vec![foreign("cart", "carts", 4)])],
            ),
            database(
                "services/mail",
                SchemaSource::Model,
                vec![table("drafts", 5, vec![], vec![])],
            ),
        ],
        vec![
            using("users", "", false, "greet", 7),
            using("users", "migrations:services/mail/db", true, "join", 8),
            using("letters", "", false, "send", 9),
        ],
    )
}

#[test]
fn a_name_is_found_in_every_database_and_however_it_is_written() {
    let known = three();
    let names = |name: &str| -> Vec<(String, String)> {
        let found = known.find(name).into_iter();
        found.map(|a| (a.database.clone(), a.name.to_string())).collect()
    };
    let shop = ("migrations:services/shop/db".to_string(), "auth.Users".to_string());
    let mail = ("migrations:services/mail/db".to_string(), "users".to_string());
    for name in ["users", "Users", " \"USERS\" ", "`users`", "[users]"] {
        assert_eq!(names(name), [shop.clone(), mail.clone()], "{name}");
    }
    assert_eq!(names("auth.users"), std::slice::from_ref(&shop));
    assert_eq!(names("\"auth\".\"users\""), [shop]);
    assert_eq!(names("public.users"), std::slice::from_ref(&mail));
    assert_eq!(names("dbo.[users]"), [mail]);
    assert!(names("other.users").is_empty() && names("user").is_empty() && names("").is_empty());

    // Who uses the one and who may mean either.
    let found = known.find("users");
    let by = |i: usize| -> Vec<&str> { found[i].uses.iter().map(|u| u.by.as_str()).collect() };
    assert_eq!((by(0), by(1)), (vec!["greet"], vec!["greet", "join"]));
}

/// Code that writes `users` where two schemas of one database have such a table:
/// it is one of them, so nobody may say that no file describes it.
#[test]
fn a_name_that_fits_two_schemas_is_shown_with_both() {
    let tables = vec![table("a.users", 1, vec![], vec![]), table("b.users", 2, vec![], vec![])];
    let database = Database {
        tables,
        ..Database::default()
    };
    let known = with(vec![database], vec![using("users", "", false, "greet", 7)]);
    let all = render_tables(&known);
    assert!(!all.contains("Named by the code only"), "{all}");
    let found = known.find("users");
    assert_eq!(found.len(), 2);
    for about in &found {
        let text = render_table(about);
        assert!(
            text.ends_with(
                "\nRead by\n  greet (not certain: the code does not say in which database or schema)  app/repo.py:7\n"
            ),
            "{text}"
        );
    }
    assert_eq!(known.find("a.users").len(), 1);
    assert!(known.find("shop.public.users").is_empty());
}

#[test]
fn one_database_can_be_asked_about_and_the_others_stay_known() {
    let ids = |name: &str| -> Vec<String> {
        let known = three().only(name).unwrap();
        let ids = known.databases().map(Database::id).collect();
        ids
    };
    assert_eq!(ids("services/shop/db"), ["migrations:services/shop/db"]);
    assert_eq!(ids("shop/db/"), ["migrations:services/shop/db"]);
    assert_eq!(ids("db").len(), 2);
    assert_eq!(ids("models:services/mail"), ["models:services/mail"]);
    let no = three().only("shop").unwrap_err();
    assert_eq!(
        no,
        "There is no database `shop`. There is: migrations:services/shop/db, migrations:services/mail/db, \
         models:services/mail."
    );
    assert!(three().only("").is_err() && three().only("ices/shop/db").is_err());
    assert_eq!(
        Known::default().only("x").unwrap_err(),
        "No file that was read describes a database."
    );

    // What uses the others is not told with this one.
    let mut many = three();
    many.uses
        .push(using("carts", "migrations:services/shop/db", false, "fill", 10));
    let users = |known: &Known| -> Vec<String> { known.uses_of_asked().map(|u| u.by.clone()).collect() };
    assert_eq!(users(&many), ["send", "greet", "join", "fill"]);
    assert_eq!(users(&many.clone().only("mail/db").unwrap()), ["greet", "join"]);
    assert_eq!(users(&many.only("shop/db").unwrap()), ["greet", "fill"]);

    let mail = three().only("mail/db").unwrap();
    // `letters` may be in any database, so nothing is said about it here.
    assert_eq!(
        render_tables(&mail),
        "services/mail/db, read from migrations: 1 table\n  users: 0 columns, refers to carts  db/1.sql:3\n"
    );
    assert!(mail.find("letters").is_empty() && mail.find("carts").is_empty());
    assert_eq!(mail.closest("carts"), ["users"]);
    // The table another database has is described, also when only this one is asked about.
    let text = render_table(&mail.find("users")[0]);
    assert!(text.contains("\n  cart -> carts(id)  db/1.sql:4\n"), "{text}");
    let carts = three();
    let carts = render_table(&carts.find("carts")[0]);
    assert!(
        carts.contains("\nReferred to by\n  users.cart -> carts(id)  db/1.sql:4\n"),
        "{carts}"
    );
    // A link that only the name makes says so, at both ends.
    let mut known = three();
    known.guessed_links = known.links.clone();
    let doubt = "carts(id) (not certain: found by its name in another database)  db/1.sql:4\n";
    let text = render_table(&known.find("users")[1]);
    assert!(text.contains(&format!("\n  cart -> {doubt}")), "{text}");
    let text = render_table(&known.find("carts")[0]);
    assert!(text.contains(&format!("\n  users.cart -> {doubt}")), "{text}");
    // One name in two databases is no link between them.
    let known = not_linked();
    assert!(!render_table(&known.find("carts")[0]).contains("Referred to by"));
    assert_eq!(known.find("users")[1].not_described, ["carts"]);
}

#[test]
fn the_three_closest_names_are_offered() {
    let mut known = shop();
    assert_eq!(known.closest("order"), ["orders", "order_lines", "letters"]);
    assert_eq!(known.closest("costumer"), ["customers", "letters", "orders"]);
    known.schema.databases[0].tables[0].name = "sales.clients".to_string();
    assert_eq!(known.closest("client")[0], "sales.clients");
    assert!(Known::default().closest("order").is_empty());
}

#[test]
fn nothing_known_is_not_told_as_nothing_there() {
    assert_eq!(
        render_tables(&with(vec![], vec![])),
        "No table was found in the files that were read. A database that is set up elsewhere is not seen.\n"
    );
}

/// A key whose line nobody gives can be from a later file than the table: the
/// file of the table would be a wrong place for it.
#[test]
fn what_has_no_place_gets_none() {
    let mut notes = table("notes", 1, vec![], vec![]);
    let later = Key {
        file: "db/2.sql".to_string(),
        ..key(KeyKind::Unique, &["c"], 0)
    };
    notes.columns = vec![column("a", "text", Some(true), 0)];
    notes.keys = vec![key(KeyKind::Index, &["b"], 0), later, foreign("d", "notes", 0)];
    let known = with(
        vec![Database {
            tables: vec![notes],
            ..Database::default()
        }],
        vec![],
    );
    let text = render_table(&known.find("notes")[0]);
    for line in [
        "  a text NULL\n",
        "  index (b)\n",
        "  unique (c)  db/2.sql\n",
        "  d -> notes(id)\n",
        "  notes.d -> notes(id)\n",
    ] {
        assert!(text.contains(&format!("\n{line}")), "{line:?} in {text}");
    }
}

/// A key that follows from a rule of a library may not be there, whatever kind
/// it is; one that is written stands without a doubt.
#[test]
fn a_guessed_key_of_any_kind_is_not_certain() {
    for (kind, word) in [
        (KeyKind::Primary, "primary key"),
        (KeyKind::Unique, "unique"),
        (KeyKind::Index, "index"),
        (KeyKind::Check, "check"),
        (KeyKind::Foreign, "foreign key"),
    ] {
        for guessed in [true, false] {
            let its = Key {
                guessed,
                ..key(kind, &["a"], 3)
            };
            let known = with(
                vec![Database {
                    tables: vec![table("notes", 1, vec![], vec![its])],
                    ..Database::default()
                }],
                vec![],
            );
            let text = render_table(&known.find("notes")[0]);
            let line = text.lines().find(|l| l.contains(&format!("{word} (a)"))).unwrap();
            assert_eq!(line.contains("not certain"), guessed, "{line:?}");
        }
    }
}

/// The text of a file must not break the lines, reach the terminal or have no end.
#[test]
fn text_of_a_file_stays_in_its_line() {
    let mut notes = table(
        "no\ntes",
        1,
        vec![column("a\u{1b}[31m", "te\r\nxt", Some(true), 2)],
        vec![],
    );
    notes.comment = "中".repeat(5000);
    notes.columns[0].default = Some("'\u{7}x\n\n  y'".to_string());
    let known = with(
        vec![Database {
            tables: vec![notes],
            ..Database::default()
        }],
        vec![],
    );
    let found = known.find("no\ntes");
    let text = render_table(&found[0]);
    assert!(
        text.contains("\n  a [31m te xt NULL, default '\u{20}x y'  db/1.sql:2\n"),
        "{text}"
    );
    assert!(text.contains(&format!("  comment: {}...\n", "中".repeat(200))));
    assert!(!text.contains(|c: char| c.is_control() && c != '\n'), "{text:?}");
    assert_eq!(text.lines().next(), Some("no tes: a table of ., read from migrations"));
}

#[test]
fn a_table_that_only_tests_are_known_to_write_says_where_more_lines_are_found() {
    let told = |uses: Vec<Use>| {
        let mut known = shop();
        known.uses = uses;
        let text = render_table(&known.find("customers")[0]);
        text.lines().find(|l| l.starts_with("Only tests")).map(str::to_string)
    };
    let by = |writes: bool, test: bool| Use {
        test,
        ..using("customers", "migrations:db", writes, "save", 7)
    };
    let line = |verb: &str| {
        let question = format!("who {verb}s table customers");
        Some(format!(
            "Only tests are known to {verb} it. `argus ask \"{question}\"` also gives the lines that name it without a link."
        ))
    };
    assert_eq!(told(vec![by(false, false), by(true, true)]), line("write"));
    assert_eq!(told(vec![by(false, true), by(true, false)]), line("read"));
    assert_eq!(told(vec![by(false, true), by(true, true)]), line("use"));
    // One use in the code is enough, and a side without any use says nothing.
    assert_eq!(told(vec![by(true, true), by(true, false)]), None);
    assert_eq!(told(vec![by(false, false)]), None);
}

#[test]
fn many_uses_and_changes_end_in_a_count() {
    let mut shop = shop();
    let orders = &mut shop.schema.databases[0].tables[2];
    orders.changes = (1..=23).map(|i| place("db/2.sql", i, "")).collect();
    shop.uses = (1..=22)
        .map(|i| using("orders", "migrations:db", true, &format!("save_{i}"), i))
        .collect();
    let text = render_table(&shop.find("orders")[0]);
    assert!(
        text.contains("\n  changed 3 times before these\n  changed  db/2.sql:4\n"),
        "{text}"
    );
    assert!(text.contains("\n  changed  db/2.sql:23\n"), "{text}");
    assert!(text.contains("\n  save_20  app/repo.py:20\n  and 2 more\n"), "{text}");
}

// ---------------------------------------------------------------------------
// From the graph
// ---------------------------------------------------------------------------

fn symbol(path: &str, name: &str, line: i64) -> SymbolRec {
    SymbolRec {
        id: symbol_id(path, name, kind::FUNCTION),
        name: name.to_string(),
        qualified_name: name.to_string(),
        kind: kind::FUNCTION.to_string(),
        file_path: path.to_string(),
        start_line: line,
        end_line: line + 2,
        is_test: name.starts_with("test"),
        ..SymbolRec::default()
    }
}

#[test]
fn the_uses_are_read_from_the_edges_whatever_their_order() {
    let path = "app/repo.py";
    let symbols = vec![
        symbol(path, "load", 1),
        symbol(path, "save", 10),
        symbol(path, "test_load", 20),
    ];
    let of = "migrations:db";
    let node = |id: String, name: &str, database: &str| NodeRec::bare(&id, NodeLabel::DbTable, name, name, database);
    let notes = node(table_id_in(of, "notes"), "notes", of);
    let letters = node(table_id("letters"), "letters", "");
    let edge = |from: &SymbolRec, to: &NodeRec, edge_type, how: &str, line| EdgeRec {
        from: from.id.clone(),
        to: to.id.clone(),
        edge_type,
        confidence: 0.9,
        method: how.to_string(),
        evidence_file: path.to_string(),
        start_line: line,
        end_line: line,
    };
    let mut resolved = Resolved {
        edges: vec![
            edge(&symbols[0], &notes, EdgeType::ReadsFrom, method::STATIC, 2),
            edge(&symbols[1], &notes, EdgeType::WritesTo, method::INFERRED, 11),
            edge(&symbols[2], &notes, EdgeType::ReadsFrom, method::STATIC, 21),
            edge(&symbols[0], &letters, EdgeType::ReadsFrom, method::STATIC, 3),
        ],
        nodes: vec![notes, letters],
        ..Resolved::default()
    };
    resolved.schema.databases.push(Database {
        name: "db".to_string(),
        tables: vec![table("notes", 1, vec![], vec![])],
        ..Database::default()
    });
    let expected = vec![
        using("letters", "", false, "load", 3),
        using("notes", of, false, "load", 2),
        Use {
            test: true,
            ..using("notes", of, false, "test_load", 21)
        },
        Use {
            guessed: true,
            ..using("notes", of, true, "save", 11)
        },
    ];
    for turned in [false, true] {
        if turned {
            resolved.edges.reverse();
            resolved.nodes.reverse();
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
        let file = FileRec {
            id: file_id(path),
            path: path.to_string(),
            ..FileRec::default()
        };
        let parsed = ParsedFile {
            file: Some(file),
            symbols: symbols.clone(),
            ..ParsedFile::default()
        };
        store.insert_parsed(&parsed, "", 1).unwrap();
        store.replace_edges(&resolved, "", 1).unwrap();
        let known = known(&store, true).unwrap();
        assert_eq!(known.uses, expected);
        assert_eq!(known.schema, resolved.schema);
        // As the daemon would hand it over.
        let sent = serde_json::to_string(&known).unwrap();
        assert_eq!(serde_json::from_str::<Known>(&sent).unwrap(), known);
    }
}

/// From files to the text, through the whole pipeline, and again after a change.
#[test]
fn the_tables_of_a_folder_are_known_after_it_is_indexed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "migrations/0001_shelves.sql",
        "CREATE TABLE shelves (\n  id bigint PRIMARY KEY,\n  label text NOT NULL\n);\n",
    );
    write(
        "migrations/0002_books.sql",
        "CREATE TABLE books (\n  id bigint PRIMARY KEY,\n  shelf_id bigint NOT NULL REFERENCES shelves (id) ON DELETE CASCADE\n);\n",
    );
    write(
        "app/repo.py",
        "def add_book(db, shelf):\n    db.execute(\"INSERT INTO books (shelf_id) VALUES (1)\")\n",
    );
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let report = index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert!(report.failed.is_empty(), "{report:?}");

    let first = known(&store, true).unwrap();
    let text = render_tables(&first);
    assert!(
        text.contains("  shelves: 2 columns  migrations/0001_shelves.sql:1\n"),
        "{text}"
    );
    assert!(
        text.contains("  books: 2 columns, refers to shelves  migrations/0002_books.sql:1\n"),
        "{text}"
    );
    let books = render_table(&first.find("books")[0]);
    assert!(
        books.contains("\n  shelf_id -> shelves(id), on delete cascade"),
        "{books}"
    );
    assert!(books.contains("\nWritten by\n  add_book"), "{books}");
    let shelves = render_table(&first.find("shelves")[0]);
    assert!(
        shelves.contains("\nReferred to by\n  books.shelf_id -> shelves(id), on delete cascade"),
        "{shelves}"
    );

    // A later migration, read by a run that reads only that file.
    write(
        "migrations/0003_drop.sql",
        "ALTER TABLE shelves ADD COLUMN room text;\nDROP TABLE books;\nCREATE VIEW labels AS SELECT label FROM shelves;\n",
    );
    write(
        "app/show.py",
        "def show(db):\n    db.execute(\"SELECT label FROM labels\")\n",
    );
    let report = index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert_eq!((report.indexed, report.unchanged), (2, 3));
    let after = known(&store, true).unwrap();
    let second = render_tables(&after);
    assert!(
        second.contains("  shelves: 3 columns  migrations/0001_shelves.sql:1\n"),
        "{second}"
    );
    assert!(
        second.ends_with(
            "\nNamed by the code, but no table of the databases: 2 names\n  \
             books: a table that was dropped; written in 1 place  migrations/0003_drop.sql:2\n  \
             labels: a view over shelves; read in 1 place  migrations/0003_drop.sql:3\n"
        ),
        "{second}"
    );
    let shelves = render_table(&after.find("shelves")[0]);
    assert!(
        shelves.contains("\nRead by\n  view labels  migrations/0003_drop.sql:3\n"),
        "{shelves}"
    );
}

/// A program that creates its tables itself has no migrations to speak of.
#[test]
fn statements_in_code_are_called_that() {
    let one = |source: SchemaSource, file: &str, change: &str| {
        let mut t = table("notes", 3, vec![column("id", "int", None, 4)], vec![]);
        t.place.file = file.to_string();
        if !change.is_empty() {
            t.changes = vec![place(change, 9, "")];
        }
        let known = with(
            vec![Database {
                name: "store".into(),
                source,
                tables: vec![t],
                unread: vec![place(file, 20, "odd")],
                ..Database::default()
            }],
            vec![],
        );
        let of_all = render_tables(&known);
        let of_one = render_found(&known.find("notes"), &known);
        let end = |text: &str, start: &str| {
            let line = text.lines().next().unwrap();
            let line = line.strip_prefix(start).unwrap_or_else(|| panic!("{line}"));
            line.replace(": 1 table", "")
        };
        let said = end(&of_all, "store, ");
        assert_eq!(said, end(&of_one, "notes: a table of store, "));
        said
    };
    let in_code = "read from statements in code, as far as the statements could be read";
    let migrations = "read from migrations, as far as the migrations could be read";
    let whole = "read from a schema file, as far as the schema file could be read";
    assert_eq!(one(SchemaSource::Migration, "store/store.go", "store/open.go"), in_code);
    assert_eq!(one(SchemaSource::Snapshot, "store/store.go", ""), in_code);
    assert_eq!(
        one(SchemaSource::Migration, "store/store.go", "store/migrate.go"),
        migrations
    );
    assert_eq!(one(SchemaSource::Migration, "store/1_init.sql", ""), migrations);
    assert_eq!(one(SchemaSource::Snapshot, "store/schema.rs", ""), whole);
    assert_eq!(one(SchemaSource::Snapshot, "store/tables.sql", ""), whole);
}

/// A graph of users who rate movies, and a database of SQL with an extension
/// and an index of vectors.
fn graph_and_vectors() -> Known {
    let user = table(
        ":User",
        1,
        vec![
            column("id", "INTEGER", Some(false), 1),
            column("name", "STRING", None, 2),
        ],
        vec![Key {
            name: "user_id".to_string(),
            ..key(KeyKind::Unique, &["id"], 1)
        }],
    );
    let movie = table(
        ":Movie",
        3,
        vec![column("embedding", "", None, 3)],
        vec![Key {
            name: "moviePlots".to_string(),
            method: "vector".to_string(),
            options: "dimensions = 1536, similarity = cosine".to_string(),
            ..key(KeyKind::Index, &["embedding"], 3)
        }],
    );
    let rated = table(
        "[:RATED]",
        5,
        vec![column("stars", "INTEGER", None, 5)],
        vec![
            Key {
                line: 5,
                ..relation_end(true, ":User")
            },
            Key {
                line: 5,
                ..relation_end(false, ":Movie")
            },
        ],
    );
    let graph = Database {
        name: "graph".to_string(),
        tables: vec![movie, user, rated],
        ..Database::default()
    };
    let items = table(
        "items",
        1,
        vec![column("embedding", "vector(1536)", Some(true), 2)],
        vec![
            Key {
                name: "items_embedding_hnsw".to_string(),
                method: "hnsw".to_string(),
                ops: vec!["vector_cosine_ops".to_string()],
                options: "m = 16, ef_construction = 64".to_string(),
                ..key(KeyKind::Index, &["embedding"], 4)
            },
            Key {
                method: "btree".to_string(),
                ops: vec![String::new(), "text_pattern_ops".to_string()],
                ..key(KeyKind::Index, &["id", "lower(name)"], 5)
            },
        ],
    );
    let sql = Database {
        name: "db".to_string(),
        tables: vec![items],
        extensions: vec![
            Extension {
                name: "vector".to_string(),
                file: "db/1.sql".to_string(),
                line: 1,
                ..Extension::default()
            },
            Extension {
                name: "pg_trgm".to_string(),
                schema: "extensions".to_string(),
                file: "db/1.sql".to_string(),
                line: 2,
            },
        ],
        ..Database::default()
    };
    with(
        vec![sql, graph],
        vec![
            using(":User", "migrations:graph", false, "find_user", 3),
            using(":User", "", true, "add_user", 9),
        ],
    )
}

#[test]
fn labels_relationship_types_and_extensions_read_naturally() {
    let known = graph_and_vectors();
    assert_eq!(
        render_tables(&known),
        "\
db, read from migrations: 1 table
  items: 1 column  db/1.sql:1
  extension vector  db/1.sql:1
  extension pg_trgm, in schema extensions  db/1.sql:2

graph, read from migrations: 2 node labels, 1 relationship type
  :Movie: 1 property  db/1.sql:3
  :User: 2 properties  db/1.sql:1
  [:RATED] from :User to :Movie: 1 property  db/1.sql:5
"
    );
}

#[test]
fn a_label_and_a_relationship_type_are_told_whole() {
    let known = graph_and_vectors();
    let user = known.find(":User");
    assert_eq!(user.len(), 1);
    assert_eq!(
        render_table(&user[0]),
        "\
:User: a node label of graph, read from migrations
  created  db/1.sql:1

Properties (2)
  id INTEGER NOT NULL  db/1.sql:1
  name STRING, not said whether it can be NULL  db/1.sql:2

Keys and checks
  unique (id), named user_id  db/1.sql:1

Referred to by
  [:RATED] from :User to :Movie  db/1.sql:5

Read by
  find_user  app/repo.py:3

Written by
  add_user (not certain: the code does not say in which database or schema)  app/repo.py:9
"
    );
    let rated = known.find("[:RATED]");
    assert_eq!(
        render_table(&rated[0]),
        "\
[:RATED] from :User to :Movie: a relationship type of graph, read from migrations
  created  db/1.sql:5

Properties (1)
  stars INTEGER, not said whether it can be NULL  db/1.sql:5

Joins
  starts at :User  db/1.sql:5
  ends at :Movie  db/1.sql:5

Nothing that was read uses it. A use can be missed: a statement that is put together while the program runs.
"
    );
    let items = known.find("items");
    assert_eq!(
        render_table(&items[0]),
        "\
items: a table of db, read from migrations
  created  db/1.sql:1

Columns (1)
  embedding vector(1536) NULL  db/1.sql:2

Keys and checks
  index (embedding) using hnsw (vector_cosine_ops) with m = 16, ef_construction = 64, named items_embedding_hnsw  db/1.sql:4
  index (id, lower(name)) using btree (lower(name) text_pattern_ops)  db/1.sql:5

Nothing that was read uses it. A use can be missed: a statement that is put together while the program runs.
"
    );
    // The JSON has all of it.
    let json = serde_json::to_string(&items[0]).unwrap();
    for part in [
        r#""method":"hnsw""#,
        r#""ops":["vector_cosine_ops"]"#,
        r#""options":"m = 16, ef_construction = 64""#,
    ] {
        assert!(json.contains(part), "{part} in {json}");
    }
    let json = serde_json::to_string(&known).unwrap();
    assert!(
        json.contains(r#""extensions":[{"name":"vector","file":"db/1.sql","line":1}"#),
        "{json}"
    );
    let json = serde_json::to_string(&user[0]).unwrap();
    assert!(json.contains(r#""joins":"from :User to :Movie""#), "{json}");
}

#[test]
fn a_label_is_never_found_for_a_table_of_sql() {
    let known = graph_and_vectors();
    assert!(known.find("user").is_empty() && known.find("users").is_empty());
    assert!(known.find(":user").is_empty());
    assert_eq!(known.closest("users"), ["items"]);
    assert_eq!(known.closest(":Users"), [":User", ":Movie", "[:RATED]"]);
    assert_eq!(known.closest("user")[0], ":User");
    assert_eq!(known.closest("rated")[0], "[:RATED]");
    assert!(known.find("rated").is_empty());
}

#[test]
fn a_label_is_found_without_its_colon_when_no_table_is_called_so() {
    let known = graph_and_vectors();
    let names = |known: &Known, name: &str| -> Vec<String> {
        known.find(name).iter().map(|about| about.name.to_string()).collect()
    };
    assert_eq!(names(&known, "User"), [":User"]);
    assert_eq!(names(&known, "RATED"), ["[:RATED]"]);
    let mut with_table = graph_and_vectors();
    let sql = with_table.schema.databases.iter_mut().find(|d| d.name == "db").unwrap();
    sql.tables.push(table("User", 9, Vec::new(), Vec::new()));
    assert_eq!(names(&with_table, "User"), ["User"]);
    assert_eq!(names(&with_table, ":User"), [":User"]);
}
