//! Go: an import names a folder, with the path `go.mod` gives the module.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{fact, EdgeType, Resolved};

/// The module `example.com/shop` with the packages `cart` and `tax`.
fn shop() -> (Repo, String, String) {
    let mut r = Repo::new();
    r.file("go.mod", "shop");
    r.import("go.mod", "example.com/shop", "module", "");
    r.file("cart/cart.go", "shop");
    r.file("tax/tax.go", "shop");
    let total = r.function("cart/cart.go", "Total");
    let rate = r.function("tax/tax.go", "Rate");
    (r, total, rate)
}

/// How the one call of `caller` came out: the method, or nothing.
fn method_to<'r>(res: &'r Resolved, caller: &str, callee: &str) -> Option<&'r str> {
    edge(res, EdgeType::Calls, caller, callee).map(|e| e.method.as_str())
}

#[test]
fn a_call_through_a_package_of_the_module_is_certain() {
    let (mut r, total, rate) = shop();
    // The same name in other packages changes nothing.
    r.file("old/tax.go", "shop");
    r.function("old/tax.go", "Rate");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &total, &rate, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::Calls, &total).len(), 1);
}

#[test]
fn a_package_of_elsewhere_is_never_a_function_here() {
    for path in ["net/http/httptest", "example.org/clock", "example.com/shopping/tax"] {
        let (mut r, total, _) = shop();
        r.import("cart/cart.go", path, "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        r.call(&total, "tax.Default", "Rate", 5);
        let res = run(&r);
        assert!(edges_from(&res, EdgeType::Calls, &total).is_empty(), "{path}");
        assert_eq!(res.stats.calls_external, 2, "{path}");
    }
}

#[test]
fn what_a_package_does_not_define_is_not_looked_for_in_another() {
    let (mut r, total, _) = shop();
    r.file("old/old.go", "shop");
    r.function("old/old.go", "Zero");
    r.file("tax/tax_test.go", "shop");
    r.function("tax/tax_test.go", "Check");
    // A method and a package that is not in the graph at all.
    r.class("tax/tax.go", "Table");
    r.method("tax/tax.go", "Table", "Lookup");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.import("cart/cart.go", "example.com/shop/generated", "*", "generated");
    r.call(&total, "tax", "Zero", 4);
    r.call(&total, "tax", "Check", 5);
    r.call(&total, "tax", "Lookup", 6);
    r.call(&total, "generated", "Rate", 7);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &total).is_empty());
    assert_eq!(res.stats.calls_external, 4);
}

#[test]
fn two_definitions_for_two_systems_are_not_narrowed_down() {
    let (mut r, total, _) = shop();
    r.file("tax/tax_windows.go", "shop");
    r.function("tax/tax_windows.go", "Rate");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &total, "unresolved:Rate", "unresolved", 0.0);
}

#[test]
fn a_value_of_a_package_here_is_still_matched_by_name() {
    let (mut r, total, _) = shop();
    r.class("tax/tax.go", "Table");
    let lookup = r.method("tax/tax.go", "Table", "Lookup");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax.Default", "Lookup", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &total, &lookup, "inferred", 0.40);
}

