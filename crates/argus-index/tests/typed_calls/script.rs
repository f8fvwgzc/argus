//! TypeScript: parameters, fields, results, interfaces and the imports of a file.

use super::calls;
use argus_core::EdgeType;

const STORE: (&str, &str) = (
    "src/store.ts",
    r#"export class Files {
  loadAll(): void {}
}
export class Base {
  keepAll(): void {}
}
export class Store extends Base {
  files: Files = new Files();
  loadAll(): void {}
  rows(): Files { return this.files; }
  async later(): Promise<Files> { return this.files; }
}
export function openStore(path: string): Store { return new Store(); }
"#,
);

const CACHE: (&str, &str) = (
    "src/cache.ts",
    "export class Cache {\n  loadAll(): void {}\n  keepAll(): void {}\n}\n",
);

const OLD: (&str, &str) = ("src/old.ts", "export class Store {\n  loadAll(): void {}\n}\n");

const SOURCE: (&str, &str) = ("src/source.ts", "export interface Source {\n  readAll(): number;\n}\n");

fn disk(path: &str, class: &str) -> (String, String) {
    (
        path.to_string(),
        format!("import {{ Source }} from './source';\nexport class {class} implements Source {{\n  readAll(): number {{ return 1; }}\n}}\n"),
    )
}

fn script(body: &str) -> Vec<String> {
    with(&[], body)
}

