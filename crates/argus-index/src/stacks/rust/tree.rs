//! The syntax tree of one file as a flat list in the order of the text, so that
//! a parent is one step away, the inside of a node is a range, and nothing here
//! recurses: a chain of a thousand `.route(...)` calls is a tree a thousand deep.

use crate::stacks::Source;

/// The place of a node in [`Tree`].
pub(super) type At = usize;

/// No node: the parent of the root, a function outside every function.
pub(super) const NONE: At = usize::MAX;

pub(super) struct Item<'a> {
    pub kind: &'a str,
    /// Its name in the parent (`function`, `arguments`), or "".
    pub field: &'a str,
    pub bytes: (usize, usize),
    /// First and last line, from 1.
    pub lines: (i64, i64),
    pub parent: At,
    /// The place after its last descendant.
    pub end: At,
    /// The innermost function it is written in.
    pub function: At,
    /// The innermost block, module body or impl body it is written in.
    pub scope: At,
    /// Whether it runs only sometimes when its function runs: in a branch of an
    /// `if`, an arm of a `match`.
    pub conditional: bool,
}

pub(super) struct Tree<'a> {
    text: &'a str,
    items: Vec<Item<'a>>,
}

fn opens_scope(kind: &str) -> bool {
    matches!(kind, "source_file" | "block" | "declaration_list")
}

fn is_branch(parent: &Item, kind: &str, field: &str) -> bool {
    match parent.kind {
        "if_expression" => matches!(field, "consequence" | "alternative"),
        "match_arm" => field == "value",
        "while_expression" => field == "body",
        "let_declaration" => kind == "block" && field == "alternative",
        _ => false,
    }
}

impl<'a> Tree<'a> {
    /// Every named node, and the signs inside the arguments of macros, which
    /// have no structure of their own. Comments are left out; a literal has no parts.
    pub fn of(src: &Source<'a>) -> Tree<'a> {
        let mut items: Vec<Item<'a>> = Vec::new();
        let mut cursor = src.root.walk();
        // The ancestors of the cursor that have an item, and how deep each is.
        let mut open: Vec<(usize, At)> = Vec::new();
        let mut depth = 0;
        loop {
            let node = cursor.node();
            let parent = open.last().map_or(NONE, |(_, at)| *at);
            let wanted = node.is_named() || (parent != NONE && items[parent].kind == "token_tree");
            let kept = wanted && !matches!(node.kind(), "line_comment" | "block_comment");
            if kept {
                let (from, to) = (node.start_position().row as i64, node.end_position().row as i64);
                let field = cursor.field_name().unwrap_or("");
                let (function, scope, conditional) = match items.get(parent) {
                    None => (NONE, 0, false),
                    Some(p) if p.kind == "function_item" => (parent, p.scope, false),
                    Some(p) => (
                        p.function,
                        if opens_scope(p.kind) { parent } else { p.scope },
                        p.conditional || is_branch(p, node.kind(), field),
                    ),
                };
                open.push((depth, items.len()));
                items.push(Item {
                    kind: node.kind(),
                    field,
                    bytes: (node.start_byte(), node.end_byte()),
                    lines: (from + 1, to + 1),
                    parent,
                    end: 0,
                    function,
                    scope,
                    conditional,
                });
            }
            let whole = !kept || node.kind().ends_with("_literal");
            if !whole && cursor.goto_first_child() {
                depth += 1;
                continue;
            }
            loop {
                if open.last().is_some_and(|(d, _)| *d == depth) {
                    let (_, at) = open.pop().expect("just looked at");
                    items[at].end = items.len();
                }
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    return Tree { text: src.text, items };
                }
                depth -= 1;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn get(&self, at: At) -> &Item<'a> {
        &self.items[at]
    }

    pub fn kind(&self, at: At) -> &'a str {
        self.items.get(at).map_or("", |i| i.kind)
    }

    pub fn parent(&self, at: At) -> At {
        self.items.get(at).map_or(NONE, |i| i.parent)
    }

    pub fn text(&self, at: At) -> &'a str {
        self.items
            .get(at)
            .and_then(|i| self.text.get(i.bytes.0..i.bytes.1))
            .unwrap_or("")
    }

