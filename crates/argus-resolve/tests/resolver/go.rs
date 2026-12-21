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
    let cases = [
        ("../shared", Some("static")),
        ("example.com/fork@v1.0.0", None),
        ("../../away", None),
    ];
    for (replacement, want) in cases {
        let mut r = Repo::new();
        r.file("app/go.mod", "app");
        r.import("app/go.mod", "example.com/app", "module", "");
        r.import("app/go.mod", "example.com/shared", "require", "v0.0.0");
        r.import("app/go.mod", "example.com/shared", "replace", replacement);
        r.file("app/main.go", "app");
        r.file("shared/go.mod", "shared");
        r.import("shared/go.mod", "example.com/shared", "module", "");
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
    // A script beside the package, with a function of the same name: `go` builds it
    // only with `//go:build ignore`, or else refuses a folder of two packages.
    for (built, want) in [("built 000000 000000", "static"), ("_", "inferred")] {
        let (mut r, total, rate) = shop();
        r.file("tax/make.go", "shop");
        r.function("tax/make.go", "Rate");
        r.import("tax/make.go", "main", "package", built);
        r.import("tax/tax.go", "tax", "package", "_");
        r.import("cart/cart.go", "example.com/shop/tax", "", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), Some(want), "{built}");
    }
}

#[test]
fn a_folder_that_go_builds_only_on_some_systems_is_not_sure() {
    // `//go:build linux` on every file, or one for Windows and one for the rest.
    for (built, other, want) in [
        ("built 110000 110000", None, "inferred"),
        ("built 000011 000011", Some("built 111100 111100"), "static"),
        ("built 000000 000000", None, "inferred"),
        // Only with cgo on, or not known here.
        ("built cccccc nnnnnn", None, "inferred"),
        ("built uuuuuu uuuuuu", Some("_"), "inferred"),
        // A file that `go` refuses.
        ("built 0000xx 0000xx", Some("_"), "inferred"),
    ] {
        let (mut r, total, rate) = shop();
        r.import("tax/tax.go", "tax", "package", built);
        if let Some(other) = other {
            r.file("tax/other.go", "shop");
            r.import("tax/other.go", "tax", "package", other);
        }
        r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), Some(want), "{built}");
    }
    // A file whose name starts with `_` is none that `go` reads.
    let (mut r, total, _) = shop();
    r.file("tax/_old.go", "shop");
    let old = r.function("tax/_old.go", "Old");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Old", 4);
    assert_eq!(method_to(&run(&r), &total, &old), None);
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

/// Two modules beside each other: `app` calls `store.Open` of `lib`.
fn two_modules() -> (Repo, String, String) {
    let mut r = Repo::new();
    for (folder, path) in [("app", "example.com/app"), ("lib", "example.com/lib")] {
        r.file(&format!("{folder}/go.mod"), folder);
        r.import(&format!("{folder}/go.mod"), path, "module", "");
    }
    r.file("app/web/web.go", "app");
    r.file("lib/store/store.go", "lib");
    let serve = r.function("app/web/web.go", "Serve");
    let open = r.function("lib/store/store.go", "Open");
    r.import("app/web/web.go", "example.com/lib/store", "*", "store");
    r.call(&serve, "store", "Open", 4);
    (r, serve, open)
}

#[test]
fn a_go_work_makes_a_call_into_a_module_it_uses_certain() {
    // (where the `go.work` is, the folders it uses) -> how the call comes out.
    let cases: [(&str, &[&str], Option<&str>); 6] = [
        ("", &[], Some("inferred")),
        ("go.work", &["./app", "./lib"], Some("static")),
        ("go.work", &["app", "lib/"], Some("static")),
        // The workspace does not name the module of the caller: `go` refuses to
        // build it there, and the call stays as without a `go.work`.
        ("go.work", &["./lib"], Some("inferred")),
        // One beside the caller's module is not looked at.
        ("tools/go.work", &["../app", "../lib"], Some("inferred")),
        // The nearest one counts, and this one does not name `lib`.
        ("app/go.work", &[".", "../other"], Some("inferred")),
    ];
    for (work, used, want) in cases {
        let (mut r, serve, open) = two_modules();
        if !work.is_empty() {
            r.file(work, "app");
            for folder in used {
                r.import(work, "", "use", folder);
            }
        }
        assert_eq!(method_to(&run(&r), &serve, &open), want, "{work} {used:?}");
    }
}

#[test]
fn the_replacements_of_a_workspace_and_of_its_modules_count() {
    // `shared` is no module of the workspace; a `replace` line says where it is.
    let build = |lines: &[(&str, &str)]| {
        let (mut r, serve, _) = two_modules();
        r.file("go.work", "app");
        r.import("go.work", "", "use", "./app");
        r.import("go.work", "", "use", "./lib");
        r.import("app/go.mod", "example.com/shared", "require", "v0.0.0");
        for (file, folder) in lines {
            r.import(file, "example.com/shared", "replace", folder);
        }
        for folder in ["shared", "fork"] {
            r.file(&format!("{folder}/go.mod"), folder);
            r.import(&format!("{folder}/go.mod"), "example.com/shared", "module", "");
            r.file(&format!("{folder}/money/money.go"), folder);
        }
        let round = r.function("shared/money/money.go", "Round");
        let forked = r.function("fork/money/money.go", "Round");
        r.import("app/web/web.go", "example.com/shared/money", "*", "money");
        r.call(&serve, "money", "Round", 5);
        let res = run(&r);
        (
            method_to(&res, &serve, &round).map(str::to_string),
            method_to(&res, &serve, &forked).map(str::to_string),
        )
    };
    let shared = (Some("static".to_string()), None);
    // The `go.mod` of another module of the workspace counts for the whole build.
    assert_eq!(build(&[("lib/go.mod", "../shared")]), shared);
    // Two modules that say the same are no two answers.
    assert_eq!(
        build(&[("lib/go.mod", "../shared"), ("app/go.mod", "../shared")]),
        shared
    );
    // What the `go.work` says goes before what a module says.
    assert_eq!(build(&[("app/go.mod", "../fork"), ("go.work", "./shared")]), shared);
    // Taken from elsewhere: nothing of the repository.
    assert_eq!(build(&[("go.work", "example.com/fork@v1.0.0")]), (None, None));
    // Two modules that do not agree: `go` refuses that, and no folder is picked.
    let (sure, other) = build(&[("app/go.mod", "../shared"), ("lib/go.mod", "../fork")]);
    assert_ne!(sure.as_deref(), Some("static"));
    assert_ne!(other.as_deref(), Some("static"));
}

