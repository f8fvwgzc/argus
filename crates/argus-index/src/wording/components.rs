//! What a function has of the component that its file is: a file of Vue, Svelte or Astro.
//!
//! It uses what the component holds like a method uses its object, no other file can call
//! it, and the framework gives a name to some.

use super::{is_function, is_text};
use crate::markup::{Notes, Top};
use crate::typescript::{module_path, names_in};
use argus_core::{lang, SymbolRec};
use std::collections::HashSet;
use tree_sitter::Node;

/// Parts of the options of Vue in which the author names the functions.
const NAMED_BY_AUTHOR: [&str; 3] = ["computed", "filters", "methods"];

pub(super) struct Component {
    /// Its qualified name.
    qn: String,
    /// What its scripts hold: `props`, `const page = ref(1)`. Each component has its own.
    holds: HashSet<String>,
}

impl Component {
    /// `root` is the syntax of the text `src` that the file was put onto.
    pub fn of(path: &str, notes: &Notes, root: Node, src: &[u8]) -> Option<Component> {
        let module = module_path(path).replace('/', ".");
        let mut holds = held(root, notes, src);
        if crate::lang_of(path) == Some(lang::ASTRO) {
            holds.insert("Astro".to_string());
        }
        Some(Component {
            qn: format!("{module}.{}", notes.component.as_ref()?),
            holds,
        })
    }

    /// `f` is the component itself: its whole file, and no function that can be compared.
    pub fn is(&self, f: &SymbolRec) -> bool {
        f.qualified_name == self.qn
    }

    pub fn has(&self, f: &SymbolRec) -> bool {
        self.place_of(f).is_some()
    }

    /// `watch.total` of `OrderCard.watch.total`.
    fn place_of<'f>(&self, f: &'f SymbolRec) -> Option<&'f str> {
        f.qualified_name.strip_prefix(&self.qn)?.strip_prefix('.')
    }

    /// `$cart` of Svelte is what the store `cart` holds.
    pub fn holds(&self, name: &str) -> bool {
        self.holds.contains(name.strip_prefix('$').unwrap_or(name))
    }

    /// Whether Vue calls the function by its name: a hook (`created`, `data`) or what
    /// stands in `watch`.
    pub fn is_called_by_vue(&self, f: &SymbolRec, function: Node, src: &[u8]) -> bool {
        let is_option = |place: &str| place.strip_prefix("watch.").unwrap_or(place) == f.name;
        if !self.place_of(f).is_some_and(is_option) {
            return false;
        }
        let member = match function.kind() {
            "method_definition" => Some(function),
            _ => function.parent().filter(|p| p.kind() == "pair"),
        };
        let object = member.and_then(|m| m.parent()).filter(|o| o.kind() == "object");
        let part = object
            .and_then(|o| o.parent())
            .and_then(|p| p.child_by_field_name("key"));
        let is_named_by_author = part.is_some_and(|key| NAMED_BY_AUTHOR.contains(&key.utf8_text(src).unwrap_or("")));
        object.is_some() && !is_named_by_author
    }
}

/// The names that the scripts of a component bind, but for functions and plain constants.
fn held(root: Node, notes: &Notes, src: &[u8]) -> HashSet<String> {
    let mut held = HashSet::new();
    let mut cursor = root.walk();
    let mut statements: Vec<Node> = Vec::new();
    for statement in root.named_children(&mut cursor) {
        match statement.kind() {
            // A script that runs in the browser stands in a block of its own.
            "statement_block" => {
                let mut inner = statement.walk();
                statements.extend(statement.named_children(&mut inner));
            }
            _ => statements.push(statement),
        }
    }
    for statement in statements {
        let script = notes.script(statement.start_byte());
        if script.is_some_and(|part| part.top != Top::Module) {
            let names = bound_by(statement, src).into_iter().flat_map(|p| names_in(p, src));
            held.extend(names.map(str::to_string));
        }
    }
    held
}

fn bound_by<'t>(statement: Node<'t>, src: &[u8]) -> Vec<Node<'t>> {
    let statement = statement.child_by_field_name("declaration").unwrap_or(statement);
    match statement.kind() {
        "lexical_declaration" | "variable_declaration" => {
            let is_const = statement.utf8_text(src).is_ok_and(|t| t.starts_with("const"));
            let is_held = |value: Node| !is_function(value) && !(is_const && is_plain(value));
            let mut cursor = statement.walk();
            let declarators = statement.named_children(&mut cursor);
            let held = declarators.filter(|d| d.child_by_field_name("value").is_none_or(is_held));
            held.filter_map(|d| d.child_by_field_name("name")).collect()
        }
        // `$: total = price * count` of Svelte
        "labeled_statement" => {
            let set = statement
                .child_by_field_name("body")
                .and_then(|body| body.named_child(0));
            let set = set.filter(|n| n.kind() == "assignment_expression");
            set.and_then(|n| n.child_by_field_name("left")).into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// A value that is the same in two components when it is written the same.
fn is_plain(value: Node) -> bool {
    is_text(value)
        || matches!(
            value.kind(),
            "number" | "true" | "false" | "null" | "undefined" | "regex"
        )
}
