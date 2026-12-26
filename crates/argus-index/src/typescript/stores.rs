//! Stores: what a library keeps under a constant for a whole app, and the functions in it.
//! `useCart` of zustand or Pinia, a slice and an api of Redux Toolkit, a router of tRPC.
//!
//! The functions stand in an object that a call is given, or that a function gives which
//! the call is given. They are used from all over an app, so each of them is a symbol
//! under the name of the constant: `useCart.addItem`.
//!
//! The imports of the file say which library it is. What makes a router of tRPC is most
//! often of the project, so a router is known by the procedures in it. Only the constants
//! at the top of a file are read: a function that makes a store makes another one each time.

use super::constants::{called, declared_in, wraps_a_function};
use super::{arguments, function_of, is_class_value, is_function_value, member_name, text, unwrap};
use argus_core::store;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Middlewares around the function of a store that are looked through, and objects inside
/// of its object.
const MOST_INSIDE: usize = 4;

/// What a call makes, which says where its functions stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    /// `create((set, get) => ({ addItem: () => {} }))`
    Zustand,
    /// `defineStore("cart", { actions: {} })`, `defineStore("cart", () => ({}))`
    Pinia,
    /// `createSlice({ reducers: {}, extraReducers: () => {} })`
    Slice,
    /// `createApi({ endpoints: (build) => ({ getOrder: build.query({}) }) })`
    Api,
    /// `t.router({ list: publicProcedure.query(() => []) })`
    Router,
}

/// The calls that make a store: the module, the name in it, and what it makes.
const MAKERS: &[(&str, &str, Made)] = &[
    ("zustand", "create", Made::Zustand),
    ("zustand", "createStore", Made::Zustand),
    // The way to make one before there was `create`.
    ("zustand", "default", Made::Zustand),
    ("zustand/react", "create", Made::Zustand),
    ("zustand/traditional", "createWithEqualityFn", Made::Zustand),
    ("zustand/vanilla", "createStore", Made::Zustand),
    ("zustand/vanilla", "default", Made::Zustand),
    ("pinia", "defineStore", Made::Pinia),
    ("@reduxjs/toolkit", "createSlice", Made::Slice),
    ("@reduxjs/toolkit/react", "createSlice", Made::Slice),
    ("@reduxjs/toolkit/query", "createApi", Made::Api),
    ("@reduxjs/toolkit/query/react", "createApi", Made::Api),
];

/// The middlewares of zustand, with the place of the function that each one is given.
const MIDDLEWARES: &[(&str, usize)] = &[
    ("combine", 1),
    ("devtools", 0),
    ("immer", 0),
    ("persist", 0),
    ("subscribeWithSelector", 0),
];

/// The module and the name in it, by the name that the file has for it.
type Imports = HashMap<String, (String, String)>;

/// A function of a store that is written in it, or what the library makes of one.
#[derive(Debug, Clone)]
pub(crate) struct Member<'t> {
    /// Where it stands: `useCart.addItem`, `appRouter.orders.list`.
    pub place: String,
    /// The pair or the method in the object.
    pub node: Node<'t>,
    /// What the pair holds, or the method.
    pub value: Node<'t>,
    /// Nothing that stands behind it can take its place: `{ load() {}, ...other }`.
    pub is_sure: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Store<'t> {
    /// The name of the constant, where it is declared.
    pub name: Node<'t>,
    pub made: Made,
    /// What says what `useCart()` gives: the function that gives the object with it, or the
    /// objects in what the call is given. Nothing for what is not called itself.
    pub from: Vec<Node<'t>>,
    pub members: Vec<Member<'t>>,
}

/// The stores of a file.
#[derive(Debug, Default)]
pub(crate) struct Stores<'t> {
    pub all: Vec<Store<'t>>,
    /// Names for a part of one, and the place of the member that each stands for:
    /// `const { addItem } = cartSlice.actions`.
    parts: Vec<(Node<'t>, String)>,
}

