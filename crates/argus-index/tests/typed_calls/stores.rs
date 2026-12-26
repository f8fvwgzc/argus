//! Calls of what the stores of an app have: `const { addItem } = useCart()` of zustand,
//! `cart.addItem()` with a store of Pinia.

use super::{calls, links};
use argus_core::EdgeType;

const NONE: [&str; 0] = [];

/// A store of zustand.
const CART: &str = r#"import { create } from "zustand";
import { devtools, persist } from "zustand/middleware";
export const useCart = create()(devtools(persist((set, get) => ({
  items: [],
  addItem: (item) => set({ items: [...get().items, item] }),
  clear: () => set({ items: [] }),
  drawer: { open: () => set({ isOpen: true }) },
  restart: () => { get().clear(); get().drawer.open(); get().items.addItem(); },
  many: () => { get().clear(); get().addItem(1); },
  reload: () => { const { clear, addItem: add } = get(); clear(); add(1); },
  again: () => { const cart = get(); cart.clear(); },
  empty: () => useCart.getState().clear(),
  twice: () => { const get = make(); get().clear(); },
}), { name: "cart" })));
export const wipe = () => useCart.getState().clear();
export const useClear = () => useCart((s) => s.clear);
export const useDrawer = () => useCart((s) => s.drawer);
export default useCart;
"#;

/// What a function calls whose file imports the store in some way.
fn page(import: &str, body: &str) -> Vec<String> {
    let page = format!("{import}\nexport function Page() {{\n{body}\n}}\n");
    let files = [
        ("src/cart.ts", CART),
        (
            "src/index.ts",
            "export { useCart, useCart as useBasket } from './cart';\nexport * as all from './cart';\n",
        ),
        ("src/page.ts", page.as_str()),
    ];
    let mut found = calls(&files, "page.Page");
    // That the hook is called is known without it.
    found.retain(|call| !call.starts_with("static cart.use"));
    found
}

#[test]
fn what_a_store_has_is_found_wherever_it_is_taken_from() {
    let import = "import { useCart } from './cart';";
    for body in [
        "const addItem = useCart((s) => s.addItem);\naddItem(1);",
        "const add = useCart(state => state.addItem);\nadd(1);",
        "const { addItem } = useCart();\naddItem(1);",
        "const { addItem: add } = useCart();\nreturn () => add(1);",
        "const { addItem } = useCart((s) => s);\naddItem(1);",
        "const cart = useCart();\ncart.addItem(1);",
        "useCart.getState().addItem(1);",
        "const { addItem } = useCart.getState();\naddItem(1);",
        "const cart = useCart.getState();\ncart.addItem(1);",
        "const addItem = useCart.getState().addItem;\naddItem(1);",
    ] {
        assert_eq!(page(import, body), ["static useCart.addItem"], "{body}");
    }
    let body = "const { addItem } = useCart();\naddItem(1);\nuseCart.getState().clear();";
    for (import, body) in [
        ("import { useCart } from '.';", body.to_string()),
        ("import useCart from './cart';", body.to_string()),
        (
            "import { useCart as useStore } from './cart';",
            body.replace("useCart", "useStore"),
        ),
        (
            "import { useBasket } from './index';",
            body.replace("useCart", "useBasket"),
        ),
    ] {
        let want = ["static useCart.addItem", "static useCart.clear"];
        assert_eq!(page(import, &body), want, "{import}");
    }
}

#[test]
fn functions_in_an_object_of_the_store_are_found_through_it() {
    let import = "import { useCart, useDrawer } from './cart';";
    for body in [
        "const drawer = useCart((s) => s.drawer);\ndrawer.open();",
        "const { open } = useCart((s) => s.drawer);\nopen();",
        "const open = useCart((s) => s.drawer.open);\nopen();",
        "const { drawer } = useCart();\ndrawer.open();",
        "useCart.getState().drawer.open();",
        "const { open } = useDrawer();\nopen();",
    ] {
        assert_eq!(page(import, body), ["static drawer.open"], "{body}");
    }
}

