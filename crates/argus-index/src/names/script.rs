//! The scopes of TypeScript and JavaScript: every block has one, a function
//! holds the `var`s of all its blocks, and members of classes and objects are
//! never reached by a bare name. Types bind no value and are left out.

mod globals;
mod markup;
mod objects;
mod types;

use super::types::{Event, Source};
use super::{children, Ask, Bindings, Bound, Frame, Given, Made, Meanings, Part, Scopes, This};
use crate::markup::Notes;
use crate::typescript::{is_class_value, is_function_value, loads_module, parameter, unwrap, Component, Place, Store};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

pub(crate) use globals::globals;

/// A file, and what its reader knows of it.
pub(crate) struct File<'f, 't> {
    pub root: Node<'t>,
    /// It is TypeScript, whose compiler checks the types that are written.
    pub is_typed: bool,
    /// The variables that hold what a library keeps.
    pub stores: &'f [Store<'t>],
    /// The component that it is, when it has markup.
    pub component: Option<&'f Component<'t>>,
    pub notes: Option<&'f Notes>,
}

impl File<'_, '_> {
    fn place(&self, statement: Node) -> Place {
        self.component
            .map_or(Place::Module, |c| c.place(statement.start_byte()))
    }
}

/// `constants` are the names of the variables that have a symbol, by their nodes.
pub(crate) fn meanings(file: &File, src: &[u8], asks: &[Ask], constants: HashSet<usize>) -> Meanings {
    let root = file.root;
    let mut scopes = Scopes::with_types(src, asks, origin, &types::READER, file.is_typed);
    scopes.constants = constants;
    scopes.notes = file.notes;
    scopes.types.follow_called(asks);
    let mut found = Bindings::default();
    variables_of_function(root, &scopes, &mut found);
    declarations(root, &scopes, &mut found);
    let module = Frame {
        this: This::Nothing,
        ..found.frame()
    };
    scopes.within(module, |s| {
        objects::note(file, s);
        match file.component {
            Some(component) => markup::walk_children(file, component, s),
            None => walk_children(root, s),
        }
    });
    scopes.finish()
}

fn walk_children<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    scopes.deeper(|s| {
        for child in children(node) {
            walk(child, s);
        }
    });
}

/// Each kind of scope has a function of its own, so that this one, which calls itself
/// for every level of the tree, stays small.
fn walk<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    match node.kind() {
        "identifier" | "shorthand_property_identifier" => scopes.see(node),
        "assignment_expression" => {
            assignment(node, scopes);
            walk_children(node, scopes);
        }
        "function_declaration" | "generator_function_declaration" | "function_expression" | "generator_function" => {
            function(node, This::Nothing, scopes)
        }
        "arrow_function" | "method_definition" => function(node, This::Around, scopes),
        "return_statement" => {
            types::given(node, scopes);
            walk_children(node, scopes);
        }
        "object" => scopes.deeper(|s| {
            for member in children(node) {
                // There, `this` can be anything.
                match member.kind() {
                    "method_definition" => s.deeper(|s| function(member, This::Nothing, s)),
                    _ => walk(member, s),
                }
            }
        }),
        "class" | "class_declaration" | "abstract_class_declaration" => class(node, scopes),
        "new_expression" => {
            scopes.makes_promise = made_with(node, scopes);
            walk_children(node, scopes);
        }
        "interface_declaration" | "type_alias_declaration" => shape(node, scopes),
        "statement_block" | "switch_body" | "class_static_block" | "for_statement" => {
            block(node, scopes, |found, s| declarations(node, s, found))
        }
        "for_in_statement" => block(node, scopes, |found, s| {
            if node.child_by_field_name("kind").is_some_and(|k| k.kind() != "var") {
                if let Some(left) = node.child_by_field_name("left") {
                    pattern(left, s, None, types::each(node), found);
                }
            }
        }),
        "catch_clause" => block(node, scopes, |found, s| {
            if let Some(error) = node.child_by_field_name("parameter") {
                pattern(error, s, None, Source::Unknown, found);
            }
        }),
        _ => walk_children(node, scopes),
    }
}

