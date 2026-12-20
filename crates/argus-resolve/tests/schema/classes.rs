//! Classes that stand for tables, the classes they take columns from, and
//! references that name a class.

use crate::support::*;
use argus_core::schema::{ColumnDef, Key, KeyKind, SchemaOp, SchemaSource, TableDef};

#[test]
fn a_model_is_joined_to_its_table_and_is_no_table_twice() {
    let mut f = Files::new();
    f.migration("svc/migrations/1_a.sql", create("orders", &["id", "total"]));
    f.migration("svc/migrations/1_a.sql", create("log", &["id"]));
    f.model("svc/models/order.py", class("Order", "Orders", &["id", "note"], &[]));
    f.model("svc/models/view.py", class("OrderView", "orders", &["id"], &[]));
    f.model("svc/models/draft.py", class("Draft", "drafts", &["id"], &[]));
    let schema = f.schema();
    assert_eq!(
        database_names(&schema),
        [
            (SchemaSource::Migration, "svc/migrations"),
            (SchemaSource::Model, "svc/models"),
        ]
    );
    let orders = table_of(&schema.databases[0], "orders");
    assert_eq!(
        names(orders),
        ["id", "total"],
        "the migration says what the database has"
    );
    assert_eq!(
        models(orders),
        ["Order svc/models/order.py", "OrderView svc/models/view.py"]
    );
    assert!(table_of(&schema.databases[0], "log").models.is_empty());
    assert_eq!(table_names(&schema.databases[1]), ["drafts"]);
    let drafts = table_of(&schema.databases[1], "drafts");
    assert_eq!(models(drafts), ["Draft svc/models/draft.py"]);
    assert_eq!(drafts.place.what, "Draft");
}

#[test]
fn a_class_with_more_columns_than_its_table_is_reported() {
    let mut f = Files::new();
    f.migration("db/migrations/1.sql", create("orders", &["id", "shop_id", "old"]));
    f.migration("db/migrations/1.sql", create("boxes", &["id"]));
    f.migration("db/migrations/2.sql", drop_column("orders", "old"));
    // The other way round nothing is said: a class needs not know every column.
    f.model("app/order.py", class("Order", "orders", &["id", "note", "old"], &[]));
    f.model(
        "app/view.py",
        class("OrderView", "orders", &["ID", "shopId", "state"], &[]),
    );
    // The name of this one is worked out, and can be another.
    let mut guessed = class("Box", "boxes", &["id", "size"], &[]);
    if let SchemaOp::CreateTable(def) = &mut guessed {
        def.columns[1].certain = false;
    }
    f.model("app/box.py", guessed);
    let schema = f.schema();
    assert_eq!(schema.databases.len(), 1);
    let of = |name: &str| table_of(&schema.databases[0], name);
    assert_eq!(names(of("orders")), ["id", "shop_id"]);
    assert!(of("orders").certain && of("boxes").certain, "the migrations were read");
    assert_eq!(
        said(&schema),
        [
            "the class Order has note, old here, and the table orders does not",
            "the class OrderView has state here, and the table orders does not",
        ]
    );
}

#[test]
fn a_model_without_a_schema_is_the_only_table_of_that_name_in_one() {
    let mut f = Files::new();
    for table in ["library.books", "library.loans", "archive.loans", "auth.users"] {
        f.migration("db/migrations/1.sql", create(table, &["id", "name"]));
    }
    f.model("app/models.py", class("Book", "books", &["id", "name"], &[]));
    // Of two tables with that name nothing says which, and `auth` is not the
    // schema of a program.
    f.model("app/models.py", class("Loan", "loans", &["id", "name"], &[]));
    f.model("app/models.py", class("User", "users", &["id", "name"], &[]));
    // Another schema is another table.
    f.model("app/models.py", class("Fee", "shop.books", &["id", "name"], &[]));
    let schema = f.schema();
    let migrated = database(&schema, "db/migrations");
    assert_eq!(models(table_of(migrated, "library.books")), ["Book app/models.py"]);
    assert_eq!(
        said(&schema),
        ["the class Book writes no schema, and is taken for library.books because no other table has that name"]
    );
    for table in ["library.loans", "archive.loans", "auth.users"] {
        assert!(models(table_of(migrated, table)).is_empty(), "{table}");
    }
    assert_eq!(table_names(database(&schema, "app")), ["loans", "shop.books", "users"]);
}