#[test]
fn what_a_selector_puts_in_an_object_is_found_under_its_names() {
    let import = "import { useCart } from './cart';\nimport { useShallow } from 'zustand/react/shallow';\n\
        import { useShallow as mine } from './shallow';\nimport { choose, shallow } from 'a-library';";
    let both = ["static useCart.addItem", "static useCart.clear"];
    for body in [
        "const { addItem, clear } = useCart((s) => ({ addItem: s.addItem, clear: s.clear }), shallow);\naddItem(1);\nclear();",
        "const { add, items, clear } = useCart(useShallow((s) => ({ items: s.items, add: s.addItem, clear: s.clear })));\nadd(1);\nclear();",
        "const { addItem, clear } = useCart(useShallow(({ addItem, clear }) => ({ addItem, clear })));\naddItem(1);\nclear();",
        "const add = useCart(({ addItem }) => addItem);\nconst empty = useCart(({ clear: all }) => all);\nadd(1);\nempty();",
        "const add = useCart(useShallow((s) => s.addItem));\nadd(1);\nuseCart.getState().clear();",
        "const { clear, addItem } = useCart((s) => ({ ...s.items, clear: s.clear, addItem: s.addItem }));\naddItem(1);\nclear();",
    ] {
        assert_eq!(page(import, body), both, "{body}");
    }
    let body = "const { box } = useCart((s) => ({ box: s.drawer }));\nbox.open();";
    assert_eq!(page(import, body), ["static drawer.open"]);
    for body in [
        "const { clear } = useCart((s) => ({ items: s.items }));\nclear();",
        "const { clear } = useCart((s) => ({ clear: s.items }));\nclear();",
        "const { clear } = useCart((s) => ({ clear: () => choose(s) }));\nclear();",
        "const { clear } = useCart((s) => ({ clear: shallow.clear }));\nclear();",
        "const { clear } = useCart((s) => ({ clear: s.clear, ...choose(s) }));\nclear();",
        "const { cart } = useCart((s) => ({ cart: s }));\ncart.clear();",
        "const picked = useCart((s) => ({ clear: s.clear }));\npicked.clear();",
        "const { clear } = useCart(mine((s) => ({ clear: s.clear })));\nclear();",
        "const { clear } = useCart(choose((s) => ({ clear: s.clear })));\nclear();",
    ] {
        assert_eq!(page(import, body), NONE, "{body}");
    }
}

#[test]
fn a_store_calls_its_own_functions() {
    let files = [("src/cart.ts", CART)];
    for (caller, want) in [
        ("useCart.restart", &["static drawer.open", "static useCart.clear"][..]),
        ("useCart.many", &["static useCart.addItem", "static useCart.clear"]),
        ("useCart.reload", &["static useCart.addItem", "static useCart.clear"]),
        ("useCart.again", &["static useCart.clear"]),
        ("useCart.empty", &["static useCart.clear"]),
        ("cart.wipe", &["static useCart.clear"]),
        // Another function of the same name, of which nothing is known.
        ("useCart.twice", &[]),
    ] {
        assert_eq!(calls(&files, caller), want, "{caller}");
    }
}

#[test]
fn a_hook_that_hands_on_what_a_store_has_leads_to_the_store() {
    let shop = r#"import { useCart } from "./cart";
import { useTable } from "./table";
export function useShop() {
  const clear = useCart((s) => s.clear);
  const { addItem, items } = useCart();
  const { sort } = useTable();
  return { clear, add: addItem, items, drawer: useCart((s) => s.drawer), sort };
}
export const useAgain = () => { const { clear } = useShop(); return { clear }; };
export const useLeft = () => { const { turn } = useRight(); return { turn }; };
export const useRight = () => { const { turn } = useLeft(); return { turn }; };
"#;
    let run = |body: &str| {
        let page =
            format!("import {{ useShop, useAgain, useLeft }} from './shop';\nexport function Page() {{\n{body}\n}}\n");
        let files = [
            ("src/cart.ts", CART),
            ("src/shop.ts", shop),
            (
                "src/table.ts",
                "export function useTable() { const sort = () => {}; return { sort }; }\n",
            ),
            ("src/page.ts", page.as_str()),
        ];
        let mut found = calls(&files, "page.Page");
        found.retain(|call| !call.starts_with("static shop.use"));
        found
    };
    let body = "const { clear, add } = useShop();\nadd(1);\nclear();";
    assert_eq!(run(body), ["static useCart.addItem", "static useCart.clear"]);
    assert_eq!(run("useShop().clear();"), ["static useCart.clear"]);
    assert_eq!(run("useShop().drawer.open();"), ["static drawer.open"]);
    assert_eq!(run("const { clear } = useAgain();\nclear();"), ["static useCart.clear"]);
    // So does one that hands on what another hook of the project has.
    assert_eq!(run("const { sort } = useShop();\nsort();"), ["static useTable.sort"]);
    for body in [
        "const { items } = useShop();\nitems.clear();",
        "const { drawer } = useShop();\ndrawer.clear();",
        // Each of the two has it from the other.
        "const { turn } = useLeft();\nturn();",
    ] {
        assert_eq!(run(body), NONE, "{body}");
    }
}

