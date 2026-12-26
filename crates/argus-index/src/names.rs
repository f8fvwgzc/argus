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
pub(crate) mod rust_uses;
pub(crate) mod script;
mod types;

use crate::facts::{fact_about, fact_site};
use crate::markup::Notes;
use argus_core::{at_top, bound, fact, kind, FactSite, ImportSite, ParsedFile};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use tree_sitter::Node;
use types::{Event, Events, FileTypes, Reader, Type, Types};

/// Deepest syntax nesting that is followed, as in the extractors.
const MAX_DEPTH: usize = 400;

/// Names of names at the top of a file that are followed, which also ends a circle of them.
const MOST_NAMES: usize = 16;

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
    /// A parameter that is a function of the language ([`bound::OF_PROMISE`]).
    OfPromise,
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
        matches!(self, Bound::Given(_) | Bound::Value | Bound::OfPromise)
    }

    /// What other code of the file can replace by assigning to the name.
    fn node(self) -> Option<Node<'t>> {
        match self {
            Bound::Function(node) | Bound::Class(node) | Bound::Import(node, _) => Some(node),
            Bound::Given(given) => Some(given.name),
            Bound::Value | Bound::OfPromise | Bound::Several => None,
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
            (Given(_) | Value | OfPromise, Given(_) | Value | OfPromise) => Value,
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
        let written = name.utf8_text(src).unwrap_or("");
        Ask::for_place(name.start_byte(), written, owner, line, used)
    }

    /// For the `name` that stands at the byte `at`.
    pub fn for_place(at: usize, name: &str, owner: &str, line: i64, used: Use) -> Ask {
        Ask {
            at,
            name: name.to_string(),
            owner: owner.to_string(),
            line,
            used,
        }
    }

    /// The fact that is written down when the name can stand for a symbol.
    pub fn said(&self) -> Option<&FactSite> {
        match &self.used {
            Use::Mentioned { said, .. } => Some(said),
            _ => None,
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
    /// The function or class whose body this is, by its node, in Python.
    of: Option<usize>,
    /// The only names that code in it sees of the scopes around it.
    sees: Option<HashSet<&'s str>>,
    /// The imports of the scope that bind one of [`Scopes::several_imports`]. Few scopes have
    /// one, and each block of a deep file has a frame.
    imports: Option<Box<Imported<'s>>>,
}

/// Names, and the imports that bind them: `from shop.things import load`. In Python.
type Imported<'s> = HashMap<&'s str, BTreeSet<String>>;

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
    /// A value that the markup of a component gives its name ([`bound::IN_MARKUP`]).
    InMarkup,
    /// See [`bound::OF_PROMISE`].
    OfPromise,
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
    /// The names of variables that have a symbol, by their nodes.
    constants: HashSet<usize>,
    /// The names that the file imports in more than one way: a function can have another
    /// `load` than the next one.
    several_imports: Imported<'s>,
    /// The imports that bind a name that was asked for, where the file has others of it, by
    /// its byte offset.
    imported_by: HashMap<usize, String>,
    /// What the walk learns of types, when it is told how the language writes them.
    types: Types<'s>,
    /// The classes that are named as types, in Python.
    type_uses: Vec<TypeUse>,
    top: Top,
    /// What the file says besides its text when it has markup.
    notes: Option<&'s Notes>,
    /// How many scopes are around the markup of a component, while the walk is in it.
    around_markup: Option<usize>,
    /// The function that a `new Promise(...)` is made with, by its node, once the walk is there.
    makes_promise: Option<usize>,
    scopes: usize,
    depth: usize,
}

/// A class that is named where a type is written.
struct TypeUse {
    /// The node of the function or class that writes it; none for the module.
    owner: Option<usize>,
    /// As the file names it from its top: `Order`, `models.Order`, `Order.Line`.
    written: String,
    lines: (i64, i64),
    /// The node that binds the name.
    rests_on: Option<usize>,
}

/// Facts of Python that name a type have the import that binds its name as their target,
/// where the file has several of that name. It is told like for every use of the name.
fn with_imports(path: &str, mut facts: Vec<FactSite>) -> Vec<FactSite> {
    let is_import = |f: &&mut FactSite| f.target.starts_with("from ") || f.target.starts_with("import ");
    let mut told = Vec::new();
    for f in facts.iter_mut().filter(is_import) {
        let import = std::mem::take(&mut f.target);
        let in_key = matches!(f.kind.as_str(), fact::RETURNS | fact::REFERENCE);
        let written = if in_key { &f.key } else { &f.detail };
        let name = written.split(['.', '(']).next().unwrap_or(written);
        let at = (f.line, f.line);
        let said = fact_site(path, &f.symbol_id, fact::BOUND, name, bound::IMPORT, at, true);
        told.push(fact_about(&import, said));
    }
    facts.extend(told);
    facts
}

