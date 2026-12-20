//! The scopes of TypeScript and JavaScript: every block has one, a function
//! holds the `var`s of all its blocks, and members of classes and objects are
//! never reached by a bare name. Types bind no value and are left out.

use super::{children, Bindings, Bound, Frame, Given, Made, Meanings, Part, Scopes};
use crate::typescript::{is_class_value, is_function_value, loads_module, unwrap};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

pub(crate) fn meanings(root: Node, src: &[u8], wanted: impl Iterator<Item = usize>) -> Meanings {
    let mut scopes = Scopes::new(src, wanted, origin);
    let mut found = Bindings::default();
    variables_of_function(root, &scopes, &mut found);
    declarations(root, &scopes, &mut found);
    scopes.within(frame(found), |s| walk_children(root, s));
    scopes.finish()
}

fn frame<'s, 't>(found: Bindings<'s, 't>) -> Frame<'s, 't> {
    Frame {
        names: found.settle(),
        ..Frame::default()
    }
}

fn walk_children<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    scopes.deeper(|s| {
        for child in children(node) {
            walk(child, s);
        }
    });
}

fn walk<'t>(node: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut found = Bindings::default();
    match node.kind() {
        "identifier" => scopes.see(node),
        // `patch(other)` with `load = other` in it: the function `load` of the
        // file is not always the one that is called.
        "assignment_expression" => {
            if let Some(left) = node.child_by_field_name("left") {
                let mut names = Bindings::default();
                pattern(left, scopes, node.child_by_field_name("right"), &mut names);
                for (name, _) in names.all {
                    let bound = scopes.lookup(name, scopes.frames.len());
                    scopes
                        .replaced
                        .extend(bound.and_then(|(_, b)| b.node()).map(|n| n.id()));
                }
            }
            walk_children(node, scopes);
        }
        "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "generator_function"
        | "arrow_function"
        | "method_definition" => {
            // The name of a function expression is known only inside of it.
            let own = node.child_by_field_name("name").filter(|_| is_function_value(node));
            if let Some(own) = own {
                found.add(scopes.text(own), Bound::Function(node));
            }
            scopes.within(frame(found), |s| {
                let inside = frame(of_function(node, s));
                s.within(inside, |s| walk_children(node, s));
            });
        }
        "class" => {
            if let Some(own) = node.child_by_field_name("name") {
                found.add(scopes.text(own), Bound::Class(node));
            }
            scopes.within(frame(found), |s| walk_children(node, s));
        }
        "statement_block" | "switch_body" | "class_static_block" | "for_statement" => {
            declarations(node, scopes, &mut found);
            scopes.within(frame(found), |s| walk_children(node, s));
        }
        "for_in_statement" => {
            if node.child_by_field_name("kind").is_some_and(|k| k.kind() != "var") {
                if let Some(left) = node.child_by_field_name("left") {
                    pattern(left, scopes, None, &mut found);
                }
            }
            scopes.within(frame(found), |s| walk_children(node, s));
        }
        "catch_clause" => {
            if let Some(error) = node.child_by_field_name("parameter") {
                pattern(error, scopes, None, &mut found);
            }
            scopes.within(frame(found), |s| walk_children(node, s));
        }
        _ => walk_children(node, scopes),
    }
}

/// What a function binds outside of its blocks: its parameters and its `var`s.
fn of_function<'s, 't>(node: Node<'t>, scopes: &Scopes<'s, 't>) -> Bindings<'s, 't> {
    let mut found = Bindings::default();
    // `x => x()` has a parameter without a list.
    if let Some(only) = node.child_by_field_name("parameter") {
        pattern(only, scopes, None, &mut found);
    }
    for p in node.child_by_field_name("parameters").map(children).unwrap_or_default() {
        pattern(p.child_by_field_name("pattern").unwrap_or(p), scopes, None, &mut found);
    }
    if let Some(body) = node.child_by_field_name("body") {
        variables_of_function(body, scopes, &mut found);
    }
    found
}

/// What the statements directly in a block declare, `var` left out.
fn declarations<'s, 't>(block: Node<'t>, scopes: &Scopes<'s, 't>, found: &mut Bindings<'s, 't>) {
    for statement in children(block) {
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
            // The declaration is inside of these.
            "export_statement" | "ambient_declaration" | "switch_case" | "switch_default" => {
                declarations(statement, scopes, found)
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
                    pattern(left, scopes, None, found);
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
        pattern(name, scopes, value, &mut names);
        let whole = name.kind() == "identifier";
        for (local, bound) in names.all {
            let bound = match value {
                Some(v) if loads_module(v, scopes.src) => Bound::Import(declarator, local),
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
/// `a[0]` bind nothing. `value` is what is assigned to it.
fn pattern<'s, 't>(target: Node<'t>, scopes: &Scopes<'s, 't>, value: Option<Node<'t>>, found: &mut Bindings<'s, 't>) {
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
