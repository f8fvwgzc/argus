//! The types Python writes, as facts for the resolver.

mod types;

use types::{fields, receivers, returns};

const NOTHING: [&str; 0] = [];

#[test]
fn the_type_of_a_parameter() {
    let src = r#"
from typing import Annotated, Optional
from shop.store import Store
import shop.money

def f(a: Store, b: Optional[Store], c: "Store", d: Store | None = None, *, e: Annotated[Store, "x(]"], f: shop.money.Money, g: "Optional[Store]" = None):
    a.load()
    b.load()
    c.load()
    d.load()
    e.load()
    f.round()
    g.files.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "f:7 a = Store",
            "f:8 b = Store",
            "f:9 c = Store",
            "f:10 d = Store",
            "f:11 e = Store",
            "f:12 f = shop.money.Money",
            "f:13 g = Store",
        ]
        .map(String::from)
    );
}

#[test]
fn what_says_no_class_is_left_out() {
    let src = r#"
from typing import Any, Union, TypeVar
from shop import Store, Cache
T = TypeVar("T")
UserId = int

def f(a, b: str, c: Any, d: Store | Cache, e: Union[Store, Cache], g: dict[str, Store], h: list[Store], i: T, j: UserId, *k: Store, **l: Store):
    a.load(); b.load(); c.load(); d.load(); e.load(); g.load()
    h.load(); i.load(); j.load(); k.load(); l.load()

def g[Store](a: Store):
    a.load()

f.load()
Store.load()
"#;
    assert_eq!(receivers("shop/a.py", src), NOTHING);
    assert_eq!(returns("shop/a.py", src), NOTHING);
}

#[test]
fn an_alias_stands_for_its_type() {
    let src = r#"
from typing import Annotated, TypeVar
from shop import Store, depends
Db = Annotated[Store, depends()]
T = TypeVar("T", bound="Store")
Other = Db

def f(a: Db, b: T, c: Other):
    a.load()
    b.load()
    c.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        ["f:9 a = Store", "f:10 b = Store", "f:11 c = Store"]
    );
}

#[test]
fn an_object_that_is_made() {
    let src = r#"
from typing import cast
from shop import Store, open_store
import shop

class Cart:
    @classmethod
    def empty(cls) -> "Cart":
        cart = cls()
        cart.check()
        return cart

def make() -> Cart: ...
def plain(): return Cart()

async def f():
    a = Cart()
    a.check()
    b = Store(1)
    b.load()
    c = shop.Store()
    c.load()
    d = open_store()
    d.load()
    e = shop.open_store()
    e.load()
    g = await shop.open_store()
    g.load()
    h = Store.open()
    h.load()
    i = Cart.empty()
    i.check()
    j = make()
    j.check()
    k = plain()
    k.check()
    l = cast(Store, k)
    l.load()
    m = open("x")
    m.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "empty:10 cart = Cart",
            "f:18 a = Cart",
            "f:20 b = Store",
            "f:22 c = shop.Store",
            "f:24 d = open_store()",
            "f:26 e = shop.open_store()",
            "f:28 g = shop.open_store()",
            "f:30 h = Store.open()",
            "f:32 i = Cart",
            "f:34 j = Cart",
            "f:36 k = Cart",
            "f:38 l = Store",
        ]
    );
}

#[test]
fn a_name_set_twice_has_a_type_when_both_say_the_same() {
    let src = r#"
from shop import Store, Cache, find

def same(a: Store | None, flag):
    a = a or Store()
    a.load()
    b = None
    b = Store()
    b.load()
    c = Store() if flag else None
    c.load()

def other(a: Store, flag):
    a = Cache()
    a.load()
    b = Store()
    b.load()
    b = Cache()
    b.load()
    c = Store() if flag else Cache()
    c.load()
    d = Store()
    d = d.filter[0]
    d.load()
    e: Store = find()
    e += 1
    e.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        ["same:6 a = Store", "same:9 b = Store", "same:11 c = Store"]
    );
}

#[test]
fn a_shadowed_name_has_the_type_of_the_nearest_one() {
    let src = r#"
from shop import Store, Cache
store = Store()

def outer():
    store.load()

def hidden(store):
    store.load()

def again(store: Cache):
    store.load()
    return lambda store: store.load()

def one_line(store: Cache, all):
    return store.load(), [store.load() for store in all]

class Box:
    store = Cache()
    store.warm()
    def get(self):
        store.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "outer:6 store = Store",
            "again:12 store = Cache",
            "Box:20 store = Cache",
            "get:22 store = Store",
        ]
    );
}

#[test]
fn a_function_that_sets_a_global_name() {
    let src = r#"
from shop import Store, Cache
_store = None
_mixed = Store()
_typed: Store | None = None

def store():
    global _store
    if _store is None:
        _store = Store()
    return _store.load()

def mixed():
    global _mixed
    _mixed = Cache()

def use():
    _store.load()
    _mixed.load()
    _typed.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "store:11 _store = Store",
            "use:18 _store = Store",
            "use:20 _typed = Store"
        ]
    );
}

