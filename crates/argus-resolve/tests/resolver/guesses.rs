//! The last rung of the ladder, a match by the name alone: what it must never
//! connect (two languages, production code and a test, a name of the standard
//! library), and that a call it leaves out is counted.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{bound, fact, kind, EdgeType};
use argus_resolve::{dropped_name, Dropped};

#[test]
fn python_and_javascript_never_meet_by_name() {
    let mut r = Repo::new();
    r.file("svc/app.py", "svc");
    r.file("web/view.ts", "web");
    r.file("web/legacy.js", "web");
    let handler = r.function("svc/app.py", "handler");
    let child = r.class("svc/app.py", "Child");
    let view = r.function("web/view.ts", "view");
    r.function("web/legacy.js", "slugify");
    r.function("web/legacy.js", "truncateText");
    r.class("web/legacy.js", "BaseView");
    r.class("web/legacy.js", "Wallet");
    r.method("web/legacy.js", "Wallet", "top_up");
    r.call(&handler, "", "slugify", 3);
    r.call(&handler, "wallet", "top_up", 4);
    r.fact(&handler, fact::REFERENCE, "BaseView", "", 5, true);
    r.fact(&child, fact::INHERITS, "BaseView", "", 8, true);
    // TypeScript and JavaScript are one language here.
    r.call(&view, "", "truncateText", 2);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &handler).is_empty());
    assert_eq!(res.stats.total(EdgeType::References), 0);
    assert_eq!(res.stats.total(EdgeType::Inherits), 0);
    assert_eq!(res.stats.calls_external, 2);
    expect(
        &res,
        EdgeType::Calls,
        &view,
        &r.id("web.legacy.truncateText"),
        "inferred",
        0.50,
    );
}

#[test]
fn production_code_is_not_matched_with_a_test_by_name() {
    let mut r = Repo::new();
    r.file("svc/app.py", "svc");
    r.file("svc/store.py", "svc");
    r.test_file("svc/tests/fakes.py", "svc");
    r.test_file("svc/tests/test_app.py", "svc");
    let handler = r.function("svc/app.py", "handler");
    let test = r.function("svc/tests/test_app.py", "test_handler");
    r.class("svc/tests/fakes.py", "FakeStore");
    let fake = r.method("svc/tests/fakes.py", "FakeStore", "save_order");
    r.function("svc/tests/fakes.py", "seed_orders");
    r.class("svc/tests/fakes.py", "Missing");
    // Two definitions, one of them a test's: production code can only mean the other.
    let real = r.function("svc/store.py", "load_order");
    r.function("svc/tests/fakes.py", "load_order");
    r.call(&handler, "store", "save_order", 3);
    r.call(&handler, "", "seed_orders", 4);
    r.call(&handler, "", "load_order", 5);
    r.fact(&handler, fact::REFERENCE, "Missing", "", 6, true);
    // A test may call both.
    r.call(&test, "store", "save_order", 3);
    r.call(&test, "", "load_order", 4);
    let res = run(&r);
    assert!(edge(&res, EdgeType::Calls, &handler, &fake).is_none());
    expect(&res, EdgeType::Calls, &handler, &real, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::Calls, &handler).len(), 1);
    assert_eq!(res.stats.total(EdgeType::References), 0);
    expect(&res, EdgeType::Calls, &test, &fake, "inferred", 0.40);
    expect(&res, EdgeType::Calls, &test, "unresolved:load_order", "unresolved", 0.0);
}

#[test]
fn production_code_that_imports_a_test_helper_still_calls_it() {
    let mut r = Repo::new();
    r.file("svc/dev.py", "svc");
    r.test_file("svc/tests/fakes.py", "svc");
    let main = r.function("svc/dev.py", "main");
    let seed = r.function("svc/tests/fakes.py", "seed_orders");
    r.import("svc/dev.py", "tests.fakes", "seed_orders", "seed_orders");
    r.call(&main, "", "seed_orders", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &seed, "static", 0.90);
}