/// What is said in which file: (file, path, name, folder). A file that is not one
/// of `two_modules` is added.
type Said<'s> = &'s [(&'s str, &'s str, &'s str, &'s str)];

/// How the call from the app into the library comes out, when a `go.work` uses both
/// and `more` is said too.
fn in_workspace(more: Said) -> Option<String> {
    let (mut r, serve, open) = two_modules();
    let mut known = vec!["go.work", "app/go.mod", "lib/go.mod"];
    r.file("go.work", "app");
    r.import("go.work", "", "use", "./app");
    r.import("go.work", "", "use", "./lib");
    for (file, path, name, folder) in more {
        if !known.contains(file) {
            known.push(file);
            r.file(file, "app");
        }
        r.import(file, path, name, folder);
    }
    method_to(&run(&r), &serve, &open).map(str::to_string)
}

#[test]
fn nothing_is_sure_in_a_workspace_that_go_refuses() {
    assert_eq!(in_workspace(&[]).as_deref(), Some("static"));
    let refused: [Said; 11] = [
        // A folder that is no module, one that is named twice, one outside of the
        // repository.
        &[("go.work", "", "use", "./docs")],
        &[("go.work", "", "use", "./lib/")],
        &[("go.work", "", "use", "/elsewhere/mod")],
        // A module of it that it takes from elsewhere at every version.
        &[("go.work", "example.com/lib", "replace", "./lib")],
        // A line that `go` refuses.
        &[("go.work", "", "unread", "")],
        // A module that needs a newer Go than the workspace says: `1.22` is older
        // than `1.22.0`, and a `go.work` without a `go` line is for Go 1.18.
        &[("go.work", "1.21", "go", ""), ("lib/go.mod", "1.22", "go", "")],
        &[("go.work", "1.22", "go", ""), ("lib/go.mod", "1.22.0", "go", "")],
        &[("lib/go.mod", "1.21", "go", "")],
        // A module whose `go.mod` `go` refuses.
        &[("lib/go.mod", "", "unread", "main")],
        // Two modules that take one path from two folders.
        &[
            ("app/go.mod", "example.com/x", "replace", "../x1"),
            ("lib/go.mod", "example.com/x", "replace", "../x2"),
        ],
        // The nearest `go.work` above the app says nothing, so it does not name it.
        &[("app/go.work", "", "", "")],
    ];
    for more in refused {
        assert_eq!(in_workspace(more).as_deref(), Some("inferred"), "{more:?}");
    }
    let built: [Said; 5] = [
        // For one version only, and the same in two modules.
        &[("go.work", "example.com/lib@v1.0.0", "replace", "./lib")],
        &[("go.work", "1.22.0", "go", ""), ("lib/go.mod", "1.22", "go", "")],
        // Before Go 1.21 a module may be newer than the workspace.
        &[("go.work", "1.19", "go", ""), ("lib/go.mod", "1.20", "go", "")],
        &[("lib/go.mod", "1.20", "go", "")],
        &[
            ("app/go.mod", "example.com/x", "replace", "../x1"),
            ("lib/go.mod", "example.com/x", "replace", "../x1"),
        ],
    ];
    for more in built {
        assert_eq!(in_workspace(more).as_deref(), Some("static"), "{more:?}");
    }
}

#[test]
fn the_go_work_is_looked_for_from_the_folder_of_the_module() {
    // One below the module is not where `go` runs for it.
    let below: Said = &[("app/web/go.work", "", "use", "../../lib")];
    assert_eq!(in_workspace(below).as_deref(), Some("static"));
}

/// The app requires `example.com/shared` in `version`; a `replace` line of the
/// `go.work` for `v1.0.0` takes it from `fork`, and one of the app for every
/// version from `shared`. Which one the call reaches, and how.
fn replaced_at(version: Option<&str>) -> (Option<String>, Option<String>) {
    let (mut r, serve, _) = two_modules();
    r.file("go.work", "app");
    r.import("go.work", "", "use", "./app");
    r.import("go.work", "", "use", "./lib");
    r.import("go.work", "example.com/shared@v1.0.0", "replace", "./fork");
    r.import("app/go.mod", "example.com/shared", "replace", "../shared");
    if let Some(version) = version {
        for module in ["go.work", "app/go.mod", "lib/go.mod"] {
            r.import(module, "1.22", "go", "");
        }
        r.import("app/go.mod", "example.com/shared", "require", version);
    }
    for folder in ["shared", "fork"] {
        r.file(&format!("{folder}/go.mod"), folder);
        r.import(&format!("{folder}/go.mod"), "example.com/shared", "module", "");
        r.file(&format!("{folder}/money/money.go"), folder);
    }
    let round = r.function("shared/money/money.go", "Round");
    let forked = r.function("fork/money/money.go", "Round");
    r.import("app/web/web.go", "example.com/shared/money", "*", "money");
    r.call(&serve, "money", "Round", 5);
    let res = run(&r);
    let to = |callee: &str| method_to(&res, &serve, callee).map(str::to_string);
    (to(&round), to(&forked))
}

