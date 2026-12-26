//! Calls of what a function hands back: `const { addItem } = useCart()`, and `cart.addItem()` with
//! `const cart = useCart()`.

use super::calls;

const STORE: (&str, &str) = (
    "src/store.ts",
    r#"export class Store {
  save(): void {}
}
export class Cache {
  save(): void {}
}
export function track(): void {}
"#,
);

const CART: &str = r#"import { Store, track } from './store';
export function useCart() {
  const store = new Store();
  const addItem = (id: string) => {};
  function clear() {}
  function reset() {}
  return { addItem, empty: clear, track, store, more: { clear }, count() {} };
}
"#;

/// Functions elsewhere that are called like those of the cart, so that a name says nothing.
const OTHERS: (&str, &str) = (
    "src/others.ts",
    "export function addItem() {}\nexport function clear() {}\nexport function empty() {}\nexport function save() {}\n",
);

const IMPORT: &str = "import { useCart } from './cart';";

const NONE: [&str; 0] = [];

/// What `body` calls in a component, besides `useCart` itself. `cart` stands in
/// `src/cart.ts`.
fn component(cart: &str, import: &str, body: &str) -> Vec<String> {
    let page = format!("{import}\nexport async function Page(props: any) {{\n{body}\n}}\n");
    let files = [STORE, OTHERS, ("src/cart.ts", cart), ("src/page.ts", page.as_str())];
    let mut found = calls(&files, "page.Page");
    found.retain(|call| call != "static cart.useCart");
    found
}

#[test]
fn a_function_that_another_one_hands_back() {
    for (body, found) in [
        (
            "const { addItem } = useCart();\naddItem('1');",
            "static useCart.addItem",
        ),
        (
            "const { addItem: put } = useCart();\nput('1');",
            "static useCart.addItem",
        ),
        ("const { empty } = useCart();\nempty();", "static useCart.clear"),
        ("const { track } = useCart();\ntrack();", "static store.track"),
        ("const cart = useCart();\ncart.addItem('1');", "static useCart.addItem"),
        ("const cart = useCart();\ncart.more.clear();", "static useCart.clear"),
        (
            "const cart = useCart();\nconst { addItem } = cart;\naddItem('1');",
            "static useCart.addItem",
        ),
        (
            "const addItem = useCart().addItem;\naddItem('1');",
            "static useCart.addItem",
        ),
        ("useCart().addItem('1');", "static useCart.addItem"),
        (
            "const { addItem } = useCart();\nprops.on(() => addItem('1'));",
            "static useCart.addItem",
        ),
    ] {
        assert_eq!(component(CART, IMPORT, body), [found], "{body}");
    }
    // Under another name, and as the default.
    let body = "const { addItem } = cart();\naddItem('1');";
    let import = "import { useCart as cart } from './cart';";
    assert_eq!(component(CART, import, body), ["static useCart.addItem"]);
    let cart = CART.replace("export function", "export default function");
    assert_eq!(
        component(&cart, "import cart from './cart';", body),
        ["static useCart.addItem"]
    );
}

#[test]
fn an_object_that_a_function_hands_back_has_a_type() {
    for body in [
        "const { store } = useCart();\nstore.save();",
        "const { store: kept } = useCart();\nkept.save();",
        "const cart = useCart();\ncart.store.save();",
    ] {
        assert_eq!(component(CART, IMPORT, body), ["static Store.save"], "{body}");
    }
}

