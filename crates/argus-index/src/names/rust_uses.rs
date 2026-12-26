//! What the `use` lines of Rust bring in, and which file a `mod` names itself.
//!
//! A `use` loads nothing. It gives a module a name for something, and `pub use` hands
//! that on to others. Following a name from module to module takes every file, so it is
//! left to the resolver, and here is only written down what one file says, as an
//! [`ImportSite`].

use super::children;
use super::rust::{is_of_library, is_type_name};
use argus_core::{stable_id, ImportSite};
use std::collections::HashSet;
use tree_sitter::Node;

/// The names that one `use` binds, `*` for everything of a module, each with the whole
/// path it stands for: `start` and `crate::store::open` of
/// `use crate::store::{open as start}`.
pub(super) fn names<'s>(argument: Node, src: &'s [u8]) -> Vec<(&'s str, String)> {
    let mut found = Vec::new();
    // What is not read yet, with the path in front of it and the last name of that.
    let mut stack = vec![(argument, String::new(), "")];
    while let Some((node, before, module)) = stack.pop() {
        let path = |node: Node| {
            let written: String = text(node, src).split_whitespace().collect();
            match (before.as_str(), written.as_str()) {
                ("", _) => written,
                (_, "self") => before.clone(),
                _ => format!("{before}::{written}"),
            }
        };
        let last_name = |node: Node| text(node.child_by_field_name("name").unwrap_or(node), src);
        match node.kind() {
            "use_list" => {
                let inner = children(node).into_iter().rev();
                stack.extend(inner.map(|n| (n, before.clone(), module)));
            }
            "scoped_use_list" => {
                if let (Some(of), Some(list)) = (node.child_by_field_name("path"), node.child_by_field_name("list")) {
                    stack.push((list, path(of), last_name(of)));
                }
            }
            "use_wildcard" => {
                let of = children(node).first().map(|n| path(*n));
                found.push(("*", of.unwrap_or(before)));
            }
            "use_as_clause" => {
                if let (Some(of), Some(alias)) = (node.child_by_field_name("path"), node.child_by_field_name("alias")) {
                    found.push((text(alias, src), path(of)));
                }
            }
            // `use shop::{self, Store}`
            "self" if !before.is_empty() => found.push((module, before)),
            "identifier" | "scoped_identifier" => found.push((last_name(node), path(node))),
            _ => {}
        }
    }
    found
}

fn text<'s>(node: Node, src: &'s [u8]) -> &'s str {
    std::str::from_utf8(&src[node.byte_range()]).unwrap_or("")
}

