//! Calls whose written type is not all that decides what runs: the `this` of a
//! lambda, a path of Rust that is no type, a type parameter, a decorator, a
//! default method of an interface, an assignment against an annotation, overloads.
//! Each with the nearest case where the type still decides.

use super::calls;

// ---------------------------------------------------------------------------
// Kotlin: a lambda run on a value has that value as its `this`.
// ---------------------------------------------------------------------------

/// What `body` calls in `User.fill`, where `data` is a property of `User` and of
/// `Holder`, of two types that both have `load`.
fn kotlin(body: &str) -> Vec<String> {
    let text = format!(
        "package shop\nclass Item {{\n    fun load() {{}}\n    fun restock() {{}}\n}}\nclass Store {{ fun load() {{}} }}\nclass Holder(val data: Item)\nclass User(val data: Store) {{\n    fun restock() {{}}\n    fun fill(h: Holder, s: Store) {{\n        {body}\n    }}\n}}\n"
    );
    calls(&[("shop/User.kt", &text)], "User.fill")
}

#[test]
fn kotlin_a_lambda_with_its_own_this_hides_the_properties_of_the_class() {
    let unclear = ["unresolved unresolved:load"];
    assert_eq!(kotlin("h.apply {\n            data.load()\n        }"), unclear);
    assert_eq!(kotlin("h.run { data.load() }"), unclear);
    assert_eq!(kotlin("with(h) {\n            data.load()\n        }"), unclear);
    assert_eq!(kotlin("with(h) {\n            this.data.load()\n        }"), unclear);
    assert_eq!(
        kotlin("with(h) {\n            this.restock()\n        }"),
        ["unresolved unresolved:restock"]
    );
}

#[test]
fn kotlin_a_lambda_without_its_own_this_sees_the_properties_of_the_class() {
    let store = ["static Store.load"];
    assert_eq!(kotlin("h.let { data.load() }"), store);
    assert_eq!(kotlin("listOf(h).forEach { data.load() }"), store);
    assert_eq!(kotlin("this.data.load()"), store);
    assert_eq!(kotlin("this.restock()"), ["static User.restock"]);
    // A parameter comes before what the value of the lambda has.
    assert_eq!(kotlin("h.apply { s.load() }"), store);
}

// ---------------------------------------------------------------------------
// Rust: `super::` is a module, a type can be renamed where it is used again, and
// a type can lead to the methods of another.
// ---------------------------------------------------------------------------

const SHOP_LIB: (&str, &str) = (
    "shop/src/lib.rs",
    "pub mod local;\npub mod outcome;\npub mod wrapper;\npub use outcome::RealOutcome as Outcome;\n",
);
const OUTCOME: (&str, &str) = (
    "shop/src/outcome.rs",
    "pub struct RealOutcome;\nimpl RealOutcome {\n    pub fn has_all_parcels(&self) -> bool { true }\n}\n",
);
const LOCAL: (&str, &str) = (
    "shop/src/local.rs",
    "pub mod session;\npub fn home_shelf_label() -> &'static str { \"local\" }\n",
);
const SESSION: (&str, &str) = (
    "shop/src/local/session.rs",
    "pub struct Session;\nimpl Session {\n    pub fn history(&self) -> &str {\n        super::home_shelf_label()\n    }\n}\n",
);
const WRAPPER: (&str, &str) = (
    "shop/src/wrapper.rs",
    r#"use std::ops::Deref;
pub struct Ledger;
impl Ledger {
    pub fn restock_shelves(&self) {}
}
pub struct Wrapper(Ledger);
impl Deref for Wrapper {
    type Target = Ledger;
    fn deref(&self) -> &Ledger { &self.0 }
}
pub struct Plain;
pub fn via_deref(w: &Wrapper) {
    w.restock_shelves()
}
pub fn on_plain(p: &Plain) {
    p.restock_shelves()
}
"#,
);
const APP: (&str, &str) = (
    "app/src/main.rs",
    "fn report(outcome: &shop::Outcome) -> bool {\n    outcome.has_all_parcels()\n}\nfn of_library(outcome: &reqwest::Outcome) -> bool {\n    outcome.has_all_parcels()\n}\n",
);