/// The same by the ids of the nodes, for the walk that makes the symbols.
#[derive(Debug, Default)]
pub(super) struct Kept {
    /// The library of each store, by the name of the constant.
    pub libraries: HashMap<usize, &'static str>,
    /// The place of each member, by its pair or method. An object that is one member as a
    /// whole (`{ reducer() {}, prepare() {} }`) is in it, too.
    pub members: HashMap<usize, String>,
    /// The place of the member that a name for a part stands for.
    pub parts: HashMap<usize, String>,
}

/// An object that is searched for functions.
#[derive(Clone, Copy)]
struct Inside<'p> {
    /// Where it stands.
    place: &'p str,
    made: Made,
    /// What the function calls its parameter that gives the object: `build`.
    parameter: &'p str,
    is_sure: bool,
    left: usize,
}

impl Made {
    fn library(self) -> &'static str {
        match self {
            Made::Zustand => store::ZUSTAND,
            Made::Pinia => store::PINIA,
            Made::Slice | Made::Api => store::REDUX,
            Made::Router => store::TRPC,
        }
    }
}

impl<'t> Stores<'t> {
    pub(super) fn of(root: Node<'t>, src: &[u8], imports: &Imports) -> Stores<'t> {
        let file = File { src, imports };
        let mut stores = Stores::default();
        let mut cursor = root.walk();
        let statements = root.named_children(&mut cursor);
        for (target, value) in statements.flat_map(|s| declared_in(s, src)) {
            match target.kind() {
                "identifier" => stores.all.extend(file.store(target, value)),
                "object_pattern" => stores.note_parts(target, value, src),
                _ => {}
            }
        }
        stores
    }

    pub(super) fn kept(&self) -> Kept {
        let mut kept = Kept::default();
        for store in &self.all {
            kept.libraries.insert(store.name.id(), store.made.library());
            for member in &store.members {
                kept.members.insert(member.node.id(), member.place.clone());
                if member.value.kind() == "object" {
                    kept.members.insert(member.value.id(), member.place.clone());
                }
            }
        }
        kept.parts = self.parts.iter().map(|(n, place)| (n.id(), place.clone())).collect();
        kept
    }

    /// `const { addItem } = cartSlice.actions`, `const { useGetOrderQuery } = ordersApi`.
    fn note_parts(&mut self, pattern: Node<'t>, value: Node<'t>, src: &[u8]) {
        let is_actions = |n: Node| text(n, src) == "actions";
        let (made, of) = match value.child_by_field_name("object") {
            Some(of) if value.child_by_field_name("property").is_some_and(is_actions) => (Made::Slice, of),
            _ => (Made::Api, value),
        };
        let is_it = |s: &&Store| s.made == made && of.kind() == "identifier" && text(s.name, src) == text(of, src);
        let Some(store) = self.all.iter().find(is_it) else {
            return;
        };
        let mut cursor = pattern.walk();
        for part in pattern.named_children(&mut cursor) {
            let (name, local) = match part.kind() {
                "shorthand_property_identifier_pattern" => (Some(part), Some(part)),
                _ => (part.child_by_field_name("key"), part.child_by_field_name("value")),
            };
            let member = name.and_then(|name| store.behind(text(name, src), src));
            self.parts.extend(member.and_then(|m| Some((local?, m.place.clone()))));
        }
    }
}

impl<'t> Store<'t> {
    /// The member that the library makes something of which it calls `part`: the reducer
    /// `addItem` for the action `addItem`, the endpoint `getOrder` for `useGetOrderQuery`.
    fn behind(&self, part: &str, src: &[u8]) -> Option<&Member<'t>> {
        let is_it = |member: &&Member| {
            let name = member.place.rsplit('.').next().unwrap_or("");
            match self.made {
                Made::Api => called(member.value, src).is_some_and(|(_, by)| is_hook_of(part, name, by)),
                _ => name == part && member.is_action(),
            }
        };
        let mut found = self.members.iter().filter(is_it);
        match (found.next(), found.next()) {
            (Some(only), None) => Some(only).filter(|member| member.is_sure),
            _ => None,
        }
    }
}

