//! Steps that name a class and not its table, and steps that replace others.
//! Both are how Django writes its migrations.

use crate::support::*;
use argus_core::schema::{ColumnDef, SchemaOp, SchemaSource, TableDef};

/// A model as the first migration creates it.
fn model(name: &str, table: &str, columns: Vec<ColumnDef>) -> SchemaOp {
    SchemaOp::CreateTable(TableDef {
        name: table.into(),
        type_name: name.into(),
        columns,
        ..TableDef::default()
    })
}

fn order_columns() -> Vec<ColumnDef> {
    vec![
        column("id int"),
        behind("customer_id int", "customer"),
        column("note text"),
    ]
}

/// `CreateModel("Order")`, with the name of the table written in it or not.
fn started(written: bool) -> Files {
    let mut f = Files::new();
    let table = if written { "orders" } else { "shop_order" };
    f.migration("shop/migrations/0001_a.py", model("Order", table, order_columns()))
        .certain = written;
    f
}

/// A step of a later file: it knows only the model, so the name of the table
/// follows from a rule.
fn later(f: &mut Files, op: SchemaOp) {
    f.migration("shop/migrations/0002_b.py", op).certain = false;
}

#[test]
fn a_step_that_names_the_model_finds_its_table() {
    let mut f = started(true);
    later(&mut f, add("shop_order", "total int"));
    later(&mut f, drop_column("shop_order", "note"));
    let db = f.only();
    assert_eq!(table_names(&db), ["orders"]);
    assert_eq!(names(&db.tables[0]), ["id", "customer_id", "total"]);
    assert!(db.tables[0].certain, "which table is meant is known");
    // A column that is not there: something was not read.
    later(&mut f, drop_column("shop_order", "other"));
    assert!(!f.only().tables[0].certain);
    // A table of that name is meant before the one of a class.
    let mut f = started(true);
    f.migration("shop/migrations/0001_a.py", create("shop_order", &["id"]));
    later(&mut f, add("shop_order", "total int"));
    let db = f.only();
    assert_eq!(names(table_of(&db, "shop_order")), ["id", "total"]);
    assert!(table_of(&db, "orders").certain && !table_of(&db, "shop_order").certain);
}

#[test]
fn a_step_that_names_the_field_finds_its_column() {
    let mut f = started(true);
    later(&mut f, rename_column("shop_order", "customer", "buyer"));
    later(&mut f, rename_column("shop_order", "note", "remark"));
    let db = f.only();
    let order = &db.tables[0];
    assert_eq!(names(order), ["id", "buyer_id", "remark"]);
    assert_eq!(column_of(order, "buyer_id").field, "buyer");
    assert!(order.certain);
    later(&mut f, drop_column("shop_order", "buyer"));
    assert_eq!(names(&f.only().tables[0]), ["id", "remark"]);
    // A column with a name of its own keeps it, and the field gets the new one.
    let mut f = Files::new();
    let columns = vec![column("id"), behind("who", "customer")];
    f.migration("shop/migrations/0001_a.py", model("Order", "orders", columns));
    later(&mut f, rename_column("shop_order", "customer", "buyer"));
    assert_eq!(names(&f.only().tables[0]), ["id", "who"]);
    later(&mut f, drop_column("shop_order", "buyer"));
    assert_eq!(names(&f.only().tables[0]), ["id"]);
    // Renamed in the file that knows the column: the field goes along.
    let mut f = started(true);
    f.migration(
        "shop/migrations/0001_a.py",
        rename_column("orders", "customer_id", "buyer_id"),
    );
    later(&mut f, drop_column("shop_order", "buyer"));
    assert_eq!(names(&f.only().tables[0]), ["id", "note"]);
}

#[test]
fn a_model_that_gets_another_name_keeps_the_written_one_of_its_table() {
    let mut f = started(true);
    later(&mut f, rename_table("shop_order", "shop_purchase"));
    f.migration("shop/migrations/0003_c.py", add("shop_purchase", "total int"))
        .certain = false;
    let db = f.only();
    assert_eq!(table_names(&db), ["orders"]);
    assert_eq!(names(&db.tables[0]), ["id", "customer_id", "note", "total"]);
    // The written name is taken away: the table has the one by rule again.
    let mut f = started(true);
    later(&mut f, rename_table("shop_order", "shop_order"));
    let db = f.only();
    assert_eq!((table_names(&db), db.tables[0].certain), (vec!["shop_order"], false));
    // Without one the table has another name along with the model.
    let mut f = started(false);
    later(&mut f, rename_table("shop_order", "shop_purchase"));
    assert_eq!(table_names(&f.only()), ["shop_purchase"]);
    // A written name is the new name of the table, whatever it was called before.
    for written in [true, false] {
        let mut f = started(written);
        f.migration("shop/migrations/0002_b.py", rename_table("shop_order", "bought"));
        f.migration("shop/migrations/0003_c.py", add("shop_order", "total int"))
            .certain = false;
        let db = f.only();
        assert_eq!(table_names(&db), ["bought"]);
        assert!(db.tables[0].certain, "{written}");
        assert_eq!(db.tables[0].columns.len(), 4);
    }
}

