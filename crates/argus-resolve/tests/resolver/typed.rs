//! Calls on a value whose type the source writes. The facts are made by hand, the
//! way the indexer would note them: `typed` on the caller, `field` on a class,
//! `returns` on a function.

use crate::support::{expect, run, Repo};
use argus_core::{bound, fact, kind, modules, unresolved_id, EdgeType};
use std::time::{Duration, Instant};

impl Repo {
    /// A file of Java or Kotlin, with the package it says it is in.
    fn in_package(&mut self, path: &str, package: &str) {
        self.file(path, "shop");
        self.import(path, package, "", "");
    }

    fn typed(&mut self, caller: &str, name: &str, ty: &str, line: i64) {
        self.fact(caller, fact::TYPED, name, ty, line, true);
    }

    fn field(&mut self, class: &str, name: &str, ty: &str) {
        self.fact(class, fact::FIELD, name, ty, 1, true);
    }

    fn returns(&mut self, function: &str, ty: &str, wrapper: &str) {
        self.fact(function, fact::RETURNS, ty, wrapper, 1, true);
    }

    fn extends(&mut self, class: &str, base: &str) {
        self.fact(class, fact::INHERITS, base, "", 1, true);
    }

    fn signed(&mut self, id: &str, signature: &str) {
        self.symbol(id).signature = signature.to_string();
    }

    fn with_body(&mut self, id: &str, body: &str) {
        self.symbol(id).body = body.to_string();
    }

    /// What one call means: `static a.Store.load`, with one line for each edge, or
    /// `external`. The call is made on line 9, where the types belong.
    fn meaning(&mut self, caller: &str, receiver: &str, name: &str) -> Vec<String> {
        self.input.calls.clear();
        self.call(caller, receiver, name, 9);
        let res = run(self);
        let of = |id: &str| {
            let symbol = self.input.symbols.iter().find(|s| s.id == id);
            symbol.map_or(id.to_string(), |s| s.qualified_name.clone())
        };
        let calls = res.edges.iter().filter(|e| e.edge_type == EdgeType::Calls);
        let mut found: Vec<String> = calls.map(|e| format!("{} {}", e.method, of(&e.to))).collect();
        found.sort_by_key(|f| !f.starts_with("static"));
        if found.is_empty() {
            found.push(
                if res.stats.calls_external == 1 {
                    "external"
                } else {
                    "dropped"
                }
                .to_string(),
            );
        }
        found
    }
}

/// Two packages with a `Mapper` that has `find_one`, and a class that has one of them.
fn two_mappers() -> (Repo, String) {
    let mut r = Repo::new();
    for (path, package) in [("data/Mapper.java", "shop.data"), ("old/Mapper.java", "shop.old")] {
        r.in_package(path, package);
        r.class(path, "Mapper");
        r.method(path, "Mapper", "findOne");
    }
    r.in_package("web/Shop.java", "shop.web");
    r.class("web/Shop.java", "Shop");
    let run = r.method("web/Shop.java", "Shop", "run");
    r.typed(&run, "mapper", "Mapper", 9);
    (r, run)
}

#[test]
fn java_a_type_is_the_one_its_file_imports() {
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "shop.data", "Mapper", "Mapper");
    assert_eq!(
        r.meaning(&run, "mapper", "findOne"),
        ["static data.Mapper.Mapper.findOne"]
    );

    // Everything of a package, and the name with its package in front.
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "shop.old", "*", "*");
    assert_eq!(
        r.meaning(&run, "mapper", "findOne"),
        ["static old.Mapper.Mapper.findOne"]
    );
    let (mut r, run) = two_mappers();
    r.typed(&run, "other", "shop.old.Mapper", 9);
    assert_eq!(
        r.meaning(&run, "other", "findOne"),
        ["static old.Mapper.Mapper.findOne"]
    );
}

#[test]
fn java_a_type_that_nothing_names_is_of_a_library() {
    // No import and no class of the package: `Mapper` is neither of the two.
    let (mut r, run) = two_mappers();
    assert_eq!(r.meaning(&run, "mapper", "findOne"), ["external"]);
    // An import of a library says so too.
    r.import("web/Shop.java", "org.lib", "Mapper", "Mapper");
    assert_eq!(r.meaning(&run, "mapper", "findOne"), ["external"]);

    // Where one class alone has the method, the name led to it.
    let mut r = Repo::new();
    r.in_package("a/Audit.java", "shop");
    r.class("a/Audit.java", "Audit");
    r.method("a/Audit.java", "Audit", "info");
    let run = r.method("a/Audit.java", "Audit", "run");
    assert_eq!(r.meaning(&run, "log", "info"), ["inferred a.Audit.Audit.info"]);
    r.typed(&run, "log", "org.slf4j.Logger", 9);
    assert_eq!(r.meaning(&run, "log", "info"), ["external"]);
}

#[test]
fn java_two_types_of_one_name_on_a_line_are_not_known() {
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "shop.data", "Mapper", "Mapper");
    r.typed(&run, "mapper", "Parcel", 9);
    assert_eq!(r.meaning(&run, "mapper", "findOne"), ["unresolved unresolved:findOne"]);
    // What another line says is of another variable.
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "shop.data", "Mapper", "Mapper");
    r.typed(&run, "mapper", "Parcel", 8);
    assert_eq!(
        r.meaning(&run, "mapper", "findOne"),
        ["static data.Mapper.Mapper.findOne"]
    );
}

#[test]
fn java_a_class_that_is_made_is_the_one_of_the_imports() {
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "shop.old", "Mapper", "Mapper");
    assert_eq!(r.meaning(&run, "", "Mapper"), ["static old.Mapper.Mapper"]);
    let (mut r, run) = two_mappers();
    r.import("web/Shop.java", "org.lib", "Mapper", "Mapper");
    assert_eq!(r.meaning(&run, "", "Mapper"), ["external"]);
}

#[test]
fn kotlin_a_function_can_be_called_like_a_class() {
    let mut r = Repo::new();
    r.in_package("ui/Views.kt", "shop.ui");
    r.function("ui/Views.kt", "Greeting");
    r.in_package("web/Main.kt", "shop.web");
    let main = r.function("web/Main.kt", "main");
    r.import("web/Main.kt", "shop.ui", "Greeting", "Greeting");
    assert_eq!(r.meaning(&main, "", "Greeting"), ["static ui.Views.Greeting"]);
}

/// `Order`, which has a base class in another package, and `Invoice`, which has a
/// method of every name that is asked for here.
fn orders() -> (Repo, String) {
    let mut r = Repo::new();
    r.in_package("m/Order.java", "shop");
    let order = r.class("m/Order.java", "Order");
    r.method("m/Order.java", "Order", "shipAll");
    r.in_package("b/Base.java", "shop.base");
    r.class("b/Base.java", "Base");
    r.method("b/Base.java", "Base", "saveAll");
    r.import("m/Order.java", "shop.base", "Base", "Base");
    r.extends(&order, "Base<Order>");
    r.in_package("m/Invoice.java", "shop");
    r.class("m/Invoice.java", "Invoice");
    for name in ["shipAll", "saveAll", "getTotal", "build", "label", "total"] {
        r.method("m/Invoice.java", "Invoice", name);
    }
    r.in_package("m/Shop.java", "shop");
    r.class("m/Shop.java", "Shop");
    let run = r.method("m/Shop.java", "Shop", "run");
    r.typed(&run, "order", "Order", 9);
    (r, run)
}