#[test]
fn without_a_go_mod_only_the_standard_library_is_known() {
    for (path, want) in [("example.com/shop/tax", Some("inferred")), ("net/http/httptest", None)] {
        let mut r = Repo::new();
        r.file("cart/cart.go", "shop");
        r.file("tax/tax.go", "shop");
        let total = r.function("cart/cart.go", "Total");
        let rate = r.function("tax/tax.go", "Rate");
        r.import("cart/cart.go", path, "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), want, "{path}");
    }
}

#[test]
fn the_nearest_go_mod_and_the_longest_path_decide() {
    // `tools` is a module of its own below the one of the shop.
    let (mut r, total, rate) = shop();
    r.file("tools/go.mod", "shop");
    r.import("tools/go.mod", "example.com/shop/tools", "module", "");
    r.file("tools/cmd/main.go", "shop");
    r.file("tools/lint/lint.go", "shop");
    let main = r.function("tools/cmd/main.go", "main");
    let lint = r.function("tools/lint/lint.go", "Lint");
    r.import("tools/cmd/main.go", "example.com/shop/tools/lint", "*", "lint");
    r.import("tools/cmd/main.go", "example.com/shop/tax", "*", "tax");
    r.import("cart/cart.go", "example.com/shop/tools/lint", "*", "lint");
    r.call(&main, "lint", "Lint", 4);
    r.call(&main, "tax", "Rate", 5);
    r.call(&total, "lint", "Lint", 6);
    let res = run(&r);
    assert_eq!(method_to(&res, &main, &lint), Some("static"));
    // Another module can be taken from where it is published.
    assert_eq!(method_to(&res, &main, &rate), Some("inferred"));
    assert_eq!(method_to(&res, &total, &lint), Some("inferred"));
}

#[test]
fn a_replaced_path_is_the_folder_it_is_replaced_with() {
    for (replacement, want) in [("../shared", Some("static")), ("", None), ("../../away", None)] {
        let mut r = Repo::new();
        r.file("app/go.mod", "app");
        r.import("app/go.mod", "example.com/app", "module", "");
        r.import("app/go.mod", "example.com/shared", "replace", replacement);
        r.file("app/main.go", "app");
        r.file("shared/money/money.go", "shared");
        let main = r.function("app/main.go", "main");
        let round = r.function("shared/money/money.go", "Round");
        r.import("app/main.go", "example.com/shared/money", "*", "money");
        r.call(&main, "money", "Round", 4);
        assert_eq!(method_to(&run(&r), &main, &round), want, "{replacement:?}");
    }
}

#[test]
fn two_modules_with_one_path_say_nothing_to_a_third() {
    let mut r = Repo::new();
    for folder in ["a", "b"] {
        r.file(&format!("{folder}/go.mod"), "x");
        r.import(&format!("{folder}/go.mod"), "example.com/app", "module", "");
        r.file(&format!("{folder}/run/run.go"), "x");
    }
    r.file("c/go.mod", "x");
    r.import("c/go.mod", "example.com/c", "module", "");
    r.file("c/main.go", "x");
    r.file("a/main.go", "x");
    let run_a = r.function("a/run/run.go", "Start");
    let only_b = r.function("b/run/run.go", "OnlyThere");
    r.function("b/run/run.go", "Start");
    let in_a = r.function("a/main.go", "main");
    let in_c = r.function("c/main.go", "main");
    for file in ["a/main.go", "c/main.go"] {
        r.import(file, "example.com/app/run", "*", "run");
    }
    r.call(&in_a, "run", "Start", 4);
    r.call(&in_c, "run", "Start", 5);
    r.call(&in_c, "run", "OnlyThere", 6);
    let res = run(&r);
    assert_eq!(method_to(&res, &in_a, &run_a), Some("static"));
    expect(&res, EdgeType::Calls, &in_c, "unresolved:Start", "unresolved", 0.0);
    assert_eq!(method_to(&res, &in_c, &only_b), Some("inferred"));
}

#[test]
fn two_imports_for_one_name_are_not_told_apart() {
    // The name of the first is only taken from its path; the second is written.
    let (mut r, total, rate) = shop();
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.import("cart/cart.go", "example.org/rates", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_eq!(method_to(&run(&r), &total, &rate), Some("inferred"));
}

#[test]
fn a_package_has_the_name_its_files_give_it() {
    for (name, receiver, want) in [
        // `import "example.com/shop/tax"`, and the files there say `package rates`.
        ("", "rates", Some("static")),
        // `import tax "example.com/shop/tax"`.
        ("*", "tax", Some("static")),
    ] {
        let (mut r, total, rate) = shop();
        r.import("tax/tax.go", "rates", "package", "_");
        r.import("cart/cart.go", "example.com/shop/tax", name, "tax");
        r.call(&total, receiver, "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), want, "{name:?} {receiver}");
    }
}

#[test]
fn a_program_is_no_package_to_import() {
    let (mut r, total, rate) = shop();
    // A script beside the package, with a function of the same name.
    r.file("tax/make.go", "shop");
    r.function("tax/make.go", "Rate");
    r.import("tax/make.go", "main", "package", "_");
    r.import("cart/cart.go", "example.com/shop/tax", "", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_eq!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn a_variable_called_like_a_package_hides_it() {
    for path in ["example.com/shop/tax", "net/http/httptest"] {
        let (mut r, total, rate) = shop();
        r.class("tax/tax.go", "Table");
        let lookup = r.method("tax/tax.go", "Table", "Lookup");
        r.import("cart/cart.go", path, "*", "tax");
        r.fact(&total, fact::BOUND, "tax", "value", 5, true);
        r.call(&total, "tax", "Lookup", 5);
        let res = run(&r);
        assert_eq!(method_to(&res, &total, &lookup), Some("inferred"), "{path}");
        assert_eq!(method_to(&res, &total, &rate), None);
    }
}

#[test]
fn a_dot_import_brings_in_exactly_one_folder() {
    let (mut r, total, rate) = shop();
    // A folder with the same last part.
    r.file("old/tax/tax.go", "shop");
    r.function("old/tax/tax.go", "Old");
    r.file("tax/other.go", "shop");
    r.function("tax/other.go", "Several");
    r.function("old/tax/tax.go", "Several");
    r.import("cart/cart.go", "example.com/shop/tax", "*", ".");
    r.call(&total, "", "Rate", 4);
    r.call(&total, "", "Old", 5);
    r.call(&total, "", "Several", 6);
    let res = run(&r);
    assert_eq!(method_to(&res, &total, &rate), Some("static"));
    assert_eq!(edges_from(&res, EdgeType::Calls, &total).len(), 2);
    assert_eq!(res.stats.calls_external, 1);

    // A dot import of something else leaves the own package as it is. The one
    // `Rate` of the own folder is certain: the compiler refuses a second one.
    let (mut r, total, rate) = shop();
    r.file("cart/rates.go", "shop");
    let own = r.function("cart/rates.go", "Rate");
    r.import("cart/cart.go", "example.org/else", "*", ".");
    r.call(&total, "", "Rate", 4);
    let res = run(&r);
    assert_eq!(method_to(&res, &total, &own), Some("static"));
    assert_eq!(method_to(&res, &total, &rate), None);
}

#[test]
fn a_blank_import_gives_no_name() {
    let (mut r, total, rate) = shop();
    r.import("cart/cart.go", "example.com/shop/tax", "*", "_");
    r.call(&total, "_", "Rate", 4);
    assert_ne!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn routes_and_tables_take_the_package_too() {
    let (mut r, total, rate) = shop();
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.route_to(&total, "/rate", "tax.Rate", 4);
    let res = run(&r);
    let routed = edges_from(&res, EdgeType::ExposesApi, &rate);
    assert_eq!(routed.iter().map(|e| e.method.as_str()).collect::<Vec<_>>(), ["static"]);

    let (mut r, total, rate) = shop();
    r.import("cart/cart.go", "example.org/tax", "*", "tax");
    r.route_to(&total, "/rate", "tax.Rate", 4);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::ExposesApi, &rate).is_empty());
}
