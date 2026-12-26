//! The types TypeScript writes, as facts for the resolver, and the little that
//! JavaScript says.

mod types;

use types::{fields, receivers, returns};

const NOTHING: [&str; 0] = [];

#[test]
fn the_type_of_a_parameter_and_of_a_variable() {
    let src = r#"
import { Store, open } from "./store";
import * as shop from "./shop";

async function f(a: Store, b?: Store | null, c: Readonly<Store>, d = new Store(), { e, g: { h } }: Props) {
  a.load();
  b?.load();
  b!.files.load();
  c.load();
  d.load();
  e.load();
  h.load();
  const i = new Store();
  i.load();
  const j: Store = a.other[0];
  j.load();
  const k = new shop.Store();
  k.load();
  const l = await open();
  l.load();
  const m = a.other as Store;
  m.load();
  const n = shop.open();
  n.load();
  const o = Store.open();
  o.load();
  let p: shop.Store;
  p = null;
  p.load();
  const q = <Store>a.other;
  q.load();
  const r = a.other!;
  r.load();
}
interface Props { e: Store; g: { h: Store } }
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "f:6 a = Store",
            "f:7 b = Store",
            "f:8 b = Store",
            "f:9 c = Store",
            "f:10 d = Store",
            "f:11 e = Store",
            "f:14 i = Store",
            "f:16 j = Store",
            "f:18 k = shop.Store",
            "f:20 l = open()",
            "f:22 m = Store",
            "f:24 n = shop.open()",
            "f:26 o = Store.open()",
            "f:29 p = shop.Store",
            "f:31 q = Store",
            "f:33 r = ((Store) _).other",
        ]
    );
}

#[test]
fn what_says_no_class_is_left_out() {
    let src = r#"
import { Store, Cache } from "./store";
type Id = string;
function f<T>(a, b: string, c: Store | Cache, d: Map<string, Store>, e: Store[], g: T, h: Id, i: () => Store, j: any) {
  a.load(); b.load(); c.load(); d.load(); e.load(); g.load(); h.load(); i.load(); j.load();
  const k = new Map<string, Store>();
  k.load();
  (a as Store).load();
}
function g(Store) {
  const a = new Store();
  a.load();
}
"#;
    assert_eq!(receivers("shop/a.ts", src), NOTHING);
}

#[test]
fn a_type_parameter_is_what_it_extends() {
    let src = r#"
import { Store } from "./store";
class T {}
class Box<I extends Store> {
  constructor(private item: I) {}
  first<T>(a: T, b: I): T {
    a.load();
    b.load();
  }
  last(a: T): T { a.load(); }
}
type Same = Store;
function f(a: Same) { a.load(); }
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        ["first:8 b = Store", "last:10 a = T", "f:13 a = Store"]
    );
    assert_eq!(fields("shop/a.ts", src), ["Box:5 item = Store"]);
    assert_eq!(returns("shop/a.ts", src), ["last:10 T = "]);
}

#[test]
fn a_shadowed_name_has_the_type_of_the_nearest_one() {
    let src = r#"
import { Store, Cache } from "./store";
const store = new Store();
function outer() { store.load(); }
function hidden(store) { store.load(); }
function block(flag: boolean) {
  if (flag) {
    const store = new Cache();
    store.load();
  }
  store.load();
}
function oneLine(all) { store.load(); all.map((store) => store.load()); }
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "outer:4 store = Store",
            "block:9 store = Cache",
            "block:11 store = Store"
        ]
    );
}

#[test]
fn a_variable_that_is_set_again() {
    let src = r#"
import { Store, Cache, find } from "./store";
let late = null;
let open: Store | undefined;
let made = new Store();
let mixed;
export function set() {
  late = new Store();
  open = find();
  made = find();
  mixed = new Store();
}
function other() {
  mixed = new Cache();
  late.load();
  open.load();
  made.load();
  mixed.load();
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "other:15 late = Store",
            "other:16 open = Store",
            "other:17 made = Store"
        ]
    );
    // Nothing checks that in JavaScript.
    let js = src.replace(": Store | undefined", "");
    assert_eq!(
        receivers("shop/a.js", &js),
        ["other:15 late = Store", "other:16 open = find()"]
    );
}

