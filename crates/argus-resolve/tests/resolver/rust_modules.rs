//! Rust: names that `use` and `pub use` lead from module to module, on hand-made import
//! sites. What a source can say is tested together with the indexer
//! (`argus-index/tests/typed_calls/rust_paths.rs`). Here is how long a way is followed,
//! and `run` holds that the order of the input changes nothing.

use super::support::{edges_from, expect, run, Repo};
use argus_core::{fact, unresolved_id, EdgeType};

/// A crate with these modules, each a file of its own, and the function `app.run`.
fn shop(modules: &[&str]) -> (Repo, String) {
    let mut r = Repo::new();
    r.file("src/lib.rs", "shop");
    for name in modules.iter().chain(&["app"]) {
        r.file(&format!("src/{name}.rs"), "shop");
        let line = r.def("src/lib.rs", name, "module");
        r.symbol(&line).end_line = r.symbol(&line).start_line;
    }
    let run = r.function("src/app.rs", "run");
    (r, run)
}

/// `pub use to::name;` in `src/from.rs`.
fn hands_on(r: &mut Repo, from: &str, to: &str, name: &str) {
    r.import(
        &format!("src/{from}.rs"),
        &format!("crate::{to}"),
        name,
        &format!("pub {name}"),
    );
}

#[test]
fn uses_that_lead_to_each_other_come_to_an_end() {
    for name in ["open_all", "*"] {
        let (mut r, run_it) = shop(&["first", "second", "store"]);
        let open_all = r.function("src/store.rs", "open_all");
        r.symbol(&open_all).signature = "pub fn open_all()".to_string();
        hands_on(&mut r, "first", "second", name);
        hands_on(&mut r, "second", "first", name);
        r.import("src/app.rs", "crate::first", "open_all", "open_all");
        r.call(&run_it, "", "open_all", 3);
        // Nobody has it on that way, so it is matched by the name alone.
        expect(&run(&r), EdgeType::Calls, &run_it, &open_all, "inferred", 0.50);
        // One of the two has it from somewhere else as well.
        hands_on(&mut r, "second", "store", "*");
        expect(&run(&r), EdgeType::Calls, &run_it, &open_all, "static", 0.90);
    }
}

#[test]
fn a_very_long_way_is_not_followed_to_its_end() {
    for (steps, is_certain) in [(20, true), (40, false)] {
        let names: Vec<String> = (0..=steps).map(|n| format!("step{n}")).collect();
        let (mut r, run_it) = shop(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let open_all = r.function(&format!("src/step{steps}.rs"), "open_all");
        r.symbol(&open_all).signature = "pub fn open_all()".to_string();
        for n in 0..steps {
            hands_on(&mut r, &names[n], &names[n + 1], "open_all");
        }
        r.import("src/app.rs", "crate::step0", "open_all", "open_all");
        r.call(&run_it, "", "open_all", 3);
        let (method, confidence) = if is_certain {
            ("static", 0.90)
        } else {
            ("inferred", 0.50)
        };
        expect(&run(&r), EdgeType::Calls, &run_it, &open_all, method, confidence);
    }
}

#[test]
fn a_block_is_of_the_type_that_is_named_there_and_of_no_other() {
    let (mut r, run_it) = shop(&["store", "old", "more", "past"]);
    let mut shown = Vec::new();
    for (module, more) in [("store", "more"), ("old", "past")] {
        let file = format!("src/{more}.rs");
        r.class(&format!("src/{module}.rs"), "Order");
        r.import(&file, &format!("crate::{module}"), "Order", "Order");
        let block = r.class(&file, "Order");
        r.symbol(&block).signature = "impl Order".to_string();
        shown.push(r.method(&file, "Order", "show_it"));
    }
    r.import("src/app.rs", "crate::old", "Order", "Order");
    r.fact(&run_it, fact::TYPED, "order", "Order", 3, true);
    r.call(&run_it, "order", "show_it", 3);
    expect(&run(&r), EdgeType::Calls, &run_it, &shown[1], "static", 0.90);
    // Where the `use` of that block leads nowhere, it can be of each of the two.
    r.input.imports.retain(|i| i.file_path != "src/past.rs");
    let res = run(&r);
    let unknown = unresolved_id("show_it");
    expect(&res, EdgeType::Calls, &run_it, &unknown, "unresolved", 0.0);
}

#[test]
fn modules_that_bring_in_everything_of_each_other_are_read_with_little_work() {
    // Each of 40 takes everything of each other one: far more ways than can be walked.
    let names: Vec<String> = (0..40).map(|n| format!("part{n}")).collect();
    let (mut r, run_it) = shop(&names.iter().map(String::as_str).collect::<Vec<_>>());
    for from in &names {
        for to in names.iter().filter(|to| *to != from) {
            hands_on(&mut r, from, to, "*");
        }
    }
    for (part, name) in [(7, "open_all"), (8, "load_all"), (9, "load_all")] {
        let found = r.function(&format!("src/part{part}.rs"), name);
        r.symbol(&found).signature = format!("pub fn {name}()");
    }
    r.import("src/app.rs", "crate::part0", "*", "*");
    r.call(&run_it, "", "open_all", 3);
    r.call(&run_it, "", "nobody_has_it", 4);
    r.call(&run_it, "", "load_all", 5);
    let started = std::time::Instant::now();
    let res = run(&r);
    // Without an end to it, it would take days.
    assert!(started.elapsed().as_secs() < 100, "{:?}", started.elapsed());
    let found = edges_from(&res, EdgeType::Calls, &run_it);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().any(|e| e.to == unresolved_id("load_all")), "{found:?}");
}
