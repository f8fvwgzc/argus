//! Names that a file takes from another one that only hands them on: in Python the
//! `__init__.py` of a package, or a second name (`run = tasks.run`), in TypeScript also
//! `export { load as read }`.

use crate::support::{edge, edges_from, expect, run, table_called, Repo};
use argus_core::{at_top, fact, file_id, EdgeType};

/// A package `shop` whose `__init__.py` has nothing yet, and an `app.py` with a function.
fn shop() -> (Repo, String) {
    let mut r = Repo::new();
    for path in ["shop/__init__.py", "shop/orders.py", "app.py"] {
        r.file(path, "");
    }
    let main = r.function("app.py", "main");
    (r, main)
}

#[test]
fn a_name_that_a_package_hands_on_leads_to_its_definition() {
    let (mut r, main) = shop();
    let checkout = r.function("shop/orders.py", "checkout");
    r.function("app.py", "other");
    r.import("shop/__init__.py", ".orders", "checkout", "checkout");
    r.import("app.py", "shop", "checkout", "checkout");
    r.call(&main, "", "checkout", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &checkout, "static", 0.90);
    let (app, package) = (file_id("app.py"), file_id("shop/__init__.py"));
    expect(&res, EdgeType::Imports, &app, &package, "static", 0.90);
}

#[test]
fn a_name_is_followed_through_two_packages_that_rename_it() {
    let (mut r, main) = shop();
    r.file("shop/api/__init__.py", "");
    r.file("shop/api/v1.py", "");
    let create = r.function("shop/api/v1.py", "create");
    // Another function that is called so.
    r.function("shop/orders.py", "create");
    r.import("shop/api/__init__.py", ".v1", "create", "make");
    r.import("shop/__init__.py", ".api", "make", "open_order");
    r.import("app.py", "shop", "open_order", "start");
    r.import("app.py", "shop", "", "shop");
    r.call(&main, "", "start", 4);
    r.call(&main, "shop", "open_order", 5);
    let res = run(&r);
    let found = edges_from(&res, EdgeType::Calls, &main);
    assert_eq!(found.len(), 1, "{found:#?}");
    expect(&res, EdgeType::Calls, &main, &create, "static", 0.90);
}

#[test]
fn a_class_that_is_handed_on_has_its_members_bases_and_type() {
    let (mut r, main) = shop();
    let repo = r.class("shop/orders.py", "Repo");
    let save = r.method("shop/orders.py", "Repo", "save");
    let special = r.class("app.py", "Special");
    r.import("shop/__init__.py", ".orders", "Repo", "Repo");
    r.import("app.py", "shop", "Repo", "Repo");
    r.call(&main, "Repo()", "save", 4);
    r.fact(&special, fact::INHERITS, "Repo", "", 9, true);
    r.fact(&main, fact::REFERENCE, "Repo", fact::AS_TYPE, 3, true);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &save, "static", 0.90);
    expect(&res, EdgeType::Inherits, &special, &repo, "static", 0.90);
    expect(&res, EdgeType::References, &main, &repo, "static", 0.90);
}

#[test]
fn a_name_of_a_package_comes_before_its_module_of_that_name() {
    let (mut r, main) = shop();
    r.file("shop/checkout.py", "");
    let checkout = r.function("shop/checkout.py", "checkout");
    let create = r.function("shop/orders.py", "create");
    r.import("shop/__init__.py", ".checkout", "checkout", "checkout");
    r.import("shop/__init__.py", ".", "orders", "orders");
    r.import("app.py", "shop", "checkout", "checkout");
    r.import("app.py", "shop", "orders", "orders");
    r.call(&main, "", "checkout", 4);
    // This one is the module itself.
    r.call(&main, "orders", "create", 5);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &checkout, "static", 0.90);
    expect(&res, EdgeType::Calls, &main, &create, "static", 0.90);
    let (app, orders) = (file_id("app.py"), file_id("shop/orders.py"));
    expect(&res, EdgeType::Imports, &app, &orders, "static", 0.90);
    assert!(edge(&res, EdgeType::Imports, &app, &file_id("shop/checkout.py")).is_none());
}

