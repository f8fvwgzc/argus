//! What an expression of a Python file stands for, as far as the file spells it
//! out: strings, lists of them, and names that were given one of these.

use super::Reader;
use crate::facts::{template_key, Piece};
use crate::python::strings::text_of;
use crate::python::{lines, text};
use crate::sites::with_characters;
use std::rc::Rc;
use tree_sitter::Node;

/// Most steps from a name to the name it was assigned.
const MAX_STEPS: usize = 8;

/// Longest list that is read item by item.
const MAX_ITEMS: usize = 1000;

/// Longest text that is put together out of others, in bytes.
const LONGEST: usize = 1 << 20;

#[derive(Clone)]
pub(super) enum Value<'t> {
    /// A string, and the lines it is written on.
    Text(Rc<Vec<Piece>>, (i64, i64)),
    /// A list, tuple or set.
    List(Rc<Vec<Value<'t>>>),
    /// `with op.batch_alter_table("orders") as batch_op:` the table, and
    /// whether its name is certain.
    Batch(Rc<(String, bool)>),
    /// Any other expression.
    Node(Node<'t>),
}

/// The names a function of a migration has bound so far.
#[derive(Clone, Default)]
pub(super) struct Names<'t> {
    bound: Vec<(String, Value<'t>)>,
}

impl<'t> Names<'t> {
    pub(super) fn set(&mut self, name: &str, value: Value<'t>) {
        match self.bound.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = value,
            None => self.bound.push((name.to_string(), value)),
        }
    }

    pub(super) fn get(&self, name: &str) -> Option<&Value<'t>> {
        self.bound.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

impl<'t> Value<'t> {
    /// The string as one text, with `${...}` for what is not known, and whether
    /// all of it is. `None` when this is no string or nothing of it is known.
    pub(super) fn word(&self) -> Option<(String, bool)> {
        let Value::Text(pieces, _) = self else { return None };
        let whole = pieces.iter().all(|p| matches!(p, Piece::Text(_)));
        let some = pieces.is_empty() || pieces.iter().any(|p| matches!(p, Piece::Text(_)));
        some.then(|| (with_characters(template_key(pieces)), whole))
    }

    /// A string this file spells out completely.
    pub(super) fn plain(&self) -> Option<String> {
        self.word().filter(|(_, whole)| *whole).map(|(word, _)| word)
    }

    pub(super) fn items(&self) -> &[Value<'t>] {
        match self {
            Value::List(items) => items,
            _ => &[],
        }
    }

    pub(super) fn node(&self) -> Option<Node<'t>> {
        match self {
            Value::Node(node) => Some(*node),
            _ => None,
        }
    }
}

