//! TypeScript: parameters, fields, results, interfaces and the imports of a file.

use super::calls;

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
