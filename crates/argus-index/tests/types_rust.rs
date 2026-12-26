//! The types Rust writes, as facts for the resolver.

mod types;

use argus_core::fact;
use types::{facts, fields, receivers, returns};

const NOTHING: [&str; 0] = [];

#[test]
fn the_type_of_a_parameter() {
    let src = r#"
use crate::store::Store;
use std::sync::Arc;

pub struct Cart;

fn f(a: Store, b: &Store, c: &mut Cart, d: Arc<Store>, e: Box<dyn Reader + Send>, g: impl Reader, h: &'static Cart, mut i: shop::Store, j: Option<&Cart>) {
    a.load();
    b.load();
    c.add();
    d.load();
    e.read();
    g.read();
    h.add();
    i.load();
    j.unwrap().add();
    j?.add();
    j.map(x);
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:8 a = crate::store::Store",
            "f:9 b = crate::store::Store",
            "f:10 c = Cart",
            "f:11 d = crate::store::Store",
            "f:12 e = Reader",
            "f:13 g = Reader",
            "f:14 h = Cart",
            "f:15 i = Store from shop::Store",
            "f:16 j = Cart",
            "f:17 j = Cart",
        ]
    );
}

#[test]
fn what_says_no_class_is_left_out() {
    let src = r#"
use std::collections::HashMap;
use std::fmt::Display;

struct T;
fn f<T, D: Display + Clone, F: Fn(&Store)>(a: T, b: &str, c: String, d: Vec<Store>, e: HashMap<String, Store>, g: D, h: F, i: &dyn Fn(), j: u32, k: (Store, u8), l: [Store; 2], m: &[Store]) {
    a.load(); b.load(); c.load(); d.load(); e.load(); g.load(); h.load(); i.load(); j.load(); k.load(); l.load(); m.load();
    let n = 1;
    n.load();
    let o = |p| p.load();
    o.load();
    for q in other() { q.load(); }
}
"#;
    assert_eq!(receivers("src/a.rs", src), NOTHING);
}

#[test]
fn a_type_parameter_is_the_trait_it_is_bound_to() {
    let src = r#"
pub trait Reader { fn read(&self) -> Order; }
pub struct Order;
pub struct Copier<R: Reader + Send + 'static, W> where W: Writer { from: R, to: W }
impl<R, W> Copier<R, W> where R: Reader + Send, W: Writer {
    fn run<C: Clock>(&self, reader: R, clock: &C, both: impl Reader + Writer) {
        reader.read();
        clock.now();
        both.read();
        let order = reader.read();
        order.ship();
    }
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "run:7 reader = Reader",
            "run:8 clock = Clock",
            "run:10 reader = Reader",
            "run:11 order = Order"
        ]
    );
    assert_eq!(
        fields("src/a.rs", src),
        ["Copier:4 from = Reader", "Copier:4 to = Writer"]
    );
}

#[test]
fn an_object_that_is_made() {
    let src = r#"
use crate::store::{self, open, Store};
use std::sync::{Arc, Mutex};

pub struct Cart { size: usize }
impl Cart {
    pub fn new() -> Self { Cart { size: 0 } }
    pub fn load() -> Result<Self, Error> { Ok(Self::new()) }
    pub fn find(&self) -> Option<Arc<Cart>> { None }
    pub fn all() -> Vec<Cart> { vec![] }
}
fn make() -> Cart { Cart::new() }

async fn f() -> Result<()> {
    let a = Cart { size: 1 };
    a.add();
    let b = Cart::new();
    b.add();
    let c = Cart::load()?;
    c.add();
    let d = Cart::load().unwrap();
    d.add();
    let e = c.find().expect("one");
    e.add();
    let g = make();
    g.add();
    let h = Store::open(1)?;
    h.read();
    let i = Store::open(1).await?;
    i.read();
    let j = open(1)?;
    j.read();
    let k = store::open(1)?;
    k.read();
    let l = Arc::new(Mutex::new(Cart::new()));
    l.lock().unwrap().add();
    let m = l.lock().unwrap();
    m.add();
    let n = Arc::clone(&l);
    n.lock().unwrap().add();
    let o: Cart = find();
    o.add();
    let p = find() as Cart;
    p.add();
    let q = crate::Cart::other();
    q.add();
    let r = Cart::load();
    r.add();
    let s = Cart::all();
    s.add();
    let t = h.files().first(1)?;
    t.read();
    Ok(())
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:16 a = Cart",
            "f:18 b = Cart",
            "f:20 c = Cart",
            "f:22 d = Cart",
            "f:23 c = Cart",
            "f:24 e = Cart",
            "f:26 g = Cart",
            "f:27 Store = crate::store::Store",
            "f:28 h = crate::store::Store::open()",
            "f:29 Store = crate::store::Store",
            "f:30 i = crate::store::Store::open()",
            "f:32 j = crate::store::open()",
            "f:34 k = crate::store::open()",
            "f:36 l = Cart",
            "f:38 m = Cart",
            "f:40 n = Cart",
            "f:42 o = Cart",
            "f:44 p = Cart",
            "f:46 q = crate::Cart::other()",
            "f:51 h = crate::store::Store::open()",
            "f:52 t = crate::store::Store::open().files().first()",
        ]
    );
}