/// The names at the top of a file, which other files can take from there.
#[derive(Default)]
struct Top {
    names: BTreeMap<String, TopName>,
}

/// What such a name is (see [`at_top`]).
enum TopName {
    /// A symbol or an import, which is told as such.
    Said,
    /// Another name of something, as it is written, with the nodes that this rests on.
    Also {
        written: String,
        line: i64,
        rests_on: Vec<usize>,
    },
    /// The name for other files of what the file itself calls `local`.
    HandedOut {
        local: String,
        line: i64,
    },
    Value,
    Several,
}

impl Top {
    /// A name that code of the file replaces later is only a variable.
    fn without(mut self, replaced: &HashSet<usize>) -> Top {
        for what in self.names.values_mut() {
            let is_replaced = match what {
                TopName::Also { rests_on, .. } => rests_on.iter().any(|n| replaced.contains(n)),
                _ => false,
            };
            if is_replaced {
                *what = TopName::Value;
            }
        }
        self
    }

    fn is_other_name(&self, name: &str) -> bool {
        matches!(self.names.get(name), Some(TopName::Also { .. }))
    }

    /// The name that a second name, and a second name of that one, is of.
    fn meant<'n>(&'n self, mut name: &'n str) -> &'n str {
        for _ in 0..MOST_NAMES {
            match self.names.get(name) {
                Some(TopName::Also { written, .. }) => name = written,
                _ => break,
            }
        }
        name
    }
}

/// What the walk found, by the byte offset of each name that was asked for.
pub(crate) struct Meanings {
    found: HashMap<usize, Meaning>,
    /// For a name that the file imports in more than one way, the imports that bind it there.
    imported_by: HashMap<usize, String>,
    types: FileTypes,
    type_uses: Vec<TypeUse>,
    top: Top,
}

impl Meanings {
    /// Whether nothing in the file binds the name that is asked for.
    pub fn is_unbound(&self, ask: &Ask) -> bool {
        self.found.get(&ask.at) == Some(&Meaning::Unbound)
    }

    /// The facts about types. `defined` gives the symbol recorded for a definition node.
    pub fn type_facts(&self, path: &str, asks: &[Ask], defined: &HashMap<usize, String>) -> Vec<FactSite> {
        with_imports(path, self.types.facts(path, asks, defined))
    }

    /// The classes that are named as types: one fact for each class and each symbol that
    /// names it. What is written at the top of the file is of the module.
    pub fn type_uses(&self, path: &str, module_id: &str, defined: &HashMap<usize, String>) -> Vec<FactSite> {
        let mut seen = HashSet::new();
        let owned = self.type_uses.iter().filter_map(|used| match used.owner {
            Some(node) => Some((defined.get(&node)?.as_str(), used)),
            None => Some((module_id, used)),
        });
        let uses = owned
            .filter(|(owner, used)| seen.insert((*owner, used.written.as_str())))
            .map(|(owner, used)| {
                let (name, target) = self.types.without_import(&used.written);
                FactSite {
                    target,
                    ..fact_site(path, owner, fact::REFERENCE, &name, fact::AS_TYPE, used.lines, true)
                }
            })
            .collect();
        with_imports(path, uses)
    }

    /// What the file says of the names at its top besides its symbols and `imports`: the
    /// [`fact::AT_TOP`] of its module symbol. `lazy` are the names that it imports when they
    /// are asked for.
    pub fn top_facts(
        &self,
        path: &str,
        module_id: &str,
        imports: &[ImportSite],
        lazy: &HashSet<String>,
    ) -> Vec<FactSite> {
        let is_package = path == "__init__.py" || path.ends_with("/__init__.py");
        // `import a.b` binds `a`.
        let imported = imports.iter().map(|i| i.alias.split('.').next().unwrap_or(""));
        let imported: BTreeSet<&str> = imported.filter(|name| !name.is_empty()).collect();
        let said = |name: &str, detail: &str, line: i64| {
            fact_site(path, module_id, fact::AT_TOP, name, detail, (line, line), true)
        };
        let mut facts = Vec::new();
        for (name, what) in &self.top.names {
            match what {
                TopName::Also { written, line, .. } => facts.push(fact_about(written, said(name, at_top::ALSO, *line))),
                TopName::HandedOut { local, line } => {
                    facts.push(fact_about(local, said(name, at_top::HANDED_OUT, *line)));
                }
                TopName::Several => facts.push(said(name, at_top::SEVERAL, 1)),
                TopName::Value if imported.contains(name.as_str()) || (is_package && !is_special(name)) => {
                    facts.push(said(name, at_top::VALUE, 1));
                }
                TopName::Value | TopName::Said => {}
            }
        }
        if is_package {
            let is_bound = |name: &str| self.top.names.contains_key(name) || lazy.contains(name);
            let inside = imported.into_iter().filter(|name| !is_bound(name));
            facts.extend(inside.map(|name| said(name, at_top::INSIDE, 1)));
        }
        facts
    }
}

