//! The types that a file of Java or Kotlin writes, for the calls that are made on
//! a value.
//!
//! `mapper.find(1)` is a call of the `find` of one class, though five of them have
//! one, when the field says `OwnerMapper mapper`. A walk over the syntax tree keeps
//! what each scope says about its names and notes, for the calls that
//! [`crate::generic`] found, the type of the first name of the receiver
//! ([`fact::TYPED`]). What other files can ask for is noted too: the types of
//! fields ([`fact::FIELD`]) and of results ([`fact::RETURNS`]).
//!
//! Nothing is followed here: a type is given as it is written, and the result of a
//! call as the call (`OwnerMapper.find()`). A name whose type is not written hides
//! the ones around it all the same.

mod java;
mod kotlin;

use crate::facts::fact_site;
use argus_core::{bound, fact, kind, lang, FactSite, ParsedFile, SymbolRec};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Language, Node, Parser};

/// Deepest syntax nesting that is followed. Half of what the extractors follow,
/// because a step of this walk needs more of the small stack of a worker.
const MAX_DEPTH: usize = 200;

/// A receiver that is longer is cut by the extractor, and cannot be followed.
const LONGEST: usize = 80;

/// More steps than a receiver of that length has.
const MAX_STEPS: usize = 12;

/// A type or a condition with more letters is nested deeper than any that is
/// written by hand.
const TOO_LONG: usize = 400;

/// Types that no class of a repository stands for: numbers, text, anything.
const PLAIN: &[&str] = &[
    "Any",
    "BigDecimal",
    "BigInteger",
    "Boolean",
    "Byte",
    "Char",
    "CharSequence",
    "Character",
    "Double",
    "Float",
    "Int",
    "Integer",
    "Long",
    "Nothing",
    "Number",
    "Object",
    "Short",
    "String",
    "StringBuffer",
    "StringBuilder",
    "UInt",
    "ULong",
    "Unit",
    "Void",
];

/// What holds many of something, and a loop over it gives one. `[]` is an array.
const LISTS: &[&str] = &[
    "Array",
    "ArrayDeque",
    "ArrayList",
    "BlockingQueue",
    "Collection",
    "CopyOnWriteArrayList",
    "Deque",
    "HashSet",
    "Iterable",
    "Iterator",
    "LinkedHashSet",
    "LinkedList",
    "List",
    "MutableCollection",
    "MutableIterable",
    "MutableList",
    "MutableSet",
    "PriorityQueue",
    "Queue",
    "Sequence",
    "Set",
    "SortedSet",
    "Stack",
    "Stream",
    "TreeSet",
    "Vector",
    "[]",
];

const MAPS: &[&str] = &[
    "ConcurrentHashMap",
    "ConcurrentMap",
    "EnumMap",
    "HashMap",
    "LinkedHashMap",
    "Map",
    "MutableMap",
    "NavigableMap",
    "SortedMap",
    "TreeMap",
];

/// Whether every file of Java or Kotlin has a type of that name, as long as it says
/// nothing else of it: `String`, `List`.
pub(crate) fn is_of_language(name: &str) -> bool {
    [PLAIN, LISTS, MAPS].iter().any(|names| names.contains(&name))
}

/// What a function returns one thing in, and its caller takes off at once.
const WRAPPERS: &[&str] = &[
    "CompletableFuture",
    "CompletionStage",
    "Deferred",
    "Future",
    "Mono",
    "Optional",
    "Result",
    "Uni",
];

/// What gives a list of the same things.
const SAME_THINGS: &[&str] = &[
    "asSequence",
    "distinct",
    "drop",
    "dropLast",
    "filter",
    "filterNot",
    "filterNotNull",
    "iterator",
    "limit",
    "onEach",
    "parallelStream",
    "peek",
    "reversed",
    "skip",
    "sorted",
    "sortedBy",
    "sortedByDescending",
    "stream",
    "take",
    "takeWhile",
    "toList",
    "toMutableList",
    "toSet",
    "values",
];

