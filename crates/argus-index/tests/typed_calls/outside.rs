//! Names that mean nothing of the repository, though something in it is called the same:
//! what a package of the project has, a global, and what a class has from a library.

use super::{calls, links};
use argus_core::{bound, EdgeType};

const NONE: [&str; 0] = [];

/// Two components, two functions and a class that packages and browsers have too.
const OWN: (&str, &str) = (
    "src/own.tsx",
    r#"import { useState } from "react";
export function DataView() { return <div />; }
export function Label() { return <div />; }
export function format(): string { return ""; }
export function showAll(): void {}
export class Order { ship(): void {} }
"#,
);

/// What the function `run` calls that stands in `src/page.tsx` behind these imports.
fn called(more: &[(&str, &str)], imports: &str, body: &str) -> Vec<String> {
    let page = format!("{imports}\nexport function run(bytes: ArrayBuffer) {{ {body} }}\n");
    let mut files = vec![OWN, ("src/page.tsx", page.as_str())];
    files.extend(more);
    calls(&files, "page.run")
}

/// The components that it shows.
fn shown(more: &[(&str, &str)], imports: &str, body: &str) -> Vec<String> {
    let page = format!("{imports}\nexport function run() {{ return {body}; }}\n");
    let mut files = vec![OWN, ("src/page.tsx", page.as_str())];
    files.extend(more);
    links(&files, "page.run", EdgeType::References)
}

/// The globals that a file says it uses. `None` when it does not say that it is a module.
fn globals(path: &str, text: &str) -> Option<String> {
    let parsed = argus_index::parse_file(path, "shop", text.as_bytes(), "h").unwrap();
    let mut facts = parsed.unwrap().facts;
    facts.retain(|f| f.key == bound::GLOBALS);
    assert!(facts.len() < 2, "{path}");
    facts.pop().map(|f| f.target.replace('\n', " "))
}

#[test]
fn a_module_lists_the_names_that_nothing_in_it_binds() {
    let text = r#"
import { load } from "./load";
import Card = Shapes.Card;
namespace Shapes { export function area() {} }
export namespace Money { export function add() {} }
declare const given: string;
enum Color { Red }
class Own {}
export function run(bytes: ArrayBuffer, { cb }: Props, ...rest: unknown[]) {
  load(); Card.open(); Shapes.area(); Money.add(); given.trim(); Color.parse(); new Own();
  cb(); rest.map((each) => each()); run(bytes);
  try { new DataView(bytes); } catch (error) { error.show(); }
  for (const one of rest) one.go();
  document.title.trim();
  setTimeout(cb, 1);
  if (cb) { const done = cb(); done(); }
  done();
}
"#;
    // `done` is a variable in one place.
    assert_eq!(globals("src/a.ts", text).unwrap(), "DataView document setTimeout");
    let run = "function run() { load(); }";
    for module in [
        "import './setup';",
        "export {};",
        "export * from './more';",
        "module.exports = { run };",
        "exports.run = run;",
        "const fs = require('fs');",
    ] {
        assert_eq!(
            globals("src/a.js", &format!("{module}\n{run}")).unwrap(),
            "load",
            "{module}"
        );
    }
    // One that uses no global says still that it is a module, unless there is nothing in it.
    assert_eq!(globals("src/a.ts", "export class Own {}").unwrap(), "");
    assert_eq!(globals("src/a.ts", "export * from './own';"), None);
    // A page can load these beside others, and here the globals are declared.
    for script in [
        "",
        "if (typeof module !== 'undefined') { module.exports = { run }; }",
        "window.run = run;",
        "export {};\ndeclare global { function load(): void }",
    ] {
        assert_eq!(globals("src/a.ts", &format!("{script}\n{run}")), None, "{script}");
    }
}

#[test]
fn a_global_is_not_what_another_module_has_under_its_name() {
    let body = "new DataView(bytes); format();";
    assert_eq!(called(&[], "", body), NONE);
    assert_eq!(called(&[], "import './setup';", body), NONE);
    assert_eq!(called(&[], "const fs = require('fs');", body), NONE);
    assert_eq!(shown(&[], "", "<DataView />"), NONE);
    let imports = "import { DataView, format } from './own';";
    assert_eq!(called(&[], imports, body), ["static own.DataView", "static own.format"]);
    assert_eq!(shown(&[], imports, "<DataView />"), ["static own.DataView"]);
}

