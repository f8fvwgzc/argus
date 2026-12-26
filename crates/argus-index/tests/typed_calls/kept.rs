//! Functions that the code of another file cannot call by their names, though nothing else
//! in the repository is called so.

use super::calls;

const NONE: [&str; 0] = [];

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

/// What `run` of another file calls, when `serve` has the function `on_save` in it and does
/// this with it.
fn python(with_it: &str, call: &str) -> Vec<String> {
    let serve =
        format!("def serve(hooks):\n    def on_save(cart):\n        return cart\n\n    {with_it}\n    return hooks\n");
    let run = format!("def run(hooks, on_save):\n    {call}\n");
    calls(&[("shop/serve.py", &serve), ("shop/run.py", &run)], "run.run")
}

#[test]
fn python_a_function_in_a_function_is_only_known_there() {
    assert_eq!(python("run(on_save)", "hooks.on_save(1)"), NONE);
    assert_eq!(python("run(on_save)", "on_save(1)"), NONE);
    // Somebody else gets it under its name.
    for with_it in [
        "Hooks(on_save=on_save)",
        "hooks.on_save = on_save",
        "register({\"on_save\": on_save})",
    ] {
        assert_eq!(
            python(with_it, "hooks.on_save(1)"),
            ["inferred serve.on_save"],
            "{with_it}"
        );
        assert_eq!(python(with_it, "on_save(1)"), ["inferred serve.on_save"], "{with_it}");
    }
}

#[test]
fn python_what_a_function_returns_is_called_by_its_name_alone() {
    let make = (
        "shop/make.py",
        "def make():\n    def load(id):\n        return id\n\n    return load\n",
    );
    let run = |call: &str| {
        let text = format!("from shop.all import *\n\n\ndef run(cart):\n    load = cart.maker()\n    {call}\n");
        calls(&[make, ("shop/run.py", &text)], "run.run")
    };
    assert_eq!(run("load(1)"), ["inferred make.load"]);
    assert_eq!(run("cart.load(1)"), NONE);
}

#[test]
fn a_name_that_one_file_keeps_and_another_has_too_is_not_decided() {
    let serve = "def serve():\n    def on_save(cart):\n        return cart\n\n    run(on_save)\n";
    let hooks = "class Hooks:\n    def on_save(self, cart):\n        return cart\n";
    let run = "def run(hooks):\n    hooks.on_save(1)\n";
    let files = [("shop/serve.py", serve), ("shop/hooks.py", hooks), ("shop/run.py", run)];
    assert_eq!(calls(&files, "run.run"), ["unresolved unresolved:on_save"]);
    // Two that are both kept are none.
    let files = [("shop/serve.py", serve), ("shop/other.py", serve), ("shop/run.py", run)];
    assert_eq!(calls(&files, "run.run"), NONE);
}

// ---------------------------------------------------------------------------
// TypeScript
// ---------------------------------------------------------------------------

#[test]
fn script_a_function_that_a_module_does_not_export_is_not_called_from_elsewhere() {
    let clock = |export: &str| {
        format!(
            "import {{ now }} from './now';\n\n{export}function settle(ms: number) {{ return now() + ms; }}\n\
             export function start() {{ settle(1); }}\n"
        )
    };
    let run = "import { page } from './page';\n\nexport function run() { page.clock.settle(1); }\n";
    let called = |export: &str| calls(&[("src/clock.ts", &clock(export)), ("src/run.ts", run)], "run.run");
    assert_eq!(called(""), NONE);
    assert_eq!(called("export "), ["inferred clock.settle"]);
    // A member of an object is another thing than a function of the module.
    let api =
        "import { now } from './now';\n\nexport const api = {\n  settle(ms: number) { return now() + ms; },\n};\n";
    assert_eq!(
        calls(&[("src/api.ts", api), ("src/run.ts", run)], "run.run"),
        ["inferred api.settle"]
    );
}

// ---------------------------------------------------------------------------
// Other languages
// ---------------------------------------------------------------------------