fn rust(caller: &str) -> Vec<String> {
    let manifests = [
        ("shop/Cargo.toml", "[package]\nname = \"shop\"\n"),
        ("app/Cargo.toml", "[package]\nname = \"app\"\n"),
    ];
    let files = [SHOP_LIB, OUTCOME, LOCAL, SESSION, WRAPPER, APP];
    calls(&[&manifests[..], &files[..]].concat(), caller)
}

#[test]
fn rust_super_is_the_module_above() {
    assert_eq!(rust("Session.history"), ["inferred local.home_shelf_label"]);
}

#[test]
fn rust_a_type_used_again_under_another_name_is_still_of_the_repository() {
    assert_eq!(rust("main.report"), ["inferred RealOutcome.has_all_parcels"]);
    // A crate that is not of the repository has its own.
    assert_eq!(rust("main.of_library"), [""; 0]);
}

#[test]
fn rust_a_type_that_derefs_to_another_has_its_methods() {
    assert_eq!(rust("wrapper.via_deref"), ["inferred Ledger.restock_shelves"]);
    assert_eq!(rust("wrapper.on_plain"), [""; 0]);
}

// ---------------------------------------------------------------------------
// Go: the receiver of a method of a generic type names its type parameters.
// ---------------------------------------------------------------------------

#[test]
fn go_a_type_parameter_called_like_a_type_is_no_type() {
    let text = "package shop\n\ntype Cache struct{}\n\nfunc (c *Cache) Reindex() string { return \"Cache.Reindex\" }\n\ntype Index struct{}\n\nfunc (i *Index) Reindex() string { return \"Index.Reindex\" }\n\ntype Box[Cache any] struct{ v Cache }\n\nfunc (b *Box[Cache]) Value() Cache { return b.v }\n\nfunc (b *Box[T]) Fresh() Cache { return Cache{} }\n\nfunc Use(b *Box[*Index]) string { return b.Value().Reindex() }\n\nfunc UseFresh(b *Box[*Index]) string { return b.Fresh().Reindex() }\n";
    let files = [("shop/box.go", text)];
    assert_eq!(
        calls(&files, "box.Use"),
        ["static Box.Value", "unresolved unresolved:Reindex"]
    );
    assert_eq!(
        calls(&files, "box.UseFresh"),
        ["static Box.Fresh", "static Cache.Reindex"]
    );
}

// ---------------------------------------------------------------------------
// Python: a decorator can give back another function, and an assignment can
// put another type in a field than the class says.
// ---------------------------------------------------------------------------

const PYTHON: &str = r#"import functools


class Cache:
    def reindex(self): ...


class Index:
    def reindex(self): ...


def as_index(fn):
    def wrapper(*args, **kwargs):
        return Index()
    return wrapper


@as_index
def make() -> Cache:
    return Cache()


@functools.lru_cache
def kept() -> Cache:
    return Cache()


def use_make():
    return make().reindex()


def use_kept():
    return kept().reindex()


class Service:
    store: Cache

    def __init__(self):
        self.store = Index()

    def run(self):
        return self.store.reindex()


class Agreed:
    store: Cache

    def __init__(self, given: Cache):
        self.store = given

    def run(self):
        return self.store.reindex()
"#;

#[test]
fn python_a_decorator_can_give_back_another_function() {
    let files = [("shop/app.py", PYTHON)];
    assert_eq!(
        calls(&files, "app.use_make"),
        ["static app.make", "unresolved unresolved:reindex"]
    );
    assert_eq!(
        calls(&files, "app.use_kept"),
        ["static Cache.reindex", "static app.kept"]
    );
}

#[test]
fn python_an_assignment_of_another_type_is_against_the_annotation() {
    let files = [("shop/app.py", PYTHON)];
    assert_eq!(calls(&files, "Service.run"), ["unresolved unresolved:reindex"]);
    assert_eq!(calls(&files, "Agreed.run"), ["static Cache.reindex"]);
}

