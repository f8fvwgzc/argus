//! Types that a declaration names, from the source to the link between the two.

use super::{calls, facts, links};
use argus_core::{fact, EdgeType};

const NONE: [&str; 0] = [];

/// What a function or a class names, by its last two names: `static Order.Order`, sorted.
fn named(files: &[(&str, &str)], by: &str) -> Vec<String> {
    links(files, by, EdgeType::References)
}

/// The types that the declarations of a file name, as `line name`.
fn written(path: &str, text: &str) -> Vec<String> {
    let said = facts(path, text, fact::REFERENCE);
    let types = said
        .iter()
        .filter_map(|f| f.strip_suffix(&format!(" {}", fact::AS_TYPE)));
    types.map(str::to_string).collect()
}

// ---------------------------------------------------------------------------
// Java
// ---------------------------------------------------------------------------

const JAVA_ORDER: &str = "package shop.model;\n\npublic class Order {}\n";
const JAVA_MONEY: &str = "package shop.model;\n\npublic class Money {}\n";
/// Another class of the name, so that the name alone says nothing.
const JAVA_OLD: &str = "package shop.old;\n\npublic class Order {}\n";

#[test]
fn a_method_uses_the_types_of_its_parameters_and_its_result_and_a_class_those_of_its_fields() {
    let files = [
        ("shop/model/Order.java", JAVA_ORDER),
        ("shop/model/Money.java", JAVA_MONEY),
        ("shop/old/Order.java", JAVA_OLD),
        (
            "shop/Prices.java",
            r#"
package shop;

import java.util.List;
import shop.model.Money;
import shop.model.Order;

public class Prices implements Rule<Money> {
    private final Order[] last = null;

    public Money total(List<? extends Order> orders, String currency) {
        return null;
    }

    public void close() {
        Order last = null;
    }

    public <Order> Order first(List<Order> all) {
        return all.get(0);
    }
}
"#,
        ),
    ];
    assert_eq!(
        named(&files, "Prices.total"),
        ["static Money.Money", "static Order.Order"]
    );
    assert_eq!(
        named(&files, "Prices.Prices"),
        ["static Money.Money", "static Order.Order"]
    );
    // What stands in a body is no part of the declaration, and `<Order>` is a name of its own.
    assert_eq!(named(&files, "Prices.close"), NONE);
    assert_eq!(named(&files, "Prices.first"), NONE);
}

#[test]
fn each_type_of_java_is_noted_once_for_each_that_names_it() {
    let text = r#"
import java.io.File;
import org.acme.Page;

class Orders<K extends Key, V> extends Table<Order> implements Rows, Shows<Line> {
    static final Clock CLOCK = null;
    K first;
    java.util.Date day;

    Orders(Map<K, Order> all, Order... more) throws Refused {}

    Page<Order> page(int number, Order after, File to) { return null; }

    enum State { OPEN; State next(State other) { return null; } }

    record Paid(Order order, Money.Rate rate) {}
}
"#;
    let want = [
        // The constructor and the class have the same name.
        "10 Order",
        "10 Refused",
        "12 Order",
        "12 Page",
        "14 State",
        "16 Money.Rate",
        "16 Order",
        "5 Key",
        "5 Line",
        "5 Order",
        "6 Clock",
    ];
    assert_eq!(written("shop/Orders.java", text), want);
}

// ---------------------------------------------------------------------------
// Kotlin
// ---------------------------------------------------------------------------

#[test]
fn a_function_of_kotlin_uses_its_receiver_and_what_a_function_type_names() {
    let files = [
        (
            "shop/model/Order.kt",
            "package shop.model\n\nclass Order\n\nclass Money\n\nclass Line\n",
        ),
        (
            "shop/old/Order.kt",
            "package shop.old\n\nclass Order\n\nclass Money\n\nclass Line\n",
        ),
        (
            "shop/Prices.kt",
            r#"
package shop

import shop.model.*

class Prices(private val lines: List<Line>, day: String) {
    val last: Order? = null

    fun each(work: (Order) -> Money) {
        val line: Line = lines.first()
    }
}

fun Order.total(): Money = TODO()

fun <Order> first(all: List<Order>): Order = all.first()
"#,
        ),
    ];
    assert_eq!(
        named(&files, "Prices.each"),
        ["static Order.Money", "static Order.Order"]
    );
    assert_eq!(
        named(&files, "Prices.Prices"),
        ["static Order.Line", "static Order.Order"]
    );
    assert_eq!(
        named(&files, "Order.total"),
        ["static Order.Money", "static Order.Order"]
    );
    assert_eq!(named(&files, "Prices.first"), NONE);
}

