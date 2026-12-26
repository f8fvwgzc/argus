//! Stores of zustand, Pinia, Redux Toolkit and tRPC. Every project here is invented.

use super::parse_typescript;
use argus_core::{fact, kind, ParsedFile};

fn parse(source: &str) -> ParsedFile {
    parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap()
}

/// The name of a symbol in the file: `useCart.addItem`.
fn name(parsed: &ParsedFile, id: &str) -> String {
    let symbol = parsed.symbols.iter().find(|s| s.id == id).expect("a symbol");
    symbol.qualified_name.trim_start_matches("src.shop.").to_string()
}

/// The functions and constants of a file, a constant with a `=` in front of it.
fn symbols(source: &str) -> Vec<String> {
    let parsed = parse(source);
    let own = parsed.symbols.iter().filter(|s| s.kind != kind::MODULE);
    let shown = own.map(|s| {
        let sign = if s.kind == kind::CONSTANT { "=" } else { "" };
        format!("{sign}{}", name(&parsed, &s.id))
    });
    shown.collect()
}

/// Who calls what, as it is written: `useCart.load api.getCart`.
fn calls(source: &str) -> Vec<String> {
    let parsed = parse(source);
    let shown = parsed.calls.iter().map(|c| {
        let on = if c.receiver.is_empty() { "" } else { "." };
        format!("{} {}{on}{}", name(&parsed, &c.caller_id), c.receiver, c.name)
    });
    shown.collect()
}

/// The stores of a file with their library.
fn stores(source: &str) -> Vec<String> {
    let parsed = parse(source);
    let said = parsed.facts.iter().filter(|f| f.kind == fact::STORE);
    said.map(|f| format!("{} {}", name(&parsed, &f.symbol_id), f.key))
        .collect()
}

#[test]
fn the_functions_in_a_store_of_zustand_are_symbols_under_its_name() {
    let object = "({ items: [], add: (id) => set({}), clear() {}, find: debounce(() => {}, 9) })";
    let found = ["useCart", "useCart.add", "useCart.clear", "useCart.find"];
    for (import, made) in [
        ("{ create }", format!("create((set) => {object})")),
        ("{ create }", format!("create<Cart>()((set, get) => {object})")),
        ("{ create }", format!("create(set => {object})")),
        ("{ create }", format!("create((set) => {{ return {object}; }})")),
        ("{ create as make }", format!("make((set) => {object})")),
        ("create", format!("create((set) => {object})")),
        ("* as zustand", format!("zustand.create((set) => {object} as Cart)")),
        // Four middlewares are looked through.
        (
            "{ create }",
            format!("create<Cart>()(devtools(persist(subscribeWithSelector(immer((set) => {object})), {{}})))"),
        ),
        (
            "{ create }",
            format!("create(combine({{ count: 0 }}, (set) => {object}))"),
        ),
    ] {
        let middlewares = "combine, devtools, immer, persist, subscribeWithSelector";
        let source = format!(
            "import {import} from 'zustand';\nimport {{ {middlewares} }} from 'zustand/middleware';\n\
             export const useCart = {made};"
        );
        assert_eq!(symbols(&source), found, "{source}");
        assert_eq!(stores(&source), ["useCart zustand"], "{source}");
    }
}

#[test]
fn functions_further_inside_have_the_names_of_the_objects_around_them() {
    let source = r#"
import { createStore } from "zustand/vanilla";
export const cart = createStore((set, get) => {
  const load = async () => {};
  function retry() {}
  return { load, actions: { add: () => {}, more: { clear() {} } }, items: list({ map: () => {} }) };
});
"#;
    let found = [
        "=cart",
        "cart.load",
        "cart.retry",
        "cart.actions.add",
        "cart.actions.more.clear",
    ];
    assert_eq!(symbols(source), found);
}

