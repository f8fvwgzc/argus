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
    assert_eq!(receivers("shop/a.js", &js), ["other:15 late = Store"]);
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
            "i:11 Self = ",
            "j:12 Box = ",
            "k:14 Store = ",
            "l:17 Store = ",
        ]
    );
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
fn javascript_only_says_what_new_makes() {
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
    assert_eq!(receivers("shop/a.js", src), ["run:9 a = Store", "f:13 a = Store"]);
    assert_eq!(
        fields("shop/a.js", src),
        ["Service:4 cache = Store", "Service:6 store = Store"]
    );
}

#[test]
fn a_very_deep_file_does_not_stop_the_reader() {
    let deep = 3000;
    let around = |open: &str, inner: &str, close: &str| format!("{}{inner}{}", open.repeat(deep), close.repeat(deep));
    for src in [
        format!("function f(a: {}) {{ a.load(); }}", around("Array<", "Store", ">")),
        format!("function f(a: {}) {{ a.load(); }}", around("{ b: ", "Store", "}")),
        format!("function f(a: {}) {{ a.load(); }}", around("(", "Store", ")")),
        format!("const a = {}; a.load();", around("(", "new Store()", ")")),
        format!("const a = {}; a.load();", around("load(", "", ")")),
        format!("const a = new Store(){}; a.load();", ".load()".repeat(deep)),
        format!("const a = {}new Store(); a.load();", "a ?? ".repeat(deep)),
        format!("{}a.load();{}", "function f(a: Store) { ".repeat(200), "}".repeat(200)),
        around("class A { b = ", "new Store()", "}"),
        around("a => ", "a.load()", ""),
        around("if (a) { const a = new Store(); ", "a.load();", "}"),
    ] {
        types::parse("shop/a.ts", &src);
    }
}