// ---------------------------------------------------------------------------
// C#
// ---------------------------------------------------------------------------

#[test]
fn a_class_of_csharp_uses_what_its_constructor_takes_and_a_method_what_it_waits_for() {
    let files = [
        (
            "Shop/Models.cs",
            "namespace Shop.Models;\n\npublic class Order {}\n\npublic record Money(decimal Cents);\n",
        ),
        (
            "Shop/Old.cs",
            "namespace Shop.Old;\n\npublic class Order {}\n\npublic record Money(decimal Cents);\n",
        ),
        (
            "Shop/Prices.cs",
            r#"
using Shop.Models;

namespace Shop.Api;

public class Prices(IReadOnlyList<Order> orders) : Rules<Money>
{
    public async Task<Money?> Total(Guid id, Order[] more, CancellationToken stop) => null;

    public (Order First, int Count) Pair { get; set; }

    public T Of<T>(T one) where T : Order => one;

    public void Close() { Order last = null; }
}
"#,
        ),
    ];
    assert_eq!(
        named(&files, "Prices.Total"),
        ["static Models.Money", "static Models.Order"]
    );
    assert_eq!(
        named(&files, "Api.Prices"),
        ["static Models.Money", "static Models.Order"]
    );
    assert_eq!(named(&files, "Prices.Of"), ["static Models.Order"]);
    assert_eq!(named(&files, "Prices.Close"), NONE);
}

// ---------------------------------------------------------------------------
// Go
// ---------------------------------------------------------------------------

const GO_MOD: &str = "module example.com/shop\n\ngo 1.27\n";

#[test]
fn a_function_of_go_uses_the_types_of_its_package_and_of_the_ones_it_imports() {
    let files = [
        ("go.mod", GO_MOD),
        (
            "model/order.go",
            "package model\n\ntype Order struct{}\n\ntype Money int\n",
        ),
        ("old/order.go", "package old\n\ntype Order struct{}\n\ntype Money int\n"),
        (
            "store/store.go",
            r#"
package store

import (
	"context"

	"example.com/shop/model"
)

type Line struct{}

type Store struct {
	lines map[string]*Line
	last  []model.Order
}

func (s *Store) Load(ctx context.Context, line *Line) (*model.Order, error) {
	var money model.Money
	return nil, nil
}

type Box[Line any] struct{ one Line }

func (b *Box[Line]) Put(one Line, more ...model.Money) {}
"#,
        ),
    ];
    assert_eq!(named(&files, "Store.Load"), ["static order.Order", "static store.Line"]);
    assert_eq!(
        named(&files, "store.Store"),
        ["static order.Order", "static store.Line"]
    );
    // Without a `go.mod` it is a guess which folder the import means.
    assert_eq!(
        named(&files[1..], "Store.Load"),
        ["inferred order.Order", "static store.Line"]
    );
    // `Line` is the type parameter of the box here.
    assert_eq!(named(&files, "store.Box"), NONE);
    assert_eq!(named(&files, "Box.Put"), ["static order.Money"]);
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

const RUST_MODEL: &str = "pub struct Order;\npub struct Money;\npub trait Rule {}\npub struct Line;\n";

fn rust(api: &str) -> [(&str, &str); 5] {
    [
        ("Cargo.toml", "[package]\nname = \"shop\"\nversion = \"1.0.0\"\n"),
        ("src/lib.rs", "mod api;\nmod model;\nmod old;\n"),
        ("src/model.rs", RUST_MODEL),
        ("src/old.rs", RUST_MODEL),
        ("src/api.rs", api),
    ]
}

#[test]
fn a_function_of_rust_uses_the_types_of_its_signature() {
    let files = rust(
        r#"
use super::model::{Line, Money, Order, Rule as Law};
use std::collections::HashMap;

pub fn total(orders: &mut HashMap<String, Vec<Order>>, by: impl Fn(&Line) -> bool) -> Option<Box<Money>> {
    let rule: Option<Law> = None;
    None
}

pub fn check<R: Law, Order>(rule: R, order: Order) -> R::Out
where
    Order: Into<crate::old::Money>,
{
}
"#,
    );
    assert_eq!(
        named(&files, "api.total"),
        ["static model.Line", "static model.Money", "static model.Order"]
    );
    assert_eq!(named(&files, "api.check"), ["static model.Rule", "static old.Money"]);
}

#[test]
fn a_type_of_rust_uses_what_it_is_made_of_and_a_trait_what_its_functions_name() {
    let files = rust(
        r#"
use crate::model::*;

pub struct Cart<'a> {
    pub orders: Vec<&'a Order>,
    next: Option<Box<Cart<'a>>>,
}

pub enum Event {
    Paid(Money),
    Sent { line: Line },
}

pub type Orders = Vec<Order>;

pub trait Store {
    fn load(&self, line: &Line) -> Self;
    fn save(&self, order: Order) {}
}
"#,
    );
    assert_eq!(named(&files, "api.Cart"), ["static model.Order"]);
    assert_eq!(named(&files, "api.Event"), ["static model.Line", "static model.Money"]);
    assert_eq!(named(&files, "api.Orders"), ["static model.Order"]);
    // A function without a body is no symbol.
    assert_eq!(named(&files, "api.Store"), ["static model.Line"]);
    assert_eq!(named(&files, "Store.save"), ["static model.Order"]);
}

