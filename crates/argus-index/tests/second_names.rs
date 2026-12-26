//! Things of a TypeScript or JavaScript file that other files get under another name:
//! `export { BaseButton as Button }`. Every name here is invented.

use argus_core::{kind, method, EdgeType, ResolveInput, Resolved};

struct Repo {
    input: ResolveInput,
    resolved: Resolved,
}

fn read(files: &[(&str, &str)]) -> Repo {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let parsed = argus_index::parse_file(path, "shop", src.as_bytes(), "h");
        let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
    }
    let resolved = argus_resolve::resolve(&input);
    Repo { input, resolved }
}

impl Repo {
    fn name(&self, id: &str) -> String {
        match self.input.symbols.iter().find(|s| s.id == id) {
            Some(s) if s.kind == kind::MODULE => s.file_path.clone(),
            Some(s) => {
                let (_, name) = s
                    .qualified_name
                    .split_once(&format!("{}.", stem(&s.file_path)))
                    .unwrap();
                format!("{}:{name}", stem(&s.file_path))
            }
            None => id.to_string(),
        }
    }

    /// The links from the functions of a file, as `main calls util:format`, with a question
    /// mark for one that is not certain.
    fn links(&self, file: &str) -> Vec<String> {
        let own = |id: &str| self.input.symbols.iter().find(|s| s.id == id && s.file_path == file);
        let mut found = Vec::new();
        for e in &self.resolved.edges {
            let how = match e.edge_type {
                EdgeType::Calls => "calls",
                EdgeType::References => "names",
                EdgeType::Inherits | EdgeType::Implements => "is",
                _ => continue,
            };
            let Some(from) = own(&e.from).filter(|_| e.method != method::UNRESOLVED) else {
                continue;
            };
            let sure = if e.method == method::STATIC { "" } else { "?" };
            found.push(format!("{} {sure}{how} {}", from.name, self.name(&e.to)));
        }
        found.sort();
        found.dedup();
        found
    }
}

fn stem(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.split('.').next().unwrap_or(file)
}

/// The links of `app`, which takes `names` from a file `parts` with this in it.
fn from_parts(ending: &str, parts: &str, app: &str) -> Vec<String> {
    let (parts_at, app_at) = (format!("src/parts.{ending}"), format!("src/app.{ending}"));
    read(&[(&parts_at, parts), (&app_at, app)]).links(&app_at)
}

#[test]
fn what_is_exported_under_another_name_is_the_thing_of_the_file() {
    let parts = r#"
function BaseButton(props: { label: string }) {
  return <button>{props.label}</button>;
}
class BaseStore {
  add(id: string) {}
}
interface OrderRow { id: string }
export { BaseButton as Button, BaseStore as Store };
export type { OrderRow as Order };
"#;
    let app = r#"
import { Button, Store } from "./parts";
import type { Order } from "./parts";
export function Page() {
  return <Button label="x" />;
}
export function open() {
  return Button({ label: "x" });
}
export class Cart extends Store {
  fill(order: Order) {
    this.add(order.id);
  }
}
"#;
    assert_eq!(
        from_parts("tsx", parts, app),
        [
            "Cart is parts:BaseStore",
            "Page calls parts:BaseButton",
            "Page names parts:BaseButton",
            "fill calls parts:BaseStore.add",
            "fill names parts:OrderRow",
            "open calls parts:BaseButton",
        ]
    );
}

#[test]
fn a_constant_that_is_only_another_name_leads_to_what_it_names() {
    let parts = r#"
import { trim } from "./text";
function formatMoney(n: number) { return n.toFixed(2); }
function BaseCard() { return <div />; }
const plain = formatMoney;
export const money = plain;
export const Card = BaseCard as unknown as () => null;
export const short = trim;
const second = formatMoney;
export { second as asMoney };
export default plain;
"#;
    let app = r#"
import format, { asMoney, Card, money, short } from "./parts";
export const Page = () => <Card />;
export function a() { return money(1); }
export function b() { return asMoney(1); }
export function c() { return format(1); }
export function d() { return short("x"); }
"#;
    let repo = read(&[
        ("src/text.ts", "export function trim(s: string) { return s.trim(); }"),
        ("src/parts.tsx", parts),
        ("src/app.tsx", app),
    ]);
    assert_eq!(
        repo.links("src/app.tsx"),
        [
            "Page calls parts:BaseCard",
            "Page names parts:BaseCard",
            "a calls parts:formatMoney",
            "b calls parts:formatMoney",
            "c calls parts:formatMoney",
            "d calls text:trim",
        ]
    );
}

