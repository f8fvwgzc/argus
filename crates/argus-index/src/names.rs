//! What a bare name means at the place where it is written.
//!
//! A file can have a function `load` and, in another function, a parameter, a
//! variable or an import of that name; and a function nested in another one is
//! not in reach outside of it. The language says which of them a bare name
//! means. A walk over the syntax tree keeps what each scope binds and looks up
//! the names that were asked for. Where a name does not simply mean the one
//! symbol of the file called like it, that is told to the resolver as a
//! [`fact::BOUND`] fact.

pub(crate) mod blocks;
pub(crate) mod python;
pub(crate) mod rust;
pub(crate) mod script;
mod types;

use crate::facts::{fact_about, fact_site};
use argus_core::{bound, fact, kind, FactSite, ParsedFile};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::Node;
use types::{Event, Events, FileTypes, Reader, Types};

/// Deepest syntax nesting that is followed, as in the extractors.
const MAX_DEPTH: usize = 400;

/// What a scope binds a name to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Bound<'s, 't> {
    /// The function or class written at this node.
    Function(Node<'t>),
    Class(Node<'t>),
    /// Taken from elsewhere at this node, under this name.
    Import(Node<'t>, &'s str),
    /// A variable that is given this value. Often nothing more is known of it,
    /// but the value can be a function of the file ([`Scopes::origin`]).
    Given(Given<'s, 't>),
    /// A parameter, a loop variable, or a variable that is set more than once.
    Value,
    Several,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Given<'s, 't> {
    /// The variable.
    name: Node<'t>,
    value: Node<'t>,
    /// What the value comes from, as it is written: `make` for `make(1)`.
    from: &'s str,
    part: Part<'s>,
    /// `slug = util.slug`: that says where it comes from, as an import does.
    taken: bool,
}

impl Given<'_, '_> {
    /// Both come from one function, or from one other name.
    fn is_like(&self, other: Self) -> bool {
        self.value.kind() == other.value.kind() && self.from == other.from && self.part == other.part
    }
}

/// Which part of a value a variable takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part<'s> {
    Whole,
    /// `_, load = make()`
    At(usize),
    /// `const { load } = make()`
    Key(&'s str),
}

impl<'t> Bound<'_, 't> {
    /// Whether it is a value, and no function, class or import.
    fn is_variable(self) -> bool {
        matches!(self, Bound::Given(_) | Bound::Value)
    }

    /// What other code of the file can replace by assigning to the name.
    fn node(self) -> Option<Node<'t>> {
        match self {
            Bound::Function(node) | Bound::Class(node) | Bound::Import(node, _) => Some(node),
            Bound::Given(given) => Some(given.name),
            Bound::Value | Bound::Several => None,
        }
    }

    /// The one meaning of a name that is bound twice in a scope.
    fn and(self, other: Self) -> Self {
        use Bound::*;
        match (self, other) {
            // Two branches that define one function, or two imports of one name:
            // the resolver tells them apart, because it knows what they lead to.
            (Function(_), Function(_)) | (Class(_), Class(_)) | (Import(..), Import(..)) => self,
            (Given(a), Given(b)) if a.is_like(b) => self,
            (Given(_) | Value, Given(_) | Value) => Value,
            _ => Several,
        }
    }
}

/// A name whose meaning is asked for.
pub(crate) struct Ask {
    /// Byte offset where it is written.
    pub at: usize,
    name: String,
    /// The symbol that uses it, and the line the call or the fact is noted with.
    owner: String,
    line: i64,
    used: Use,
}

/// What is done with a name that is asked for.
pub(crate) enum Use {
    /// Called as it is. A variable that is called is always told, because the
    /// resolver could still match it with a function of another file.
    Called,
    /// The first word of a receiver: `util` in `util.slug()`. Its type is asked for
    /// unless it is called itself, as in `util().slug()`.
    Receiver { typed: bool },
    /// Handed over, or a base of a class: the fact that says so. It is written
    /// down only when the name can stand for a symbol, not for a variable, and then
    /// after the first `place` facts of the file.
    Mentioned { said: FactSite, place: usize },
    /// What the facts with these numbers are about: the handler of a route, the
    /// class of a table. `written` is the whole of it (`orders.create`), and
    /// `kind` the kind of symbol that they belong to when it is in this file.
    About {
        facts: Range<usize>,
        written: String,
        kind: &'static str,
    },
}