#[test]
fn a_type_that_is_not_imported_is_not_the_one_of_another_module() {
    let tree = "export class Node { remove(): void {} }\nexport class Tree { grow(): void {} }";
    let run = |imports: &str, of: &str| {
        let page = format!("{imports}\nexport function run(node: {of}) {{ node.remove(); }}");
        calls(&[("src/tree.ts", tree), ("src/page.ts", page.as_str())], "page.run")
    };
    assert_eq!(run("import { Tree } from './tree';", "Node"), NONE);
    assert_eq!(run("import { Node } from './tree';", "Node"), ["static Node.remove"]);
    // What a plain script declares needs no import.
    let script = ("src/old.js", "class Node { remove() {} }");
    let page = "import './setup';\nexport function run() { new Node().remove(); }";
    let found = calls(&[script, ("src/page.ts", page)], "page.run");
    assert_eq!(found, ["inferred Node.remove", "inferred old.Node"]);
}

#[test]
fn a_variable_can_hold_what_another_module_has_under_its_name() {
    // What it holds is not written, or not followed.
    let guess = ["inferred own.format"];
    for body in [
        "const { format } = all(); format();",
        "const format = tools.format; format();",
        "let format; format = all().format; format();",
    ] {
        assert_eq!(called(&[], "", body), guess, "{body}");
    }
    let page = "import './setup';\nexport function run(format: () => void) { format(); }";
    assert_eq!(calls(&[OWN, ("src/page.ts", page)], "page.run"), guess);
}

#[test]
fn a_plain_script_can_use_what_another_one_declares() {
    let run = |own: &str, page: &str| calls(&[("web/own.js", own), ("web/page.js", page)], "page.run");
    let (own, page) = ("function format() {}", "function run() { format(); }");
    assert_eq!(run(own, page), ["inferred own.format"]);
    // A module can use it too.
    let module = "import './setup.js';\nexport function run() { format(); }";
    assert_eq!(run(own, module), ["inferred own.format"]);
    // Nobody can use what stands in another function, and nobody what a module does not
    // hand out.
    let nested = "function open() { function format() {} }";
    assert_eq!(run(nested, module), NONE);
    assert_eq!(run("export function format() {}", module), NONE);
    assert_eq!(run("function format() {}\nmodule.exports = { format };", module), NONE);
    // This one does not say that it is a module, and is not read as one.
    assert_eq!(run("export function format() {}", page), ["inferred own.format"]);
}

#[test]
fn a_global_that_the_repository_declares_can_be_its_own() {
    let types = (
        "src/types.ts",
        "export {};\ndeclare global { function format(): string }\n",
    );
    let page = "import './types';\ndeclare global { var format: () => string }\nexport function run() { format(); }";
    let found = calls(&[OWN, types, ("src/page.ts", page)], "page.run");
    assert_eq!(found, ["inferred own.format"]);
}

#[test]
fn a_tool_can_put_names_into_a_module() {
    for tool in ["nuxt", "unplugin-auto-import", "@acme/vite-plugin-auto-import"] {
        let settings = format!("{{ \"devDependencies\": {{ \"{tool}\": \"^3.0.0\" }} }}");
        let settings = [("package.json", settings.as_str())];
        assert_eq!(called(&settings, "", "format();"), ["inferred own.format"], "{tool}");
    }
    let settings = [("package.json", "{ \"devDependencies\": { \"vite\": \"^5.0.0\" } }")];
    assert_eq!(called(&settings, "", "format();"), NONE);
}

#[test]
fn a_package_that_the_project_declares_is_not_of_the_repository() {
    let settings = r#"{ "dependencies": { "date-fns": "^3", "@acme/sdk": "1", "@acme/ui": "1" } }"#;
    let settings = [("package.json", settings)];
    for (imports, body) in [
        ("import { format } from 'date-fns';", "format();"),
        ("import { format } from 'date-fns/fp';", "format();"),
        ("import dates from 'date-fns';", "dates.format();"),
        ("import * as dates from 'date-fns';", "dates.format();"),
        ("import { Order } from '@acme/sdk';", "new Order();"),
        ("import { Order } from '@acme/sdk';", "new Order().ship();"),
        (
            "import type { Order } from '@acme/sdk';",
            "const o: Order = all; o.ship();",
        ),
        ("import { join as format } from 'node:path';", "format();"),
    ] {
        assert_eq!(called(&settings, imports, body), NONE, "{imports} {body}");
    }
    for (imports, body) in [
        ("import { Label } from '@acme/ui';", "<Label />"),
        ("import * as Form from '@acme/ui';", "<Form.Label />"),
        ("import { Form } from '@acme/ui';", "<Form.Label />"),
    ] {
        assert_eq!(shown(&settings, imports, body), NONE, "{imports} {body}");
    }
}