#[test]
fn java_a_member_is_one_of_the_type_or_of_a_base() {
    let (mut r, run) = orders();
    assert_eq!(r.meaning(&run, "order", "shipAll"), ["static m.Order.Order.shipAll"]);
    assert_eq!(r.meaning(&run, "order", "saveAll"), ["static b.Base.Base.saveAll"]);
    // Lombok writes `getTotal`: it is not in the source, and not the one of `Invoice`.
    assert_eq!(r.meaning(&run, "order", "getTotal"), ["external"]);
    // The class calls it without a receiver, with `this` and with `super`.
    let own = r.method("m/Order.java", "Order", "close");
    assert_eq!(r.meaning(&own, "", "saveAll"), ["static b.Base.Base.saveAll"]);
    assert_eq!(r.meaning(&own, "self", "saveAll"), ["static b.Base.Base.saveAll"]);
    assert_eq!(r.meaning(&own, "super", "saveAll"), ["static b.Base.Base.saveAll"]);
    r.method("m/Order.java", "Order", "saveAll");
    assert_eq!(r.meaning(&own, "super", "saveAll"), ["static b.Base.Base.saveAll"]);
    assert_eq!(r.meaning(&own, "self", "saveAll"), ["static m.Order.Order.saveAll"]);
}

#[test]
fn java_a_chain_is_followed_step_by_step() {
    let (mut r, run) = orders();
    let shop = r.id("m.Shop.Shop");
    r.field(&shop, "order", "Order");
    r.in_package("m/Orders.java", "shop");
    r.class("m/Orders.java", "Orders");
    let find = r.method("m/Orders.java", "Orders", "find");
    let first = r.method("m/Orders.java", "Orders", "first");
    r.returns(&find, "Order", "Optional");
    r.returns(&first, "Order", "");
    r.typed(&run, "orders", "Orders", 9);
    let ships = ["static m.Order.Order.shipAll"];
    assert_eq!(r.meaning(&run, "this.order", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "orders.first(1)", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "orders.find(1).get()", "shipAll"), ships);
    assert_eq!(
        r.meaning(&run, "orders.find(1).orElseThrow()", "saveAll"),
        ["static b.Base.Base.saveAll"]
    );
    // An `Optional` has a `label` of its own here, and not the one of `Invoice`.
    assert_eq!(r.meaning(&run, "orders.find(1)", "label"), ["external"]);
    // `getOrder()` of Lombok, the component of a record, and what `Kotlin` reads.
    r.typed(&run, "shop", "Shop", 9);
    assert_eq!(r.meaning(&run, "shop.getOrder()", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "shop.order()", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "shop.order", "shipAll"), ships);
    // A step that is not written ends it: what is left is the match by name.
    assert_eq!(
        r.meaning(&run, "shop.parcel()", "label"),
        ["inferred m.Invoice.Invoice.label"]
    );
    // `Order.builder()` is generated, and so is all that it has.
    assert_eq!(r.meaning(&run, "Order.builder()", "total"), ["external"]);
    assert_eq!(r.meaning(&run, "Order.builder().total(1)", "build"), ["external"]);
    assert_eq!(r.meaning(&run, "Order.builder().total(1).build()", "shipAll"), ships);
    // A cast says what it is.
    assert_eq!(r.meaning(&run, "((Order) thing)", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "Order()", "shipAll"), ships);
    assert_eq!(r.meaning(&run, "(new Order())", "shipAll"), ships);
    // `first` returns two things now.
    r.returns(&first, "Invoice", "");
    assert_eq!(
        r.meaning(&run, "orders.first(1)", "shipAll"),
        ["unresolved unresolved:shipAll"]
    );
}

#[test]
fn java_a_field_of_a_base_class_has_its_type() {
    let (mut r, _) = orders();
    let base = r.id("b.Base.Base");
    r.in_package("b/Store.java", "shop.base");
    r.class("b/Store.java", "Store");
    r.method("b/Store.java", "Store", "label");
    r.field(&base, "store", "Store");
    let own = r.method("m/Order.java", "Order", "close");
    assert_eq!(r.meaning(&own, "store", "label"), ["static b.Store.Store.label"]);
    assert_eq!(r.meaning(&own, "this.store", "label"), ["static b.Store.Store.label"]);
    // A parameter of that name is another thing, and no fact says what.
    r.fact(&own, fact::BOUND, "store", bound::VALUE, 9, true);
    assert_eq!(r.meaning(&own, "store", "label"), ["unresolved unresolved:label"]);
}

/// An interface `Store` with `loadAll`, and a caller that has one.
fn store() -> (Repo, String, String) {
    let mut r = Repo::new();
    r.in_package("s/Store.java", "shop");
    let store = r.def("s/Store.java", "Store", kind::INTERFACE);
    r.method("s/Store.java", "Store", "loadAll");
    r.in_package("s/Shop.java", "shop");
    r.class("s/Shop.java", "Shop");
    let run = r.method("s/Shop.java", "Shop", "run");
    r.typed(&run, "store", "Store", 9);
    (r, run, store)
}

fn implements(r: &mut Repo, path: &str, class: &str) -> String {
    r.import(path, "shop", "", "");
    let id = r.class(path, class);
    r.method(path, class, "loadAll");
    r.fact(&id, fact::IMPLEMENTS, "Store", "", 1, true);
    id
}

#[test]
fn java_a_call_of_an_interface_also_reaches_the_one_class_that_implements_it() {
    let of_interface = "static s.Store.Store.loadAll";
    let (mut r, caller, store) = store();
    assert_eq!(r.meaning(&caller, "store", "loadAll"), [of_interface]);
    r.file("s/FileStore.java", "shop");
    let file_store = implements(&mut r, "s/FileStore.java", "FileStore");
    let both = [of_interface, "inferred s.FileStore.FileStore.loadAll"];
    assert_eq!(r.meaning(&caller, "store", "loadAll"), both);
    // The second one is the better guess of the two kinds.
    let res = run(&r);
    let (to, inner) = (r.id("s.FileStore.FileStore.loadAll"), r.id("s.Store.Store.loadAll"));
    expect(&res, EdgeType::Calls, &caller, &to, "inferred", 0.60);
    expect(&res, EdgeType::Calls, &caller, &inner, "static", 0.90);
    expect(&res, EdgeType::Implements, &file_store, &store, "static", 0.90);
    // One of the tests and an abstract one are not what runs.
    r.test_file("t/FakeStore.java", "shop");
    implements(&mut r, "t/FakeStore.java", "FakeStore");
    r.file("s/AnyStore.java", "shop");
    let any = implements(&mut r, "s/AnyStore.java", "AnyStore");
    r.signed(&any, "public abstract class AnyStore implements Store");
    assert_eq!(r.meaning(&caller, "store", "loadAll"), both);
    // Of two that can run, neither is said.
    r.file("s/DbStore.java", "shop");
    implements(&mut r, "s/DbStore.java", "DbStore");
    assert_eq!(r.meaning(&caller, "store", "loadAll"), [of_interface]);
}

