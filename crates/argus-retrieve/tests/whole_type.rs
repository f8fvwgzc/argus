//! A type that is written in several files is one type: `impl` blocks of Rust, a `partial
//! class` of C#.
use argus_core::NodeRec;
use argus_retrieve::ask::{ask, Answer, AskOptions, Found};
use argus_retrieve::names::display_name;
use argus_retrieve::ontology::Certainty;
use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::time::Duration;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

fn asked(dir: &tempfile::TempDir, store: &Store, question: &str) -> Found {
    let opts = AskOptions {
        root: Some(dir.path().join("repo")),
        time: Duration::from_secs(60),
        ..AskOptions::default()
    };
    match ask(store, question, &opts).unwrap() {
        Answer::Given(found) => *found,
        Answer::Refused(no) => panic!("{question}: {}", no.reason),
    }
}

fn certain(a: &Found) -> Vec<String> {
    let groups = a.groups.iter().filter(|g| g.certainty == Certainty::Certain);
    let rows = groups.flat_map(|g| &g.rows);
    rows.map(|r| format!("{} {}:{}", r.text, r.path, r.line)).collect()
}

fn affected(store: &Store, name: &str) -> Vec<String> {
    let targets: Vec<String> = resolve_targets(store, name)
        .unwrap()
        .into_iter()
        .map(|n| n.id)
        .collect();
    let found = impact(store, &targets, &WalkOptions::default()).unwrap();
    found.affected.iter().map(|r| display_name(&r.node)).collect()
}

const SHOP: [(&str, &str); 7] = [
    ("shop/Cargo.toml", "[package]\nname = \"shop\"\n"),
    (
        "shop/src/lib.rs",
        "mod export;\nmod show;\npub mod desk;\npub struct Store { rows: Vec<u32> }\nimpl Store {\n    pub fn open() -> Store { Store { rows: vec![] } }\n}\n",
    ),
    (
        "shop/src/export.rs",
        "use crate::Store;\nimpl Store {\n    pub fn export(&self) -> usize { self.rows.len() }\n}\n",
    ),
    (
        "shop/src/show.rs",
        "use crate::Store;\nuse std::fmt;\nimpl fmt::Display for Store {\n    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, \"store\") }\n}\n",
    ),
    (
        "shop/src/desk.rs",
        "use crate::Store;\npub fn write_out(store: &Store) -> usize {\n    store.export()\n}\n",
    ),
    ("tools/Cargo.toml", "[package]\nname = \"tools\"\n"),
    ("tools/src/lib.rs", "pub fn help() {}\n"),
];

#[test]
fn the_blocks_of_a_type_of_rust_belong_to_it() {
    let (dir, store) = indexed(&SHOP);
    let a = asked(&dir, &store, "who uses Store");
    assert!(
        certain(&a)
            .iter()
            .any(|row| row == "write_out calls Store.export shop/src/desk.rs:3"),
        "{:?}",
        certain(&a)
    );
    let places = "`Store` is also written in 2 other files: shop/src/export.rs:2 and shop/src/show.rs:3.";
    let is_about_all = format!("{places} This is about all of it.");
    assert!(a.notes.contains(&is_about_all), "{:?}", a.notes);
    let a = asked(&dir, &store, "where is Store");
    assert_eq!(certain(&a).len(), 1, "{:?}", certain(&a));
    assert!(a.notes.iter().any(|n| n == places), "{:?}", a.notes);
    assert!(affected(&store, "Store").contains(&"write_out".to_string()));
    // Who asks for one block means that block.
    let targets: Vec<NodeRec> = store.symbols_of_file("shop/src/show.rs").unwrap();
    let block = targets.iter().find(|n| n.name == "Store").unwrap();
    assert_eq!(also_written_in(&store, block).unwrap(), None);
    assert_eq!(
        also_written_in(&store, &store.symbols_of_file("shop/src/desk.rs").unwrap()[0]).unwrap(),
        None
    );
}

