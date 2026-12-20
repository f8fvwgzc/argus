//! What each statement changes.

use crate::support::*;
use argus_core::schema::{Key, KeyKind, SchemaOp, TableDef};

/// The operations, each in a migration of its own.
fn run(ops: Vec<SchemaOp>) -> argus_core::schema::Database {
    let mut f = Files::new();
    for (n, op) in ops.into_iter().enumerate() {
        f.migration(&format!("m/{:04}_x.sql", n + 1), op);
    }
    f.only()
}

#[test]
fn a_table_keeps_its_place_and_its_changes_in_order() {
    let db = run(vec![
        create("orders", &["id uuid", "total int"]),
        add("Orders", "note text"),
        change_type("orders", "TOTAL", "numeric(10, 2)"),
        drop_column("orders", "note"),
        SchemaOp::Comment {
            table: "orders".into(),
            column: String::new(),
            text: "what was bought".into(),
        },
        SchemaOp::Comment {
            table: "orders".into(),
            column: "total".into(),
            text: "with tax".into(),
        },
    ]);
    let t = table_of(&db, "orders");
    assert_eq!(names(t), ["id", "total"]);
    assert_eq!(column_of(t, "total").data_type, "numeric(10, 2)");
    assert_eq!(
        (t.comment.as_str(), column_of(t, "total").comment.as_str()),
        ("what was bought", "with tax")
    );
    assert_eq!((t.place.file.as_str(), t.place.line), ("m/0001_x.sql", 1));
    assert_eq!(changes(t), ["m/0002_x.sql:1", "m/0003_x.sql:1", "m/0004_x.sql:1"]);
    assert!(t.certain && t.columns.iter().all(|c| c.certain));
    assert_eq!(db.source, argus_core::schema::SchemaSource::Migration);
}

#[test]
fn a_statement_with_several_actions_is_one_change() {
    let mut f = Files::new();
    f.migration("m/1.sql", create("a", &["x"]));
    f.migration("m/2.sql", add("a", "y")).line = 3;
    f.migration("m/2.sql", add("a", "z")).line = 3;
    f.migration("m/2.sql", add("a", "w")).line = 9;
    assert_eq!(changes(table_of(&f.only(), "a")), ["m/2.sql:3", "m/2.sql:9"]);
}

#[test]
fn what_a_change_does_not_say_stays() {
    let change = |nullable, default: Option<&str>| SchemaOp::ChangeColumn {
        table: "a".into(),
        column: "x".into(),
        data_type: None,
        nullable,
        default: default.map(str::to_string),
    };
    let mut first = column("x int");
    first.nullable = Some(true);
    let def = TableDef {
        name: "a".into(),
        columns: vec![first],
        ..TableDef::default()
    };
    let steps = vec![
        SchemaOp::CreateTable(def),
        change(Some(false), None),
        change(None, Some("7")),
    ];
    let db = run(steps.clone());
    let x = &db.tables[0].columns[0];
    assert_eq!(
        (x.data_type.as_str(), x.nullable, x.default.as_deref()),
        ("int", Some(false), Some("7"))
    );
    let db = run(steps.into_iter().chain([change(None, Some(""))]).collect());
    assert_eq!(db.tables[0].columns[0].default, None, "an empty default takes it away");
}

#[test]
fn a_dropped_table_is_gone_and_can_come_back() {
    let db = run(vec![
        create("a", &["x"]),
        create("b", &["x"]),
        drop_table("A"),
        drop_table("never_there"),
    ]);
    assert_eq!(table_names(&db), ["b"]);
    let db = run(vec![create("a", &["x"]), drop_table("a"), create("a", &["y"])]);
    let a = table_of(&db, "a");
    assert_eq!(
        (names(a), a.certain, a.place.file.as_str()),
        (vec!["y"], true, "m/0003_x.sql")
    );
    assert!(a.changes.is_empty());
}