#[test]
fn a_function_of_a_store_that_is_handed_on_is_used_there() {
    let run = |body: &str| {
        let page = format!(
            "import {{ useCart }} from './cart';\nimport {{ useTable }} from './table';\n\
             export function Page({{ other }}) {{\n{body}\n}}\n"
        );
        let files = [
            ("src/cart.ts", CART),
            (
                "src/table.ts",
                "export function useTable() { const sort = () => {}; return { sort }; }\n",
            ),
            ("src/page.tsx", page.as_str()),
        ];
        links(&files, "page.Page", EdgeType::References)
    };
    for body in [
        "const { clear, items } = useCart();\nreturn <Button onClick={clear} items={items} />;",
        "const clear = useCart((s) => s.clear);\nreturn <Button onClick={clear} />;",
        "const { clear } = useCart((s) => ({ clear: s.clear }));\nreturn <Cart empty={clear} />;",
        "const cart = useCart();\nreturn <Button onClick={cart.clear} />;",
        "const clear = useCart((s) => s.clear);\nwindow.addEventListener('close', clear);",
    ] {
        assert_eq!(run(body), ["static useCart.clear"], "{body}");
    }
    let body = "const { sort } = useTable();\nreturn <Table onSort={sort} />;";
    assert_eq!(run(body), ["static useTable.sort"]);
    for body in [
        "const { items } = useCart();\nreturn <List clear={items} other={items.clear} />;",
        "const clear = useCart((s) => s.items);\nreturn <Button onClick={clear} />;",
        "return <Button onClick={other} close={(clear) => run(clear)} />;",
        "let clear = useCart((s) => s.clear);\nclear = other;\nreturn <Button onClick={clear} />;",
        "const cart = useCart();\nreturn <Button onClick={cart?.clear} />;",
        "const cart = useCart();\nreturn <Button onClick={cart\n  .clearAll} />;",
    ] {
        assert_eq!(run(body), NONE, "{body}");
    }
}

#[test]
fn a_part_of_the_state_is_not_the_store() {
    let import = "import { useCart, useClear } from './cart';\nimport { choose, shallow } from 'a-library';";
    for body in [
        // The items are a list of the state, which can have a `clear` of its own.
        "const items = useCart((s) => s.items);\nitems.clear();",
        "useCart((s) => s.items).clear();",
        // The call does not keep what the hook is asked for.
        "useCart().clear();",
        "const { clear } = useCart((s) => s.items);\nclear();",
        "const clear = useCart((s) => s.items);\nclear();",
        "const { items } = useCart();\nitems.clear();",
        "useCart.getState().items.clear();",
        // What these give is not plain.
        "const cart = useCart(choose);\ncart.clear();",
        "const { clear } = useCart(choose('clear'), shallow);\nclear();",
        "const clear = useCart((s) => s.isOpen ? s.clear : s.addItem);\nclear();",
        "const clear = useCart((s) => s.pick('clear'));\nclear();",
        "const clear = useCart(function (s) { return s.clear; });\nclear();",
        "const clear = useCart((s) => shallow.clear);\nclear();",
        "const cart = useClear();\ncart.clear();",
        // Not the store.
        "const { clear } = useCart;\nclear();",
        "useCart.clear();",
        "const read = (useCart) => useCart.getState().clear();",
        "const read = (useCart) => { const { clear } = useCart(); clear(); };",
        "let clear = useCart((s) => s.clear);\nclear = choose;\nclear();",
    ] {
        assert_eq!(page(import, body), NONE, "{body}");
    }
}