/// The import sites of a file: a name of a `use` that stands in the file or in a module
/// with braces, not in a function. Left out is what nobody asks for: a type that no other
/// module can see, since types are written down with the path they are imported from, and
/// a type of a library. Of which type an `impl` beside the `use` is, is asked for, and so
/// is whether a method can be the one of a trait of a library: `use anyhow::Context;` in
/// a file with `.context("open")`.
pub(crate) fn sites(path: &str, root: Node, src: &[u8]) -> Vec<ImportSite> {
    let site = |module: &str, name: &str, alias: String| ImportSite {
        id: stable_id(&["import", path, module, name, &alias]),
        file_path: path.to_string(),
        module: module.to_string(),
        name: name.to_string(),
        alias,
    };
    let methods = std::cell::OnceCell::new();
    let is_called = |of: &str| {
        let (front, name) = of.rsplit_once("::").unwrap_or(("", of));
        let is_here = matches!(front.split("::").next(), Some("" | "crate" | "self" | "super"));
        !is_here
            && is_type_name(name)
            && methods
                .get_or_init(|| called_methods(src))
                .contains(method_of(name).as_str())
    };
    let mut found = Vec::new();
    // The modules that are not read yet, and the path to each from the file: `tests::`.
    let mut modules = vec![(root, String::new())];
    while let Some((list, place)) = modules.pop() {
        let all = children(list);
        let is_seen = all.iter().any(|n| n.kind() == "mod_item");
        let names_of = |of: fn(Node) -> Option<Node>| -> Vec<&str> {
            let named = all.iter().filter_map(|n| of(*n));
            named.map(|n| text(n, src)).collect()
        };
        let (has_block, defined) = (names_of(of_block), names_of(of_type));
        // What stands in front of the next item.
        let mut attributes: Vec<&str> = Vec::new();
        for n in all.iter().copied() {
            match n.kind() {
                "line_comment" | "block_comment" => continue,
                "attribute_item" => {
                    attributes.push(text(n, src));
                    continue;
                }
                "mod_item" => {
                    let name = n.child_by_field_name("name").map_or("", |name| text(name, src));
                    for file in attributes.iter().filter_map(|a| file_in(a)) {
                        found.push(site(file, "", format!("{place}{name}")));
                    }
                    if let Some(body) = n.child_by_field_name("body") {
                        modules.push((body, format!("{place}{name}::")));
                    }
                }
                "use_declaration" => {
                    let is_chosen = attributes.iter().any(|a| a.starts_with("#[cfg("));
                    let for_whom = children(n).into_iter().find(|n| n.kind() == "visibility_modifier");
                    let for_whom: String = for_whom.map_or("", |n| text(n, src)).split_whitespace().collect();
                    let argument = n.child_by_field_name("argument");
                    for (alias, of) in argument.map(|argument| names(argument, src)).unwrap_or_default() {
                        let is_left_out = match (defined.contains(&alias), has_block.contains(&alias)) {
                            _ if alias == "_" => !is_called(&of),
                            _ if !is_type_name(alias) => false,
                            // `use thiserror::Error;` beside `enum Error` is its macro.
                            (true, _) => !is_chosen,
                            (_, true) => false,
                            _ => ((for_whom.is_empty() && !is_seen) || is_of_library(&of)) && !is_called(&of),
                        };
                        if of == alias || is_left_out {
                            continue;
                        }
                        let (module, name) = match alias {
                            "*" => (of.as_str(), "*"),
                            _ => of.rsplit_once("::").unwrap_or(("", &of)),
                        };
                        let front = if for_whom.is_empty() { "" } else { " " };
                        found.push(site(module, name, format!("{for_whom}{front}{place}{alias}")));
                    }
                }
                _ => {}
            }
            attributes.clear();
        }
    }
    found
}

/// The names with a dot before them and a bracket behind them: `context` of
/// `.context("open")`.
fn called_methods(src: &[u8]) -> HashSet<&str> {
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let behind_dots = src.split(|b| *b == b'.').skip(1);
    let called = behind_dots.filter_map(|text| {
        let (name, behind) = text.split_at(text.iter().take_while(|b| is_name(b)).count());
        behind.starts_with(b"(").then_some(name)
    });
    called.filter_map(|name| std::str::from_utf8(name).ok()).collect()
}

/// The method that is called like a trait: `read_exact` for `ReadExact`.
fn method_of(name: &str) -> String {
    let mut method = String::with_capacity(name.len() + 2);
    for c in name.chars() {
        if c.is_uppercase() && !method.is_empty() {
            method.push('_');
        }
        method.extend(c.to_lowercase());
    }
    method
}

/// The name of the type that an item defines.
fn of_type(node: Node) -> Option<Node> {
    let is_type = matches!(
        node.kind(),
        "enum_item" | "struct_item" | "trait_item" | "type_item" | "union_item"
    );
    node.child_by_field_name("name").filter(|_| is_type)
}

/// The name of the type that an `impl` block is for: `Order` of `impl Shows for Order<'_>`.
fn of_block(node: Node) -> Option<Node> {
    let mut of = node
        .child_by_field_name("type")
        .filter(|_| node.kind() == "impl_item")?;
    while let Some(inner) = of.child_by_field_name("type").filter(|_| of.kind() != "array_type") {
        of = inner;
    }
    (of.kind() == "type_identifier").then_some(of)
}

