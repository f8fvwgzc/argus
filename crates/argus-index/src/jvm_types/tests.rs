//! What is noted of small files, each with the exact facts.

use crate::parse_generic;
use argus_core::{fact, lang, ParsedFile};

fn parse(path: &str, text: &str) -> ParsedFile {
    let lang = if path.ends_with(".kt") {
        lang::KOTLIN
    } else {
        lang::JAVA
    };
    parse_generic(path, "shop", text.as_bytes(), "", lang).unwrap()
}

/// `line name: type` of every `typed` fact.
fn typed(path: &str, text: &str) -> Vec<String> {
    let parsed = parse(path, text);
    let facts = parsed.facts.iter().filter(|f| f.kind == fact::TYPED);
    let mut found: Vec<String> = facts.map(|f| format!("{} {}: {}", f.line, f.key, f.detail)).collect();
    found.sort();
    found
}

/// `symbol key detail` of every fact of a kind.
fn facts(path: &str, text: &str, kind: &str) -> Vec<String> {
    let parsed = parse(path, text);
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id);
        symbol.map_or("?", |s| s.name.as_str())
    };
    let of_kind = parsed.facts.iter().filter(|f| f.kind == kind);
    let mut found: Vec<String> = of_kind
        .map(|f| {
            format!("{} {} {}", name(&f.symbol_id), f.key, f.detail)
                .trim_end()
                .to_string()
        })
        .collect();
    found.sort();
    found
}

/// The body of a method of a class with some fields, its first line being line 1.
fn java(body: &str) -> Vec<String> {
    let text = format!(
        "class Shop {{ private Mapper mapper; private List<Order> orders; Order last; void run(Order order, int n, String text) {{ {body} }} }}"
    );
    typed("Shop.java", &text)
}

fn kotlin(body: &str) -> Vec<String> {
    let text = format!(
        "class Shop(private val mapper: Mapper, val orders: List<Order>, plain: Plain) {{ var last: Order? = null; fun run(order: Order, n: Int, text: String, shape: Shape) {{ {body} }} }}"
    );
    typed("Shop.kt", &text)
}

#[test]
fn java_parameters_fields_and_variables_have_their_type() {
    assert_eq!(
        java("mapper.find(1); order.ship(); last.ship();"),
        ["1 last: Order", "1 mapper: Mapper", "1 order: Order"]
    );
    // The name further in is another thing.
    assert_eq!(java("{ Parcel order = pack(); order.ship(); }"), ["1 order: Parcel"]);
    assert_eq!(java("{ Parcel order = pack(); }\norder.ship();"), ["2 order: Order"]);
    // Both on one line: which of them is meant is not said.
    assert_eq!(java("order.ship(); { Parcel order = pack(); order.ship(); }"), [""; 0]);
    // Numbers, text and lists are no types of a repository.
    assert_eq!(java("text.trim(); orders.add(order); n.ship();"), [""; 0]);
}

#[test]
fn java_var_has_the_type_of_its_value() {
    assert_eq!(java("var a = new Parcel(1); a.ship();"), ["1 a: Parcel"]);
    assert_eq!(java("var a = (Parcel) order; a.ship();"), ["1 a: Parcel"]);
    assert_eq!(
        java("var a = mapper.find(1);\na.ship();"),
        ["1 mapper: Mapper", "2 a: Mapper.find()"]
    );
    assert_eq!(java("var a = find(1); a.ship();"), ["1 a: find()"]);
    assert_eq!(java("var a = Order.open(1); a.ship();"), ["1 a: Order.open()"]);
    assert_eq!(java("var a = order; a.ship();"), ["1 a: Order"]);
    assert_eq!(java("var a = orders.get(0); a.ship();"), ["1 a: Order"]);
    assert_eq!(java("var a = n > 0 ? order : last; a.ship();"), ["1 a: Order"]);
    assert_eq!(java("var a = n > 0 ? order : new Parcel(); a.ship();"), [""; 0]);
    assert_eq!(java("var a = text.trim(); a.ship();"), [""; 0]);
}