#[test]
fn a_hook_of_the_project_gives_what_it_gives_whatever_it_is_asked() {
    let table = r#"export function useTable(choose) {
  const sort = () => {};
  const rows = { reload: () => {} };
  return { sort, rows };
}
"#;
    let run = |body: &str| {
        let page = format!("import {{ useTable }} from './table';\nexport function Page() {{\n{body}\n}}\n");
        let files = [("src/table.ts", table), ("src/page.ts", page.as_str())];
        calls(&files, "page.Page")
    };
    let called = ["static table.useTable", "static useTable.sort"];
    for body in [
        "const { sort } = useTable((row) => row.id);\nsort();",
        "const table = useTable((row) => row.id);\ntable.sort();",
        "const { sort } = useTable(choose);\nsort();",
        "const { sort } = useTable({ size: 3 });\nsort();",
        "const { sort } = useTable((row) => ({ id: row.id }));\nsort();",
        "const table = useTable((row) => ({ sort: row.sort }));\ntable.sort();",
    ] {
        assert_eq!(run(body), called, "{body}");
    }
    // It does not give the part of itself that a function names.
    for body in [
        "const by = useTable((table) => table.sort);\nby();",
        "const { by } = useTable((table) => ({ by: table.sort }));\nby();",
        "const { by } = useTable((table) => ({ by: table.rows }));\nby.sort();",
    ] {
        assert_eq!(run(body), ["static table.useTable"], "{body}");
    }
}

#[test]
fn a_store_that_is_not_plain_gives_nothing() {
    let body = "const { clear } = useCart();\nclear();\nuseCart.getState().clear();";
    let page = format!("import {{ useCart }} from './cart';\nexport function Page() {{\n{body}\n}}\n");
    let library = "import { create } from 'zustand';\nimport { slice, wrap } from './slice';";
    for store in [
        // Another one can take the place of what stands in front of it.
        "export const useCart = create((set, get) => ({ clear: () => {}, ...slice(set, get) }));",
        "export const useCart = create((...a) => ({ ...slice(...a) }));",
        "export const useCart = create((set) => { if (set) return { clear: () => {} }; return { clear: wrap }; });",
        "export const useCart = create(wrap((set) => ({ clear: () => {} })));",
        "export const useCart = create(slice);",
        "export const useCart = make(); function make() { return create((set) => ({ clear: () => {} })); }",
        "export let useCart = create((set) => ({ clear: () => {} }));",
    ] {
        let store = format!("{library}\n{store}\n");
        let slice = "export const slice = (set) => ({ clear: () => {} });\nexport const wrap = (f) => f;\n";
        let files = [
            ("src/cart.ts", store.as_str()),
            ("src/slice.ts", slice),
            ("src/page.ts", page.as_str()),
        ];
        let mut found = calls(&files, "page.Page");
        found.retain(|call| call != "static cart.useCart");
        assert_eq!(found, NONE, "{store}");
    }
    // Only the library gives the state so.
    let own = "import { create } from './create';\nexport const useCart = create(() => ({ clear: () => {} }));";
    let files = [("src/cart.ts", own), ("src/page.ts", page.as_str())];
    assert_eq!(calls(&files, "page.Page"), ["static cart.useCart"]);
}

#[test]
fn a_store_whose_name_is_not_that_of_a_hook_gives_its_state() {
    let store = "import { createStore } from 'zustand/vanilla';\n\
        export const cart = createStore((set, get) => ({ items: [], clear: () => {}, wipe: () => get().clear() }));\n";
    let run = |body: &str| {
        let page = format!("import {{ cart }} from './cart';\nexport function Page() {{\n{body}\n}}\n");
        calls(&[("src/cart.ts", store), ("src/page.ts", page.as_str())], "page.Page")
    };
    assert_eq!(run("cart.getState().clear();"), ["static cart.clear"]);
    assert_eq!(calls(&[("src/cart.ts", store)], "cart.wipe"), ["static cart.clear"]);
    // What it is asked for is only noted with the name of a hook.
    let body = "const items = cart((s) => s.items);\nitems.clear();";
    assert_eq!(run(body), ["static cart.cart"]);
}

