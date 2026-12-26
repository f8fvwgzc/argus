//! What the files of a web app share: components in a wrapper, hooks of a store,
//! schemas, constants and types. Who uses them, from the files to the links. Every name
//! here is invented.

use argus_core::{kind, EdgeType, ResolveInput, Resolved};

struct Repo {
    input: ResolveInput,
    resolved: Resolved,
}

fn read(files: &[(&str, &str)]) -> Repo {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let service = path.split_once('/').map_or("shop", |(first, _)| first);
        let parsed = argus_index::parse_file(path, service, src.as_bytes(), "h");
        let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let resolved = argus_resolve::resolve(&input);
    Repo { input, resolved }
}

impl Repo {
    /// A symbol by its last name, the module by its file.
    fn name(&self, id: &str) -> String {
        if let Some(name) = id.strip_prefix("unresolved:") {
            return format!("?{name}");
        }
        match self.input.symbols.iter().find(|s| s.id == id) {
            Some(s) if s.kind == kind::MODULE => s.file_path.clone(),
            Some(s) => s.name.clone(),
            None => id.to_string(),
        }
    }

    /// The symbols of a file without its module, as `kind name`.
    fn symbols(&self, file: &str) -> Vec<String> {
        let own = self.input.symbols.iter().filter(|s| s.file_path == file);
        own.filter(|s| s.kind != kind::MODULE)
            .map(|s| format!("{} {}", s.kind, s.name))
            .collect()
    }

    fn signature(&self, name: &str) -> &str {
        let found = self.input.symbols.iter().find(|s| s.name == name);
        &found.unwrap_or_else(|| panic!("no symbol {name}")).signature
    }

    /// Who calls or names a symbol, as `calls App` and `names App`, with a question mark
    /// for a link that is not certain.
    fn users(&self, name: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for e in &self.resolved.edges {
            let how = match e.edge_type {
                EdgeType::Calls => "calls",
                EdgeType::References => "names",
                _ => continue,
            };
            if self.name(&e.to) == name {
                let sure = if e.method == "static" { "" } else { "?" };
                found.push(format!("{sure}{how} {}", self.name(&e.from)));
            }
        }
        found.sort();
        found
    }

    /// The files that a file imports.
    fn imports(&self, file: &str) -> Vec<&str> {
        let path = |id: &str| self.input.files.iter().find(|f| f.id == id).map(|f| f.path.as_str());
        let all = self.resolved.edges.iter().filter(|e| e.edge_type == EdgeType::Imports);
        all.filter(|e| path(&e.from) == Some(file))
            .filter_map(|e| path(&e.to))
            .collect()
    }
}

const PROJECT: &[(&str, &str)] = &[
    (
        "tsconfig.json",
        r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
    ),
    (
        "package.json",
        r#"{ "name": "shop", "dependencies": { "react": "19" } }"#,
    ),
    (
        "src/components/ui/button.tsx",
        r#"
import * as React from "react";
import { Slot } from "@radix-ui/react-slot";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import styled from "styled-components";

const buttonVariants = cva("base", { variants: {} });
export interface ButtonProps { asChild?: boolean }

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(({ asChild, ...props }, ref) => {
  const Comp = asChild ? Slot : "button";
  return <Comp className={buttonVariants()} ref={ref} {...props} />;
});
Button.displayName = "Button";

const Dialog = DialogPrimitive.Root;
const Row = styled.tr`color: red;`;
const Card = React.memo(function Card() { return <Row />; });
const cached = React.useMemo(() => 1);
const client = new ApiClient();

export { Button, buttonVariants, Dialog, Row, Card };
"#,
    ),
    ("src/components/ui/index.ts", "export * from \"./button\";\n"),
    (
        "src/components/index.ts",
        "export { Button, Card as Tile, Dialog } from \"./ui\";\n",
    ),
    (
        "src/pages/Home.tsx",
        r#"
import { Button, Dialog, Tile } from "@/components";
export default function Home() {
  return <Dialog><Tile /><Button onClick={() => {}}>Go</Button></Dialog>;
}
"#,
    ),
];