#[test]
fn a_name_has_the_type_of_the_last_let() {
    let src = r#"
pub struct Store;
pub struct Cache;

fn f(store: Store) {
    store.load();
    let store = store.other;
    store.load();
    {
        let store = Cache;
        store.load();
        let store = Cache {};
        store.load();
    }
    let store = Store {};
    let store = store;
    store.load();
    let again = |store| store.load();
    let typed = |store: &Cache| store.load();
    fn inner() { store.load(); }
    let store = if x { Store {} } else { Cache {} };
    store.load();
    let store = if x { Store {} } else { return };
    store.load();
    let (store, n) = (Cache {}, 1);
    store.load();
    let late;
    late = Store {};
    late.load();
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:6 store = Store",
            "f:13 store = Cache",
            "f:17 store = Store",
            "f:19 store = Cache",
            "f:24 store = Store",
            "f:26 store = Cache",
        ]
    );
}

#[test]
fn two_meanings_on_one_line_are_none() {
    let src = r#"
pub struct Store;
fn f(store: &Store) { store.load(); all.map(|store| store.load()); }
fn g(store: &Store) { store.load(); all.map(|other| store.load()); }
"#;
    assert_eq!(receivers("src/a.rs", src), ["g:4 store = Store"]);
}

#[test]
fn patterns_take_the_value_out() {
    let src = r#"
pub struct Store { cache: Cache, number: u8 }
pub struct Cache;
pub struct Id(Store, Cache);
pub enum Shape { Round(Cache), Named { store: Store, size: u8 }, Both(Cache, Store), Empty }

fn f(shape: Shape, found: Option<Store>, read: Result<Store, Cache>, id: Id, whole: Store) {
    if let Some(a) = &found { a.load(); }
    let Ok(b) = read else { return };
    b.load();
    match shape {
        Shape::Round(c) => c.warm(),
        Shape::Named { store, size } => store.load(),
        Shape::Both(d, e) if d.warm() => e.load(),
        Shape::Empty => {}
    }
    match found {
        Some(g) if g.load() => {}
        other => other.load(),
    }
    while let Some(h) = found.as_ref() { h.load(); }
    let Store { cache, number } = whole;
    cache.warm();
    number.warm();
    let Id(i, j) = id;
    i.load();
    j.warm();
    let k = match read { Ok(store) => store, Err(e) => return e.show() };
    k.load();
    let l = found.as_ref().unwrap();
    l.load();
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:8 a = Store",
            "f:10 b = Store",
            "f:12 c = Cache",
            "f:13 store = Store",
            "f:14 d = Cache",
            "f:14 e = Store",
            "f:18 g = Store",
            "f:21 h = Store",
            "f:23 cache = Cache",
            "f:26 i = Store",
            "f:27 j = Cache",
            "f:29 k = Store",
            "f:31 l = Store",
        ]
    );
}

#[test]
fn loops_go_over_the_objects_of_a_list() {
    let src = r#"
use std::collections::HashMap;
pub struct Store;
fn f(all: Vec<Store>, more: &[Arc<Store>], by_name: HashMap<String, Store>, some: impl Iterator<Item = Store>) {
    for a in &all { a.load(); }
    for (i, b) in all.iter().enumerate() { b.load(); i.load(); }
    for c in more { c.load(); }
    for d in by_name.values() { d.load(); }
    for (name, e) in &by_name { e.load(); name.load(); }
    for g in some { g.load(); }
    let h = all.first().unwrap();
    h.load();
    let i = &all[0];
    i.load();
    let j = &all[1..];
    j.load();
    if let Some(k) = by_name.get("a") { k.load(); }
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:5 a = Store",
            "f:6 b = Store",
            "f:7 c = Store",
            "f:8 d = Store",
            "f:9 e = Store",
            "f:10 g = Store",
            "f:12 h = Store",
            "f:14 i = Store",
            "f:17 k = Store",
        ]
    );
}