#[test]
fn the_classes_of_an_interface_are_looked_through_once_and_not_for_each_call() {
    let many = 1_000;
    let (mut r, caller, _) = store();
    for i in 0..many {
        let (path, class) = (format!("s/Store{i}.java"), format!("Store{i}"));
        r.file(&path, "shop");
        implements(&mut r, &path, &class);
        r.typed(&caller, "store", "Store", 10 + i);
        r.call(&caller, "store", "loadAll", 10 + i);
    }
    let began = Instant::now();
    let res = argus_resolve::resolve(&r.input);
    // Looked through for each call they take much longer than that.
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    expect(
        &res,
        EdgeType::Calls,
        &caller,
        &r.id("s.Store.Store.loadAll"),
        "static",
        0.90,
    );
}

#[test]
fn kotlin_a_function_that_is_added_to_a_type_is_a_guess_until_an_import_names_it() {
    let mut r = Repo::new();
    r.in_package("m/Order.kt", "shop");
    r.class("m/Order.kt", "Order");
    r.in_package("text/Labels.kt", "shop.text");
    r.import("text/Labels.kt", "shop", "Order", "Order");
    let label = r.function("text/Labels.kt", "labelled");
    r.signed(&label, "fun Order.labelled(): String");
    r.in_package("m/Shop.kt", "shop");
    let main = r.function("m/Shop.kt", "main");
    r.typed(&main, "order", "Order", 9);
    assert_eq!(r.meaning(&main, "order", "labelled"), ["inferred text.Labels.labelled"]);
    r.import("m/Shop.kt", "shop.text", "labelled", "labelled");
    assert_eq!(r.meaning(&main, "order", "labelled"), ["static text.Labels.labelled"]);
    // A function with a parameter is not called on it.
    r.signed(&label, "fun labelled(order: Order): String");
    assert_eq!(r.meaning(&main, "order", "labelled"), ["external"]);
}

#[test]
fn go_the_files_of_a_folder_are_one_package() {
    let mut r = Repo::new();
    for path in [
        "shop/store/store.go",
        "shop/store/load.go",
        "shop/web/server.go",
        "shop/web/store.go",
        "old/store/store.go",
    ] {
        r.file(path, "shop");
    }
    r.class("shop/store/store.go", "Store");
    r.method("shop/store/load.go", "Store", "LoadAll");
    r.class("shop/web/store.go", "Store");
    r.method("shop/web/store.go", "Store", "LoadAll");
    r.class("old/store/store.go", "Store");
    r.method("old/store/store.go", "Store", "LoadAll");
    let serve = r.function("shop/web/server.go", "Serve");
    r.typed(&serve, "own", "Store", 9);
    r.typed(&serve, "other", "store.Store", 9);
    r.typed(&serve, "client", "net/http.Client", 9);
    assert_eq!(
        r.meaning(&serve, "own", "LoadAll"),
        ["static shop.web.store.Store.LoadAll"]
    );
    // Two folders are called `store`, and nothing says which of them it is.
    assert_eq!(r.meaning(&serve, "other", "LoadAll"), ["unresolved unresolved:LoadAll"]);
    r.import("shop/web/server.go", "example.com/shop/store", "", "store");
    assert_eq!(
        r.meaning(&serve, "other", "LoadAll"),
        ["static shop.store.load.Store.LoadAll"]
    );
    assert_eq!(r.meaning(&serve, "client", "LoadAll"), ["external"]);
    // A function without a receiver is one of the package.
    for path in ["shop/store/load.go", "shop/web/store.go"] {
        r.function(path, "Open");
    }
    assert_eq!(r.meaning(&serve, "", "Open"), ["static shop.web.store.Open"]);
    // One for each system, in files that are not built together.
    r.file("shop/web/store_linux.go", "shop");
    r.function("shop/web/store_linux.go", "Open");
    assert_eq!(r.meaning(&serve, "", "Open"), ["unresolved unresolved:Open"]);
}

#[test]
fn go_a_go_mod_says_which_folder_a_type_is_in() {
    let mut r = Repo::new();
    r.file("app/go.mod", "shop");
    r.import("app/go.mod", "example.com/app", "module", "");
    r.import("app/go.mod", "example.com/lib", "require", "v0.0.0");
    r.import("app/go.mod", "example.com/lib", "replace", "../vendor2/lib");
    r.file("vendor2/lib/go.mod", "shop");
    r.import("vendor2/lib/go.mod", "example.com/lib", "module", "");
    for path in ["lib/store/store.go", "vendor2/lib/store/store.go", "app/web/server.go"] {
        r.file(path, "shop");
    }
    // Both end in `lib/store`: the imports alone would not tell them apart.
    for path in ["lib/store/store.go", "vendor2/lib/store/store.go"] {
        r.class(path, "Store");
        r.method(path, "Store", "LoadAll");
    }
    let serve = r.function("app/web/server.go", "Serve");
    r.import("app/web/server.go", "example.com/lib/store", "", "store");
    r.typed(&serve, "s", "store.Store", 9);
    assert_eq!(
        r.meaning(&serve, "s", "LoadAll"),
        ["static vendor2.lib.store.store.Store.LoadAll"]
    );
}

#[test]
fn go_packages_fields_results_and_embedded_types() {
    let mut r = Repo::new();
    for path in ["shop/store/store.go", "shop/web/server.go", "shop/web/log.go"] {
        r.file(path, "shop");
    }
    let store = r.class("shop/store/store.go", "Store");
    r.class("shop/store/store.go", "Files");
    r.method("shop/store/store.go", "Files", "ReadOne");
    r.field(&store, "files", "Files");
    // `type Store struct { *Files }` has all that `Files` has.
    r.field(&store, "Files", "Files");
    let open = r.function("shop/store/store.go", "Open");
    r.returns(&open, "Store", "error");
    let server = r.class("shop/web/server.go", "Server");
    r.field(&server, "store", "store.Store");
    let serve = r.method("shop/web/server.go", "Server", "Serve");
    r.import("shop/web/server.go", "shop/store", "", "store");
    r.import("shop/web/server.go", "github.com/lib/log", "", "log");
    r.class("shop/web/log.go", "Log");
    r.method("shop/web/log.go", "Log", "Printed");
    r.typed(&serve, "s", "Server", 9);
    r.typed(&serve, "opened", "store.Open()", 9);
    let reads = ["static shop.store.store.Files.ReadOne"];
    assert_eq!(r.meaning(&serve, "s.store.files", "ReadOne"), reads);
    assert_eq!(r.meaning(&serve, "s.store", "ReadOne"), reads);
    assert_eq!(r.meaning(&serve, "opened", "ReadOne"), reads);
    assert_eq!(r.meaning(&serve, "store", "Open"), ["static shop.store.store.Open"]);
    // A package of a library, and one that is hidden by a variable.
    assert_eq!(r.meaning(&serve, "log", "Printed"), ["external"]);
    r.fact(&serve, fact::BOUND, "store", bound::VALUE, 9, true);
    assert_eq!(r.meaning(&serve, "store", "Open"), ["inferred shop.store.store.Open"]);
}

#[test]
fn go_an_interface_is_implemented_by_what_has_its_methods() {
    let mut r = Repo::new();
    r.file("shop/store.go", "shop");
    let loader = r.def("shop/store.go", "Loader", kind::INTERFACE);
    r.with_body(
        &loader,
        "type Loader interface {\n\tLoadOne(id int) error\n\tCloseIt()\n}",
    );
    r.class("shop/store.go", "Files");
    r.method("shop/store.go", "Files", "LoadOne");
    r.method("shop/store.go", "Files", "CloseIt");
    // It has one of the two, and so it is no `Loader`.
    r.class("shop/store.go", "Half");
    r.method("shop/store.go", "Half", "LoadOne");
    let main = r.function("shop/store.go", "main");
    r.typed(&main, "l", "Loader", 9);
    assert_eq!(r.meaning(&main, "l", "LoadOne"), ["inferred shop.store.Files.LoadOne"]);
    r.class("shop/store.go", "Cache");
    r.method("shop/store.go", "Cache", "LoadOne");
    r.method("shop/store.go", "Cache", "CloseIt");
    assert_eq!(r.meaning(&main, "l", "LoadOne"), ["unresolved unresolved:LoadOne"]);
}

