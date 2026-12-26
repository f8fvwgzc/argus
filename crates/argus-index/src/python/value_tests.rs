//! Functions and classes that are handed on or read, as references of what does it.

use super::tests::parse;
use argus_core::fact;

/// The names that stand where a value is read, as `symbol:line name`, in the order of
/// the facts.
fn read(src: &str) -> Vec<String> {
    let parsed = parse("shop/api.py", src);
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id).expect("a symbol");
        let name = symbol.qualified_name.replace("shop.api", "");
        name.trim_start_matches('.').to_string()
    };
    let is_read = |f: &&argus_core::FactSite| {
        f.kind == fact::REFERENCE && (f.detail == fact::AS_VALUE || f.key.starts_with("self."))
    };
    let facts = parsed.facts.iter().filter(is_read);
    facts
        .map(|f| format!("{}:{} {}", name(&f.symbol_id), f.line, f.key))
        .collect()
}

const NOTHING: [&str; 0] = [];

#[test]
fn what_is_handed_on_is_named() {
    let src = r#"
from shop.access import IsOwner, IsStaff
from shop.models import Order, OrderOut
from shop import tasks

def to_csv(rows):
    pass

writers = {"csv": to_csv, Order: tasks.to_json}

class OrderView(View):
    serializer_class = OrderOut
    permission_classes = [IsOwner | IsStaff]

    class Meta:
        model = Order

    def get_serializer_class(self, fallback=OrderOut):
        write = tasks.to_xml if self.request else to_csv
        return fallback or Order

router = make(responses={404: {"model": OrderOut}}, response_model=list[Order])
"#;
    assert_eq!(
        read(src),
        [
            ":9 to_csv",
            ":9 Order",
            ":9 tasks.to_json",
            "OrderView:12 OrderOut",
            "OrderView:13 IsOwner",
            "OrderView:13 IsStaff",
            "OrderView.Meta:16 Order",
            "OrderView.get_serializer_class:18 OrderOut",
            "OrderView.get_serializer_class:19 tasks.to_xml",
            "OrderView.get_serializer_class:19 to_csv",
            "OrderView.get_serializer_class:20 Order",
            ":22 OrderOut",
        ]
    );
}

#[test]
fn what_is_read_is_named() {
    let src = r#"
from shop.models import Order, Line, Status, Refused, Gone, Kind

def ship(order):
    if order.status == Status.PAID.value or not Kind.SMALL:
        raise Refused
    try:
        send(f"{Line.weight}", (Order, 1))
    except (Gone, TimeoutError) as gone:
        return gone
    with Order.lock:
        yield Line
"#;
    assert_eq!(
        read(src),
        [
            "ship:5 Status.PAID",
            "ship:5 Kind.SMALL",
            "ship:6 Refused",
            "ship:8 Line.weight",
            "ship:8 Order",
            "ship:9 Gone",
            "ship:11 Order.lock",
            "ship:12 Line",
        ]
    );
}

#[test]
fn a_variable_is_not_what_is_called_like_it() {
    let src = r#"
from shop.models import order, line, page
import shop.store

def total(order, rows):
    line = rows[0]
    pages = [page for page in rows]
    each = lambda page: page
    return order, line, unknown, len, shop.store

def order_of(rows):
    for total in rows:
        return total
"#;
    assert_eq!(read(src), NOTHING);
}

#[test]
fn what_is_noted_elsewhere_is_no_value_too() {
    let src = r#"
from shop.models import Order, Base, Line, Page, Store
from shop.access import owner, limit

class Orders(Base[Order], metaclass=Line):
    page: Page | None = None

@owner
@limit(Store)
def show(order: dict[str, Order] | None, *, by=1) -> "Line | None":
    return Store(order, Page, key=Line)
"#;
    assert_eq!(read(src), NOTHING);
}

#[test]
fn a_value_is_told_once_for_each_that_reads_it() {
    let src = r#"
from shop.models import Status

def is_open(order):
    return order.status in (Status.NEW, Status.PAID) or order.last == Status.NEW

def is_new(order):
    return order.status == Status.NEW
"#;
    assert_eq!(
        read(src),
        ["is_open:5 Status.NEW", "is_open:5 Status.PAID", "is_new:8 Status.NEW",]
    );
}

#[test]
fn a_method_of_the_own_class_is_handed_on_and_a_property_is_read() {
    let src = r#"
class Cart:
    def __init__(self):
        self.lines = []
        self.on = {"add": self.add, "lines": self.lines}

    @property
    def total(self):
        return 1

    def add(self, line):
        self.total = 2
        return self.total.amount + 1
"#;
    assert_eq!(read(src), ["Cart.__init__:5 self.add", "Cart.add:13 self.total"]);
}

#[test]
fn a_module_that_is_imported_by_its_path_is_no_part_of_the_name() {
    let src = r#"
import shop.models
import shop.tasks as jobs

first = shop.models.Order.id
second = jobs.run
third = shop.models
"#;
    assert_eq!(read(src), [":5 shop.models.Order", ":6 jobs.run"]);
}
