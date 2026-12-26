//! How TypeScript writes types. JavaScript writes none: there `new Store()` says what a
//! value is, and what a function returns says it of a call.

use super::super::types::{holds_others, is_later, Given, Reader, Source, Type};
use super::super::{has_token, Bound, Frame, Scopes};
use super::{children, objects};
use crate::typescript::{arguments, is_function_value, parameter, unwrap};
use argus_core::store::is_hook;
use std::collections::HashMap;
use tree_sitter::Node;

pub(super) static READER: Reader = Reader { written, value };

/// Types of the language that say nothing of a class of the repository.
const PLAIN: &[&str] = &[
    "BigInt",
    "Boolean",
    "Date",
    "Error",
    "Function",
    "Intl",
    "JSON",
    "Map",
    "Math",
    "Number",
    "Object",
    "Proxy",
    "ReadonlyMap",
    "Record",
    "RegExp",
    "String",
    "Symbol",
    "WeakMap",
    "WeakRef",
    "WeakSet",
];

/// What is written around a type and leaves its members as they are.
const AROUND: &[&str] = &["NonNullable", "Omit", "Partial", "Pick", "Readonly", "Required"];

fn inner<'t>(node: Node<'t>) -> Option<Node<'t>> {
    children(node).into_iter().find(|n| n.kind() != "comment")
}

fn written<'s, 't>(scopes: &mut Scopes<'s, 't>, node: Node<'t>, frames: usize) -> Type<'s> {
    let in_it = |scopes: &mut Scopes<'s, 't>| inner(node).map_or(Type::Unknown, |n| scopes.written(n, frames));
    match node.kind() {
        "type_annotation" | "parenthesized_type" | "readonly_type" | "constraint" => in_it(scopes),
        "type_identifier" => named(scopes, scopes.text(node), frames),
        "nested_type_identifier" => Type::Named(scopes.text(node).to_string()),
        "this_type" => scopes.this_class(frames),
        "literal_type" => match inner(node).map(|n| n.kind()) {
            Some("null" | "undefined") => Type::Nothing,
            _ => Type::Unknown,
        },
        "union_type" => Type::OneOf(children(node).into_iter().map(|n| scopes.written(n, frames)).collect()),
        "array_type" => Type::In("Array", Box::new(in_it(scopes))),
        "object_type" => {
            members(node, node.id(), "", scopes);
            Type::Own(node.id(), "")
        }
        "generic_type" => {
            let name = node.child_by_field_name("name").map_or("", |n| scopes.text(n));
            let first = node.child_by_field_name("type_arguments").and_then(inner);
            match first {
                Some(first) if AROUND.contains(&name) => scopes.written(first, frames),
                Some(first) if holds_others(name) => Type::In(name, Box::new(scopes.written(first, frames))),
                _ if name.contains('.') => Type::Named(name.to_string()),
                _ => named(scopes, name, frames),
            }
        }
        _ => Type::Unknown,
    }
}

/// The class or the interface of this name, or what an alias of it stands for.
fn named<'s>(scopes: &mut Scopes<'s, '_>, name: &'s str, frames: usize) -> Type<'s> {
    for scope in (0..frames.min(scopes.frames.len())).rev() {
        let frame = &scopes.frames[scope];
        if let Some(node) = frame.types.get(name).copied() {
            return match node.kind() {
                "interface_declaration" => Type::Own(node.id(), name),
                // `<T extends Store>`
                "type_parameter" => match node.child_by_field_name("constraint") {
                    Some(constraint) => scopes.stands_for(constraint, scope + 1),
                    None => Type::Unknown,
                },
                _ => match node.child_by_field_name("value") {
                    Some(shape) if shape.kind() == "object_type" => Type::Own(node.id(), name),
                    Some(all) if all.kind() == "intersection_type" => Type::Own(node.id(), ""),
                    Some(other) if node.child_by_field_name("type_parameters").is_none() => {
                        scopes.stands_for(other, scope + 1)
                    }
                    _ => Type::Unknown,
                },
            };
        }
        match frame.names.get(name) {
            Some(Bound::Class(node)) => return Type::Own(node.id(), name),
            Some(Bound::Import(..)) => return Type::Named(name.to_string()),
            // A variable is in the way of no type.
            _ => {}
        }
    }
    if PLAIN.contains(&name) || holds_others(name) || AROUND.contains(&name) {
        return Type::Unknown;
    }
    Type::Named(name.to_string())
}