#[test]
fn renaming_a_table_carries_its_keys_and_the_references_to_it() {
    let db = run(vec![
        create_with(
            "users",
            &["id", "boss"],
            vec![primary(&["id"]), foreign(&["boss"], "users", &["id"])],
        ),
        create_with(
            "orders",
            &["id", "user_id"],
            vec![foreign(&["user_id"], "Users", &["id"])],
        ),
        rename_table("users", "people"),
        add("people", "name"),
        add_key("orders", foreign(&["id"], "people", &[])),
    ]);
    assert_eq!(table_names(&db), ["orders", "people"]);
    assert_eq!(
        keys(table_of(&db, "people")),
        ["Foreign (boss) -> people(id)", "Primary (id)"]
    );
    assert_eq!(
        keys(table_of(&db, "orders")),
        ["Foreign (id) -> people()", "Foreign (user_id) -> people(id)"]
    );
    assert!(db.tables.iter().all(|t| t.certain));
}

#[test]
fn renaming_a_column_carries_its_keys_and_the_references_to_it() {
    let mut partial = index("recent", &["lower(Email)", "data->>'email'"]);
    partial.condition = "email IS NOT NULL AND \"email\" <> 'email' AND e_email > 0".into();
    let db = run(vec![
        create_with("users", &["id", "email", "e_email"], vec![primary(&["ID"]), partial]),
        create_with("orders", &["user_id"], vec![foreign(&["user_id"], "users", &["id"])]),
        rename_column("users", "id", "uid"),
        rename_column("users", "Email", "mail"),
        rename_column("orders", "user_id", "buyer"),
    ]);
    let users = table_of(&db, "users");
    assert_eq!(names(users), ["uid", "mail", "e_email"]);
    assert_eq!(
        keys(users),
        [
            "Index recent(lower(mail), data->>'email') where mail IS NOT NULL AND \"mail\" <> 'email' AND e_email > 0",
            "Primary (uid)"
        ]
    );
    assert_eq!(keys(table_of(&db, "orders")), ["Foreign (buyer) -> users(uid)"]);
}

#[test]
fn dropping_a_column_drops_the_keys_over_it() {
    let mut active = index("active", &["id"]);
    active.condition = "gone IS NULL".into();
    let mut positive = key(KeyKind::Check, "", &[]);
    positive.condition = "gone > 0 OR total > 0".into();
    let mut quoted = index("quoted", &["id"]);
    quoted.condition = "kind = 'gone'".into();
    let all = vec![
        primary(&["id"]),
        index("both", &["id", "gone"]),
        index("folded", &["lower(gone)"]),
        active,
        positive,
        quoted,
        index("near", &["gone_at"]),
        foreign(&["gone"], "other", &["id"]),
    ];
    let db = run(vec![
        create("other", &["id"]),
        create_with("a", &["id", "gone", "gone_at", "total", "kind"], all),
        create_with("b", &["a_gone"], vec![foreign(&["a_gone"], "a", &["gone"])]),
        drop_column("a", "gone"),
    ]);
    assert_eq!(
        keys(table_of(&db, "a")),
        [
            "Index near(gone_at)",
            "Index quoted(id) where kind = 'gone'",
            "Primary (id)"
        ]
    );
    assert!(keys(table_of(&db, "b")).is_empty(), "nothing is left to point at");
}

#[test]
fn a_table_that_is_there_is_not_created_again() {
    let db = run(vec![
        create("a", &["x"]),
        create_if_missing("A", &["x", "y"]),
        create_if_missing("b", &["z"]),
    ]);
    let a = table_of(&db, "a");
    assert_eq!((names(a), a.certain, a.changes.len()), (vec!["x"], true, 0));
    assert_eq!(names(table_of(&db, "b")), ["z"]);
}

#[test]
fn a_second_plain_create_means_something_was_missed() {
    let db = run(vec![create("a", &["x"]), create("a", &["x"])]);
    assert!(db.tables[0].certain, "both say the same");
    let db = run(vec![create("a", &["x"]), create("a", &["x", "y"])]);
    assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["x", "y"], false));
}

