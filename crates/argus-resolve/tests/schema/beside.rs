//! Files with a whole schema beside the migrations of the same database.

use crate::support::*;
use argus_core::schema::{EnumDef, Place, SchemaOp, SchemaSource};

const MIGRATIONS: SchemaSource = SchemaSource::Migration;
const SNAPSHOT: SchemaSource = SchemaSource::Snapshot;

#[test]
fn the_schema_of_a_client_and_its_migrations_are_one_database() {
    let mut f = Files::new();
    f.migration(
        "prisma/migrations/20240101_init/migration.sql",
        create("User", &["id int", "created_at date"]),
    );
    f.migration(
        "prisma/migrations/20240102_more/migration.sql",
        add("User", "name text"),
    );
    f.snapshot("prisma/schema.prisma", class("User", "User", &["id Int"], &[]));
    if let SchemaOp::CreateTable(def) = &mut f.sites.last_mut().unwrap().op {
        def.columns.push(behind("created_at DateTime", "createdAt"));
        def.columns.push(column("name String"));
    }
    let schema = f.schema();
    assert_eq!(database_names(&schema), [(MIGRATIONS, "prisma/migrations")]);
    let user = table_of(database(&schema, "prisma/migrations"), "User");
    // The migrations say what it is, and the client what it is called in code.
    let types: Vec<(&str, &str, &str)> = user
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.data_type.as_str(), c.field.as_str()))
        .collect();
    assert_eq!(
        types,
        [
            ("id", "int", ""),
            ("created_at", "date", "createdAt"),
            ("name", "text", "")
        ]
    );
    assert_eq!(user.place.file, "prisma/migrations/20240101_init/migration.sql");
    let model = Place {
        file: "prisma/schema.prisma".into(),
        line: 1,
        what: "User".into(),
    };
    assert_eq!(user.models, [model]);
    assert!(user.certain);
    assert!(said(&schema).is_empty());
}

#[test]
fn what_only_the_schema_of_a_client_has_is_not_certain_and_said() {
    let mut f = Files::new();
    f.migration(
        "prisma/migrations/1_init/migration.sql",
        create("users", &["id int", "old int"]),
    );
    f.migration("prisma/migrations/1_init/migration.sql", create("posts", &["id int"]));
    f.migration("prisma/migrations/2_less/migration.sql", drop_column("users", "old"));
    f.snapshot(
        "prisma/schema.prisma",
        create("users", &["id Int", "old Int", "email String", "age Int"]),
    );
    f.snapshot("prisma/schema.prisma", create("posts", &["id Int"]));
    f.snapshot("prisma/schema.prisma", create("drafts", &["id Int"]));
    let schema = f.schema();
    let of = |name: &str| table_of(database(&schema, "prisma/migrations"), name);
    assert_eq!(schema.databases.len(), 1);
    assert_eq!((names(of("users")), of("users").certain), (vec!["id"], false));
    assert!(of("posts").certain);
    assert_eq!((names(of("drafts")), of("drafts").certain), (vec!["id"], false));
    assert_eq!(
        said(&schema),
        [
            "the table drafts is here, and no migration creates it",
            "users has email, age here, and no migration adds it",
        ]
    );
}

#[test]
fn a_table_that_the_migrations_took_away_does_not_come_back() {
    let mut f = Files::new();
    f.migration("db/migrations/1.sql", create("users", &["id int"]));
    f.migration("db/migrations/1.sql", create("logs", &["id int"]));
    f.migration("db/migrations/2.sql", drop_table("logs"));
    f.snapshot("db/schema.sql", create("users", &["id int"]));
    f.snapshot("db/schema.sql", create("logs", &["id int"]));
    let schema = f.schema();
    assert_eq!(table_names(&schema.databases[0]), ["users"]);
    assert!(table_of(database(&schema, "db/migrations"), "users").certain);
    assert_eq!(
        said(&schema),
        ["the table logs is here, and the migrations take it away"]
    );
}

