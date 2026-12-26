//! What the source says at its call sites, and the counts by kind: the reads
//! an answer needs to say what the graph does not know.

mod common;

use argus_core::{kind, lang, ImportSite, ParsedFile};
use argus_store::GraphStore;
use common::{file, ids, indexed, open, COMMIT, NOW};

#[test]
fn call_sites_are_found_by_the_called_name_and_by_the_caller() {
    let (_dir, store, fx, _) = indexed();
    let named = store.calls_named(&ids(&["render", "create_order"]), 50).unwrap();
    let seen: Vec<(&str, &str, &str, i64)> = named
        .iter()
        .map(|c| (c.file_path.as_str(), c.name.as_str(), c.receiver.as_str(), c.line))
        .collect();
    assert_eq!(
        seen,
        [
            ("notifier/src/consumer.ts", "render", "tpl", 18),
            ("orders_api/tests/test_routes.py", "create_order", "", 6),
        ],
        "in source order"
    );
    assert_eq!(
        store.calls_named(&ids(&["render", "create_order"]), 1).unwrap().len(),
        1
    );
    assert!(store.calls_named(&[], 50).unwrap().is_empty());
    assert!(store.calls_named(&ids(&["no_such_name"]), 50).unwrap().is_empty());

    let caller = fx.id("orders_api.routes.create_order");
    let made: Vec<(String, i64)> = store
        .calls_made_by(&[caller.clone(), caller], 50)
        .unwrap()
        .into_iter()
        .map(|c| (c.name, c.line))
        .collect();
    assert_eq!(
        made,
        [("save_order".to_string(), 8), ("publish_created".to_string(), 9)]
    );
}

#[test]
fn symbols_are_counted_by_kind_without_placeholders() {
    let (_dir, store, fx, _) = indexed();
    let counts = store.symbol_counts().unwrap();
    let total: i64 = counts.iter().map(|c| c.2).sum();
    assert_eq!(total as usize, fx.symbol_count());
    assert!(counts.iter().all(|c| c.0 != kind::UNRESOLVED), "{counts:?}");
    assert!(counts.contains(&(kind::FUNCTION.to_string(), true, 1)), "{counts:?}");
    assert!(counts.contains(&(kind::INTERFACE.to_string(), false, 1)), "{counts:?}");
}

#[test]
fn many_names_are_found_with_one_read() {
    let (_dir, store, _, _) = indexed();
    let found: Vec<(String, String)> = store
        .symbols_named(&ids(&["render", "send", "no_such_name", "render"]), 50)
        .unwrap()
        .into_iter()
        .map(|n| (n.file_path, n.name))
        .collect();
    let found: Vec<(&str, &str)> = found.iter().map(|(f, n)| (f.as_str(), n.as_str())).collect();
    assert_eq!(
        found,
        [
            ("notifier/src/mailer.ts", "send"),
            ("notifier/src/templates.ts", "render"),
            ("web_gateway/src/views.ts", "render")
        ],
        "placeholders of unresolved names are not symbols"
    );
    assert_eq!(store.symbols_named(&ids(&["render"]), 1).unwrap().len(), 1);

    // A long list is looked up in another way, and it finds the same.
    let few = ids(&["render", "send"]);
    let many: Vec<String> = (0..300).map(|i| format!("no_such_{i}")).chain(few.clone()).collect();
    for most in [50, 2] {
        let found = store.symbols_named(&many, most).unwrap();
        assert_eq!(found, store.symbols_named(&few, most).unwrap(), "at most {most}");
    }
    assert!(store.symbols_named(&[], 50).unwrap().is_empty());
}

#[test]
fn the_imports_of_a_file_are_read_by_its_path() {
    let (_dir, store, _, _) = indexed();
    let found: Vec<(String, String)> = store
        .imports_of(&ids(&["web_gateway/src/routes.ts", "no/such.ts"]))
        .unwrap()
        .into_iter()
        .map(|i| (i.module, i.alias))
        .collect();
    assert_eq!(
        found,
        [
            ("./ordersClient".to_string(), "fetchOrder".to_string()),
            ("express".to_string(), "express".to_string())
        ]
    );
    assert!(store.imports_of(&[]).unwrap().is_empty());
}

#[test]
fn imports_that_give_another_name_are_found() {
    let (_dir, store) = open();
    let site = |id: &str, name: &str, alias: &str| ImportSite {
        id: id.into(),
        file_path: "shop/lib.rs".into(),
        module: "crate::store".into(),
        name: name.into(),
        alias: alias.into(),
    };
    let imports = vec![
        site("1", "open", "open"),
        site("2", "open", "pub open"),
        site("3", "open", "tests::open"),
        site("4", "open", "open_store"),
        site("5", "Button", "OldButton"),
        site("6", "open", "pub(crate) open_all"),
        site("7", "", "np"),
        site("8", "*", "pub"),
        site("9", "open", ""),
    ];
    let parsed = ParsedFile {
        file: Some(file("shop/lib.rs", "shop", lang::RUST)),
        imports,
        ..ParsedFile::default()
    };
    store.insert_parsed(&parsed, COMMIT, NOW).unwrap();
    let found = store.renamed_imports().unwrap();
    let found: Vec<(&str, &str)> = found.iter().map(|i| (i.name.as_str(), i.alias.as_str())).collect();
    assert_eq!(
        found,
        [
            ("Button", "OldButton"),
            ("open", "open_store"),
            ("open", "pub(crate) open_all")
        ]
    );
}