/// The file that an attribute gives a module: `store_tests.rs` of
/// `#[path = "store_tests.rs"]`, also where it holds for one system only
/// (`#[cfg_attr(windows, path = "windows.rs")]`).
fn file_in(attribute: &str) -> Option<&str> {
    let inner = attribute.trim_start_matches(['#', '[']).trim_start();
    let given = match inner.strip_prefix("cfg_attr") {
        Some(rest) => rest.rsplit(',').find_map(|part| part.trim_start().strip_prefix("path")),
        None => inner.strip_prefix("path"),
    };
    let value = given?.trim_start().strip_prefix('=')?;
    value.split('"').nth(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sites of a file as `module | name | alias`.
    fn read(src: &str) -> Vec<String> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_rust::LANGUAGE.into()).unwrap();
        let tree = parser.parse(src, None).unwrap();
        let found = sites("shop/src/api.rs", tree.root_node(), src.as_bytes());
        found
            .iter()
            .map(|s| format!("{} | {} | {}", s.module, s.name, s.alias))
            .collect()
    }

    #[test]
    fn each_name_of_a_use_is_written_down_with_the_path_in_front_of_it() {
        let src = "use crate::store::{self, open as start, files::{load, save}};\nuse super::*;\nuse shop_core as core;\nuse ::shop_core::total;\n";
        assert_eq!(
            read(src),
            [
                "crate | store | store",
                "crate::store | open | start",
                "crate::store::files | load | load",
                "crate::store::files | save | save",
                "super | * | *",
                " | shop_core | core",
                "::shop_core | total | total",
            ]
        );
    }

    #[test]
    fn a_use_says_who_can_take_the_name_from_there_and_in_which_module_it_stands() {
        let src = "pub use store::open;\npub(crate) use files::*;\nmod tests {\n    use super::{load, Store};\n    mod inner {\n        pub(in crate::api) use super::load;\n    }\n}\n";
        assert_eq!(
            read(src),
            [
                "store | open | pub open",
                "files | * | pub(crate) *",
                "super | load | tests::load",
                "super | Store | tests::Store",
                "super | load | pub(incrate::api) tests::inner::load",
            ]
        );
    }

    #[test]
    fn a_name_that_nobody_asks_for_is_left_out() {
        // A type of a library, a trait without a name, a crate under its own name, and a
        // type in a file without modules, which writes the path itself where it names it.
        let src = "use std::path::PathBuf;\nuse crate::store::Load as _;\nuse serde_json;\nuse crate::store::Store;\nuse std::mem::swap;\n";
        assert_eq!(read(src), ["std::mem | swap | swap"]);
        // A trait of a library with a method of its name, which the file calls.
        let called = "use anyhow::{Context, Result as Done};\nuse sha::ReadExact as _;\nuse crate::store::Load;\n\
                      fn run() { open().context(\"open\").read_exact().load(); }\n";
        assert_eq!(read(called), ["anyhow | Context | Context", "sha | ReadExact | _"]);
        // The tests of the file can name all of it, and others what is handed on.
        let seen = format!("{src}mod tests;\n");
        assert_eq!(read(&seen), ["crate::store | Store | Store", "std::mem | swap | swap"]);
        assert_eq!(
            read("pub use crate::store::Store;\n"),
            ["crate::store | Store | pub Store"]
        );
        // Which type a block is of is for the resolver to find out.
        let blocks = "impl<'a> Store<'a> {}\nimpl From<Order> for &PathBuf {}\nimpl Shows for Vec<Order> {}\n";
        assert_eq!(
            read(&format!("{src}use crate::order::Order;\n{blocks}")),
            [
                "std::path | PathBuf | PathBuf",
                "crate::store | Store | Store",
                "std::mem | swap | swap"
            ]
        );
        // What a function brings in is its own.
        assert_eq!(
            read("fn run() {\n    use crate::store::open;\n    open();\n}\n"),
            [""; 0]
        );
    }

    #[test]
    fn beside_a_type_of_that_name_a_use_brings_in_a_type_only_where_one_is_chosen() {
        let block = "impl Error {}\nmod tests;\n";
        let src = format!("pub use thiserror::Error;\npub enum Error {{}}\n{block}");
        assert_eq!(read(&src), [""; 0]);
        let src = format!("#[cfg(unix)]\nuse crate::unix::Error;\n#[cfg(windows)]\npub enum Error {{}}\n{block}");
        assert_eq!(read(&src), ["crate::unix | Error | Error"]);
    }

    #[test]
    fn a_module_can_name_its_file() {
        let src = "#[cfg(test)]\n#[path = \"api_tests.rs\"]\nmod tests;\n#[cfg_attr(unix, path = \"unix.rs\")]\n// The other one.\n#[cfg_attr(target_os = \"windows\", path = \"windows.rs\")]\nmod system;\n#[serde(path = \"x\")]\nstruct Order;\nmod plain;\n";
        assert_eq!(
            read(src),
            [
                "api_tests.rs |  | tests",
                "unix.rs |  | system",
                "windows.rs |  | system"
            ]
        );
    }
}
