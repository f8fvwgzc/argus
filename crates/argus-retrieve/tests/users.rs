//! Who uses a thing, in a few words: what stands behind a hit of a search and below the
//! heading of a source.
use argus_core::NodeRec;
use argus_retrieve::*;
use argus_store::{GraphStore, Store};

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

/// The one symbol of a file with this name.
fn thing(store: &Store, path: &str, name: &str) -> NodeRec {
    let mut found = store.symbols_of_file(path).unwrap();
    found.retain(|n| n.name == name && (n.kind != "module" || path.contains(name)));
    let of_a_kind = |n: &NodeRec| n.kind != "module";
    if found.iter().any(of_a_kind) {
        found.retain(of_a_kind);
    }
    assert_eq!(found.len(), 1, "{path} {name}: {found:?}");
    found.remove(0)
}

/// What is said of these things, asked all at once. Asked one by one it is the same.
fn said(store: &Store, things: &[(&str, &str)]) -> Vec<String> {
    let nodes: Vec<NodeRec> = things.iter().map(|(path, name)| thing(store, path, name)).collect();
    let together: Vec<String> = users(store, &nodes).unwrap().iter().map(Users::with_places).collect();
    let alone = nodes
        .iter()
        .map(|n| users(store, std::slice::from_ref(n)).unwrap()[0].with_places());
    assert_eq!(together, alone.collect::<Vec<_>>());
    together
}

#[test]
fn files_that_use_a_component_are_counted_and_tests_are_told_apart() {
    let page = |name: &str| {
        format!(
            "import {{ Button }} from '../ui/Button';\n\nexport function {name}() {{\n  return <Button label=\"{name}\" />;\n}}\n"
        )
    };
    let (cart, home, pay) = (page("Cart"), page("Home"), page("Pay"));
    let (_dir, store) = indexed(&[
        (
            "src/ui/Button.tsx",
            "export function Button({ label }: { label: string }) {\n  return <button>{shout(label)}</button>;\n}\n\
             function shout(label: string): string {\n  return label.length > 9 ? shout(label.slice(1)) : label;\n}\n\
             export function Forgotten() {\n  return null;\n}\n",
        ),
        ("src/pages/Cart.tsx", &cart),
        ("src/pages/Home.tsx", &home),
        ("src/pages/Pay.tsx", &pay),
        (
            "src/ui/Button.test.tsx",
            "import { Button } from './Button';\n\ntest('shows a label', () => {\n  render(<Button label=\"a\" />);\n});\n",
        ),
    ]);
    let file = "src/ui/Button.tsx";
    assert_eq!(
        said(&store, &[(file, "Button"), (file, "shout"), (file, "Forgotten")]),
        [
            "used by 3 files (src/pages/Cart.tsx, src/pages/Home.tsx and 1 more) and by tests in 1 file (src/ui/Button.test.tsx)",
            // That it calls itself is no use of it.
            "used in its own file",
            "the graph knows no user",
        ]
    );
}

#[test]
fn a_class_is_used_by_who_uses_its_methods_and_a_link_by_name_alone_is_a_perhaps() {
    let (_dir, store) = indexed(&[
        (
            "shop/cart.py",
            "class Cart:\n    def add_line(self, line):\n        self.lines.append(line)\n\n    def empty_out(self):\n        self.lines = []\n",
        ),
        (
            "shop/orders.py",
            "def reorder(cart, order):\n    for line in order.lines:\n        cart.add_line(line)\n",
        ),
        (
            "shop/till.py",
            "from shop.cart import Cart\n\n\ndef open_till():\n    cart = Cart()\n    cart.empty_out()\n    return cart\n",
        ),
        ("tests/test_cart.py", "from shop.cart import Cart\n\n\ndef test_empty_out():\n    Cart().empty_out()\n"),
    ]);
    let file = "shop/cart.py";
    assert_eq!(
        said(&store, &[(file, "Cart"), (file, "add_line"), (file, "empty_out")]),
        [
            "used by 1 file (shop/till.py) and by tests in 1 file (tests/test_cart.py), perhaps also by 1 file (shop/orders.py)",
            "perhaps used by 1 file (shop/orders.py)",
            "used by 1 file (shop/till.py) and by tests in 1 file (tests/test_cart.py)",
        ]
    );
}