#[test]
fn a_block_that_gives_a_type_its_functions_is_not_the_type() {
    let api = |used: &str| {
        format!(
            r#"
{used}

impl Order {{
    pub fn paid(&self) -> bool {{ true }}
}}

pub fn send(order: &Order) -> Order {{
    order.paid();
}}

impl Label for Seal {{}}

pub fn close(seal: &Seal) {{}}
"#
        )
    };
    for used in ["use super::model::*;", "use super::model::Order;"] {
        let text = api(used);
        let files = rust(&text);
        assert_eq!(named(&files, "api.send"), ["static model.Order"], "{used}");
        assert_eq!(
            links(&files, "api.send", EdgeType::Calls),
            ["static Order.paid"],
            "{used}"
        );
        // A macro makes this one, and the block is all that is seen of it.
        assert_eq!(named(&files, "api.close"), ["static api.Seal"], "{used}");
    }
}

#[test]
fn a_test_names_the_types_that_its_file_brings_in() {
    let files = rust(
        r#"
use super::model::Order;
use super::old::Order as Old;

pub fn run(order: &Order, old: &Old) {}

mod tests {
    use super::*;

    fn make(order: &Order) -> Old {}

    fn own() {
        use crate::old::*;
        struct Row {
            order: Order,
        }
    }
}
"#,
    );
    assert_eq!(named(&files, "api.run"), ["static model.Order", "static old.Order"]);
    assert_eq!(named(&files, "tests.make"), ["static model.Order", "static old.Order"]);
    // `use crate::old::*` in the function comes before what the file has.
    assert_eq!(named(&files, "own.Row"), NONE);
}

// ---------------------------------------------------------------------------
// TypeScript
// ---------------------------------------------------------------------------

#[test]
fn a_cast_and_a_signature_without_a_body_are_uses_of_the_type() {
    let uses = |by: &str, text: &str| {
        let types = "export interface Row { id: string }\nexport interface Opts { deep: boolean }\n";
        let text = format!("import type {{ Opts, Row }} from './types';\n{text}\n");
        named(&[("src/types.ts", types), ("src/use.ts", &text)], by)
    };
    let (row, both) = (["static types.Row"], ["static types.Opts", "static types.Row"]);
    for text in [
        "export const rows = [] as Row[];",
        "export const rows = (JSON.parse('{}') as unknown) as Row;",
        "export const rows = { row: {} as Row };",
        "export const rows = {} satisfies Partial<Row>;",
        "export const rows = ((id: string) => null) as (id: string) => Row | null;",
        "export const rows = <Row>JSON.parse('{}');",
    ] {
        assert_eq!(uses("use.rows", text), row, "{text}");
    }
    for text in [
        "export default {} as Row;",
        "declare function load<Opts>(id: Opts): Row;",
        "export function load(id: string): Row;\nexport function load(id: any): any {}",
        "export let state: import('./types').Row;",
    ] {
        assert_eq!(uses("src.use", text), row, "{text}");
    }
    let class = "export abstract class Base {\n  abstract load(id: Row): Opts;\n  find(id: Row): Opts;\n  find(id: any): any {}\n}";
    for by in ["Base.load", "use.Base"] {
        assert_eq!(uses(by, class), both, "{by}");
    }
    let text = "export function load(row: import('./types').Row) { const x = { a: { b: [] as Opts[] } }; return x; }";
    assert_eq!(uses("use.load", text), both);
}