impl<'t> Reader<'t, '_> {
    /// What `node` stands for with these names bound.
    pub(super) fn value(&self, node: Node<'t>, names: &Names<'t>) -> Value<'t> {
        self.value_in(node, names, 0)
    }

    fn value_in(&self, node: Node<'t>, names: &Names<'t>, steps: usize) -> Value<'t> {
        if steps > MAX_STEPS {
            return Value::Node(node);
        }
        if let Some(t) = text_of(node, self.src) {
            let filled = self.fill(t.pieces, node, names, steps);
            return Value::Text(Rc::new(filled), lines(node));
        }
        match node.kind() {
            "identifier" => self
                .named(text(node, self.src), names, steps)
                .unwrap_or(Value::Node(node)),
            "parenthesized_expression" => {
                let mut c = node.walk();
                let inner = node.named_children(&mut c).find(|n| n.kind() != "comment");
                inner.map_or(Value::Node(node), |n| self.value_in(n, names, steps + 1))
            }
            "list" | "tuple" | "set" | "expression_list" => {
                let mut items = Vec::new();
                let mut c = node.walk();
                for item in node.named_children(&mut c).filter(|n| n.kind() != "comment") {
                    if items.len() >= MAX_ITEMS {
                        break;
                    }
                    if item.kind() == "list_splat" {
                        let spread = item.named_child(0).map(|n| self.value_in(n, names, steps + 1));
                        match spread {
                            Some(Value::List(more)) => items.extend(more.iter().take(MAX_ITEMS).cloned()),
                            _ => items.push(Value::Node(item)),
                        }
                        continue;
                    }
                    items.push(self.value_in(item, names, steps + 1));
                }
                Value::List(Rc::new(items))
            }
            // `[...] + COMMON`
            "binary_operator" => {
                let side = |name: &str| {
                    node.child_by_field_name(name)
                        .map(|n| self.value_in(n, names, steps + 1))
                };
                match (side("left"), side("right")) {
                    (Some(Value::List(a)), Some(Value::List(b))) => {
                        Value::List(Rc::new(a.iter().chain(b.iter()).take(MAX_ITEMS).cloned().collect()))
                    }
                    _ => Value::Node(node),
                }
            }
            "call" => {
                let value = match self.wrapped(node) {
                    Some(inner) => self.value_in(inner, names, steps + 1),
                    None => match self.given_back(node) {
                        Some(inner) => self.value_in(inner, &Names::default(), steps + 1),
                        None => Value::Node(node),
                    },
                };
                match value {
                    Value::Node(_) => Value::Node(node),
                    value => value,
                }
            }
            _ => Value::Node(node),
        }
    }

    /// The string inside a call that only wraps it: `sa.text("...")`,
    /// `op.f("ix_orders_email")`, `text("...").bindparams(...)`, `"...".strip()`.
    pub(super) fn wrapped(&self, call: Node<'t>) -> Option<Node<'t>> {
        let callee = call.child_by_field_name("function")?;
        let first = || {
            let arguments = call.child_by_field_name("arguments")?;
            let mut c = arguments.walk();
            let first = arguments
                .named_children(&mut c)
                .find(|n| !matches!(n.kind(), "comment" | "keyword_argument"));
            first
        };
        let name = match callee.kind() {
            "identifier" => text(callee, self.src),
            "attribute" => text(callee.child_by_field_name("attribute")?, self.src),
            _ => return None,
        };
        match name {
            "strip" | "lstrip" | "rstrip" | "bindparams" | "execution_options" => callee.child_by_field_name("object"),
            "text" | "f" | "DDL" | "dedent" | "cleandoc" | "quoted_name" => first(),
            _ => None,
        }
    }

    /// What a call of a function of this file gives, when the function has no
    /// parameters and does nothing but return: `*audit_columns()`.
    fn given_back(&self, call: Node<'t>) -> Option<Node<'t>> {
        let callee = call.child_by_field_name("function")?;
        let function = self.functions.get(text(callee, self.src))?;
        let parameters = function.child_by_field_name("parameters")?;
        if parameters.named_child_count() > 0 {
            return None;
        }
        let body = function.child_by_field_name("body")?;
        let mut c = body.walk();
        let mut statements = body.named_children(&mut c).filter(|n| {
            let is_text = || n.named_child(0).is_some_and(|text| text.kind() == "string");
            n.kind() != "comment" && !(n.kind() == "expression_statement" && is_text())
        });
        let only = statements.next().filter(|n| n.kind() == "return_statement")?;
        match statements.next() {
            Some(_) => None,
            None => only.named_child(0),
        }
    }

    fn named(&self, name: &str, names: &Names<'t>, steps: usize) -> Option<Value<'t>> {
        if let Some(value) = names.get(name) {
            return Some(value.clone());
        }
        let assigned = *self.values.get(name)?;
        match self.value_in(assigned, &Names::default(), steps + 1) {
            Value::Node(n) if !matches!(n.kind(), "call" | "conditional_expression" | "integer") => None,
            value => Some(value),
        }
    }

    /// Puts the strings that are known into the holes of a text. `{name}` is a
    /// hole too when the text is formatted, and so is `%s`.
    fn fill(&self, pieces: Vec<Piece>, node: Node<'t>, names: &Names<'t>, steps: usize) -> Vec<Piece> {
        let formatted = match node.kind() {
            "call" => Some('{'),
            "binary_operator" if node.child_by_field_name("operator").is_some_and(|o| o.kind() == "%") => Some('%'),
            _ => None,
        };
        let pieces = match formatted {
            Some('{') => {
                let given = keyword_values(node, self.src);
                split_holes(pieces, '{', &given)
            }
            Some(_) => split_holes(pieces, '%', &[]),
            None => pieces,
        };
        let size = |pieces: &[Piece]| {
            let of = |piece: &Piece| match piece {
                Piece::Text(text) | Piece::Hole(text) => text.len() + 1,
            };
            pieces.iter().map(of).sum::<usize>()
        };
        let mut out: Vec<Piece> = Vec::new();
        for piece in pieces {
            let Piece::Hole(expr) = &piece else {
                push(&mut out, piece);
                continue;
            };
            match self.named(expr.trim(), names, steps + 1) {
                // A text that is put into itself doubles each time.
                Some(Value::Text(known, _)) if size(&out) + size(&known) <= LONGEST => {
                    known.iter().for_each(|p| push(&mut out, p.clone()));
                }
                Some(Value::Node(n)) if n.kind() == "integer" => push(&mut out, Piece::Text(text(n, self.src).into())),
                _ => push(&mut out, piece),
            }
        }
        out
    }
}

fn push(pieces: &mut Vec<Piece>, piece: Piece) {
    match piece {
        Piece::Text(t) => crate::facts::push_text(pieces, &t),
        hole => pieces.push(hole),
    }
}

/// The names a `.format(table=name)` gives its values from.
fn keyword_values<'a>(call: Node, src: &'a [u8]) -> Vec<(&'a str, &'a str)> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut c = arguments.walk();
    arguments
        .named_children(&mut c)
        .filter(|n| n.kind() == "keyword_argument")
        .filter_map(|n| {
            Some((
                text(n.child_by_field_name("name")?, src),
                text(n.child_by_field_name("value")?, src),
            ))
        })
        .collect()
}

/// Cuts `{name}` or `%s` and `%(name)s` out of the text as holes.
fn split_holes(pieces: Vec<Piece>, mark: char, given: &[(&str, &str)]) -> Vec<Piece> {
    let mut out = Vec::new();
    for piece in pieces {
        let Piece::Text(written) = piece else {
            out.push(piece);
            continue;
        };
        let mut rest = written.as_str();
        while let Some(at) = rest.find(mark) {
            let after = &rest[at + mark.len_utf8()..];
            let hole = if mark == '{' {
                after.find('}').map(|end| (&after[..end], end + 1))
            } else if let Some(inner) = after.strip_prefix('(') {
                inner.find(')').map(|end| (&inner[..end], end + 3))
            } else {
                after.starts_with('s').then_some(("", 1))
            };
            let hole = hole.filter(|(name, _)| name.chars().all(|c| c.is_alphanumeric() || c == '_'));
            let Some((name, length)) = hole else {
                crate::facts::push_text(&mut out, &rest[..at + mark.len_utf8()]);
                rest = after;
                continue;
            };
            crate::facts::push_text(&mut out, &rest[..at]);
            let value = given.iter().find(|(n, _)| *n == name).map_or(name, |(_, v)| *v);
            out.push(Piece::Hole(value.to_string()));
            rest = after.get(length..).unwrap_or("");
        }
        crate::facts::push_text(&mut out, rest);
    }
    out
}