#[test]
fn a_replace_line_for_one_version_counts_for_that_version_only() {
    let sure = Some("static".to_string());
    assert_eq!(replaced_at(Some("v1.0.0")), (None, sure.clone()));
    assert_eq!(replaced_at(Some("v2.0.0")), (sure, None));
    // Which version is required is not known: neither is sure.
    let (round, forked) = replaced_at(None);
    assert_ne!(round.as_deref(), Some("static"));
    assert_ne!(forked.as_deref(), Some("static"));
}

#[test]
fn a_replace_line_that_go_does_not_use_is_no_sure_answer() {
    // (what the app's `go.mod` says, whether `lib` has one) -> the call.
    let cases: [(Said, bool, &str); 4] = [
        (
            &[
                ("app/go.mod", "1.22", "go", ""),
                ("app/go.mod", "example.com/lib", "require", "v0.0.0"),
            ],
            true,
            "static",
        ),
        // A path that the module does not require is not used.
        (&[("app/go.mod", "1.22", "go", "")], true, "inferred"),
        // Before Go 1.17 neither: `go` wants each path that it takes required.
        (&[], true, "inferred"),
        // A folder without a `go.mod` is refused.
        (&[], false, "inferred"),
    ];
    for (said, has_go_mod, want) in cases {
        let mut r = Repo::new();
        r.file("app/go.mod", "app");
        r.import("app/go.mod", "example.com/app", "module", "");
        r.import("app/go.mod", "example.com/lib", "replace", "../lib");
        if has_go_mod {
            r.file("lib/go.mod", "lib");
            r.import("lib/go.mod", "example.com/lib", "module", "");
        }
        for (file, path, name, folder) in said {
            r.import(file, path, name, folder);
        }
        r.file("app/web/web.go", "app");
        r.file("lib/store/store.go", "lib");
        let serve = r.function("app/web/web.go", "Serve");
        let open = r.function("lib/store/store.go", "Open");
        r.import("app/web/web.go", "example.com/lib/store", "*", "store");
        r.call(&serve, "store", "Open", 4);
        assert_eq!(method_to(&run(&r), &serve, &open), Some(want), "{said:?} {has_go_mod}");
    }
}

/// The app imports `example.com/app/store`, which its own folder `store` holds;
/// `more` is said too. How the call into the app's own `store` comes out.
fn own_store(more: Said) -> Option<String> {
    let (mut r, serve, _) = two_modules();
    let mut known = vec!["app/go.mod", "lib/go.mod"];
    for (file, path, name, folder) in more {
        if !known.contains(file) {
            known.push(file);
            r.file(file, "app");
        }
        r.import(file, path, name, folder);
    }
    r.file("app/store/store.go", "app");
    let own = r.function("app/store/store.go", "Save");
    for other in ["fork/store.go", "x/store.go"] {
        r.file(other, "app");
        r.function(other, "Save");
    }
    r.import("app/web/web.go", "example.com/app/store", "*", "own");
    r.call(&serve, "own", "Save", 6);
    method_to(&run(&r), &serve, &own).map(str::to_string)
}

#[test]
fn a_package_that_two_modules_of_the_build_hold_is_none_for_sure() {
    let work: Said = &[("go.work", "", "use", "./app"), ("go.work", "", "use", "./lib")];
    assert_eq!(own_store(work).as_deref(), Some("static"));
    // A module of the workspace has the longer path, and holds it too.
    let mut both = work.to_vec();
    both.extend([
        ("go.work", "", "use", "./x"),
        ("x/go.mod", "example.com/app/store", "module", ""),
    ]);
    assert_eq!(own_store(&both[..2]).as_deref(), Some("static"));
    assert_ne!(own_store(&both).as_deref(), Some("static"));
    // A `replace` line for a longer path that no module requires is not used.
    let mut unused = work.to_vec();
    unused.extend([
        ("go.work", "example.com/app/store", "replace", "./fork"),
        ("fork/go.mod", "example.com/app/store", "module", ""),
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "1.22", "go", ""),
        ("lib/go.mod", "1.22", "go", ""),
    ]);
    assert_eq!(own_store(&unused).as_deref(), Some("static"));
    // Also when it requires that path: in a workspace `go` takes the package from the
    // module of the workspace. Without a `go.work` it refuses the two.
    let mut required = unused.clone();
    required.push(("app/go.mod", "example.com/app/store", "require", "v0.0.0"));
    assert_eq!(own_store(&required).as_deref(), Some("static"));
    let single: Vec<_> = required.into_iter().filter(|s| !s.0.starts_with("go.work")).collect();
    let single = [
        single,
        vec![("app/go.mod", "example.com/app/store", "replace", "../fork")],
    ]
    .concat();
    assert_ne!(own_store(&single).as_deref(), Some("static"));
}

#[test]
fn a_folder_with_its_own_go_mod_is_no_part_of_the_module_above() {
    let (mut r, serve, _) = two_modules();
    r.file("app/vendored/go.mod", "app");
    r.import("app/vendored/go.mod", "example.com/other", "module", "");
    r.file("app/vendored/pay/pay.go", "app");
    let pay = r.function("app/vendored/pay/pay.go", "Pay");
    r.import("app/web/web.go", "example.com/app/vendored/pay", "*", "pay");
    r.call(&serve, "pay", "Pay", 6);
    assert_ne!(method_to(&run(&r), &serve, &pay), Some("static"));
}