#[test]
fn java_loops_resources_and_caught_exceptions() {
    assert_eq!(java("for (Parcel p : all()) { p.ship(); }"), ["1 p: Parcel"]);
    assert_eq!(java("for (var o : orders) { o.ship(); }"), ["1 o: Order"]);
    assert_eq!(java("for (var o : all()) { o.ship(); }"), [""; 0]);
    assert_eq!(
        java("try (Reader in = open()) { in.next(); }\ncatch (Fault e) { e.show(); }"),
        ["1 in: Reader", "2 e: Fault"]
    );
    assert_eq!(java("try { } catch (Fault | Broken e) { e.show(); }"), [""; 0]);
}

#[test]
fn java_patterns_hold_where_the_condition_does() {
    assert_eq!(
        java("if (order instanceof Big last && last.grow()) {\nlast.grow(); }\nlast.ship();"),
        ["1 last: Big", "2 last: Big", "3 last: Order"]
    );
    assert_eq!(
        java("if (!(order instanceof Big b)) { return; }\nb.grow();"),
        ["2 b: Big"]
    );
    // Without the `return` there is no `b` behind it.
    assert_eq!(
        java("if (!(order instanceof Big last)) { run(); }\nlast.ship();"),
        ["2 last: Order"]
    );
    assert_eq!(
        java("if (order instanceof Big last || n > 1) {\nlast.ship(); }"),
        ["2 last: Order"]
    );
    assert_eq!(
        java("switch (order) { case Big b -> b.grow();\ncase Small(Parcel p, var q) -> { p.ship(); q.ship(); } }"),
        ["1 b: Big", "2 p: Parcel"]
    );
}

#[test]
fn java_lambdas_hide_what_is_around_them() {
    assert_eq!(java("each(last -> last.ship());"), [""; 0]);
    assert_eq!(java("each((last, n) -> last.ship());"), [""; 0]);
    assert_eq!(java("each((Parcel last) -> last.ship());"), ["1 last: Parcel"]);
    // What the list holds is written.
    assert_eq!(java("orders.forEach(o -> o.ship());"), ["1 o: Order"]);
    assert_eq!(
        java("orders.stream().filter(o -> o.isOpen()).map(p -> p.total());"),
        ["1 o: Order", "1 p: Order"]
    );
    assert_eq!(
        java("orders.stream().map(o -> pack(o)).forEach(p -> p.ship());"),
        [""; 0]
    );
}

#[test]
fn java_type_parameters_are_no_classes() {
    let text = "class Box<Item, Big extends Order> { Item item; Big big; <Local> void run(Local local, Box<Order> box) { item.ship(); big.ship(); local.ship(); box.open(); } }";
    assert_eq!(typed("Box.java", text), ["1 big: Order", "1 box: Box"]);
}

#[test]
fn java_classes_inside_classes_keep_their_fields_apart() {
    let text = "class Shop { Order order;\nclass Inner { Parcel order; void f() {\norder.ship(); } }\nvoid g() { new Task() { Label order; public void run() {\norder.print(); } };\norder.ship(); } }";
    assert_eq!(
        typed("Shop.java", text),
        ["3 order: Parcel", "5 order: Label", "6 order: Order"]
    );
}

#[test]
fn java_fields_that_something_can_ask_for_are_noted() {
    let text = "class Shop { private Mapper mapper; private Mapper asked; protected Store store, other; String name; List<Order> all;\nvoid f() { this.asked.find(); } }";
    assert_eq!(
        facts("Shop.java", text, fact::FIELD),
        ["Shop asked Mapper", "Shop other Store", "Shop store Store"]
    );
    // Lombok writes a getter for each, and a record has one for each component.
    let text = "@Data class Order { private Owner owner; private int count; } @Service class Other { private Owner owner; @Getter private Pet pet; }\nrecord Line(Order order, int count) {}";
    assert_eq!(
        facts("Order.java", text, fact::FIELD),
        ["Line order Order", "Order owner Owner", "Other pet Pet"]
    );
    let text = "@Slf4j class Shop { void f() { log.info(1); } }";
    assert_eq!(typed("Shop.java", text), ["1 log: org.slf4j.Logger"]);
}