#[test]
fn the_fields_of_a_struct() {
    let src = r#"
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use shop_core::{Cache, Order};

type Shared = Arc<Store>;

pub struct Service<'a> {
    pub store: Arc<Store>,
    cache: &'a Cache,
    order: Option<Order>,
    locked: Arc<Mutex<Store>>,
    all: Vec<Store>,
    name: String,
    size: usize,
    command: Command,
    shared: Shared,
    run: Box<dyn Fn(Store)>,
    next: Option<Box<Service<'a>>>,
}
struct Id(Cache, u8);
enum Shape { Round(Cache) }

impl Service<'_> {
    fn run(&self) {
        self.store.load();
        let a = &self.store;
        a.load();
        let b = self.locked.lock().unwrap();
        b.load();
        if let Some(c) = &self.order { c.ship(); }
        let d = self.cache.clone();
        d.warm();
        self.locked.lock().unwrap().load();
    }
}
"#;
    assert_eq!(
        fields("src/a.rs", src),
        [
            "Service:10 store = Store",
            "Service:11 cache = Cache from shop_core::Cache",
            "Service:12 order = Option<Order> from shop_core::Order",
            "Service:13 locked = Mutex<Store>",
            "Service:17 command = std::process::Command",
            "Service:18 shared = Store",
            "Service:20 next = Option<Service>",
            "Id:22 0 = Cache from shop_core::Cache",
        ]
    );
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "run:29 a = Store",
            "run:31 b = Store",
            "run:32 c = Order from shop_core::Order",
            "run:34 d = Cache from shop_core::Cache",
        ]
    );
}

#[test]
fn what_functions_return() {
    let src = r#"
use anyhow::Result;
use shop_core::Cache;
pub struct Store;
impl Store {
    pub fn open() -> Result<Self> {}
    pub fn new() -> Self {}
    pub fn same(&self) -> &Store {}
    pub async fn later(&self) -> Result<Cache> {}
    pub fn maybe(&self) -> Result<Option<Store>> {}
    pub fn name(&self) -> String {}
    pub fn all(&self) -> Vec<Store> {}
    pub fn guard(&self) -> MutexGuard<'_, Store> {}
    pub fn lock(&self) -> Arc<Mutex<Store>> {}
}
impl From<u8> for Store { fn from(n: u8) -> Self {} }
pub fn pair() -> (Store, Cache) {}
pub fn read() -> impl Reader {}
pub fn any<T>() -> T {}
pub async fn wait() -> Store {}
"#;
    assert_eq!(
        returns("src/a.rs", src),
        [
            "open:6 Self = Result",
            "new:7 Self = ",
            "same:8 Store = ",
            "later:9 Cache = Future<Result> from shop_core::Cache",
            "maybe:10 Store = Result<Option>",
            "guard:13 Store = ",
            "lock:14 Store = Mutex",
            "from:16 Self = ",
            "read:18 Reader = ",
            "wait:20 Store = Future",
        ]
    );
}

#[test]
fn a_type_of_the_same_name_in_another_module() {
    let src = r#"
use shop_core::Store;
fn f(store: &Store) { store.load(); }
mod other {
    pub struct Store;
    fn g(store: &Store) { store.load(); }
}
mod tests {
    use super::*;
    fn h(store: &Store) { store.load(); }
}
mod closed {
    fn i(store: &Store) { store.load(); }
    fn j(store: &super::other::Store) { store.load(); }
}
fn k(store: &other::Store) { store.load(); }
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:3 store = Store from shop_core::Store",
            "g:6 store = Store",
            "h:10 store = Store from shop_core::Store",
            "i:13 store = Store",
            "j:14 store = super::other::Store",
            "k:16 store = self::other::Store",
        ]
    );
}