/// A caller in one file, and a class of another file with a method `name`.
fn one_method(ext: &str, name: &str) -> (Repo, String, String) {
    let mut r = Repo::new();
    let (app, store) = (format!("svc/app.{ext}"), format!("svc/store.{ext}"));
    r.file(&app, "svc");
    r.file(&store, "svc");
    let caller = r.function(&app, "handler");
    r.class(&store, "Ledger");
    let method = r.method(&store, "Ledger", name);
    (r, caller, method)
}

#[test]
fn a_standard_name_on_an_unknown_receiver_is_left_out_and_counted() {
    for (ext, name) in [
        ("rs", "unwrap"),
        ("rs", "ok_or"),
        ("rs", "into"),
        ("rs", "find"),
        ("rs", "create_dir_all"),
        ("py", "setenv"),
        ("py", "model_validate"),
        ("py", "resolve"),
        ("ts", "abort"),
        ("ts", "forEach"),
        ("js", "push"),
        ("go", "Error"),
        ("kt", "hashCode"),
        ("cpp", "push_back"),
        ("rb", "each"),
        // The common names, as before.
        ("py", "update"),
    ] {
        let (mut r, caller, _) = one_method(ext, name);
        r.call(&caller, "value", name, 3);
        r.call(&caller, "value", name, 4);
        // Nothing in the repository has this name: no doubt about it, so not counted.
        r.call(&caller, "value", "get", 5);
        let res = run(&r);
        assert!(res.edges.is_empty(), "{ext} {name}: {:?}", res.edges);
        assert_eq!(res.stats.calls_external, 3, "{ext} {name}");
        assert_eq!(
            res.stats.calls_dropped.iter().collect::<Vec<_>>(),
            [(&name.to_string(), &2)],
            "{ext} {name}"
        );
    }
}

#[test]
fn a_short_bare_name_of_javascript_is_matched_only_when_the_file_imports_it() {
    let mut r = Repo::new();
    for path in ["web/lib.ts", "web/app.ts", "svc/lib.py", "svc/app.py"] {
        r.file(path, "svc");
    }
    r.function("web/lib.ts", "t");
    let cn = r.function("web/lib.ts", "cn");
    let app = r.function("web/app.ts", "app");
    // An import the resolver cannot follow still says that the name is no local.
    r.import("web/app.ts", "@shop/lib", "cn", "cn");
    // `const t = useTranslations()`
    r.call(&app, "", "t", 3);
    r.call(&app, "", "cn", 4);
    let iso = r.function("svc/lib.py", "iso");
    let main = r.function("svc/app.py", "main");
    r.call(&main, "", "iso", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &app, &cn, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::Calls, &app).len(), 1);
    assert_eq!(res.stats.calls_dropped.get("t"), Some(&1));
    expect(&res, EdgeType::Calls, &main, &iso, "inferred", 0.50);
}

#[test]
fn a_standard_name_of_another_language_is_matched() {
    let (mut r, caller, method) = one_method("go", "unwrap");
    r.call(&caller, "value", "unwrap", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &caller, &method, "inferred", 0.40);
    assert!(res.stats.calls_dropped.is_empty());
    assert_eq!(dropped_name("go", "unwrap"), None);
    assert_eq!(dropped_name("rust", "unwrap"), Some(Dropped::Standard));
}

#[test]
fn what_the_source_names_is_called_whatever_its_name() {
    let mut r = Repo::new();
    r.file("svc/stack.ts", "svc");
    r.file("svc/app.ts", "svc");
    r.class("svc/stack.ts", "Stack");
    let push = r.method("svc/stack.ts", "Stack", "push");
    let fill = r.method("svc/stack.ts", "Stack", "fill");
    let main = r.function("svc/app.ts", "main");
    r.import("svc/app.ts", "./stack", "Stack", "Stack");
    r.call(&fill, "self", "push", 3);
    r.call(&main, "Stack()", "push", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &fill, &push, "static", 0.95);
    expect(&res, EdgeType::Calls, &main, &push, "static", 0.90);
    assert!(res.stats.calls_dropped.is_empty());
}