#[test]
fn java_results_are_noted_without_what_is_taken_off() {
    let text = "class Store<T> { Order one() {} Optional<Order> maybe() {} List<Order> all() {} String name() {} void run() {} T any() {} shop.Order full() {} <O extends Order> O bound() {} Store(int n) {} }";
    assert_eq!(
        facts("Store.java", text, fact::RETURNS),
        ["bound Order", "full shop.Order", "maybe Order Optional", "one Order"]
    );
    // Two functions are one symbol here, and they do not agree.
    let text = "class Store { Order find(int n) {} Parcel find(String n) {} Order open(int n) {} Order open() {} void set(int n) {} Order set() {} }";
    assert_eq!(facts("Store.java", text, fact::RETURNS), ["open Order"]);
}

#[test]
fn java_and_kotlin_name_their_bases() {
    let text = "class A<T> extends shop.Base<Order> implements Store, Keeper<T> { Runnable r = new Runnable() {}; } interface B extends Store {} record C(int n) implements Store {}";
    assert_eq!(
        facts("A.java", text, fact::INHERITS),
        ["A Keeper<T>", "A Store", "A shop.Base<Order>", "B Store", "C Store"]
    );
    let text = "class A(n: Int) : Base<Order>(n), Store, Keeper by n\ninterface B : Store\nobject C : Store { val r = object : Other {} }";
    assert_eq!(
        facts("A.kt", text, fact::INHERITS),
        ["A Base<Order>", "A Keeper", "A Store", "B Store", "C Store"]
    );
}

#[test]
fn kotlin_properties_parameters_and_variables_have_their_type() {
    assert_eq!(
        kotlin("mapper.find(1); order.ship(); last?.ship()"),
        ["1 last: Order", "1 mapper: Mapper", "1 order: Order"]
    );
    // What the constructor takes is no property: the name is one of a base, if any.
    assert_eq!(kotlin("plain.ship()"), [""; 0]);
    assert_eq!(kotlin("val a = Parcel(1); a.ship()"), ["1 a: Parcel()"]);
    assert_eq!(kotlin("val a: Parcel = make(); a.ship()"), ["1 a: Parcel"]);
    assert_eq!(
        kotlin("val a = mapper.find(1)\na.ship()"),
        ["1 mapper: Mapper", "2 a: Mapper.find()"]
    );
    assert_eq!(kotlin("val a = orders[0]; a.ship()"), ["1 a: Order"]);
    assert_eq!(kotlin("val a = last ?: return; a.ship()"), ["1 a: Order"]);
    assert_eq!(kotlin("val a = last ?: Parcel(); a.ship()"), [""; 0]);
    assert_eq!(kotlin("val a by lazy { Parcel(1) }; a.ship()"), ["1 a: Parcel()"]);
    assert_eq!(kotlin("val a = requireNotNull(last); a.ship()"), ["1 a: Order"]);
    assert_eq!(kotlin("val a = requireAll(last); a.ship()"), ["1 a: requireAll()"]);
    assert_eq!(kotlin("val (order, b) = pair; order.ship()"), [""; 0]);
    assert_eq!(kotlin("for (o in orders) { o.ship() }"), ["1 o: Order"]);
    assert_eq!(kotlin("try { } catch (e: Fault) { e.show() }"), ["1 e: Fault"]);
}