fn value<'s, 't>(scopes: &mut Scopes<'s, 't>, node: Node<'t>, frames: usize) -> Type<'s> {
    let parts = children(node);
    let parts: Vec<Node> = parts.into_iter().filter(|n| n.kind() != "comment").collect();
    let first = parts.first().copied();
    let of_first = |scopes: &mut Scopes<'s, 't>| first.map_or(Type::Unknown, |n| scopes.value(n, frames));
    match node.kind() {
        "null" | "undefined" => Type::Nothing,
        "this" => scopes.this_class(frames),
        "identifier" => match scopes.lookup(scopes.text(node), frames) {
            Some((scope, bound)) if bound.is_variable() => scopes.variable(scope, scopes.text(node), node.start_byte()),
            _ => Type::Unknown,
        },
        "parenthesized_expression" | "non_null_expression" | "satisfies_expression" => of_first(scopes),
        "object" => scopes.types.held(node.id()).unwrap_or_default(),
        // `{ load() {} } as Api` is noted with its type, and `x as const` has none.
        "as_expression" => match (scopes.types.held(unwrap(node).id()), parts.get(1)) {
            (None, Some(class)) => scopes.written(*class, frames),
            (Some(object), _) => object,
            (None, None) => of_first(scopes),
        },
        "type_assertion" => match first.and_then(inner) {
            Some(class) => scopes.written(class, frames),
            None => Type::Unknown,
        },
        "await_expression" => Type::Awaited(Box::new(of_first(scopes))),
        "ternary_expression" => either(
            scopes,
            node.child_by_field_name("consequence"),
            node.child_by_field_name("alternative"),
            frames,
        ),
        "binary_expression" => match node.child_by_field_name("operator").map(|o| o.kind()) {
            Some("??" | "||") => either(
                scopes,
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
                frames,
            ),
            _ => Type::Unknown,
        },
        "assignment_expression" => match node.child_by_field_name("right") {
            Some(right) => scopes.value(right, frames),
            None => Type::Unknown,
        },
        "member_expression" => match (node.child_by_field_name("object"), node.child_by_field_name("property")) {
            (Some(object), Some(property)) => {
                let property = scopes.text(property);
                object_of(scopes, object, frames).field(property)
            }
            _ => Type::Unknown,
        },
        "subscript_expression" => match node.child_by_field_name("object") {
            Some(list) => Type::Each(Box::new(scopes.value(list, frames))),
            None => Type::Unknown,
        },
        "new_expression" => match node.child_by_field_name("constructor") {
            Some(class) => made(scopes, class, frames),
            None => Type::Unknown,
        },
        // `createSlice({ ... })` is noted with what it has.
        "call_expression" => match scopes.types.held(node.id()) {
            Some(object) => object,
            None => called(scopes, node, frames),
        },
        _ => Type::Unknown,
    }
}

fn either<'s, 't>(scopes: &mut Scopes<'s, 't>, a: Option<Node<'t>>, b: Option<Node<'t>>, frames: usize) -> Type<'s> {
    let both = [a, b].into_iter().flatten();
    Type::OneOf(both.map(|n| scopes.value(n, frames)).collect())
}

