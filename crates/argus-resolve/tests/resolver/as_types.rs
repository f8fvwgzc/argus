//! Names that stand where a type is written: `order: Order`, `list[Order]`.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{fact, kind, EdgeType};

fn typed(r: &mut Repo, by: &str, name: &str, line: i64) {
    r.fact(by, fact::REFERENCE, name, fact::AS_TYPE, line, true);
}

#[test]
fn a_type_of_the_file_or_of_an_import_is_what_the_file_says() {
    let mut r = Repo::new();
    r.file("src/models.ts", "");
    r.file("src/price.ts", "");
    let order = r.def("src/models.ts", "Order", kind::INTERFACE);
    let line = r.def("src/price.ts", "Line", kind::TYPE);
    let price = r.function("src/price.ts", "price");
    r.import("src/price.ts", "./models", "Order", "Order");
    typed(&mut r, &price, "Order", 3);
    typed(&mut r, &price, "Line", 4);
    let res = run(&r);
    expect(&res, EdgeType::References, &price, &order, "static", 0.90);
    expect(&res, EdgeType::References, &price, &line, "static", 0.95);
}

#[test]
fn a_type_that_only_has_the_name_is_none() {
    let mut r = Repo::new();
    r.file("src/tree.ts", "");
    r.file("src/page.ts", "");
    r.def("src/tree.ts", "Node", kind::INTERFACE);
    // `Node` is the one of the browser here.
    let walk = r.function("src/page.ts", "walk");
    typed(&mut r, &walk, "Node", 3);
    assert!(edges_from(&run(&r), EdgeType::References, &walk).is_empty());
}

#[test]
fn an_alias_is_the_type_that_is_named() {
    let mut r = Repo::new();
    r.file("src/models.ts", "");
    let order = r.def("src/models.ts", "Order", kind::INTERFACE);
    let row = r.def("src/models.ts", "Row", kind::TYPE);
    r.symbol(&row).body = "type Row = Order;".into();
    let price = r.function("src/models.ts", "price");
    typed(&mut r, &price, "Row", 9);
    let res = run(&r);
    expect(&res, EdgeType::References, &price, &row, "static", 0.95);
    assert!(edge(&res, EdgeType::References, &price, &order).is_none());
}

#[test]
fn a_class_does_not_use_itself() {
    let mut r = Repo::new();
    r.file("src/models.ts", "");
    r.class("src/models.ts", "Order");
    let copy = r.method("src/models.ts", "Order", "copy");
    typed(&mut r, &copy, "Order", 4);
    assert!(edges_from(&run(&r), EdgeType::References, &copy).is_empty());
}

#[test]
fn who_only_writes_the_type_of_a_model_does_not_read_its_table() {
    let mut r = Repo::new();
    r.file("app/models.py", "");
    r.file("app/price.py", "");
    let order = r.class("app/models.py", "Order");
    r.fact(&order, fact::TABLE_MODEL, "orders", "", 5, true);
    r.import("app/price.py", "app.models", "Order", "Order");
    let price = r.function("app/price.py", "price");
    let load = r.function("app/price.py", "load");
    typed(&mut r, &price, "Order", 3);
    typed(&mut r, &load, "Order", 6);
    r.fact(&load, fact::REFERENCE, "Order", "", 7, true);
    let res = run(&r);
    expect(&res, EdgeType::References, &price, &order, "static", 0.90);
    let reads = |by: &str| edges_from(&res, EdgeType::ReadsFrom, by).len();
    assert_eq!((reads(&price), reads(&load)), (0, 1));
}