#[test]
fn a_handler_and_a_method_of_an_interface_are_not_told_as_without_a_user() {
    let (_dir, store) = indexed(&[
        (
            "shop/routes.py",
            "from fastapi import APIRouter\n\nrouter = APIRouter()\n\n\n@router.get(\"/orders\")\ndef list_orders():\n    return []\n",
        ),
        (
            "src/provider.ts",
            "export interface Provider {\n  refund(id: string): void;\n}\n",
        ),
        (
            "src/stripe.ts",
            "import { Provider } from './provider';\n\nexport class Stripe implements Provider {\n  refund(id: string): void {\n    console.log(id);\n  }\n}\n",
        ),
        (
            "src/invoice.ts",
            "import { Provider } from './provider';\n\nexport class Invoice implements Provider {\n  refund(id: string): void {\n    console.log(id);\n  }\n}\n",
        ),
        (
            "src/orders.ts",
            "import { Provider } from './provider';\n\nexport function cancel(provider: Provider, id: string): void {\n  provider.refund(id);\n}\n",
        ),
    ]);
    assert_eq!(
        said(
            &store,
            &[
                ("shop/routes.py", "list_orders"),
                ("src/stripe.ts", "refund"),
                ("src/provider.ts", "refund")
            ]
        ),
        [
            "handles `GET /orders`",
            "perhaps used by 1 file (src/orders.ts) through `Provider.refund`",
            "used by 1 file (src/orders.ts)",
        ]
    );
}

/// `clean` of three things: which one a call means is not known. A script in another language
/// does not call them.
#[test]
fn calls_whose_target_is_not_known_are_told_beside_the_users() {
    let cleaner = |class: &str| format!("class {class}:\n    def clean(self, text):\n        return text\n");
    let (rows, tags) = (cleaner("Rows"), cleaner("Tags"));
    let (_dir, store) = indexed(&[
        ("shop/rows.py", &rows),
        ("shop/tags.py", &tags),
        (
            "shop/app.py",
            "from shop.rows import Rows\n\n\ndef first(text):\n    return Rows().clean(text)\n\n\n\
             def second(tool, text):\n    return tool.clean(text)\n\n\ndef third(tool, text):\n    return tool.clean(text)\n",
        ),
        (
            "web/clean.ts",
            "export class Sheet {\n  clean(): void {}\n}\nexport class Page {\n  clean(): void {}\n}\n\
             export function all(tool: any): void {\n  tool.clean();\n}\n",
        ),
    ]);
    assert_eq!(
        said(
            &store,
            &[
                ("shop/rows.py", "clean"),
                ("shop/tags.py", "clean"),
                ("shop/tags.py", "Tags")
            ]
        ),
        [
            "used by 1 file (shop/app.py); 2 calls of this name have no known target",
            "the graph knows no user; 2 calls of this name have no known target",
            // Nobody names the class.
            "the graph knows no user",
        ]
    );
    // The impact counts the same ones, and not the call of the other language.
    let clean = thing(&store, "shop/tags.py", "clean");
    let found = impact(&store, std::slice::from_ref(&clean.id), &WalkOptions::default()).unwrap();
    let places = found.same_name_places.iter().map(|p| format!("{}:{}", p.path, p.line));
    assert_eq!(places.collect::<Vec<_>>(), ["shop/app.py:9", "shop/app.py:13"]);
    assert_eq!(found.same_name, 2);
    let text = render_deps(&dependencies(&store, &clean.id).unwrap().unwrap(), "c0ffee", 2000);
    assert_eq!(
        text,
        "# Dependencies of shop/tags.py:2-3  method Tags.clean  def clean(self, text)\n\
         No edges in the graph.\n\
         2 more call(s) name `clean` and their target is not known: shop/app.py:9, shop/app.py:13\n\
         commit c0ffee\n"
    );
}