#[test]
fn a_receiver_that_names_the_type_keeps_a_standard_name() {
    // `Ledger::from_str(text)`: the type is written, with the whole way to it.
    let (mut r, caller, method) = one_method("rs", "from_str");
    r.call(&caller, "crate::store::Ledger", "from_str", 3);
    r.call(&caller, "serde_json", "from_str", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &caller, &method, "static", 0.90);
    assert_eq!(res.stats.calls_dropped.get("from_str"), Some(&1));
}

#[test]
fn a_receiver_that_names_the_module_keeps_a_standard_name() {
    // `user_dirs::current_dir()` is said to be the function of `user_dirs.rs`, and
    // `command.current_dir(path)` can be no function that stands alone.
    let mut r = Repo::new();
    r.file("src/user_dirs.rs", "core");
    r.file("src/app.rs", "core");
    let current_dir = r.function("src/user_dirs.rs", "current_dir");
    let main = r.function("src/app.rs", "main");
    let start = r.function("src/app.rs", "start");
    r.call(&main, "user_dirs::", "current_dir", 3);
    r.call(&start, "command", "current_dir", 9);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &current_dir, "inferred", 0.60);
    assert!(edges_from(&res, EdgeType::Calls, &start).is_empty());
    assert!(res.stats.calls_dropped.is_empty());

    // Only Rust writes a module like that. In Python `queue` is an object here,
    // or an import would say what it is.
    let mut r = Repo::new();
    r.file("svc/queue.py", "svc");
    r.file("svc/app.py", "svc");
    r.function("svc/queue.py", "resolve");
    let main = r.function("svc/app.py", "main");
    r.call(&main, "queue", "resolve", 3);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &main).is_empty());
}

#[test]
fn an_implicit_this_does_not_reach_a_standard_name_of_another_class() {
    // `hashCode()` inside a class is the one every object has.
    let mut r = Repo::new();
    r.file("svc/A.java", "svc");
    r.file("svc/B.java", "svc");
    r.class("svc/A.java", "A");
    let total = r.method("svc/A.java", "A", "total");
    r.def("svc/B.java", "B", kind::CLASS);
    r.method("svc/B.java", "B", "hashCode");
    r.call(&total, "", "hashCode", 3);
    let res = run(&r);
    assert!(res.edges.is_empty());
    assert_eq!(res.stats.calls_dropped.get("hashCode"), Some(&1));
}

#[test]
fn what_is_imported_from_outside_the_repository_is_not_matched() {
    let mut r = Repo::new();
    r.file("svc/app.py", "svc");
    r.file("svc/fakes.py", "svc");
    r.file("svc/vendored/echoer.py", "svc");
    let handler = r.function("svc/app.py", "handler");
    r.class("svc/fakes.py", "Fake");
    for name in ["which", "echo", "join_paths", "top_up", "shout"] {
        r.method("svc/fakes.py", "Fake", name);
    }
    r.function("svc/fakes.py", "which");
    r.function("svc/fakes.py", "utc");
    r.import("svc/app.py", "shutil", "which", "which");
    r.import("svc/app.py", "click", "", "click");
    r.import("svc/app.py", "os", "", "os");
    r.import("svc/app.py", "flask", "g", "g");
    r.import("svc/app.py", "datetime", "timezone", "timezone");
    // A directory of the repository has this name: it may be that one.
    r.import("svc/app.py", "vendored.missing", "", "vendored");
    r.call(&handler, "", "which", 3);
    r.call(&handler, "click", "echo", 4);
    r.call(&handler, "os.path", "join_paths", 5);
    r.fact(&handler, fact::REFERENCE, "timezone.utc", "", 6, true);
    let res = run(&r);
    assert!(edges_from(&res, EdgeType::Calls, &handler).is_empty());
    assert_eq!(res.stats.total(EdgeType::References), 0);
    assert_eq!(res.stats.calls_external, 3);
    // An object of a library can hold one of the repository, and so can the
    // result of a call.
    r.call(&handler, "g.wallet", "top_up", 7);
    r.call(&handler, "click.pass_obj()", "echo", 8);
    r.call(&handler, "vendored", "shout", 9);
    let res = run(&r);
    for name in ["top_up", "echo", "shout"] {
        let target = r.id(&format!("svc.fakes.Fake.{name}"));
        expect(&res, EdgeType::Calls, &handler, &target, "inferred", 0.40);
    }
}