#[test]
fn what_is_no_store_keeps_its_functions_to_itself() {
    for source in [
        // Another `create`: of the project, of another library, of nobody.
        "import { create } from './create';\nexport const useCart = create((set) => ({ add: () => {} }));",
        "import { create } from 'axios';\nexport const useCart = create((set) => ({ add: () => {} }));",
        "export const useCart = create((set) => ({ add: () => {} }));",
        "import { create } from 'zustand';\nexport const useCart = create(logged((set) => ({ add: () => {} })));",
        "import { create } from 'zustand';\nexport const useCart = create(creator);",
        // It can give two objects, or none that is written there.
        "import { create } from 'zustand';\nexport const useCart = create((set) => {\n\
         if (old) return { add: () => {} };\nreturn { add: () => {}, clear: () => {} };\n});",
        "import { create } from 'zustand';\nexport const useCart = create((set) => slices.map(() => ({ add() {} })));",
        "import { create } from 'zustand';\nexport const useCart = create((set) => { all.map(() => { return { add() {} }; }); });",
    ] {
        assert_eq!(symbols(source), ["useCart"], "{source}");
    }
    for source in [
        "import { create } from 'zustand';\nexport function useCart() {\nconst own = create(() => ({ add: () => {} }));\n}",
        "import { create } from 'zustand';\nfunction useCart() {}\nlet own = create(() => ({ add: () => {} }));",
        "function useCart() {}\nitems.map((item) => ({ run: () => {} }));\nsetTimeout(() => ({ run() {} }), 9);",
    ] {
        assert_eq!(symbols(source), ["useCart"], "{source}");
        assert!(stores(source).is_empty(), "{source}");
    }
}

#[test]
fn the_reducers_of_a_slice_are_symbols_under_its_name() {
    let source = r#"
import { createSlice } from "@reduxjs/toolkit";
const cartSlice = createSlice({
  name: "cart",
  initialState,
  reducers: {
    itemAdded(state, action) {},
    itemRemoved: (state, action) => {},
    noteAdded: { reducer(state, action) { keep(action); }, prepare(text) { return { payload: trim(text) }; } },
    itemsLoaded: adapter.setAll,
  },
  extraReducers: (builder) => { builder.addCase(load.fulfilled, () => {}); },
});
export const { itemAdded, noteAdded: addNote } = cartSlice.actions;
const themeSlice = createSlice({ name: "theme", initialState, reducers });
"#;
    let found = [
        // No other file can import it, and the functions in it need a name in front.
        "=cartSlice",
        "cartSlice.itemAdded",
        "cartSlice.itemRemoved",
        "cartSlice.noteAdded",
        "cartSlice.extraReducers",
        "itemAdded",
        "addNote",
    ];
    assert_eq!(symbols(source), found);
    assert_eq!(stores(source), ["cartSlice redux"]);
    // Both functions of `noteAdded` are its code.
    let own = calls(source);
    for call in ["cartSlice.noteAdded keep", "cartSlice.noteAdded trim"] {
        assert!(own.contains(&call.to_string()), "{call} in {own:?}");
    }
    let source = r#"
import * as toolkit from "@reduxjs/toolkit";
export const cartSlice = toolkit.createSlice({
  reducers: (create) => ({
    itemAdded: create.reducer((state) => {}),
    itemsLoaded: create.asyncThunk(async () => fetchItems()),
    other: other.reducer((state) => {}),
  }),
  extraReducers(builder) {},
});
"#;
    let found = [
        "=cartSlice",
        "cartSlice.itemAdded",
        "cartSlice.itemsLoaded",
        "cartSlice.extraReducers",
    ];
    assert_eq!(symbols(source), found);
}

#[test]
fn the_endpoints_of_an_api_are_symbols_under_its_name() {
    let source = r#"
import { createApi, fetchBaseQuery } from "@reduxjs/toolkit/query/react";
export const ordersApi = createApi({
  baseQuery: fetchBaseQuery({ baseUrl: "/api" }),
  endpoints: (build) => ({
    getOrder: build.query<Order, string>({
      query: (id) => pathOf(id),
      transformResponse: (order) => toOrder(order),
    }),
    placeOrder: build.mutation({ query(body) { return { url: "/orders", body }; } }),
    other: builder.query({}),
  }),
});
export const { useGetOrderQuery } = ordersApi;
"#;
    let found = [
        "=ordersApi",
        "ordersApi.getOrder",
        "ordersApi.placeOrder",
        "useGetOrderQuery",
    ];
    assert_eq!(symbols(source), found);
    let own = calls(source);
    for call in ["ordersApi.getOrder pathOf", "ordersApi.getOrder toOrder"] {
        assert!(own.contains(&call.to_string()), "{call} in {own:?}");
    }
    // A part of an api that another file makes.
    let source = r#"
import { baseApi } from "./base";
const users = baseApi.injectEndpoints({ endpoints(build) { return { getUser: build.query({}) }; } });
"#;
    assert_eq!(symbols(source), ["=users", "users.getUser"]);
}