#[test]
fn a_component_in_a_wrapper_is_found_through_every_file_that_hands_it_on() {
    let repo = read(PROJECT);
    assert_eq!(
        repo.symbols("src/components/ui/button.tsx"),
        [
            // Exported, and no function: what a library makes of it is not known here.
            "constant buttonVariants",
            "interface ButtonProps",
            "function Button",
            "function Dialog",
            "function Row",
            "function Card",
        ]
    );
    for (name, users) in [
        ("Button", vec!["calls Home", "names Home"]),
        ("Dialog", vec!["calls Home", "names Home"]),
        ("Card", vec!["calls Home", "names Home"]),
        ("Row", vec!["calls Card", "names Card"]),
        ("ButtonProps", vec!["names Button"]),
        ("buttonVariants", vec!["calls Button"]),
    ] {
        assert_eq!(repo.users(name), users, "{name}");
    }
    assert_eq!(
        repo.signature("Button"),
        "const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(({ asChild, ...props }, ref) =>"
    );
    assert_eq!(repo.signature("Row"), "const Row = styled.tr");
    assert_eq!(repo.signature("Dialog"), "const Dialog = DialogPrimitive.Root");
}

#[test]
fn a_component_that_is_loaded_later_is_the_one_of_its_file() {
    let repo = read(&[
        (
            "src/pages/Orders.tsx",
            "export default function Orders() { return null; }\n",
        ),
        (
            "src/charts/index.ts",
            "export function Sales() {}\nexport function Costs() {}\n",
        ),
        ("src/setup.ts", "register();\n"),
        (
            "src/pages/Admin.tsx",
            "export default function Admin() { return null; }\n",
        ),
        (
            "src/App.tsx",
            r#"
import { lazy } from "react";
import dynamic from "next/dynamic";
import "./setup";
const Orders = lazy(() => import("./pages/Orders"));
const Sales = dynamic(() => import("./charts").then((m) => m.Sales), { ssr: false });
const Costs = lazyWithRetry(() => import("./charts").then(({ Costs }) => ({ default: Costs })));
const routes = [{ path: "/admin", lazy: () => import("./pages/Admin") }];
const load = retry(() => import("./charts"));
export function App() {
  return <><Orders /><Sales /><Costs /></>;
}
"#,
        ),
    ]);
    for name in ["Orders", "Sales", "Costs"] {
        assert_eq!(repo.users(name), ["calls App", "names App"], "{name}");
    }
    // Nothing says who shows it. The file needs it all the same.
    assert_eq!(repo.users("Admin"), [""; 0]);
    let mut imported = repo.imports("src/App.tsx");
    imported.sort();
    assert_eq!(
        imported,
        [
            "src/charts/index.ts",
            "src/pages/Admin.tsx",
            "src/pages/Orders.tsx",
            "src/setup.ts"
        ]
    );
    // What is loaded has its symbol where it is written.
    assert_eq!(repo.symbols("src/App.tsx"), ["function App"]);
}

#[test]
fn a_constant_does_not_show_its_secret() {
    let config = r#"
export const SECRET_KEY = "correct-horse";
export const apiToken = process.env.API_TOKEN ?? "correct-horse";
export const databaseUrl = `postgres://shop:correct-horse@db/shop`;
export const database = connect({ host: "db", port: 5432, "password": 'correct-horse', log: { level: "info" } });
export const signingKey = `
  correct-horse
`;
export const TOKEN_HEADER = "x-shop-token";
export const passwordField = process.env["PASSWORD_FIELD"];
export const greeting = `Hello "${name}"`;
export const [first, clientSecret] = make("one", { password: "correct-horse" }, "correct-horse");
export const jwtSecret = new TextEncoder().encode("correct horse");
export const signIn = z.object({ password: z.string().min(8, "Too short") });
"#;
    let parsed = argus_index::parse_file("src/config.ts", "shop", config.as_bytes(), "h")
        .unwrap()
        .unwrap();
    let constants = parsed.symbols.iter().filter(|s| s.kind == kind::CONSTANT);
    let shown: Vec<&str> = constants.map(|s| s.signature.as_str()).collect();
    assert_eq!(
        shown,
        [
            "const SECRET_KEY = \"<value not shown>\"",
            "const apiToken = process.env.API_TOKEN ?? \"<value not shown>\"",
            "const databaseUrl = `<value not shown>`",
            "const database = connect({ host: \"db\", port: 5432, \"password\": '<value not shown>', log: { level: \"i ...",
            "const signingKey = `<value not shown>`",
            "const TOKEN_HEADER = \"x-shop-token\"",
            "const passwordField = process.env[\"PASSWORD_FIELD\"]",
            "const greeting = `Hello \"${name}\"`",
            "const [first, clientSecret] = make(\"<value not shown>\", { password: \"<value not shown>\" }, \"<value n ...",
            "const [first, clientSecret] = make(\"<value not shown>\", { password: \"<value not shown>\" }, \"<value n ...",
            "const jwtSecret = new TextEncoder().encode(\"<value not shown>\")",
            "const signIn = z.object({ password: z.string().min(8, \"Too short\") })",
        ]
    );
    let stored: String = parsed.symbols.iter().map(|s| s.body.as_str()).collect();
    assert!(!stored.contains("correct-horse"), "{stored}");
}