// ---------------------------------------------------------------------------
// Second names of a type
// ---------------------------------------------------------------------------

#[test]
fn a_second_name_of_kotlin_comes_before_what_a_star_brings_in() {
    let files = [
        ("shop/a/Old.kt", "package shop.a\n\nclass Order\n"),
        ("shop/b/New.kt", "package shop.b\n\nclass Order\n"),
        (
            "shop/app/Names.kt",
            "package shop.app\n\ntypealias Order = shop.b.Order\ntypealias Orders = List<Order>\n",
        ),
        (
            "shop/app/Uses.kt",
            "package shop.app\n\nimport shop.a.*\n\nfun sum(all: Orders, last: Order) {}\n\nfun make() = Order()\n",
        ),
    ];
    assert_eq!(named(&files, "Uses.sum"), ["static Names.Order", "static Names.Orders"]);
    assert_eq!(calls(&files, "Uses.make"), ["static New.Order"]);
    assert_eq!(named(&files, "Names.Order"), ["static New.Order"]);
    assert_eq!(named(&files, "Names.Orders"), ["static Names.Order"]);
}

#[test]
fn a_second_name_of_go_counts_as_a_use_of_the_type() {
    let shelf = r#"package shelf

type Shelf struct{ rows int }

func (s *Shelf) Full() bool { return s.rows > 3 }

type Board = Shelf

func Check(b *Board) bool { return b.Full() }
"#;
    let files = [("shelf/shelf.go", shelf)];
    assert_eq!(named(&files, "shelf.Check"), ["static shelf.Board"]);
    assert_eq!(calls(&files, "shelf.Check"), ["static Shelf.Full"]);
    assert_eq!(named(&files, "shelf.Board"), ["static shelf.Shelf"]);
}

#[test]
fn a_second_name_of_csharp_can_hold_for_every_file_and_a_delegate_is_a_type() {
    let files = [
        ("shop/A.cs", "namespace Shop.A;\n\npublic class Order { }\n"),
        (
            "shop/B.cs",
            "namespace Shop.B;\n\npublic class Order { }\n\npublic delegate Order Finder(int id = 1);\n",
        ),
        (
            "shop/Names.cs",
            "global using Order = Shop.B.Order;\nglobal using Shop.B;\n",
        ),
        (
            "shop/app/Uses.cs",
            r#"using Shop.A;

namespace Shop.App;

public class Uses
{
    private Order last;
    private Finder finder;

    public Order Make() => new Order();
}
"#,
        ),
        // Another project has its own names.
        (
            "other/Uses.cs",
            "using Shop.A;\n\nnamespace Other;\n\npublic class Uses\n{\n    private Order last;\n}\n",
        ),
    ];
    assert_eq!(named(&files, "App.Uses"), ["static B.Finder", "static B.Order"]);
    assert_eq!(calls(&files, "Uses.Make"), ["static B.Order"]);
    assert_eq!(named(&files, "B.Finder"), ["static B.Order"]);
    assert_eq!(named(&files, "Other.Uses"), ["static A.Order"]);
}

// ---------------------------------------------------------------------------
// Types that a class has from what it extends
// ---------------------------------------------------------------------------

#[test]
fn a_type_in_what_a_class_extends_comes_before_the_one_of_its_package() {
    let files = [
        (
            "shop/Base.java",
            "package shop;\n\npublic class Base {\n    public static class Line {}\n    private static class Part {}\n}\n",
        ),
        ("shop/Middle.java", "package shop;\n\npublic class Middle extends Base {}\n"),
        ("shop/Line.java", "package shop;\n\npublic class Line {}\n"),
        ("shop/Part.java", "package shop;\n\npublic class Part {}\n"),
        (
            "shop/Page.java",
            "package shop;\n\npublic class Page extends Middle {\n    private Line line;\n    private Part part;\n\n    Line make() {\n        return new Line();\n    }\n\n    static class Line extends Base {\n        private Line inner;\n    }\n}\n",
        ),
        (
            "shop/Sheet.java",
            "package shop;\n\npublic class Sheet extends Middle {\n    private Line line;\n}\n",
        ),
        (
            "shop/Other.java",
            "package shop;\n\nimport org.lib.Thing;\n\npublic class Other extends Thing {\n    private Line line;\n}\n",
        ),
    ];
    assert_eq!(named(&files, "Sheet.Sheet"), ["static Base.Line"]);
    // Its own one comes first, and what is private in the base is not handed down.
    assert_eq!(named(&files, "Page.Page"), ["static Page.Line", "static Part.Part"]);
    assert_eq!(calls(&files, "Page.make"), ["static Page.Line"]);
    assert_eq!(named(&files, "Page.Line"), ["static Base.Line"]);
    // Nothing is known of what stands in a library.
    assert_eq!(named(&files, "Other.Other"), ["static Line.Line"]);
}