const STORES: &str = "\
class Store:
    def __init__(self, path):
        self.path = path


class Memory(Store):
    pass


class Disk(Store):
    def __init__(self, path):
        super().__init__(path)


class Unused:
    def __init__(self):
        self.path = None
";

fn stores() -> (tempfile::TempDir, Store) {
    indexed(&[
        ("shop/stores.py", STORES),
        (
            "shop/app.py",
            "from shop.stores import Memory\n\n\ndef start():\n    return Memory(\"a\")\n",
        ),
        (
            "shop/admin.py",
            "from shop.stores import Disk\n\n\ndef repair():\n    return Disk(\"b\")\n",
        ),
    ])
}

/// The constructor of a class.
fn constructor(store: &Store, class: &str) -> NodeRec {
    let mut found = store.symbols_of_file("shop/stores.py").unwrap();
    found.retain(|n| n.qualified_name.ends_with(&format!(".{class}.__init__")));
    found.remove(0)
}

#[test]
fn who_makes_an_object_uses_the_constructor_that_runs_for_it() {
    let (_dir, store) = stores();
    let of = ["Store", "Disk", "Unused"].map(|class| constructor(&store, class));
    let told: Vec<String> = users(&store, &of).unwrap().iter().map(Users::with_places).collect();
    assert_eq!(
        told,
        [
            // `Memory` has no constructor of its own, and `Disk` calls this one.
            "used by 1 file (shop/app.py)",
            "used by 1 file (shop/admin.py)",
            "the graph knows no user",
        ]
    );
    // The class above is not made there.
    let classes = [("shop/stores.py", "Store"), ("shop/stores.py", "Memory")];
    assert_eq!(
        said(&store, &classes),
        ["used in its own file", "used by 1 file (shop/app.py)"]
    );
}

const BELOW: &str = "\
from dataclasses import dataclass

from shop import stores
from shop.stores import Memory, Store


class Clock:
    pass


class First(stores.Store, Clock):
    pass


class Late(Clock, Store):
    pass


class Mixed(Memory, Clock):
    pass


class Small(Memory):  # one, not two
    pass


@dataclass
class Row(Store):
    name: str
";

/// `Clock` can get a constructor from elsewhere, and `@dataclass` writes one.
#[test]
fn a_class_with_another_constructor_in_reach_does_not_use_the_one_above() {
    let made = |class: &str| format!("from shop.below import {class}\n\n\ndef make():\n    return {class}(\"a\")\n");
    let files = ["First", "Late", "Mixed", "Small", "Row"].map(|class| (format!("shop/make_{class}.py"), made(class)));
    let mut all = vec![("shop/stores.py", STORES), ("shop/below.py", BELOW)];
    all.extend(files.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    let (_dir, store) = indexed(&all);
    let of = constructor(&store, "Store");
    let told = &users(&store, std::slice::from_ref(&of)).unwrap()[0];
    assert_eq!(
        told.with_places(),
        "used by 2 files (shop/make_First.py, shop/make_Small.py)"
    );
}

#[test]
fn a_change_of_a_constructor_reaches_who_makes_an_object() {
    let (_dir, store) = stores();
    let of = constructor(&store, "Store");
    let found = impact(&store, std::slice::from_ref(&of.id), &WalkOptions::default()).unwrap();
    let text = render_impact(&found, "", 3000);
    assert!(
        text.contains("hop 1 shop/app.py: start 4-5 at 5\nhop 1 shop/stores.py: Disk.__init__ 11-12 at 12\nhop 2 shop/admin.py: repair 4-5\n"),
        "{text}"
    );
    let flow = trace(&store, &of.id, false, &WalkOptions::default()).unwrap().unwrap();
    let steps: Vec<&str> = flow.steps.iter().map(|s| s.node.name.as_str()).collect();
    assert_eq!(steps, ["start", "__init__", "repair"]);
    let deps = dependencies(&store, &of.id).unwrap().unwrap();
    let used_by: Vec<&str> = deps.used_by.iter().map(|(_, n)| n.name.as_str()).collect();
    assert_eq!(used_by, ["start", "__init__"]);
}