#[test]
fn a_definition_or_a_variable_of_a_package_hides_its_module() {
    let (mut r, main) = shop();
    r.file("shop/celery.py", "");
    let run_worker = r.function("shop/celery.py", "run_worker");
    let own = r.class("shop/__init__.py", "orders");
    let of_class = r.method("shop/__init__.py", "orders", "create");
    let of_module = r.function("shop/orders.py", "create");
    // `celery = make_celery()`
    r.at_top("shop/__init__.py", "celery", at_top::VALUE);
    r.import("app.py", "shop", "celery", "celery");
    r.import("app.py", "shop", "orders", "orders");
    r.call(&main, "celery", "run_worker", 4);
    r.call(&main, "", "orders", 5);
    r.call(&main, "orders", "create", 6);
    let res = run(&r);
    assert_ne!(
        edge(&res, EdgeType::Calls, &main, &run_worker).map(|e| e.method.as_str()),
        Some("static")
    );
    expect(&res, EdgeType::Calls, &main, &own, "static", 0.90);
    expect(&res, EdgeType::Calls, &main, &of_class, "static", 0.90);
    assert!(edge(&res, EdgeType::Calls, &main, &of_module).is_none());
}

#[test]
fn a_package_that_is_imported_gives_the_same_names() {
    let (mut r, main) = shop();
    r.file("shop/checkout.py", "");
    let checkout = r.function("shop/checkout.py", "checkout");
    let create = r.function("shop/orders.py", "create");
    r.import("shop/__init__.py", ".checkout", "checkout", "checkout");
    r.import("app.py", "shop", "", "shop");
    // `shop.checkout()` and `shop.orders.create()`
    r.call(&main, "shop", "checkout", 4);
    r.call(&main, "shop.orders", "create", 5);
    r.call(&main, "shop.checkout", "create", 6);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &checkout, "static", 0.90);
    let e = edge(&res, EdgeType::Calls, &main, &create).expect("a call by name");
    assert_eq!(e.method, "inferred", "nothing says what `shop.checkout.create` is");
}

#[test]
fn what_only_a_function_of_a_package_imports_is_a_guess() {
    let (mut r, main) = shop();
    r.file("shop/engine.py", "");
    let engine = r.class("shop/engine.py", "Engine");
    let start = r.function("shop/engine.py", "start");
    let of_orders = r.function("shop/orders.py", "engine");
    // `def __getattr__(name): from .engine import Engine`, and in `main()` the name of a module.
    r.import("shop/__init__.py", ".engine", "Engine", "Engine");
    r.at_top("shop/__init__.py", "Engine", at_top::INSIDE);
    r.import("shop/__init__.py", ".orders", "engine", "engine");
    r.at_top("shop/__init__.py", "engine", at_top::INSIDE);
    r.import("app.py", "shop", "Engine", "Engine");
    r.import("app.py", "shop", "engine", "engine");
    r.call(&main, "", "Engine", 4);
    r.call(&main, "engine", "start", 5);
    r.call(&main, "", "engine", 6);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &engine, "inferred", 0.50);
    expect(&res, EdgeType::Calls, &main, &start, "static", 0.90);
    let of_orders = edge(&res, EdgeType::Calls, &main, &of_orders);
    assert_ne!(of_orders.map(|e| e.method.as_str()), Some("static"));
}