#[test]
fn loops_go_over_the_objects_of_a_list() {
    let src = r#"
import { Store } from "./store";
async function f(all: Store[], more: Array<Store>, some: Iterable<Store>, waiting: Promise<Store>, all2: Promise<Store[]>) {
  for (const a of all) a.load();
  for (const b of more) { b.load(); }
  for (const c of some) { c.load(); }
  for (const d in all) { d.load(); }
  const [e] = all;
  e.load();
  const g = all[0];
  g.load();
  const h = await waiting;
  h.load();
  waiting.load();
  for (const i of await all2) { i.load(); }
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "f:4 a = Store",
            "f:5 b = Store",
            "f:6 c = Store",
            "f:9 e = Store",
            "f:11 g = Store",
            "f:13 h = Store",
            "f:15 i = Store",
        ]
    );
}

#[test]
fn the_fields_of_classes_and_shapes() {
    let src = r#"
import { Store, Cache, find } from "./store";
export class Service {
  static shared: Service;
  #log = new Cache();
  size = 1;
  late;
  run = (): Store => this.store;
  constructor(private readonly store: Store, readonly cache: Cache, public name: string, other: Store) {
    this.late = other;
    this.size = other;
  }
  get first(): Store { return this.store; }
  set first(a: Cache) {}
}
export interface Props { store: Store; cache?: Cache; title: string; all: Store[]; open(): Store }
export type Shape = { store: Store };
export type Both = Shape & { cache: Cache };
export type Either = { a: Store } | { b: Store };
"#;
    assert_eq!(
        fields("shop/a.ts", src),
        [
            "Service:4 shared = Service",
            "Service:5 #log = Cache",
            "Service:9 cache = Cache",
            "Service:9 store = Store",
            "Service:10 late = Store",
            "Service:13 first = Store",
            "Props:16 cache = Cache",
            "Props:16 store = Store",
            "Shape:17 store = Store",
            "Both:18 cache = Cache",
        ]
    );
    assert_eq!(returns("shop/a.ts", src), ["run:8 Store = ", "open:16 Store = "]);
}

#[test]
fn react_props() {
    let src = r#"
import { Store } from "./store";
interface Props { store: Store; title: string }
export function Panel({ store, title }: Props) {
  store.load();
  title.load();
  return <b onClick={() => store.close()} />;
}
export const Other = (props: Props) => {
  const { store: s } = props;
  s.load();
  return props.store.load();
};
"#;
    assert_eq!(
        receivers("shop/a.tsx", src),
        [
            "Panel:5 store = Store",
            "Panel:7 store = Store",
            "Other:11 s = Store",
            "Other:12 props = Props",
        ]
    );
}

#[test]
fn what_functions_return() {
    let src = r#"
import { Store, Cache } from "./store";
function a(): Store {}
async function b(): Promise<Store> {}
const c = async (): Promise<Store | null> => null;
function d(): Store[] {}
function e(): void {}
function g(): Store | Cache {}
function h() { return new Store(); }
class Box {
  i(): this { return this; }
  j(): Box { return this; }
}
abstract class Base { abstract k(): Store; }
function l(a: string): Store;
function l(a: number): Store;
function l(a: any): Store {}
function m(a: any): a is Store {}
"#;
    assert_eq!(
        returns("shop/a.ts", src),
        [
            "a:3 Store = ",
            "b:4 Store = Promise",
            "c:5 Store = Promise",
            "h:9 Store = ",
            "i:11 Self = ",
            "j:12 Box = ",
            "k:14 Store = ",
            "l:17 Store = ",
        ]
    );
}