#[test]
fn a_function_of_every_kind_hands_it_back() {
    let body = "const { addItem } = await useCart();\naddItem();";
    for cart in [
        "export const useCart = () => { function addItem() {} return { addItem }; };",
        "export const useCart = () => { const addItem = () => {}; return { addItem } as const; };",
        "export const useCart = function () { function addItem() {} return { addItem }; };",
        "export async function useCart() { function addItem() {} return { addItem }; }",
        "export async function useCart(): Promise<Cart> { function addItem() {} return { addItem }; }",
        "function useCart() { function addItem() {} return { addItem }; }\nexport { useCart };",
        "export function useCart(a: string) { if (!a) { return null; } function addItem() {} return { addItem }; }",
        "export function useCart() { function addItem() {} try { return { addItem }; } finally { addItem(); } }",
    ] {
        assert_eq!(component(cart, IMPORT, body), ["static useCart.addItem"], "{cart}");
    }
    // One of the module itself.
    let cart = "function addItem() {}\nexport const useCart = () => ({ addItem });";
    assert_eq!(component(cart, IMPORT, body), ["static cart.addItem"]);
}

#[test]
fn in_the_same_file() {
    let page = r#"function useCart() { function addItem() {} return { addItem }; }
export function Page() { const { addItem } = useCart(); addItem(); }
"#;
    assert_eq!(
        calls(&[OTHERS, ("src/page.ts", page)], "page.Page"),
        ["static page.useCart", "static useCart.addItem"]
    );
    // JavaScript, as a module that is loaded.
    let cart = "exports.useCart = function () { function addItem() {} return { addItem }; };\n";
    let page =
        "const { useCart } = require('./cart');\nfunction Page() { const { addItem } = useCart(); addItem(); }\n";
    let files = [OTHERS, ("src/cart.js", cart), ("src/page.js", page)];
    assert_eq!(
        calls(&files, "page.Page"),
        ["static cart.useCart", "static useCart.addItem"]
    );
}

#[test]
fn what_is_not_handed_back_is_not_certain() {
    for (body, found) in [
        // It is there, and nobody gets it.
        ("const { reset } = useCart();\nreset();", vec![]),
        // Written in the object, where a function is no symbol.
        ("const { count } = useCart();\ncount();", vec![]),
        ("const cart = useCart();\ncart.count();", vec![]),
        // The variable can hold another function.
        (
            "let { addItem } = useCart();\naddItem = props.addItem;\naddItem();",
            vec!["unresolved unresolved:addItem"],
        ),
        (
            "const { addItem = props.addItem } = useCart();\naddItem();",
            vec!["unresolved unresolved:addItem"],
        ),
        (
            "const { addItem } = props;\naddItem();",
            vec!["unresolved unresolved:addItem"],
        ),
        // The parameter hides it.
        (
            "const { addItem } = useCart();\nprops.on((addItem) => addItem());",
            vec!["unresolved unresolved:addItem"],
        ),
    ] {
        assert_eq!(component(CART, IMPORT, body), found, "{body}");
    }
}

#[test]
fn what_a_function_of_a_library_hands_back_is_not_of_the_repository() {
    let package = (
        "package.json",
        r#"{ "name": "shop", "dependencies": { "cart-library": "1.0.0" } }"#,
    );
    let page = r#"import { useCart } from 'cart-library';
export function Page() {
  const { addItem } = useCart();
  addItem();
  const cart = useCart();
  cart.clear();
}
"#;
    let files = [package, STORE, OTHERS, ("src/cart.ts", CART), ("src/page.ts", page)];
    assert_eq!(calls(&files, "page.Page"), NONE);
}

