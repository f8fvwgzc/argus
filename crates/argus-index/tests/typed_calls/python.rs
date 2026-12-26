//! Python: annotations, what is made and returned, and the imports of a file.

use super::calls;

const STORE: (&str, &str) = (
    "shop/store.py",
    r#"class Files:
    def load_all(self): ...


class Base:
    def keep_all(self): ...


class Store(Base):
    files: Files

    def load_all(self): ...
    def rows(self) -> Files: ...
    async def later(self) -> Files: ...


def open_store(path) -> Store: ...
"#,
);

/// Another class with every method that is called here.
const CACHE: (&str, &str) = (
    "shop/cache.py",
    "class Cache:\n    def load_all(self): ...\n    def keep_all(self): ...\n",
);

/// A `Store` too, that nobody imports.
const OLD: (&str, &str) = ("shop/old.py", "class Store:\n    def load_all(self): ...\n");

const SOURCE: (&str, &str) = (
    "shop/source.py",
    "from typing import Protocol\n\n\nclass Source(Protocol):\n    def read_all(self) -> int: ...\n",
);

fn disk(path: &str, class: &str) -> (String, String) {
    (
        path.to_string(),
        format!(
            "from shop.source import Source\n\n\nclass {class}(Source):\n    def read_all(self) -> int:\n        return 1\n"
        ),
    )
}

/// What `body` calls in a method `run` of a class that has a `Store`.
fn python(body: &str) -> Vec<String> {
    with(&[], body)
}