#[test]
fn a_table_of_another_schema_with_other_columns_is_not_that_of_a_model() {
    for (columns, is_meant) in [
        (&["id", "kept_until"][..], false),
        // Of these three columns one is there.
        (&["id", "title", "kept_until"], false),
        (&["id", "title", "shelf"], true),
        // Every table has an `id`, so this says nothing.
        (&["id"], false),
    ] {
        let mut f = Files::new();
        f.migration("db/migrations/1.sql", create("archive.books", columns));
        f.model(
            "app/models.py",
            class("Book", "books", &["id", "title", "shelf", "color"], &[]),
        );
        let schema = f.schema();
        let archived = table_of(database(&schema, "db/migrations"), "archive.books");
        assert_eq!(!models(archived).is_empty(), is_meant, "{columns:?}");
        assert_eq!(schema.databases.len(), if is_meant { 1 } else { 2 }, "{columns:?}");
    }
}

#[test]
fn a_model_belongs_to_the_database_of_its_service_that_is_nearest() {
    let mut f = Files::new();
    for svc in ["a", "b"] {
        f.file_of(&format!("{svc}/migrations/1_a.sql"), svc);
        f.file_of(&format!("{svc}/models.py"), svc);
        f.migration(&format!("{svc}/migrations/1_a.sql"), create("users", &["id"]));
        f.model(&format!("{svc}/models.py"), class("User", "users", &["id"], &[]));
    }
    // A service without a table of that name has one of its own.
    f.file_of("c/models.py", "c");
    f.model("c/models.py", class("User", "users", &["id"], &[]));
    let schema = f.schema();
    assert_eq!(
        models(&database(&schema, "a/migrations").tables[0]),
        ["User a/models.py"]
    );
    assert_eq!(
        models(&database(&schema, "b/migrations").tables[0]),
        ["User b/models.py"]
    );
    assert_eq!(models(&database(&schema, "c").tables[0]), ["User c/models.py"]);

    // One service with a folder per module, and one with a folder per dialect.
    let mut f = Files::new();
    for folder in ["x/migrations", "y/migrations"] {
        f.migration(&format!("{folder}/1_a.sql"), create("users", &["id"]));
    }
    f.model("x/src/user.go", class("User", "users", &["id"], &[]));
    let schema = f.schema();
    assert_eq!(
        models(&database(&schema, "x/migrations").tables[0]),
        ["User x/src/user.go"]
    );
    assert!(models(&database(&schema, "y/migrations").tables[0]).is_empty());
    let mut f = Files::new();
    for folder in ["db/postgres", "db/sqlite"] {
        f.migration(&format!("{folder}/1_a.sql"), create("users", &["id"]));
    }
    f.snapshot("db/schema.sql", create("users", &["id"]));
    f.model("src/user.go", class("User", "users", &["id"], &[]));
    let schema = f.schema();
    assert_eq!(schema.databases.len(), 3);
    for db in &schema.databases {
        assert_eq!(models(&db.tables[0]), ["User src/user.go"], "{}", db.name);
    }
}

#[test]
fn mixins_give_their_columns_through_several_levels() {
    let mut f = Files::new();
    f.model("m/base.py", mixin("Base", &["id uuid"], &[]));
    f.model("m/times.py", mixin("Times", &["created", "updated"], &["Base"]));
    f.model(
        "m/order.py",
        class("Order", "orders", &["total", "Updated date"], &["m.Times", "Unknown"]),
    );
    let db = f.only();
    let orders = table_of(&db, "orders");
    assert_eq!(names(orders), ["id", "created", "Updated", "total"]);
    assert_eq!(
        column_of(orders, "Updated").data_type,
        "date",
        "what the class says itself counts"
    );
    assert!(orders.certain);
    assert_eq!(table_names(&db), ["orders"], "a mixin is no table");
}

#[test]
fn a_mixin_brings_its_keys() {
    let mut f = Files::new();
    f.model(
        "m/base.py",
        SchemaOp::Mixin {
            type_name: "Owned".into(),
            columns: columns(&["id", "owner_id"]),
            keys: vec![primary(&["id"]), foreign_to_class(&["owner_id"], "User")],
            includes: vec![],
            relations: Vec::new(),
        },
    );
    f.model("m/user.py", class("User", "users", &["id"], &[]));
    f.model("m/order.py", class("Order", "orders", &["total"], &["Owned"]));
    assert_eq!(
        keys(table_of(&f.only(), "orders")),
        ["Foreign (owner_id) -> users()", "Primary (id)"]
    );
}

#[test]
fn the_nearest_class_of_that_name_is_meant() {
    let mut f = Files::new();
    f.model("a/common/Base.java", mixin("Base", &["a_id"], &[]));
    f.model("b/common/Base.java", mixin("Base", &["b_id"], &[]));
    f.model("b/Base.java", mixin("Base", &["near_id"], &[]));
    f.model("a/orders/Order.java", class("Order", "orders", &["x"], &["Base"]));
    f.model("b/Item.java", class("Item", "items", &["x"], &["Base<Long>"]));
    f.model(
        "b/deep/er/Part.java",
        class("Part", "parts", &["x"], &["b.common.Base"]),
    );
    let db = f.only();
    assert_eq!(names(table_of(&db, "orders")), ["a_id", "x"]);
    assert_eq!(names(table_of(&db, "items")), ["near_id", "x"]);
    assert_eq!(names(table_of(&db, "parts")), ["b_id", "x"], "the package is written");
    assert!(db.tables.iter().all(|t| t.certain));
}