/// What gives one of the things in a list, an `Optional` or a map.
const ONE_THING: &[&str] = &[
    "elementAt",
    "find",
    "first",
    "firstOrNull",
    "get",
    "getFirst",
    "getLast",
    "getOrNull",
    "getValue",
    "last",
    "lastOrNull",
    "next",
    "orElseThrow",
    "peek",
    "poll",
    "pop",
    "random",
    "single",
    "singleOrNull",
];

/// What calls its lambda with one of the things in a list or an `Optional`.
const GIVES_THINGS: &[&str] = &[
    "all",
    "allMatch",
    "any",
    "anyMatch",
    "associateBy",
    "associateWith",
    "count",
    "distinctBy",
    "filter",
    "filterNot",
    "find",
    "first",
    "firstOrNull",
    "flatMap",
    "forEach",
    "groupBy",
    "ifPresent",
    "indexOfFirst",
    "last",
    "lastOrNull",
    "map",
    "mapNotNull",
    "mapToInt",
    "mapToLong",
    "maxByOrNull",
    "minByOrNull",
    "none",
    "noneMatch",
    "onEach",
    "partition",
    "peek",
    "removeAll",
    "removeIf",
    "single",
    "singleOrNull",
    "sortedBy",
    "sortedByDescending",
    "sumOf",
    "takeWhile",
];

/// What the source says the type of a value is.
#[derive(Debug, Clone, Default, PartialEq)]
struct Type {
    /// As it is written (`OwnerMapper`, `shop.Owner`), or `find()` for the result of
    /// a call. "" when nothing is written.
    name: String,
    /// Its type arguments.
    args: Vec<Type>,
}

impl Type {
    fn named(name: impl Into<String>) -> Type {
        Type {
            name: name.into(),
            args: Vec::new(),
        }
    }

    fn is(&self, names: &[&str]) -> bool {
        let last = self.name.rsplit('.').next().unwrap_or(&self.name);
        names.contains(&last)
    }

    /// As a fact has it. "" for a type that no class of a repository is.
    fn noted(&self) -> &str {
        match self.is(PLAIN) || self.is(LISTS) || self.is(MAPS) || self.is(WRAPPERS) {
            true => "",
            false => &self.name,
        }
    }

    /// One of the things it holds.
    fn one(&self) -> Type {
        let of = match self.is(MAPS) {
            true => self.args.get(1),
            false if self.is(LISTS) || self.name == "Optional" => self.args.first(),
            false => None,
        };
        of.cloned().unwrap_or_default()
    }

    /// What `name()` gives on a value of this type, when it holds things.
    fn of_call(&self, name: &str) -> Option<Type> {
        let one = self.one();
        if one == Type::default() {
            return None;
        }
        if ONE_THING.contains(&name) && !(name == "peek" && self.name == "Stream") {
            return Some(one);
        }
        let same = SAME_THINGS.contains(&name) && (!self.is(MAPS) || name == "values");
        same.then(|| Type {
            name: "List".to_string(),
            args: vec![one],
        })
    }

    /// What `name { ... }` gives to its lambda.
    fn to_lambda(&self, name: &str) -> Type {
        match GIVES_THINGS.contains(&name) && !self.is(MAPS) {
            true => self.one(),
            false => Type::default(),
        }
    }
}

/// What a name stands for.
enum Known<'s> {
    Type(&'s Type),
    /// Something around the code may have it, and which is not known.
    Hidden,
    /// No scope of the file has it.
    No,
}

#[derive(Default)]
struct Frame<'a> {
    names: HashMap<&'a str, Type>,
    /// These are the members of a class or of the file, and not its variables.
    has_members: bool,
    /// The code has a `this` of its own here, whose members come before those
    /// around it: `owner` in `pet.apply { owner }` can be the one of the pet. A
    /// variable comes before both.
    has_own_this: bool,
}