#[test]
fn a_name_of_the_library_that_the_file_has_itself() {
    let src = r#"
use crate::sync::Mutex;
pub struct Ref<T> { of: T }
pub struct Store;
fn f(a: Ref<Store>, b: Mutex<Store>, c: std::sync::Mutex<Store>) {
    a.load();
    b.lock();
    c.lock();
    c.lock().unwrap().load();
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        ["f:6 a = Ref", "f:7 b = crate::sync::Mutex", "f:9 c = Store"]
    );
}

#[test]
fn calls_in_the_arguments_of_a_macro() {
    let src = r#"
pub struct Store;
fn f(store: &Store, found: Option<Store>) {
    println!("{}", store.load());
    assert_eq!(store.files()?.len(), 1, "{}", found.unwrap().load());
    format!("{}", all.map(|store| store.load()));
    select! { store = next() => store.load() }
    other.store.load();
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        ["f:4 store = Store", "f:5 found = Store", "f:5 store = Store"]
    );
}

#[test]
fn types_in_the_arguments_of_a_macro() {
    let src = r#"
use crate::store::Store;
use std::process::Command;
fn f() {
    assert!(Store::open(1).is_ok());
    assert_eq!(run(move || { Command::new("ls").spawn() }), 1);
    assert!(crate::store::Store::open(1).is_ok());
    assert!(matches!(of, Store::Kept(1)));
    matches!(Store::open(1), Ok(store) if store.load());
}
fn g<Store>() {
    assert!(Store::open(1).is_ok());
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:5 Store = crate::store::Store",
            "f:6 Command = std::process::Command",
            "f:9 Store = crate::store::Store"
        ]
    );
}

#[test]
fn extractors_and_statics() {
    let src = r#"
use axum::extract::State;
static SHOP: LazyLock<Shop> = LazyLock::new(Shop::new);
pub struct Shop;
async fn f(State(shop): State<Arc<Shop>>, State(other): Wrapped<Shop>) {
    shop.open();
    other.open();
    SHOP.open();
}
"#;
    // What is in a wrapper of one's own is what `State` of the library says, which is not read.
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:6 shop = Shop",
            "f:7 other = ((axum::extract::State) _).0",
            "f:8 SHOP = Shop"
        ]
    );
}

#[test]
fn what_every_value_has_is_not_asked_for() {
    let src = r#"
pub struct Store;
fn f(store: &Store, found: Option<Store>) {
    send(store.clone());
    store.to_string();
    if found.is_some() {}
    store
        .files()
        .collect();
    store.clone().load();
}
"#;
    assert_eq!(receivers("src/a.rs", src), ["f:8 store = Store", "f:10 store = Store"]);
}

#[test]
fn a_type_that_is_left_open_and_a_result_under_another_name() {
    let src = r#"
use crate::error::Result as ShopResult;
pub struct Store;
fn open() -> ShopResult<Store> { todo!() }
fn close() -> ShopResult<()> { todo!() }
fn check() -> crate::error::Result { todo!() }
fn f(all: Vec<Store>) {
    let some: Vec<_> = all.iter().filter(busy).collect();
    for one in some {
        one.load();
    }
    let store = open()?;
    store.load();
}
"#;
    assert_eq!(receivers("src/a.rs", src), ["f:13 store = Store"]);
    assert_eq!(returns("src/a.rs", src), ["open:4 Store = Result"]);
}

#[test]
fn a_type_of_a_library_is_named_with_its_path() {
    let src = r#"
use http::HeaderMap;
use reqwest::Client;
use std::path::Path;
use std::time::Instant;
pub struct Api { client: Client, started: Instant }
impl Api {
    fn send(&self, headers: &HeaderMap, path: &Path) {
        headers.get("a");
        path.exists();
        let answer = self.client.post("b").send();
        answer.status();
        let own = Client::new();
        own.post("c");
    }
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "send:9 headers = http::HeaderMap",
            "send:10 path = std::path::Path",
            "send:13 Client = reqwest::Client",
            "send:14 own = reqwest::Client"
        ]
    );
    assert_eq!(
        fields("src/a.rs", src),
        ["Api:6 client = reqwest::Client", "Api:6 started = std::time::Instant"]
    );
}