#[test]
fn go_an_interface_can_have_more_methods_than_its_text_names() {
    let mut r = Repo::new();
    r.file("shop/store.go", "shop");
    let loader = r.def("shop/store.go", "Loader", kind::INTERFACE);
    r.class("shop/store.go", "Files");
    r.method("shop/store.go", "Files", "LoadOne");
    r.method("shop/store.go", "Files", "CloseIt");
    let main = r.function("shop/store.go", "main");
    r.typed(&main, "l", "Loader", 9);
    r.with_body(&loader, "type Loader interface {\n\tLoadOne(id int) error\n}");
    assert_eq!(r.meaning(&main, "l", "CloseIt"), ["external"]);
    // Those of another interface, and of a text that is cut.
    for text in ["\tCloser\n\tLoadOne(id int) error\n}", "\tLoadOne(id int) error\n\tClo"] {
        r.with_body(&loader, &format!("type Loader interface {{\n{text}"));
        assert_eq!(r.meaning(&main, "l", "CloseIt"), ["inferred shop.store.Files.CloseIt"]);
    }
}

/// Two namespaces with an `Orders`, and a method in a third one.
fn namespaces() -> (Repo, String) {
    let mut r = Repo::new();
    for (path, namespace) in [("Data/Orders.cs", "Shop.Data"), ("Old/Orders.cs", "Shop.Old")] {
        r.file(path, "shop");
        r.def(path, namespace, kind::MODULE);
        r.class(path, &format!("{namespace}.Orders"));
        r.method(path, &format!("{namespace}.Orders"), "FindAll");
    }
    r.file("Web/Page.cs", "shop");
    r.class("Web/Page.cs", "Shop.Web.Page");
    let show = r.method("Web/Page.cs", "Shop.Web.Page", "Show");
    r.typed(&show, "orders", "Orders", 9);
    (r, show)
}

#[test]
fn csharp_a_type_is_one_of_the_namespaces_its_file_uses() {
    let (mut r, show) = namespaces();
    assert_eq!(r.meaning(&show, "orders", "FindAll"), ["unresolved unresolved:FindAll"]);
    r.import("Web/Page.cs", "Shop.Data", "*", "*");
    assert_eq!(
        r.meaning(&show, "orders", "FindAll"),
        ["static Data.Orders.Shop.Data.Orders.FindAll"]
    );
    // The namespace around the code comes before what it uses.
    r.file("Web/Orders.cs", "shop");
    r.class("Web/Orders.cs", "Shop.Web.Orders");
    assert_eq!(r.meaning(&show, "orders", "FindAll"), ["external"]);
    // One for all files of a folder, and another name.
    let (mut r, show) = namespaces();
    r.file("Web/Usings.cs", "shop");
    r.import("Web/Usings.cs", "Shop.Old", "*", "global");
    assert_eq!(
        r.meaning(&show, "orders", "FindAll"),
        ["static Old.Orders.Shop.Old.Orders.FindAll"]
    );
    let (mut r, show) = namespaces();
    r.import("Web/Page.cs", "Shop.Old", "Orders", "Former");
    r.typed(&show, "former", "Former", 9);
    assert_eq!(
        r.meaning(&show, "former", "FindAll"),
        ["static Old.Orders.Shop.Old.Orders.FindAll"]
    );
}

#[test]
fn csharp_a_type_found_by_its_name_alone_is_a_guess() {
    let mut r = Repo::new();
    r.file("Data/Orders.cs", "shop");
    r.class("Data/Orders.cs", "Shop.Data.Orders");
    r.method("Data/Orders.cs", "Shop.Data.Orders", "FindAll");
    r.method("Data/Orders.cs", "Shop.Data.Orders", "CountAll");
    r.file("Web/Page.cs", "shop");
    r.class("Web/Page.cs", "Page");
    let show = r.method("Web/Page.cs", "Page", "Show");
    r.typed(&show, "orders", "Orders", 9);
    r.typed(&show, "other", "Lib.Orders", 9);
    assert_eq!(
        r.meaning(&show, "orders", "FindAll"),
        ["inferred Data.Orders.Shop.Data.Orders.FindAll"]
    );
    assert_eq!(r.meaning(&show, "other", "FindAll"), ["external"]);
}

#[test]
fn csharp_the_parts_of_a_class_and_what_is_added_to_it() {
    let mut r = Repo::new();
    for path in [
        "Data/Orders.cs",
        "Data/Orders.Find.cs",
        "Data/IOrders.cs",
        "Data/Added.cs",
    ] {
        r.file(path, "shop");
    }
    let one = r.class("Data/Orders.cs", "Shop.Orders");
    let two = r.class("Data/Orders.Find.cs", "Shop.Orders");
    r.signed(&one, "public partial class Orders : IOrders");
    r.signed(&two, "public partial class Orders");
    r.method("Data/Orders.Find.cs", "Shop.Orders", "FindAll");
    let save = r.method("Data/Orders.cs", "Shop.Orders", "SaveAll");
    let store = r.def("Data/IOrders.cs", "Shop.IOrders", kind::INTERFACE);
    r.method("Data/IOrders.cs", "Shop.IOrders", "FindAll");
    r.extends(&one, "IOrders");
    let added = r.method("Data/Added.cs", "Shop.Added", "Labelled");
    r.signed(&added, "public static string Labelled(this Orders orders)");
    assert_eq!(
        r.meaning(&save, "", "FindAll"),
        ["static Data.Orders.Find.Shop.Orders.FindAll"]
    );
    r.typed(&save, "orders", "IOrders", 9);
    r.typed(&save, "part", "Orders", 9);
    assert_eq!(
        r.meaning(&save, "orders", "FindAll"),
        [
            "static Data.IOrders.Shop.IOrders.FindAll",
            "inferred Data.Orders.Find.Shop.Orders.FindAll"
        ]
    );
    assert_eq!(
        r.meaning(&save, "part", "Labelled"),
        ["inferred Data.Added.Shop.Added.Labelled"]
    );
    // `class Orders : IOrders` says that it implements it.
    expect(&run(&r), EdgeType::Implements, &one, &store, "static", 0.90);
}

/// Python: two files with a `Store`, and one that imports the first.
fn stores() -> (Repo, String, String) {
    let mut r = Repo::new();
    for path in ["shop/store.py", "shop/old.py", "shop/app.py"] {
        r.file(path, "shop");
    }
    for path in ["shop/store.py", "shop/old.py"] {
        r.class(path, "Store");
        r.method(path, "Store", "load_all");
    }
    let opened = r.function("shop/store.py", "open_store");
    r.returns(&opened, "Store", "");
    let app = r.class("shop/app.py", "App");
    let main = r.method("shop/app.py", "App", "main");
    r.import("shop/app.py", ".store", "Store", "Store");
    (r, main, app)
}