#[test]
fn a_package_that_is_the_indexed_root_is_not_outside() {
    // Files of `mypkg/`, indexed as the root: no path says `mypkg`.
    let mut r = Repo::new();
    r.file("__init__.py", "mypkg");
    r.file("core.py", "mypkg");
    r.file("app.py", "mypkg");
    let main = r.function("app.py", "main");
    let total = r.function("core.py", "order_total");
    r.import("app.py", "mypkg", "order_total", "order_total");
    r.call(&main, "", "order_total", 2);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &total, "inferred", 0.50);
}

#[test]
fn a_built_in_of_javascript_is_no_symbol_of_the_repository() {
    let mut r = Repo::new();
    for path in ["web/view.ts", "web/page.js", "web/lib.ts", "web/node.ts"] {
        r.file(path, "web");
    }
    let view = r.function("web/view.ts", "view");
    let page = r.function("web/page.js", "page");
    let node = r.function("web/node.ts", "node");
    for name in ["readFlag", "slugify", "Map", "fetch", "joinPaths"] {
        r.function("web/lib.ts", name);
    }
    // A package that is called like a file of the repository can be that one.
    r.import("web/view.ts", "@shop/lib", "slugify", "slugify");
    r.import("web/node.ts", "node:path", "*", "path");
    r.call(&view, "", "slugify", 3);
    r.call(&view, "", "Map", 4);
    // The module neither defines nor imports this name, and still it can be the
    // one of the repository: `const { readFlag } = load("lib")`.
    r.call(&view, "", "readFlag", 5);
    r.call(&node, "path", "joinPaths", 2);
    r.call(&page, "", "fetch", 3);
    let res = run(&r);
    for name in ["slugify", "readFlag"] {
        let target = r.id(&format!("web.lib.{name}"));
        expect(&res, EdgeType::Calls, &view, &target, "inferred", 0.50);
    }
    assert_eq!(edges_from(&res, EdgeType::Calls, &view).len(), 2);
    assert!(edges_from(&res, EdgeType::Calls, &node).is_empty());
    assert!(edges_from(&res, EdgeType::Calls, &page).is_empty());
}

#[test]
fn a_global_of_a_javascript_module_is_no_symbol_of_another_module() {
    let mut r = Repo::new();
    for path in ["web/zip.ts", "web/view.ts", "web/old.js"] {
        r.file(path, "web");
    }
    for (path, names) in [("web/zip.ts", "DataView\nshowAll\nopenAll"), ("web/view.ts", "")] {
        let module = r.id_of_module(path);
        r.fact(&module, fact::BOUND, bound::GLOBALS, bound::NONE, 1, true);
        r.target(names);
    }
    r.function("web/view.ts", "DataView");
    r.function("web/view.ts", "readAll");
    let shown = r.function("web/old.js", "showAll");
    r.function("web/old.js", "openAll");
    r.function("web/view.ts", "openAll");
    r.def("web/old.js", "open.DataView", kind::FUNCTION);
    let zip = r.function("web/zip.ts", "zip");
    let old = r.function("web/old.js", "run");
    for (line, name) in ["DataView", "showAll", "openAll", "readAll"].iter().enumerate() {
        r.call(&zip, "", name, line as i64);
        r.call(&old, "", name, line as i64);
    }
    r.fact(&zip, fact::REFERENCE, "DataView", "", 9, true);
    let res = run(&r);
    // Two functions are called `openAll`, and only the one of the plain script is a global.
    let opened = r.id("web.old.openAll");
    // The module does not say that `readAll` is a global: it can be a variable.
    let read = r.id("web.view.readAll");
    for target in [&shown, &opened, &read] {
        expect(&res, EdgeType::Calls, &zip, target, "inferred", 0.50);
    }
    assert_eq!(edges_from(&res, EdgeType::Calls, &zip).len(), 3);
    assert_eq!(res.stats.total(EdgeType::References), 0);
}