#[test]
fn python_a_class_that_makes_another_object_is_not_what_it_makes() {
    let text = "class Other:\n    def reroute(self): ...\n\n\nclass New:\n    def __new__(cls):\n        return Other()\n\n    def reroute(self): ...\n\n\nclass Made:\n    def go_on(self): ...\n\n\ndef use():\n    New().reroute()\n\n\ndef use_made():\n    Made().go_on()\n";
    let files = [("shop/app.py", text)];
    assert_eq!(
        calls(&files, "app.use"),
        ["static app.New", "unresolved unresolved:reroute"]
    );
    assert_eq!(calls(&files, "app.use_made"), ["static Made.go_on", "static app.Made"]);
    // The same of a class of another file.
    let user = "from shop.app import New, Made\n\n\ndef run():\n    made = New()\n    made.reroute()\n    kept = Made()\n    kept.go_on()\n";
    let files = [("shop/app.py", text), ("shop/user.py", user)];
    assert_eq!(
        calls(&files, "user.run"),
        [
            "static Made.go_on",
            "static app.Made",
            "static app.New",
            "unresolved unresolved:reroute"
        ]
    );
}

#[test]
fn python_a_class_whose_new_gives_itself_is_what_it_makes() {
    // One object kept for all: `__new__` says it gives the class itself.
    let text = "class Kept:\n    _one = None\n\n    def __new__(cls) -> \"Kept\":\n        if cls._one is None:\n            cls._one = super().__new__(cls)\n        return cls._one\n\n    def reroute(self): ...\n\n\ndef use():\n    Kept().reroute()\n";
    let user = "from shop.app import Kept\n\n\ndef run():\n    kept = Kept()\n    kept.reroute()\n";
    let files = [("shop/app.py", text), ("shop/user.py", user)];
    assert_eq!(calls(&files, "app.use"), ["static Kept.reroute", "static app.Kept"]);
    assert_eq!(calls(&files, "user.run"), ["static Kept.reroute", "static app.Kept"]);
    // Without what it gives, it is not known: the one method of the name is a guess.
    let unsaid = text.replace(" -> \"Kept\"", "");
    let files = [("shop/app.py", unsaid.as_str()), ("shop/user.py", user)];
    assert_eq!(calls(&files, "user.run"), ["inferred Kept.reroute", "static app.Kept"]);
}

// ---------------------------------------------------------------------------
// An interface whose method has a body: a class that does not override it runs
// that one, so it counts as an implementation of its own.
// ---------------------------------------------------------------------------

#[test]
fn java_a_class_that_keeps_the_default_method_is_one_more_that_runs() {
    let greeter = (
        "shop/Greeter.java",
        "package shop;\ninterface Greeter { default String hi() { return \"Greeter.hi\"; } }\n",
    );
    let plain = ("shop/Plain.java", "package shop;\nclass Plain implements Greeter {}\n");
    let loud = (
        "shop/Loud.java",
        "package shop;\nclass Loud implements Greeter { public String hi() { return \"Loud.hi\"; } }\n",
    );
    let quiet = (
        "shop/Quiet.java",
        "package shop;\nclass Quiet { public String hi() { return \"Quiet.hi\"; } }\n",
    );
    let user = (
        "shop/Use.java",
        "package shop;\nclass Use { String call(Greeter g) { return g.hi(); } }\n",
    );
    assert_eq!(
        calls(&[greeter, plain, loud, quiet, user], "Use.call"),
        ["static Greeter.hi"]
    );
    assert_eq!(
        calls(&[greeter, loud, quiet, user], "Use.call"),
        ["inferred Loud.hi", "static Greeter.hi"]
    );
}

#[test]
fn kotlin_a_class_that_keeps_the_body_of_the_interface_is_one_more_that_runs() {
    let text = |plain: &str| {
        format!("package shop\ninterface Greeter {{\n    fun hi(): String = \"Greeter.hi\"\n}}\n{plain}class Loud : Greeter {{\n    override fun hi() = \"Loud.hi\"\n}}\nclass Use {{\n    fun call(g: Greeter) = g.hi()\n}}\n")
    };
    let with_plain = text("class Plain : Greeter\n");
    assert_eq!(
        calls(&[("shop/Greeter.kt", &with_plain)], "Use.call"),
        ["static Greeter.hi"]
    );
    let without = text("");
    assert_eq!(
        calls(&[("shop/Greeter.kt", &without)], "Use.call"),
        ["inferred Loud.hi", "static Greeter.hi"]
    );
}