#[test]
fn a_change_of_a_table_nobody_created_makes_it_uncertain() {
    for op in [
        add("a", "x"),
        rename_column("a", "w", "x"),
        change_type("a", "x", "int"),
    ] {
        let db = run(vec![op]);
        assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["x"], false));
    }
    for op in [
        drop_column("a", "x"),
        add_key("a", index("i", &["x"])),
        drop_key("a", "i"),
        rename_table("b", "a"),
        unread("a", "a partition"),
    ] {
        let db = run(vec![op]);
        assert_eq!(table_names(&db), ["a"]);
        assert!(!db.tables[0].certain);
    }
    // Created after all: both are kept, and the order stays in doubt.
    let db = run(vec![add("a", "late"), create("a", &["id", "Late"])]);
    assert_eq!(
        (names(&db.tables[0]), db.tables[0].certain),
        (vec!["id", "Late"], false)
    );
}

#[test]
fn a_change_of_a_column_nobody_created_makes_it_uncertain() {
    let db = run(vec![create("a", &["x"]), change_type("a", "y", "int")]);
    let a = &db.tables[0];
    assert_eq!((names(a), a.certain), (vec!["x", "y"], false));
    assert!(column_of(a, "x").certain && !column_of(a, "y").certain);
    // Dropping what is not there changes nothing (`DROP COLUMN IF EXISTS`).
    let db = run(vec![create("a", &["x"]), drop_column("a", "y"), drop_key("a", "nope")]);
    assert!(db.tables[0].certain);
    // Adding what is there changes nothing (`ADD COLUMN IF NOT EXISTS`). With
    // another type, one of the two is not how it is.
    let db = run(vec![create("a", &["x int"]), add("a", "X INT")]);
    assert_eq!(types(&db.tables[0]), ["x int"]);
    assert!(db.tables[0].certain && db.tables[0].changes.is_empty());
    let db = run(vec![create("a", &["x int"]), add("a", "X text")]);
    assert_eq!(
        (types(&db.tables[0]), db.tables[0].certain),
        (vec!["x int".into()], false)
    );
}

/// Each column with its type.
fn types(table: &argus_core::schema::Table) -> Vec<String> {
    let each = table.columns.iter().map(|c| format!("{} {}", c.name, c.data_type));
    each.collect()
}

#[test]
fn what_is_there_already_is_not_changed_by_adding_it_again() {
    // `if not column_exists(...)`: it is there, so nothing happens.
    let mut f = Files::new();
    f.migration("m/1.sql", create_with("a", &["x int"], vec![index("i", &["x"])]));
    f.migration("m/2.sql", add("a", "x  INT")).certain = false;
    f.migration("m/2.sql", add_key("a", index("I", &["X"]))).certain = false;
    let db = f.only();
    assert!(db.tables[0].certain && db.tables[0].changes.is_empty());
    assert_eq!(keys(&db.tables[0]), ["Index i(x)"]);
    assert!(!db.tables[0].keys[0].guessed);
    // Each difference alone: one of the two is not how it is.
    let mut first = column("x int");
    first.nullable = Some(true);
    let start = SchemaOp::CreateTable(TableDef {
        name: "a".into(),
        columns: vec![first.clone()],
        ..TableDef::default()
    });
    for (nullable, default, certain) in [
        (Some(true), None, true),
        (None, None, true),
        (Some(false), None, false),
        (Some(true), Some("0"), false),
    ] {
        let mut second = first.clone();
        second.nullable = nullable;
        second.default = default.map(str::to_string);
        let again = SchemaOp::AddColumn {
            table: "A".into(),
            column: second,
        };
        let db = run(vec![start.clone(), again]);
        assert_eq!(db.tables[0].certain, certain, "{nullable:?} {default:?}");
        assert_eq!(db.tables[0].columns[0].default, None, "the first one stays");
    }
}