#[test]
fn two_classes_that_fit_equally_give_nothing() {
    let mut f = Files::new();
    f.model("a/Base.java", mixin("Base", &["a_id"], &[]));
    f.model("b/Base.java", mixin("Base", &["b_id"], &[]));
    f.model("c/Order.java", class("Order", "orders", &["x"], &["Base"]));
    // Python does not extend a class of Java.
    f.model("c/item.py", class("Item", "items", &["x"], &["Base"]));
    let db = f.only();
    let orders = table_of(&db, "orders");
    assert_eq!((names(orders), orders.certain), (vec!["x"], false));
    assert!(table_of(&db, "items").certain);
}

#[test]
fn a_base_that_is_a_table_itself_leaves_the_columns_open() {
    let mut f = Files::new();
    f.model("m/Animal.java", class("Animal", "animals", &["id"], &[]));
    f.model("m/Cat.java", class("Cat", "cats", &["lives"], &["Animal"]));
    let db = f.only();
    let cats = table_of(&db, "cats");
    assert_eq!((names(cats), cats.certain), (vec!["lives"], false));
}

#[test]
fn classes_that_include_each_other_end() {
    let mut f = Files::new();
    f.model("m/a.py", mixin("A", &["a"], &["B"]));
    f.model("m/b.py", mixin("B", &["b"], &["A", "B"]));
    f.model("m/c.py", class("C", "c", &["c"], &["A", "B"]));
    assert_eq!(names(table_of(&f.only(), "c")), ["b", "a", "c"]);
}

#[test]
fn a_chain_of_many_mixins_does_not_overflow_the_stack() {
    let mut f = Files::new();
    for n in 0..4000 {
        let above = format!("M{}", n + 1);
        f.model("m/all.py", mixin(&format!("M{n}"), &[&format!("c{n}")], &[&above]));
    }
    f.model("m/all.py", class("T", "t", &["own"], &["M0"]));
    let found = argus_resolve::schema(&f.files, &f.sites);
    assert_eq!(found.databases[0].tables[0].columns.len(), 4001);
}

#[test]
fn a_reference_by_type_becomes_the_table_of_that_class() {
    let mut f = Files::new();
    f.migration("db/1_a.sql", create("app_users", &["id"]));
    f.model("m/user.py", class("User", "app_users", &["id"], &[]));
    f.model("m/item.py", class("Item", "items", &["id"], &[]));
    let all: Vec<Key> = vec![
        foreign_to_class(&["user_id"], "User"),
        foreign_to_class(&["item_id"], "item.Item"),
        foreign_to_class(&["other_id"], "library.Thing"),
    ];
    f.model(
        "m/order.py",
        SchemaOp::CreateTable(TableDef {
            name: "orders".into(),
            type_name: "Order".into(),
            columns: columns(&["user_id", "item_id", "other_id"]),
            keys: all,
            ..TableDef::default()
        }),
    );
    let schema = f.schema();
    let orders = table_of(database(&schema, "m"), "orders");
    assert_eq!(
        keys(orders),
        [
            "Foreign (item_id) -> items()",
            "Foreign (other_id) -> class library.Thing()",
            "Foreign (user_id) -> app_users()",
        ]
    );
    assert!(orders.certain);
}

#[test]
fn a_reference_to_one_of_two_equal_classes_stays_open() {
    let mut f = Files::new();
    f.model("a/User.java", class("User", "a_users", &["id"], &[]));
    f.model("b/User.java", class("User", "b_users", &["id"], &[]));
    f.model("c/Order.java", class("Order", "orders", &["u"], &[]));
    f.model("c/Order.java", add_key("orders", foreign_to_class(&["u"], "User")));
    f.model("a/Item.java", class("Item", "items", &["u"], &[]));
    f.model("a/Item.java", add_key("items", foreign_to_class(&["u"], "User")));
    let db = f.only();
    let orders = table_of(&db, "orders");
    assert_eq!(keys(orders), ["Foreign (u) -> class User()"]);
    assert!(!orders.certain);
    assert_eq!(keys(table_of(&db, "items")), ["Foreign (u) -> a_users()"]);
}