#[test]
fn a_name_by_rule_gives_way_to_the_one_the_model_writes() {
    let mut f = started(false);
    let line = model("Line", "shop_line", vec![behind("order_id", "order")]);
    f.migration("shop/migrations/0001_a.py", line).certain = false;
    f.migration(
        "shop/migrations/0001_a.py",
        add_key("shop_line", foreign_to_class(&["order"], "shop.order")),
    )
    .certain = false;
    let db = f.only();
    assert!(db.tables.iter().all(|t| !t.certain), "nobody wrote their names");
    assert_eq!(keys(table_of(&db, "shop_line")), ["Foreign (order_id) -> shop_order()"]);
    f.model("shop/models.py", class("Order", "Purchases", &["id"], &[]));
    f.model("shop/models.py", class("Line", "shop_line", &["id"], &[]))
        .certain = false;
    // Another application has a model of the same name.
    f.model("pay/models.py", class("Order", "pay_orders", &["id"], &[]));
    let schema = f.schema();
    let db = database(&schema, "shop/migrations");
    assert_eq!(table_names(db), ["Purchases", "shop_line"]);
    let order = table_of(db, "Purchases");
    assert_eq!(
        (order.certain, models(order)),
        (true, vec!["Order shop/models.py".into()])
    );
    assert_eq!(names(order), ["id", "customer_id", "note"], "what the migration says");
    let line = table_of(db, "shop_line");
    assert_eq!(keys(line), ["Foreign (order_id) -> Purchases()"]);
    assert_eq!((line.certain, line.models.len()), (false, 1));
    let of_models = schema.databases.iter().find(|d| d.source == SchemaSource::Model);
    assert_eq!(table_names(of_models.expect("the other application")), ["pay_orders"]);
}

#[test]
fn a_reference_in_small_letters_finds_the_model_of_another_application() {
    let mut f = started(true);
    f.migration("pay/migrations/0001_a.py", create("pay_bill", &["order_id"]));
    f.migration(
        "pay/migrations/0001_a.py",
        add_key("pay_bill", foreign_to_class(&["order_id"], "shop.order")),
    );
    let schema = f.schema();
    let bill = table_of(database(&schema, "pay/migrations"), "pay_bill");
    assert_eq!(keys(bill), ["Foreign (order_id) -> orders()"]);
}

/// Three steps and the one that says them all at once.
fn with_a_squashed_step(delete_the_replaced: bool) -> Files {
    let mut f = Files::new();
    let folder = "shop/migrations";
    if !delete_the_replaced {
        f.step(&format!("{folder}/0001_a.py"), "shop.0001_a", &[], create("t", &["id"]));
        let after = ["shop.0001_a"];
        f.step(&format!("{folder}/0002_b.py"), "shop.0002_b", &after, add("t", "old"));
        f.step(
            &format!("{folder}/0002_b.py"),
            "shop.0002_b",
            &after,
            rename_column("t", "old", "new"),
        );
    }
    let both = format!("{folder}/0001_both.py");
    f.step(&both, "shop.0001_both", &[], create("t", &["id", "new"]));
    for replaced in ["shop.0001_a", "shop.0002_b"] {
        f.step(&both, replaced, &[], SchemaOp::default());
    }
    // Written before the steps were put together: it names one of them.
    f.step(
        &format!("{folder}/0000_z.py"),
        "shop.0003_c",
        &["shop.0002_b"],
        rename_column("t", "new", "last"),
    );
    f
}

#[test]
fn a_step_that_replaces_others_runs_in_their_place() {
    for deleted in [false, true] {
        let db = with_a_squashed_step(deleted).only();
        let t = table_of(&db, "t");
        assert_eq!((names(t), t.certain), (vec!["id", "last"], true), "{deleted}");
        assert_eq!(t.place.file, "shop/migrations/0001_both.py");
        assert!(db.unread.is_empty());
    }
}

#[test]
fn steps_that_replace_replaced_steps_and_circles() {
    let marker = SchemaOp::default;
    let mut f = Files::new();
    f.step("m/0001_a.py", "a", &[], create("t", &["one"]));
    f.step("m/0002_b.py", "b", &[], create("t", &["two"]));
    f.step("m/0002_b.py", "a", &[], marker());
    f.step("m/0003_c.py", "c", &[], create("t", &["three"]));
    f.step("m/0003_c.py", "b", &[], marker());
    let db = f.only();
    assert_eq!((names(&db.tables[0]), db.tables[0].certain), (vec!["three"], true));
    // Two that say so of each other are both read, and nothing is lost.
    let mut f = Files::new();
    f.step("m/0001_a.py", "a", &[], create("one", &["x"]));
    f.step("m/0001_a.py", "b", &[], marker());
    f.step("m/0002_b.py", "b", &[], create("two", &["x"]));
    f.step("m/0002_b.py", "a", &[], marker());
    assert_eq!(table_names(&f.only()), ["one", "two"]);
}