#[test]
fn a_second_name_is_the_same_thing_here_and_elsewhere() {
    let (mut r, main) = shop();
    r.file("shop/names.py", "");
    let provider = r.class("shop/orders.py", "Provider");
    let load = r.method("shop/orders.py", "Provider", "load");
    let start = r.function("shop/orders.py", "start");
    let own = r.function("shop/names.py", "own");
    r.import("shop/names.py", ".orders", "Provider", "Provider");
    r.import("shop/names.py", ".", "orders", "orders");
    // `Config = Provider`, `begin = orders.start`, `go = begin`, `work = orders`
    r.other_name("shop/names.py", "Config", "Provider");
    r.other_name("shop/names.py", "begin", "orders.start");
    r.other_name("shop/names.py", "go", "begin");
    r.other_name("shop/names.py", "work", "orders");
    r.call(&own, "", "Config", 9);
    r.call(&own, "Config", "load", 10);
    r.call(&own, "", "go", 11);
    for name in ["Config", "begin", "work"] {
        r.import("app.py", "shop.names", name, name);
    }
    r.call(&main, "", "Config", 4);
    r.call(&main, "work", "start", 5);
    let res = run(&r);
    for (caller, callee) in [(&own, &provider), (&own, &load), (&own, &start)] {
        expect(&res, EdgeType::Calls, caller, callee, "static", 0.90);
    }
    expect(&res, EdgeType::Calls, &main, &provider, "static", 0.90);
    expect(&res, EdgeType::Calls, &main, &start, "static", 0.90);
}

#[test]
fn a_second_name_of_a_library_or_of_a_part_of_an_object_is_nothing_of_the_repository() {
    let (mut r, main) = shop();
    r.function("shop/orders.py", "loads");
    r.function("shop/orders.py", "save");
    r.import("app.py", "json", "", "json");
    // `session` is an object of another file.
    r.import("app.py", "shop.orders", "session", "session");
    r.other_name("app.py", "loads", "json.loads");
    r.other_name("app.py", "save", "session.save");
    r.call(&main, "", "loads", 4);
    r.call(&main, "", "save", 5);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());
    assert_eq!(res.stats.calls_external, 2);
}

#[test]
fn a_name_that_is_bound_in_two_ways_is_no_certain_one_for_others() {
    let mut r = Repo::new();
    for path in ["compat.py", "fast.py", "app.py"] {
        r.file(path, "");
    }
    // `try: from fast import parse`, `except ImportError: def parse()`, and the same
    // for a library.
    let own_dump = r.function("compat.py", "dump");
    r.function("compat.py", "parse");
    r.function("fast.py", "parse");
    r.import("compat.py", "fast", "parse", "parse");
    r.import("compat.py", "orjson", "dump", "dump");
    r.at_top("compat.py", "parse", at_top::SEVERAL);
    r.at_top("compat.py", "dump", at_top::SEVERAL);
    let main = r.function("app.py", "main");
    r.import("app.py", "compat", "parse", "parse");
    r.import("app.py", "compat", "dump", "dump");
    r.call(&main, "", "parse", 4);
    r.call(&main, "", "dump", 5);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, "unresolved:parse", "unresolved", 0.0);
    expect(&res, EdgeType::Calls, &main, &own_dump, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::Calls, &main).len(), 2);
}

#[test]
fn one_unsure_step_makes_the_whole_way_unsure() {
    let mut r = Repo::new();
    for path in ["tools/recorder.py", "scripts/kit/__init__.py", "scripts/record.py"] {
        r.file(path, "");
    }
    let write = r.function("tools/recorder.py", "write_case");
    let record = r.function("scripts/record.py", "record");
    // Something has to put `tools` on the path of Python first.
    r.import("scripts/kit/__init__.py", "recorder", "write_case", "write_case");
    r.import("scripts/record.py", "kit", "write_case", "write_case");
    r.call(&record, "", "write_case", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &record, &write, "inferred", 0.50);
}

#[test]
fn files_that_hand_a_name_to_each_other_end() {
    let mut r = Repo::new();
    for path in ["a/__init__.py", "b/__init__.py", "app.py"] {
        r.file(path, "");
    }
    let main = r.function("app.py", "main");
    r.import("a/__init__.py", "b", "load", "load");
    r.import("b/__init__.py", "a", "load", "load");
    r.other_name("app.py", "first", "second");
    r.other_name("app.py", "second", "first");
    r.import("app.py", "a", "load", "load");
    r.call(&main, "", "load", 4);
    r.call(&main, "", "first", 5);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());
}