#[test]
fn a_function_without_a_written_type_returns_what_all_its_returns_give() {
    let src = r#"
import { Store, Cache, open, base } from "./store";
const shared = new Store();
let late: Store | null = null;
function a() { if (shared) return null; return new Store(); }
function b() { if (shared) return new Cache(); return new Store(); }
function c() { if (shared) return base; return new Store(); }
async function d() { return new Store(); }
const e = () => new Store();
const f = async () => (await open());
function g() { return shared; }
function h() { late = late ?? new Store(); return late; }
function i(store: Store) { for (;;) { const made = store; return made; } }
function j() { const later = () => { return new Cache(); }; return new Store(); }
function k() { [1].map(() => new Store()); }
function* l() { return new Store(); }
class Shop {
  store = new Store();
  *m() { return new Store(); }
  n() { return this.store; }
  o() { return this; }
  get p() { return new Store(); }
  u() { if (shared) return this; return new Shop(); }
}
function q() { return a(); }
function r() { return r(); }
declare function s();
function t() { return s() ?? new Store(); }
"#;
    assert_eq!(
        returns("shop/a.ts", src),
        [
            "a:5 Store = ",
            "d:8 Store = Promise",
            "e:9 Store = ",
            "f:10 open() = Promise",
            "g:11 Store = ",
            "h:12 Store = ",
            "i:13 Store = ",
            "j:14 Store = ",
            "later:14 Cache = ",
            "n:20 Store = ",
            "o:21 Self = ",
            "u:23 Shop = ",
            "q:25 Store = ",
        ]
    );
    // A script can declare two functions of one name.
    let src =
        "function a() { return new Store(); }\nfunction a() { return new Cache(); }\nfunction b() { return a(); }";
    assert_eq!(returns("shop/a.js", src), NOTHING);
}

#[test]
fn functions_of_the_file() {
    let src = r#"
import { Store } from "./store";
async function open(): Promise<Store> {}
function plain() { return new Store(); }
class Service {
  private store = new Store();
  find(): Store {}
  async run() {
    const a = await open();
    a.load();
    const b = open();
    b.load();
    const c = plain();
    c.load();
    const d = this.find();
    d.load();
    const e = this.store;
    e.load();
    const g = this.inherited();
    g.load();
    const h = this.store.copy();
    h.load();
  }
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "run:10 a = Store",
            "run:14 c = Store",
            "run:16 d = Store",
            "run:18 e = Store",
            "run:20 g = Service.inherited()",
            "run:22 h = Store.copy()",
        ]
    );
}

#[test]
fn this_is_what_is_around_the_code() {
    let src = r#"
import { Store } from "./store";
class Service {
  private store: Store;
  handle = () => { const a = this.store; a.load(); };
  run() {
    const later = () => { const b = this.store; b.load(); };
    const other = function () { const c = this.store; c.load(); };
    const all = { go() { const d = this.store; d.load(); } };
    const me = this;
    me.run();
  }
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        ["handle:5 a = Store", "later:7 b = Store", "run:11 me = Service"]
    );
}

#[test]
fn javascript_says_what_new_makes_and_what_is_called() {
    let src = r#"
import { Store, open } from "./store";
class Service {
  cache = new Store();
  constructor(other) {
    this.store = new Store();
    this.other = other;
  }
  run() { const a = this.store; a.load(); }
}
function f(b = new Store()) {
  const a = new Store();
  a.load();
  const c = open();
  c.load();
  b.load();
}
"#;
    assert_eq!(
        receivers("shop/a.js", src),
        ["run:9 a = Store", "f:13 a = Store", "f:15 c = open()"]
    );
    assert_eq!(
        fields("shop/a.js", src),
        ["Service:4 cache = Store", "Service:6 store = Store"]
    );
}

#[test]
fn a_very_deep_file_does_not_stop_the_reader() {
    let deep = 3000;
    let around = |open: &str, inner: &str, close: &str| format!("{}{inner}{}", open.repeat(deep), close.repeat(deep));
    let route = |handler: &str| format!("import e from \"express\";\nconst app = e();\napp.get(\"/a\", {handler});");
    for src in [
        format!("function f(a: {}) {{ a.load(); }}", around("Array<", "Store", ">")),
        format!("function f(a: {}) {{ a.load(); }}", around("{ b: ", "Store", "}")),
        format!("function f(a: {}) {{ a.load(); }}", around("(", "Store", ")")),
        format!("const a = {}; a.load();", around("(", "new Store()", ")")),
        format!("const a = {}; a.load();", around("load(", "", ")")),
        format!("const a = new Store(){}; a.load();", ".load()".repeat(deep)),
        format!("const a = {}new Store(); a.load();", "a ?? ".repeat(deep)),
        format!("export const a = b{};", " as any".repeat(deep)),
        format!("export const a = b{};", " satisfies Store".repeat(deep)),
        format!("export type A = typeof a{};", ".b".repeat(2 * deep)),
        format!("function f({}) {{ fetch(b); }}", around("{ a: ", "b", "}")),
        format!(
            "function f({{ a: {}, ...first }}) {{ fetch(first); }}",
            around("{ a: ", "b", ", ...r }")
        ),
        format!("a{}();", "!".repeat(deep)),
        format!("app.use(a{});", ".b".repeat(deep)),
        route(&around("[[", "load", "]]")),
        route(&around("{ options: ", "{ handler: load }", "}")),
        format!("{}a.load();{}", "function f(a: Store) { ".repeat(200), "}".repeat(200)),
        around("class A { b = ", "new Store()", "}"),
        around("a => ", "a.load()", ""),
        around("if (a) { const a = new Store(); ", "a.load();", "}"),
    ] {
        types::parse("shop/a.ts", &src);
    }
}