#[test]
fn the_name_for_other_files_is_not_the_name_in_the_file() {
    let parts = r#"
import { Button } from "some-library";
function OwnButton() {
  return <Button />;
}
function first() {}
function other() { first(); }
export { OwnButton as Button };
export { first as other, other as first };
"#;
    let app = r#"
import { Button, first, other } from "./parts";
export function Page() { return <Button />; }
export function a() { first(); }
export function b() { other(); }
"#;
    let repo = read(&[("src/parts.tsx", parts), ("src/app.tsx", app)]);
    assert_eq!(repo.links("src/parts.tsx"), ["other calls parts:first"]);
    assert_eq!(
        repo.links("src/app.tsx"),
        [
            "Page calls parts:OwnButton",
            "Page names parts:OwnButton",
            "a calls parts:other",
            "b calls parts:first"
        ]
    );
}

#[test]
fn what_a_file_imports_can_be_handed_on_under_another_name() {
    let files = "export function open() {}\nexport class Reader { read() {} }\nexport const reader = new Reader();";
    let parts = r#"
import * as files from "./files";
import { open, reader } from "./files";
export { files as disk, open as openFile, reader as fromDisk };
export default open;
"#;
    let app = r#"
import start, { disk, fromDisk, openFile } from "./parts";
import * as parts from "./parts";
export function a() { openFile(); }
export function b() { start(); }
export function c() { disk.open(); }
export function d() { fromDisk.read(); }
export function e() { parts.openFile(); }
export function f() { parts.disk.open(); }
"#;
    let repo = read(&[("src/files.ts", files), ("src/parts.ts", parts), ("src/app.ts", app)]);
    assert_eq!(
        repo.links("src/app.ts"),
        [
            "a calls files:open",
            "b calls files:open",
            "c calls files:open",
            "d calls files:Reader.read",
            "d names files:reader",
            "e calls files:open",
            "f calls files:open",
        ]
    );
}

#[test]
fn what_a_constant_holds_is_known_under_its_other_name() {
    let parts = r#"
class Client { load() {} }
const client = new Client();
const tools = { clean() {} };
export { client as api, tools as helpers };
export default client;
"#;
    let app = r#"
import whole, { api, helpers } from "./parts";
export function a() { api.load(); }
export function b() { helpers.clean(); }
export function c() { whole.load(); }
"#;
    assert_eq!(
        from_parts("ts", parts, app),
        [
            "a calls parts:Client.load",
            "a names parts:client",
            "b calls parts:tools.clean",
            "b names parts:tools",
            "c calls parts:Client.load",
            "c names parts:client",
        ]
    );
}

#[test]
fn something_of_a_library_stays_one_under_another_name() {
    let parts = r#"
import axios from "axios";
export { axios as http };
export class Orders { get(id: string) {} }
"#;
    let app = r#"
import { http } from "./parts";
export function a() { http.get("/orders"); }
"#;
    assert_eq!(from_parts("ts", parts, app), Vec::<String>::new());
}

#[test]
fn common_js_can_export_under_another_name() {
    let parts = r#"
function loadOrders() {}
function closeOrder() {}
function one() {}
function two() {}
exports.load = loadOrders;
module.exports.close = closeOrder;
exports.twice = one;
exports.twice = two;
exports.maybe = one;
if (process.env.FAST) {
  exports.maybe = two;
}
"#;
    let app = r#"
const { load, close, twice, maybe } = require("./parts");
function a() { load(); }
function b() { close(); }
function c() { twice(); }
function d() { maybe(); }
"#;
    assert_eq!(
        from_parts("js", parts, app),
        ["a calls parts:loadOrders", "b calls parts:closeOrder"]
    );
}