/// What the names stand for at one place of the file, innermost scope last.
#[derive(Default)]
struct Scopes<'a> {
    frames: Vec<Frame<'a>>,
}

impl<'a> Scopes<'a> {
    fn open(&mut self) {
        self.frames.push(Frame::default());
    }

    fn open_members(&mut self) {
        self.frames.push(Frame {
            has_members: true,
            ..Frame::default()
        });
    }

    fn open_with_own_this(&mut self) {
        self.frames.push(Frame {
            has_own_this: true,
            ..Frame::default()
        });
    }

    fn close(&mut self) {
        self.frames.pop();
    }

    /// From here on the name stands for this.
    fn bind(&mut self, name: &'a str, ty: Type) {
        if let Some(frame) = self.frames.last_mut() {
            frame.names.insert(name, ty);
        }
    }

    fn is_in_own_this(&self) -> bool {
        self.frames.iter().any(|frame| frame.has_own_this)
    }

    fn find(&self, name: &str) -> Known<'_> {
        let mut in_own_this = false;
        for frame in self.frames.iter().rev() {
            if frame.has_members && in_own_this {
                return Known::Hidden;
            }
            if let Some(ty) = frame.names.get(name) {
                return Known::Type(ty);
            }
            in_own_this |= frame.has_own_this;
        }
        match in_own_this {
            true => Known::Hidden,
            false => Known::No,
        }
    }
}

/// A class the walk is in.
#[derive(Clone, Copy)]
struct Class<'a> {
    /// "" for an anonymous one.
    name: &'a str,
    symbol: Option<&'a SymbolRec>,
}

/// The file, and the symbols its facts belong to.
struct Source<'a> {
    path: &'a str,
    text: &'a str,
    /// By name and first line. A constructor can have the name and the line of its
    /// class.
    classes: HashMap<(&'a str, i64), &'a SymbolRec>,
    by_qualified_name: HashMap<&'a str, &'a SymbolRec>,
    /// The names that a receiver of the file has behind a point: `mapper` of
    /// `this.mapper`.
    asked: HashSet<&'a str>,
}

