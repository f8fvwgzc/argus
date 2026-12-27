//! The types a file writes, for the calls that are made on a value: C# and Go.
//!
//! `store.Load()` is a call of the `Load` of one class, though five of them have
//! one, when the parameter says `OrderStore store`. A walk over the syntax tree
//! keeps what each scope says about its names and notes, for the calls that
//! [`crate::generic`] found, the type of the first name of the receiver
//! ([`fact::TYPED`]). What other files can ask for is noted too: the types of
//! fields ([`fact::FIELD`]) and of results ([`fact::RETURNS`]).
//!
//! Nothing is followed here: a type is given as it is written, and the result of
//! a call as the call (`OrderStore.Find()`). In both languages a variable keeps
//! the type it is declared with, so the declaration that a name belongs to says
//! it all. A name whose type is not written hides the ones around it all the same.

mod csharp;
mod go;

use crate::facts::fact_site;
use argus_core::{fact, lang, FactSite, ParsedFile};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Language, Node, Parser};

/// Deepest syntax nesting that is followed. Written code has about 30 levels.
const MAX_DEPTH: usize = 120;

/// A type with more letters is nested deeper than any that is written by hand.
const LONGEST_TYPE: usize = 400;

/// What the source says the type of a value is.
#[derive(Debug, Clone, Default, PartialEq)]
struct Type {
    /// As a fact has it: `OrderStore`, `Shop.Data.OrderStore`, or `NewStore()` for
    /// the result of a call. "" when nothing is written, and for a type that no
    /// symbol of a repository can have (numbers, text, lists of them).
    name: String,
    /// What it holds many of, or what waiting for it gives: `Order` of `List<Order>`,
    /// `[]Order`, `chan Order` and `Task<Order>`.
    holds: Option<Box<Type>>,
    /// A loop gives what it holds and nothing else: a Go channel, where a list
    /// gives a number first.
    is_channel: bool,
}

impl Type {
    fn named(name: impl Into<String>) -> Type {
        Type {
            name: name.into(),
            ..Type::default()
        }
    }

    /// Something without a name that holds these.
    fn many(of: Type) -> Type {
        Type {
            holds: Some(Box::new(of)),
            ..Type::default()
        }
    }

    /// One of what it holds.
    fn one(self) -> Type {
        self.holds.map_or_else(Type::default, |of| *of)
    }

    /// What `name()` gives when it is called on a value of this type. Nothing for
    /// the result of another call: a fact has one step.
    fn calls(&self, name: &str) -> Type {
        if self.name.is_empty() || self.name.ends_with(')') {
            return Type::default();
        }
        Type::named(format!("{}.{name}()", self.name))
    }
}

/// What the names stand for at one place of the file, innermost scope last.
#[derive(Default)]
struct Scopes<'a> {
    frames: Vec<HashMap<&'a str, Type>>,
}

impl<'a> Scopes<'a> {
    /// A name that one scope binds twice (in two branches of an `#if`) has a type
    /// only when both say the same.
    fn bind(&mut self, name: &'a str, ty: Type) {
        let Some(frame) = self.frames.last_mut().filter(|_| !name.is_empty() && name != "_") else {
            return;
        };
        let known = frame.entry(name).or_insert_with(|| ty.clone());
        if *known != ty {
            *known = Type::default();
        }
    }

    /// `None`: no scope of the file has this name.
    fn find(&self, name: &str) -> Option<&Type> {
        self.frames.iter().rev().find_map(|frame| frame.get(name))
    }

    /// Whether the innermost scope has the name itself.
    fn has_here(&self, name: &str) -> bool {
        self.frames.last().is_some_and(|frame| frame.contains_key(name))
    }
}

/// What a walk over one file found.
#[derive(Default)]
struct Found<'a> {
    /// The type of the first name of the receivers on a line. "" when it is not
    /// written, or when the line uses the name for two things.
    typed: HashMap<(&'a str, i64), String>,
    /// Something is nested too deep to be read. It can declare a name again, so
    /// nothing is sure about the names of the file.
    is_cut: bool,
    facts: Vec<FactSite>,
}

impl<'a> Found<'a> {
    /// A name that members are called on, at the lines of these calls.
    fn called_on(&mut self, name: &'a str, ty: Option<&Type>, lines: &[i64]) {
        let ty = ty.map_or("", |t| t.name.as_str());
        for line in lines {
            let known = self.typed.entry((name, *line)).or_insert_with(|| ty.to_string());
            if known != ty {
                known.clear();
            }
        }
    }
}