/// `const make = require("./one")` with `module.exports = function buildOne() {}`
#[test]
fn a_module_of_common_js_can_be_one_thing() {
    let files = [
        ("src/one.js", "module.exports = function buildOne(x) { return x; };"),
        ("src/two.js", "class Two { go() {} static open() {} }\nmodule.exports = Two;"),
        ("src/three.js", "function three() {}\nmodule.exports = three;\nmodule.exports.help = function () {};"),
        ("src/five.js", "module.exports = async (x) => x;"),
        ("src/plain.js", "function helpUs() {}\nmodule.exports = { helpUs };"),
        (
            "src/either.js",
            "function slow() {}\nfunction fast() {}\nif (process.env.FAST) module.exports = fast;\nelse module.exports = slow;",
        ),
        ("src/esm.mjs", "export default function three() {}"),
    ];
    let app = r#"
const make = require("./one");
const Zwei = require("./two");
const drei = require("./three");
const five = require("./five");
const plain = require("./plain");
const either = require("./either");
const esm = require("./esm.mjs");
function a() { make(1); }
function b() { new Zwei().go(); }
function c() { Zwei.open(); }
function d() { drei(); }
function e() { drei.help(); }
function f() { five(1); }
function g() { plain(); }
function h() { either(); }
function i() { esm(); }
function j(router) { router.get("/", make, drei); }
class Drei extends Zwei { run() { this.go(); } }
"#;
    let mut all = files.to_vec();
    all.push(("src/app.js", app));
    let found = read(&all).links("src/app.js");
    assert_eq!(
        found,
        [
            "Drei is two:Two",
            "a calls one:buildOne",
            "b calls two:Two",
            "b calls two:Two.go",
            "c calls two:Two.open",
            "d calls three:three",
            "e calls three:help",
            "f calls five:default",
            "j names one:buildOne",
            "j names three:three",
            "run calls two:Two.go",
        ]
    );
    // And a file can hand that on, or give it another name.
    let mut files = files.to_vec();
    files.extend([
        ("src/four.js", "function saveFour() {}\nfunction other() {}\nmodule.exports = { store: saveFour, other };"),
        ("src/index.js", "module.exports = require('./one');"),
        ("src/again.js", "module.exports = require('./index.js');"),
        (
            "src/all.js",
            "module.exports = {\n  make: require('./one'),\n  Zwei: require('./two'),\n  save: require('./four').store,\n};",
        ),
        ("src/old.js", "exports = module.exports = open;\nfunction open() {}\nexports.make = require('./one');"),
        ("src/lib/index.js", "module.exports = require('../all');"),
        (
            "src/app.js",
            r#"
const again = require("./again");
const { make, Zwei, save } = require("./all");
const all = require("./all");
const { store, other } = require("./four");
const old = require("./old");
const lib = require("./lib");
const { save: keep } = require("./lib");
function a() { again(1); }
function b() { make(1); }
function c() { new Zwei().go(); }
function d() { save(); }
function e() { all.make(1); }
function f() { store(); other(); }
function g() { old(); old.make(1); }
function h() { lib.make(1); lib.save(); new lib.Zwei().go(); }
function i() { keep(); }
"#,
        ),
    ]);
    let found = read(&files).links("src/app.js");
    assert_eq!(
        found,
        [
            "a calls one:buildOne",
            "b calls one:buildOne",
            "c calls two:Two",
            "c calls two:Two.go",
            "d calls four:saveFour",
            "e calls one:buildOne",
            "f calls four:other",
            "f calls four:saveFour",
            "g calls old:open",
            "g calls one:buildOne",
            "h calls four:saveFour",
            "h calls one:buildOne",
            "h calls two:Two",
            "h calls two:Two.go",
            "i calls four:saveFour",
        ]
    );
    // Not when the file can hand out something else.
    for exports in [
        "module.exports = { store: saveFour };\nif (process.env.FAST) module.exports = { store: other };",
        "module.exports = { store: saveFour };\nmodule.exports.store = other;",
        "module.exports = { store: saveFour, ...require('./plain') };",
        "module.exports = { store: saveFour };\nmodule.exports = { other };",
    ] {
        let four = format!("function saveFour() {{}}\nfunction other() {{}}\n{exports}\n");
        let app = "const { store } = require('./four');\nfunction f() { store(); }\n";
        let files = [("src/four.js", four.as_str()), ("src/app.js", app)];
        assert_eq!(read(&files).links("src/app.js"), Vec::<String>::new(), "{exports}");
    }
    // TypeScript has a word for it.
    let files = [
        ("src/open.ts", "function openShop() {}\nexport = openShop;"),
        (
            "src/app.ts",
            "import open = require(\"./open\");\nimport * as again from \"./open\";\nimport third from \"./open\";\n\
             export function a() { open(); }\nexport function b() { again(); }\nexport function c() { third(); }\n",
        ),
    ];
    assert_eq!(
        read(&files).links("src/app.ts"),
        [
            "a calls open:openShop",
            "b calls open:openShop",
            "c calls open:openShop"
        ]
    );
}

#[test]
fn a_value_that_can_be_another_one_is_no_second_name() {
    let parts = r#"
async function load() {}
function pick() {}
export const loaded = await load;
export let current = pick;
export const of = (list: string[]) => pick;
"#;
    let app = r#"
import { current, loaded, of } from "./parts";
export function a() { loaded(); }
export function b() { current(); }
export function c() { of([]); }
"#;
    assert_eq!(from_parts("ts", parts, app), ["c calls parts:of"]);
}