#[test]
fn python_a_type_is_the_one_that_is_imported() {
    let (mut r, main, app) = stores();
    let loads = ["static shop.store.Store.load_all"];
    r.typed(&main, "store", "Store", 9);
    assert_eq!(r.meaning(&main, "store", "load_all"), loads);
    r.field(&app, "store", "Store");
    assert_eq!(r.meaning(&main, "self.store", "load_all"), loads);
    r.import("shop/app.py", ".store", "open_store", "open_store");
    r.typed(&main, "opened", "open_store()", 9);
    assert_eq!(r.meaning(&main, "opened", "load_all"), loads);
    assert_eq!(r.meaning(&main, "open_store()", "load_all"), loads);
    r.import("shop/app.py", "shop.old", "", "shop.old");
    r.typed(&main, "old", "shop.old.Store", 9);
    assert_eq!(r.meaning(&main, "old", "load_all"), ["static shop.old.Store.load_all"]);
    // A field that is set to two things has no type.
    r.field(&app, "store", "Cache");
    assert_eq!(
        r.meaning(&main, "self.store", "load_all"),
        ["unresolved unresolved:load_all"]
    );
}

#[test]
fn python_a_class_of_a_library_is_none_of_the_repository() {
    let mut r = Repo::new();
    r.file("shop/client.py", "shop");
    r.file("shop/app.py", "shop");
    r.class("shop/client.py", "Session");
    r.method("shop/client.py", "Session", "send_all");
    let main = r.function("shop/app.py", "main");
    r.import("shop/app.py", "requests", "Session", "Session");
    r.typed(&main, "session", "Session", 9);
    assert_eq!(r.meaning(&main, "session", "send_all"), ["external"]);
    // Without the fact, the name alone leads to the one there is.
    r.input.facts.clear();
    assert_eq!(
        r.meaning(&main, "session", "send_all"),
        ["inferred shop.client.Session.send_all"]
    );
}

#[test]
fn python_an_object_can_have_a_function_that_its_class_does_not_define() {
    let (mut r, main, _) = stores();
    r.typed(&main, "store", "Store", 9);
    assert_eq!(r.meaning(&main, "store", "publish_it"), ["external"]);
    // `publish_it: Callable` in the class: which function it holds is not said.
    r.file("shop/events.py", "shop");
    r.function("shop/events.py", "publish_it");
    assert_eq!(r.meaning(&main, "store", "publish_it"), ["external"]);
    r.function("shop/store.py", "publish_it");
    assert_eq!(
        r.meaning(&main, "store", "publish_it"),
        ["unresolved unresolved:publish_it"]
    );
}

#[test]
fn typescript_interfaces_aliases_and_fields() {
    let mut r = Repo::new();
    for path in ["web/store.ts", "web/files.ts", "web/app.ts"] {
        r.file(path, "web");
    }
    r.def("web/store.ts", "Store", kind::INTERFACE);
    r.method("web/store.ts", "Store", "loadAll");
    let alias = r.def("web/store.ts", "Kept", kind::TYPE);
    r.with_body(&alias, "export type Kept = Store;");
    let files = r.class("web/files.ts", "Files");
    r.method("web/files.ts", "Files", "loadAll");
    r.import("web/files.ts", "./store", "Store", "Store");
    r.fact(&files, fact::IMPLEMENTS, "Store", "", 1, true);
    let app = r.class("web/app.ts", "App");
    let main = r.method("web/app.ts", "App", "main");
    r.import("web/app.ts", "./store", "Store", "Store");
    r.import("web/app.ts", "./store", "Kept", "Kept");
    r.import("web/app.ts", "lib", "Cache", "Cache");
    r.field(&app, "store", "Store");
    r.field(&app, "cache", "Cache");
    r.typed(&main, "kept", "Kept", 9);
    let both = ["static web.store.Store.loadAll", "inferred web.files.Files.loadAll"];
    assert_eq!(r.meaning(&main, "this.store", "loadAll"), both);
    assert_eq!(r.meaning(&main, "kept", "loadAll"), both);
    assert_eq!(r.meaning(&main, "this.cache", "loadAll"), ["external"]);
    // A cast to `any` says nothing, and one to a type does.
    assert_eq!(r.meaning(&main, "(this.store as any)", "loadAll"), both);
    assert_eq!(r.meaning(&main, "(this.cache as unknown as Store)", "loadAll"), both);
    // A package that is called like a folder can be one of the workspace.
    r.file("lib/index.ts", "web");
    assert_eq!(
        r.meaning(&main, "this.cache", "loadAll"),
        ["inferred web.files.Files.loadAll"]
    );
    // And so can one that a `package.json` gives its name.
    r.input.files.retain(|f| f.path != "lib/index.ts");
    r.file("sdk/package.json", "web");
    assert_eq!(r.meaning(&main, "this.cache", "loadAll"), ["external"]);
    r.setting("sdk/package.json", modules::PACKAGE, "", &["lib"]);
    assert_eq!(
        r.meaning(&main, "this.cache", "loadAll"),
        ["inferred web.files.Files.loadAll"]
    );
    // `(typeof store)["kept"]` stands for something that is not read.
    r.with_body(&alias, "export type Kept = Pick<typeof store, 'x'>[number];");
    assert_eq!(
        r.meaning(&main, "kept", "loadAll"),
        ["inferred web.files.Files.loadAll"]
    );
}

#[test]
fn rust_types_results_and_impl_blocks() {
    let mut r = Repo::new();
    for path in ["shop/src/store.rs", "shop/src/store/load.rs", "shop/src/app.rs"] {
        r.file(path, "shop");
    }
    r.class("shop/src/store.rs", "Store");
    let open = r.method("shop/src/store.rs", "Store", "open_it");
    r.returns(&open, "Self", "Result");
    // `impl Store` in another file of the crate.
    let more = r.class("shop/src/store/load.rs", "Store");
    r.signed(&more, "impl Store");
    r.import("shop/src/store/load.rs", "crate::store", "Store", "Store");
    r.method("shop/src/store/load.rs", "Store", "load_all");
    let app = r.class("shop/src/app.rs", "App");
    r.field(&app, "store", "Store");
    let main = r.method("shop/src/app.rs", "App", "main");
    // One type of that name is there: a guess.
    let loads = ["inferred shop.src.store.load.Store.load_all"];
    r.typed(&main, "store", "Store", 9);
    assert_eq!(r.meaning(&main, "store", "load_all"), loads);
    assert_eq!(r.meaning(&main, "self.store", "load_all"), loads);
    assert_eq!(r.meaning(&main, "self.store.clone()", "load_all"), loads);
    assert_eq!(r.meaning(&main, "Store::open_it()?", "load_all"), loads);
    assert_eq!(r.meaning(&main, "Store::open_it().unwrap()", "load_all"), loads);
    // The whole way to it is written.
    r.typed(&main, "other", "crate::store::Store", 9);
    assert_eq!(
        r.meaning(&main, "other", "load_all"),
        ["static shop.src.store.load.Store.load_all"]
    );
    // Two of that name: it is not said which.
    r.file("shop/src/old.rs", "shop");
    r.class("shop/src/old.rs", "Store");
    r.method("shop/src/old.rs", "Store", "load_all");
    assert_eq!(
        r.meaning(&main, "store", "load_all"),
        [format!("unresolved {}", unresolved_id("load_all"))]
    );
}