/// The file, and the symbols its facts belong to.
struct Source<'a> {
    path: &'a str,
    text: &'a str,
    /// By name and first line.
    symbols: HashMap<(&'a str, i64), &'a str>,
    /// The names that a receiver of the file has behind a point: `store` of
    /// `this.store`.
    asked: HashSet<&'a str>,
}

impl<'a> Source<'a> {
    fn new(path: &'a str, text: &'a str, parsed: &'a ParsedFile) -> Source<'a> {
        let symbols = parsed.symbols.iter();
        let receivers = parsed.calls.iter().map(|c| c.receiver.as_str());
        Source {
            path,
            text,
            symbols: symbols
                .map(|s| ((s.name.as_str(), s.start_line), s.id.as_str()))
                .collect(),
            asked: receivers
                .flat_map(|r| r.split('.').skip(1))
                .map(|name| name.trim_end_matches(['?', '!']))
                .collect(),
        }
    }

    fn text(&self, node: Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or("")
    }

    /// The symbol that a node with a `name` declares.
    fn declared(&self, node: Node) -> Option<&'a str> {
        let name = self.text(node.child_by_field_name("name")?);
        self.symbols.get(&(name, line_of(node))).copied()
    }

    fn fact(&self, symbol: &str, kind: &str, key: &str, detail: &str, line: i64) -> FactSite {
        fact_site(self.path, symbol, kind, key, detail, (line, line), true)
    }
}

/// Whether every file of C# or Go has a type of that name, as long as it says nothing
/// else of it: `string`, `List`, `Task`.
pub(crate) fn is_of_language(lang: &str, name: &str) -> bool {
    match lang {
        lang::CSHARP => csharp::is_of_language(name),
        lang::GO => go::is_of_language(name),
        _ => false,
    }
}

fn is_too_long(written: Node) -> bool {
    written.byte_range().len() > LONGEST_TYPE
}

fn line_of(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

/// The named children of a node, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).filter(|n| n.kind() != "comment");
    found.collect()
}

fn child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).find(|n| n.kind() == kind);
    found
}

/// The operands of `a + b + c`, which the tree nests one level for each of them.
fn operands(node: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut open = vec![node];
    while let Some(node) = open.pop() {
        if node.kind() == "binary_expression" {
            open.extend(children(node).into_iter().rev());
        } else {
            found.push(node);
        }
    }
    found
}

/// The name a receiver starts with, when members are taken from it: `store` in
/// `store` and `store.files`. An element (`orders[0]`) and a result (`make()`)
/// are something else than what the name stands for, and what `self` has is
/// asked for as a field.
fn first_name(receiver: &str) -> Option<&str> {
    let end = receiver.find(|c: char| !c.is_alphanumeric() && c != '_');
    let (name, rest) = receiver.split_at(end.unwrap_or(receiver.len()));
    let is_name = !name.is_empty() && !matches!(name, "self" | "this" | "base");
    let is_used = rest.is_empty() || rest.starts_with(['.', '?', '!']);
    (is_name && is_used).then_some(name)
}

/// Adds the types that the file writes to what was read from it.
pub(crate) fn add(parsed: &mut ParsedFile, path: &str, lang: &str, language: Language, src: &[u8]) {
    let walk = match lang {
        lang::CSHARP => csharp::read,
        lang::GO => go::read,
        _ => return,
    };
    let Ok(text) = std::str::from_utf8(src) else { return };
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return;
    }
    let Some(tree) = crate::within::parse(&mut parser, src) else {
        return;
    };
    let found = walk(Source::new(path, text, parsed), tree.root_node());
    let mut facts = found.facts;
    let calls = parsed.calls.iter().filter(|_| !found.is_cut);
    for call in calls {
        let Some(name) = first_name(&call.receiver) else {
            continue;
        };
        if let Some(ty) = found.typed.get(&(name, call.line)).filter(|ty| !ty.is_empty()) {
            let lines = (call.line, call.line);
            // Two calls on one name and line give the same fact, which counts once.
            facts.push(fact_site(path, &call.caller_id, fact::TYPED, name, ty, lines, true));
        }
    }
    parsed.facts.extend(facts);
}

#[cfg(test)]
mod tests;