impl<'a> Source<'a> {
    fn new(path: &'a str, text: &'a str, parsed: &'a ParsedFile) -> Source<'a> {
        let receivers = parsed.calls.iter().map(|c| c.receiver.as_str());
        let names = |r: &'a str| r.split(|c: char| !c.is_alphanumeric() && c != '_').skip(1);
        Source {
            path,
            text,
            classes: parsed
                .symbols
                .iter()
                .filter(|s| s.kind != kind::METHOD && s.kind != kind::FUNCTION)
                .map(|s| ((s.name.as_str(), s.start_line), s))
                .collect(),
            by_qualified_name: parsed.symbols.iter().map(|s| (s.qualified_name.as_str(), s)).collect(),
            asked: receivers.flat_map(names).collect(),
        }
    }

    fn text(&self, node: Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or("")
    }

    fn named(&self, node: Node<'a>) -> &'a str {
        node.child_by_field_name("name").map_or("", |n| self.text(n))
    }

    fn class(&self, node: Node<'a>) -> Class<'a> {
        let name = self.named(node);
        Class {
            name,
            symbol: self.classes.get(&(name, line_of(node))).copied(),
        }
    }
}

/// What a walk over one file found.
#[derive(Default)]
struct Found<'a> {
    /// The type of the first name of the receivers on a line. "" when it is not
    /// written, or when the line uses the name for two things.
    typed: HashMap<(&'a str, i64), String>,
    fields: Vec<FactSite>,
    /// What each function returns, and what that is in. Overloads are one symbol,
    /// so that nothing is known when they return different things.
    returns: HashMap<&'a str, (Type, i64)>,
    /// The names and lines where a lambda's own `this` may have the name: what
    /// `data` of `holder.apply { data.load() }` is, is not the property of the class.
    hidden: HashSet<(&'a str, i64)>,
    /// The lines where `this` is the value a lambda is run on.
    other_this: HashSet<i64>,
}

/// What both languages keep during the walk.
struct Reader<'a> {
    src: Source<'a>,
    scopes: Scopes<'a>,
    /// The type parameters of the classes and functions around, each with the type
    /// it is bound to.
    generics: Vec<HashMap<&'a str, Type>>,
    classes: Vec<Class<'a>>,
    found: Found<'a>,
    depth: usize,
    /// What the next lambda is called with.
    given: Option<Type>,
    /// The next lambda is run on a value that is its `this`.
    has_own_this: bool,
    /// What the constructors of the classes around take, beside their properties.
    given_to_constructor: Vec<Vec<(&'a str, Type)>>,
}

impl<'a> Reader<'a> {
    /// The type a simple name stands for: a type parameter hides a class.
    fn type_named(&self, name: &str) -> Type {
        let parameter = self.generics.iter().rev().find_map(|g| g.get(name));
        parameter.cloned().unwrap_or_else(|| Type::named(name))
    }

    /// A name that a member is called on, at the line of this call.
    fn called_on(&mut self, name: Node<'a>, line: i64) {
        let name = self.src.text(name);
        let ty = match self.scopes.find(name) {
            Known::Type(ty) => ty.noted(),
            Known::Hidden => {
                self.found.hidden.insert((name, line));
                ""
            }
            Known::No => return,
        };
        let known = self.found.typed.entry((name, line)).or_insert_with(|| ty.to_string());
        if known != ty {
            known.clear();
        }
    }

    /// The type of a field, when something can ask for it: another file, or a
    /// receiver of this one (`this.mapper`).
    fn field(&mut self, name: &'a str, ty: &Type, line: i64, is_private: bool) {
        let Some(class) = self.classes.last().and_then(|c| c.symbol) else {
            return;
        };
        if ty.noted().is_empty() || (is_private && !self.src.asked.contains(name)) {
            return;
        }
        self.found.fields.push(fact_site(
            self.src.path,
            &class.id,
            fact::FIELD,
            name,
            ty.noted(),
            (line, line),
            true,
        ));
    }

    /// What the function `name` of the class the walk is in returns.
    fn result(&mut self, name: &str, ty: Type, line: i64) {
        let owner = match self.classes.last() {
            Some(class) => class.symbol.map(|s| s.qualified_name.as_str()),
            None => self.module(),
        };
        let Some(owner) = owner else { return };
        let Some(symbol) = self.src.by_qualified_name.get(format!("{owner}.{name}").as_str()) else {
            return;
        };
        let known = self
            .found
            .returns
            .entry(&symbol.id)
            .or_insert_with(|| (ty.clone(), line));
        if known.0 != ty {
            known.0 = Type::default();
        }
    }

    fn module(&self) -> Option<&'a str> {
        let mut symbols = self.src.by_qualified_name.values();
        let module = symbols.find(|s| s.kind == kind::MODULE)?;
        Some(&module.qualified_name)
    }

    /// What a variable stands for in a receiver: its type. `None` when that is not
    /// written. A name no scope has is a class, or a field of a base class.
    fn first_of(&self, name: &str) -> Option<String> {
        match self.scopes.find(name) {
            Known::Type(ty) => Some(ty.noted().to_string()).filter(|name| !name.is_empty()),
            Known::Hidden => None,
            Known::No => Some(name.to_string()),
        }
    }

    fn type_of_variable(&self, name: &str) -> Type {
        match self.scopes.find(name) {
            Known::Type(ty) => ty.clone(),
            _ => Type::default(),
        }
    }

    fn this(&self) -> Type {
        Type::named(self.classes.last().map_or("", |c| c.name))
    }
}

/// What a call gives, as a fact has it.
fn result_of(written: Option<String>) -> Type {
    Type::named(written.filter(|w| w.len() < LONGEST).unwrap_or_default())
}

fn is_too_long(written: Node) -> bool {
    written.byte_range().len() > TOO_LONG
}

fn line_of(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

/// The named children of a node, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor);
    found
        .filter(|n| !matches!(n.kind(), "line_comment" | "block_comment"))
        .collect()
}

/// The first child of a kind, signs and keywords too.
fn child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|n| n.kind() == kind);
    found
}

/// The name a receiver starts with, when members are taken from it: `mapper` in
/// `mapper` and `mapper.all()`. What `this` has is asked for as a field, and an
/// element (`owners[0]`) is something else than what the name stands for.
fn first_name(receiver: &str) -> Option<&str> {
    let end = receiver.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$');
    let (name, rest) = receiver.split_at(end.unwrap_or(receiver.len()));
    let is_name = !name.is_empty() && !matches!(name, "self" | "this" | "super");
    let is_used = rest.is_empty() || rest.starts_with(['.', '?', '!']);
    (is_name && is_used).then_some(name)
}

/// `this.data` and `self`, as a call has its receiver.
fn is_this(receiver: &str) -> bool {
    let first = receiver.split(['.', '?', '!']).next().unwrap_or(receiver);
    matches!(first, "this" | "self")
}

fn is_capital(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// Adds the types that the file writes to what was read from it.
pub(crate) fn add(parsed: &mut ParsedFile, path: &str, lang: &str, language: Language, src: &[u8]) {
    if !matches!(lang, lang::JAVA | lang::KOTLIN) {
        return;
    }
    let Ok(text) = std::str::from_utf8(src) else { return };
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return;
    }
    let Some(tree) = crate::within::parse(&mut parser, src) else {
        return;
    };
    let mut reader = Reader {
        src: Source::new(path, text, parsed),
        scopes: Scopes::default(),
        generics: Vec::new(),
        classes: Vec::new(),
        found: Found::default(),
        depth: 0,
        given: None,
        has_own_this: false,
        given_to_constructor: Vec::new(),
    };
    match lang {
        lang::JAVA => java::walk(&mut reader, tree.root_node()),
        _ => kotlin::file(&mut reader, tree.root_node()),
    }
    let found = reader.found;
    let mut facts = found.fields;
    let has_bases = parsed.facts.iter().any(|f| f.kind == fact::INHERITS);
    for call in &parsed.calls {
        if found.other_this.contains(&call.line) && is_this(&call.receiver) {
            let lines = (call.line, call.line);
            facts.push(fact_site(
                path,
                &call.caller_id,
                fact::BOUND,
                "this",
                bound::VALUE,
                lines,
                true,
            ));
        }
        let Some(name) = first_name(&call.receiver) else {
            continue;
        };
        let Some(ty) = found.typed.get(&(name, call.line)) else {
            continue;
        };
        let (kind, detail) = match ty.as_str() {
            // It is not the field of a base class that is called so, nor one of the
            // class when the `this` of a lambda may have it. A class or an object is
            // called by a name that starts with a capital.
            "" if has_bases || (found.hidden.contains(&(name, call.line)) && !is_capital(name)) => {
                (fact::BOUND, bound::VALUE)
            }
            "" => continue,
            ty => (fact::TYPED, ty),
        };
        let lines = (call.line, call.line);
        // Two calls on one name and line give the same fact, which counts once.
        facts.push(fact_site(path, &call.caller_id, kind, name, detail, lines, true));
    }
    for (symbol, (ty, line)) in found.returns {
        let (wrapper, ty) = match ty.is(WRAPPERS) {
            true => (ty.name.as_str(), ty.args.first().cloned().unwrap_or_default()),
            false => ("", ty.clone()),
        };
        if !ty.noted().is_empty() {
            let (key, lines) = (ty.noted(), (line, line));
            facts.push(fact_site(path, symbol, fact::RETURNS, key, wrapper, lines, true));
        }
    }
    facts.sort_by(|a, b| (a.line, &a.kind, &a.id).cmp(&(b.line, &b.kind, &b.id)));
    parsed.facts.extend(facts);
}

#[cfg(test)]
mod tests;