/// The function that a `new Promise(...)` is made with, by its node.
fn made_with(made: Node, scopes: &Scopes) -> Option<usize> {
    let class = made.child_by_field_name("constructor")?;
    let first = made.child_by_field_name("arguments")?.named_child(0)?;
    (scopes.text(class) == "Promise" && is_function_value(first)).then(|| first.id())
}

/// `patch(other)` with `load = other` in it: the function `load` of the file is not
/// always the one that is called.
fn assignment<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let Some(left) = node.child_by_field_name("left") else {
        return;
    };
    // `$cart = []` of Svelte sets what the store holds, and `cart` is the store as before.
    if scopes.notes.is_some_and(|notes| notes.is_store(left)) {
        return;
    }
    let mut names = Bindings::default();
    let right = node.child_by_field_name("right");
    let from = right.map_or(Source::Unknown, Source::Value);
    pattern(left, scopes, right, from, &mut names);
    for (name, _) in names.all {
        let bound = scopes.lookup(name, scopes.frames.len());
        scopes
            .replaced
            .extend(bound.and_then(|(_, b)| b.node()).map(|n| n.id()));
    }
    for (name, event) in names.events {
        scopes.set_outside(name, event);
    }
    types::field_of_this(left, right, scopes);
    objects::replaced(left, scopes);
}

fn function<'t>(node: Node<'t>, this: This, scopes: &mut Scopes<'_, 't>) {
    let around = enter_function(node, this, scopes);
    walk_children(node, scopes);
    scopes.leave();
    types::ends(node, around, scopes);
    scopes.leave();
}

/// Adds the two scopes of a function: its own name and type parameters, and what is in it.
/// Gives the function around it, for [`types::ends`].
fn enter_function<'s, 't>(node: Node<'t>, this: This, scopes: &mut Scopes<'s, 't>) -> &'s str {
    // The name of a function expression is known only inside of it.
    let mut found = Bindings::default();
    if let Some(own) = node.child_by_field_name("name").filter(|_| is_function_value(node)) {
        found.add(scopes.text(own), Bound::Function(node));
    }
    let own = Frame {
        types: types::parameters(node, scopes),
        ..found.frame()
    };
    let around = types::begins(node, scopes);
    scopes.enter(own);
    let inside = Frame {
        this,
        ..of_function(node, scopes).frame()
    };
    scopes.enter(inside);
    types::given_at_once(node, scopes);
    around
}

fn class<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    enter_class(node, scopes);
    walk_children(node, scopes);
    scopes.leave();
}

fn enter_class<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut found = Bindings::default();
    if let Some(own) = node.child_by_field_name("name").filter(|_| node.kind() == "class") {
        found.add(scopes.text(own), Bound::Class(node));
    }
    let inside = Frame {
        this: This::Of(node.id()),
        types: types::parameters(node, scopes),
        ..found.frame()
    };
    scopes.enter(inside);
    types::class(node, scopes);
}

/// An interface, or the alias of a type.
fn shape<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let inside = Frame {
        this: This::Of(node.id()),
        types: types::parameters(node, scopes),
        ..Frame::default()
    };
    scopes.within(inside, |s| {
        types::shape(node, s);
        // `z.infer<typeof orderSchema>`
        walk_children(node, s)
    });
}

/// A scope with the names that `bind` finds.
fn block<'s, 't>(
    node: Node<'t>,
    scopes: &mut Scopes<'s, 't>,
    bind: impl FnOnce(&mut Bindings<'s, 't>, &Scopes<'s, 't>),
) {
    enter_block(scopes, bind);
    walk_children(node, scopes);
    scopes.leave();
}

fn enter_block<'s, 't>(scopes: &mut Scopes<'s, 't>, bind: impl FnOnce(&mut Bindings<'s, 't>, &Scopes<'s, 't>)) {
    let mut found = Bindings::default();
    bind(&mut found, scopes);
    scopes.enter(found.frame());
}