#[test]
fn a_second_key_of_one_name_that_says_something_else_is_a_doubt() {
    let with = |key: Key| create_with("a", &["x", "y"], vec![key]);
    let mut partial = index("i", &["x"]);
    partial.condition = "y > 0".into();
    let mut cascade = Key {
        name: "f".into(),
        ..foreign(&["x"], "b", &["id"])
    };
    let plain = cascade.clone();
    cascade.to.as_mut().expect("a reference").on_delete = "cascade".into();
    for (first, second, certain) in [
        (index("i", &["x"]), index("i", &["X"]), true),
        (index("i", &["x"]), index("i", &["y"]), false),
        (index("i", &["x"]), key(KeyKind::Unique, "i", &["x"]), false),
        (index("i", &["x"]), partial, false),
        (plain.clone(), plain.clone(), true),
        (plain, cascade, false),
    ] {
        let db = run(vec![create("b", &["id"]), with(first), add_key("a", second.clone())]);
        let a = table_of(&db, "a");
        assert_eq!((a.keys.len(), a.certain), (1, certain), "{second:?}");
    }
    // Another primary key: the first one must have been taken away before.
    let db = run(vec![with(primary(&["x"])), add_key("a", primary(&["y"]))]);
    assert!(!db.tables[0].certain);
    let db = run(vec![
        with(primary(&["x"])),
        drop_key("a", "PRIMARY"),
        add_key("a", primary(&["y"])),
    ]);
    assert!(db.tables[0].certain);
}

#[test]
fn an_unread_statement_makes_its_table_uncertain_and_is_listed() {
    let db = run(vec![
        create("a", &["x"]),
        create("b", &["x"]),
        unread("A", "a rule"),
        unread("", "a block of code"),
    ]);
    assert!(!table_of(&db, "a").certain);
    assert!(table_of(&db, "b").certain);
    let listed: Vec<(&str, i64, &str)> = db
        .unread
        .iter()
        .map(|p| (p.file.as_str(), p.line, p.what.as_str()))
        .collect();
    assert_eq!(
        listed,
        [("m/0003_x.sql", 1, "a rule"), ("m/0004_x.sql", 1, "a block of code")]
    );
}

#[test]
fn what_may_not_happen_is_never_certain() {
    let mut f = Files::new();
    f.migration("m/1.sql", create("a", &["x", "y"]));
    f.migration("m/1.sql", create("b", &["x"]));
    f.migration("m/1.sql", create("c", &["x"]));
    f.migration("m/2.sql", add("a", "z")).certain = false;
    f.migration("m/2.sql", drop_column("a", "y")).certain = false;
    f.migration("m/2.sql", drop_table("b")).certain = false;
    f.migration("m/2.sql", create("c", &["x", "y"])).certain = false;
    f.migration("m/2.sql", create("d", &["x"])).certain = false;
    let db = f.only();
    let a = table_of(&db, "a");
    assert_eq!((names(a), a.certain), (vec!["x", "y", "z"], false));
    let certain: Vec<bool> = a.columns.iter().map(|c| c.certain).collect();
    assert_eq!(certain, [true, false, false]);
    assert!(!table_of(&db, "b").certain, "it may still be there");
    // `if not has_table("c")`: it is there, so nothing happens.
    assert_eq!(
        (names(table_of(&db, "c")), table_of(&db, "c").certain),
        (vec!["x"], true)
    );
    assert!(!table_of(&db, "d").certain);
    // Created for sure afterwards: whatever came before, this is how it looks.
    f.migration("m/3.sql", create("b", &["w"]));
    let db = f.only();
    assert_eq!(
        (names(table_of(&db, "b")), table_of(&db, "b").certain),
        (vec!["w"], true)
    );
}