impl Ask {
    pub fn new(name: Node, src: &[u8], owner: &str, line: i64, used: Use) -> Ask {
        Ask {
            at: name.start_byte(),
            name: name.utf8_text(src).unwrap_or("").to_string(),
            owner: owner.to_string(),
            line,
            used,
        }
    }
}

#[derive(Default)]
struct Frame<'s, 't> {
    names: HashMap<&'s str, Bound<'s, 't>>,
    /// The body of a Python class: only code directly in it sees what it binds.
    class: bool,
    /// Counts the scopes of the file.
    number: usize,
    /// Where the names get their types.
    events: Events<'s, 't>,
    this: This,
    /// The names of types, in TypeScript: an interface, an alias, a parameter.
    types: HashMap<&'s str, Node<'t>>,
}

/// The class that `self` or `this` is an object of in a scope.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum This {
    /// What it is around the scope.
    #[default]
    Around,
    Nothing,
    /// The class written at the node with this id.
    Of(usize),
}

/// What a name that was asked for means. The numbers are ids of syntax nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meaning {
    Symbol(usize),
    Import,
    /// `slug = util.slug`: called, that is the function of the import. Handed
    /// over it is more often a value (`email = user.email`).
    Taken,
    Value,
    Several,
    Unbound,
}

/// Finds the function, class or import that a value of the file is: the language knows
/// what a call and a `return` look like. `frame` is where the value is written,
/// and `trail` takes the nodes that the answer rests on.
type Origin = for<'s, 't> fn(&Scopes<'s, 't>, usize, Given<'s, 't>, &mut Vec<usize>) -> Option<Bound<'s, 't>>;

/// What a function of the file hands back: for each `return`, what stands in the
/// parts of its value, as far as the function binds it itself.
type Made<'s, 't> = Vec<HashMap<Part<'s>, Bound<'s, 't>>>;

/// The scopes around the place the walk is at, innermost last.
struct Scopes<'s, 't> {
    src: &'s [u8],
    origin: Origin,
    /// What each function that was asked for hands back, by its node: one that
    /// is called in many places is read once.
    made: RefCell<HashMap<usize, Option<Rc<Made<'s, 't>>>>>,
    frames: Vec<Frame<'s, 't>>,
    /// Byte offsets of the names that are asked for.
    wanted: HashSet<usize>,
    /// What each of them means, and the nodes that this rests on.
    found: HashMap<usize, (Meaning, Vec<usize>)>,
    /// Definitions, imports and variables that code of the file assigns to later.
    replaced: HashSet<usize>,
    /// What the walk learns of types, when it is told how the language writes them.
    types: Types<'s>,
    scopes: usize,
    depth: usize,
}

/// What the walk found, by the byte offset of each name that was asked for.
pub(crate) struct Meanings {
    found: HashMap<usize, Meaning>,
    types: FileTypes,
}

impl Meanings {
    /// The facts about types. `defined` gives the symbol recorded for a definition node.
    pub fn type_facts(&self, path: &str, asks: &[Ask], defined: &HashMap<usize, String>) -> Vec<FactSite> {
        self.types.facts(path, asks, defined)
    }
}

impl<'s, 't> Scopes<'s, 't> {
    fn new(src: &'s [u8], wanted: impl Iterator<Item = usize>, origin: Origin) -> Self {
        Scopes {
            src,
            origin,
            made: RefCell::default(),
            frames: Vec::new(),
            wanted: wanted.collect(),
            found: HashMap::new(),
            replaced: HashSet::new(),
            types: Types::default(),
            scopes: 0,
            depth: 0,
        }
    }

