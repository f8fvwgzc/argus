//! Java and Kotlin: fields, parameters, what is made and returned, interfaces,
//! and what Lombok and records add.

use super::{calls, facts};
use argus_core::fact;

const ORDER: (&str, &str) = (
    "m/Order.java",
    "package shop.m;\n@Data\npublic class Order extends Base {\n  private Parcel parcel;\n  public void ship() {}\n}\n",
);
const PARCEL: (&str, &str) = (
    "m/Parcel.java",
    "package shop.m;\npublic record Parcel(String code, Order order) {\n  public void ship() {}\n  public void weigh() {}\n}\n",
);
const BASE: (&str, &str) = (
    "m/Base.java",
    "package shop.m;\npublic abstract class Base {\n  protected Parcel spare;\n  public void store() {}\n}\n",
);
const STORE: (&str, &str) = (
    "m/Store.java",
    "package shop.m;\npublic interface Store {\n  Order first();\n  void store();\n}\n",
);
const FILES: (&str, &str) = (
    "m/Files.java",
    "package shop.m;\npublic class Files implements Store {\n  public Order first() { return null; }\n  public void store() {}\n}\n",
);

/// A method `run` of a class in another package with these fields.
fn java(body: &str) -> Vec<String> {
    let text = format!(
        "package shop.web;\nimport shop.m.*;\nimport org.lib.Cache;\npublic class Shop {{\n  private final Store orders;\n  private Cache cache;\n  void run(Order order, List<Order> all, Object any) {{\n    {body}\n  }}\n}}\n"
    );
    calls(
        &[ORDER, PARCEL, BASE, STORE, FILES, ("web/Shop.java", &text)],
        "Shop.run",
    )
}

#[test]
fn java_the_type_says_which_class_is_called() {
    assert_eq!(java("order.ship();"), ["static Order.ship"]);
    assert_eq!(java("order.store();"), ["static Base.store"]);
    assert_eq!(java("for (Order o : all) { o.ship(); }"), ["static Order.ship"]);
    assert_eq!(
        java("if (any instanceof Parcel p) { p.ship(); }"),
        ["static Parcel.ship"]
    );
    assert_eq!(java("((Parcel) any).ship();"), ["static Parcel.ship"]);
    assert_eq!(
        java("new Parcel(null, null).ship();"),
        ["static Parcel.Parcel", "static Parcel.ship"]
    );
    // The accessor of a record, and the getter that Lombok writes.
    assert_eq!(java("order.getParcel().ship();"), ["static Parcel.ship"]);
    assert_eq!(java("order.getParcel().order().ship();"), ["static Order.ship"]);
    // What an interface has, and the one class that has it.
    assert_eq!(java("orders.store();"), ["inferred Files.store", "static Store.store"]);
    assert_eq!(
        java("this.orders.first().ship();"),
        ["inferred Files.first", "static Order.ship", "static Store.first"]
    );
}

#[test]
fn an_interface_with_two_classes_leads_to_its_own_method_alone() {
    let java =
        "package shop.web;\nimport shop.m.*;\nclass Shop {\n  void run(Store store) {\n    store.store();\n  }\n}\n";
    let kotlin =
        "package shop.web\nimport shop.m.*\nclass Shop {\n  fun run(store: Store) {\n    store.store()\n  }\n}\n";
    let second = "package shop.m;\npublic class Cellar implements Store {\n  public Order first() { return null; }\n  public void store() {}\n}\n";
    for (path, text) in [("web/Shop.java", java), ("web/Shop.kt", kotlin)] {
        let with = |more: &str| calls(&[ORDER, STORE, FILES, (more, second), (path, text)], "Shop.run");
        assert_eq!(with("m/Cellar.java"), ["static Store.store"], "{path}");
        // One that only the tests have is not what runs.
        let one = ["inferred Files.store", "static Store.store"];
        assert_eq!(with("src/test/java/m/Cellar.java"), one, "{path}");
    }
}

#[test]
fn java_what_has_another_type_is_not_called() {
    // `weigh` is of one class alone, which neither of these is.
    assert_eq!(java("order.weigh();"), [""; 0]);
    assert_eq!(java("cache.weigh();"), [""; 0]);
    // An inner name hides the outer one.
    assert_eq!(java("{ Cache order = cache; order.weigh(); }"), [""; 0]);
    assert_eq!(java("all.forEach(cache -> cache.ship());"), ["static Order.ship"]);
    // Of this one nothing is written.
    assert_eq!(java("var x = any.find(); x.weigh();"), ["inferred Parcel.weigh"]);
    assert_eq!(java("var x = any.find(); x.ship();"), ["unresolved unresolved:ship"]);
}

#[test]
fn a_field_of_a_base_class_is_hidden_by_a_variable() {
    let order = |body: &str| {
        let text = format!(
            "package shop.m;\npublic class Order extends Base {{\n  void run(Object any) {{\n    {body}\n  }}\n}}\n"
        );
        let files = [
            ("m/Order.java", text.as_str()),
            PARCEL,
            BASE,
            ("m/Box.java", "package shop.m;\nclass Box { void weigh() {} }\n"),
        ];
        (calls(&files, "Order.run"), facts("m/Order.java", &text, fact::BOUND))
    };
    assert_eq!(
        order("spare.weigh();"),
        (vec!["static Parcel.weigh".to_string()], vec![])
    );
    let (hidden, facts) = order("var spare = any.find(); spare.weigh();");
    assert_eq!(hidden, ["unresolved unresolved:weigh"]);
    assert_eq!(facts, ["4 any value", "4 spare value"]);
}

#[test]
fn kotlin_the_type_says_which_class_is_called() {
    let kotlin = |body: &str| {
        let text = format!(
            "package shop.web\nimport shop.m.*\nimport org.lib.Cache\nclass Shop(private val orders: Store, val cache: Cache) {{\n  fun run(order: Order, any: Any) {{\n    {body}\n  }}\n}}\n"
        );
        calls(&[ORDER, PARCEL, BASE, STORE, FILES, ("web/Shop.kt", &text)], "Shop.run")
    };
    assert_eq!(kotlin("order.ship()"), ["static Order.ship"]);
    assert_eq!(kotlin("order.parcel!!.ship()"), ["static Parcel.ship"]);
    assert_eq!(kotlin("orders.store()"), ["inferred Files.store", "static Store.store"]);
    assert_eq!(kotlin("if (any is Parcel) any.ship()"), ["static Parcel.ship"]);
    assert_eq!(
        kotlin("val o = requireNotNull(orders.first())\n    o.ship()"),
        ["inferred Files.first", "static Order.ship", "static Store.first"]
    );
    assert_eq!(kotlin("cache.weigh()"), [""; 0]);
    assert_eq!(kotlin("order.weigh()"), [""; 0]);
}