/// What a member is asked of: an object, or the class itself (`Store.open()`).
fn object_of<'s, 't>(scopes: &mut Scopes<'s, 't>, object: Node<'t>, frames: usize) -> Type<'s> {
    if object.kind() == "identifier" {
        let name = scopes.text(object);
        if let Some((_, Bound::Class(node))) = scopes.lookup(name, frames) {
            return Type::Own(node.id(), name);
        }
    }
    scopes.value(object, frames)
}

/// The object that `new` makes.
fn made<'s>(scopes: &Scopes<'s, '_>, class: Node, frames: usize) -> Type<'s> {
    let Some((root, name)) = dotted(class, scopes) else {
        return Type::Unknown;
    };
    match scopes.lookup(root, frames) {
        Some((_, Bound::Class(node))) if root == name => Type::Own(node.id(), name),
        Some((_, Bound::Class(_) | Bound::Import(..))) => Type::Named(name.to_string()),
        Some(_) => Type::Unknown,
        None if PLAIN.contains(&name) || holds_others(name) => Type::Unknown,
        None => Type::Named(name.to_string()),
    }
}

/// The type of what a call gives.
fn called<'s, 't>(scopes: &mut Scopes<'s, 't>, call: Node<'t>, frames: usize) -> Type<'s> {
    let Some(function) = call.child_by_field_name("function") else {
        return Type::Unknown;
    };
    if function.kind() == "identifier" {
        let name = scopes.text(function);
        return match scopes.lookup(name, frames) {
            Some((_, Bound::Function(function))) => Type::Call(function.id()),
            Some((_, bound)) if is_told_elsewhere(bound, scopes) => given_by(name, call, scopes),
            // `get()` in a store
            Some((_, Bound::Given(given))) => {
                let get = scopes.types.state_of(given.value.id());
                get.map_or(Type::Unknown, Type::Returned)
            }
            _ => Type::Unknown,
        };
    }
    let (Some(object), Some(method)) = (
        function.child_by_field_name("object"),
        function.child_by_field_name("property"),
    ) else {
        return Type::Unknown;
    };
    let method = scopes.text(method);
    if let Some((root, written)) = dotted(object, scopes) {
        if let Some((_, bound)) = scopes.lookup(root, frames) {
            if is_told_elsewhere(bound, scopes) {
                return given_by(&format!("{written}.{method}"), call, scopes);
            }
        }
    }
    object_of(scopes, object, frames).result(method)
}

/// Whether not this walk but the resolver knows what a name gives: that of an import, and
/// that of a store, which gives what the library makes of it.
fn is_told_elsewhere(bound: Bound, scopes: &Scopes) -> bool {
    match bound {
        Bound::Import(..) => true,
        Bound::Given(given) => scopes.types.stores.contains(&given.name.id()),
        _ => false,
    }
}

/// What the function of this name gives that is called here. A store gives the part of it
/// that it is asked for, and which hook is a store is known where it is made. So all are
/// noted with that part: `.items` with `useCart((s) => s.items)`, and `_` when it is given
/// something else that can be a function.
fn given_by<'s>(name: &str, call: Node, scopes: &Scopes<'s, '_>) -> Type<'s> {
    let whole = Type::Returned(name.to_string());
    let given = arguments(call).into_iter().next();
    let Some(given) = given.filter(|_| is_hook(name.rsplit('.').next().unwrap_or(name))) else {
        return whole;
    };
    let selector = in_shallow(given, scopes).unwrap_or(given);
    let body = selector.child_by_field_name("body").map(unwrap);
    let part = match (selector.kind(), body) {
        ("object" | "array" | "string" | "template_string" | "number", _) => return whole,
        ("true" | "false" | "null" | "undefined", _) => return whole,
        ("arrow_function", Some(body)) => part_of(body, selector, scopes),
        _ => None,
    };
    let of = match part.as_deref() {
        Some("") => return whole,
        part => Type::Member(format!("{name}({})", part.unwrap_or("_"))),
    };
    match body.filter(|b| b.kind() == "object") {
        Some(object) => Type::Picked(picked(name, object, selector, scopes), Box::new(of)),
        None => of,
    }
}

/// The parts of a store that a selector puts in an object. Only a store has a `getState`.
fn picked<'s>(name: &str, object: Node, selector: Node, scopes: &Scopes<'s, '_>) -> Vec<(&'s str, Type<'s>)> {
    let mut parts = Vec::new();
    for node in children(object) {
        let (key, value) = match node.kind() {
            // It can have all of these, too.
            "spread_element" => {
                parts.clear();
                continue;
            }
            "shorthand_property_identifier" => (Some(node), Some(node)),
            _ => (node.child_by_field_name("key"), node.child_by_field_name("value")),
        };
        let part = value.and_then(|value| part_of(unwrap(value), selector, scopes));
        if let (Some(key), Some(part)) = (key, part.filter(|part| !part.is_empty())) {
            parts.push((scopes.text(key), Type::Member(format!("{name}.getState(){part}"))));
        }
    }
    parts
}

/// The selector in `useShallow((s) => [s.items])`, which only says when to draw again.
fn in_shallow<'t>(given: Node<'t>, scopes: &Scopes) -> Option<Node<'t>> {
    let name = given.child_by_field_name("function")?;
    let Some((_, Bound::Import(import, _))) = scopes.lookup(scopes.text(name), scopes.frames.len()) else {
        return None;
    };
    let original = scopes.text(import.child_by_field_name("name")?);
    let mut statement = import;
    while statement.kind() != "import_statement" {
        statement = statement.parent()?;
    }
    let library = scopes.text(statement.child_by_field_name("source")?);
    let is_it = original == "useShallow" && library.trim_matches(['"', '\'']).starts_with("zustand/");
    arguments(given).into_iter().next().filter(|_| is_it)
}