#[test]
fn rust_a_trait_is_called_through_what_implements_it() {
    let mut r = Repo::new();
    r.file("src/lib.rs", "shop");
    let keeps = r.def("src/lib.rs", "Keeps", kind::INTERFACE);
    r.with_body(&keeps, "pub trait Keeps {\n    fn keep_it(&self);\n}");
    for class in ["Files", "Cache", "Other"] {
        r.class("src/lib.rs", class);
        r.method("src/lib.rs", class, "keep_it");
    }
    let main = r.function("src/lib.rs", "main");
    r.typed(&main, "k", "Keeps", 9);
    // Nothing of the repository is written to have it.
    assert_eq!(r.meaning(&main, "k", "keep_it"), ["external"]);
    let files = r.id("src.lib.Files");
    r.fact(&files, fact::IMPLEMENTS, "Keeps", "", 1, true);
    assert_eq!(r.meaning(&main, "k", "keep_it"), ["inferred src.lib.Files.keep_it"]);
    let cache = r.id("src.lib.Cache");
    r.fact(&cache, fact::IMPLEMENTS, "Keeps", "", 1, true);
    assert_eq!(r.meaning(&main, "k", "keep_it"), ["unresolved unresolved:keep_it"]);
}

/// Two crates that each have a `Store`, and one that uses them. `Cargo.toml` says how
/// they are called, which is not the name of their folders.
fn crates() -> (Repo, String) {
    let mut r = Repo::new();
    for (folder, name) in [("core", "shop-core"), ("old", "shop-old"), ("app", "shop-app")] {
        let manifest = format!("{folder}/Cargo.toml");
        r.file(&manifest, "shop");
        let package = r.def(&manifest, "package", kind::SECTION);
        r.with_body(&package, &format!("[package]\nname = \"{name}\"\n"));
    }
    for path in ["core/src/store.rs", "old/src/store.rs"] {
        r.file(path, "shop");
        r.class(path, "Store");
        r.method(path, "Store", "load_all");
    }
    r.method("old/src/store.rs", "Store", "old_rows");
    r.file("app/src/main.rs", "shop");
    let main = r.function("app/src/main.rs", "main");
    (r, main)
}

#[test]
fn rust_a_path_starts_with_the_name_of_a_crate() {
    for (path, want) in [
        ("shop_core::store::Store", "static core.src.store.Store.load_all"),
        ("shop_old::store::Store", "static old.src.store.Store.load_all"),
        // Not where the crate has it, and no `pub use` says that it is handed on.
        ("shop_core::Store", "inferred core.src.store.Store.load_all"),
        // The name of a folder is none of a crate.
        ("core::store::Store", "external"),
        ("redis::Store", "external"),
    ] {
        let (mut r, main) = crates();
        r.typed(&main, "store", path, 9);
        assert_eq!(r.meaning(&main, "store", "load_all"), [want], "{path}");
    }
    // `crate` is the one the code is in, which has no `Store`.
    let (mut r, main) = crates();
    r.typed(&main, "store", "crate::store::Store", 9);
    assert_eq!(
        r.meaning(&main, "store", "load_all"),
        ["unresolved unresolved:load_all"]
    );
}

#[test]
fn rust_a_type_has_no_method_of_another_one_of_its_name() {
    let (mut r, main) = crates();
    r.typed(&main, "store", "shop_core::store::Store", 9);
    assert_eq!(r.meaning(&main, "store", "old_rows"), ["external"]);
    // A trait of the app gives a method to the `Store` of another crate.
    let given = r.class("app/src/main.rs", "Store");
    r.signed(&given, "impl Shows for Store");
    r.method("app/src/main.rs", "Store", "show_it");
    assert_eq!(
        r.meaning(&main, "store", "show_it"),
        ["inferred app.src.main.Store.show_it"]
    );
    // The file says of which one that block is.
    r.import("app/src/main.rs", "shop_core::store", "Store", "Store");
    assert_eq!(
        r.meaning(&main, "store", "show_it"),
        ["static app.src.main.Store.show_it"]
    );
    r.typed(&main, "past", "shop_old::store::Store", 9);
    assert_eq!(r.meaning(&main, "past", "show_it"), ["external"]);
}

#[test]
fn rust_what_is_around_a_value_has_no_methods_of_it() {
    let (mut r, main) = crates();
    let shop = r.class("core/src/store.rs", "Shop");
    r.field(&shop, "locked", "Mutex<Option<Store>>");
    r.typed(&main, "shop", "shop_core::store::Shop", 9);
    let loads = ["static core.src.store.Store.load_all"];
    for (receiver, want) in [
        ("shop.locked", ["external"]),
        ("shop.locked.lock()", ["external"]),
        ("shop.locked.lock().unwrap().unwrap()", loads),
        ("shop.locked.lock().await.as_ref().unwrap()", loads),
        ("shop.locked.lock().await.as_mut()?", loads),
    ] {
        assert_eq!(r.meaning(&main, receiver, "load_all"), want, "{receiver}");
    }
}

#[test]
fn typescript_this_is_not_the_class_where_it_is_bound_again() {
    let mut r = Repo::new();
    r.file("web/app.ts", "web");
    r.class("web/app.ts", "App");
    r.method("web/app.ts", "App", "loadAll");
    let main = r.method("web/app.ts", "App", "main");
    assert_eq!(r.meaning(&main, "self", "loadAll"), ["static web.app.App.loadAll"]);
    r.fact(&main, fact::BOUND, "this", bound::VALUE, 9, true);
    assert_eq!(r.meaning(&main, "self", "loadAll"), ["inferred web.app.App.loadAll"]);
}

#[test]
fn csharp_a_method_is_added_to_one_type_and_what_is_below_it() {
    let mut r = Repo::new();
    for path in ["Data/Orders.cs", "Web/Page.cs"] {
        r.file(path, "shop");
    }
    r.def("Data/Orders.cs", "IOrders", kind::INTERFACE);
    for class in ["Orders", "Stock", "Added"] {
        r.class("Data/Orders.cs", class);
    }
    let orders = r.id("Data.Orders.Orders");
    r.fact(&orders, fact::IMPLEMENTS, "IOrders", "", 1, true);
    let added = r.method("Data/Orders.cs", "Added", "CountAll");
    r.signed(&added, "public static int CountAll(this IOrders orders)");
    r.class("Web/Page.cs", "Page");
    let run = r.method("Web/Page.cs", "Page", "Run");
    let counts = ["inferred Data.Orders.Added.CountAll"];
    for (ty, want) in [
        ("IOrders", counts),
        ("Orders", counts),
        ("Stock", ["external"]),
        ("Cache", ["external"]),
    ] {
        r.input.facts.retain(|f| f.kind != fact::TYPED);
        r.typed(&run, "it", ty, 9);
        assert_eq!(r.meaning(&run, "it", "CountAll"), want, "{ty}");
    }
}