/// What a function binds outside of its blocks: its parameters and its `var`s.
fn of_function<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>) -> Bindings<'s, 't> {
    let mut found = Bindings::default();
    // `x => x()` has a parameter without a list.
    if let Some(only) = node.child_by_field_name("parameter") {
        match scopes.makes_promise == Some(node.id()) {
            true => found.add(scopes.text(only), Bound::OfPromise),
            false => pattern(only, scopes, None, Source::Unknown, &mut found),
        }
    }
    let makes_store = scopes.types.states.contains_key(&node.id());
    let get = parameter(node, 1).filter(|_| makes_store);
    let makes_promise = scopes.makes_promise == Some(node.id());
    let parameters = node.child_by_field_name("parameters").map(children);
    for p in parameters.unwrap_or_default() {
        let target = p.child_by_field_name("pattern").unwrap_or(p);
        if makes_promise && target.kind() == "identifier" {
            found.add(scopes.text(target), Bound::OfPromise);
            continue;
        }
        let (value, from) = match get == Some(target) {
            true => (Some(node), Source::State(node.id())),
            false => (None, types::of_parameter(p)),
        };
        pattern(target, scopes, value, from, &mut found);
    }
    if let Some(body) = node.child_by_field_name("body") {
        variables_of_function(body, scopes, &mut found);
    }
    found
}

/// What the statements directly in a block declare, `var` left out.
fn declarations<'s, 't>(block: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Bindings<'s, 't>) {
    let mut open = vec![children(block).into_iter()];
    while let Some(statements) = open.last_mut() {
        let Some(statement) = statements.next() else {
            open.pop();
            continue;
        };
        match statement.kind() {
            "lexical_declaration" => variables(statement, scopes, found),
            "function_declaration" | "generator_function_declaration" => {
                if let Some(name) = statement.child_by_field_name("name") {
                    found.add(scopes.text(name), Bound::Function(statement));
                }
            }
            "class_declaration" | "abstract_class_declaration" | "enum_declaration" => {
                if let Some(name) = statement.child_by_field_name("name") {
                    found.add(scopes.text(name), Bound::Class(statement));
                }
            }
            "import_statement" => imports(statement, scopes, found),
            "interface_declaration" | "type_alias_declaration" => {
                if let Some(name) = statement.child_by_field_name("name") {
                    found.types.push((scopes.text(name), statement));
                }
            }
            // The declaration is inside of these.
            "export_statement" | "ambient_declaration" | "switch_case" | "switch_default" => {
                open.push(children(statement).into_iter());
            }
            _ => {}
        }
    }
}

fn imports<'s, 't>(statement: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Bindings<'s, 't>) {
    let mut stack = children(statement);
    while let Some(n) = stack.pop() {
        let local = match n.kind() {
            "import_clause" | "named_imports" => {
                stack.extend(children(n));
                continue;
            }
            "identifier" => Some(n),
            "import_specifier" => n.child_by_field_name("alias").or_else(|| n.child_by_field_name("name")),
            "namespace_import" | "import_require_clause" => children(n).into_iter().find(|n| n.kind() == "identifier"),
            _ => None,
        };
        if let Some(local) = local {
            let local = scopes.text(local);
            found.add(local, Bound::Import(n, local));
        }
    }
}

/// The `var`s of a function or of the module, out of all its blocks.
fn variables_of_function<'s, 't>(body: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Bindings<'s, 't>) {
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "arrow_function"
            | "method_definition"
            | "class_static_block" => continue,
            "variable_declaration" => variables(n, scopes, found),
            "for_in_statement" if n.child_by_field_name("kind").is_some_and(|k| k.kind() == "var") => {
                if let Some(left) = n.child_by_field_name("left") {
                    pattern(left, scopes, None, types::each(n), found);
                }
            }
            _ => {}
        }
        stack.extend(children(n));
    }
}

/// `const a = ..., { b } = ...`.
fn variables<'s, 't>(declaration: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Bindings<'s, 't>) {
    for declarator in children(declaration) {
        let Some(name) = declarator.child_by_field_name("name") else {
            continue;
        };
        let mut value = declarator.child_by_field_name("value").map(unwrap);
        // `const load = exports.load = () => {}`
        while let Some(v) = value.filter(|v| v.kind() == "assignment_expression") {
            value = v.child_by_field_name("right").map(unwrap);
        }
        let mut names = Bindings::default();
        pattern(name, scopes, value, types::of_declarator(declarator), &mut names);
        found.events.append(&mut names.events);
        let whole = name.kind() == "identifier";
        for (local, bound) in names.all {
            let bound = match value {
                Some(v) if loads_module(local, v, scopes.src) => Bound::Import(declarator, local),
                Some(v) if whole && is_function_value(v) => Bound::Function(v),
                Some(v) if whole && is_class_value(v) => Bound::Class(v),
                _ => bound,
            };
            found.add(local, bound);
        }
        // `var load = load || ...` keeps what the name stood for.
        found.keep.extend(names.keep);
    }
}