#[test]
fn what_a_library_hands_on_can_be_of_the_repository() {
    let package = (
        "package.json",
        r#"{ "name": "shop", "dependencies": { "react": "19.0.0" } }"#,
    );
    let cart = r#"import { createContext, useContext } from 'react';
export const Cart = createContext(null);
export function CartProvider() { function addItem() {} return Cart.Provider({ value: { addItem } }); }
export function useCart() { const cart = useContext(Cart); if (!cart) { throw new Error(); } return cart; }
"#;
    for body in [
        "const { addItem } = useCart();\naddItem();",
        "const cart = useCart();\ncart.addItem();",
    ] {
        let page = format!("{IMPORT}\nexport function Page() {{\n{body}\n}}\n");
        let files = [package, ("src/cart.ts", cart), ("src/page.ts", page.as_str())];
        assert_eq!(
            calls(&files, "page.Page"),
            ["inferred CartProvider.addItem", "static cart.useCart"],
            "{body}"
        );
    }
    // Straight from the context.
    for (body, found) in [
        (
            "const { addItem } = useContext(Cart);\naddItem();",
            vec!["inferred CartProvider.addItem"],
        ),
        (
            "const cart = useContext(Cart);\ncart.addItem();",
            vec!["inferred CartProvider.addItem"],
        ),
        // What another function of a library gives is of that library.
        ("const { addItem } = useState(Cart);\naddItem();", vec![]),
        ("const cart = useState(Cart);\ncart.addItem();", vec![]),
    ] {
        let import = "import { useContext, useState } from 'react';\nimport { Cart } from './cart';";
        for path in ["src/page.ts", "src/page.js"] {
            let page = format!("{import}\nexport function Page() {{\n{body}\n}}\n");
            let files = [package, ("src/cart.ts", cart), (path, page.as_str())];
            assert_eq!(calls(&files, "page.Page"), found, "{path}: {body}");
        }
    }
    // An object of a class of a library is none of the repository.
    let cart = "import { Cart } from 'react';\nexport function useCart() { return new Cart(); }";
    let page = format!("{IMPORT}\nexport function Page() {{ const cart = useCart(); cart.addItem(); }}\n");
    let others = ("src/items.ts", "export class Items { addItem() {} }");
    let files = [package, others, ("src/cart.ts", cart), ("src/page.ts", page.as_str())];
    assert_eq!(calls(&files, "page.Page"), ["static cart.useCart"]);
}

#[test]
fn a_function_that_can_give_something_else_is_not_certain() {
    let body = "const { addItem } = useCart();\naddItem();";
    for cart in [
        "export function useCart(a) { function addItem() {} if (a) { return a; } return { addItem }; }",
        "export function useCart(a) { function addItem() {} return { addItem, ...a }; }",
        "export function useCart(a) { let addItem = () => {}; addItem = a; return { addItem }; }",
        "export function useCart(addItem) { return { addItem }; }",
        "export let useCart = () => { function addItem() {} return { addItem }; };\nuseCart = globalThis.useCart;",
        "import { memo } from './store';\nexport const useCart = memo(() => { function addItem() {} return { addItem }; });",
        "export function* useCart() { function addItem() {} return { addItem }; }",
    ] {
        let found = component(cart, IMPORT, body);
        assert!(
            !found.iter().any(|call| call.starts_with("static")),
            "{cart}: {found:?}"
        );
    }
}

#[test]
fn a_function_without_a_written_type_gives_an_object_of_a_class() {
    let body = "const store = useCart();\nstore.save();";
    let import = "import { Store, Cache } from './store';";
    for cart in [
        "export function useCart() { return new Store(); }",
        "export const useCart = () => new Store();",
        "const shared = new Store();\nexport function useCart() { return shared; }",
        "export function useCart(a: string) { if (a) { return null; } return new Store(); }",
        "export function useCart() { return open(); }\nfunction open() { return new Store(); }",
    ] {
        let cart = format!("{import}\n{cart}");
        assert_eq!(component(&cart, IMPORT, body), ["static Store.save"], "{cart}");
    }
    // Through one that waits for the other.
    let cart = format!(
        "{import}\nasync function open() {{ return new Store(); }}\nexport const useCart = async () => await open();"
    );
    let waiting = "const store = await useCart();\nstore.save();";
    assert_eq!(component(&cart, IMPORT, waiting), ["static Store.save"]);
    for cart in [
        "export function useCart(a) { if (a) { return new Cache(); } return new Store(); }",
        "export function useCart(a) { if (a) { return a; } return new Store(); }",
        "export let useCart = () => new Store();\nuseCart = () => new Cache();",
        "export function useCart() { return Store; }",
    ] {
        let cart = format!("{import}\n{cart}");
        let found = component(&cart, IMPORT, body);
        assert_eq!(found, ["unresolved unresolved:save"], "{cart}");
    }
}