#[test]
fn a_store_of_pinia_gives_its_getters_and_actions() {
    let options = r#"import { defineStore } from "pinia";
import { send } from "./api";
export const useBoard = defineStore("board", {
  state: () => ({ cards: [], clear: null }),
  getters: { byId: (state) => (id) => state.cards[id] },
  actions: { moveCard(id) { this.cards = []; }, send },
});
"#;
    let setup = r#"import { ref } from "vue";
import { defineStore } from "pinia";
import { send } from "./api";
export const useBoard = defineStore("board", () => {
  const cards = ref([]);
  function moveCard(id) { cards.value = []; }
  const byId = (id) => cards.value[id];
  return { cards, moveCard, byId, send };
});
"#;
    let page = r#"import { useBoard } from "./board";
import { pinia } from "./main";
export function move() { const board = useBoard(); board.moveCard(1); board.byId(1); board.send(); }
export function drop() { const { moveCard } = useBoard(pinia); moveCard(1); }
export function wipe() { const board = useBoard(); board.cards.moveCard(); }
"#;
    for store in [options, setup] {
        let files = [
            ("src/board.ts", store),
            ("src/api.ts", "export function send() {}\n"),
            ("src/page.ts", page),
        ];
        let want = [
            "static api.send",
            "static board.useBoard",
            "static useBoard.byId",
            "static useBoard.moveCard",
        ];
        assert_eq!(calls(&files, "page.move"), want, "{store}");
        let want = ["static board.useBoard", "static useBoard.moveCard"];
        assert_eq!(calls(&files, "page.drop"), want, "{store}");
        assert_eq!(calls(&files, "page.wipe"), ["static board.useBoard"], "{store}");
    }
    let open = options.replace("});", "  ...shared,\n});");
    let files = [("src/board.ts", open.as_str()), ("src/page.ts", page)];
    assert_eq!(calls(&files, "page.drop"), ["static board.useBoard"]);
}

#[test]
fn an_action_of_pinia_calls_others_on_itself() {
    let store = r#"import { defineStore } from "pinia";
export const useBoard = defineStore("board", {
  getters: { byId: (state) => (id) => state.cards[id] },
  actions: {
    clear() {},
    reload: async function () { this.clear(); await this.load(); },
    async load() { [1].forEach((id) => this.byId(id)); this.cards.clear(); this.$patch({}); },
    other() { [1].forEach(function () { this.clear(); }); },
    inside() { const box = { open() { this.clear(); } }; return box; },
  },
});
"#;
    let files = [("src/board.ts", store)];
    let called = |name: &str| calls(&files, &format!("useBoard.{name}"));
    assert_eq!(called("reload"), ["static useBoard.clear", "static useBoard.load"]);
    assert_eq!(called("load"), ["static useBoard.byId"]);
    // There, `this` is something else.
    assert_eq!(called("other"), NONE);
    assert_eq!(called("inside"), NONE);
    // With zustand it depends on the call what `this` is.
    let store = "import { create } from 'zustand';\n\
        export const useCart = create(() => ({ clear() {}, wipe() { this.clear(); } }));\n";
    assert_eq!(calls(&[("src/cart.ts", store)], "useCart.wipe"), NONE);
}

#[test]
fn an_action_leads_to_its_reducer_and_a_hook_to_its_endpoint() {
    let slice = r#"import { createSlice } from "@reduxjs/toolkit";
import { createApi } from "@reduxjs/toolkit/query/react";
const cartSlice = createSlice({
  name: "cart",
  reducers: {
    addItem(state, action) { state.items.push(action.payload); },
    renamed: { reducer: (state) => {}, prepare: (id) => ({ payload: id }) },
  },
  extraReducers: (builder) => {},
});
export const { addItem, renamed: rename, match, extraReducers } = cartSlice.actions;
export const ordersApi = createApi({
  endpoints: (build) => ({
    getOrder: build.query({ query: (id) => `/orders/${id}` }),
    close: build.mutation({ query: (id) => ({ url: `/orders/${id}` }) }),
  }),
});
export const { useGetOrderQuery, useLazyGetOrderQuery, useCloseMutation, useCloseQuery, useOpenQuery } = ordersApi;
export const { useGetOrderMutation } = otherApi;
"#;
    let files = [("src/shop.ts", slice)];
    let leads_to = |name: &str| links(&files, name, EdgeType::References);
    assert_eq!(leads_to("shop.addItem"), ["static cartSlice.addItem"]);
    assert_eq!(leads_to("shop.rename"), ["static cartSlice.renamed"]);
    assert_eq!(leads_to("shop.useGetOrderQuery"), ["static ordersApi.getOrder"]);
    assert_eq!(leads_to("shop.useLazyGetOrderQuery"), ["static ordersApi.getOrder"]);
    assert_eq!(leads_to("shop.useCloseMutation"), ["static ordersApi.close"]);
    // No reducer, no endpoint, and another way than the library calls the hook.
    for name in [
        "match",
        "extraReducers",
        "useOpenQuery",
        "useCloseQuery",
        "useGetOrderMutation",
    ] {
        assert_eq!(leads_to(&format!("shop.{name}")), NONE, "{name}");
    }
}