#[test]
fn loops_and_contexts() {
    let src = r#"
from contextlib import contextmanager
from typing import Iterator, AsyncIterator
from shop import Store, Cache, Item, connect

class Lock:
    def __enter__(self): return self
class Open:
    def __enter__(self) -> Store: ...
class Number:
    def __enter__(self): return 1

@contextmanager
def session() -> Iterator[Store]: ...

async def f(xs: list[Item], ys: "Iterator[Cache]", path):
    for x in xs:
        x.ship()
    for x in ys:
        x.load()
    x.load()
    for y in xs:
        y = y.other
        y.ship()
    [x.ship() for x in xs]
    xs[0].ship()
    z = xs[0]
    z.ship()
    for i, x in enumerate(xs):
        x.ship()
    with Store() as a:
        a.load()
    with Cache() as a, Lock() as b:
        a.load()
        b.release()
    with Open() as a:
        a.load()
    with Number() as a:
        a.load()
    with session() as a:
        a.load()
    async with connect() as c:
        c.load()
    with open(path) as a:
        a.load()
    try:
        pass
    except connect.Error as e:
        e.show()
    except (ValueError, Cache) as e:
        e.show()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "f:18 x = Item",
            "f:20 x = Cache",
            "f:25 x = Item",
            "f:28 z = Item",
            "f:30 x = Item",
            "f:32 a = Store",
            "f:34 a = Cache",
            "f:35 b = Lock",
            "f:37 a = Store",
            "f:41 a = Store",
            "f:43 c = connect()",
            "f:49 e = connect.Error",
        ]
    );
}

#[test]
fn the_fields_of_a_class() {
    let src = r#"
from dataclasses import dataclass
from functools import cached_property
from sqlalchemy.orm import Mapped
from shop import Store, Cache, Item, connect

@dataclass
class Order:
    item: Item
    count: int
    items: list[Item]
    owner: Mapped["Owner"]
    cache = Cache()
    store: "Store | None" = None

class Service:
    def __init__(self, store: Store, cache, *, log: Cache = None):
        self.store = store
        self.cache = cache
        self._log, self.size = log, 1
        self.link = connect(store)
        self.late = None
        self.mixed = Store()
        self.typed: Store = cache

    def open(self):
        self.late = Item()
        self.mixed = Cache()
        self.typed = None

    @property
    def first(self) -> Item: ...

    @cached_property
    def number(self) -> int: ...

def open(self):
    self.store = Store()
"#;
    assert_eq!(
        fields("shop/a.py", src),
        [
            "Order:9 item = Item",
            "Order:12 owner = Owner",
            "Order:13 cache = Cache",
            "Order:14 store = Store",
            "Service:18 store = Store",
            "Service:20 _log = Cache",
            "Service:21 link = connect()",
            "Service:22 late = Item",
            "Service:24 typed = Store",
            "Service:32 first = Item",
        ]
    );
}

#[test]
fn a_variable_that_is_a_field() {
    let src = r#"
from shop import Store, Files

class Service:
    files: Files
    def run(self):
        store = self.store
        store.load()
        self.store.load()
        other = self.unknown
        other.load()
        found = self.files.first()
        found.load()
        more = self.make()
        more.load()
        base = self.inherited()
        base.load()

    def make(self) -> Store: ...

    def __init__(self):
        self.store = Store()

def use(service: Service, files: Files):
    store = service.store
    store.load()
    path = files.store
    path.load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "run:8 store = Store",
            "run:13 found = Files.first()",
            "run:15 more = Store",
            "run:17 base = Service.inherited()",
            "use:26 store = Store",
            "use:28 path = ((Files) _).store",
        ]
    );
}

#[test]
fn what_functions_return() {
    let src = r#"
from typing import AsyncIterator, Awaitable, Coroutine, Any, Iterator, Optional, Self
from shop import Store, Cache

def a() -> Store: ...
def b() -> Optional[Store]: ...
async def c() -> Store: ...
def d() -> Awaitable[Store]: ...
def e() -> Coroutine[Any, Any, Store]: ...
def f() -> Iterator[Store]: ...
async def g() -> AsyncIterator[Store]: ...
def h() -> list[Store]: ...
def i() -> str: ...
def j() -> Store | Cache: ...
def k(): return Store()
def l() -> None: ...
class Box:
    def m(self) -> Self: ...
    def n(self) -> "Box": ...
    @classmethod
    async def o(cls) -> Optional[Self]: ...

from contextlib import contextmanager
@contextmanager
def session() -> Iterator[Store]: ...
"#;
    assert_eq!(
        returns("shop/a.py", src),
        [
            "a:5 Store = ",
            "b:6 Store = ",
            "c:7 Store = Coroutine",
            "d:8 Store = Awaitable",
            "e:9 Store = Coroutine",
            "k:15 Store = ",
            "m:18 Self = ",
            "n:19 Box = ",
            "o:21 Self = Coroutine",
            "session:25 Store = Iterator",
        ]
    );
}