#[test]
fn settings_can_give_the_name_of_a_package_to_the_repository() {
    let uses = ("package.json", r#"{ "dependencies": { "date-fns": "^3" } }"#);
    let paths = r#"{ "compilerOptions": { "paths": { "date-fns": ["./src/own"] } } }"#;
    let imports = "import { format } from 'date-fns';";
    let found = called(&[uses, ("tsconfig.json", paths)], imports, "format();");
    assert_eq!(found, ["static own.format"]);
    // A package of the workspace that is not found, and one that nothing declares.
    let kit = ("kit/package.json", r#"{ "name": "date-fns" }"#);
    assert_eq!(called(&[uses, kit], imports, "format();"), ["inferred own.format"]);
    assert_eq!(called(&[], imports, "format();"), ["inferred own.format"]);
}

/// What `body` calls in a function of Python that knows the classes `Order` and `Cart`.
fn python(body: &str) -> Vec<String> {
    let models = r#"
from django.db import models

class Order(models.Model):
    pass

class CartManager(models.Manager):
    def create(self): ...

class Cart(models.Model):
    objects = CartManager()

class PaidOrders(models.QuerySet):
    def paid(self): ...
    def settle(self): ...
"#;
    let routes = "def create_all(): ...\n\ndef settle(): ...\n\ndef show(): ...\n";
    let more = "def show(): ...\n";
    let page =
        format!("from shop.models import Cart, Order\nfrom shop.missing import *\n\ndef run(any):\n    {body}\n");
    let files = [
        ("shop/models.py", models),
        ("shop/routes.py", routes),
        ("shop/more.py", more),
        ("shop/page.py", page.as_str()),
    ];
    calls(&files, "page.run")
}

#[test]
fn what_a_class_holds_has_no_function_that_stands_alone() {
    assert_eq!(python("Order.objects.create_all()"), NONE);
    assert_eq!(python("Order.objects.using('old').create_all()"), NONE);
    // Two functions are called so, and it is neither.
    assert_eq!(python("Order.objects.show()"), NONE);
    assert_eq!(python("Cart.objects.create()"), ["static CartManager.create"]);
    // The manager can be made from this class.
    assert_eq!(python("Order.objects.paid()"), ["inferred PaidOrders.paid"]);
    assert_eq!(python("Order.objects.settle()"), ["unresolved unresolved:settle"]);
    // It is not known what these are.
    for body in [
        "Other.objects.create_all()",
        "any.objects.create_all()",
        "Order = any; Order.objects.create_all()",
    ] {
        assert_eq!(python(body), ["inferred routes.create_all"], "{body}");
    }
}

#[test]
fn what_a_class_of_typescript_holds_has_no_function_that_stands_alone() {
    let run = |from: &str, body: &str| called(&[], &format!("import {{ Order }} from '{from}';"), body);
    for body in ["Order.dates.showAll();", "Order.dates().showAll();"] {
        assert_eq!(run("./own", body), NONE, "{body}");
        assert_eq!(run("./missing", body), ["inferred own.showAll"], "{body}");
    }
}

#[test]
fn the_functions_that_a_promise_hands_over_are_none_of_the_project() {
    let orders = "export function resolve(id: string) {}\nexport function reject(id: string) {}\n";
    let wait = "export function wait(run: any, resolve: any) {
  return new Promise<void>((resolve, reject) => {
    run(() => resolve());
    if (!run) reject(new Error('no'));
  });
}
export function short(run: any) {
  return new Promise(resolve => resolve(run));
}
export function other(resolve: any) {
  resolve();
  return new Promise((done) => { resolve(); done(); });
}
";
    let files = [("src/orders.ts", orders), ("src/wait.ts", wait)];
    assert_eq!(calls(&files, "wait.wait"), NONE);
    assert_eq!(calls(&files, "wait.short"), NONE);
    // What a function is given can be the one of the project.
    assert_eq!(calls(&files, "wait.other"), ["inferred orders.resolve"]);
}