#[test]
fn what_other_files_import_of_a_module() {
    let src = r#"
import { Store, open } from "./store";
import client from "./client";
export const a = new Store();
export const b: Store = open()!, c = open();
const d = new Store();
const e = d;
export { d, e as f, client as g, client };
export default d;
export function load() {}
export const text = "a", number = 1, list = [new Store()];
"#;
    assert_eq!(
        fields("shop/a.ts", src),
        [
            "a:4 a = Store",
            "a:5 b = Store",
            "a:5 c = open()",
            "a:8 d = Store",
            "a:8 f = Store",
            "a:8 g = =client",
            "a:9 default = Store",
        ]
    );
    // A class or a function that is the default is a symbol, and an import is not.
    for (src, said) in [
        ("export default new Store();", vec!["a:1 default = Store"]),
        (
            "import client from './client';\nexport default client;",
            vec!["a:2 default = =client"],
        ),
        ("class Store {}\nexport default Store;", vec![]),
        ("function load() {}\nexport default load;", vec![]),
        ("export default () => {};", vec![]),
        ("export * from './store';\nexport { d } from './d';", vec![]),
    ] {
        assert_eq!(fields("shop/a.ts", src), said, "{src}");
    }
}

#[test]
fn what_can_be_set_again_is_no_constant_of_a_module() {
    let src = r#"
import { Store } from "./store";
export let a = new Store();
export var b = new Store();
let c = new Store();
export { c };
function make() { const d = new Store(); return d; }
const hidden = new Store();
"#;
    assert_eq!(fields("shop/a.ts", src), NOTHING);
    assert_eq!(fields("shop/a.ts", "let c = new Store();\nexport default c;"), NOTHING);
}

#[test]
fn the_object_that_a_constant_holds() {
    let src = r#"
import { Store, send } from "./store";
function local() {}
const store = new Store();
export const api = {
  load() {},
  save: async (id) => {},
  send,
  other: local,
  store,
  made: new Store(),
  get client(): Store { return store; },
  text: "a",
  'inner': { find() {}, deeper: { drop: () => {} } },
  labels: { a: "b" },
};
const words = { a: "b", c: { d: 1 } };
export { words };
function f() { api.load(); words.a(); const again = api; again.save(1); api.store.load(); }
"#;
    assert_eq!(
        fields("shop/a.ts", src),
        [
            "a:5 api = {api}",
            "a:8 api.send = =send",
            "a:9 api.other = =local",
            "a:10 api.store = Store",
            "a:11 api.made = Store",
            "a:12 api.client = Store",
            "a:14 api.inner = {api.inner}",
            "a:14 api.inner.deeper = {api.inner.deeper}",
        ]
    );
    // `api.store` is asked for with the constant that it starts with.
    assert_eq!(receivers("shop/a.ts", src), ["f:19 again = {api}", "f:19 api = {api}"]);
}