#[test]
fn a_coroutine_is_not_what_it_gives() {
    let src = r#"
from shop import Store
async def make() -> Store: ...

async def f():
    a = make()
    a.load()
    b = await make()
    b.load()
"#;
    assert_eq!(receivers("shop/a.py", src), ["f:9 b = Store"]);
}

#[test]
fn self_is_known_without_a_fact() {
    let src = r#"
class Service:
    def run(self):
        self.store.load()
        itself = self
        itself.run()
    @classmethod
    def make(cls):
        cls.store.load()
    def odd(this):
        this.run()
        me = this
        me.run()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        ["run:6 itself = Service", "odd:13 me = Service"]
    );
}

#[test]
fn what_a_class_of_another_file_has() {
    let src = r#"
from shop import Service, open_shop
def f(service: Service):
    # What type a field of it has is only known there.
    store = service.store
    store.load()
    file = service.store.files.open()
    file.read()
    link = open_shop().connect(1)
    link.read()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        [
            "f:6 store = ((Service) _).store",
            "f:7 service = Service",
            "f:8 file = Service.store.files.open()",
            "f:10 link = open_shop().connect()",
        ]
    );
}

#[test]
fn an_object_that_is_called_runs_a_method_of_its_own() {
    let src = r#"
from shop import Store
def f(store: Store):
    store().load()
    store.files().load()
"#;
    assert_eq!(
        receivers("shop/a.py", src),
        ["f:4 store() = ((Store) _).__call__", "f:5 store = Store"]
    );
}

#[test]
fn values_made_of_each_other_end() {
    let src = r#"
from shop import Store
def f():
    a = b
    b = a
    a.load()
    c = c.next()
    c.load()
    d = d or Store()
    d.load()
"#;
    assert_eq!(receivers("shop/a.py", src), ["f:10 d = Store"]);
}

#[test]
fn a_very_deep_file_does_not_stop_the_reader() {
    let deep = 3000;
    let around = |open: &str, inner: &str, close: &str| format!("{}{inner}{}", open.repeat(deep), close.repeat(deep));
    let nested = |line: &str| -> String { (0..450).map(|i| format!("{}{line}\n", " ".repeat(i))).collect() };
    for src in [
        format!("def f(a: {}):\n    a.load()\n", around("list[", "Store", "]")),
        format!("def f(a: \"{}\"):\n    a.load()\n", around("Optional[", "Store", "]")),
        format!("def f():\n    a = {}\n    a.load()\n", around("(", "Store()", ")")),
        format!("def f():\n    a = {}\n    a.load()\n", around("load(", "", ")")),
        format!("def f():\n    a = Store(){}\n    a.load()\n", ".load()".repeat(deep)),
        format!("def f():\n    a = {}\n    a.load()\n", "a or ".repeat(deep) + "Store()"),
        format!(
            "from django.urls import include, path\n\nurlpatterns = {}\n",
            around("[path(\"a/\", include(", "[]", "))]")
        ),
        format!("a = {}b\n", "lambda: ".repeat(deep)),
        format!("a = {}\n", around("load(lambda c: ", "b", ")")),
        format!("a = {}\n", around("[", "b", " for b in c]")),
        format!("a = {}\n", around("[b for b in ", "c", "]")),
        nested("def f(a: Store):"),
        nested("class A:"),
        nested("with a as a:"),
    ] {
        types::parse("shop/a.py", &src);
    }
}

#[test]
fn what_other_files_import_of_a_module() {
    let src = r#"
import logging
from shop.store import Store, open_store

a = Store()
b: Store = make()
c = open_store()
log = logging.getLogger(__name__)
if DEBUG:
    d = Store()
names, numbers = [], 1

def use():
    e = Store()
    a.load()
"#;
    assert_eq!(
        fields("shop/a.py", src),
        [
            "a:5 a = Store",
            "a:6 b = Store",
            "a:7 c = open_store()",
            "a:8 log = logging.getLogger()",
            "a:10 d = Store",
        ]
    );
}

#[test]
fn what_is_set_more_than_once_is_no_constant_of_a_module() {
    let src = r#"
from shop.store import Store
a = Store()
a = Store()
b = None
c: Store = None
d = Store()
try:
    from shop.fast import e
except ImportError:
    e = Store()
for f in [Store()]:
    pass
with Store() as g:
    pass
def h(): ...
h = Store()
i, j = Store(), Store()

def use():
    global b, d
    b = Store()
    d = Store()
"#;
    assert_eq!(fields("shop/a.py", src), NOTHING);
}