    /// The scopes of a language that writes types. `checked` when its compiler makes
    /// sure that a variable keeps the type it is declared with.
    fn with_types(src: &'s [u8], asks: &[Ask], origin: Origin, reader: &'static Reader, checked: bool) -> Self {
        Scopes {
            types: Types::new(reader, checked, asks),
            ..Scopes::new(src, asks.iter().map(|a| a.at), origin)
        }
    }

    fn text(&self, node: Node) -> &'s str {
        node.utf8_text(self.src).unwrap_or("")
    }

    /// What `name` is bound to for code in the innermost of the first `frames`
    /// scopes, and the number of the scope that binds it.
    fn lookup(&self, name: &str, frames: usize) -> Option<(usize, Bound<'s, 't>)> {
        let in_reach = |i: usize| {
            let frame = &self.frames[i];
            let hidden = frame.class && i + 1 < frames;
            frame.names.get(name).filter(|_| !hidden).map(|b| (i, *b))
        };
        (0..frames.min(self.frames.len())).rev().find_map(in_reach)
    }

    /// The function, class or import `name` stands for in the first `frames`
    /// scopes, also when it is a variable that holds one.
    fn definition(&self, name: &str, frames: usize, trail: &mut Vec<usize>) -> Option<Bound<'s, 't>> {
        let (i, bound) = self.lookup(name, frames)?;
        trail.extend(bound.node().map(|n| n.id()));
        match bound {
            Bound::Function(_) | Bound::Class(_) | Bound::Import(..) => Some(bound),
            // Also ends a circle of variables.
            Bound::Given(given) if trail.len() < 8 => (self.origin)(self, i + 1, given, trail),
            _ => None,
        }
    }

    /// The function, class or import that every `return` of `maker` hands back in
    /// this place. `read` reads the function, and gives `None` for one whose
    /// result is not what it returns.
    fn returned(
        &self,
        maker: Node<'t>,
        part: Part<'s>,
        trail: &mut Vec<usize>,
        read: impl FnOnce(Node<'t>) -> Option<Made<'s, 't>>,
    ) -> Option<Bound<'s, 't>> {
        let known = self.made.borrow().get(&maker.id()).cloned();
        let made = known.unwrap_or_else(|| {
            let made = read(maker).map(Rc::new);
            self.made.borrow_mut().insert(maker.id(), made.clone());
            made
        })?;
        let mut found = None;
        for parts in made.iter() {
            let bound = *parts.get(&part)?;
            if found.is_some_and(|f| f != bound) {
                return None;
            }
            found = Some(bound);
        }
        let bound = found.filter(|b| matches!(b, Bound::Function(_) | Bound::Class(_) | Bound::Import(..)))?;
        trail.extend(bound.node().map(|n| n.id()));
        Some(bound)
    }

    /// Looks up an identifier when it was asked for.
    fn see(&mut self, identifier: Node) {
        let at = identifier.start_byte();
        if !self.wanted.contains(&at) || self.found.contains_key(&at) {
            return;
        }
        let name = self.text(identifier);
        let mut trail = Vec::new();
        let meaning = match self.definition(name, self.frames.len(), &mut trail) {
            Some(Bound::Function(node) | Bound::Class(node)) => Meaning::Symbol(node.id()),
            // The resolver knows an import by the name it binds.
            Some(Bound::Import(_, local)) if local == name => Meaning::Import,
            _ => match self.lookup(name, self.frames.len()) {
                Some((_, Bound::Given(Given { taken: true, .. }))) => Meaning::Taken,
                Some((_, Bound::Several)) => Meaning::Several,
                Some(_) => Meaning::Value,
                None => Meaning::Unbound,
            },
        };
        self.found.insert(at, (meaning, trail));
        if matches!(meaning, Meaning::Value | Meaning::Taken) {
            if let Some((scope, _)) = self.lookup(name, self.frames.len()).filter(|(_, b)| b.is_variable()) {
                self.note_type(scope, name, at);
            }
        }
    }

    /// Runs `inside` with one more scope.
    fn within(&mut self, mut frame: Frame<'s, 't>, inside: impl FnOnce(&mut Self)) {
        self.scopes += 1;
        frame.number = self.scopes;
        self.frames.push(frame);
        inside(self);
        self.frames.pop();
    }

    /// Runs `inside` one level deeper in the tree; nothing below [`MAX_DEPTH`].
    fn deeper(&mut self, inside: impl FnOnce(&mut Self)) {
        if self.depth < MAX_DEPTH {
            self.depth += 1;
            inside(self);
            self.depth -= 1;
        }
    }

    /// The meanings, when every assignment of the file has been seen: a function
    /// that is replaced somewhere is not surely the one that is called.
    fn finish(self) -> Meanings {
        let replaced = self.replaced;
        let settle = |(at, (meaning, trail)): (usize, (Meaning, Vec<usize>))| match meaning {
            Meaning::Symbol(_) | Meaning::Import if trail.iter().any(|n| replaced.contains(n)) => {
                (at, Meaning::Several)
            }
            _ => (at, meaning),
        };
        Meanings {
            found: self.found.into_iter().map(settle).collect(),
            types: self.types.finish(),
        }
    }
}