#[test]
fn the_object_that_a_function_hands_back() {
    let src = r#"
import { Store, track, useState } from "./store";
const limit = 1, shared = new Store();
export function useCart(first: string) {
  const [items, setItems] = useState([]);
  const add = (item) => setItems([item]);
  function clear() {}
  function reset() {}
  let late = () => {};
  late = add;
  const store = new Store();
  return {
    items, add, empty: clear, late, track, store, shared, first, limit,
    made: new Store(), count() {}, last: () => 1, more: { clear, deeper: { add } },
  };
}
const useOther = async () => { function add() {} return { add }; };
export default function useDefault() { function add() {} if (limit) { return null; } return { add }; }
"#;
    assert_eq!(
        fields("shop/a.ts", src),
        [
            "a:13 useCart().add = =useCart.add",
            "a:13 useCart().empty = =useCart.clear",
            "a:13 useCart().shared = Store",
            "a:13 useCart().store = Store",
            "a:13 useCart().track = =track",
            "a:14 useCart().made = Store",
            "a:14 useCart().more = {useCart().more}",
            "a:14 useCart().more.clear = =useCart.clear",
            "a:14 useCart().more.deeper = {useCart().more.deeper}",
            "a:14 useCart().more.deeper.add = =useCart.add",
            "a:17 useOther().add = =useOther.add",
            "a:18 useDefault().add = =useDefault.add",
        ]
    );
    assert_eq!(
        returns("shop/a.ts", src),
        [
            "useCart:4 {useCart()} = ",
            "useOther:17 {useOther()} = Promise",
            "useDefault:18 {useDefault()} = ",
        ]
    );
}

#[test]
fn an_object_that_is_not_the_only_one_is_not_handed_back() {
    for body in [
        "if (a) { return { add }; } return { add: clear };",
        "return { add, ...a };",
        "return { add, [a]: clear };",
        "return a ? { add } : a;",
        "return Object.freeze({ add });",
        "const later = () => { return { add }; };",
    ] {
        let src = format!("export function use(a) {{ function add() {{}} function clear() {{}} {body} }}");
        assert_eq!(returns("shop/a.ts", &src), NOTHING, "{body}");
    }
    // What stands in a function that is no part of the module itself has no place.
    let src = "function f() { function use() { function add() {} return { add }; } use().add(); }";
    assert_eq!(returns("shop/a.ts", src), NOTHING);
    // A generator gives something else.
    let src = "function* use() { function add() {} return { add }; }";
    assert_eq!(returns("shop/a.ts", src), NOTHING);
}

#[test]
fn what_the_object_does_not_say_the_written_type_does() {
    let src = r#"
import { Store } from "./store";
function make(): { store: Store; other: Store } {
  const made = Object.create(null);
  return { store: made, other: new Store() };
}
interface Api { store: Store; open(): Store }
const api: Api = { store: load(), open() { return load(); } };
async function later(): Promise<Api> { function add() {} return { add, store: load() }; }
async function run() {
  const { store, other } = make();
  store.load();
  other.load();
  const a = api.store, b = api.open();
  a.load();
  b.load();
  const c = (await later()).store;
  c.load();
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "run:12 store = Store",
            "run:13 other = Store",
            "run:14 api = {api}Api",
            "run:15 a = Store",
            "run:16 b = Store",
            "run:18 c = Store",
        ]
    );
}

#[test]
fn a_variable_that_is_called_says_where_its_function_is_from() {
    let src = r#"
import { useCart, open, Store, client } from "./store";
function make() { function save() {} return { save }; }
async function f(cart) {
  const { add, clear: empty, ...rest } = useCart();
  add(1);
  empty();
  rest.add();
  const again = useCart().add;
  again();
  const { load } = await open();
  load();
  const { all } = Store.open();
  all();
  const made = make(), { save } = made;
  save();
  const { find } = new Store();
  find();
}
function g(cart) {
  let { add } = useCart();
  add = cart.add;
  add();
  const { clear = add } = useCart();
  clear();
  const { reset } = cart;
  reset();
  const { more: { drop } } = useCart();
  drop();
  { const { one } = useCart(); one(); } { const one = cart.one; one(); }
  const { two } = useCart(); two(); [cart].map((two) => two());
}
"#;
    assert_eq!(
        receivers("shop/a.ts", src),
        [
            "f:6 add() = useCart().add",
            "f:7 empty() = useCart().clear",
            "f:10 again() = useCart().add",
            "f:12 load() = open().load",
            "f:14 all() = Store.open().all",
            "f:16 save() = =make.save",
            "f:18 find() = Store.find",
        ]
    );
}