/// Every name a parameter or the left side of an assignment binds. `a.b` and
/// `a[0]` bind nothing. `value` is what is assigned to it, and `from` says its type.
fn pattern<'s, 't>(
    target: Node<'t>,
    scopes: &Scopes<'s, 't>,
    value: Option<Node<'t>>,
    from: Source<'t>,
    found: &mut Bindings<'s, 't>,
) {
    // A pattern inside a pattern takes no part of the value that can be named here.
    let mut stack = vec![(target, Some(Part::Whole))];
    let mut names = Vec::new();
    while let Some((n, part)) = stack.pop() {
        let inside = |new| (part == Some(Part::Whole)).then_some(new);
        match n.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => names.push((n, scopes.text(n), part)),
            // The part after `=` is a default value, which is used now and then.
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(n.child_by_field_name("left").map(|left| (left, None)))
            }
            "object_pattern" => {
                for p in children(n) {
                    let key = match p.kind() {
                        "shorthand_property_identifier_pattern" => Some(p),
                        "pair_pattern" => p.child_by_field_name("key"),
                        _ => None,
                    };
                    let target = p.child_by_field_name("value").unwrap_or(p);
                    stack.push((target, key.and_then(|k| inside(Part::Key(scopes.text(k))))));
                }
            }
            "array_pattern" => stack.extend(elements(n).into_iter().map(|(i, p)| (p, inside(Part::At(i))))),
            "rest_pattern" | "parenthesized_expression" => {
                stack.extend(children(n).into_iter().map(|p| (p, None)));
            }
            _ => {}
        }
    }
    let wrapped = value.map(|v| mentioned(v, &names, scopes)).unwrap_or_default();
    for (n, name, part) in names {
        let event = Event {
            source: from,
            part,
            at: n.start_byte(),
            reach: None,
        };
        found.events.push((name, event));
        if wrapped.contains(name) {
            found.keep.push(name);
            continue;
        }
        let bound = match (value, part) {
            (Some(value), Some(part)) => {
                let member = value.child_by_field_name("property");
                let from = value.child_by_field_name("function").unwrap_or(value);
                Bound::Given(Given {
                    name: n,
                    value,
                    from: scopes.text(from),
                    part,
                    taken: member.is_some_and(|m| scopes.text(m) == name),
                })
            }
            _ => Bound::Value,
        };
        found.add(name, bound);
    }
}

/// The elements of an array and their places: `[, b]` has none at 0.
fn elements(array: Node) -> Vec<(usize, Node)> {
    let mut c = array.walk();
    let mut place = 0;
    let mut found = Vec::new();
    for n in array.children(&mut c) {
        match n.kind() {
            "," => place += 1,
            _ if n.is_named() && n.kind() != "comment" => found.push((place, n)),
            _ => {}
        }
    }
    found
}

/// Those of `names` that a value is made from: `load` in `cached(load)`.
fn mentioned<'s>(value: Node, names: &[(Node, &'s str, Option<Part>)], scopes: &Scopes<'s, '_>) -> HashSet<&'s str> {
    let names: HashSet<&str> = names.iter().map(|(_, name, _)| *name).collect();
    let mut found = HashSet::new();
    let mut stack = vec![value];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" {
            found.extend(names.get(scopes.text(n)));
        }
        // A function runs later, when the name already stands for this value.
        if !is_function_value(n) {
            stack.extend(children(n));
        }
    }
    found
}