#[test]
fn a_reference_by_type_inside_a_chain_follows_the_table() {
    let mut f = Files::new();
    let user = SchemaOp::CreateTable(TableDef {
        type_name: "User".into(),
        ..table("shop_user", &["id"])
    });
    f.migration("shop/migrations/0001_a.py", user);
    f.migration("shop/migrations/0001_a.py", create("shop_order", &["user_id"]));
    f.migration(
        "shop/migrations/0002_b.py",
        add_key("shop_order", foreign_to_class(&["user_id"], "shop.User")),
    );
    f.migration("shop/migrations/0003_c.py", rename_table("shop_user", "people"));
    // Another application of the same service.
    f.migration("pay/migrations/0001_a.py", create("pay_bill", &["user_id"]));
    f.migration(
        "pay/migrations/0001_a.py",
        add_key("pay_bill", foreign_to_class(&["user_id"], "shop.User")),
    );
    let schema = f.schema();
    for (db, table) in [("shop/migrations", "shop_order"), ("pay/migrations", "pay_bill")] {
        assert_eq!(
            keys(table_of(database(&schema, db), table)),
            ["Foreign (user_id) -> people()"],
            "{db}"
        );
    }
}

#[test]
fn two_classes_of_one_table_are_one_table() {
    let mut f = Files::new();
    f.model("m/order.go", class("Order", "orders", &["id", "total"], &[]));
    f.model("m/list.go", class("OrderRow", "orders", &["ID"], &[]));
    let db = f.only();
    let orders = table_of(&db, "orders");
    assert_eq!((names(orders), orders.certain), (vec!["id", "total"], true));
    assert_eq!(models(orders), ["OrderRow m/list.go", "Order m/order.go"]);
    // Each has something the other lacks: nothing says that both are there.
    f.model("n/order.go", class("Order", "orders", &["id", "weight"], &[]));
    let db = f.only();
    let orders = table_of(&db, "orders");
    assert_eq!((names(orders), orders.certain), (vec!["id", "total", "weight"], false));
}

#[test]
fn a_table_name_made_from_a_class_name_is_not_certain() {
    let mut f = Files::new();
    f.model("m/order.go", class("Order", "orders", &["id"], &[])).certain = false;
    assert!(!f.only().tables[0].certain);
    // A column name made from a field says so itself, and the table stands.
    let mut f = Files::new();
    f.model(
        "m/Order.java",
        SchemaOp::CreateTable(TableDef {
            name: "orders".into(),
            type_name: "Order".into(),
            columns: vec![ColumnDef {
                certain: false,
                ..column("total_price")
            }],
            ..TableDef::default()
        }),
    );
    let db = f.only();
    assert!(db.tables[0].certain && !db.tables[0].columns[0].certain);
}

#[test]
fn statements_about_a_class_reach_its_table() {
    let mut f = Files::new();
    f.migration("db/1_a.sql", create("users", &["id"]));
    f.model("m/Context.cs", add_key("Order", index("ix", &["Total"])));
    f.model("m/Context.cs", add_key("User", index("ix_user", &["Id"])));
    f.model("m/Context.cs", unread("User", "a filter"));
    f.model("m/Order.cs", class("Order", "orders", &["Id", "Total"], &[]));
    f.model("m/User.cs", class("User", "users", &["Id"], &[]));
    let schema = f.schema();
    let models = database(&schema, "m");
    assert_eq!(table_names(models), ["orders"]);
    assert_eq!(keys(&models.tables[0]), ["Index ix(Total)"]);
    assert!(models.tables[0].certain);
    assert_eq!(models.unread.len(), 1);
    let users = table_of(database(&schema, "db"), "users");
    assert!(
        users.keys.is_empty() && users.certain,
        "the migration says what the database has"
    );
}

#[test]
fn enums_of_models_are_not_repeated() {
    let mut f = Files::new();
    f.migration("db/1_a.sql", create_enum("status", &["new"]));
    f.model("m/types.ts", create_enum("Status", &["new"]));
    assert_eq!(f.schema().databases.len(), 1);
    f.model("m/types.ts", create_enum("color", &["red"]));
    let schema = f.schema();
    assert_eq!(enum_of(database(&schema, "m"), "color").values, ["red"]);
    assert_eq!(database(&schema, "m").enums.len(), 1);
}

#[test]
fn key_kinds_of_a_class_survive() {
    let mut f = Files::new();
    f.model(
        "m/a.py",
        SchemaOp::CreateTable(TableDef {
            name: "a".into(),
            type_name: "A".into(),
            columns: columns(&["id", "x"]),
            keys: vec![primary(&["id"]), key(KeyKind::Unique, "u", &["x"])],
            ..TableDef::default()
        }),
    );
    assert_eq!(keys(&f.only().tables[0]), ["Primary (id)", "Unique u(x)"]);
}