#[test]
fn the_table_of_a_model_is_found_behind_the_package_of_the_models() {
    let mut r = Repo::new();
    for path in [
        "app/__init__.py",
        "app/models/__init__.py",
        "app/models/order.py",
        "app/schemas/__init__.py",
        "app/schemas/order.py",
        "app/crud.py",
    ] {
        r.file(path, "");
    }
    let model = r.class("app/models/order.py", "Order");
    r.fact(&model, fact::TABLE_MODEL, "orders", "", 3, true);
    r.class("app/schemas/order.py", "Order");
    r.import("app/models/__init__.py", ".order", "Order", "Order");
    r.import("app/schemas/__init__.py", ".order", "Order", "Order");
    r.import("app/crud.py", "app.models", "Order", "Order");
    let list = r.function("app/crud.py", "list_orders");
    r.reads(&list, "Order", 6);
    let res = run(&r);
    let orders = table_called(&res, "orders");
    expect(&res, EdgeType::ReadsFrom, &list, &orders, "static", 0.90);
}

/// `app.ts` with a function that calls `name`, which it takes from `./shop`.
fn calls_from_shop(r: &mut Repo, name: &str) -> String {
    let main = r.function("src/app.ts", "main");
    r.import("src/app.ts", "./shop", name, name);
    r.call(&main, "", name, 4);
    main
}

#[test]
fn a_name_for_other_files_comes_before_what_the_file_calls_so_itself() {
    let mut r = Repo::new();
    for path in ["src/shop.ts", "src/other.ts", "src/app.ts"] {
        r.file(path, "");
    }
    let load = r.function("src/shop.ts", "load");
    // `import { read } from "./other"` and `export { load as read }`
    r.function("src/other.ts", "read");
    r.import("src/shop.ts", "./other", "read", "read");
    r.handed_out("src/shop.ts", "load", "read");
    let main = calls_from_shop(&mut r, "read");
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &load, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::Calls, &main).len(), 1);
}

#[test]
fn a_name_is_followed_through_files_that_rename_it_and_hand_all_on() {
    let mut r = Repo::new();
    for path in ["src/shop.ts", "src/orders.ts", "src/core.ts", "src/app.ts"] {
        r.file(path, "");
    }
    let load = r.function("src/core.ts", "load");
    // `export { load as fetchOrder }`, then `export *`, then `import { fetchOrder } from
    // "./orders"; export { fetchOrder as read }`
    r.handed_out("src/core.ts", "load", "fetchOrder");
    r.import("src/orders.ts", "./core", "*", "");
    r.import("src/shop.ts", "./orders", "fetchOrder", "fetchOrder");
    r.handed_out("src/shop.ts", "fetchOrder", "read");
    let main = calls_from_shop(&mut r, "read");
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &load, "static", 0.90);
}

#[test]
fn a_renamed_thing_of_a_library_is_not_looked_for_in_other_files() {
    let mut r = Repo::new();
    for path in ["src/shop.ts", "src/core.ts", "src/app.ts"] {
        r.file(path, "");
    }
    // `import load from "some-library"; export { load as read }; export * from "./core"`
    r.function("src/core.ts", "read");
    r.import("src/shop.ts", "some-library", "default", "load");
    r.handed_out("src/shop.ts", "load", "read");
    r.import("src/shop.ts", "./core", "*", "");
    let main = calls_from_shop(&mut r, "read");
    let res = run(&r);
    let found = edges_from(&res, EdgeType::Calls, &main);
    assert!(found.iter().all(|e| e.method != "static"), "{found:#?}");
}

#[test]
fn files_that_rename_in_a_circle_end() {
    let mut r = Repo::new();
    for path in ["src/shop.ts", "src/other.ts", "src/app.ts"] {
        r.file(path, "");
    }
    r.import("src/shop.ts", "./other", "read", "load");
    r.handed_out("src/shop.ts", "load", "read");
    r.import("src/other.ts", "./shop", "read", "load");
    r.handed_out("src/other.ts", "load", "read");
    let main = calls_from_shop(&mut r, "read");
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());
}