/// The function a variable holds: `const read = load`, or one that a function of
/// the file hands back (`const { load } = make()`, `const load = made.load`).
fn origin<'s, 't>(
    scopes: &Scopes<'s, 't>,
    frame: usize,
    given: Given<'s, 't>,
    trail: &mut Vec<usize>,
) -> Option<Bound<'s, 't>> {
    let mut value = given.value;
    let mut part = given.part;
    if value.kind() == "member_expression" && part == Part::Whole {
        let object = value
            .child_by_field_name("object")
            .filter(|o| o.kind() == "identifier")?;
        part = Part::Key(scopes.text(value.child_by_field_name("property")?));
        let (_, Bound::Given(made)) = scopes.lookup(scopes.text(object), frame)? else {
            return None;
        };
        if made.part != Part::Whole {
            return None;
        }
        trail.push(made.name.id());
        value = made.value;
    }
    match value.kind() {
        "identifier" if part == Part::Whole => scopes.definition(scopes.text(value), frame, trail),
        "call_expression" => {
            let maker = value
                .child_by_field_name("function")
                .filter(|f| f.kind() == "identifier")?;
            match scopes.definition(scopes.text(maker), frame, trail)? {
                Bound::Function(maker) if !maker.kind().starts_with("generator") => {
                    scopes.returned(maker, part, trail, |maker| hands_back(maker, scopes))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// What the `return`s of a function hand back.
fn hands_back<'s, 't>(maker: Node<'t>, scopes: &Scopes<'s, 't>) -> Option<Made<'s, 't>> {
    let body = maker.child_by_field_name("body")?;
    // `const make = () => load`
    let short = Some(body).filter(|b| b.kind() != "statement_block");
    let mut values: Vec<Node> = short.map(unwrap).into_iter().collect();
    let mut stack = if short.is_some() { Vec::new() } else { vec![body] };
    while let Some(n) = stack.pop() {
        match n.kind() {
            "return_statement" => values.extend(children(n).first().copied().map(unwrap)),
            "class" | "class_declaration" | "function_declaration" | "generator_function_declaration" => {}
            _ if is_function_value(n) => {}
            _ => stack.extend(children(n)),
        }
    }
    let mut own = of_function(maker, scopes);
    declarations(body, scopes, &mut own);
    let own = own.settle();
    let mut blocks = HashMap::new();
    let mut made = Made::new();
    for value in values.into_iter().filter(|v| !matches!(v.kind(), "null" | "undefined")) {
        let mut parts = parts_of(value, scopes);
        // A block between the `return` and the body can have a name of its own.
        let mut around = value.parent();
        while let Some(block) = around.filter(|b| *b != body && body.start_byte() < b.start_byte()) {
            let hidden = blocks.entry(block.id()).or_insert_with(|| declared_in(block, scopes));
            parts.retain(|_, held| is_function_value(*held) || !hidden.contains(scopes.text(*held)));
            around = block.parent();
        }
        let bound = |held| match is_function_value(held) {
            true => Some(Bound::Function(held)),
            false => own.get(scopes.text(held)).copied(),
        };
        made.push(
            parts
                .into_iter()
                .filter_map(|(part, held)| Some((part, bound(held)?)))
                .collect(),
        );
    }
    Some(made)
}

/// The names and functions in a value that is written out: `load`, `{ load }`,
/// `[, load]`.
fn parts_of<'s, 't>(value: Node<'t>, scopes: &Scopes<'s, 't>) -> HashMap<Part<'s>, Node<'t>> {
    let mut parts = HashMap::from([(Part::Whole, value)]);
    let inside = children(value);
    // What `...rest` brings in can replace the rest or move it.
    let spread = inside.iter().any(|p| p.kind() == "spread_element");
    match value.kind() {
        "object" if !spread => {
            for p in inside {
                let (key, held) = match p.kind() {
                    "shorthand_property_identifier" => (Some(p), Some(p)),
                    "pair" => (p.child_by_field_name("key"), p.child_by_field_name("value").map(unwrap)),
                    _ => (None, None),
                };
                if let (Some(key), Some(held)) = (key, held) {
                    parts.entry(Part::Key(scopes.text(key))).or_insert(held);
                }
            }
        }
        "array" if !spread => parts.extend(elements(value).into_iter().map(|(i, p)| (Part::At(i), p))),
        _ => {}
    }
    parts.retain(|_, held| {
        matches!(held.kind(), "identifier" | "shorthand_property_identifier") || is_function_value(*held)
    });
    parts
}

/// The names that the statements directly in `block` declare.
fn declared_in<'s, 't>(block: Node<'t>, scopes: &Scopes<'s, 't>) -> HashSet<&'s str> {
    let mut found = Bindings::default();
    declarations(block, scopes, &mut found);
    found.all.into_iter().map(|(name, _)| name).collect()
}