#[test]
fn keys_are_dropped_by_the_name_they_have_or_get() {
    let named = |name: &str| drop_key("a", name);
    let all = vec![
        primary(&["id"]),
        key(KeyKind::Unique, "", &["x", "y"]),
        key(KeyKind::Unique, "One", &["x"]),
        foreign(&["x"], "b", &[]),
        key(KeyKind::Check, "", &["x"]),
        index("", &["y"]),
    ];
    let start = || create_with("a", &["id", "x", "y"], all.clone());
    assert_eq!(run(vec![start()]).tables[0].keys.len(), 6);
    for name in [
        "a_pkey",
        "PRIMARY",
        "a_x_y_key",
        "one",
        "a_x_fkey",
        "a_x_check",
        "a_y_idx",
    ] {
        let db = run(vec![start(), named(name)]);
        assert_eq!((db.tables[0].keys.len(), db.tables[0].certain), (5, true), "{name}");
    }
    // PostgreSQL keeps the name of a key when its table or column is renamed.
    let db = run(vec![
        start(),
        rename_table("a", "c"),
        rename_column("c", "x", "z"),
        drop_key("c", "a_x_y_key"),
    ]);
    assert_eq!(db.tables[0].keys.len(), 5);
    // A name that none has: it may be what another product calls one of them.
    assert!(!run(vec![start(), named("uq_1")]).tables[0].certain);
    let db = run(vec![
        create_with("a", &["x"], vec![primary(&["x"]), index("i", &["x"])]),
        named("uq_1"),
    ]);
    assert!(db.tables[0].certain, "all others have a name");
    // Without the table, by a name only one has.
    assert!(run(vec![
        create_with("a", &["x"], vec![index("i", &["x"])]),
        drop_key("", "shop.I"),
    ])
    .tables[0]
        .keys
        .is_empty());
    let db = run(vec![
        create_with("a", &["x"], vec![index("i", &["x"])]),
        create_with("b", &["x"], vec![index("i", &["x"])]),
        drop_key("", "i"),
    ]);
    assert!(
        db.tables.iter().all(|t| t.keys.len() == 1 && !t.certain),
        "either can be meant"
    );
}

#[test]
fn postgresql_makes_the_name_of_a_key_from_what_it_is_about() {
    let checked = |condition: &str| Key {
        condition: condition.into(),
        ..key(KeyKind::Check, "", &[])
    };
    let long = "a_name_of_forty_letters_for_a_table_here";
    let column = "another_name_of_forty_letters_for_a_colu";
    for (table, of, name) in [
        // A check over the table that names one column, twice.
        ("a", checked("x > 0 OR x < -5"), "a_x_check"),
        ("a", checked("x > y"), "a_check"),
        ("a", checked("true"), "a_check"),
        ("a", index("", &["lower(x)", "y"]), "a_lower_y_idx"),
        ("a", index("", &["x DESC"]), "a_x_idx"),
        ("a", index("", &["(x + 1)"]), "a_expr_idx"),
        ("s.a", key(KeyKind::Unique, "", &["x"]), "a_x_key"),
        // Not longer than 63 bytes: the longer part is cut first.
        (
            long,
            key(KeyKind::Unique, "", &[column]),
            "a_name_of_forty_letters_for_a_another_name_of_forty_letters_key",
        ),
    ] {
        let start = create_with(table, &["x", "y", column], vec![of]);
        let db = run(vec![start, drop_key(table, name)]);
        assert!(db.tables[0].keys.is_empty() && db.tables[0].certain, "{name}");
    }
}

#[test]
fn a_key_that_is_there_is_not_added_again() {
    let db = run(vec![
        create_with("a", &["x", "y"], vec![index("i", &["x"]), index("", &["y"])]),
        add_key("a", index("I", &["y"])),
        add_key("a", index("", &["Y"])),
        add_key("a", index("j", &["y"])),
    ]);
    assert_eq!(keys(&db.tables[0]), ["Index (y)", "Index i(x)", "Index j(y)"]);
}