/// `crypto.randomUUID()` is the one of the language, where the module does not have a
/// `crypto` of its own.
#[test]
fn a_member_of_a_built_in_object_is_no_symbol_of_the_repository() {
    let mut r = Repo::new();
    r.file("web/id.ts", "web");
    r.file("web/desk.ts", "web");
    let module = r.id_of_module("web/id.ts");
    r.fact(&module, fact::BOUND, bound::GLOBALS, bound::NONE, 1, true);
    r.target("crypto\ndocument\nqueue");
    r.class("web/desk.ts", "Desk");
    let take = r.method("web/desk.ts", "Desk", "takeOne");
    let id = r.function("web/id.ts", "id");
    for (line, object) in ["crypto", "document", "queue", "history"].iter().enumerate() {
        r.call(&id, object, "takeOne", line as i64);
    }
    // A parameter of another function of the file has the name.
    let print = r.function("web/id.ts", "print");
    r.fact(&print, fact::BOUND, "document", bound::VALUE, 7, true);
    r.call(&print, "document", "takeOne", 7);
    let res = run(&r);
    let lines = |caller: &str| -> Vec<i64> {
        let mut lines: Vec<i64> = edges_from(&res, EdgeType::Calls, caller)
            .iter()
            .inspect(|e| assert_eq!((e.to.as_str(), e.method.as_str()), (take.as_str(), "inferred")))
            .map(|e| e.start_line)
            .collect();
        lines.sort();
        lines
    };
    assert_eq!(lines(&id), [2]);
    assert_eq!(lines(&print), [7]);
}

#[test]
fn a_javascript_module_that_defines_the_name_of_a_built_in_means_its_own() {
    let mut r = Repo::new();
    r.file("web/geo.ts", "web");
    r.file("web/tiles.ts", "web");
    let draw = r.function("web/geo.ts", "draw");
    let own = r.function("web/geo.ts", "Map");
    r.class("web/tiles.ts", "Tiles");
    let zoom = r.method("web/tiles.ts", "Tiles", "zoomTo");
    r.import("web/geo.ts", "./tiles", "Tiles", "Tiles");
    r.call(&draw, "", "Map", 2);
    r.call(&draw, "Map", "zoomTo", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &draw, &own, "static", 0.95);
    expect(&res, EdgeType::Calls, &draw, &zoom, "inferred", 0.40);
}