fn with(more: &[(String, String)], body: &str) -> Vec<String> {
    let text = format!(
        r#"import redis
from redis import Client
from shop.store import Store, open_store
from shop.source import Source


class Shop:
    def __init__(self, store: Store, client: Client):
        self.store = store
        self.client = client

    async def run(self, store: Store, client: Client, source: Source, any):
{body}
"#,
        body = body.lines().map(|l| format!("        {l}\n")).collect::<String>()
    );
    let mut files = vec![STORE, CACHE, OLD, SOURCE, ("shop/app.py", text.as_str())];
    files.extend(more.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    calls(&files, "Shop.run")
}

#[test]
fn the_type_says_which_class_is_called() {
    assert_eq!(python("store.load_all()"), ["static Store.load_all"]);
    assert_eq!(python("self.store.load_all()"), ["static Store.load_all"]);
    assert_eq!(python("store.keep_all()"), ["static Base.keep_all"]);
    // A field, and a method, of another file.
    assert_eq!(python("store.files.load_all()"), ["static Files.load_all"]);
    assert_eq!(python("self.store.files.load_all()"), ["static Files.load_all"]);
    assert_eq!(
        python("store.rows().load_all()"),
        ["static Files.load_all", "static Store.rows"]
    );
    assert_eq!(
        python("(await store.later()).load_all()"),
        ["static Files.load_all", "static Store.later"]
    );
    assert_eq!(
        python("rows = await store.later()\nrows.load_all()"),
        ["static Files.load_all", "static Store.later"]
    );
    // What a function gives, and an object that is made.
    assert_eq!(
        python("opened = open_store(1)\nopened.load_all()"),
        ["static Store.load_all", "static store.open_store"]
    );
    assert_eq!(
        python("made = Store()\nmade.load_all()"),
        ["static Store.load_all", "static store.Store"]
    );
}

#[test]
fn a_variable_can_hold_a_field_of_a_class_of_another_file() {
    let files = ["static Files.load_all"];
    assert_eq!(python("files = store.files\nfiles.load_all()"), files);
    assert_eq!(python("files = self.store.files\nfiles.load_all()"), files);
    assert_eq!(
        python("files = store.nothing\nfiles.load_all()"),
        ["unresolved unresolved:load_all"]
    );
}

#[test]
fn a_protocol_leads_to_the_one_class_that_has_it() {
    let named = "static Source.read_all";
    assert_eq!(python("source.read_all()"), [named]);
    let one = disk("shop/disk.py", "Disk");
    let two = disk("shop/net.py", "Net");
    assert_eq!(
        with(std::slice::from_ref(&one), "source.read_all()"),
        ["inferred Disk.read_all", named]
    );
    assert_eq!(with(&[one.clone(), two], "source.read_all()"), [named]);
    // One that the tests have is not what runs.
    let fake = disk("tests/test_app.py", "Fake");
    assert_eq!(
        with(&[one.clone(), fake], "source.read_all()"),
        ["inferred Disk.read_all", named]
    );
    // A class need not say that it fits.
    let silent = (
        "shop/net.py".to_string(),
        "class Net:\n    def read_all(self):\n        return 1\n".to_string(),
    );
    assert_eq!(with(&[one, silent], "source.read_all()"), [named]);
}

#[test]
fn a_class_that_can_be_made_runs_what_it_has_from_its_base() {
    let writers = (
        "shop/writers.py",
        "from abc import ABC\n\n\nclass Writer(ABC):\n    def export(self): ...\n\n\nclass Plain(Writer):\n    pass\n\n\nclass Fancy(Writer):\n    def export(self): ...\n",
    );
    let app = |ty: &str| {
        format!("from shop.writers import Writer, Plain\n\n\nclass Shop:\n    def run(self, writer: {ty}):\n        writer.export()\n")
    };
    let named = "static Writer.export";
    let (of_base, of_plain) = (app("Writer"), app("Plain"));
    // A `Writer` can be a `Plain` too, which runs the method of the base.
    assert_eq!(calls(&[writers, ("shop/app.py", &of_base)], "Shop.run"), [named]);
    let without_plain = (writers.0, writers.1.replace("class Plain(Writer):", "class Plain:"));
    assert_eq!(
        calls(
            &[(without_plain.0, &without_plain.1), ("shop/app.py", &of_base)],
            "Shop.run"
        ),
        ["inferred Fancy.export", named]
    );
    // A `Plain` runs the method of the base, not the one of the other class.
    assert_eq!(calls(&[writers, ("shop/app.py", &of_plain)], "Shop.run"), [named]);
}

#[test]
fn what_has_another_type_is_not_called() {
    // `keep_all` would be a guess between two, and `rows` one class alone has.
    assert_eq!(python("client.keep_all()"), [""; 0]);
    assert_eq!(python("client.rows()"), [""; 0]);
    assert_eq!(python("self.client.rows()"), [""; 0]);
    assert_eq!(python("redis.Client().rows()"), [""; 0]);
    // A shadowed name, and a variable that is set to two things.
    assert_eq!(python("[store.rows() for store in any]"), ["inferred Store.rows"]);
    assert_eq!(
        python("[store.load_all() for store in any]"),
        ["unresolved unresolved:load_all"]
    );
    assert_eq!(
        python("made = Store()\nif any:\n    made = client\nmade.load_all()"),
        ["static store.Store", "unresolved unresolved:load_all"]
    );
    // What is not written is still a guess by the name.
    assert_eq!(python("any.rows()"), ["inferred Store.rows"]);
}

#[test]
fn a_type_is_the_one_that_is_imported_where_it_is_written() {
    let app = r#"from shop.store import Store


def make() -> Store: ...


def of_the_module(store: Store):
    store.load_all()


def of_the_function():
    from shop.old import Store
    store = Store()
    store.load_all()


def of_a_library():
    from redis import Store
    store = Store()
    store.load_all()


def handed_back():
    from shop.old import Store
    Store()
    make().keep_all()


class Shop:
    def __init__(self):
        from shop.old import Store
        self.store = Store()

    def run(self):
        self.store.load_all()
"#;
    let files = [STORE, CACHE, OLD, ("shop/app.py", app)];
    let certain = |caller: &str| {
        let mut found = calls(&files, caller);
        found.retain(|call| call.starts_with("static") && call.ends_with("_all"));
        found
    };
    assert_eq!(certain("app.of_the_module"), ["static Store.load_all"]);
    assert_eq!(certain("app.of_a_library"), [""; 0]);
    assert_eq!(certain("app.handed_back"), ["static Base.keep_all"]);
    // Which of the two files is meant is said by the class that is made.
    let of_old = [("shop/app.py", app), OLD, ("shop/store.py", "class Store: ...\n")];
    for caller in ["app.of_the_function", "Shop.run"] {
        assert!(
            calls(&of_old, caller).contains(&"static Store.load_all".to_string()),
            "{caller}"
        );
        assert!(
            calls(&files, caller).contains(&"static Store.load_all".to_string()),
            "{caller}"
        );
    }
}