#[test]
fn an_internal_package_is_only_for_the_code_around_it() {
    let (mut r, serve, _) = two_modules();
    r.file("go.work", "app");
    r.import("go.work", "", "use", "./app");
    r.import("go.work", "", "use", "./lib");
    r.file("lib/internal/keys/keys.go", "lib");
    let keys = r.function("lib/internal/keys/keys.go", "Load");
    let open = r.function("lib/store/store.go", "Close");
    for (caller, line) in [(&serve, 6), (&open, 7)] {
        let file = if caller == &serve {
            "app/web/web.go"
        } else {
            "lib/store/store.go"
        };
        r.import(file, "example.com/lib/internal/keys", "*", "keys");
        r.call(caller, "keys", "Load", line);
    }
    let res = run(&r);
    assert_ne!(method_to(&res, &serve, &keys), Some("static"));
    assert_eq!(method_to(&res, &open, &keys), Some("static"));
}

#[test]
fn a_go_mod_with_two_paths_gives_none() {
    let (mut r, total, rate) = shop();
    r.import("go.mod", "example.com/store", "module", "");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_ne!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn a_package_that_comes_with_go_is_never_sure_in_a_module() {
    // A module called `log`: `log/slog` comes with Go too, `log/extra` does not.
    for (folder, want) in [("slog", "inferred"), ("extra", "static")] {
        let mut r = Repo::new();
        r.file("go.mod", "log");
        r.import("go.mod", "log", "module", "");
        r.file(&format!("{folder}/a.go"), "log");
        r.file("main/main.go", "log");
        let info = r.function(&format!("{folder}/a.go"), "Info");
        let main = r.function("main/main.go", "main");
        r.import("main/main.go", &format!("log/{folder}"), "*", "pkg");
        r.call(&main, "pkg", "Info", 4);
        assert_eq!(method_to(&run(&r), &main, &info), Some(want), "{folder}");
    }
}

/// The app imports `example.com/store/db`; the repository has the store twice, in
/// `a/store` and `b/store`, and `more` is said too. How the call reaches each.
fn store_call(more: Said) -> (Option<String>, Option<String>) {
    let (mut r, serve, _) = two_modules();
    let mut known = vec!["app/go.mod", "lib/go.mod"];
    for folder in ["a", "b"] {
        let go_mod = format!("{folder}/store/go.mod");
        r.file(&go_mod, folder);
        r.import(&go_mod, "example.com/store", "module", "");
        r.file(&format!("{folder}/store/db/db.go"), folder);
    }
    known.extend(["a/store/go.mod", "b/store/go.mod"]);
    for (file, path, name, folder) in more {
        if !known.contains(file) {
            known.push(file);
            r.file(file, "app");
        }
        r.import(file, path, name, folder);
    }
    let in_a = r.function("a/store/db/db.go", "Get");
    let in_b = r.function("b/store/db/db.go", "Get");
    r.import("app/web/web.go", "example.com/store/db", "*", "db");
    r.call(&serve, "db", "Get", 7);
    let res = run(&r);
    let to = |callee: &str| method_to(&res, &serve, callee).map(str::to_string);
    (to(&in_a), to(&in_b))
}

fn sure() -> Option<String> {
    Some("static".to_string())
}

#[test]
fn the_modules_of_a_workspace_are_looked_at_in_the_order_of_their_lines() {
    // `lib` takes v1.0.0 of the store from `b`, the app every version from `a`.
    let lines = |first: &'static str, second: &'static str| {
        vec![
            ("go.work", "0", "use", first),
            ("go.work", "1", "use", second),
            ("go.work", "1.22", "go", ""),
            ("app/go.mod", "example.com/store", "require", "v1.0.0"),
            ("lib/go.mod", "example.com/store@v1.0.0", "replace", "../b/store"),
            ("app/go.mod", "example.com/store", "replace", "../a/store"),
        ]
    };
    // The last module with a line wins...
    assert_eq!(store_call(&lines("./lib", "./app")), (sure(), None));
    // ...but a later one with a line for the version that names another folder is
    // refused.
    let (a, b) = store_call(&lines("./app", "./lib"));
    assert_ne!(a, sure());
    assert_ne!(b, sure());
}

#[test]
fn of_two_versions_that_modules_of_a_workspace_require_go_takes_the_newer() {
    let said: Said = &[
        ("go.work", "", "use", "./app"),
        ("go.work", "", "use", "./lib"),
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("lib/go.mod", "example.com/store", "require", "v1.2.0"),
        ("go.work", "example.com/store@v1.0.0", "replace", "./a/store"),
        ("go.work", "example.com/store@v1.2.0", "replace", "./b/store"),
    ];
    assert_eq!(store_call(said), (None, sure()));
}

#[test]
fn a_module_that_another_one_needs_newer_builds_nothing_alone() {
    // The app takes `mid` from the repository; `mid` may require the store too.
    let base = vec![
        ("app/go.mod", "1.22", "go", ""),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/mid", "require", "v0.0.0"),
        ("app/go.mod", "example.com/mid", "replace", "../mid"),
        ("app/go.mod", "example.com/store@v1.0.0", "replace", "../a/store"),
        ("app/go.mod", "example.com/store@v1.2.0", "replace", "../b/store"),
        ("mid/go.mod", "example.com/mid", "module", ""),
        ("mid/go.mod", "1.22", "go", ""),
    ];
    assert_eq!(store_call(&base), (sure(), None));
    // `mid` asks for a newer store, or a newer Go: `go` wants the app's `go.mod`
    // changed first.
    for more in [
        ("mid/go.mod", "example.com/store", "require", "v1.2.0"),
        ("mid/go.mod", "1.24", "go", ""),
    ] {
        let said = [base.clone(), vec![more]].concat();
        let (a, b) = store_call(&said);
        assert!(a != sure() && b != sure(), "{more:?}");
    }
    // In a workspace `go` takes the newer store, and a newer Go of `mid` is fine.
    let work = vec![
        ("go.work", "", "use", "./app"),
        ("go.work", "1.22", "go", ""),
        ("mid/go.mod", "example.com/store", "require", "v1.2.0"),
        ("mid/go.mod", "1.24", "go", ""),
    ];
    assert_eq!(store_call(&[base, work].concat()), (None, sure()));
}

#[test]
fn a_module_that_go_cannot_build_alone_makes_nothing_sure() {
    let base = vec![
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/store", "replace", "../a/store"),
    ];
    assert_eq!(store_call(&base).0, sure());
    for more in [
        ("app/go.mod", "example.com/store@v1.0.0", "exclude", ""),
        ("app/go.mod", "example.com/store", "require", "v1.1.0"),
        ("app/go.mod", "example.com/store", "replace", "../b/store"),
        ("app/go.mod", "", "unread", "main"),
        ("a/store/go.mod", "", "unread", ""),
    ] {
        let said = [base.clone(), vec![more]].concat();
        let (a, b) = store_call(&said);
        assert!(a != sure() && b != sure(), "{more:?}");
    }
    // What `go` refuses only of the module it runs in is fine of one it requires.
    let said = [base, vec![("a/store/go.mod", "", "unread", "main")]].concat();
    assert_eq!(store_call(&said).0, sure());
}

#[test]
fn a_workspace_with_two_modules_of_one_path_builds_nothing() {
    let said: Said = &[
        ("go.work", "", "use", "./x"),
        ("x/go.mod", "example.com/lib", "module", ""),
    ];
    assert_eq!(in_workspace(said).as_deref(), Some("inferred"));
}

#[test]
fn a_go_mod_without_a_path_makes_nothing_sure() {
    let mut r = Repo::new();
    r.file("go.mod", "shop");
    r.file("cart/cart.go", "shop");
    r.file("tax/tax.go", "shop");
    let total = r.function("cart/cart.go", "Total");
    let rate = r.function("tax/tax.go", "Rate");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_ne!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn an_import_path_that_go_refuses_is_no_folder() {
    for (folder, path) in [
        ("tax", "example.com/shop/cart/../tax"),
        ("aux", "example.com/shop/aux"),
        ("tax~1", "example.com/shop/tax~1"),
        ("tax rates", "example.com/shop/tax rates"),
        // `go` takes a package in a `vendor` folder only from there, and refuses an
        // argument that starts with a sign.
        ("vendor/tax", "example.com/shop/vendor/tax"),
        ("lib/vendor/tax", "example.com/shop/lib/vendor/tax"),
        ("+tax", "example.com/shop/+tax"),
    ] {
        let mut r = Repo::new();
        r.file("go.mod", "shop");
        r.import("go.mod", "example.com/shop", "module", "");
        r.file("cart/cart.go", "shop");
        r.file(&format!("{folder}/tax.go"), "shop");
        let total = r.function("cart/cart.go", "Total");
        let rate = r.function(&format!("{folder}/tax.go"), "Rate");
        r.import("cart/cart.go", path, "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_ne!(method_to(&run(&r), &total, &rate), Some("static"), "{path}");
    }
}

#[test]
fn the_godebug_lines_of_a_module_count_only_without_a_go_work() {
    let (mut r, total, rate) = shop();
    r.import("go.mod", "", "unread", "alone");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_eq!(method_to(&run(&r), &total, &rate), Some("inferred"));
    let said: Said = &[
        ("app/go.mod", "", "unread", "alone"),
        ("lib/go.mod", "", "unread", "alone"),
    ];
    assert_eq!(in_workspace(said).as_deref(), Some("static"));
}

#[test]
fn before_go_1_17_what_a_module_of_the_build_requires_is_in_the_build() {
    // The app does not require the store; `mid`, which it takes from the repository,
    // does.
    let said = |go: &'static str| {
        let mut said = vec![
            ("app/go.mod", "example.com/mid", "require", "v0.0.0"),
            ("app/go.mod", "example.com/mid", "replace", "../mid"),
            ("app/go.mod", "example.com/store", "replace", "../a/store"),
            ("mid/go.mod", "example.com/mid", "module", ""),
            ("mid/go.mod", "example.com/store", "require", "v1.0.0"),
        ];
        if !go.is_empty() {
            said.extend([("app/go.mod", go, "go", ""), ("mid/go.mod", go, "go", "")]);
        }
        store_call(&said)
    };
    assert_eq!(said(""), (sure(), None));
    assert_eq!(said("1.16"), (sure(), None));
    // From Go 1.17 on the app has to require it itself.
    let (a, b) = said("1.17");
    assert!(a != sure() && b != sure());
}

#[test]
fn a_dependency_newer_than_the_module_counts_only_from_go_1_21() {
    // The app alone takes `mid` from the repository; `mid` asks for a newer Go.
    let said = |app: &'static str, mid: &'static str| {
        store_call(&[
            ("app/go.mod", app, "go", ""),
            ("app/go.mod", "example.com/store", "require", "v1.0.0"),
            ("app/go.mod", "example.com/store", "replace", "../a/store"),
            ("app/go.mod", "example.com/mid", "require", "v0.0.0"),
            ("app/go.mod", "example.com/mid", "replace", "../mid"),
            ("mid/go.mod", "example.com/mid", "module", ""),
            ("mid/go.mod", mid, "go", ""),
        ])
        .0
    };
    assert_eq!(said("1.16", "1.20"), sure());
    assert_ne!(said("1.16", "1.21"), sure());
    assert_ne!(said("1.22", "1.23"), sure());
}

#[test]
fn what_a_main_module_excludes_is_dropped_from_every_go_mod() {
    // Alone: `mid` asks for the store in v1.2.0, which the app excludes; the app
    // keeps v1.0.0.
    let alone: Said = &[
        ("app/go.mod", "1.22", "go", ""),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/store@v1.2.0", "exclude", ""),
        ("app/go.mod", "example.com/mid", "require", "v0.0.0"),
        ("app/go.mod", "example.com/mid", "replace", "../mid"),
        ("app/go.mod", "example.com/store@v1.0.0", "replace", "../a/store"),
        ("app/go.mod", "example.com/store@v1.2.0", "replace", "../b/store"),
        ("mid/go.mod", "example.com/mid", "module", ""),
        ("mid/go.mod", "1.22", "go", ""),
        ("mid/go.mod", "example.com/store", "require", "v1.2.0"),
    ];
    assert_eq!(store_call(alone), (sure(), None));
    // In a workspace, what `lib` excludes the app requires no longer.
    let work: Said = &[
        ("go.work", "", "use", "./app"),
        ("go.work", "", "use", "./lib"),
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/store", "replace", "../a/store"),
    ];
    assert_eq!(store_call(work), (sure(), None));
    let excluded = [
        work.to_vec(),
        vec![("lib/go.mod", "example.com/store@v1.0.0", "exclude", "")],
    ]
    .concat();
    assert_ne!(store_call(&excluded).0, sure());
}

#[test]
fn go_asks_where_every_version_comes_from_and_whether_a_folder_serves_one_path() {
    // The app requires v1.0.0 and takes every version from `a`; `lib` requires
    // v1.1.0, and takes v1.0.0 from `b`: a clash on a version that go does not
    // select.
    let work = vec![
        ("go.work", "", "use", "./app"),
        ("go.work", "", "use", "./lib"),
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/store", "replace", "../a/store"),
        ("lib/go.mod", "example.com/store", "require", "v1.1.0"),
    ];
    assert_eq!(store_call(&work), (sure(), None));
    let clash = [
        work.clone(),
        vec![("lib/go.mod", "example.com/store@v1.0.0", "replace", "../b/store")],
    ]
    .concat();
    let (a, b) = store_call(&clash);
    assert!(a != sure() && b != sure());
    // One folder for two paths.
    let twice = [
        work,
        vec![
            ("app/go.mod", "example.com/other", "require", "v1.0.0"),
            ("app/go.mod", "example.com/other", "replace", "../a/store"),
        ],
    ]
    .concat();
    assert_ne!(store_call(&twice).0, sure());
}

#[test]
fn a_version_of_a_main_module_from_a_folder_raises_what_it_requires() {
    // In a workspace the app requires `lib` v1.0.0, which it takes from `libv1`;
    // `libv1` asks for the store in v1.2.0.
    let said: Said = &[
        ("go.work", "", "use", "./app"),
        ("go.work", "", "use", "./lib"),
        ("go.work", "1.22", "go", ""),
        ("go.work", "example.com/store@v1.0.0", "replace", "./a/store"),
        ("go.work", "example.com/store@v1.2.0", "replace", "./b/store"),
        ("app/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/lib", "require", "v1.0.0"),
        ("app/go.mod", "example.com/lib@v1.0.0", "replace", "../libv1"),
        ("libv1/go.mod", "example.com/lib", "module", ""),
        ("libv1/go.mod", "example.com/store", "require", "v1.2.0"),
    ];
    assert_eq!(store_call(said), (None, sure()));
}

#[test]
fn folders_outside_of_the_repository_are_compared_as_go_joins_them() {
    let say = |app: &'static str, lib: &'static str| {
        in_workspace(&[
            ("go.work", "1.22", "go", ""),
            ("app/go.mod", "example.com/z", "replace", app),
            ("lib/go.mod", "example.com/z", "replace", lib),
        ])
    };
    assert_eq!(say("../../z", "../../z/").as_deref(), Some("static"));
    assert_ne!(say("../../z", "../../../z").as_deref(), Some("static"));
}

#[test]
fn a_go_mod_written_in_another_case_makes_nothing_sure() {
    let (mut r, total, rate) = shop();
    r.file("tax/Go.mod", "shop");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_ne!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn one_place_for_two_paths_counts_as_the_line_writes_it() {
    let said = |x: &'static str, y: &'static str| {
        store_call(&[
            ("app/go.mod", "example.com/store", "require", "v1.0.0"),
            ("app/go.mod", "example.com/other", "require", "v1.0.0"),
            ("app/go.mod", "example.com/store", "replace", x),
            ("app/go.mod", "example.com/other", "replace", y),
        ])
        .0
    };
    assert_ne!(said("../a/store", "../a/store"), sure());
    // `go` compares them as written.
    assert_eq!(said("../a/store", "../a/store/"), sure());
}

#[test]
fn two_imports_that_differ_only_in_case_are_not_sure() {
    let (mut r, total, rate) = shop();
    r.file("cart/other.go", "shop");
    r.import("cart/other.go", "example.com/shop/Tax", "*", "tax");
    r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
    r.call(&total, "tax", "Rate", 4);
    assert_ne!(method_to(&run(&r), &total, &rate), Some("static"));
}

#[test]
fn a_package_needs_to_be_there_only_where_go_builds_the_file_that_imports_it() {
    // The tax package is for Linux only, or for cgo only.
    for (tax, cart, want) in [
        ("built 110000 110000", "built 110000 110000", "static"),
        ("built 110000 110000", "built 100000 000000", "static"),
        ("built 110000 110000", "_", "inferred"),
        ("built cccccc nnnnnn", "built cccccc nnnnnn", "static"),
        ("built cccccc nnnnnn", "built cccccc 000000", "static"),
        ("built cccccc nnnnnn", "_", "inferred"),
        // A file that `go` builds nowhere still has to import what it says.
        ("built 110000 110000", "built 000000 000000", "inferred"),
    ] {
        let (mut r, total, rate) = shop();
        r.import("tax/tax.go", "tax", "package", tax);
        r.import("cart/cart.go", "cart", "package", cart);
        r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), Some(want), "{tax} {cart}");
    }
}

#[test]
fn the_tests_of_a_package_name_it_too() {
    // `package tax_test` is the package of its tests; any other name `go` refuses,
    // as it refuses a file whose name starts with a sign.
    for (file, name, want) in [
        ("tax/tax_test.go", "tax_test", "static"),
        ("tax/tax_test.go", "tax", "static"),
        ("tax/tax_test.go", "rates", "inferred"),
        ("tax/-gen.go", "tax", "inferred"),
        ("tax/_gen.go", "rates", "static"),
        // Two names that differ only in case: `go` refuses the package.
        ("tax/Tax.go", "tax", "inferred"),
    ] {
        let (mut r, total, rate) = shop();
        r.import("tax/tax.go", "tax", "package", "_");
        r.file(file, "shop");
        r.import(file, name, "package", "_");
        r.import("cart/cart.go", "example.com/shop/tax", "", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), Some(want), "{file} {name}");
    }
}

