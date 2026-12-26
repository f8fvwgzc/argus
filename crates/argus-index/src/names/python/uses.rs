//! The classes that the annotations of a file name: `order: Order`, `lines: list["Line"]`.

use super::super::{Bound, Frame, Part, Scopes, TypeUse};
use super::children;
use super::types::{classes_in, first_name};
use tree_sitter::Node;

/// Modules of Python whose names are no classes of a repository.
const OF_PYTHON: [&str; 4] = ["builtins", "collections", "typing", "typing_extensions"];

/// Most names of one annotation, which also ends a circle of aliases.
const MOST_NAMES: usize = 64;

/// Notes the types of the parameters and of the result, for code in the scopes around.
pub(super) fn of_function<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let parameters = node.child_by_field_name("parameters").map(children).unwrap_or_default();
    let types = parameters.into_iter().filter_map(|p| p.child_by_field_name("type"));
    for written in types.chain(node.child_by_field_name("return_type")) {
        note(written, Some(node.id()), scopes);
    }
}

/// Notes what the bases of a class are made for: `Order` of `class Orders(Repository[Order])`.
pub(super) fn of_class<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let bases = node
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default();
    for base in bases.into_iter().filter(|b| b.kind() == "subscript") {
        let mut c = base.walk();
        let given: Vec<Node> = base.children_by_field_name("subscript", &mut c).collect();
        for written in given {
            note(written, Some(node.id()), scopes);
        }
    }
}

/// Notes the type of a variable or a field, for the function or the class around it, or for
/// the variable itself when it has a symbol.
pub(super) fn of_assignment<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    if let Some(written) = node.child_by_field_name("type") {
        let itself = node.child_by_field_name("left").map(|name| name.id());
        let itself = itself.filter(|name| scopes.constants.contains(name));
        let owner = itself.or_else(|| scopes.frames.iter().rev().find_map(|f| f.of));
        note(written, owner, scopes);
    }
}

fn note<'t>(annotation: Node<'t>, owner: Option<usize>, scopes: &mut Scopes<'_, 't>) {
    let within = |name: &str, frames, line| (name.to_string(), frames, line);
    let first = annotation.start_position().row as i64 + 1;
    let mut names: Vec<(String, usize, i64)> = with_lines(scopes.text(annotation), first)
        .into_iter()
        .map(|(name, line)| within(name, scopes.frames.len(), line))
        .collect();
    let mut at = 0;
    while at < names.len().min(MOST_NAMES) {
        let (name, frames, line) = names[at].clone();
        at += 1;
        let root = first_name(&name);
        let Some((scope, bound)) = scopes.lookup(root, frames) else {
            continue;
        };
        let written = match bound {
            Bound::Class(class) => path_of(class, scopes).map(|path| path + &name[root.len()..]),
            Bound::Import(import, _) if !is_of_python(import, scopes) => {
                // The resolver takes what the top of the file says first.
                let at_top = scopes.frames[0].names.get(root);
                matches!(at_top, None | Some(Bound::Import(..))).then_some(name)
            }
            Bound::Several if scope == 0 => Some(name),
            Bound::Given(_) if scope == 0 && scopes.top.is_other_name(root) => Some(name),
            // `Orders = list[Order]`
            Bound::Given(given) if given.part == Part::Whole && root == name => {
                if matches!(
                    given.value.kind(),
                    "subscript" | "binary_operator" | "identifier" | "attribute"
                ) {
                    let meant = classes_in(scopes.text(given.value)).into_iter();
                    names.extend(meant.map(|name| within(name, scope + 1, line)));
                }
                None
            }
            _ => None,
        };
        let rests_on = bound.node().map(|n| n.id());
        let is_imported = matches!(bound, Bound::Import(..));
        if let Some(written) = written {
            let written = match is_imported {
                true => scopes.marked(&written, frames),
                false => written,
            };
            scopes.type_uses.push(TypeUse {
                owner,
                written,
                lines: (line, line),
                rests_on,
            });
        }
    }
}

/// The names in the text of a type that starts on the line `first`, with the line of each.
fn with_lines(text: &str, first: i64) -> Vec<(&str, i64)> {
    let (mut read, mut line) = (0, first);
    let mut found = Vec::new();
    for name in classes_in(text) {
        // Each name is a part of the text, behind the one before it.
        let at = (name.as_ptr() as usize).saturating_sub(text.as_ptr() as usize);
        if let Some(between) = text.get(read..at) {
            line += between.matches('\n').count() as i64;
            read = at;
        }
        found.push((name, line));
    }
    found
}

/// `Order.Line` for a class in a class. Nothing for one in a function, which only that
/// function can name.
fn path_of(class: Node, scopes: &Scopes) -> Option<String> {
    let mut path = scopes.text(class.child_by_field_name("name")?).to_string();
    let mut inside = class;
    while let Some(around) = inside.parent() {
        match around.kind() {
            "function_definition" | "lambda" => return None,
            "class_definition" => path = format!("{}.{path}", scopes.text(around.child_by_field_name("name")?)),
            _ => {}
        }
        inside = around;
    }
    Some(path)
}

/// Whether an import is one of `typing` and its like: `from typing import Any`, `import typing as t`.
fn is_of_python(import: Node, scopes: &Scopes) -> bool {
    let from = import.parent().and_then(|p| p.child_by_field_name("module_name"));
    let module = from.or(import.child_by_field_name("name")).unwrap_or(import);
    OF_PYTHON.contains(&first_name(scopes.text(module)))
}

impl Frame<'_, '_> {
    /// The scope inside of a function or a class, which owns what is written there.
    pub(super) fn of(self, definition: Node) -> Self {
        Frame {
            of: (definition.kind() != "lambda").then_some(definition.id()),
            ..self
        }
    }
}