/// The part of the state that is written in a selector: `.cart.items` for the body of
/// `(s) => s.cart.items`, `.clear` for that of `({ clear }) => clear`, "" for all of it.
fn part_of(node: Node, selector: Node, scopes: &Scopes) -> Option<String> {
    let (root, written) = match node.kind() {
        "shorthand_property_identifier" => (scopes.text(node), scopes.text(node)),
        _ => dotted(node, scopes)?,
    };
    let behind = &written[root.len()..];
    if let Some(state) = parameter(selector, 0) {
        return (scopes.text(state) == root).then(|| behind.to_string());
    }
    let first = children(selector.child_by_field_name("parameters")?)
        .into_iter()
        .next()?;
    let pattern = first.child_by_field_name("pattern").unwrap_or(first);
    let key = children(pattern).into_iter().find_map(|part| match part.kind() {
        "shorthand_property_identifier_pattern" => Some(part).filter(|p| scopes.text(*p) == root),
        "pair_pattern" => {
            let local = part.child_by_field_name("value")?;
            part.child_by_field_name("key").filter(|_| scopes.text(local) == root)
        }
        _ => None,
    })?;
    Some(format!(".{}{behind}", scopes.text(key)))
}

/// `shop.money` as it is written, and the name it starts with.
pub(super) fn dotted<'s>(node: Node, scopes: &Scopes<'s, '_>) -> Option<(&'s str, &'s str)> {
    let mut root = node;
    while root.kind() == "member_expression" {
        root = root.child_by_field_name("object")?;
    }
    let written = scopes.text(node);
    let plain = written
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '#' | '.'));
    (root.kind() == "identifier" && plain).then(|| (scopes.text(root), written))
}

/// The type parameters of a function, a class or a type, by their names.
pub(super) fn parameters<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>) -> HashMap<&'s str, Node<'t>> {
    let list = node.child_by_field_name("type_parameters");
    list.map(children)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| Some((scopes.text(p.child_by_field_name("name")?), p)))
        .collect()
}

/// What `for (const store of stores)` gives. `in` gives names.
pub(super) fn each<'t>(node: Node<'t>) -> Source<'t> {
    let of = node.child_by_field_name("operator").is_some_and(|o| o.kind() == "of");
    let list = node.child_by_field_name("right").filter(|_| of);
    list.map_or(Source::Unknown, Source::Each)
}

/// A parameter: what is written, or its default value.
pub(super) fn of_parameter<'t>(parameter: Node<'t>) -> Source<'t> {
    let written = parameter.child_by_field_name("type").map(Source::Written);
    let default = parameter.child_by_field_name("value").map(Source::Value);
    written.or(default).unwrap_or(Source::Unknown)
}

/// `const store: Store = ...`. One without a value is nothing yet.
pub(super) fn of_declarator<'t>(declarator: Node<'t>) -> Source<'t> {
    let written = declarator.child_by_field_name("type");
    let value = declarator.child_by_field_name("value");
    match (written, value) {
        (Some(written), Some(value)) if unwrap(value).kind() == "object" => Source::Literal(unwrap(value), written),
        (Some(written), _) => Source::Written(written),
        (None, Some(value)) => Source::Value(value),
        (None, None) => Source::Nothing,
    }
}