#[test]
fn c_beside_a_package_needs_cgo_and_go_s_file_names() {
    // `helper.c` beside the package: only where a file of it uses cgo, or where
    // cgo is off (`go` then drops it). The same of Objective-C.
    for (file, tax, cart, want) in [
        ("tax/helper.c", "_", "_", "inferred"),
        ("tax/helper.c", "_", "built 000000 111111", "static"),
        ("tax/helper.m", "_", "_", "inferred"),
        ("tax/helper.m", "_", "built 000000 111111", "static"),
        ("tax/helper.m", "built cccccc nnnnnn", "built cccccc nnnnnn", "static"),
        (
            "tax/~helper.m",
            "built cccccc nnnnnn",
            "built cccccc nnnnnn",
            "inferred",
        ),
        ("tax/-helper.h", "_", "_", "inferred"),
        ("tax/helper.c", "built cccccc nnnnnn", "built cccccc nnnnnn", "static"),
        ("tax/helper.c", "built cccccc nnnnnn", "_", "inferred"),
        ("tax/helper.h", "_", "_", "static"),
        ("tax/+defs.h", "_", "_", "inferred"),
        ("tax/_helper.c", "_", "_", "static"),
        ("tax/kernel.cu", "_", "_", "static"),
    ] {
        let (mut r, total, rate) = shop();
        r.file(file, "shop");
        r.import("tax/tax.go", "tax", "package", tax);
        r.import("cart/cart.go", "cart", "package", cart);
        r.import("cart/cart.go", "example.com/shop/tax", "*", "tax");
        r.call(&total, "tax", "Rate", 4);
        assert_eq!(method_to(&run(&r), &total, &rate), Some(want), "{file} {tax} {cart}");
    }
}

