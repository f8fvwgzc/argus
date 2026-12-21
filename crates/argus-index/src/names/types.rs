//! The types that the source writes: which class `store` is in `store.load()`.
//!
//! The walk over the scopes of a file often meets a variable before it has read
//! what says its type: a field is set in a method further down, a function is
//! defined at the end. So it notes what the type hangs on ([`Type`]), and what that
//! comes to is worked out when the whole file has been read ([`Types::finish`]).
//!
//! Nothing is followed into another file. There the resolver goes on, from the name
//! of a class or from `name()` for what a function returns.

use super::rust::is_of_library;
use super::{Ask, Part, Scopes, This, Use};
use crate::facts::fact_site;
use argus_core::{fact, FactSite};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Where a variable gets its value, and so its type, from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Source<'t> {
    /// `store: Store`
    Written(Node<'t>),
    /// `store = Store()`
    Value(Node<'t>),
    /// `for store in stores`
    Each(Node<'t>),
    /// `with open_store() as store`
    Entered(Node<'t>),
    /// `self`, in a method of the class written at the node with this id.
    Itself(usize),
    /// `let store;`
    Nothing,
    Unknown,
}

/// One place where a name is bound.
#[derive(Debug, Clone, Copy)]
pub(super) struct Event<'s, 't> {
    pub source: Source<'t>,
    /// Which part of the source the name takes; `None` for one that cannot be named.
    pub part: Option<Part<'s>>,
    /// Byte offset of the name.
    pub at: usize,
    /// The body of the loop or the `with` that binds the name: in it, the name
    /// stands for this unless the body binds it again.
    pub reach: Option<(usize, usize)>,
}

/// What is known of the type of a value. The numbers are ids of syntax nodes.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) enum Type<'s> {
    /// Not written, or nothing that a repository can have: a number, a text.
    #[default]
    Unknown,
    /// `None` or `null`, which is in the way of nothing (`store = None`, and later
    /// `store = Store()`).
    Nothing,
    /// An object of the class, the interface or the object type written at this
    /// node. The name is "" for an object type without one.
    Own(usize, &'s str),
    /// An object of a class of this name, which is not in the file.
    Named(String),
    /// What the function or method of this name returns, which is not in the file:
    /// `open_store`, `Store.open`, `Shop.store.open`.
    Returned(String),
    /// A field of a class that is not in the file. No fact can say this, but what a
    /// method of it returns.
    Member(String),
    /// `Promise<Store>`, `list[Store]`: the name of what is around it, and the type in it.
    In(&'s str, Box<Type<'s>>),
    /// A variable, by its number; with the one of its events that holds here.
    Variable(usize, Option<usize>),
    Field(Box<Type<'s>>, &'s str),
    /// What the method of this name returns.
    Result(Box<Type<'s>>, &'s str),
    /// What the function or the method written at this node returns.
    Call(usize),
    /// What a loop goes over.
    Each(Box<Type<'s>>),
    Awaited(Box<Type<'s>>),
    /// What a `with` gives.
    Entered(Box<Type<'s>>),
    /// `a or b`
    OneOf(Vec<Type<'s>>),
    /// `(Store, Cache)`, whose fields are `0` and `1`.
    Tuple(Vec<Type<'s>>),
}

impl<'s> Type<'s> {
    pub fn field(self, name: &'s str) -> Type<'s> {
        Type::Field(Box::new(self), name)
    }

    pub fn result(self, method: &'s str) -> Type<'s> {
        Type::Result(Box::new(self), method)
    }

    /// As a fact has it: `Store`, or `open_store()`.
    fn text(&self) -> Option<String> {
        match self {
            Type::Own(_, name) => Some(name.to_string()),
            Type::Named(name) => Some(name.clone()),
            Type::Returned(name) => Some(format!("{name}()")),
            _ => None,
        }
        .filter(|text| !text.is_empty() && text.len() < MAX_TEXT)
    }

    /// A field that holds a class in something which is opened first: a lock has
    /// methods of its own, so `Mutex<Store>` is no `Store`.
    fn text_of_field(&self) -> Option<String> {
        match self {
            Type::In(name, inner) if HOLDERS.contains(name) => {
                let inner = inner.text_of_field()?;
                Some(format!("{name}<{inner}>"))
            }
            of => of.text(),
        }
    }
}

/// The calls of functions by their nodes.
fn calls<'s>(nodes: &[usize]) -> Vec<Type<'s>> {
    nodes.iter().map(|node| Type::Call(*node)).collect()
}

/// What `lock()` gives: the value, or a `Result` of it, as the library has it.
pub(super) const OPEN: &str = "Guard";

/// Types of Rust that hold one value.
const HOLDERS: &[&str] = &["Option", "Mutex", "RwLock", "RefCell", "OnceLock", "OnceCell"];

/// What `await` takes off.
const LATER: &[&str] = &["Promise", "PromiseLike", "Awaitable", "Coroutine", "Task", "Future"];

/// What a generator is said to return. `with` takes it off one that stands for a
/// context, which is what such a function most often does with a type.
const ITERATORS: &[&str] = &["Iterator", "AsyncIterator", "Generator", "AsyncGenerator"];

const CONTEXTS: &[&str] = &[
    "ContextManager",
    "AsyncContextManager",
    "AbstractContextManager",
    "AbstractAsyncContextManager",
];

/// What a loop goes over, besides [`ITERATORS`].
const LISTS: &[&str] = &[
    "Vec",
    "list",
    "List",
    "Sequence",
    "MutableSequence",
    "Iterable",
    "AsyncIterable",
    "Collection",
    "set",
    "Set",
    "frozenset",
    "FrozenSet",
    "AbstractSet",
    "MutableSet",
    "tuple",
    "Tuple",
    "deque",
    "Deque",
    "Array",
    "ReadonlyArray",
    "ReadonlySet",
    "IterableIterator",
    "AsyncIterableIterator",
    "ArrayIterator",
];

pub(super) fn is_later(name: &str) -> bool {
    LATER.contains(&name)
}

pub(super) fn is_iterator(name: &str) -> bool {
    ITERATORS.contains(&name)
}

/// Whether a type of this name holds others that are gone through or taken out, and is
/// of no repository itself.
pub(super) fn holds_others(name: &str) -> bool {
    [LATER, ITERATORS, CONTEXTS, LISTS].iter().any(|l| l.contains(&name))
}

/// A variable that is set in more places than this is not followed.
const MOST_EVENTS: usize = 64;

/// Types inside of types that are followed, and steps taken to say what one type is.
const MAX_INSIDE: usize = 40;
const MAX_STEPS: usize = 400;

/// The resolver reads no longer names.
const MAX_TEXT: usize = 80;

/// The type that a node says, for code in the first scopes.
type ReadType = for<'s, 't> fn(&mut Scopes<'s, 't>, Node<'t>, usize) -> Type<'s>;

/// How a language writes types and values.
pub(super) struct Reader {
    /// The type that is written at a node.
    pub written: ReadType,
    /// The type of the value of an expression.
    pub value: ReadType,
}

/// What a method of the language itself gives (`stores.first()`), by the type it is
/// called on and its name. `None` for any other method.
pub(super) type Methods = for<'a, 's> fn(&'a Type<'s>, &'s str) -> Option<Type<'s>>;

/// A function or a method, and what it is written to return.
struct Returns<'s> {
    node: usize,
    line: i64,
    of: Type<'s>,
    /// `-> Self`: the class that it is called on, which can be one below.
    itself: bool,
    /// It is called in a `with`, which takes the value out of an iterator.
    is_context: bool,
}

/// What one scope binds, and where each name gets its type.
#[derive(Default)]
pub(super) struct Events<'s, 't> {
    all: Vec<(&'s str, Event<'s, 't>)>,
    /// The same by name, once one was asked for.
    by_name: Option<HashMap<&'s str, Vec<Event<'s, 't>>>>,
}

impl<'s, 't> Events<'s, 't> {
    pub fn of_scope(all: Vec<(&'s str, Event<'s, 't>)>) -> Self {
        Events { all, by_name: None }
    }

    pub fn of(&mut self, name: &str) -> &[Event<'s, 't>] {
        let all = &mut self.all;
        let by_name = self.by_name.get_or_insert_with(|| {
            let mut by_name: HashMap<&'s str, Vec<Event>> = HashMap::new();
            for (name, event) in all.drain(..) {
                by_name.entry(name).or_default().push(event);
            }
            by_name
        });
        by_name.get(name).map(Vec::as_slice).unwrap_or_default()
    }
}

struct Variable<'s> {
    types: Vec<Type<'s>>,
    /// Where each of them is bound, and how far that reaches.
    places: Vec<(usize, Option<(usize, usize)>)>,
    /// The first type is written and checked: what is assigned later cannot have another.
    settled: bool,
}

#[derive(Default)]
struct Field<'s> {
    line: i64,
    /// What a declaration says, and what is assigned.
    written: Vec<Type<'s>>,
    given: Vec<Type<'s>>,
}

#[derive(Default)]
struct Class<'s> {
    name: &'s str,
    fields: HashMap<&'s str, Field<'s>>,
    /// The nodes of each method: `impl From<A>` and `impl From<B>` both have a `from`.
    methods: HashMap<&'s str, Vec<usize>>,
}

/// The types of one file while it is read.
#[derive(Default)]
pub(super) struct Types<'s> {
    reader: Option<&'static Reader>,
    methods: Option<Methods>,
    /// What stands between a type and a method of it.
    joint: &'static str,
    /// The compiler makes sure that a variable keeps the type it is declared with.
    pub checked: bool,
    /// Byte offsets of the first names of receivers.
    asked: HashSet<usize>,
    found: HashMap<usize, (Type<'s>, Vec<&'s str>)>,
    numbers: HashMap<(usize, &'s str), usize>,
    variables: Vec<Variable<'s>>,
    classes: HashMap<usize, Class<'s>>,
    returns: Vec<Returns<'s>>,
    /// The node of a class, the line, and the trait that is written for it.
    implemented: Vec<(usize, i64, Type<'s>)>,
    inside: usize,
}

impl<'s> Types<'s> {
    pub fn new(reader: &'static Reader, checked: bool, asks: &[Ask]) -> Self {
        let receivers = asks.iter().filter(|a| matches!(a.used, Use::Receiver { typed: true }));
        Types {
            reader: Some(reader),
            joint: ".",
            checked,
            asked: receivers.map(|a| a.at).collect(),
            ..Types::default()
        }
    }

    /// For a language whose own types have methods that are followed.
    pub fn with_methods(methods: Methods) -> Self {
        Types {
            methods: Some(methods),
            joint: "::",
            checked: true,
            ..Types::default()
        }
    }

    /// A type that can be copied without all it is made of.
    pub fn kept(&mut self, of: Type<'s>) -> Type<'s> {
        if matches!(
            of,
            Type::Unknown | Type::Nothing | Type::Own(..) | Type::Named(_) | Type::Variable(..)
        ) {
            return of;
        }
        self.variables.push(Variable {
            types: vec![of],
            places: Vec::new(),
            settled: true,
        });
        Type::Variable(self.variables.len() - 1, None)
    }

    /// An object of the class written at a node.
    pub fn own(&self, class: usize) -> Type<'s> {
        match self.classes.get(&class) {
            Some(c) => Type::Own(class, c.name),
            None => Type::Unknown,
        }
    }

    /// The type of the first name of a receiver, and what is called on it in its
    /// turn: `lock`, `unwrap` and `load` of `store.lock().unwrap().load()`. Nothing
    /// for a language whose values are not in something.
    pub fn found(&mut self, at: usize, of: Type<'s>, then: Vec<&'s str>) {
        self.found.insert(at, (of, then));
    }

    pub fn class(&mut self, node: usize, name: &'s str) {
        self.classes.entry(node).or_default().name = name;
    }

    /// `written` for a declaration, which says more than what is assigned.
    pub fn field(&mut self, class: usize, name: &'s str, line: i64, of: Type<'s>, written: bool) {
        let class = self.classes.entry(class).or_default();
        let field = class.fields.entry(name).or_insert_with(|| Field {
            line,
            ..Field::default()
        });
        if written {
            field.line = line;
            field.written.push(of);
        } else {
            field.given.push(of);
        }
    }

    /// The method `name` of a class is written at `node`.
    pub fn method(&mut self, class: usize, name: &'s str, node: usize) {
        let class = self.classes.entry(class).or_default();
        class.methods.entry(name).or_default().push(node);
    }

    /// The trait `of` is written for the class at `node`.
    pub fn implements(&mut self, node: usize, line: i64, of: Type<'s>) {
        self.implemented.push((node, line, of));
    }

    /// What the function at `node` is written to return.
    pub fn returns(&mut self, node: usize, line: i64, of: Type<'s>, itself: bool, is_context: bool) {
        self.returns.push(Returns {
            node,
            line,
            of,
            itself,
            is_context,
        });
    }

    /// The one type of several, when all that say something say the same.
    fn one(&self, types: &[Type<'s>], settling: &mut Settling) -> Type<'s> {
        let mut one = Type::Nothing;
        for t in types {
            let t = self.settle(t, settling);
            if t == Type::Nothing || t == one {
                continue;
            }
            if one != Type::Nothing || t == Type::Unknown {
                return Type::Unknown;
            }
            one = t;
        }
        one
    }

    /// What a type comes to: a class, what a function of another file returns, or
    /// one of them in something else.
    fn settle(&self, t: &Type<'s>, settling: &mut Settling) -> Type<'s> {
        settling.steps += 1;
        if settling.steps > MAX_STEPS || settling.inside > MAX_INSIDE {
            return Type::Unknown;
        }
        settling.inside += 1;
        let settled = self.settle_one(t, settling);
        settling.inside -= 1;
        settled
    }

    fn settle_one(&self, t: &Type<'s>, settling: &mut Settling) -> Type<'s> {
        match t {
            Type::Unknown | Type::Nothing | Type::Own(..) | Type::Named(_) | Type::Returned(_) | Type::Member(_) => {
                t.clone()
            }
            Type::In(name, inner) => Type::In(name, Box::new(self.settle(inner, settling))),
            Type::Variable(number, only) => {
                // `store = store or Store()` says of `store` what the rest says.
                if settling.variables.contains(number) {
                    return Type::Nothing;
                }
                settling.variables.push(*number);
                let variable = &self.variables[*number];
                let types = match only {
                    Some(i) => &variable.types[*i..*i + 1],
                    None => &variable.types[..],
                };
                let settled = self.one(types, settling);
                settling.variables.pop();
                settled
            }
            Type::Tuple(types) => Type::Tuple(types.iter().map(|t| self.settle(t, settling)).collect()),
            Type::Field(of, name) => match self.settle(of, settling) {
                Type::Tuple(types) => match name.parse().ok().and_then(|i: usize| types.get(i)) {
                    Some(t) => t.clone(),
                    None => Type::Unknown,
                },
                Type::Own(class, _) => match self.classes.get(&class).and_then(|c| c.fields.get(name)) {
                    Some(field) => self.of_field(field, settling),
                    None => Type::Unknown,
                },
                Type::Named(class) => Type::Member(format!("{class}.{name}")),
                Type::Returned(function) => Type::Member(format!("{function}().{name}")),
                Type::Member(field) => Type::Member(format!("{field}.{name}")),
                _ => Type::Unknown,
            },
            Type::Result(of, method) => {
                let of = self.settle(of, settling);
                let own = matches!(&of, Type::Own(class, _) if self.method_of(*class, method).is_some());
                match self.methods.filter(|_| !own).and_then(|given| given(&of, method)) {
                    Some(given) => self.settle(&given, settling),
                    None => self.of_method(of, method, settling),
                }
            }
            Type::Call(function) => match self.returns.binary_search_by_key(function, |r| r.node) {
                Ok(i) => self.settle(&self.returns[i].of, settling),
                Err(_) => Type::Unknown,
            },
            Type::Each(of) => match self.settle(of, settling) {
                Type::In(name, each) if is_iterator(name) || LISTS.contains(&name) => *each,
                _ => Type::Unknown,
            },
            Type::Awaited(of) => match self.settle(of, settling) {
                Type::In(name, inner) if is_later(name) => *inner,
                // Whether it is a promise is written where the function is.
                returned @ (Type::Returned(_) | Type::Member(_)) => returned,
                _ => Type::Unknown,
            },
            Type::Entered(of) => match self.settle(of, settling) {
                Type::In(name, inner) if is_iterator(name) || CONTEXTS.contains(&name) => *inner,
                Type::Own(class, name) => {
                    let enters = ["__enter__", "__aenter__"]
                        .iter()
                        .find_map(|name| self.method_of(class, name));
                    match enters.map(|m| self.one(&calls(m), settling)) {
                        Some(Type::In("Coroutine", entered)) => *entered,
                        Some(entered) => entered,
                        None => Type::Own(class, name),
                    }
                }
                whole @ (Type::Named(_) | Type::Returned(_) | Type::Member(_)) => whole,
                _ => Type::Unknown,
            },
            Type::OneOf(types) => self.one(types, settling),
        }
    }

    fn method_of(&self, class: usize, method: &str) -> Option<&[usize]> {
        let methods = &self.classes.get(&class)?.methods;
        methods.get(method).map(Vec::as_slice)
    }

    /// What a method gives that is called on a value of the type `of`.
    fn of_method(&self, of: Type<'s>, method: &str, settling: &mut Settling) -> Type<'s> {
        match of {
            Type::Own(class, name) => match self.method_of(class, method) {
                Some(nodes) => self.one(&calls(nodes), settling),
                None if name.is_empty() => Type::Unknown,
                None if self.classes.get(&class).is_some_and(|c| c.fields.contains_key(method)) => Type::Unknown,
                // A method of a base, which can be in another file.
                None => Type::Returned(format!("{name}{}{method}", self.joint)),
            },
            Type::Named(of) => Type::Returned(format!("{of}{}{method}", self.joint)),
            Type::Member(of) => Type::Returned(format!("{of}.{method}")),
            Type::Returned(function) => Type::Returned(format!("{function}().{method}")),
            _ => Type::Unknown,
        }
    }

    /// The type that the first name of a receiver has for what is called on it: of
    /// `store.lock().unwrap().load()` it is the one in the lock, since the resolver
    /// goes past what takes it out. Nothing for `store.lock()` itself.
    fn opened(&self, of: &Type<'s>, then: &[&'s str]) -> Type<'s> {
        let mut settling = Settling::default();
        let mut of = self.settle(of, &mut settling);
        let Some(given) = self.methods else { return of };
        let mut then = then.iter().peekable();
        while let Type::In(name, inner) = &of {
            let Some(step) = then.next() else { return Type::Unknown };
            let next = given(&of, step);
            if *name == OPEN && !matches!(next, Some(Type::In(OPEN, _))) {
                return self.settle(inner, &mut settling);
            }
            if then.peek().is_none() {
                return Type::Unknown;
            }
            of = next.map_or(Type::Unknown, |next| self.settle(&next, &mut settling));
        }
        of
    }

    fn of_field(&self, field: &Field<'s>, settling: &mut Settling) -> Type<'s> {
        if field.written.is_empty() {
            return self.one(&field.given, settling);
        }
        let written = self.one(&field.written, settling);
        if self.checked {
            return written;
        }
        // Where no compiler holds a field to its declaration, an object of another
        // class that is put in it is what it holds.
        for given in &field.given {
            let given = self.settle(given, settling);
            if matches!(given, Type::Own(..) | Type::Named(_)) && given.text() != written.text() {
                return Type::Unknown;
            }
        }
        written
    }

    /// What all of it comes to.
    pub fn finish(mut self) -> FileTypes {
        let mut out = FileTypes::default();
        // `Call` looks a function up by its node.
        self.returns.sort_by_key(|r| r.node);
        let mut known: HashMap<(usize, Option<usize>), Option<String>> = HashMap::new();
        for (at, (t, then)) in &self.found {
            let text = match t {
                Type::Variable(number, only) if then.is_empty() => known
                    .entry((*number, *only))
                    .or_insert_with(|| self.opened(t, then).text())
                    .clone(),
                t => self.opened(t, then).text(),
            };
            if let Some(text) = text {
                out.receivers.insert(*at, text);
            }
        }
        for (node, class) in &self.classes {
            for (name, field) in &class.fields {
                if let Some(text) = self.of_field(field, &mut Settling::default()).text_of_field() {
                    out.fields.push((*node, name.to_string(), field.line, text));
                }
            }
        }
        for returned in &self.returns {
            let mut of = self.settle(&returned.of, &mut Settling::default());
            let mut wrappers = Vec::new();
            while let Type::In(name, inner) = of {
                // Nobody takes one out of a list at once.
                if LISTS.contains(&name) || (is_iterator(name) && !returned.is_context) {
                    of = Type::Unknown;
                    break;
                }
                wrappers.push(name);
                of = *inner;
            }
            let text = match of {
                Type::Own(_, name) if returned.itself && !name.is_empty() => Some("Self".to_string()),
                of => of.text(),
            };
            if let Some(text) = text {
                // `Result<Option>`: two are taken off.
                let around = wrappers.join("<") + &">".repeat(wrappers.len().saturating_sub(1));
                out.returns.push((returned.node, returned.line, text, around));
            }
        }
        let written = self.implemented.iter();
        out.implemented = written
            .filter_map(|(node, line, of)| Some((*node, *line, of.text()?)))
            .collect();
        out.fields.sort_by(|a, b| (a.2, &a.1, a.0).cmp(&(b.2, &b.1, b.0)));
        out.returns.sort_by_key(|(node, line, ..)| (*line, *node));
        out
    }
}

#[derive(Default)]
struct Settling {
    /// The variables that are being looked at.
    variables: Vec<usize>,
    inside: usize,
    steps: usize,
}

impl<'s, 't> Scopes<'s, 't> {
    /// Notes the type of a receiver when its first name is a variable.
    pub(super) fn note_type(&mut self, scope: usize, name: &'s str, at: usize) {
        if self.types.asked.contains(&at) {
            let of = self.variable(scope, name, at);
            self.types.found(at, of, Vec::new());
        }
    }

    /// The type of the variable `name` of the scope with this number, at byte `at`.
    pub(super) fn variable(&mut self, scope: usize, name: &'s str, at: usize) -> Type<'s> {
        let number = self.number(scope, name);
        let places = &self.types.variables[number].places;
        if places.len() > MOST_EVENTS {
            return Type::Variable(number, None);
        }
        // The innermost loop or `with` around the place that binds the name.
        let nearest = places
            .iter()
            .enumerate()
            .filter_map(|(i, (_, reach))| reach.map(|reach| (i, reach)))
            .filter(|(_, (start, end))| *start <= at && at < *end)
            .max_by_key(|(_, reach)| *reach);
        let only = nearest.filter(|(_, (start, end))| !places.iter().any(|(at, _)| start <= at && at < end));
        Type::Variable(number, only.map(|(i, _)| i))
    }

    /// The number of a variable, whose events are read when it is first asked for.
    fn number(&mut self, scope: usize, name: &'s str) -> usize {
        let key = (self.frames[scope].number, name);
        if let Some(number) = self.types.numbers.get(&key) {
            return *number;
        }
        let events = self.frames[scope].events.of(name).to_vec();
        let number = self.types.variables.len();
        self.types.numbers.insert(key, number);
        self.types.variables.push(Variable {
            types: Vec::new(),
            places: events.iter().map(|e| (e.at, e.reach)).collect(),
            settled: false,
        });
        let types = if events.len() > MOST_EVENTS {
            vec![Type::Unknown; events.len()]
        } else {
            events.iter().map(|e| self.read(*e, scope + 1)).collect()
        };
        let variable = &mut self.types.variables[number];
        variable.settled = self.types.checked && !matches!(types.first(), None | Some(Type::Nothing));
        variable.types = types;
        number
    }

    /// Another scope sets the variable `name`, which it does not bind itself.
    pub(super) fn set_outside(&mut self, name: &'s str, event: Event<'s, 't>) {
        let Some((scope, bound)) = self.lookup(name, self.frames.len()) else {
            return;
        };
        if !bound.is_variable() {
            return;
        }
        let number = self.number(scope, name);
        if self.types.variables[number].settled {
            return;
        }
        let of = match self.types.variables[number].types.len() {
            0..=MOST_EVENTS => self.read(event, self.frames.len()),
            _ => return,
        };
        let variable = &mut self.types.variables[number];
        variable.types.push(of);
        variable.places.push((event.at, None));
    }

    /// The class whose `self` or `this` is known to code in the first `scopes` scopes.
    pub(super) fn this_class(&self, scopes: usize) -> Type<'s> {
        let around = self.frames[..scopes.min(self.frames.len())].iter().rev();
        match around.map(|f| f.this).find(|t| *t != This::Around) {
            Some(This::Of(class)) => self.types.own(class),
            _ => Type::Unknown,
        }
    }

    /// The type that an event gives, for code in the first `scopes` scopes.
    pub(super) fn read(&mut self, event: Event<'s, 't>, scopes: usize) -> Type<'s> {
        let whole = match event.source {
            Source::Written(node) => self.written(node, scopes),
            Source::Value(node) => self.value(node, scopes),
            Source::Each(node) => Type::Each(Box::new(self.value(node, scopes))),
            Source::Entered(node) => Type::Entered(Box::new(self.value(node, scopes))),
            Source::Itself(class) => self.types.own(class),
            Source::Nothing => Type::Nothing,
            Source::Unknown => Type::Unknown,
        };
        match event.part {
            Some(Part::Whole) => whole,
            Some(Part::Key(name)) => whole.field(name),
            Some(Part::At(_)) => Type::Each(Box::new(whole)),
            None => Type::Unknown,
        }
    }

    /// The type that is written at a node.
    pub(super) fn written(&mut self, node: Node<'t>, scopes: usize) -> Type<'s> {
        match self.types.reader {
            Some(reader) => self.read_with(reader.written, node, scopes),
            None => Type::Unknown,
        }
    }

    /// The type of the value of an expression.
    pub(super) fn value(&mut self, node: Node<'t>, scopes: usize) -> Type<'s> {
        match self.types.reader {
            Some(reader) => self.read_with(reader.value, node, scopes),
            None => Type::Unknown,
        }
    }

    fn read_with(&mut self, read: ReadType, node: Node<'t>, scopes: usize) -> Type<'s> {
        if self.types.inside >= MAX_INSIDE {
            return Type::Unknown;
        }
        self.types.inside += 1;
        let of = read(self, node, scopes);
        self.types.inside -= 1;
        of
    }
}

/// What the types of a file come to.
#[derive(Default)]
pub(crate) struct FileTypes {
    /// The type of the first name of a receiver, by its byte offset.
    receivers: HashMap<usize, String>,
    /// The node of the class, the field, its line and its type.
    fields: Vec<(usize, String, i64, String)>,
    /// The node of the function, its line, the type, and what is around it.
    returns: Vec<(usize, i64, String, String)>,
    /// The node of the class, the line and the trait.
    implemented: Vec<(usize, i64, String)>,
}

impl FileTypes {
    pub fn has_receiver(&self, at: usize) -> bool {
        self.receivers.contains_key(&at)
    }

    /// The facts for the resolver. `defined` gives the symbol of a definition's node.
    pub fn facts(&self, path: &str, asks: &[Ask], defined: &HashMap<usize, String>) -> Vec<FactSite> {
        let mut receivers = OneEach::default();
        for ask in asks.iter().filter(|a| matches!(a.used, Use::Receiver { .. })) {
            let (owner, name, line) = (ask.owner.as_str(), ask.name.as_str(), ask.line);
            // The resolver knows itself what `self` is.
            if matches!(name, "self" | "this" | "cls") {
                continue;
            }
            let text = self.receivers.get(&ask.at);
            let said = text.map(|text| {
                let (text, from) = without_import(text);
                FactSite {
                    target: from,
                    ..fact_site(path, owner, fact::TYPED, name, &text, (line, line), true)
                }
            });
            receivers.add((owner, line, name), said);
        }
        let mut fields = OneEach::default();
        for (class, name, line, text) in &self.fields {
            if let Some(class) = defined.get(class) {
                let (text, from) = without_import(text);
                let said = FactSite {
                    target: from,
                    ..fact_site(path, class, fact::FIELD, name, &text, (*line, *line), true)
                };
                fields.add((class.as_str(), name.as_str()), Some(said));
            }
        }
        let mut returns = OneEach::default();
        for (function, line, text, wrapper) in &self.returns {
            if let Some(function) = defined.get(function) {
                let (text, from) = without_import(text);
                let said = FactSite {
                    target: from,
                    ..fact_site(path, function, fact::RETURNS, &text, wrapper, (*line, *line), true)
                };
                returns.add(function.as_str(), Some(said));
            }
        }
        let mut implemented = OneEach::default();
        for (class, line, text) in &self.implemented {
            if let Some(class) = defined.get(class) {
                let (text, from) = without_import(text);
                let said = FactSite {
                    target: from,
                    ..fact_site(path, class, fact::IMPLEMENTS, &text, "", (*line, *line), true)
                };
                // Two traits of one name can be written for one type.
                implemented.add((class.as_str(), said.key.clone(), said.target.clone()), Some(said));
            }
        }
        let all = [receivers.facts, fields.facts, returns.facts, implemented.facts];
        all.into_iter().flatten().flatten().collect()
    }
}

/// A type of Rust without the crate it is imported from, and its whole path:
/// `Store::open()` and `shop_core::store::Store`. A path inside of the own crate
/// stays, and one of a library, which a name alone could be confused with.
fn without_import(text: &str) -> (String, String) {
    let start = text.rfind('<').map_or(0, |i| i + 1);
    let (around, path) = text.split_at(start);
    let parts: Vec<&str> = path.split("::").collect();
    let is_type = |part: &&str| part.starts_with(char::is_uppercase);
    let first = parts[0];
    let stays = matches!(first, "crate" | "self" | "super") || is_of_library(path);
    if parts.len() < 2 || is_type(&first) || stays {
        return (text.to_string(), String::new());
    }
    let at = parts.iter().position(is_type).unwrap_or(parts.len() - 1);
    let whole = parts[..=at].join("::");
    let from = whole.split(['.', '(', '>']).next().unwrap_or(&whole);
    (format!("{around}{}", parts[at..].join("::")), from.to_string())
}

/// Facts of which there is one for each key. Two that do not say the same are none:
/// a line can use one name for two variables, and a class can be written twice.
struct OneEach<K> {
    places: HashMap<K, usize>,
    facts: Vec<Option<FactSite>>,
}

impl<K> Default for OneEach<K> {
    fn default() -> Self {
        OneEach {
            places: HashMap::new(),
            facts: Vec::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq> OneEach<K> {
    fn add(&mut self, key: K, said: Option<FactSite>) {
        let place = *self.places.entry(key).or_insert(self.facts.len());
        match self.facts.get_mut(place) {
            None => self.facts.push(said),
            Some(seen) => {
                let says = |f: &Option<FactSite>| f.as_ref().map(|f| (f.key.clone(), f.detail.clone()));
                if says(seen) != says(&said) {
                    *seen = None;
                }
            }
        }
    }
}
