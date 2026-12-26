//! Functions and classes of Python that are read, handed on or stand in front of a call.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{bound, fact, kind, EdgeType};

/// `app.py` with a function `main`, and `shop.py` with a class `Order` that has the
/// method `paid`, both imported there.
fn shop() -> (Repo, String, String) {
    let mut r = Repo::new();
    r.file("app.py", "");
    r.file("shop.py", "");
    let main = r.function("app.py", "main");
    let order = r.class("shop.py", "Order");
    r.method("shop.py", "Order", "paid");
    r.import("app.py", "shop", "Order", "Order");
    r.import("app.py", "", "shop", "shop");
    (r, main, order)
}

fn is_named(r: &Repo, from: &str, to: &str) -> bool {
    edge(&run(r), EdgeType::References, from, to).is_some()
}

#[test]
fn a_value_that_is_read_is_the_one_that_the_file_says() {
    let (mut r, main, order) = shop();
    let load = r.function("shop.py", "load");
    r.fact(&main, fact::REFERENCE, "Order.PAID", fact::AS_VALUE, 3, true);
    r.fact(&main, fact::REFERENCE, "shop.load", fact::AS_VALUE, 4, true);
    let res = run(&r);
    expect(&res, EdgeType::References, &main, &order, "static", 0.90);
    expect(&res, EdgeType::References, &main, &load, "static", 0.90);
}

#[test]
fn a_value_is_never_found_by_its_name_alone() {
    let (mut r, main, _) = shop();
    let load = r.function("shop.py", "load");
    r.fact(&main, fact::REFERENCE, "load", fact::AS_VALUE, 3, true);
    r.fact(&main, fact::REFERENCE, "other.load", fact::AS_VALUE, 4, true);
    assert!(!is_named(&r, &main, &load));
}

#[test]
fn a_part_of_a_class_that_a_call_is_given_names_the_class() {
    let (mut r, main, order) = shop();
    // `save(status=Order.PAID)`, and another thing that has the name of the part.
    r.fact(&main, fact::REFERENCE, "Order.PAID", "", 3, true);
    r.file("other.py", "");
    let other = r.function("other.py", "PAID");
    let res = run(&r);
    expect(&res, EdgeType::References, &main, &order, "static", 0.90);
    assert!(edge(&res, EdgeType::References, &main, &other).is_none());

    // `save(Order.id)` of a parameter.
    let (mut r, main, order) = shop();
    r.fact(&main, fact::BOUND, "Order", bound::VALUE, 3, true);
    r.fact(&main, fact::REFERENCE, "Order.id", "", 3, true);
    assert!(!is_named(&r, &main, &order));
}

#[test]
fn what_stands_in_front_of_a_call_is_named_when_nothing_of_it_is_found() {
    let (mut r, main, order) = shop();
    // `Order.objects.filter(id=1)`
    r.call(&main, "Order.objects", "filter", 3);
    let res = run(&r);
    expect(&res, EdgeType::References, &main, &order, "static", 0.90);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());

    // `shop.Order.objects.filter(id=1)`
    let (mut r, main, order) = shop();
    r.call(&main, "shop.Order.objects", "filter", 3);
    expect(&run(&r), EdgeType::References, &main, &order, "static", 0.90);

    // `load.cache_clear()`
    let (mut r, main, _) = shop();
    let load = r.function("shop.py", "load");
    r.import("app.py", "shop", "load", "load");
    r.call(&main, "load", "cache_clear", 3);
    expect(&run(&r), EdgeType::References, &main, &load, "static", 0.90);

    // `Order.paid()` says it already.
    let (mut r, main, order) = shop();
    r.call(&main, "Order", "paid", 3);
    let res = run(&r);
    assert_eq!(edges_from(&res, EdgeType::Calls, &main).len(), 1);
    assert!(edge(&res, EdgeType::References, &main, &order).is_none());
}

#[test]
fn a_constant_of_a_module_in_front_of_a_call_is_named() {
    let (mut r, main, _) = shop();
    // `shop.WRITERS.get(kind)`, and a function of another file that is called `get`.
    let writers = r.def("shop.py", "WRITERS", kind::CONSTANT);
    r.file("other.py", "");
    r.function("other.py", "get");
    r.call(&main, "shop.WRITERS", "get", 3);
    let res = run(&r);
    expect(&res, EdgeType::References, &main, &writers, "static", 0.90);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());
}

#[test]
fn what_only_looks_like_the_class_is_not_it() {
    // A parameter that is called so.
    let (mut r, main, order) = shop();
    r.fact(&main, fact::BOUND, "Order", bound::VALUE, 3, true);
    r.call(&main, "Order", "filter", 3);
    assert!(!is_named(&r, &main, &order));

    // The class itself.
    let (mut r, _, order) = shop();
    let own = r.method("shop.py", "Order", "all");
    r.call(&own, "Order.objects", "all", 3);
    assert!(!is_named(&r, &own, &order));

    // No import says which one it is.
    let (mut r, _, order) = shop();
    r.file("other.py", "");
    let other = r.function("other.py", "other");
    r.call(&other, "Order.objects", "filter", 3);
    assert!(!is_named(&r, &other, &order));
}

#[test]
fn a_model_in_front_of_a_call_is_no_read_of_its_table() {
    let (mut r, main, order) = shop();
    r.fact(&order, fact::TABLE_MODEL, "orders", "", 2, true);
    r.call(&main, "Order", "model_validate", 3);
    let res = run(&r);
    expect(&res, EdgeType::References, &main, &order, "static", 0.90);
    assert!(edges_from(&res, EdgeType::ReadsFrom, &main).is_empty());
}