#[test]
fn a_table_has_one_primary_key_and_its_columns_are_not_null() {
    let db = run(vec![
        create_with("a", &["x", "y"], vec![primary(&["x"])]),
        drop_key("a", "a_pkey"),
        add_key("a", key(KeyKind::Primary, "pk_a", &["x", "y"])),
    ]);
    assert_eq!(keys(&db.tables[0]), ["Primary pk_a(x, y)"]);
    assert!(db.tables[0].columns.iter().all(|c| c.nullable == Some(false)));
    let db = run(vec![
        create_with("a", &["x", "y"], vec![primary(&["x"])]),
        add_key("a", primary(&["y"])),
    ]);
    assert_eq!(keys(&db.tables[0]), ["Primary (y)"]);
}

#[test]
fn a_reference_can_come_before_its_table() {
    let db = run(vec![
        create_with("a", &["b_id"], vec![foreign(&["b_id"], "b", &["id"])]),
        create("B", &["id"]),
        rename_table("b", "c"),
        rename_column("c", "id", "key"),
        create_with("d", &["x"], vec![foreign(&["x"], "auth.users", &["id"])]),
    ]);
    assert_eq!(keys(table_of(&db, "a")), ["Foreign (b_id) -> c(key)"]);
    assert_eq!(
        keys(table_of(&db, "d")),
        ["Foreign (x) -> auth.users(id)"],
        "as it is written"
    );
}

#[test]
fn a_table_that_is_built_anew_under_its_old_name_keeps_the_references() {
    // What SQLite needs to change a column, and the tools write for it.
    let parent: Key = foreign(&["parent"], "users", &["id"]);
    let db = run(vec![
        create_with("users", &["id", "parent"], vec![parent.clone()]),
        create_with("orders", &["user_id"], vec![foreign(&["user_id"], "users", &["id"])]),
        create_with("new_users", &["id", "parent", "name"], vec![parent]),
        drop_table("users"),
        rename_table("new_users", "users"),
    ]);
    assert_eq!(table_names(&db), ["orders", "users"]);
    let users = table_of(&db, "users");
    assert_eq!((names(users), users.certain), (vec!["id", "parent", "name"], true));
    assert_eq!(keys(users), ["Foreign (parent) -> users(id)"]);
    assert_eq!(keys(table_of(&db, "orders")), ["Foreign (user_id) -> users(id)"]);
    // What the new one has can be renamed, and a column that went has no keys.
    let db = run(vec![
        create("users", &["id", "code"]),
        create_with(
            "orders",
            &["user_id", "user_code"],
            vec![
                foreign(&["user_id"], "users", &["id"]),
                foreign(&["user_code"], "users", &["code"]),
            ],
        ),
        drop_column("users", "code"),
        create("users_2", &["id"]),
        drop_table("users"),
        rename_table("users_2", "users"),
        rename_column("users", "id", "uid"),
        drop_table("users"),
        create("users", &["uid"]),
        rename_table("users", "people"),
    ]);
    assert_eq!(keys(table_of(&db, "orders")), ["Foreign (user_id) -> people(uid)"]);
    // Dropped with its references, which are made again by hand.
    let again = foreign(&["user_id"], "users", &["id"]);
    let db = run(vec![
        create("users", &["id"]),
        create_with("orders", &["user_id"], vec![again.clone()]),
        drop_table("users"),
        create("users", &["id"]),
        add_key("orders", again),
    ]);
    assert_eq!(keys(table_of(&db, "orders")), ["Foreign (user_id) -> users(id)"]);
    // Dropped and never built again: no reference to it can be left.
    let db = run(vec![
        create("users", &["id"]),
        create_with("orders", &["user_id"], vec![foreign(&["user_id"], "users", &["id"])]),
        drop_table("users"),
    ]);
    assert!(keys(table_of(&db, "orders")).is_empty());
}