/// Whether Redux Toolkit gives this name to a hook for the endpoint that `build.query` or
/// one of the others made.
fn is_hook_of(hook: &str, endpoint: &str, made_by: &str) -> bool {
    let mut letters = endpoint.chars();
    let first = letters.next().map(char::to_uppercase);
    let name: String = first.into_iter().flatten().chain(letters).collect();
    let is = |start: &str, end: &str| hook == format!("{start}{name}{end}");
    match made_by {
        "query" => is("use", "Query") || is("useLazy", "Query"),
        "infiniteQuery" => is("use", "InfiniteQuery"),
        _ => is("use", "Mutation"),
    }
}

impl Member<'_> {
    /// Whether a slice has an action for it. `extraReducers` take those of others.
    pub fn is_action(&self) -> bool {
        !self.place.ends_with(".extraReducers")
    }
}

/// What decides which library made something.
struct File<'c> {
    src: &'c [u8],
    imports: &'c Imports,
}

impl<'c> File<'c> {
    /// The module and the name in it of what a call calls: `create` of `zustand`.
    fn library_call(&self, call: Node) -> Option<(&'c str, &'c str)> {
        let (object, name) = called(call, self.src)?;
        let (module, original) = self.imports.get(object.unwrap_or(name))?;
        match object {
            None => Some((module, original)),
            // `import * as toolkit from "@reduxjs/toolkit"`
            Some(_) => (original == "*").then_some((module, name)),
        }
    }

    /// The store that `const name = value` holds.
    fn store<'t>(&self, name: Node<'t>, value: Node<'t>) -> Option<Store<'t>> {
        let (_, by) = called(value, self.src)?;
        let library = self.library_call(value);
        let maker = MAKERS.iter().find(|(module, name, _)| library == Some((module, name)));
        let made = match maker {
            Some((.., made)) => *made,
            // `baseApi.injectEndpoints({ endpoints })` adds to an api of another file, and
            // only Redux Toolkit calls it so.
            None if by == "injectEndpoints" => Made::Api,
            None => Made::Router,
        };
        let place = text(name, self.src);
        let (from, members) = match made {
            Made::Zustand => {
                let creator = self.creator(value)?;
                (vec![creator], self.given_by(creator, place, made))
            }
            Made::Pinia => self.of_pinia(value, place)?,
            Made::Slice => (Vec::new(), self.of_slice(object_given(value)?, place)),
            Made::Api => {
                let endpoints = self.member(object_given(value)?, "endpoints").and_then(held)?;
                (Vec::new(), self.given_by(endpoints, place, made))
            }
            Made::Router => {
                let object = self.object_of_router(value)?;
                (Vec::new(), self.members(object, Inside::first(place, made)))
            }
        };
        // Many other calls are given an object: only its procedures make it a router.
        let is_one = made != Made::Router || !members.is_empty();
        is_one.then_some(Store {
            name,
            made,
            from,
            members,
        })
    }