    /// The text from the start of one node to the end of another.
    pub fn span(&self, first: At, last: At) -> &'a str {
        match (self.items.get(first), self.items.get(last)) {
            (Some(a), Some(b)) => self.text.get(a.bytes.0..b.bytes.1).unwrap_or(""),
            _ => "",
        }
    }

    pub fn children(&self, at: At) -> impl Iterator<Item = At> + '_ {
        let end = self.items.get(at).map_or(0, |i| i.end);
        let mut next = at.saturating_add(1);
        std::iter::from_fn(move || {
            let child = (next < end).then_some(next)?;
            next = self.items[child].end;
            Some(child)
        })
    }

    pub fn child(&self, at: At, field: &str) -> Option<At> {
        self.children(at).find(|c| self.items[*c].field == field)
    }

    /// Looks through what does not change which value stands there: `&x`, `(x)`,
    /// `x?`, `x.await`.
    pub fn strip(&self, mut at: At) -> At {
        while matches!(
            self.kind(at),
            "reference_expression" | "parenthesized_expression" | "try_expression" | "await_expression"
        ) {
            let inner = self.children(at).find(|c| self.kind(*c) != "mutable_specifier");
            match inner {
                Some(inner) => at = inner,
                None => break,
            }
        }
        at
    }

    /// The arguments of a call, in order.
    pub fn arguments(&self, call: At) -> Vec<At> {
        self.child(call, "arguments")
            .map(|list| {
                self.children(list)
                    .filter(|a| self.kind(*a) != "attribute_item")
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The function a call names, without type arguments: `f`, `m::f` or `x.f`.
    pub fn callee(&self, call: At) -> Option<At> {
        if self.kind(call) != "call_expression" {
            return None;
        }
        let function = self.child(call, "function")?;
        if self.kind(function) == "generic_function" {
            return self.child(function, "function");
        }
        Some(function)
    }

    /// The path a call without a receiver names.
    pub fn called_path(&self, call: At) -> Option<At> {
        self.callee(call)
            .filter(|f| matches!(self.kind(*f), "identifier" | "scoped_identifier"))
    }

    /// `base.first(..).second(..)`: what the calls start from, and the calls in
    /// the order they are made.
    pub fn chain(&self, top: At) -> Chain<'a> {
        let mut steps = Vec::new();
        let mut at = self.strip(top);
        while let Some(function) = self.callee(at).filter(|f| self.kind(*f) == "field_expression") {
            let (Some(value), Some(field)) = (self.child(function, "value"), self.child(function, "field")) else {
                break;
            };
            steps.push(Step {
                name: self.text(field),
                call: at,
                lines: (self.items[field].lines.0, self.items[at].lines.1),
            });
            at = self.strip(value);
        }
        steps.reverse();
        Chain { base: at, steps }
    }

    /// The parts of a macro's or an attribute's arguments between commas,
    /// without the brackets around them.
    pub fn groups(&self, tokens: At) -> Vec<Vec<At>> {
        let inner: Vec<At> = self.children(tokens).collect();
        if inner.len() < 2 {
            return Vec::new();
        }
        let mut groups = vec![Vec::new()];
        for at in &inner[1..inner.len() - 1] {
            if self.kind(*at) == "," {
                groups.push(Vec::new());
            } else if let Some(last) = groups.last_mut() {
                last.push(*at);
            }
        }
        groups.retain(|g| !g.is_empty());
        groups
    }

    /// The tokens behind `name =` in the arguments of an attribute.
    pub fn option(&self, tokens: At, name: &str) -> Option<Vec<At>> {
        self.groups(tokens)
            .into_iter()
            .find(|g| g.len() > 2 && self.text(g[0]) == name && self.kind(g[1]) == "=")
            .map(|g| g[2..].to_vec())
    }

    /// Whether an attribute has `name` as a word of its own.
    pub fn flag(&self, tokens: At, name: &str) -> bool {
        self.groups(tokens)
            .iter()
            .any(|g| g.len() == 1 && self.text(g[0]) == name)
    }

    /// The source text of some tokens, without spaces: a path.
    pub fn joined(&self, tokens: &[At]) -> String {
        match (tokens.first(), tokens.last()) {
            (Some(first), Some(last)) => squeeze(self.span(*first, *last)),
            _ => String::new(),
        }
    }
}

/// One method call of a chain.
pub(super) struct Step<'a> {
    pub name: &'a str,
    pub call: At,
    /// From the name of the method to the end of its arguments.
    pub lines: (i64, i64),
}

pub(super) struct Chain<'a> {
    pub base: At,
    pub steps: Vec<Step<'a>>,
}

/// The text without any space.
pub(super) fn squeeze(text: &str) -> String {
    text.split_whitespace().collect()
}

/// The last part of a path.
pub(super) fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The path without its last part, or "".
pub(super) fn path_before(path: &str) -> &str {
    path.rsplit_once("::").map_or("", |(before, _)| before)
}

/// Whether every word of `name` is one of these, and one of them is in `needed`:
/// `execute_sql`, but not `execute_later`.
pub(super) fn has_only_words(name: &str, needed: &[&str], beside: &[&str]) -> bool {
    let mut words = name.split('_').filter(|word| !word.is_empty());
    words.clone().any(|word| needed.contains(&word))
        && words.all(|word| needed.contains(&word) || beside.contains(&word))
}