#[test]
fn an_object_keeps_the_type_that_is_written_for_it() {
    for src in [
        "export const api: Api = { load() {} };",
        "export const api = { load() {} } as Api;",
        "export const api = ({ load() {} }) satisfies Api;",
        "const api: Api = { load() {} };\nexport { api };",
    ] {
        let field = fields("shop/a.ts", src);
        assert_eq!(field.len(), 1, "{src}");
        assert!(field[0].ends_with("api = {api}Api"), "{src}: {field:?}");
    }
    assert_eq!(
        fields("shop/a.ts", "export const api = { load() {} } as const;"),
        ["a:1 api = {api}"]
    );
    // Without a function in it only the type is known.
    assert_eq!(
        fields("shop/a.ts", "export const api: Api = { url: '/a' };"),
        ["a:1 api = Api"]
    );
    // The type says what stands in the object, too.
    let src = "interface Api { store: Store }\nexport const api: Api = { store: make(), load() {} };";
    assert_eq!(fields("shop/a.ts", src), ["Api:1 store = Store", "a:2 api = {api}Api"]);
}

#[test]
fn an_object_without_a_name_is_the_default() {
    let src = "import { send } from './send';\nexport default { load() {}, send, in: { find() {} } };";
    let said = [
        "a:2 default = {default}",
        "a:2 default.in = {default.in}",
        "a:2 default.load = =load",
        "a:2 default.send = =send",
    ];
    assert_eq!(fields("shop/a.ts", src), said);
    let common = "import { send } from './send';\nmodule.exports = { load() {}, send, in: { find() {} } };";
    assert_eq!(fields("shop/a.js", common), said);
}

#[test]
fn what_a_common_js_module_exports() {
    let src = r#"
const { Store } = require("./store");
const store = new Store();
exports.a = store;
module.exports.b = new Store();
exports.c = function () {};
exports.d.e = store;
other.f = store;
"#;
    // `store` is the name of the first in the file, where others are led to it.
    assert_eq!(
        fields("shop/a.js", src),
        ["a:4 a = Store", "a:4 store = Store", "a:5 b = Store"]
    );
    assert_eq!(
        fields("shop/a.js", "module.exports = new Store();"),
        ["a:1 default = Store"]
    );
    // Set again in a branch or in a function, it can be something else.
    for src in [
        "module.exports = new Store();\nif (test) module.exports = other;",
        "module.exports = { load() {} };\nif (test) { module.exports = other; }",
        "module.exports = { load() {} };\nmodule.exports.load = other;",
        "module.exports.b = new Store();\nfunction reset() { exports.b = other; }",
    ] {
        assert_eq!(fields("shop/a.js", src), NOTHING, "{src}");
    }
    // Another name is, and what a function calls `module`.
    for src in [
        "module.exports = new Store();\nif (test) module.exports.reset = other;",
        "module.exports = new Store();\nfunction bundle(module) { module.exports = other; }",
    ] {
        assert_eq!(fields("shop/a.js", src), ["a:1 default = Store"], "{src}");
    }
}

#[test]
fn an_object_in_which_something_is_replaced_says_nothing() {
    for src in [
        // `other` can have a `load` too.
        "export const api = { load() {}, ...other };",
        "export const api = { load() {}, [name]: other };",
        "export const api = { load() {}, load: other };",
        // Replaced further down, in a function too.
        "export const api = { load() {} };\napi.load = other;",
        "export const api = { load() {} };\nfunction f() { api['load'] = other; }",
        "export const api = { load() {} };\nfor (const name of names) (api as any)[name] = other;",
        "const words = { a: 'b' };\nexport { words };",
    ] {
        assert_eq!(fields("shop/a.ts", src), NOTHING, "{src}");
    }
    for src in [
        "export const api = { ...other, load() {} };",
        "export const api = { [name]: other, load() {} };",
        // Something else in it is set, or a variable of that name.
        "export const api = { load() {} };\napi.url = other;",
        "export const api = { load() {} };\nfunction f(api) { api.load = other; }",
    ] {
        assert_eq!(fields("shop/a.ts", src), ["a:1 api = {api}"], "{src}");
    }
    // Only the object in it that is changed.
    let src = "export const api = { load() {}, in: { find() {} }, of: { find() {} } };\napi.in.find = other;";
    assert_eq!(fields("shop/a.ts", src), ["a:1 api = {api}", "a:1 api.of = {api.of}"]);
}