#[test]
fn an_action_that_is_taken_from_its_slice_leads_to_the_reducer() {
    let slice = r#"import { createSlice } from "@reduxjs/toolkit";
export const cartSlice = createSlice({
  name: "cart",
  reducers: {
    early() {},
    ...shared,
    addItem(state, action) { state.items.push(action.payload); },
    renamed: { reducer: (state) => {}, prepare: (id) => ({ payload: id }) },
  },
  extraReducers: (builder) => {},
});
export const cartActions = cartSlice.actions;
const { addItem, renamed: rename } = cartSlice.actions;
export const load = () => (dispatch) => { dispatch(addItem(1)); dispatch(rename("a")); };
"#;
    let run = |body: &str| {
        let page = format!(
            "import {{ cartSlice, cartActions }} from './slice';\nimport * as all from './slice';\n\
             export function run(dispatch) {{\n{body}\n}}\n"
        );
        calls(&[("src/slice.ts", slice), ("src/page.ts", page.as_str())], "page.run")
    };
    for body in [
        "dispatch(cartSlice.actions.addItem(1));",
        "dispatch(cartActions.addItem(1));",
        "dispatch(all.cartActions.addItem(1));",
    ] {
        assert_eq!(run(body), ["static cartSlice.addItem"], "{body}");
    }
    assert_eq!(run("dispatch(cartActions.renamed('a'));"), ["static cartSlice.renamed"]);
    let both = ["static cartSlice.addItem", "static cartSlice.renamed"];
    assert_eq!(calls(&[("src/slice.ts", slice)], "slice.load"), both);
    for body in [
        // The shared ones can have it, too.
        "dispatch(cartActions.early());",
        "dispatch(cartActions.extraReducers());",
        "cartActions.addItem.match(1);",
    ] {
        assert_eq!(run(body), NONE, "{body}");
    }
}

#[test]
fn a_store_that_is_set_from_outside_is_used_there() {
    let page = "import { useCart } from './cart';\n\
        export function reset() { useCart.setState({ items: [] }); }\n\
        export function read() { return useCart().items; }\n";
    let files = [("src/cart.ts", CART), ("src/page.ts", page)];
    let used = |name: &str| links(&files, name, EdgeType::References);
    assert_eq!(used("page.reset"), ["static cart.useCart"]);
    // It is called there, which says it already.
    assert_eq!(used("page.read"), NONE);
}

#[test]
fn what_a_store_has_is_never_found_by_its_name_alone() {
    let store = r#"import { create } from "zustand";
import { client } from "a-library";
export const useSession = create((set, get) => ({
  clear: () => set({}),
  fetch: async () => { const user = await fetch("/user"); add(user); },
  signOut: async () => { await client.auth.signOut(); },
  add: () => {},
}));
"#;
    let other = r#"export function fetch() {}
export function add() {}
export function rename() {}
"#;
    let page = r#"export function Page({ session, clear, signOut }) {
  clear();
  signOut();
  session.signOut();
  session.rename();
}
"#;
    let files = [
        ("src/session.ts", store),
        ("src/other.ts", other),
        ("src/page.ts", page),
    ];
    // What has the name of a function elsewhere still finds that.
    assert_eq!(calls(&files, "page.Page"), ["inferred other.rename"]);
    // Neither itself, nor what the names stand for that the language or nobody defines.
    assert_eq!(calls(&files, "useSession.signOut"), NONE);
    assert_eq!(calls(&files, "useSession.fetch"), NONE);
}