#[test]
fn a_pack_starts_at_the_type_or_at_the_place_that_the_request_fits() {
    let mods = "mod count;\nmod export;\nmod refund;\nmod show;\nmod sort;\n";
    let whole = format!("{mods}pub struct Store {{\n    rows: Vec<u32>,\n}}\n");
    let block = |name: &str| {
        let text =
            format!("use crate::Store;\nimpl Store {{\n    pub fn {name}(&self) -> usize {{ self.rows.len() }}\n}}\n");
        (format!("shop/src/{name}.rs"), text)
    };
    let blocks: Vec<(String, String)> = ["count", "export", "refund", "show", "sort"].map(block).into();
    let mut files = vec![SHOP[0], ("shop/src/lib.rs", whole.as_str())];
    files.extend(blocks.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    let (_dir, store) = indexed(&files);
    // Where it starts, and what is said first.
    let pack = |store: &Store, task: &str| -> (Vec<String>, String) {
        let pack = evidence_pack(store, task, &PackOptions::default()).unwrap();
        let seeds = pack.seeds.iter().map(|h| format!("{}:{}", h.file_path, h.start_line));
        let first = pack.text.lines().find(|line| line.starts_with("- "));
        (seeds.collect(), first.unwrap_or_default().to_string())
    };
    let (seeds, first) = pack(&store, "`Store` is too slow");
    assert_eq!(seeds, ["shop/src/lib.rs:6"]);
    assert_eq!(
        first,
        "- `Store` is also written in 5 other files: shop/src/count.rs:2, shop/src/export.rs:2, shop/src/refund.rs:2 \
         and 2 more."
    );
    let (seeds, first) = pack(&store, "`Store` loses a refund");
    assert_eq!(seeds[0], "shop/src/refund.rs:2");
    assert_eq!(
        first,
        "- `Store` is defined in shop/src/lib.rs:6, and 4 more files have code of it."
    );
    // One more thing of the name: there are two, whatever the number of places.
    files.push(("tools/store.py", "class Store:\n    size: int\n"));
    let (_dir, store) = indexed(&files);
    let found = find_seeds(&store, "`Store` is too slow", &SeedOptions::default()).unwrap();
    let things = found
        .iter()
        .map(|s| (s.hit.file_path.as_str(), s.alike.as_ref().map(|a| a.things)));
    let things: Vec<_> = things.collect();
    assert_eq!(things, [("shop/src/lib.rs", Some(2)), ("tools/store.py", Some(2))]);
}

#[test]
fn a_block_goes_to_the_type_of_its_own_crate() {
    let mut files = SHOP.to_vec();
    files.pop();
    files.push(("tools/src/lib.rs", "pub struct Store;\npub fn help(store: &Store) {}\n"));
    let (_dir, store) = indexed(&files);
    // Two types, and the two blocks are not among the choices.
    let named = |name: &str| -> Vec<String> {
        let found = resolve_targets(&store, name).unwrap();
        found
            .iter()
            .map(|n| format!("{}:{}", n.file_path, n.start_line))
            .collect()
    };
    assert_eq!(named("Store"), ["shop/src/lib.rs:4", "tools/src/lib.rs:1"]);
    let places = |path: &str| {
        let of_file = store.symbols_of_file(path).unwrap();
        also_written_in(&store, of_file.iter().find(|n| n.name == "Store").unwrap()).unwrap()
    };
    assert!(places("shop/src/lib.rs").is_some());
    assert_eq!(places("tools/src/lib.rs"), None);

    // With two types of the name in one crate nobody says whose a block is.
    files.push(("shop/src/old.rs", "pub struct Store;\n"));
    let (_dir, store) = indexed(&files);
    assert_eq!(resolve_targets(&store, "Store").unwrap().len(), 5);
}

#[test]
fn a_partial_class_is_one_class() {
    let (dir, store) = indexed(&[
        (
            "A/Cart.cs",
            "namespace Shop.A;\npublic partial class Cart {\n  public int Total() { return 1; }\n}\n",
        ),
        (
            "A/Cart.More.cs",
            "namespace Shop.A;\npublic partial class Cart {\n  public int More() { return Total(); }\n}\n",
        ),
        (
            "App/Uses.cs",
            "using Shop.A;\nnamespace Shop.App;\npublic class Uses {\n  private Cart held;\n  public int One(Cart c) { return c.Total(); }\n  \
             public int Two(Cart c) { return c.More(); }\n  public Cart Make() { return new Cart(); }\n}\n",
        ),
        // Another class of the name, in a namespace of its own.
        ("B/Cart.cs", "namespace Shop.B;\npublic partial class Cart { public int Total() { return 2; } }\n"),
    ]);
    let found = resolve_targets(&store, "Cart").unwrap();
    let classes = found.iter().filter(|n| n.kind == "class");
    let places: Vec<&str> = classes.map(|n| n.file_path.as_str()).collect();
    assert_eq!(places, ["A/Cart.cs", "B/Cart.cs"]);
    // Whichever part is asked for, the answer is about the class.
    for path in ["A/Cart.cs", "A/Cart.More.cs"] {
        let of_file = store.symbols_of_file(path).unwrap();
        let part = of_file.iter().find(|n| n.kind == "class").unwrap();
        let found = impact(&store, std::slice::from_ref(&part.id), &WalkOptions::default()).unwrap();
        let mut affected: Vec<String> = found.affected.iter().map(|r| r.node.name.clone()).collect();
        affected.sort();
        assert_eq!(affected, ["Make", "One", "Two", "Uses"], "{path}");
        let used = users(&store, std::slice::from_ref(part)).unwrap()[0].in_short();
        assert_eq!(used, "used by 1 file", "{path}");
    }
    let a = asked(&dir, &store, "where is Cart");
    let places = "`Shop.A.Cart` is also written in 1 other file: A/Cart.More.cs:2.";
    assert!(a.notes.iter().any(|n| n == places), "{:?}", a.notes);
    let a = asked(&dir, &store, "who uses Shop.A.Cart");
    assert!(
        certain(&a)
            .iter()
            .any(|row| row == "Shop.App.Uses.Two calls Shop.A.Cart.More App/Uses.cs:6"),
        "{:?}",
        certain(&a)
    );
}