#[test]
fn what_a_use_in_a_function_brings_in_is_told_with_the_calls_there() {
    let src = r#"
use crate::store::load;

fn f() {
    use crate::store::{self, files, open as start, OrderId};
    start();
    files::save();
    store::files::save();
    assert!(start() == files::save());
    let id = OrderId(7);
    load();
    Store::open();
    {
        use crate::old::*;
        read();
        old::read();
        fn inner() {}
        inner();
    }
    read();
}

fn g() {
    use crate::{old::*, store::*};
    use shop::Kind::*;
    read();
}
"#;
    assert_eq!(
        facts("src/a.rs", src, fact::BOUND),
        [
            "f:6 start = import from crate::store::open",
            "f:7 files = import from crate::store::files",
            "f:8 store = import from crate::store",
            "f:9 files = import from crate::store::files",
            "f:9 start = import from crate::store::open",
            "f:10 OrderId = import from crate::store::OrderId",
            "f:15 read = import from crate::old::*",
            // Of two modules it is not said which one has it.
            "g:26 read = import",
        ]
    );
}

#[test]
fn the_type_that_a_chain_of_calls_starts_with_is_told_with_each_line() {
    let src = r#"
use crate::store::{OrderId, Step, Store};
use std::process::Command;

fn f() {
    Store::open()
        .load()
        .unwrap()
        .save();
    Step::First.show();
    OrderId(7).show(); Store { all: 1 }.show();
    assert!(Step::First.show());
    assert_eq!(1, Store::open()?
        .load());
    Command::new("ls")
        .spawn();
    Own::First.show();
}
"#;
    assert_eq!(
        receivers("src/a.rs", src),
        [
            "f:6 Store = crate::store::Store",
            "f:7 Store = crate::store::Store",
            "f:8 Store = crate::store::Store",
            "f:9 Store = crate::store::Store",
            "f:10 Step = crate::store::Step",
            "f:11 OrderId = crate::store::OrderId",
            "f:11 Store = crate::store::Store",
            "f:12 Step = crate::store::Step",
            "f:13 Store = crate::store::Store",
            "f:14 Store = crate::store::Store",
            // One of a library is told only for its own function.
            "f:15 Command = std::process::Command",
        ]
    );
}

#[test]
fn a_module_in_front_of_a_call_is_told_from_a_variable() {
    let src = "fn f(store: Store) {\n    store::open(); store.open(); ::core::open(); ::core::total::open(); core::total::open();\n    self::open(); Store::open(); shop::Store::open(); r#move::open(); Order { id:store::open() };\n}\n";
    let parsed = types::parse("src/a.rs", src);
    let calls = parsed.calls.iter().filter(|c| c.name == "open");
    let receivers: Vec<&str> = calls.map(|c| c.receiver.as_str()).collect();
    assert_eq!(
        receivers,
        [
            "store::",
            "store",
            "::core::",
            "::core::total",
            "core::total",
            "self::",
            "Store",
            "shop::Store",
            "move::",
            "store::",
        ]
    );
}

#[test]
fn a_very_deep_file_does_not_stop_the_reader() {
    let deep = 3000;
    let around = |open: &str, inner: &str, close: &str| format!("{}{inner}{}", open.repeat(deep), close.repeat(deep));
    for src in [
        format!("fn f(a: {}) {{ a.load(); }}", around("Vec<", "Store", ">")),
        format!("fn f(a: {}) {{ a.load(); }}", around("&", "Store", "")),
        format!("fn f({}: Store) {{ a.load(); }}", around("(", "a", ",)")),
        format!("fn f() {{ let a = {}; a.load(); }}", around("(", "Store {}", ")")),
        format!("fn f() {{ let a = {}; a.load(); }}", around("Some(", "Store {}", ")")),
        format!("fn f() {{ let a = Store::new(){}; a.load(); }}", ".load()".repeat(deep)),
        format!(
            "fn f() {{ let a = {}; a.load(); }}",
            around("{ let a = ", "Store {}", "; a }")
        ),
        format!("fn f() {{ {}; }}", around("{ ", "a.load()", "; }")),
        format!("fn f() {{ let a = {}; }}", around("match a { b => ", "a.load()", "; }")),
        format!("fn f() {{ let a = {} {{}}; }}", "if a { b } else ".repeat(deep)),
        around("mod a { ", "fn f(a: Store) { a.load(); }", "}"),
        around("fn f(a: Store) { ", "a.load();", "}"),
        format!("fn f(a: Store) {{ println!({}); }}", around("(", "a.load()", ")")),
        format!("use {};", around("a::{", "b", "}")),
    ] {
        types::parse("src/a.rs", &src);
    }
}
