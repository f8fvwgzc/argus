//! The names that a tool wrote down for the tables of classes.

use crate::support::*;
use argus_core::schema::{SchemaOp, SchemaSource};

const MIGRATIONS: SchemaSource = SchemaSource::Migration;
const MODELS: SchemaSource = SchemaSource::Model;

/// A class whose table the tool names, and nothing else.
fn pair(class_name: &str, table: &str) -> SchemaOp {
    class(class_name, table, &[], &[class_name])
}

#[test]
fn a_class_gets_the_schema_and_the_name_that_the_tool_wrote() {
    let mut f = Files::new();
    f.migration("shop/migrations/1.cs", create("sales.orders", &["id int"]));
    f.migration("shop/migrations/1.cs", create("sales.line", &["id int"]));
    f.snapshot("shop/migrations/all.cs", pair("Shop.Order", "sales.orders"));
    f.snapshot("shop/migrations/all.cs", pair("Shop.Line", "sales.line"));
    f.model("shop/data/order.cs", class("Order", "orders", &["id int"], &[]));
    // Made from the name of a property.
    f.model("shop/data/context.cs", class("Line", "Lines", &[], &["Line"]))
        .certain = false;
    let found = f.only();
    assert_eq!((found.source, found.name.as_str()), (MIGRATIONS, "shop/migrations"));
    assert_eq!(table_names(&found), ["sales.line", "sales.orders"]);
    assert_eq!(models(table_of(&found, "sales.orders")), ["Order shop/data/order.cs"]);
    assert_eq!(models(table_of(&found, "sales.line")), ["Line shop/data/context.cs"]);
    assert!(found.tables.iter().all(|t| t.certain) && found.unread.is_empty());
}

#[test]
fn what_a_file_says_about_a_table_follows_its_class() {
    let mut f = Files::new();
    // No migration is there: the table is only that of the class.
    f.snapshot("shop/migrations/all.cs", pair("Shop.Order", "sales.orders"));
    f.model("shop/data/order.cs", class("Order", "orders", &["id int"], &[]));
    f.model("shop/data/order.cs", add("orders", "note text"));
    let found = f.only();
    assert_eq!(found.source, MODELS);
    let orders = table_of(&found, "sales.orders");
    assert_eq!((names(orders), orders.certain), (vec!["id", "note"], true));
}

#[test]
fn a_name_that_the_code_writes_is_not_replaced_by_another() {
    for written in ["purchases", "old.orders"] {
        let mut f = Files::new();
        f.migration("shop/migrations/1.cs", create("sales.orders", &["id int"]));
        f.snapshot("shop/migrations/all.cs", pair("Shop.Order", "sales.orders"));
        f.model("shop/data/order.cs", class("Order", written, &["id int"], &[]));
        // Nor by way of what a rule makes for the same class.
        f.model("shop/data/context.cs", class("Order", "Orders", &[], &["Order"]))
            .certain = false;
        let schema = f.schema();
        assert_eq!(
            database_names(&schema),
            [(MIGRATIONS, "shop/migrations"), (MODELS, "shop/data")],
            "{written}"
        );
        assert_eq!(table_names(&schema.databases[1]), [written]);
        assert!(schema.databases[0].tables[0].models.is_empty());
    }
}

#[test]
fn a_class_in_two_contexts_has_the_table_of_the_nearer_one_or_keeps_its_name() {
    let mut f = Files::new();
    for area in ["billing", "shipping"] {
        let table = format!("{area}.customers");
        f.migration(&format!("shop/{area}/migrations/1.cs"), create(&table, &["id int"]));
        f.snapshot(&format!("shop/{area}/migrations/all.cs"), pair("Shop.Customer", &table));
    }
    f.model(
        "shop/billing/customer.cs",
        class("Customer", "customers", &["id int"], &[]),
    );
    let schema = f.schema();
    assert_eq!(
        database_names(&schema),
        [
            (MIGRATIONS, "shop/billing/migrations"),
            (MIGRATIONS, "shop/shipping/migrations")
        ]
    );
    assert_eq!(schema.databases[0].tables[0].models.len(), 1);
    assert!(schema.databases[1].tables[0].models.is_empty());
    // Equally near to both: nothing says which one is meant.
    f.model(
        "shop/common/customer.cs",
        class("Customer", "customers", &["id int"], &[]),
    );
    f.sites.retain(|s| s.file_path != "shop/billing/customer.cs");
    let schema = f.schema();
    assert_eq!(table_names(database(&schema, "shop/common")), ["customers"]);
}

/// The tools put the migrations of a second context into a folder of those of the
/// first one. That one is no nearer to the classes for it.
#[test]
fn a_class_in_two_contexts_of_one_folder_keeps_its_name() {
    let mut f = Files::new();
    for (folder, table) in [("", "shipping.customers"), ("billing/", "billing.customers")] {
        f.migration(&format!("shop/migrations/{folder}1.cs"), create(table, &["id int"]));
        f.snapshot(&format!("shop/migrations/{folder}all.cs"), pair("Shop.Customer", table));
    }
    f.model("shop/customer.cs", class("Customer", "customers", &["id int"], &[]));
    let schema = f.schema();
    assert_eq!(table_names(database(&schema, "shop")), ["customers"]);
    assert!(schema
        .databases
        .iter()
        .flat_map(|d| &d.tables)
        .filter(|t| t.name.contains('.'))
        .all(|t| t.models.is_empty()));
}

#[test]
fn only_classes_of_the_same_language_and_service_are_completed() {
    for (path, service) in [("shop/data/order.py", "shop"), ("desk/data/order.cs", "desk")] {
        let mut f = Files::new();
        f.migration("shop/migrations/1.cs", create("sales.orders", &["id int"]));
        f.snapshot("shop/migrations/all.cs", pair("Shop.Order", "sales.orders"));
        f.file_of(path, service);
        f.model(path, class("Order", "orders", &["id int"], &[]));
        assert_eq!(f.schema().databases.len(), 2, "{path}");
    }
}