#[test]
fn what_other_files_can_import_is_a_constant_or_a_function() {
    let store = r#"
import { create } from "zustand";
import { z } from "zod";
import { debounce, memoize } from "lodash";
import { useSelector } from "react-redux";
import { Status as LibraryStatus } from "a-library";

export const MAX_ITEMS = 50;
export const orderSchema = z.object({ id: z.string(), note: z.string().max(MAX_ITEMS) });
export const useCart = create<Cart>()((set) => ({ items: [], clear: () => set({ items: [] }) }));
export const search = debounce(async (text: string) => find(text), 200);
export const total = memoize(sum);
export const client = new ApiClient({ retries: MAX_ITEMS });
export const routes = { home: "/", order: (id: string) => `/orders/${id}` } as const;
export const { addItem, removeItem: dropItem } = cart.actions;
export const { useOrders, reducer } = api;
export const again = sum;
export const useAppSelector: TypedUseSelectorHook<State> = useSelector;
export const names: string[] = ["a"], limit = 3;
const OPEN = "open";
export let changed = 1;
function sum() {}
function find(text: string) {}
"#;
    let repo = read(&[("src/store.ts", store)]);
    assert_eq!(
        repo.symbols("src/store.ts"),
        [
            "constant MAX_ITEMS",
            "constant orderSchema",
            "function useCart",
            "function clear",
            "function search",
            "function total",
            "constant client",
            "constant routes",
            "function order",
            "function addItem",
            "function dropItem",
            "function useOrders",
            "constant reducer",
            // `again` is another name of `sum`, `OPEN` is of this file alone, and
            // `changed` can be set to anything.
            "function useAppSelector",
            "constant names",
            "constant limit",
            "function sum",
            "function find",
        ]
    );
    assert_eq!(repo.users("MAX_ITEMS"), ["names client", "names orderSchema"]);
    assert_eq!(repo.users("find"), ["calls search"]);
    assert_eq!(repo.users("sum"), ["names total"]);
    assert_eq!(
        repo.signature("search"),
        "const search = debounce(async (text: string) =>"
    );
    assert_eq!(repo.signature("MAX_ITEMS"), "const MAX_ITEMS = 50");
    assert_eq!(
        repo.signature("orderSchema"),
        "const orderSchema = z.object({ id: z.string(), note: z.string().max(MAX_ITEMS) })"
    );
}

#[test]
fn a_value_that_is_read_has_a_user() {
    let repo = read(&[
        (
            "src/lib/limits.ts",
            r#"
export const MAX_ITEMS = 50;
export const defaults = { size: 1, color: "red" };
export enum Role { Admin, Guest }
export const queryClient = new QueryClient();
export function validate(value: unknown) {}
export const window = 3;
"#,
        ),
        ("src/lib/index.ts", "export * from \"./limits\";\n"),
        (
            "src/cart.ts",
            r#"
import { MAX_ITEMS as most, defaults, Role, queryClient, validate } from "./lib";
import * as limits from "./lib/limits";

export function add(items: string[], role: Role) {
  if (items.length >= most || role === Role.Admin) return;
  const options = { ...defaults, check: validate };
  queryClient.invalidateQueries();
  return options;
}
export const reset = () => limits.defaults;
export function other(defaults: number, validate = defaults) {
  window.close();
  return defaults + validate;
}
function outer() {
  const inner = () => 1;
  return { inner };
}
"#,
        ),
    ]);
    assert_eq!(repo.users("MAX_ITEMS"), ["names add"]);
    assert_eq!(repo.users("defaults"), ["names add", "names reset"]);
    assert_eq!(repo.users("Role"), ["names add"]);
    assert_eq!(repo.users("queryClient"), ["names add"]);
    assert_eq!(repo.users("validate"), ["names add"]);
    // `window` is the one of the browser, and not a constant that has its name.
    assert_eq!(repo.users("window"), [""; 0]);
    // The function is written in the one that hands it out.
    assert_eq!(repo.users("inner"), [""; 0]);
}

