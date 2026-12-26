//! Python: what a function gives whose result no type is written for, and what is called
//! through a variable.

use super::calls;

const SHOP: (&str, &str) = (
    "shop/store.py",
    r#"class Order:
    def pay(self): ...
    def close(self): ...


class Store:
    def save(self): ...
    def close(self): ...
    def open(self) -> "Store": ...


class Cache:
    def save(self): ...
    def close(self): ...
    def pay(self): ...


class Scorer:
    def __call__(self, text): ...


class Rater:
    def __call__(self, text): ...


def save(): ...
"#,
);

const IMPORTS: &str = "from contextlib import asynccontextmanager, contextmanager\nfrom functools import cached_property\nfrom shop.store import Cache, Order, Rater, Scorer, Store\n\n\n";

/// What `run` calls in `app.py`, which also has this code.
fn run_with(code: &str, body: &str) -> Vec<String> {
    let body = body.replace('\n', "\n    ");
    let text = format!("{IMPORTS}{code}\n\n\nasync def run(a, b):\n    {body}\n");
    let mut found = calls(&[SHOP, ("app.py", &text)], "app.run");
    // Neither the functions of the file nor the classes whose objects are made.
    let classes = ["Order", "Store", "Cache", "Scorer", "Rater"].map(|class| format!("static store.{class}"));
    found.retain(|call| !call.contains(" app.") && !classes.contains(call));
    found
}

#[test]
fn a_function_gives_what_its_returns_give() {
    for (code, body, found) in [
        ("def make(): return Store()", "make().save()", "static Store.save"),
        ("def make():\n    return Store()", "store = make()\nstore.save()", "static Store.save"),
        // A way out that gives nothing says nothing.
        ("def make(a):\n    if a:\n        return None\n    return Store()", "make(1).save()", "static Store.save"),
        ("def make(a):\n    if a:\n        return\n    return Store()", "make(1).save()", "static Store.save"),
        ("def make(a):\n    if a:\n        return Store()\n    return Cache()", "make(1).save()", "unresolved unresolved:save"),
        ("def make(a):\n    if a:\n        return Store()\n    return a", "make(1).save()", "unresolved unresolved:save"),
        ("def make():\n    store = Store()\n    store.close()\n    return store", "make().save()", "static Store.save"),
        // The function inside has its own.
        ("def make():\n    def other():\n        return Cache()\n    return Store()", "make().save()", "static Store.save"),
        ("def make():\n    return Store()\nasync def later():\n    return make()", "(await later()).save()", "static Store.save"),
        ("async def make():\n    return Store()", "store = await make()\nstore.save()", "static Store.save"),
        // What is written says it.
        ("def make() -> Store:\n    return Cache()", "make().save()", "static Store.save"),
        ("@contextmanager\ndef make():\n    yield Store()", "with make() as store:\n    store.save()", "static Store.save"),
        (
            "@asynccontextmanager\nasync def make():\n    store = Store()\n    try:\n        yield store\n    finally:\n        store.close()",
            "async with make() as store:\n    store.save()",
            "static Store.save",
        ),
        // One after the other, and not the last one.
        ("def make():\n    yield Store()", "for store in make():\n    store.save()", "static Store.save"),
        ("def make():\n    yield Store()", "make().save()", "unresolved unresolved:save"),
        // Another decorator can give back what it likes.
        ("@twice\ndef make():\n    return Store()", "make().save()", "unresolved unresolved:save"),
        ("def make():\n    return [Store()]", "make().save()", "unresolved unresolved:save"),
    ] {
        assert_eq!(run_with(code, body).join(", "), found, "{code}: {body}");
    }
}

#[test]
fn methods_and_properties_give_it_too() {
    let shelf = r#"class Shelf:
    def __init__(self):
        self.last = Order()

    def first(self):
        return Store()

    def itself(self):
        return self

    @classmethod
    def make(cls):
        return cls()

    @property
    def cache(self):
        return Cache()

    @cached_property
    def kept(self):
        return Order()

    def of_field(self):
        return self.last

    def add(self): ...


class Lower(Shelf):
    def add(self): ...
"#;
    for (body, found) in [
        ("Shelf().first().save()", "static Store.save"),
        ("Shelf().cache.save()", "static Cache.save"),
        ("Shelf().kept.pay()", "static Order.pay"),
        ("Shelf().of_field().pay()", "static Order.pay"),
        ("Shelf.make().first().save()", "static Store.save"),
        ("Shelf().itself().itself().first().save()", "static Store.save"),
        // `self` is the object that it is called on.
        ("Lower().itself().add()", "static Lower.add"),
        ("Lower.make().add()", "static Lower.add"),
    ] {
        let mut calls = run_with(shelf, body);
        calls.retain(|call| !call.contains(" Shelf."));
        assert_eq!(calls.join(", "), found, "{body}");
    }
}

#[test]
fn a_variable_holds_what_is_called() {
    for (body, found) in [
        ("store = Store()\nsave = store.save\nsave()", "static Store.save"),
        ("store = Store()\nwrite = store.save\nwrite()", "static Store.save"),
        ("write = Store().save\nwrite()", "static Store.save"),
        (
            "write = Store().open().save\nwrite()",
            "static Store.open, static Store.save",
        ),
        ("scorer = Scorer()\nscorer('a')", "static Scorer.__call__"),
        // Set in two ways: it can be either.
        ("score = Scorer()\nif a:\n    score = Rater()\nscore('a')", ""),
        ("write = a.save\nwrite()", ""),
    ] {
        assert_eq!(run_with("", body).join(", "), found, "{body}");
    }
    // What a parameter is said to be.
    let text = format!("{IMPORTS}def rate(scorer: Scorer, other: Handler, score):\n    scorer('a')\n    other('a')\n");
    assert_eq!(
        calls(&[SHOP, ("app.py", &text)], "app.rate"),
        ["static Scorer.__call__"]
    );
}

#[test]
fn a_method_that_is_handed_on_is_used() {
    let uses = |body: &str| {
        let text = format!("{IMPORTS}def run(a, b: Store):\n    {}\n", body.replace('\n', "\n    "));
        super::links(&[SHOP, ("app.py", &text)], "app.run", argus_core::EdgeType::References)
    };
    assert_eq!(
        uses("Thread(target=b.save)"),
        ["static Store.save", "static store.Store"]
    );
    assert_eq!(
        uses("store = Cache()\nsubmit(store.save, 1)"),
        ["static Cache.save", "static store.Store"]
    );
    // An object that is handed on is not called there.
    assert_eq!(uses("scorer = Scorer()\nsubmit(scorer)"), ["static store.Store"]);
}