#[test]
fn rust_what_makes_a_type_from_another_can_be_in_any_crate() {
    let (mut r, main) = crates();
    let core = "static core.src.store.Store.from";
    r.method("core/src/store.rs", "Store", "from");
    r.typed(&main, "Store", "shop_core::store::Store", 9);
    assert_eq!(r.meaning(&main, "Store", "from"), [core]);
    // One more beside the call, which the argument would have to tell apart.
    let given = r.class("app/src/main.rs", "Store");
    r.signed(&given, "impl From<Page> for Store");
    r.method("app/src/main.rs", "Store", "from");
    assert_eq!(r.meaning(&main, "Store", "from"), ["inferred app.src.main.Store.from"]);
    // The file can call the type in another way.
    let (mut r, main) = crates();
    r.method("core/src/store.rs", "Store", "from");
    let given = r.class("app/src/main.rs", "CoreStore");
    r.signed(&given, "impl From<Page> for CoreStore");
    r.method("app/src/main.rs", "CoreStore", "from");
    r.typed(&main, "CoreStore", "shop_core::store::Store", 9);
    assert_eq!(
        r.meaning(&main, "CoreStore", "from"),
        ["inferred app.src.main.CoreStore.from"]
    );
    // The other crate has a `Store` of its own, which this is not.
    let (mut r, main) = crates();
    r.method("core/src/store.rs", "Store", "from");
    r.method("old/src/store.rs", "Store", "from");
    r.typed(&main, "Store", "shop_core::store::Store", 9);
    assert_eq!(r.meaning(&main, "Store", "from"), [core]);
}

#[test]
fn rust_a_type_of_the_library_is_made_by_the_library() {
    let (mut r, main) = crates();
    let given = r.class("core/src/store.rs", "PathBuf");
    r.signed(&given, "impl From<Store> for PathBuf");
    r.method("core/src/store.rs", "PathBuf", "from");
    assert_eq!(r.meaning(&main, "PathBuf", "from"), ["external"]);
    // Also beside the block.
    let open = r.function("core/src/store.rs", "open");
    assert_eq!(r.meaning(&open, "PathBuf", "from"), ["external"]);
    // And a type of another library, which the file imports.
    let given = r.class("core/src/store.rs", "Span");
    r.signed(&given, "impl From<Store> for Span");
    r.method("core/src/store.rs", "Span", "from");
    r.method("core/src/store.rs", "Span", "of_store");
    r.typed(&main, "Span", "ratatui::text::Span", 9);
    assert_eq!(r.meaning(&main, "Span", "from"), ["external"]);
    assert_eq!(
        r.meaning(&main, "Span", "of_store"),
        ["inferred core.src.store.Span.of_store"]
    );
    // The repository has a type that is called so.
    let (mut r, main) = crates();
    r.file("core/src/paths.rs", "shop");
    let own = r.class("core/src/paths.rs", "PathBuf");
    r.signed(&own, "pub struct PathBuf");
    r.method("core/src/paths.rs", "PathBuf", "from");
    r.typed(&main, "PathBuf", "shop_core::paths::PathBuf", 9);
    assert_eq!(
        r.meaning(&main, "PathBuf", "from"),
        ["static core.src.paths.PathBuf.from"]
    );
}

#[test]
fn rust_a_method_of_the_type_comes_before_the_one_of_a_trait() {
    let (mut r, main) = crates();
    r.typed(&main, "store", "shop_core::store::Store", 9);
    let add = |r: &mut Repo, path: &str, signature: &str| {
        r.file(path, "shop");
        let block = r.class(path, "Store");
        r.signed(&block, signature);
        r.method(path, "Store", "post_it");
        r.import(path, "crate::store", "Store", "Store");
    };
    add(&mut r, "core/src/one.rs", "impl Posts for Store");
    assert_eq!(
        r.meaning(&main, "store", "post_it"),
        ["static core.src.one.Store.post_it"]
    );
    // Two traits have it.
    add(&mut r, "core/src/two.rs", "impl Sends for Store");
    assert_eq!(r.meaning(&main, "store", "post_it"), ["unresolved unresolved:post_it"]);
    add(&mut r, "core/src/own.rs", "impl Store");
    assert_eq!(
        r.meaning(&main, "store", "post_it"),
        ["static core.src.own.Store.post_it"]
    );
}

/// `src/api.ts` with a class `Orders` and the constant `orders`, which is one, and a
/// function `run` of `src/page.ts` that calls it. `Users` has the same method.
fn shared() -> (Repo, String, String) {
    let mut r = Repo::new();
    for path in ["src/api.ts", "src/users.ts", "src/page.ts", "src/index.ts"] {
        r.file(path, "");
    }
    for (path, class) in [("src/api.ts", "Orders"), ("src/users.ts", "Users")] {
        r.class(path, class);
        r.method(path, class, "listAll");
    }
    let api = r.id_of_module("src/api.ts");
    r.field(&api, "orders", "Orders");
    let run = r.function("src/page.ts", "run");
    (r, api, run)
}

#[test]
fn script_a_constant_of_another_file_has_its_type() {
    let (mut r, api, run) = shared();
    let called = ["static src.api.Orders.listAll"];
    assert_eq!(
        r.meaning(&run, "orders", "listAll"),
        ["unresolved unresolved:listAll"],
        "nothing is imported"
    );
    let mut named = shared().0;
    named.import("src/page.ts", "./api", "orders", "all");
    assert_eq!(named.meaning(&run, "all", "listAll"), called);
    // Through a file that hands it on, under another name, and through one that hands on all.
    for (name, by) in [("orders", "orders"), ("orders", "made"), ("*", "")] {
        let mut handed = shared().0;
        handed.import("src/index.ts", "./api", name, by);
        let taken = if by.is_empty() { "orders" } else { by };
        handed.import("src/page.ts", "./index", taken, "orders");
        assert_eq!(handed.meaning(&run, "orders", "listAll"), called, "{name} as {by}");
    }
    // Two things of one name say nothing.
    r.import("src/page.ts", "./api", "orders", "orders");
    r.field(&api, "orders", "Users");
    assert_eq!(r.meaning(&run, "orders", "listAll"), ["unresolved unresolved:listAll"]);
}

#[test]
fn script_a_constant_is_as_sure_as_the_way_to_its_file() {
    let (mut r, _, run) = shared();
    r.setting("tsconfig.json", modules::PATH, "@/*", &["./src/*"]);
    // The settings below say nothing of `@/`, which the compiler then does not know.
    r.setting("src/tsconfig.json", modules::BASE, "", &["."]);
    r.import("src/page.ts", "@/api", "orders", "orders");
    r.import("src/page.ts", "@/api", "*", "api");
    let likely = ["inferred src.api.Orders.listAll"];
    assert_eq!(r.meaning(&run, "orders", "listAll"), likely);
    assert_eq!(r.meaning(&run, "api.orders", "listAll"), likely);
}

#[test]
fn script_export_all_hands_on_no_default() {
    let (mut r, api, run) = shared();
    r.field(&api, "default", "Orders");
    r.import("src/index.ts", "./api", "*", "");
    r.import("src/page.ts", "./index", "default", "made");
    assert_eq!(r.meaning(&run, "made", "listAll"), ["unresolved unresolved:listAll"]);
    r.import("src/index.ts", "./api", "default", "default");
    assert_eq!(r.meaning(&run, "made", "listAll"), ["static src.api.Orders.listAll"]);
}

