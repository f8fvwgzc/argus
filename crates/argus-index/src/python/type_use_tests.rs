//! The classes that annotations name, as references of what writes them.

use super::tests::parse;
use argus_core::fact;

/// The names that stand where a type is written, as `symbol:line name`, in the order of
/// the facts.
fn named(src: &str) -> Vec<String> {
    let parsed = parse("shop/api.py", src);
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id).expect("a symbol");
        symbol
            .qualified_name
            .replace("shop.api", "")
            .trim_start_matches('.')
            .to_string()
    };
    let facts = parsed.facts.iter();
    facts
        .filter(|f| f.kind == fact::REFERENCE && f.detail == fact::AS_TYPE)
        .map(|f| format!("{}:{} {}", name(&f.symbol_id), f.line, f.key))
        .collect()
}

const NOTHING: [&str; 0] = [];

#[test]
fn parameters_and_results_name_their_classes() {
    let src = r#"
from typing import Annotated, Callable, Optional, Union
from shop import models
from shop.models import Order, Line, User, Page
from shop.deps import get_user

def show(
    order: Order,
    user: Annotated[User, Depends(get_user)],
    *lines: "Line",
    page: Optional["Page[models.Shelf]"] = None,
) -> dict[str, list[models.Price]]:
    pass

def each(run: Callable[[Order, int], Union[Line, "User | None"]]):
    pass

def sum(a, b=1, *c):
    pass
"#;
    assert_eq!(
        named(src),
        [
            "show:8 Order",
            "show:9 User",
            "show:10 Line",
            "show:11 Page",
            "show:11 models.Shelf",
            "show:12 models.Price",
            "each:15 Order",
            "each:15 Line",
            "each:15 User",
        ]
    );
}

#[test]
fn fields_and_variables_name_their_classes() {
    let src = r#"
from shop.models import Order, Line, Store, Total

store: Store = open_store()

class Cart(Base):
    order: Order
    lines: Mapped[list["Line"]] = relationship()
    size: int = 0

    def add(self, line):
        self.total: Total = Total()
        last: Line | None = None

        def inside(first: Order):
            found: Store = line
"#;
    assert_eq!(
        named(src),
        [
            ":4 Store",
            "Cart:7 Order",
            "Cart:8 Line",
            "Cart.add:12 Total",
            "Cart.add:13 Line",
            "Cart.add.inside:15 Order",
            "Cart.add.inside:16 Store",
        ]
    );
}

#[test]
fn a_name_is_told_once_for_each_that_writes_it() {
    let src = r#"
from shop.models import Order

def merge(a: Order, b: Order) -> Order:
    c: Order = a
    return c

def copy(a: list[Order]) -> list[Order]:
    pass
"#;
    assert_eq!(named(src), ["merge:4 Order", "copy:8 Order"]);
}

#[test]
fn what_is_no_class_of_a_repository_is_not_named() {
    let src = r#"
import typing as t
from collections.abc import Iterable
from typing import Any, List, Literal, TypeVar
from shop.models import Order

T = TypeVar("T")
size = 3

def f(a: int, b: Any, c: t.Any, d: List[str], e: Literal["Order"], g: T, h: size, i: Iterable[bytes], k: Unknown):
    pass

def g[Order](a: Order) -> list[Order]:
    pass

def h(Order, b: 1, c: "no type at all", d: helper):
    pass

def helper():
    pass
"#;
    assert_eq!(named(src), NOTHING);
}

#[test]
fn a_class_of_the_file_is_named_from_its_top() {
    let src = r#"
class Order:
    class Line:
        pass

    def lines(self) -> list[Line]:
        pass

    def first(self) -> "Order.Line":
        pass

def make():
    class Line:
        pass

    def one() -> Line:
        pass

    line: Line = one()
    order: Order = line
"#;
    assert_eq!(
        named(src),
        ["Order.lines:6 Order.Line", "Order.first:9 Order.Line", "make:20 Order",]
    );
}

#[test]
fn an_import_in_a_function_does_not_stand_for_another_class_of_the_file() {
    let src = r#"
from shop.lines import Line

class Order:
    pass

def old(row):
    from shop.old import Order, Line
    order: Order = row
    line: Line = row
"#;
    // Which `Line` it is can be told when both imports are known.
    assert_eq!(named(src), ["old:10 Line"]);
}

#[test]
fn an_alias_of_a_type_is_read_through() {
    let src = r#"
from typing import Annotated
from shop.models import Order, Session, get_db

Orders = dict[str, list[Order]]
Pages = list[Orders]
Db = Annotated[Session, Depends(get_db)]
Me = list["Me"]

def show(orders: Orders, db: Db) -> Pages:
    pass

def none(a: Me):
    pass
"#;
    assert_eq!(named(src), ["show:10 Order", "show:10 Db"]);
}