#[test]
fn import_c_is_cgo_and_no_folder() {
    let mut r = Repo::new();
    r.file("C/c.go", "shop");
    r.file("main.go", "shop");
    let free = r.function("C/c.go", "Free");
    let main = r.function("main.go", "main");
    r.import("main.go", "C", "", "C");
    r.call(&main, "C", "Free", 4);
    assert_eq!(method_to(&run(&r), &main, &free), None);
}

#[test]
fn a_workspace_writes_the_folders_of_go_mod_lines_from_the_go_work() {
    // `./x` of the `go.work` and `../x` of the app are one folder for two paths.
    let said = |app: &'static str| {
        in_workspace(&[
            ("go.work", "1.22", "go", ""),
            ("go.work", "example.com/a", "replace", "./x"),
            ("app/go.mod", "example.com/a", "require", "v1.0.0"),
            ("app/go.mod", "example.com/b", "require", "v1.0.0"),
            ("app/go.mod", "example.com/b", "replace", app),
            ("x/go.mod", "example.com/a", "module", ""),
            ("y/go.mod", "example.com/b", "module", ""),
        ])
    };
    assert_eq!(said("../y"), sure());
    assert_ne!(said("../x"), sure());
    assert_ne!(said("./../x/"), sure());
}

#[test]
fn a_workspace_reads_the_go_mod_of_a_module_in_a_folder_outside_of_the_repository() {
    let said = |more: Said| {
        let lines = [
            vec![
                ("go.work", "1.22", "go", ""),
                ("app/go.mod", "example.com/z", "replace", "../../z"),
            ],
            more.to_vec(),
        ];
        in_workspace(&lines.concat())
    };
    // Required: what its `go.mod` asks for is not known here.
    assert_ne!(said(&[("app/go.mod", "example.com/z", "require", "v1.0.0")]), sure());
    assert_eq!(said(&[]), sure());
}

