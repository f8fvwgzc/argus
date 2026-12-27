//! The globals that a module of TypeScript or JavaScript uses, like `DataView` in
//! `new DataView(bytes)`.
//!
//! What stands in a module is known to other files only through an import. So a name that
//! the module neither declares nor imports is a global, and no function of the repository
//! that is called the same. In a plain script it can be one that another script declares.

use super::super::{has_token, Ask, Meaning, Meanings};
use super::{children, File};
use crate::typescript::exports_target;
use std::collections::{BTreeMap, HashSet};
use tree_sitter::Node;

/// The names that a module uses and that nothing in it binds. `None` for a plain script,
/// and for a file that declares globals itself (`declare global { ... }`).
pub(crate) fn globals<'a>(file: &File, src: &[u8], asks: &'a [Ask], meanings: &Meanings) -> Option<Vec<&'a str>> {
    let statements = children(file.root);
    let declares_some = |n: &Node| n.kind() == "ambient_declaration" && has_token(*n, "global");
    // What makes a component of a file makes a module of it too.
    let is_module = file.component.is_some() || statements.iter().any(|n| makes_a_module(*n, src));
    if !is_module || statements.iter().any(declares_some) {
        return None;
    }
    // A name is a global when it is one wherever the file uses it.
    let mut used: BTreeMap<&str, bool> = BTreeMap::new();
    for ask in asks {
        *used.entry(ask.name.as_str()).or_insert(true) &= meanings.found.get(&ask.at) == Some(&Meaning::Unbound);
    }
    let declared: HashSet<&str> = statements.iter().filter_map(|n| other_name(*n, src)).collect();
    let is_global = |(name, is_unbound): (&'a str, bool)| (is_unbound && !declared.contains(name)).then_some(name);
    Some(used.into_iter().filter_map(is_global).collect())
}

/// Whether only a module can have a statement at its top.
fn makes_a_module(statement: Node, src: &[u8]) -> bool {
    match statement.kind() {
        "import_statement" | "export_statement" => true,
        // `module.exports = load`, `exports.load = load`
        "expression_statement" => children(statement).into_iter().any(|n| {
            n.kind() == "assignment_expression"
                && n.child_by_field_name("left")
                    .is_some_and(|left| exports_target(left, src).is_some())
        }),
        // `const { load } = require("./orders")`
        "lexical_declaration" | "variable_declaration" => children(statement).into_iter().any(|n| {
            let value = n.child_by_field_name("value").and_then(|v| v.utf8_text(src).ok());
            value.is_some_and(|v| v.starts_with("require("))
        }),
        _ => false,
    }
}

/// The name that a `namespace` has, or `import Card = ui.Card`: the scopes do not know it.
fn other_name<'s>(statement: Node, src: &'s [u8]) -> Option<&'s str> {
    let mut open = vec![statement];
    while let Some(node) = open.pop() {
        let name = match node.kind() {
            "export_statement" | "ambient_declaration" | "expression_statement" => {
                open.extend(children(node).into_iter().rev());
                None
            }
            "internal_module" | "module" => node.child_by_field_name("name"),
            "import_alias" => children(node).into_iter().next(),
            _ => None,
        };
        let written = name.and_then(|name| name.utf8_text(src).ok());
        if let Some(first) = written.and_then(|written| written.split('.').next()) {
            return Some(first);
        }
    }
    None
}