#[test]
fn getters_and_actions_of_pinia_are_symbols_under_the_name_of_the_store() {
    let options = "state: () => ({ items: [], run: () => {} }), getters: { total: (state) => 1 }, \
                   actions: { add(item) {}, async load() {} }";
    for made in [
        format!("defineStore('cart', {{ {options} }})"),
        format!("defineStore({{ id: 'cart', {options} }})"),
    ] {
        let source = format!("import {{ defineStore }} from 'pinia';\nexport const useCart = {made};");
        let found = ["useCart", "useCart.total", "useCart.add", "useCart.load"];
        assert_eq!(symbols(&source), found, "{source}");
        assert_eq!(stores(&source), ["useCart pinia"], "{source}");
    }
    let source = r#"
import { defineStore } from "pinia";
export const useCart = defineStore("cart", () => {
  const items = ref([]);
  function add(item) {}
  return { items, add, clear: () => {}, total: computed(() => 1) };
});
"#;
    assert_eq!(symbols(source), ["useCart", "useCart.add", "useCart.clear"]);
}

#[test]
fn the_procedures_of_a_router_of_trpc_are_symbols_under_its_name() {
    let source = r#"
import { initTRPC } from "@trpc/server";
import { createTRPCRouter, protectedProcedure } from "./trpc";
const t = initTRPC.create();
export const orders = t.router({
  list: t.procedure.query(() => listOrders()),
  lines: { add: t.procedure.input(line).mutation(async ({ input }) => addLine(input)) },
  watch: onOrder,
});
export const app = createTRPCRouter({
  orders,
  users: createTRPCRouter({ byId: protectedProcedure.input(id).query(({ input }) => findUser(input)) }),
});
export const pages = createBrowserRouter({ home: page.query(() => {}), run: () => {} });
"#;
    let found = [
        "=orders",
        "orders.list",
        "orders.lines.add",
        "=app",
        "app.users.byId",
        "=pages",
    ];
    assert_eq!(symbols(source), found);
    assert_eq!(stores(source), ["orders trpc", "app trpc"]);
    let own = calls(source);
    for call in [
        "orders.list listOrders",
        "orders.lines.add addLine",
        "app.users.byId findUser",
    ] {
        assert!(own.contains(&call.to_string()), "{call} in {own:?}");
    }
}

#[test]
fn what_a_function_of_a_store_does_is_its_own() {
    let source = r#"
import { create } from "zustand";
import { api, start } from "./api";
export const useCart = create((set, get) => ({
  items: start(),
  // Asks the server for the cart.
  load: async (id: string) => {
    set({ items: await api.getCart(id) });
  },
}));
"#;
    let parsed = parse(source);
    let load = &parsed.symbols[2];
    assert_eq!(load.qualified_name, "src.shop.useCart.load");
    assert_eq!((load.start_line, load.end_line), (7, 9));
    assert_eq!(load.signature, "load: async (id: string) =>");
    assert_eq!(load.doc, "Asks the server for the cart.");
    assert_eq!(
        calls(source),
        [
            "useCart create",
            "useCart start",
            "useCart.load set",
            "useCart.load api.getCart"
        ]
    );
}

#[test]
fn a_secret_is_not_shown_in_the_line_of_an_endpoint() {
    let source = r#"
import { createApi } from "@reduxjs/toolkit/query";
export const api = createApi({
  endpoints: (build) => ({ getUser: build.query({ password: "correct-horse-battery" }) }),
});
"#;
    let parsed = parse(source);
    let shown = &parsed.symbols[2].signature;
    assert!(shown.starts_with("getUser: build.query({ password:"), "{shown}");
    assert!(!shown.contains("correct-horse"), "{shown}");
}