#[test]
fn a_workspace_asks_where_the_versions_its_dependencies_require_come_from() {
    // `mid` asks for the store in v1.0.0; the app takes every version from `a`, `lib`
    // that one from `b`. Below Go 1.17 `go` would read every `go.mod` behind them.
    let base: Said = &[
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "1.22", "go", ""),
        ("lib/go.mod", "1.22", "go", ""),
        ("go.work", "example.com/mid", "replace", "./mid"),
        ("lib/go.mod", "example.com/mid", "require", "v1.0.0"),
        ("mid/go.mod", "example.com/mid", "module", ""),
        ("mid/go.mod", "1.22", "go", ""),
        ("mid/go.mod", "example.com/store", "require", "v1.0.0"),
        ("app/go.mod", "example.com/store", "replace", "../a/store"),
        ("a/store/go.mod", "example.com/store", "module", ""),
        ("b/store/go.mod", "example.com/store", "module", ""),
    ];
    assert_eq!(in_workspace(base), sure());
    let clash = [
        base.to_vec(),
        vec![("lib/go.mod", "example.com/store@v1.0.0", "replace", "../b/store")],
    ]
    .concat();
    assert_ne!(in_workspace(&clash), sure());
    // When the app requires the store in v1.1.0, `go` selects that one and does not
    // read the `go.mod` of v1.0.0, which only `mid` asks for.
    let newer = [clash, vec![("app/go.mod", "example.com/store", "require", "v1.1.0")]].concat();
    assert_eq!(in_workspace(&newer), sure());
    // Unless the app requires an older `mid` than `lib` does: `go` then reads the
    // selected `mid` again, with what it requires.
    let again = [newer, vec![("app/go.mod", "example.com/mid", "require", "v0.9.0")]].concat();
    assert_ne!(in_workspace(&again), sure());
}