/// The first version of a schema, and the steps since; or what a program creates
/// when there is nothing, and how it changes what is there.
#[test]
fn migrations_change_the_tables_that_a_file_beside_them_creates() {
    for (whole, steps) in [
        ("db/schema.sql", "db/migrations/7_more.sql"),
        ("db/migrations/schema.sql", "db/migrations/7_more.sql"),
        ("schema.sql", "migrations/7_more.sql"),
        ("supabase/schemas/all.sql", "supabase/migrations/7_more.sql"),
        ("store/store.go", "store/store.go"),
        ("store/tables.go", "store/7_open.go"),
    ] {
        let mut f = Files::new();
        f.snapshot(whole, create("orders", &["id int", "note text"]));
        f.snapshot(whole, create("items", &["id int"]));
        f.migration(steps, add("orders", "total int"));
        f.migration(steps, drop_column("orders", "note"));
        let schema = f.schema();
        assert_eq!(schema.databases.len(), 1, "{whole}: {schema:#?}");
        assert_eq!(schema.databases[0].source, MIGRATIONS);
        let name = schema.databases[0].name.as_str();
        let orders = table_of(database(&schema, name), "orders");
        assert_eq!(names(orders), ["id", "total"], "{whole}");
        assert_eq!(orders.place.file, whole);
        assert!(orders.certain, "{whole}");
        // No migration speaks about it, and these do not create what they need.
        assert!(table_of(database(&schema, name), "items").certain, "{whole}");
        assert!(said(&schema).is_empty(), "{whole}");
    }
}

#[test]
fn a_dump_that_has_the_changes_already_is_not_changed_again() {
    let mut f = Files::new();
    f.snapshot("db/schema.sql", create("orders", &["id int", "total int"]));
    f.migration("db/migrations/7_more.sql", add("orders", "total int"));
    let schema = f.schema();
    let orders = table_of(database(&schema, "db/migrations"), "orders");
    assert_eq!((names(orders), orders.certain), (vec!["id", "total"], true));
}

#[test]
fn a_file_somewhere_else_or_with_other_tables_is_a_database_of_its_own() {
    let alone = |whole: &str, steps: &str, tables: &[&str]| {
        let mut f = Files::new();
        for name in ["users", "orders", "items", "shops"] {
            f.migration(steps, create(name, &["id int"]));
        }
        for name in tables {
            f.snapshot(whole, create(name, &["id int"]));
        }
        f.schema().databases.len() == 2
    };
    let all = ["users", "orders", "items", "shops"];
    assert!(!alone("db/schema.sql", "db/migrations/1.sql", &all));
    // In another folder, or in one that only happens to stand next to it.
    assert!(alone("reports/db/schema.sql", "db/migrations/1.sql", &all));
    assert!(alone("shop/one/schema.sql", "shop/two/1.sql", &all));
    assert!(alone("schema.sql", "shop/1.sql", &all));
    // One name that is in every database is no sign, half of the tables are.
    assert!(alone("db/schema.sql", "db/migrations/1.sql", &["users", "a", "b", "c"]));
    assert!(!alone(
        "db/schema.sql",
        "db/migrations/1.sql",
        &["users", "orders", "b", "c"]
    ));
    assert!(alone("db/schema.sql", "db/migrations/1.sql", &["a", "b"]));
    // In one file one table is enough.
    assert!(!alone("db/store.go", "db/store.go", &["users", "a", "b", "c"]));
    assert!(alone("db/store.go", "db/store.go", &["a", "b", "c"]));
}

#[test]
fn one_schema_for_each_product_belongs_to_no_chain() {
    let mut f = Files::new();
    f.migration("db/migrations/1.sql", create("users", &["id int"]));
    f.snapshot("db/sqlite.sql", create("users", &["id int"]));
    f.snapshot("db/postgres.sql", create("users", &["id uuid"]));
    let schema = f.schema();
    let wanted = [
        (MIGRATIONS, "db/migrations"),
        (SNAPSHOT, "db/postgres.sql"),
        (SNAPSHOT, "db/sqlite.sql"),
    ];
    assert_eq!(database_names(&schema), wanted);
    // The one in the folder itself is nearer than both.
    f.snapshot("db/migrations/all.sql", class("User", "users", &["id int"], &[]));
    let schema = f.schema();
    assert_eq!(database_names(&schema), wanted);
    assert_eq!(schema.databases[0].tables[0].models.len(), 1);
}