    /// The function that zustand is given, also through its middlewares:
    /// `create()(devtools(persist((set, get) => ({}), {})))`.
    fn creator<'t>(&self, call: Node<'t>) -> Option<Node<'t>> {
        let mut given = unwrap(*arguments(call).first()?);
        for _ in 0..MOST_INSIDE {
            if is_function_value(given) {
                break;
            }
            let (module, name) = self.library_call(given)?;
            let known = MIDDLEWARES.iter().find(|(middleware, _)| *middleware == name);
            let (_, place) = known.filter(|_| module.starts_with("zustand/middleware"))?;
            given = unwrap(*arguments(given).get(*place)?);
        }
        is_function_value(given).then_some(given)
    }

    /// `defineStore("cart", { getters: {}, actions: {} })`, `defineStore({ id: "cart", ... })`,
    /// or with a function that gives what the store has.
    fn of_pinia<'t>(&self, call: Node<'t>, place: &str) -> Option<(Vec<Node<'t>>, Vec<Member<'t>>)> {
        let mut given = arguments(call).into_iter().map(unwrap);
        let from = given.find(|a| a.kind() == "object" || is_function_value(*a))?;
        if is_function_value(from) {
            return Some((vec![from], self.given_by(from, place, Made::Pinia)));
        }
        let parts = ["getters", "actions"].into_iter();
        let objects = parts.filter_map(|part| self.member(from, part).and_then(held));
        let mut objects: Vec<Node> = objects.filter(|o| o.kind() == "object").collect();
        let members = objects.iter();
        let members = members.flat_map(|o| self.members(*o, Inside::first(place, Made::Pinia)));
        let members = members.collect();
        // `{ actions: {}, ...other }`: the other one can have `actions` too.
        let others = parts_of(from)
            .into_iter()
            .filter(|part| part.kind() == "spread_element");
        let last = others.map(|other| other.start_byte()).max();
        objects.retain(|o| last.is_none_or(|last| last < o.start_byte()));
        Some((objects, members))
    }

    /// The reducers of a slice, and `extraReducers` as one function.
    fn of_slice<'t>(&self, options: Node<'t>, place: &str) -> Vec<Member<'t>> {
        let mut members = match self.member(options, "reducers").and_then(held) {
            Some(object) if object.kind() == "object" => self.members(object, Inside::first(place, Made::Slice)),
            // `reducers: (create) => ({ addItem: create.reducer(() => {}) })`
            Some(function) => self.given_by(function, place, Made::Slice),
            None => Vec::new(),
        };
        let others = self.member(options, "extraReducers");
        members.extend(others.and_then(|node| {
            Some(Member {
                place: format!("{place}.extraReducers"),
                node,
                value: held(node).filter(|v| is_written_function(*v))?,
                is_sure: true,
            })
        }));
        members
    }

    /// The functions in the object that a function gives.
    fn given_by<'t>(&self, function: Node<'t>, place: &str, made: Made) -> Vec<Member<'t>> {
        let parameter = parameter(function, 0).map_or("", |p| text(p, self.src));
        let inside = Inside {
            parameter,
            ..Inside::first(place, made)
        };
        object_from(function).map_or(Vec::new(), |object| self.members(object, inside))
    }

    /// The functions in an object, and in the objects in it.
    fn members<'t>(&self, object: Node<'t>, inside: Inside) -> Vec<Member<'t>> {
        let mut found = Vec::new();
        let mut is_sure = inside.is_sure;
        let mut names_behind = HashSet::new();
        // From the end, so that it is known of each what stands behind it.
        for node in parts_of(object).into_iter().rev() {
            let is_name = node.kind() == "shorthand_property_identifier";
            let key = if is_name { Some(node) } else { key_of(node) };
            // `...other` and `[name]: other` can be any.
            is_sure &= key.is_some_and(|k| k.kind() != "computed_property_name");
            let name = match is_name {
                true => Some(text(node, self.src).to_string()),
                false => member_name(key, self.src),
            };
            let Some(name) = name else { continue };
            let place = format!("{}.{name}", inside.place);
            let is_sure = names_behind.insert(name) && is_sure;
            let Some(value) = held(node) else { continue };
            if self.is_member(value, inside) {
                found.push(Member {
                    place,
                    node,
                    value,
                    is_sure,
                });
            } else if let Some(object) = self.object_in(value, inside.made).filter(|_| inside.left > 0) {
                let deeper = Inside {
                    place: &place,
                    is_sure,
                    left: inside.left - 1,
                    ..inside
                };
                found.extend(self.members(object, deeper).into_iter().rev());
            }
        }
        found.reverse();
        found
    }

    /// Whether this is one of the functions that the library keeps.
    fn is_member(&self, value: Node, inside: Inside) -> bool {
        let is_made_by_parameter = |names: &[&str]| {
            let made_by = called(value, self.src);
            made_by.is_some_and(|(object, name)| object == Some(inside.parameter) && names.contains(&name))
        };
        match inside.made {
            Made::Api => is_made_by_parameter(&["query", "mutation", "infiniteQuery"]),
            Made::Router => is_procedure(value, self.src),
            // `{ reducer(state) {}, prepare(id) {} }`
            Made::Slice if value.kind() == "object" => {
                let reducer = self.member(value, "reducer").and_then(held);
                reducer.is_some_and(is_written_function)
            }
            Made::Slice if is_made_by_parameter(&["reducer", "preparedReducer", "asyncThunk"]) => true,
            _ => is_written_function(value) || (value.kind() == "call_expression" && wraps_a_function(value, self.src)),
        }
    }

    /// An object inside of a store that can have more of its functions.
    fn object_in<'t>(&self, value: Node<'t>, made: Made) -> Option<Node<'t>> {
        match (value.kind(), made) {
            ("object", Made::Zustand | Made::Router) => Some(value),
            (_, Made::Router) => self.object_of_router(value),
            _ => None,
        }
    }

    /// What a router is given: `t.router({ ... })`, `createTRPCRouter({ ... })`.
    fn object_of_router<'t>(&self, call: Node<'t>) -> Option<Node<'t>> {
        let (_, name) = called(call, self.src)?;
        let is_router = name == "router" || name.ends_with("Router");
        object_given(call).filter(|_| is_router)
    }

    /// The pair or the method `name` of an object.
    fn member<'t>(&self, object: Node<'t>, name: &str) -> Option<Node<'t>> {
        let mut parts = parts_of(object).into_iter();
        parts.find(|part| member_name(key_of(*part), self.src).as_deref() == Some(name))
    }
}

