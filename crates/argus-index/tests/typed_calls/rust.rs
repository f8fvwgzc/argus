//! Rust: parameters, fields, results, traits, and the paths of types.

use super::calls;

const STORE: (&str, &str) = (
    "core/src/store.rs",
    r#"use std::sync::Mutex;
pub struct Files;
impl Files {
    pub fn load_all(&self) {}
}
pub struct Store {
    pub files: Files,
    pub locked: Mutex<Files>,
    pub maybe: Option<Files>,
}
impl Store {
    pub fn open(path: &str) -> Result<Self, String> { todo!() }
    pub fn load_all(&self) {}
    pub fn rows(&self) -> Files { todo!() }
    pub fn find(&self) -> Result<Option<Files>, String> { todo!() }
    pub async fn later(&self) -> Result<Files, String> { todo!() }
}
pub fn open_store(path: &str) -> Store { todo!() }
"#,
);

const CACHE: (&str, &str) = (
    "core/src/cache.rs",
    "pub struct Cache;\nimpl Cache {\n    pub fn load_all(&self) {}\n    pub fn rows(&self) {}\n}\n",
);

/// A `Store` too, of another crate.
const OLD: (&str, &str) = (
    "old/src/store.rs",
    "pub struct Store;\nimpl Store {\n    pub fn load_all(&self) {}\n    pub fn old_rows(&self) {}\n}\n",
);

const SOURCE: (&str, &str) = (
    "core/src/source.rs",
    "pub trait Source {\n    fn read_all(&self) -> u8;\n    fn name_it(&self) -> u8 { 1 }\n}\n",
);

fn disk(path: &str, class: &str) -> (String, String) {
    (
        path.to_string(),
        format!("use crate::source::Source;\npub struct {class};\nimpl Source for {class} {{\n    fn read_all(&self) -> u8 {{ 1 }}\n}}\n"),
    )
}

fn rust(body: &str) -> Vec<String> {
    with(&[], body)
}

/// What `body` calls in a method `run` of a type that has a `Store`.
fn with(more: &[(String, String)], body: &str) -> Vec<String> {
    let text = format!(
        r#"use crate::source::Source;
use crate::store::{{open_store, Store}};
use reqwest::Client;

pub struct Shop {{
    store: Store,
    client: Client,
}}
impl Shop {{
    async fn run(&self, store: &Store, client: &Client, source: &dyn Source) -> Result<(), String> {{
        {body}
        Ok(())
    }}
}}
"#
    );
    let mut files = vec![STORE, CACHE, OLD, SOURCE, ("core/src/shop.rs", text.as_str())];
    files.extend(more.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    calls(&files, "Shop.run")
}

#[test]
fn the_type_says_which_one_is_called() {
    assert_eq!(rust("store.load_all();"), ["static Store.load_all"]);
    assert_eq!(rust("self.store.load_all();"), ["static Store.load_all"]);
    assert_eq!(rust("store.files.load_all();"), ["static Files.load_all"]);
    assert_eq!(rust("self.store.files.load_all();"), ["static Files.load_all"]);
    assert_eq!(
        rust("store.rows().load_all();"),
        ["static Files.load_all", "static Store.rows"]
    );
    assert_eq!(
        rust("let opened = Store::open(\"x\")?; opened.load_all();"),
        ["static Store.load_all", "static Store.open"]
    );
    assert_eq!(
        rust("let opened = open_store(\"x\"); opened.load_all();"),
        ["static Store.load_all", "static store.open_store"]
    );
}

#[test]
fn what_is_around_a_value_is_taken_off_one_by_one() {
    let files = ["static Files.load_all"];
    assert_eq!(rust("store.locked.lock().unwrap().load_all();"), files);
    assert_eq!(rust("store.maybe.as_ref().unwrap().load_all();"), files);
    assert_eq!(rust("if let Some(f) = &store.maybe { f.load_all(); }"), files);
    let found = ["static Files.load_all", "static Store.find"];
    assert_eq!(rust("store.find()?.unwrap().load_all();"), found);
    // One of the two is still around it.
    assert_eq!(rust("store.find()?.load_all();"), ["static Store.find"]);
    let later = ["static Files.load_all", "static Store.later"];
    assert_eq!(rust("store.later().await?.load_all();"), later);
    assert_eq!(rust("store.later().await.unwrap().load_all();"), later);
    // A lock, and an `Option`, have no `load_all`.
    assert_eq!(rust("store.locked.load_all();"), [""; 0]);
    assert_eq!(rust("store.maybe.load_all();"), [""; 0]);
}

#[test]
fn a_variable_can_hold_a_field_of_a_type_of_another_file() {
    let files = ["static Files.load_all"];
    assert_eq!(rust("let files = &store.files; files.load_all();"), files);
    assert_eq!(
        rust("let locked = &store.locked; locked.lock().unwrap().load_all();"),
        files
    );
    assert_eq!(rust("let Store { files, .. } = store; files.load_all();"), files);
    assert_eq!(
        rust("let files = &store.nothing; files.load_all();"),
        ["unresolved unresolved:load_all"]
    );
    let whole = "pub fn run(store: &core::store::Store) {\n    let files = &store.files;\n    files.load_all();\n}\n";
    let cargo = (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\n[dependencies]\ncore = { path = \"../core\" }\n",
    );
    let core = ("core/Cargo.toml", "[package]\nname = \"core\"\n");
    let lib = ("core/src/lib.rs", "pub mod store;\npub mod cache;\n");
    let found = calls(
        &[cargo, core, lib, STORE, CACHE, OLD, ("app/src/main.rs", whole)],
        "main.run",
    );
    assert_eq!(found, files);
}

#[test]
fn a_path_says_which_crate_and_which_module() {
    let app = |uses: &str| {
        let text = format!("use {uses};\npub fn run(store: &Store) {{\n    store.load_all();\n}}\n");
        calls(&[STORE, OLD, ("app/src/main.rs", text.as_str())], "main.run")
    };
    assert_eq!(app("old::store::Store"), ["static Store.load_all"]);
    // The crate is written, and not where in it: the one it has is a guess.
    assert_eq!(app("old::Store"), ["inferred Store.load_all"]);
    assert_eq!(app("reqwest::Store"), [""; 0]);
}

#[test]
fn a_trait_leads_to_the_one_type_that_has_it() {
    let one = disk("core/src/disk.rs", "Disk");
    let two = disk("core/src/net.rs", "Net");
    assert_eq!(
        with(std::slice::from_ref(&one), "source.read_all();"),
        ["inferred Disk.read_all"]
    );
    assert_eq!(
        with(&[one.clone(), two.clone()], "source.read_all();"),
        ["unresolved unresolved:read_all"]
    );
    // What the trait has itself is what runs.
    assert_eq!(with(&[one, two], "source.name_it();"), ["static Source.name_it"]);
}

#[test]
fn what_has_another_type_is_not_called() {
    // `old_rows` is of one type alone, and this is not it.
    assert_eq!(rust("store.old_rows();"), [""; 0]);
    assert_eq!(rust("client.old_rows();"), [""; 0]);
    assert_eq!(rust("self.client.old_rows();"), [""; 0]);
    // A shadowed name.
    assert_eq!(
        rust("let store = any(); store.old_rows();"),
        ["inferred Store.old_rows"]
    );
    assert_eq!(
        rust("let store = any(); store.load_all();"),
        ["unresolved unresolved:load_all"]
    );
    assert_eq!(rust("{ let store = client; store.old_rows(); }"), [""; 0]);
}