/// `__all__` and `__version__`: no module is called so.
fn is_special(name: &str) -> bool {
    name.starts_with("__") && name.ends_with("__")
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
            constants: HashSet::new(),
            several_imports: HashMap::new(),
            imported_by: HashMap::new(),
            types: Types::default(),
            type_uses: Vec::new(),
            top: Top::default(),
            notes: None,
            around_markup: None,
            makes_promise: None,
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
        for i in (0..frames.min(self.frames.len())).rev() {
            let frame = &self.frames[i];
            let hidden = frame.class && i + 1 < frames;
            if let Some(bound) = frame.names.get(name).filter(|_| !hidden) {
                return Some((i, *bound));
            }
            if frame.sees.as_ref().is_some_and(|names| !names.contains(name)) {
                break;
            }
        }
        None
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
            Some(Bound::Function(node) | Bound::Class(node)) if self.is_in_markup(node) => Meaning::InMarkup,
            Some(Bound::Function(node) | Bound::Class(node)) => Meaning::Symbol(node.id()),
            // The resolver knows an import by the name it binds.
            Some(Bound::Import(_, local)) if local == name => Meaning::Import,
            _ => match self.lookup(name, self.frames.len()) {
                Some((_, Bound::Given(given))) if self.constants.contains(&given.name.id()) => {
                    Meaning::Symbol(given.name.id())
                }
                Some((_, Bound::Given(Given { taken: true, .. }))) => Meaning::Taken,
                Some((_, Bound::Several)) => Meaning::Several,
                Some((_, Bound::OfPromise)) => Meaning::OfPromise,
                Some((scope, _)) if self.around_markup.is_some_and(|around| scope >= around) => Meaning::InMarkup,
                Some(_) => Meaning::Value,
                None => Meaning::Unbound,
            },
        };
        let imports = self.own_imports(name, self.frames.len());
        if let Some(imports) = imports.filter(|_| meaning == Meaning::Import) {
            self.imported_by.insert(at, imports);
        }
        self.found.insert(at, (meaning, trail));
        if !matches!(meaning, Meaning::Import | Meaning::Several | Meaning::Unbound) {
            if let Some((scope, bound)) = self.lookup(name, self.frames.len()).filter(|(_, b)| b.is_variable()) {
                self.note_type(scope, name, at);
                match bound {
                    Bound::Given(given) => self.note_called(scope, name, at, Some(given.name)),
                    // A parameter can hold a method, or an object that is called.
                    _ if self.types.calls_objects => self.note_called(scope, name, at, None),
                    _ => {}
                }
            }
        }
    }

    /// Begins a scope. Its frame is made here, so that it takes no room in a function that
    /// goes from block to block.
    fn open(&mut self) {
        self.frames.push(Frame::default());
    }

    /// The imports that bind `name` in the innermost of the `frames` that binds it, one on a
    /// line, when the file has several of that name.
    fn own_imports(&self, name: &str, frames: usize) -> Option<String> {
        self.several_imports.get(name)?;
        let (scope, _) = self.lookup(name, frames)?;
        let own = self.frames[scope].imports.as_ref()?.get(name)?;
        Some(own.iter().map(String::as_str).collect::<Vec<_>>().join("\n"))
    }

    /// Whether a function stands in the markup of a component, where none is a symbol:
    /// `{#snippet row(note)}` of Svelte.
    fn is_in_markup(&self, function: Node) -> bool {
        self.notes
            .is_some_and(|notes| notes.script(function.start_byte()).is_none())
    }

    /// Adds one more scope, up to its [`Scopes::leave`]. What calls itself for every level of
    /// the tree uses these two, so that nothing of a scope lies on the stack of the thread
    /// while the walk goes deeper.
    fn enter(&mut self, mut frame: Frame<'s, 't>) {
        self.scopes += 1;
        frame.number = self.scopes;
        self.frames.push(frame);
    }

    fn leave(&mut self) {
        self.frames.pop();
    }

    /// Runs `inside` with one more scope.
    fn within(&mut self, frame: Frame<'s, 't>, inside: impl FnOnce(&mut Self)) {
        self.enter(frame);
        inside(self);
        self.leave();
    }

    /// Runs `inside` one level deeper in the tree; nothing below [`MAX_DEPTH`].
    fn deeper(&mut self, inside: impl FnOnce(&mut Self)) {
        if self.depth < MAX_DEPTH {
            self.depth += 1;
            inside(self);
            self.depth -= 1;
        } else {
            // There can be another `return` in what is not read.
            self.types.gives(Type::Unknown, true);
        }
    }

    /// The meanings, when every assignment of the file has been seen: a function
    /// that is replaced somewhere is not surely the one that is called.
    fn finish(self) -> Meanings {
        let (replaced, mut types) = (self.replaced, self.types);
        let settle = |(at, (meaning, trail)): (usize, (Meaning, Vec<usize>))| match meaning {
            Meaning::Symbol(_) | Meaning::Import if trail.iter().any(|n| replaced.contains(n)) => {
                (at, Meaning::Several)
            }
            _ => (at, meaning),
        };
        let found = self.found.into_iter().map(settle).collect();
        let mut type_uses = self.type_uses;
        type_uses.retain(|used| !used.rests_on.is_some_and(|n| replaced.contains(&n)));
        let top = self.top.without(&replaced);
        types.assigned.extend(replaced);
        Meanings {
            found,
            imported_by: self.imported_by,
            types: types.finish(),
            type_uses,
            top,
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
    /// See [`Frame::imports`].
    imports: Option<Box<Imported<'s>>>,
}

impl<'s, 't> Bindings<'s, 't> {
    fn add(&mut self, name: &'s str, bound: Bound<'s, 't>) {
        self.all.push((name, bound));
    }

    /// The scope that binds all of it.
    fn frame(mut self) -> Frame<'s, 't> {
        let events = Events::of_scope(std::mem::take(&mut self.events));
        let types = std::mem::take(&mut self.types).into_iter().collect();
        let imports = self.imports.take();
        Frame {
            names: self.settle(),
            events,
            types,
            imports,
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
    let imports: HashSet<&str> = out
        .imports
        .iter()
        .map(|i| i.alias.split('.').next().unwrap_or(""))
        .collect();
    // `run = tasks.run` at the top of a file is as good as an import.
    let is_imported = |name: &str| imports.contains(name) || meanings.top.is_other_name(name);
    let mut mentions: Vec<(usize, FactSite)> = Vec::new();
    let mut told = Vec::new();
    for ask in asks {
        let Some(meaning) = meanings.found.get(&ask.at) else {
            continue;
        };
        let name = ask.name.as_str();
        let imported_by = meanings
            .imported_by
            .get(&ask.at)
            .filter(|_| *meaning == Meaning::Import);
        let ids = here.get(name).map(Vec::as_slice).unwrap_or_default();
        let known = !ids.is_empty() || is_imported(name);
        let symbol = match meaning {
            Meaning::Symbol(node) => defined.get(node).map(String::as_str),
            _ => None,
        };
        // Whether more than a variable can be meant: something that the file
        // defines or imports.
        let names_something = match meaning {
            Meaning::Symbol(_) => symbol.is_some(),
            Meaning::Import => is_imported(name),
            Meaning::Several => known,
            Meaning::Taken | Meaning::Value | Meaning::InMarkup | Meaning::OfPromise | Meaning::Unbound => false,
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
            // A name that nothing in the file binds can come from a star import. One that
            // is only read is most often known everywhere (`window`).
            Use::Mentioned { said, place }
                if names_something || (*meaning == Meaning::Unbound && said.detail != fact::AS_VALUE) =>
            {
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
                Some(id) if ids == [id] && !is_imported(name) => continue,
                Some(id) => id,
                // A function that is no symbol of its own (`run(function walk() {})`).
                None => bound::VALUE,
            },
            Meaning::Import | Meaning::Taken if ids.is_empty() && imported_by.is_none() => continue,
            Meaning::Import | Meaning::Taken => bound::IMPORT,
            Meaning::Value | Meaning::InMarkup | Meaning::OfPromise if known || called => bound::VALUE,
            Meaning::Several if known => bound::SEVERAL,
            Meaning::Unbound if known => bound::NONE,
            Meaning::Value | Meaning::InMarkup | Meaning::OfPromise | Meaning::Several | Meaning::Unbound => continue,
        };
        let said = fact_site(path, &ask.owner, fact::BOUND, name, detail, (ask.line, ask.line), true);
        told.push(match (meaning, imported_by) {
            (Meaning::InMarkup, _) => fact_about(bound::IN_MARKUP, said),
            (Meaning::OfPromise, _) => fact_about(bound::OF_PROMISE, said),
            (_, Some(imports)) => fact_about(imports, said),
            _ => said,
        });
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