#[test]
fn script_an_object_has_the_functions_that_stand_in_it() {
    let (mut r, api, run) = shared();
    r.def("src/api.ts", "api.listAll", kind::FUNCTION);
    r.def("src/api.ts", "api.deep.listAll", kind::FUNCTION);
    r.function("src/users.ts", "loadAll");
    r.import("src/api.ts", "./users", "loadAll", "loadAll");
    for (name, ty) in [
        ("api", "{api}Lists"),
        ("api.deep", "{api.deep}"),
        ("api.load", "=loadAll"),
        ("api.made", "Orders"),
        ("api.lost", "=lost"),
    ] {
        r.field(&api, name, ty);
    }
    r.def("src/api.ts", "Lists", kind::INTERFACE);
    r.def("src/api.ts", "Lists.countAll", kind::METHOD);
    r.import("src/page.ts", "./api", "api", "api");
    for (receiver, name, found) in [
        ("api", "listAll", "static src.api.api.listAll"),
        ("api.deep", "listAll", "static src.api.api.deep.listAll"),
        ("api", "load", "static src.users.loadAll"),
        ("api.made", "listAll", "static src.api.Orders.listAll"),
        // Not in the object, but in the type that is written for it.
        ("api", "countAll", "static src.api.Lists.countAll"),
        ("api.lost", "listAll", "unresolved unresolved:listAll"),
        ("api.other", "listAll", "unresolved unresolved:listAll"),
    ] {
        assert_eq!(r.meaning(&run, receiver, name), [found], "{receiver}.{name}");
    }
}

/// `useCart` of `src/api.ts` with a function `listAll` in it, and `return { listAll, load,
/// orders }`. `load` is imported there.
fn hook() -> (Repo, String, String) {
    let (mut r, api, run) = shared();
    let hook = r.function("src/api.ts", "useCart");
    r.returns(&hook, "{useCart()}", "");
    r.def("src/api.ts", "useCart.listAll", kind::FUNCTION);
    r.def("src/api.ts", "useCart.countAll", kind::FUNCTION);
    r.function("src/users.ts", "loadAll");
    r.import("src/api.ts", "./users", "loadAll", "load");
    for (name, ty) in [
        ("listAll", "=useCart.listAll"),
        ("load", "=load"),
        ("orders", "Orders"),
        ("lost", "=useCart.lost"),
    ] {
        r.field(&api, &format!("useCart().{name}"), ty);
    }
    (r, api, run)
}

#[test]
fn script_a_variable_holds_a_function_that_is_handed_back() {
    let (mut r, _, run) = hook();
    r.import("src/page.ts", "./api", "useCart", "useCart");
    for (variable, place) in [
        ("listAll", "useCart().listAll"),
        ("all", "useCart().listAll"),
        ("load", "useCart().load"),
        ("every", "useCart().orders.listAll"),
        // Not in what is handed back, or no function.
        ("countAll", "useCart().countAll"),
        ("lost", "useCart().lost"),
        ("orders", "useCart().orders"),
    ] {
        r.typed(&run, &format!("{variable}()"), place, 9);
    }
    for (receiver, name, found) in [
        ("", "listAll", "static src.api.useCart.listAll"),
        ("", "all", "static src.api.useCart.listAll"),
        ("", "load", "static src.users.loadAll"),
        ("", "every", "static src.api.Orders.listAll"),
        ("", "countAll", "inferred src.api.useCart.countAll"),
        ("", "lost", "external"),
        ("", "orders", "external"),
        ("useCart()", "listAll", "static src.api.useCart.listAll"),
        ("useCart().orders", "listAll", "static src.api.Orders.listAll"),
    ] {
        assert_eq!(r.meaning(&run, receiver, name), [found], "{receiver}.{name}");
    }
}

#[test]
fn script_a_variable_that_is_called_is_none_that_something_is_called_on() {
    let (mut r, _, run) = hook();
    r.import("src/page.ts", "./api", "*", "api");
    // `orders.listAll(orders())` with an `orders: api.Orders`.
    r.typed(&run, "orders", "api.Orders", 9);
    assert_eq!(r.meaning(&run, "orders", "listAll"), ["static src.api.Orders.listAll"]);
    assert_eq!(r.meaning(&run, "", "orders"), ["external"]);
}

#[test]
fn script_a_function_that_is_handed_back_is_as_sure_as_the_way_to_it() {
    let (mut r, _, run) = hook();
    r.setting("tsconfig.json", modules::PATH, "@/*", &["./src/*"]);
    r.setting("src/tsconfig.json", modules::BASE, "", &["."]);
    r.import("src/page.ts", "@/api", "useCart", "useCart");
    r.typed(&run, "all()", "useCart().listAll", 9);
    assert_eq!(r.meaning(&run, "", "all"), ["inferred src.api.useCart.listAll"]);
    assert_eq!(
        r.meaning(&run, "useCart()", "listAll"),
        ["inferred src.api.useCart.listAll"]
    );
}

#[test]
fn script_functions_that_hand_back_each_other_end() {
    let (mut r, api, run) = shared();
    let index = r.id_of_module("src/index.ts");
    // `const { load } = useB(); return { load };`, and the same the other way round.
    for (module, path, name, other) in [
        (&api, "src/api.ts", "useA", "useB"),
        (&index, "src/index.ts", "useB", "useA"),
    ] {
        let hook = r.function(path, name);
        r.returns(&hook, &format!("{{{name}()}}"), "");
        r.field(module, &format!("{name}().load"), &format!("{other}().load"));
    }
    r.import("src/api.ts", "./index", "useB", "useB");
    r.import("src/index.ts", "./api", "useA", "useA");
    r.import("src/page.ts", "./api", "useA", "useA");
    r.typed(&run, "load()", "useA().load", 9);
    assert_eq!(r.meaning(&run, "", "load"), ["external"]);
    assert_eq!(
        r.meaning(&run, "useA().load", "listAll"),
        ["unresolved unresolved:listAll"]
    );
}

#[test]
fn script_modules_that_lead_to_each_other_end() {
    let (mut r, api, run) = shared();
    let index = r.id_of_module("src/index.ts");
    // `import * as b from "./b"` and `export default b`, and the same the other way round.
    r.import("src/index.ts", "./api", "*", "other");
    r.import("src/api.ts", "./index", "*", "other");
    r.field(&index, "default", "=other");
    r.field(&api, "default", "=other");
    r.import("src/index.ts", "./api", "made", "made");
    r.import("src/api.ts", "./index", "made", "made");
    r.import("src/page.ts", "./index", "*", "all");
    r.import("src/page.ts", "./index", "default", "one");
    r.import("src/page.ts", "./index", "made", "made");
    for receiver in [
        "all",
        "one",
        "made",
        "all.default.default",
        "one.default.made",
        "one.made",
    ] {
        assert_eq!(
            r.meaning(&run, receiver, "listAll"),
            ["unresolved unresolved:listAll"],
            "{receiver}"
        );
    }
}

#[test]
fn python_a_name_of_another_module_has_its_type() {
    let mut r = Repo::new();
    for path in ["app/services.py", "app/users.py", "app/page.py", "app/__init__.py"] {
        r.file(path, "");
    }
    for (path, class) in [("app/services.py", "Orders"), ("app/users.py", "Users")] {
        r.class(path, class);
        r.method(path, class, "list_all");
    }
    let services = r.id_of_module("app/services.py");
    r.field(&services, "orders", "Orders");
    let run = r.function("app/page.py", "run");
    r.import("app/page.py", "app.services", "orders", "orders");
    r.import("app/page.py", "app", "services", "services");
    r.import("app/__init__.py", "app.services", "orders", "made");
    r.import("app/page.py", "app", "made", "made");
    for receiver in ["orders", "services.orders", "made"] {
        assert_eq!(
            r.meaning(&run, receiver, "list_all"),
            ["static app.services.Orders.list_all"],
            "{receiver}"
        );
    }
}