fn line(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

/// The body of a function begins. Gives the function of the module that was read before,
/// for [`ends`]. These do not call each other around the body: a file can have many
/// functions inside of functions, and the walk calls itself for each.
pub(super) fn begins<'s>(node: Node, scopes: &mut Scopes<'s, '_>) -> &'s str {
    let is_plain = !node.kind().starts_with("generator") && !has_token(node, "*");
    scopes.types.begins(is_plain);
    let maker = scopes.types.functions.get(&node.id()).copied().unwrap_or("");
    std::mem::replace(&mut scopes.types.maker, maker)
}

/// The body ends, and it is noted what the function returns.
pub(super) fn ends<'s, 't>(node: Node<'t>, around: &'s str, scopes: &mut Scopes<'s, 't>) {
    let given = scopes.types.ends();
    scopes.types.maker = around;
    returns(node, given, scopes);
}

/// `return new Store();`
pub(super) fn given<'t>(statement: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    if let Some(value) = inner(statement) {
        gives(value, scopes);
    }
}

/// `() => new Store()`
pub(super) fn given_at_once<'t>(function: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let body = function.child_by_field_name("body");
    if let Some(value) = body.filter(|body| body.kind() != "statement_block") {
        gives(value, scopes);
    }
}

/// Notes what a function gives in one place.
fn gives<'t>(value: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    if !scopes.types.is_giving() {
        return;
    }
    let (maker, object) = (scopes.types.maker, unwrap(value));
    if object.kind() == "object" && !maker.is_empty() {
        objects::handed_back(maker, object, scopes);
    }
    let of = scopes.value(value, scopes.frames.len());
    scopes.types.gives(of, object.kind() != "this");
}

/// Notes what a function returns: the type that is written, or what its `return`s give when
/// all of them give the same. A getter is a field of its class.
fn returns<'s, 't>(node: Node<'t>, given: Option<Given<'s>>, scopes: &mut Scopes<'s, 't>) {
    if node.kind() == "method_definition" && has_token(node, "get") {
        return;
    }
    let written = node.child_by_field_name("return_type");
    let is_own = match written {
        Some(written) => names_this(written),
        None => given.as_ref().is_some_and(|given| !given.is_other),
    };
    let written = written.map(|written| scopes.written(written, scopes.frames.len()));
    let is_async = has_token(node, "async");
    let given = given.map(|given| {
        let says_something = |of: &Type| *of != Type::Nothing;
        given.types.into_iter().filter(says_something).collect::<Vec<_>>()
    });
    if written.is_none() {
        scopes.types.unwritten.insert(node.id());
    }
    let of = match (written, given) {
        (Some(of), Some(given)) => match (of, given.as_slice()) {
            // What the object literal does not say, the type does.
            (Type::In(name, of), [Type::Object(object, place, _)]) if is_later(name) => {
                Type::In(name, Box::new(Type::Object(*object, place.clone(), of)))
            }
            (of, [Type::Object(object, place, _)]) => Type::Object(*object, place.clone(), Box::new(of)),
            (of, _) => of,
        },
        (Some(of), None) => of,
        (None, Some(given)) if is_async => Type::In("Promise", Box::new(Type::OneOf(given))),
        (None, Some(given)) => Type::OneOf(given),
        (None, None) => return,
    };
    scopes.types.returns(node.id(), line(node), of, is_own, false);
}

/// Whether a type names the class it is written in: `Promise<this>`.
fn names_this(written: Node) -> bool {
    let mut stack = vec![written];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "this_type" => return true,
            "object_type" => {}
            _ => stack.extend(children(n)),
        }
    }
    false
}