#[test]
fn kotlin_checks_give_a_narrower_type_where_they_hold() {
    assert_eq!(
        kotlin("if (shape is Circle) { shape.roll() }\nshape.draw()"),
        ["1 shape: Circle", "2 shape: Shape"]
    );
    assert_eq!(
        kotlin("if (shape is Circle) shape.roll()\nelse shape.draw()"),
        ["1 shape: Circle", "2 shape: Shape"]
    );
    assert_eq!(
        kotlin("if (shape !is Circle) return\nshape.roll()"),
        ["2 shape: Circle"]
    );
    assert_eq!(kotlin("if (shape !is Circle) run()\nshape.draw()"), ["2 shape: Shape"]);
    assert_eq!(kotlin("if (shape is Circle || n > 1) shape.draw()"), ["1 shape: Shape"]);
    assert_eq!(kotlin("if (shape is Circle && shape.roll()) { }"), ["1 shape: Circle"]);
    assert_eq!(
        kotlin("when (shape) { is Circle -> shape.roll()\nis Square, is Star -> shape.draw() }"),
        ["1 shape: Circle", "2 shape: Shape"]
    );
    assert_eq!(kotlin("when { shape is Circle -> shape.roll() }"), ["1 shape: Circle"]);
    assert_eq!(kotlin("require(shape is Circle)\nshape.roll()"), ["2 shape: Circle"]);
}

#[test]
fn kotlin_lambdas_have_names_of_their_own() {
    assert_eq!(kotlin("each { it.ship() }"), [""; 0]);
    assert_eq!(kotlin("each { order -> order.ship() }"), [""; 0]);
    assert_eq!(kotlin("orders.forEach { it.ship() }"), ["1 it: Order"]);
    assert_eq!(
        kotlin("orders.filter { o -> o.isOpen() }.map { p -> p.total() }"),
        ["1 o: Order", "1 p: Order"]
    );
    assert_eq!(kotlin("order.let { it.ship() }"), ["1 it: Order", "1 order: Order"]);
    // Inside, `last` can be one that the order has. A parameter comes before it.
    assert_eq!(
        kotlin("order.apply {\nlast.ship()\norder.ship() }"),
        ["1 order: Order", "3 order: Order"]
    );
    assert_eq!(kotlin("with(order) { last.ship() }"), [""; 0]);
}

#[test]
fn kotlin_functions_added_to_a_type_have_its_names() {
    let text = "val store = Store()\nclass Shop(val mapper: Mapper) {\nfun Order.run(p: Parcel) { mapper.find(1); p.ship() }\nfun f() { mapper.find(1); store.load() } }";
    assert_eq!(
        typed("Shop.kt", text),
        ["3 p: Parcel", "4 mapper: Mapper", "4 store: Store()"]
    );
}

#[test]
fn kotlin_fields_and_results() {
    let text = "typealias Repo = OrderRepository\nclass Shop(private val mapper: Mapper, val store: Store, plain: Plain) {\nprivate val asked: Repo = make()\nval made = Order(plain)\nval count = 1\nfun one() = Order(1)\nfun two(): Order? = null\nfun three() { }\nfun all(): List<Order> = listOf()\nfun later(): Deferred<Order> = make()\nfun f() { this.asked.find() }\ncompanion object { val shared = Store()\nfun create(): Shop = Shop(1)\n}\n}";
    assert_eq!(
        facts("Shop.kt", text, fact::FIELD),
        [
            "Shop asked OrderRepository",
            "Shop made Order()",
            "Shop shared Store()",
            "Shop store Store"
        ]
    );
    assert_eq!(
        facts("Shop.kt", text, fact::RETURNS),
        ["create Shop", "later Order Deferred", "one Order()", "two Order"]
    );
}

#[test]
fn a_chain_over_several_lines_starts_where_it_starts() {
    let parsed = parse(
        "Shop.java",
        "class Shop { void f(Mapper mapper) {\nmapper\n  .find(1)\n  .ship();\nmapper // all\n  .open()\n  .ship();\n} }",
    );
    let receivers: Vec<(&str, &str)> = parsed
        .calls
        .iter()
        .map(|c| (c.name.as_str(), c.receiver.as_str()))
        .collect();
    assert_eq!(
        receivers,
        [
            ("find", "mapper"),
            ("ship", "mapper.find(1)"),
            ("open", "all"),
            ("ship", ".open()")
        ]
    );
}