#[test]
fn what_another_file_adds_names_that_file() {
    let mut f = Files::new();
    let mut first = primary(&["id"]);
    first.line = 7;
    let mut own = column("id");
    own.line = 5;
    let start = SchemaOp::CreateTable(TableDef {
        name: "a".into(),
        columns: vec![own, column("x")],
        keys: vec![first],
        ..TableDef::default()
    });
    f.migration("m/1.sql", create("other", &["id"]));
    f.migration("m/1.sql", start);
    f.migration("m/1.sql", add("a", "y"));
    f.migration("m/2.sql", add("a", "z"));
    f.migration("m/2.sql", add_key("a", index("i", &["x"])));
    f.migration("m/2.sql", rename_column("a", "x", "w"));
    let db = f.only();
    let a = table_of(&db, "a");
    let columns: Vec<(&str, &str, i64)> = a
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.file.as_str(), c.line))
        .collect();
    // A line nobody gave is the one of the statement.
    assert_eq!(
        columns,
        [("id", "", 5), ("w", "", 11), ("y", "", 21), ("z", "m/2.sql", 1)],
        "a column keeps the place it was added at"
    );
    let keys: Vec<(&str, i64)> = a.keys.iter().map(|k| (k.file.as_str(), k.line)).collect();
    assert_eq!(keys, [("", 7), ("m/2.sql", 11)]);
}

#[test]
fn a_marker_of_the_order_is_not_listed() {
    let db = run(vec![create("a", &["x"]), SchemaOp::default()]);
    assert!(db.unread.is_empty() && db.tables[0].certain);
    let mut f = Files::new();
    f.migration("m/1.sql", SchemaOp::default());
    f.model("n/a.py", SchemaOp::default());
    assert!(f.schema().databases.is_empty());
}

#[test]
fn a_key_of_a_statement_that_may_not_run_is_a_guess() {
    let mut f = Files::new();
    f.migration("m/1.sql", create("a", &["x"]));
    f.migration("m/2.sql", add_key("a", index("i", &["x"]))).certain = false;
    let db = f.only();
    let a = &db.tables[0];
    assert!(a.keys[0].guessed && a.certain, "only the index is in doubt");
    // Whether `x` can be NULL is in doubt too.
    f.migration("m/3.sql", add_key("a", primary(&["x"]))).certain = false;
    let db = f.only();
    assert!(db.tables[0].keys[1].guessed && !db.tables[0].certain);
    // A table that is known from its key alone is as sure as the statement.
    let mut f = Files::new();
    f.migration("m/1.sql", add_key("b", index("i", &["x"]))).certain = false;
    assert!(!f.only().tables[0].certain);
}

#[test]
fn a_name_is_the_same_with_and_without_the_usual_schema() {
    let db = run(vec![create("main.users", &["id"]), add("USERS", "name")]);
    assert_eq!(names(table_of(&db, "main.users")), ["id", "name"]);
    let db = run(vec![
        create("public.users", &["id"]),
        add("users", "name"),
        create_with("orders", &["u"], vec![foreign(&["u"], "USERS", &[])]),
        create("dbo.items", &["id"]),
        add("items", "name"),
        rename_table("dbo.items", "goods"),
    ]);
    assert_eq!(table_names(&db), ["dbo.goods", "orders", "public.users"]);
    assert_eq!(names(table_of(&db, "public.users")), ["id", "name"]);
    assert_eq!(names(table_of(&db, "dbo.goods")), ["id", "name"]);
    assert_eq!(keys(table_of(&db, "orders")), ["Foreign (u) -> public.users()"]);
    assert!(db.tables.iter().all(|t| t.certain));
}

#[test]
fn another_schema_is_another_table() {
    let db = run(vec![
        create("users", &["id"]),
        create("auth.users", &["id"]),
        add("auth.users", "secret"),
        add("users", "name"),
    ]);
    assert_eq!(names(table_of(&db, "auth.users")), ["id", "secret"]);
    assert_eq!(names(table_of(&db, "users")), ["id", "name"]);
    // Only one can be meant, through a search path this does not read.
    let db = run(vec![
        create("app.users", &["id"]),
        add("users", "name"),
        drop_table("users"),
    ]);
    assert_eq!(
        (names(&db.tables[0]), db.tables[0].certain),
        (vec!["id", "name"], false)
    );
}