/// What `body` calls in a method `run` of a class that has a `Store`.
fn with(more: &[(String, String)], body: &str) -> Vec<String> {
    let text = format!(
        r#"import {{ Client }} from "redis";
import {{ Store, openStore }} from "./store";
import type {{ Source }} from "./source";

export class Shop {{
  constructor(private store: Store, private client: Client) {{}}

  async run(store: Store, client: Client, source: Source, any: any) {{
    {body}
  }}
}}
"#
    );
    let mut files = vec![STORE, CACHE, OLD, SOURCE, ("src/shop.ts", text.as_str())];
    files.extend(more.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    calls(&files, "Shop.run")
}

#[test]
fn the_type_says_which_class_is_called() {
    assert_eq!(script("store.loadAll();"), ["static Store.loadAll"]);
    assert_eq!(script("this.store.loadAll();"), ["static Store.loadAll"]);
    assert_eq!(script("this.store!.loadAll();"), ["static Store.loadAll"]);
    assert_eq!(script("store.keepAll();"), ["static Base.keepAll"]);
    assert_eq!(script("store.files.loadAll();"), ["static Files.loadAll"]);
    assert_eq!(script("this.store.files.loadAll();"), ["static Files.loadAll"]);
    assert_eq!(
        script("store.rows().loadAll();"),
        ["static Files.loadAll", "static Store.rows"]
    );
    assert_eq!(
        script("(await store.later()).loadAll();"),
        ["static Files.loadAll", "static Store.later"]
    );
    assert_eq!(
        script("const rows = await store.later(); rows.loadAll();"),
        ["static Files.loadAll", "static Store.later"]
    );
    assert_eq!(
        script("const opened = openStore('x'); opened.loadAll();"),
        ["static Store.loadAll", "static store.openStore"]
    );
    assert_eq!(
        script("const made = new Store(); made.loadAll();"),
        ["static Store.loadAll", "static store.Store"]
    );
    // An arrow function has the `this` of the method.
    assert_eq!(
        script("any.then(() => this.store.loadAll());"),
        ["static Store.loadAll"]
    );
}

#[test]
fn an_interface_leads_to_the_one_class_that_has_it() {
    let named = "static Source.readAll";
    let one = disk("src/disk.ts", "Disk");
    let two = disk("src/net.ts", "Net");
    assert_eq!(
        with(std::slice::from_ref(&one), "source.readAll();"),
        ["inferred Disk.readAll", named]
    );
    assert_eq!(with(&[one.clone(), two], "source.readAll();"), [named]);
    let fake = disk("src/shop.test.ts", "Fake");
    assert_eq!(
        with(&[one.clone(), fake], "source.readAll();"),
        ["inferred Disk.readAll", named]
    );
    // A class need not say that it fits.
    let silent = (
        "src/net.ts".to_string(),
        "export class Net {\n  readAll() { return 1; }\n}\n".to_string(),
    );
    assert_eq!(with(&[one, silent], "source.readAll();"), [named]);
}

#[test]
fn a_type_with_members_of_its_own_is_like_an_interface() {
    let host = |text: &str, body: &str| {
        let types = ("src/host.ts", text);
        let user = format!(
            "import type {{ Host }} from './host';\nimport {{ Store }} from './store';\nexport class Disk implements Host {{\n  readHost() {{ return ''; }}\n}}\nexport function run(host: Host, rows: Host[]) {{ {body} }}\n"
        );
        let files = [STORE, CACHE, types, ("src/run.ts", user.as_str())];
        let of = |caller, kind| super::links(&files, caller, kind);
        (of("run.run", EdgeType::Calls), of("run.Disk", EdgeType::Implements))
    };
    let shape = "import { Store } from './store';\nexport type Host = {\n  readHost(): string;\n  store: Store;\n};\n";
    let is_one = vec!["static host.Host".to_string()];
    for (body, found) in [
        (
            "return host.readHost();",
            vec!["inferred Disk.readHost", "static Host.readHost"],
        ),
        ("host.store.loadAll();", vec!["static Store.loadAll"]),
        // All that it has is written there.
        ("host.rows();", vec![]),
    ] {
        let found: Vec<String> = found.into_iter().map(String::from).collect();
        assert_eq!(host(shape, body), (found, is_one.clone()), "{body}");
    }
    // It stands for more than what is written there, and what the rest is called is not known.
    let mapped = "export type Host = { [K in 'readHost' | 'keepOne']: () => string };\n";
    let guess = vec!["inferred Disk.readHost".to_string()];
    assert_eq!(host(mapped, "return host.readHost();"), (guess, is_one.clone()));
    // Another name of a type is that type.
    let alias = "import { Store } from './store';\nexport type Host = Store;\n";
    let found = vec!["static Store.loadAll".to_string()];
    assert_eq!(host(alias, "host.loadAll();"), (found, is_one));
}

#[test]
fn a_variable_can_hold_a_field_of_a_type_of_another_file() {
    let files = ["static Files.loadAll"];
    for body in [
        "const { files } = store; files.loadAll();",
        "const { files: rows } = store; rows.loadAll();",
        "const files = this.store.files; files.loadAll();",
        "any.map(({ files }: Store) => files.loadAll());",
    ] {
        assert_eq!(script(body), files, "{body}");
    }
    assert_eq!(
        script("const { nothing } = store; nothing.loadAll();"),
        ["unresolved unresolved:loadAll"]
    );
    // What a constructor keeps of it, and what a function gives of it.
    let kept = "import { Store } from './store';\nexport class Desk {\n  rows;\n  constructor(store: Store) { this.rows = store.files; }\n  run() { this.rows.loadAll(); }\n}\nfunction filesOf(store: Store) { return store.files; }\nexport function other(store: Store) { filesOf(store).loadAll(); }\n";
    let of = |caller| calls(&[STORE, CACHE, ("src/desk.ts", kept)], caller);
    assert_eq!(of("Desk.run"), files);
    assert_eq!(of("desk.other"), ["static Files.loadAll", "static desk.filesOf"]);
}

/// The compiler keeps `private` fields to a class, and the language those with a `#`.
#[test]
fn a_private_field_leads_to_its_class() {
    let source =
        "import { Breaker } from './breaker';\nimport type { Transport } from './breaker';\nexport class Runtime {\n  \
                  FIELDS\n  constructor(b: Breaker) { this.#two = b; }\n  run(other: Runtime) { BODY }\n}\n\
                  export class Lock { release() {} close() {} }\n";
    let run = |body: &str| {
        let fields =
            "#one = new Breaker(); #two; readonly #three: Breaker = make(); #four?: Transport; #five = make();";
        let runtime = source.replace("FIELDS", fields).replace("BODY", body);
        let breaker = "export class Breaker { release() {} }\nexport interface Transport { close(): void }\n";
        calls(
            &[("src/breaker.ts", breaker), ("src/runtime.ts", &runtime)],
            "Runtime.run",
        )
    };
    for body in [
        "this.#one.release();",
        "this.#two.release();",
        "this.#three.release();",
        "const one = this.#one; one.release();",
        "other.#one.release();",
        "const { release } = this.#one; release();",
    ] {
        assert_eq!(run(body), ["static Breaker.release"], "{body}");
    }
    assert_eq!(run("this.#four?.close();"), ["static Transport.close"]);
    // Nothing says what this one is.
    assert_eq!(run("this.#five.release();"), ["unresolved unresolved:release"]);
}

/// `on.size()` with `size: () => void` runs what is put there where the object is made.
#[test]
fn a_function_that_an_object_gets_for_a_field_is_a_guess() {
    let run = |types: &str, more: &str| {
        let bar = format!("{types}\nexport function draw(on: Handlers) {{ on.size(); }}\n");
        let page = format!(
            "import {{ draw, type Handlers }} from './bar';\nfunction toggle() {{}}\nexport function open() {{\n  \
             const handlers: Handlers = {{ size: () => toggle(), other: 1 }};\n  draw(handlers);\n}}\n{more}"
        );
        calls(&[("src/bar.ts", &bar), ("src/page.ts", &page)], "bar.draw")
    };
    let guess = ["inferred handlers.size"];
    for types in [
        "export type Handlers = { size: () => void; other: number };",
        "export interface Handlers { size?: () => void; other: number }",
    ] {
        assert_eq!(run(types, ""), guess, "{types}");
        // Nobody says which of two it is.
        let more = "export const small = { size() {} };\n";
        assert_eq!(run(types, more), ["unresolved unresolved:size"], "{types}");
    }
    // The type does not have it, or a class has a method that is only called so.
    let none = Vec::<String>::new();
    assert_eq!(run("export type Handlers = { other: number };", ""), none);
    // A number, a list or an object is no function, whatever else is called so.
    for data in [
        "number",
        "string | null",
        "Size[]",
        "readonly Size[]",
        "Record<string, Size>",
        "Size",
        "{ w: number }",
    ] {
        let types =
            format!("export interface Size {{ w: number }}\nexport type Handlers = {{ size: {data}; other: number }};");
        assert_eq!(run(&types, ""), none, "{data}");
    }
    for function in ["any", "Run", "Library.Run", "(() => void) | null"] {
        let types =
            format!("export type Run = () => void;\nexport type Handlers = {{ size: {function}; other: number }};");
        assert_eq!(run(&types, ""), guess, "{function}");
    }
    let types = "export type Handlers = { size: () => void };\nexport class Box { size() {} }";
    let bar = format!("{types}\nexport function draw(on: Handlers) {{ on.size(); }}\n");
    assert_eq!(calls(&[("src/bar.ts", &bar)], "bar.draw"), none);
}

#[test]
fn an_interface_can_extend_a_type() {
    let files = [
        ("src/base.ts", "export type Base = { id: string };\nexport type Row = Base & { at: string };\n"),
        (
            "src/card.ts",
            "import type { Base, Row } from './base';\nexport interface Card extends Base { title: string }\nexport interface Line extends Row {}\nexport interface Other extends Client {}\n",
        ),
    ];
    let bases = |of| super::links(&files, of, EdgeType::Inherits);
    assert_eq!(bases("card.Card"), ["static base.Base"]);
    assert_eq!(bases("card.Line"), ["static base.Row"]);
    assert_eq!(bases("card.Other"), [""; 0]);
}

#[test]
fn what_has_another_type_is_not_called() {
    assert_eq!(script("client.keepAll();"), [""; 0]);
    assert_eq!(script("client.rows();"), [""; 0]);
    assert_eq!(script("this.client.rows();"), [""; 0]);
    assert_eq!(script("new Client().rows();"), [""; 0]);
    // A shadowed name, and a variable that is set to two things.
    assert_eq!(script("any.map((store) => store.rows());"), ["inferred Store.rows"]);
    assert_eq!(
        script("any.map((store) => store.loadAll());"),
        ["unresolved unresolved:loadAll"]
    );
    assert_eq!(
        script("{ const store = client; store.rows(); }"),
        [""; 0],
        "the inner one is of a library"
    );
    assert_eq!(script("any.rows();"), ["inferred Store.rows"]);
}

#[test]
fn this_is_another_one_in_a_function_and_in_an_object() {
    for body in [
        "any.on(function () { this.store.loadAll(); });",
        "any.on({ go() { this.store.loadAll(); } });",
    ] {
        assert_eq!(script(body), ["unresolved unresolved:loadAll"], "{body}");
    }
    for body in [
        "any.on(function () { this.run(); });",
        "any.on({ go() { this.run(); } });",
    ] {
        assert_eq!(script(body), [""; 0], "{body}");
    }
    assert_eq!(script("any.on(() => { this.keepOne(); });"), [""; 0]);
}

#[test]
fn what_a_file_hands_on_as_a_whole_says_nothing_of_its_imports() {
    let app =
        "export * from \"./more\";\nimport { load } from \"./orders\";\n\nexport function run() {\n  load();\n}\n";
    let files = [
        ("src/more.ts", "export function load() {}\n"),
        ("src/orders.ts", "export function load() {}\n"),
        ("src/app.ts", app),
    ];
    assert_eq!(calls(&files, "app.run"), ["static orders.load"]);
}