/// Notes what the body of a class says of its fields and its methods.
pub(super) fn class<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let name = node.child_by_field_name("name").map_or("", |n| scopes.text(n));
    scopes.types.class(node.id(), name);
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let class = node.id();
    for member in children(body) {
        let Some(named) = member
            .child_by_field_name("name")
            .or_else(|| member.child_by_field_name("property"))
        else {
            continue;
        };
        let name = scopes.text(named);
        let written = member.child_by_field_name("type");
        let value = member.child_by_field_name("value");
        match member.kind() {
            "public_field_definition" | "field_definition" => match (written, value) {
                (Some(written), _) => field(class, name, line(member), written, scopes),
                (None, Some(function)) if is_function_value(function) => {
                    scopes.types.method(class, name, function.id());
                }
                (None, Some(value)) => {
                    let of = scopes.value(value, scopes.frames.len());
                    let checked = scopes.types.checked && of != Type::Nothing;
                    scopes.types.field(class, name, line(member), of, checked);
                }
                (None, None) => {}
            },
            "method_definition" if has_token(member, "get") => {
                if let Some(written) = member.child_by_field_name("return_type") {
                    field(class, name, line(member), written, scopes);
                }
            }
            "method_definition" => {
                scopes.types.method(class, name, member.id());
                if name == "constructor" {
                    parameter_properties(member, class, scopes);
                }
            }
            "abstract_method_signature" => declared(member, class, name, scopes),
            _ => {}
        }
    }
}

/// `constructor(private readonly store: Store)` declares a field too.
fn parameter_properties<'t>(constructor: Node<'t>, class: usize, scopes: &mut Scopes<'_, 't>) {
    let list = constructor.child_by_field_name("parameters");
    for p in list.map(children).unwrap_or_default() {
        let declares = children(p).iter().any(|c| c.kind() == "accessibility_modifier") || has_token(p, "readonly");
        let (Some(name), Some(written)) = (
            p.child_by_field_name("pattern").filter(|n| n.kind() == "identifier"),
            p.child_by_field_name("type"),
        ) else {
            continue;
        };
        if declares {
            field(class, scopes.text(name), line(p), written, scopes);
        }
    }
}

fn field<'s, 't>(class: usize, name: &'s str, line: i64, written: Node<'t>, scopes: &mut Scopes<'s, 't>) {
    let of = scopes.written(written, scopes.frames.len());
    scopes.types.field(class, name, line, of, true);
}

/// Notes the fields and the methods that an interface or an object type writes down.
fn members<'s, 't>(shape: Node<'t>, class: usize, name: &'s str, scopes: &mut Scopes<'s, 't>) {
    scopes.types.class(class, name);
    for member in children(shape) {
        let Some(named) = member.child_by_field_name("name") else {
            continue;
        };
        let name = scopes.text(named);
        match (member.kind(), member.child_by_field_name("type")) {
            ("property_signature", Some(written)) => field(class, name, line(member), written, scopes),
            ("method_signature", _) => declared(member, class, name, scopes),
            _ => {}
        }
    }
}

/// A method that has no body.
fn declared<'s, 't>(method: Node<'t>, class: usize, name: &'s str, scopes: &mut Scopes<'s, 't>) {
    scopes.types.method(class, name, method.id());
    let own = Frame {
        types: parameters(method, scopes),
        ..Frame::default()
    };
    scopes.within(own, |s| returns(method, None, s));
}

/// Notes what an interface or an alias says of the objects it stands for.
pub(super) fn shape<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let name = node.child_by_field_name("name").map_or("", |n| scopes.text(n));
    if let Some(body) = node.child_by_field_name("body") {
        members(body, node.id(), name, scopes);
        return;
    }
    match node.child_by_field_name("value") {
        Some(shape) if shape.kind() == "object_type" => members(shape, node.id(), name, scopes),
        // `Base & { store: Store }` has the field, and others that are not seen here.
        Some(all) if all.kind() == "intersection_type" => {
            for shape in children(all).into_iter().filter(|n| n.kind() == "object_type") {
                members(shape, node.id(), "", scopes);
            }
        }
        _ => {}
    }
}

/// Notes `this.store = ...` in a method.
pub(super) fn field_of_this<'t>(left: Node<'t>, value: Option<Node<'t>>, scopes: &mut Scopes<'_, 't>) {
    let object = left.child_by_field_name("object").filter(|o| o.kind() == "this");
    let (Some(_), Some(property), Some(value)) = (object, left.child_by_field_name("property"), value) else {
        return;
    };
    if let Type::Own(class, _) = scopes.this_class(scopes.frames.len()) {
        let of = scopes.value(value, scopes.frames.len());
        let name = scopes.text(property);
        scopes.types.field(class, name, line(left), of, false);
    }
}