#[test]
fn a_private_member_is_not_called_from_another_file() {
    let money = |word: &str| {
        format!("package shop;\npublic class Money {{\n  {word} long rounded(long cents) {{ return cents; }}\n}}\n")
    };
    let page = "package shop;\npublic class Page {\n  void run() { load().rounded(1); }\n}\n";
    let called = |word: &str| calls(&[("Money.java", &money(word)), ("Page.java", page)], "Page.run");
    assert_eq!(called("private static"), NONE);
    assert_eq!(called("public"), ["inferred Money.rounded"]);
}

#[test]
fn go_a_small_letter_is_for_the_own_package() {
    let cart =
        "package cart\n\ntype Cart struct{}\n\nfunc (c *Cart) total() int { return 1 }\n\nfunc (c *Cart) Clear() {}\n";
    let page = "package page\n\nfunc Run(all map[string]any) {\n\tload(all).total()\n\tload(all).Clear()\n}\n";
    let files = [("cart/cart.go", cart), ("page/page.go", page)];
    assert_eq!(calls(&files, "page.Run"), ["inferred Cart.Clear"]);
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

const TREE: &str = r#"
pub struct Tree;

impl Tree {
    pub fn of(text: &str) -> Tree { Tree }
    pub fn topmost(&self) -> u8 { self.counted() }
    fn counted(&self) -> u8 { 1 }
    pub(super) fn near(&self) -> u8 { 1 }
    pub(crate) fn inside(&self) -> u8 { 1 }
}

pub(crate) struct Leaf;

impl Leaf {
    pub fn folded(&self) -> u8 { 1 }
}

pub trait Grows {
    fn grown(&self) -> u8;
}

impl Grows for Leaf {
    fn grown(&self) -> u8 { 1 }
}

fn helped() -> u8 { 1 }

pub fn outer() {
    fn within() {}
    within();
}

#[cfg(test)]
mod tests {
    pub fn checked(tree: Vec<super::Tree>) { tree.last().unwrap().counted(); }
}
"#;

/// What the function `run` calls, which stands in the file `at`.
fn rust(at: &str, head: &str, body: &str) -> Vec<String> {
    let run = format!("{head}\npub fn run(all: &[u8]) {{ {body} }}\n");
    let files = [
        ("wood/Cargo.toml", "[package]\nname = \"wood\"\n"),
        ("wood/src/lib.rs", "pub mod forest;\n"),
        ("wood/src/forest/mod.rs", "pub mod tree;\npub mod path;\n"),
        ("wood/src/forest/tree.rs", TREE),
        (
            "wood/src/forest/path.rs",
            if at.ends_with("path.rs") { run.as_str() } else { "" },
        ),
        (
            "shop/Cargo.toml",
            "[package]\nname = \"shop\"\n\n[dependencies]\nwood = { path = \"../wood\" }\n",
        ),
        (
            "shop/src/lib.rs",
            if at.starts_with("shop") { run.as_str() } else { "" },
        ),
        (
            "tool/Cargo.toml",
            "[package]\nname = \"tool\"\n\n[dependencies]\nserde = \"1\"\n",
        ),
        (
            "tool/src/lib.rs",
            if at.starts_with("tool") { run.as_str() } else { "" },
        ),
        (
            "site/Cargo.toml",
            "[package]\nname = \"site\"\n\n[dev-dependencies]\nshop.workspace = true\n",
        ),
        (
            "site/src/lib.rs",
            if at.starts_with("site") { run.as_str() } else { "" },
        ),
    ];
    let caller = if at.ends_with("path.rs") { "path.run" } else { "lib.run" };
    calls(&files, caller)
}

#[test]
fn rust_a_method_is_called_where_its_pub_lets_it_through() {
    let (near, shop) = ("wood/src/forest/path.rs", "shop/src/lib.rs");
    for (method, there, elsewhere) in [
        ("topmost", true, true),
        ("counted", false, false),
        ("near", true, false),
        ("inside", true, false),
        // The type is only for its own crate, and what a trait gives it is for all.
        ("folded", true, false),
        ("grown", true, true),
    ] {
        let body = format!("all.pick().{method}();");
        assert_eq!(!rust(near, "", &body).is_empty(), there, "{method}");
        assert_eq!(!rust(shop, "", &body).is_empty(), elsewhere, "{method}");
    }
    assert_eq!(rust(near, "", "all.pick().near();"), ["inferred Tree.near"]);
}

#[test]
fn rust_a_function_without_pub_or_in_another_one_is_not_called_from_elsewhere() {
    let near = "wood/src/forest/path.rs";
    assert_eq!(rust(near, "", "helped();"), NONE);
    assert_eq!(rust(near, "", "within();"), NONE);
    // The module inside sees what is around it.
    assert_eq!(
        calls(&[("src/tree.rs", TREE)], "tests.checked"),
        ["inferred Tree.counted"]
    );
}

#[test]
fn rust_a_method_is_called_by_the_crates_that_need_its_own() {
    let body = "all.pick().topmost();";
    assert_eq!(rust("shop/src/lib.rs", "", body), ["inferred Tree.topmost"]);
    // Through another crate, and only in its tests.
    assert_eq!(rust("site/src/lib.rs", "", body), ["inferred Tree.topmost"]);
    assert_eq!(rust("tool/src/lib.rs", "", body), NONE);
    // An object of the trait can come from anywhere.
    assert_eq!(
        rust("tool/src/lib.rs", "", "all.pick().grown();"),
        ["inferred Leaf.grown"]
    );
}

#[test]
fn rust_a_file_that_no_mod_names_can_be_anywhere() {
    let lost = "pub fn run(all: &[u8]) { all.pick().counted(); }";
    let files = [
        ("wood/Cargo.toml", "[package]\nname = \"wood\"\n"),
        ("wood/src/lib.rs", "pub mod tree;\nsystem! { mod lost; }\n"),
        ("wood/src/tree.rs", TREE),
        ("wood/src/lost.rs", lost),
    ];
    assert_eq!(calls(&files, "lost.run"), ["inferred Tree.counted"]);
}

#[test]
fn rust_a_trait_of_a_library_that_is_brought_in_has_the_method_of_its_name() {
    let report = "pub struct Report;\nimpl Report {\n    pub fn context(&self, text: &str) {}\n}\n";
    let run = |head: &str, body: &str| {
        let run = format!("{head}\npub fn run() {{ {body} }}\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"shop\"\n"),
            ("src/lib.rs", "mod report;\nmod open;\n"),
            ("src/report.rs", report),
            ("src/open.rs", &run),
        ];
        calls(&files, "open.run")
    };
    let body = "load().context(\"open\");";
    assert_eq!(run("", body), ["inferred Report.context"]);
    assert_eq!(run("use anyhow::Context;", body), NONE);
    assert_eq!(run("use anyhow::{Context as _, Result};", body), NONE);
    assert_eq!(run("use anyhow::Context as Other;", body), ["inferred Report.context"]);
    assert_eq!(run("use anyhow::Result;", body), ["inferred Report.context"]);
}

#[test]
fn rust_a_type_of_a_library_is_not_the_one_that_is_called_like_it() {
    let path = "pub struct Path;\nimpl Path {\n    pub fn new(text: &str) -> Path { Path }\n    \
                pub fn joined(&self) {}\n}\npub fn drop(all: Path) {}\n";
    let run = |head: &str, body: &str| {
        let run = format!("{head}\npub fn run<T: Default>(text: &str) {{ {body} }}\n");
        let files = [
            ("Cargo.toml", "[package]\nname = \"shop\"\n"),
            ("src/lib.rs", "pub mod path;\nmod open;\n"),
            ("src/path.rs", path),
            ("src/open.rs", &run),
        ];
        calls(&files, "open.run")
    };
    assert_eq!(run("use std::path::Path;", "Path::new(text);"), NONE);
    assert_eq!(
        run("use std::path::{Path, PathBuf};", "PathBuf::new(); Path::new(text);"),
        NONE
    );
    assert_eq!(run("use crate::path::Path;", "Path::new(text);"), ["static Path.new"]);
    // Every module knows `drop`.
    assert_eq!(run("", "drop(text);"), NONE);
    assert_eq!(run("use crate::path::drop;", "drop(text);"), ["static path.drop"]);
}