#[test]
fn in_a_workspace_a_module_may_exclude_what_it_requires() {
    let said: Said = &[
        ("go.work", "1.22", "go", ""),
        ("app/go.mod", "example.com/z", "require", "v1.0.0"),
        ("app/go.mod", "example.com/z@v1.0.0", "exclude", ""),
    ];
    assert_eq!(in_workspace(said), sure());
}

/// A module of a workspace: its `module` and `go` lines, and what it requires.
fn module_lines(
    folder: &'static str,
    path: &'static str,
    go: &'static str,
    requires: &[(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    let file: &'static str = Box::leak(format!("{folder}/go.mod").into_boxed_str());
    let mut lines = vec![(file, path, "module", ""), (file, go, "go", "")];
    lines.extend(requires.iter().map(|&(path, version)| (file, path, "require", version)));
    lines
}

#[test]
fn a_workspace_loads_a_module_again_as_go_does() {
    let pruned = |lines: &mut Vec<(&'static str, &'static str, &'static str, &'static str)>| {
        lines.extend([
            ("go.work", "1.22", "go", ""),
            ("app/go.mod", "1.22", "go", ""),
            ("lib/go.mod", "1.22", "go", ""),
        ]);
    };
    // `d` (Go 1.16) requires `x` again: `go` reads all below it, also the `y` that
    // `x` requires, which `app` and `lib` take from two places at v1.0.0.
    let old_dependency = |with_d: bool| {
        let mut lines = Vec::new();
        pruned(&mut lines);
        lines.extend([
            ("app/go.mod", "example.com/x", "require", "v1.0.0"),
            ("app/go.mod", "example.com/y", "require", "v1.1.0"),
            ("app/go.mod", "example.com/x", "replace", "../x"),
            ("app/go.mod", "example.com/y", "replace", "../y11"),
            ("lib/go.mod", "example.com/y@v1.0.0", "replace", "../y10"),
        ]);
        lines.extend(module_lines(
            "x",
            "example.com/x",
            "1.22",
            &[("example.com/y", "v1.0.0")],
        ));
        lines.extend(module_lines("y10", "example.com/y", "1.22", &[]));
        lines.extend(module_lines("y11", "example.com/y", "1.22", &[]));
        if with_d {
            lines.extend([
                ("app/go.mod", "example.com/d", "require", "v1.0.0"),
                ("app/go.mod", "example.com/d", "replace", "../d"),
            ]);
            lines.extend(module_lines(
                "d",
                "example.com/d",
                "1.16",
                &[("example.com/x", "v1.0.0")],
            ));
        }
        in_workspace(&lines)
    };
    assert_eq!(old_dependency(false), sure());
    assert_ne!(old_dependency(true), sure());
    // `lib` raises `p`: `go` loads the selected `p` again, its `t` (Go 1.16) with
    // all below it, and so the `u` v1.0.0 that `t` requires.
    let raised = |lib_wants: &'static str| {
        let mut lines = Vec::new();
        pruned(&mut lines);
        lines.extend([
            ("app/go.mod", "example.com/p", "require", "v1.0.0"),
            ("app/go.mod", "example.com/p", "replace", "../p"),
            ("app/go.mod", "example.com/t", "replace", "../t"),
            ("app/go.mod", "example.com/u", "replace", "../u1"),
            ("lib/go.mod", "example.com/p", "require", lib_wants),
            ("lib/go.mod", "example.com/u@v1.0.0", "replace", "../u0"),
        ]);
        lines.extend(module_lines(
            "p",
            "example.com/p",
            "1.22",
            &[("example.com/t", "v1.0.0")],
        ));
        lines.extend(module_lines(
            "t",
            "example.com/t",
            "1.16",
            &[("example.com/u", "v1.0.0")],
        ));
        lines.extend(module_lines("u1", "example.com/u", "1.22", &[]));
        in_workspace(&lines)
    };
    assert_eq!(raised("v1.0.0"), sure());
    assert_ne!(raised("v1.1.0"), sure());
}

#[test]
fn a_workspace_builds_with_a_requirement_of_go() {
    for path in ["go", "toolchain"] {
        let said = in_workspace(&[("lib/go.mod", path, "require", "v1.0.0")]);
        assert_eq!(said, sure(), "{path}");
    }
}