#[test]
fn a_nested_type_of_kotlin_and_csharp_is_handed_down_too() {
    let kotlin = [
        ("shop/Base.kt", "package shop\n\nopen class Base {\n    class Line\n}\n\nclass Line\n"),
        (
            "shop/Page.kt",
            "package shop\n\nclass Page : Base() {\n    fun make() = Line()\n}\n\nclass Free {\n    fun make() = Line()\n}\n",
        ),
    ];
    assert_eq!(calls(&kotlin, "Page.make"), ["static Base.Line"]);
    assert_eq!(calls(&kotlin, "Free.make"), ["static Base.Line"]);

    let csharp = [
        (
            "shop/Base.cs",
            "namespace Shop;\n\npublic class Base\n{\n    public class Order { }\n    private class Part { }\n}\n\npublic class Order { }\n\npublic class Part { }\n",
        ),
        (
            "shop/Page.cs",
            "namespace Shop;\n\npublic class Page : Base\n{\n    private Order order;\n    private Part part;\n}\n\npublic class Free : Lib.Thing\n{\n    private Order order;\n}\n",
        ),
    ];
    assert_eq!(named(&csharp, "Shop.Page"), ["static Base.Order", "static Shop.Part"]);
    assert_eq!(named(&csharp, "Shop.Free"), ["static Shop.Order"]);
}

#[test]
fn a_using_in_a_namespace_of_csharp_comes_before_the_namespaces_around() {
    let types =
        "namespace Shop\n{\n    public class Order { }\n}\n\nnamespace Shop.Old\n{\n    public class Order { }\n}\n";
    let app = |head: &str, inside: &str| {
        format!("{head}namespace Shop.App\n{{\n{inside}    public class Page\n    {{\n        private Order order;\n    }}\n}}\n")
    };
    let above = app("using Shop.Old;\n\n", "");
    let files = [("shop/Types.cs", types), ("shop/app/Page.cs", above.as_str())];
    assert_eq!(named(&files, "App.Page"), ["static Shop.Order"]);
    let inside = app("", "    using Shop.Old;\n\n");
    let files = [("shop/Types.cs", types), ("shop/app/Page.cs", inside.as_str())];
    assert_eq!(named(&files, "App.Page"), NONE);
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

const PYTHON_ORDERS: (&str, &str) = (
    "shop/orders.py",
    "class Order: ...\n\n\nclass Line: ...\n\n\nclass Part: ...\n",
);

#[test]
fn a_type_of_python_can_stand_in_brackets_and_each_name_is_on_its_own_line() {
    let app = r#"from shop.orders import Line, Order, Part


class Page:
    one: (Order | Line)
    more: (
        Order
        | dict[
            str,
            Part,
        ]
    )


def total(
    orders: tuple[
        Order,
        Line,
    ],
) -> (Part): ...


def kept(order: Annotated[Order, (Line, Part), 3]): ...
"#;
    let files = [PYTHON_ORDERS, ("shop/app.py", app)];
    let all = ["static orders.Line", "static orders.Order", "static orders.Part"];
    assert_eq!(named(&files, "app.Page"), all);
    assert_eq!(named(&files, "app.total"), all);
    // What stands in brackets there is no type.
    assert_eq!(named(&files, "app.kept"), ["static orders.Order"]);
    let lines = [
        "10 Part", "17 Order", "18 Line", "20 Part", "23 Order", "5 Line", "5 Order",
    ];
    assert_eq!(written("shop/app.py", app), lines);
}

#[test]
fn a_type_of_python_that_the_module_sets_again_is_a_guess() {
    let app = |more: &str| format!("from shop.orders import Order\n\n{more}\n\ndef total(order: Order): ...\n");
    for (more, want) in [
        ("", "static orders.Order"),
        ("Order = make()\n", "inferred orders.Order"),
        ("for Order in [make()]:\n    pass\n", "inferred orders.Order"),
        ("if old:\n    Order = None\n", "static orders.Order"),
    ] {
        let text = app(more);
        let files = [PYTHON_ORDERS, ("shop/app.py", text.as_str())];
        assert_eq!(named(&files, "app.total"), [want], "{more}");
    }
}