#[test]
fn of_two_files_with_one_table_the_nearer_one_belongs_to_the_chain() {
    let mut f = Files::new();
    f.migration("db/migrations/1.sql", add("users", "age int"));
    f.snapshot("db/migrations/all.sql", create("users", &["id int"]));
    f.snapshot("db/old.sql", create("users", &["number int"]));
    let schema = f.schema();
    assert_eq!(
        database_names(&schema),
        [(MIGRATIONS, "db/migrations"), (SNAPSHOT, "db")]
    );
    assert_eq!(names(table_of(&schema.databases[0], "users")), ["id", "age"]);
}

#[test]
fn one_chain_for_each_product_gets_no_schema_that_could_be_of_both() {
    let mut f = Files::new();
    f.migration("db/sqlite/1.sql", create("users", &["id int"]));
    f.migration("db/postgres/1.sql", create("users", &["id uuid"]));
    f.snapshot("db/schema.sql", create("users", &["id int"]));
    assert_eq!(f.schema().databases.len(), 3);
    // With more in common it is that of one of them.
    f.migration("db/postgres/1.sql", create("orders", &["id uuid"]));
    f.snapshot("db/schema.sql", class("Order", "orders", &["id int"], &[]));
    let schema = f.schema();
    assert_eq!(
        database_names(&schema),
        [(MIGRATIONS, "db/postgres"), (MIGRATIONS, "db/sqlite")]
    );
    assert_eq!(table_of(database(&schema, "db/postgres"), "orders").models.len(), 1);
}

#[test]
fn several_files_that_share_no_table_are_all_parts_of_the_database() {
    let mut f = Files::new();
    f.migration("db/migrations/1.sql", add("users", "age int"));
    f.migration("db/migrations/1.sql", add("orders", "total int"));
    f.snapshot("db/schema/users.sql", create("users", &["id int"]));
    f.snapshot(
        "db/schema/orders.sql",
        create_with(
            "orders",
            &["id int", "user_id int"],
            vec![foreign(&["user_id"], "users", &["id"])],
        ),
    );
    let schema = f.schema();
    assert_eq!(database_names(&schema), [(MIGRATIONS, "db/migrations")]);
    assert_eq!(table_names(&schema.databases[0]), ["orders", "users"]);
    let orders = table_of(database(&schema, "db/migrations"), "orders");
    assert_eq!(orders.keys[0].to.as_ref().unwrap().table, "users");
    assert!(schema.databases[0].tables.iter().all(|t| t.certain));
}

#[test]
fn an_enum_is_that_of_the_migrations_when_they_create_it() {
    let mut f = Files::new();
    f.migration("prisma/migrations/1.sql", create_enum("State", &["open"]));
    f.migration("prisma/migrations/1.sql", create("orders", &["id int", "state State"]));
    f.migration(
        "prisma/migrations/2.sql",
        SchemaOp::AddEnumValue {
            name: "State".into(),
            value: "done".into(),
        },
    );
    f.snapshot("prisma/schema.prisma", create("orders", &["id int", "state State"]));
    f.snapshot("prisma/schema.prisma", create_enum("State", &["open", "done", "later"]));
    f.snapshot("prisma/schema.prisma", create_enum("Colour", &["red"]));
    let found = f.only();
    let enums: Vec<(&str, Vec<&str>)> = found
        .enums
        .iter()
        .map(|EnumDef { name, values, .. }| (name.as_str(), values.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(enums, [("Colour", vec!["red"]), ("State", vec!["open", "done"])]);
}