/// Everything one scope binds, before it is known what each name stands for.
#[derive(Default)]
struct Bindings<'s, 't> {
    all: Vec<(&'s str, Bound<'s, 't>)>,
    /// Names that keep what they stand for, if that is anything, because they are
    /// given a value made from it (`load = cached(load)`) or Python's `None`.
    keep: Vec<&'s str>,
    /// Where each name gets its type from.
    events: Vec<(&'s str, Event<'s, 't>)>,
    /// The interfaces and the aliases of types.
    types: Vec<(&'s str, Node<'t>)>,
}

impl<'s, 't> Bindings<'s, 't> {
    fn add(&mut self, name: &'s str, bound: Bound<'s, 't>) {
        self.all.push((name, bound));
    }

    /// The scope that binds all of it.
    fn frame(mut self) -> Frame<'s, 't> {
        let events = Events::of_scope(std::mem::take(&mut self.events));
        let types = std::mem::take(&mut self.types).into_iter().collect();
        Frame {
            names: self.settle(),
            events,
            types,
            ..Frame::default()
        }
    }

    /// One meaning per name. A definition that is wrapped under its own name is
    /// still that definition, like a decorated one.
    fn settle(self) -> HashMap<&'s str, Bound<'s, 't>> {
        let mut out: HashMap<&'s str, Bound<'s, 't>> = HashMap::new();
        for (name, bound) in self.all {
            out.entry(name)
                .and_modify(|seen| *seen = seen.and(bound))
                .or_insert(bound);
        }
        for name in self.keep {
            out.entry(name).or_insert(Bound::Value);
        }
        out
    }
}

/// The named children of a node.
fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut c = node.walk();
    let found: Vec<Node> = node.named_children(&mut c).collect();
    found
}

/// True when a keyword (`async`, `*`) is written in front of a function.
fn has_token(node: Node, token: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == token);
    found
}