#[test]
fn a_type_has_the_functions_and_types_that_name_it_as_users() {
    let repo = read(&[
        (
            "src/types.ts",
            r#"
export interface Order { id: string; lines: Line[]; status: Status }
export type Line = { price: Money };
export type Money = number;
export enum Status { Open, Paid }
export interface Page<T> { rows: T[] }
export type T = string;
export interface Event { name: string }
"#,
        ),
        (
            "src/orders.ts",
            r#"
import type { Order, Page, T } from "./types";
import { Status, Money as Price } from "./types";
import { orderSchema } from "./schema";

export async function load(id: string): Promise<Page<Order>> { return get<Order>(id); }
export const price = (order: Order, open = Status.Open): Price => 1;
export class Repo<T> extends Base<Order> implements Store<T> {
  private last?: Order;
  save(row: T, on: Event): asserts row is T {}
}
export type Input = z.infer<typeof orderSchema>;
export type Keys = { [K in keyof Order]: K };
export function each<Line>(line: Line) {}
export function first(rows: unknown) { return (rows as Order[])[0]; }
"#,
        ),
        ("src/schema.ts", "export const orderSchema = z.object({});\n"),
    ]);
    assert_eq!(
        repo.users("Order"),
        ["names Keys", "names Repo", "names first", "names load", "names price"]
    );
    assert_eq!(repo.users("Page"), ["names load"]);
    assert_eq!(repo.users("Money"), ["names Line", "names price"]);
    assert_eq!(repo.users("Status"), ["names Order", "names price"]);
    assert_eq!(repo.users("orderSchema"), ["names Input"]);
    // `Line` is a parameter of `each` and `T` one of `Repo`, whatever is called so
    // elsewhere. The file does not import `Event`: it is the one of the browser.
    assert_eq!(repo.users("Line"), ["names Order"]);
    assert_eq!(repo.users("T"), [""; 0]);
    assert_eq!(repo.users("Event"), [""; 0]);
}

#[test]
fn a_default_export_in_a_wrapper_is_the_component() {
    let repo = read(&[
        (
            "src/Card.tsx",
            "export default memo(function Card() { return <Badge />; });\nfunction Badge() { return null; }\n",
        ),
        (
            "src/List.tsx",
            "function List() { return null; }\nexport default connect(state)(withTheme(List));\n",
        ),
        (
            "src/Tag.tsx",
            "export default forwardRef((props, ref) => <span ref={ref} />);\n",
        ),
        (
            "src/Page.tsx",
            r#"
import Card from "./Card";
import List from "./List";
import Tag from "./Tag";
export const Page = () => <><Card /><List /><Tag /></>;
"#,
        ),
        (
            "src/Form.tsx",
            r#"
export class Form {
  @bound
  save = throttle(() => { send(); }, 100);
  cache = memoize;
}
export function send() {}
"#,
        ),
    ]);
    for name in ["Card", "default"] {
        assert_eq!(repo.users(name), ["calls Page", "names Page"], "{name}");
    }
    assert_eq!(repo.users("List"), ["calls Page", "names Page", "names src/List.tsx"]);
    assert_eq!(repo.users("Badge"), ["calls Card", "names Card"]);
    assert_eq!(repo.symbols("src/Card.tsx"), ["function Card", "function Badge"]);
    assert_eq!(repo.symbols("src/Tag.tsx"), ["function default"]);
    assert_eq!(
        repo.symbols("src/Form.tsx"),
        ["class Form", "method save", "function send"]
    );
    assert_eq!(repo.users("send"), ["calls save"]);
}

#[test]
fn a_call_with_types_behind_await_or_void_is_a_call() {
    let repo = read(&[
        (
            "src/api.ts",
            "export async function get<T>(path: string): Promise<T> { return null as T; }\nexport const api = { post: async <T>(path: string) => null };\n",
        ),
        (
            "src/use.ts",
            r#"
import { api, get } from "./api";
export async function load() { return await get<Order>("/orders"); }
export async function save() { const done = await api.post<Order>("/orders"); return done; }
export async function plain() { return await get("/orders"); }
export function start() { void get<Order>("/orders"); }
"#,
        ),
    ]);
    assert_eq!(repo.users("get"), ["calls load", "calls plain", "calls start"]);
    assert_eq!(repo.users("api"), ["names save"]);
    assert_eq!(repo.users("post"), ["calls save"]);
}