#[test]
fn rust_a_type_that_keeps_the_default_method_is_one_more_that_runs() {
    let text = |plain: &str| {
        format!("pub trait Greeter {{\n    fn hi(&self) -> &str {{ \"Greeter::hi\" }}\n}}\n{plain}pub struct Loud;\nimpl Greeter for Loud {{\n    fn hi(&self) -> &str {{ \"Loud::hi\" }}\n}}\npub fn call(g: &dyn Greeter) -> &str {{\n    g.hi()\n}}\n")
    };
    let with_plain = text("pub struct Plain;\nimpl Greeter for Plain {}\n");
    assert_eq!(
        calls(&[("shop/src/greet.rs", &with_plain)], "greet.call"),
        ["static Greeter.hi"]
    );
    let without = text("");
    assert_eq!(
        calls(&[("shop/src/greet.rs", &without)], "greet.call"),
        ["inferred Loud.hi", "static Greeter.hi"]
    );
}

#[test]
fn python_a_class_that_keeps_the_method_of_its_base_is_one_more_that_runs() {
    let text = |plain: &str| {
        format!("from abc import ABC\n\n\nclass Greeter(ABC):\n    def hi(self):\n        return 'Greeter.hi'\n\n\n{plain}class Loud(Greeter):\n    def hi(self):\n        return 'Loud.hi'\n\n\ndef call(g: Greeter):\n    return g.hi()\n")
    };
    let with_plain = text("class Plain(Greeter):\n    pass\n\n\n");
    assert_eq!(
        calls(&[("shop/greet.py", &with_plain)], "greet.call"),
        ["static Greeter.hi"]
    );
    let without = text("");
    assert_eq!(
        calls(&[("shop/greet.py", &without)], "greet.call"),
        ["inferred Loud.hi", "static Greeter.hi"]
    );
}

#[test]
fn csharp_an_explicit_implementation_and_a_default_member_are_implementations() {
    let loader = |store: &str| {
        format!("namespace Shop;\npublic interface ILoader {{ void Fetch(); }}\n{store}public class Other : ILoader {{ public void Fetch() {{}} }}\npublic class Use {{ public void Run(ILoader l) {{ l.Fetch(); }} }}\n")
    };
    let explicit = loader("public class Store : ILoader { void ILoader.Fetch() {} }\n");
    assert_eq!(
        calls(&[("Shop/Loader.cs", &explicit)], "Use.Run"),
        ["static ILoader.Fetch"]
    );
    let alone = loader("");
    assert_eq!(
        calls(&[("Shop/Loader.cs", &alone)], "Use.Run"),
        ["inferred Other.Fetch", "static ILoader.Fetch"]
    );
    let default = "namespace Shop;\npublic interface IGreeter { string Hi() => \"IGreeter.Hi\"; }\npublic class Plain : IGreeter {}\npublic class Loud : IGreeter { public string Hi() => \"Loud.Hi\"; }\npublic class Use { public string Run(IGreeter g) => g.Hi(); }\n";
    assert_eq!(
        calls(&[("Shop/Greeter.cs", default)], "Use.Run"),
        ["static IGreeter.Hi"]
    );
}

// ---------------------------------------------------------------------------
// Overloads are one symbol, whose lines are those of the first.
// ---------------------------------------------------------------------------

#[test]
fn java_an_overload_is_not_surely_the_first_one() {
    let store = |second: &str| {
        format!("package shop;\nclass Store {{\n  public void put(int x) {{}}\n{second}}}\nclass Use {{ void f(Store s) {{ s.put(\"x\"); }} }}\n")
    };
    let two = store("  public void put(String x) {}\n");
    assert_eq!(calls(&[("shop/Store.java", &two)], "Use.f"), ["inferred Store.put"]);
    let one = store("");
    assert_eq!(calls(&[("shop/Store.java", &one)], "Use.f"), ["static Store.put"]);
}