impl<'p> Inside<'p> {
    /// The object that a store is made from.
    fn first(place: &'p str, made: Made) -> Inside<'p> {
        Inside {
            place,
            made,
            parameter: "",
            is_sure: true,
            left: MOST_INSIDE,
        }
    }
}

fn parts_of(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let parts = node.named_children(&mut cursor).filter(|n| n.kind() != "comment");
    parts.collect()
}

/// What a pair or a method of an object is called.
fn key_of(part: Node) -> Option<Node> {
    part.child_by_field_name("key").or(part.child_by_field_name("name"))
}

/// What a part of an object holds: a pair its value, a method itself.
fn held(part: Node) -> Option<Node> {
    match part.kind() {
        "method_definition" => Some(part),
        _ => part.child_by_field_name("value").map(unwrap),
    }
}

/// The object that a call is given first.
fn object_given(call: Node) -> Option<Node> {
    let first = unwrap(*arguments(call).first()?);
    (first.kind() == "object").then_some(first)
}

fn is_written_function(value: Node) -> bool {
    is_function_value(value) || value.kind() == "method_definition"
}

/// The object that a function gives when it can give nothing else: that of `() => ({})`,
/// or of the only `return` in its body.
fn object_from(function: Node) -> Option<Node> {
    let body = function.child_by_field_name("body")?;
    let mut given = Vec::new();
    let mut inside = Vec::new();
    match body.kind() {
        "statement_block" => inside.push(body),
        _ => given.push(body),
    }
    while let Some(node) = inside.pop() {
        for part in parts_of(node) {
            let is_function = is_written_function(part) || part.kind().ends_with("function_declaration");
            match part.kind() {
                "return_statement" => given.push(part.named_child(0)?),
                _ if is_function || is_class_value(part) || part.kind().ends_with("class_declaration") => {}
                _ => inside.push(part),
            }
        }
    }
    match given.as_slice() {
        [only] => Some(unwrap(*only)).filter(|o| o.kind() == "object"),
        _ => None,
    }
}

/// The name of a parameter of a function, when it is a plain one.
pub(crate) fn parameter(function: Node, place: usize) -> Option<Node> {
    // `build => ({})` has one without parentheses.
    if let Some(only) = function.child_by_field_name("parameter") {
        return (place == 0).then_some(only);
    }
    let list = function.child_by_field_name("parameters")?;
    let given = *parts_of(list).get(place)?;
    let name = given.child_by_field_name("pattern").unwrap_or(given);
    (name.kind() == "identifier").then_some(name)
}

/// `publicProcedure.input(schema).query(() => [])`: by habit, and in the documents of
/// tRPC, what makes one has `procedure` in its name.
fn is_procedure(value: Node, src: &[u8]) -> bool {
    let is_one = |name: Node| text(name, src) == "procedure" || text(name, src).ends_with("Procedure");
    let method = function_of(value).and_then(|f| f.child_by_field_name("property"));
    if !method.is_some_and(|m| matches!(text(m, src), "query" | "mutation" | "subscription")) {
        return false;
    }
    let mut at = value;
    while !at.child_by_field_name("property").is_some_and(is_one) {
        let Some(inner) = at.child_by_field_name("object").or_else(|| function_of(at)) else {
            return at.kind() == "identifier" && is_one(at);
        };
        at = unwrap(inner);
    }
    true
}