/// Writes down, as facts, what the names that were asked for mean where that is
/// not the one symbol of the file called like it, and what is said with those
/// that can stand for a symbol. `defined` gives the symbol recorded for a
/// definition node.
pub(crate) fn tell(
    path: &str,
    asks: Vec<Ask>,
    meanings: &Meanings,
    defined: &HashMap<usize, String>,
    out: &mut ParsedFile,
) {
    // A method is never meant by a bare name.
    let mut here: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut kinds: HashMap<&str, &str> = HashMap::new();
    for s in out
        .symbols
        .iter()
        .filter(|s| s.kind != kind::METHOD && s.kind != kind::MODULE)
    {
        kinds.insert(&s.id, &s.kind);
        let ids = here.entry(s.name.as_str()).or_default();
        if !ids.contains(&s.id.as_str()) {
            ids.push(&s.id);
        }
    }
    // `import a.b` binds `a`.
    let imported: HashSet<&str> = out
        .imports
        .iter()
        .map(|i| i.alias.split('.').next().unwrap_or(""))
        .collect();
    let mut mentions: Vec<(usize, FactSite)> = Vec::new();
    let mut told = Vec::new();
    for ask in asks {
        let Some(meaning) = meanings.found.get(&ask.at) else {
            continue;
        };
        let name = ask.name.as_str();
        let ids = here.get(name).map(Vec::as_slice).unwrap_or_default();
        let known = !ids.is_empty() || imported.contains(name);
        let symbol = match meaning {
            Meaning::Symbol(node) => defined.get(node).map(String::as_str),
            _ => None,
        };
        // Whether more than a variable can be meant: something that the file
        // defines or imports.
        let names_something = match meaning {
            Meaning::Symbol(_) => symbol.is_some(),
            Meaning::Import => imported.contains(name),
            Meaning::Several => known,
            Meaning::Taken | Meaning::Value | Meaning::Unbound => false,
        };
        let called = matches!(ask.used, Use::Called);
        match ask.used {
            Use::Called | Use::Receiver { .. } => {}
            // The object that stands for a table is a variable, and no symbol.
            // One of another file is known by its import.
            Use::Mentioned { said, place } if said.kind == fact::DB_READ || said.kind == fact::DB_WRITE => {
                if *meaning != Meaning::Import {
                    continue;
                }
                mentions.push((place, said));
            }
            // A name that nothing in the file binds can come from a star import.
            Use::Mentioned { said, place } if names_something || *meaning == Meaning::Unbound => {
                mentions.push((place, said));
            }
            Use::Mentioned { .. } => continue,
            Use::About { facts, written, kind } => {
                let whole = written == name;
                for f in &mut out.facts[facts] {
                    match symbol {
                        Some(id) if whole && kinds.get(id) == Some(&kind) => {
                            let at = (f.line, f.end_line);
                            *f = fact_site(path, id, &f.kind, &f.key, &f.detail, at, f.literal);
                        }
                        Some(_) if whole => {}
                        _ if names_something && takes_a_target(&f.kind) => {
                            *f = fact_about(&written, std::mem::take(f));
                        }
                        _ => {}
                    }
                }
                if !names_something {
                    continue;
                }
            }
        }
        let detail = match meaning {
            Meaning::Symbol(_) => match symbol {
                Some(id) if ids == [id] && !imported.contains(name) => continue,
                Some(id) => id,
                // A function that is no symbol of its own (`run(function walk() {})`).
                None => bound::VALUE,
            },
            Meaning::Import | Meaning::Taken if ids.is_empty() => continue,
            Meaning::Import | Meaning::Taken => bound::IMPORT,
            Meaning::Value if known || called => bound::VALUE,
            Meaning::Several if known => bound::SEVERAL,
            Meaning::Unbound if known => bound::NONE,
            Meaning::Value | Meaning::Several | Meaning::Unbound => continue,
        };
        told.push(fact_site(
            path,
            &ask.owner,
            fact::BOUND,
            name,
            detail,
            (ask.line, ask.line),
            true,
        ));
    }
    let mut mentions = mentions.into_iter().peekable();
    let mut facts = Vec::with_capacity(out.facts.len() + mentions.len() + told.len());
    for (i, f) in std::mem::take(&mut out.facts).into_iter().enumerate() {
        while let Some((_, said)) = mentions.next_if(|(place, _)| *place <= i) {
            facts.push(said);
        }
        facts.push(f);
    }
    facts.extend(mentions.map(|(_, said)| said));
    facts.extend(told);
    out.facts = facts;
}

/// Facts that can name the symbol they are about (see `FactSite::target`).
fn takes_a_target(kind: &str) -> bool {
    kind == fact::API_EXPOSE || kind == fact::TABLE_MODEL
}