#[test]
fn a_rename_onto_a_table_that_is_there_means_something_was_missed() {
    let db = run(vec![create("a", &["x"]), create("b", &["y"]), rename_table("a", "b")]);
    assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["x"], false));
    let db = run(vec![create("a", &["x", "y"]), rename_column("a", "x", "y")]);
    assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["y"], false));
    let db = run(vec![
        create("a", &["x"]),
        rename_table("a", "A"),
        rename_column("A", "x", "X"),
    ]);
    assert_eq!((db.tables[0].name.as_str(), names(&db.tables[0])), ("A", vec!["X"]));
    assert!(db.tables[0].certain);
}

#[test]
fn enums_are_created_changed_and_dropped() {
    let value = |name: &str, value: &str| SchemaOp::AddEnumValue {
        name: name.into(),
        value: value.into(),
    };
    let db = run(vec![
        create_enum("status", &["new", "paid"]),
        value("Status", "sent"),
        value("status", "new"),
        create_enum("old", &["x"]),
        SchemaOp::DropEnum { name: "OLD".into() },
        value("missing", "x"),
    ]);
    assert_eq!(db.enums.len(), 1);
    assert_eq!(enum_of(&db, "status").values, ["new", "paid", "sent"]);
    assert_eq!(enum_of(&db, "status").place.file, "m/0001_x.sql");
    assert_eq!(db.unread.len(), 1, "a value of an enum nobody created");
}

#[test]
fn an_enum_that_is_replaced_keeps_its_name_in_the_columns() {
    // The model has no operation for this: a reader gives it as a table's.
    let db = run(vec![
        create_enum("Status", &["new"]),
        create("a", &["state Status", "past Status[]", "other text"]),
        create_enum("Status_new", &["new", "paid"]),
        change_type("a", "state", "status_new"),
        change_type("a", "past", "Status_new[]"),
        rename_table("Status", "Status_old"),
        rename_table("Status_new", "Status"),
        SchemaOp::DropEnum {
            name: "Status_old".into(),
        },
    ]);
    assert_eq!(table_names(&db), ["a"]);
    assert_eq!(enum_of(&db, "Status").values, ["new", "paid"]);
    assert_eq!(db.enums.len(), 1);
    let types: Vec<&str> = db.tables[0].columns.iter().map(|c| c.data_type.as_str()).collect();
    assert_eq!(types, ["Status", "Status[]", "text"]);
    assert!(db.tables[0].certain);
}

#[test]
fn a_table_like_another_has_its_columns() {
    let like = SchemaOp::CreateTable(TableDef {
        name: "b".into(),
        includes: vec!["a".into()],
        columns: columns(&["z"]),
        ..TableDef::default()
    });
    let db = run(vec![create("a", &["x", "y"]), like, add("a", "later")]);
    assert_eq!(names(table_of(&db, "b")), ["x", "y", "z"]);
}

#[test]
fn a_column_without_a_name_is_left_out_of_its_table() {
    let db = run(vec![create("a", &["x", "", "y"])]);
    assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["x", "y"], false));
}

#[test]
fn statements_without_a_name_are_reported() {
    let db = run(vec![create("", &["x"]), create("a", &["x"]), drop_key("a", "")]);
    assert_eq!(table_names(&db), ["a"]);
    assert!(!db.tables[0].certain, "which key is not known");
    assert_eq!(db.unread.len(), 2);
}

#[test]
fn a_snapshot_is_replayed_like_a_migration() {
    let mut f = Files::new();
    f.snapshot(
        "db/structure.sql",
        create_with("a", &["b_id"], vec![foreign(&["b_id"], "b", &["id"])]),
    );
    f.snapshot("db/structure.sql", create("b", &["id"]));
    f.snapshot("db/structure.sql", add_key("b", primary(&["id"])));
    let db = f.only();
    assert_eq!(keys(table_of(&db, "b")), ["Primary (id)"]);
    assert_eq!(keys(table_of(&db, "a")), ["Foreign (b_id) -> b(id)"]);
}