#[test]
fn a_rust_path_is_followed_as_far_as_it_is_written() {
    let mut r = Repo::new();
    r.file("svc/app.rs", "svc");
    r.file("svc/host.rs", "svc");
    let main = r.function("svc/app.rs", "main");
    r.def("svc/host.rs", "Clock", kind::INTERFACE);
    r.class("svc/host.rs", "Host");
    let pause = r.method("svc/host.rs", "Host", "pause");
    let connect = r.method("svc/host.rs", "Host", "connect_to");
    let free = r.function("svc/host.rs", "relative_to");
    let tick = r.def("svc/host.rs", "Clock.tick", kind::METHOD);
    let calls: [(&str, &str, Option<&String>); 18] = [
        // The standard library, and a type that is not the one that has the method.
        ("std::thread", "pause", None),
        ("Notification", "pause", None),
        ("Notification", "relative_to", None),
        // A method call on a value never reaches a free function.
        ("div()", "relative_to", None),
        ("self.view", "relative_to", None),
        ("host", "relative_to", None),
        // A module has no methods, but a type with a small name can have them.
        ("host::", "pause", None),
        ("crate::host", "pause", None),
        // The type that has it, a module, a type parameter, a default method of a trait.
        ("crate::host::Host", "connect_to", Some(&connect)),
        ("host::", "relative_to", Some(&free)),
        ("T", "pause", Some(&pause)),
        ("SystemClock", "tick", Some(&tick)),
        ("self.host", "pause", Some(&pause)),
        // A variant of the type, a constant, a type of a type parameter: values
        // and types that the receiver does not name the way it names `Host`.
        ("Host::Local", "pause", Some(&pause)),
        ("Self::Local", "pause", Some(&pause)),
        ("DEFAULT_HOST", "pause", Some(&pause)),
        ("T::Remote", "pause", Some(&pause)),
        ("Notification::Local", "pause", None),
    ];
    for (receiver, name, wanted) in calls {
        r.input.calls.clear();
        r.call(&main, receiver, name, 3);
        let res = run(&r);
        let found: Vec<&str> = edges_from(&res, EdgeType::Calls, &main)
            .iter()
            .map(|e| e.to.as_str())
            .collect();
        assert_eq!(
            found,
            wanted.map(|w| w.as_str()).into_iter().collect::<Vec<_>>(),
            "{receiver} {name}"
        );
    }
}

#[test]
fn a_rust_alias_may_stand_for_the_type_that_has_the_method() {
    let mut r = Repo::new();
    r.file("svc/app.rs", "svc");
    r.file("svc/host.rs", "svc");
    let main = r.function("svc/app.rs", "main");
    r.class("svc/host.rs", "Host");
    let connect = r.method("svc/host.rs", "Host", "connect_to");
    r.def("svc/host.rs", "Server", kind::TYPE);
    r.call(&main, "Server", "connect_to", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &connect, "inferred", 0.40);

    // `use svc::host::Host as RemoteHost`: not every import of a type is known, but a
    // type is renamed to a name that keeps the old one.
    r.input.calls.clear();
    r.call(&main, "RemoteHost", "connect_to", 3);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &connect, "inferred", 0.40);
}

#[test]
fn a_rust_module_called_core_is_the_one_of_the_repository() {
    let mut r = Repo::new();
    r.file("src/main.rs", "src");
    r.file("src/core/shell.rs", "src");
    let main = r.function("src/main.rs", "main");
    let display = r.function("src/core/shell.rs", "display_args");
    let paint = r.function("src/core/shell.rs", "paint_line");
    r.call(&main, "core::shell", "display_args", 3);
    // No `alloc` here, and `std` is always the one of the compiler.
    r.call(&main, "alloc::shell", "paint_line", 4);
    r.call(&main, "std::shell", "paint_line", 5);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &display, "inferred", 0.60);
    assert!(edge(&res, EdgeType::Calls, &main, &paint).is_none());
}

#[test]
fn a_rust_function_with_a_self_parameter_is_called_on_a_value() {
    // `impl KeyListExt for [Key]` names no type, so the method is a function of
    // the file for the indexer. Its signature says what it is.
    let mut r = Repo::new();
    r.file("src/app.rs", "src");
    r.file("src/keys.rs", "src");
    let main = r.function("src/app.rs", "main");
    let pressed = r.function("src/keys.rs", "is_pressed");
    let total = r.function("src/keys.rs", "sum_up");
    for (id, signature) in [
        (
            &pressed,
            "fn is_pressed<F: Fn(u8)>(&'a mut self, event: KeyEvent) -> bool",
        ),
        (&total, "pub fn sum_up(itself: &[u8]) -> u8"),
    ] {
        let symbol = r.input.symbols.iter_mut().find(|s| s.id == *id).unwrap();
        symbol.signature = signature.to_string();
    }
    r.call(&main, "self.keymap.search", "is_pressed", 3);
    r.call(&main, "keymap()", "sum_up", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &pressed, "inferred", 0.40);
    assert!(edge(&res, EdgeType::Calls, &main, &total).is_none());
}
