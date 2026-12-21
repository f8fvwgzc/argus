//! Kotlin: properties, those of the constructor too, parameters, variables, loops,
//! caught exceptions, and the checks that give a variable a narrower type.

use super::{child_of_kind, children, is_too_long, line_of, result_of, Known, Reader, Type, MAX_DEPTH, MAX_STEPS};
use std::collections::HashMap;
use tree_sitter::Node;

/// What runs a lambda on a value that is its `this`.
const WITH_OWN_THIS: &[&str] = &["apply", "run", "with"];

/// What gives a value to a lambda as `it`.
const GIVES_ITSELF: &[&str] = &["also", "let", "takeIf", "takeUnless"];

const TYPES: &[&str] = &["user_type", "nullable_type", "function_type", "parenthesized_type"];

/// The whole file: its aliases and properties can be used above them.
pub(super) fn file<'a>(r: &mut Reader<'a>, root: Node<'a>) {
    let mut aliases = HashMap::new();
    for alias in children(root).into_iter().filter(|c| c.kind() == "type_alias") {
        if let [name, .., written] = children(alias)[..] {
            let ty = type_of(r, written);
            aliases.insert(r.src.text(name), ty);
        }
    }
    r.generics.push(aliases);
    r.scopes.open_members();
    properties(r, root);
    inside(r, root);
}

fn walk<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    if r.depth > MAX_DEPTH {
        return;
    }
    r.depth += 1;
    match node.kind() {
        "annotation" | "file_annotation" | "import" | "package_header" | "type_alias" => {}
        "class_declaration" | "object_declaration" => class(r, node),
        "companion_object" => members(r, node),
        "object_literal" => {
            if let Some(bases) = child_of_kind(node, "delegation_specifiers") {
                walk(r, bases);
            }
            r.classes.push(super::Class { name: "", symbol: None });
            r.given_to_constructor.push(Vec::new());
            r.scopes.open_members();
            body(r, node);
            r.scopes.close();
            r.given_to_constructor.pop();
            r.classes.pop();
        }
        "function_declaration" => function(r, node),
        "secondary_constructor" => in_scope(r, |r| {
            parameters(r, node);
            inside(r, node);
        }),
        "property_declaration" => variable(r, node),
        "getter" | "setter" => in_scope(r, |r| inside(r, node)),
        "block" => in_scope(r, |r| inside(r, node)),
        "for_statement" => each(r, node),
        "catch_block" => in_scope(r, |r| {
            if let [name, written, ..] = children(node)[..] {
                let ty = type_of(r, written);
                r.scopes.bind(r.src.text(name), ty);
            }
            inside(r, node);
        }),
        "if_expression" => condition(r, node),
        "when_expression" => when(r, node),
        "binary_expression" => binary(r, node),
        "lambda_literal" => lambda(r, node),
        "call_expression" => call(r, node),
        _ => inside(r, node),
    }
    r.depth -= 1;
}

fn inside<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    children(node).into_iter().for_each(|child| walk(r, child));
}

fn in_scope<'a>(r: &mut Reader<'a>, walk: impl FnOnce(&mut Reader<'a>)) {
    r.scopes.open();
    walk(r);
    r.scopes.close();
}

fn class<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let class = r.src.class(node);
    let generics = generics(r, node);
    r.generics.push(generics);
    r.classes.push(class);
    r.scopes.open_members();
    let constructor = child_of_kind(node, "primary_constructor").and_then(|c| child_of_kind(c, "class_parameters"));
    let mut given = Vec::new();
    for parameter in constructor.map(children).unwrap_or_default() {
        let Some((name, ty)) = parameter_of(r, parameter) else {
            continue;
        };
        if child_of_kind(parameter, "val").is_some() || child_of_kind(parameter, "var").is_some() {
            r.field(name, &ty, line_of(parameter), is_private(parameter));
            r.scopes.bind(name, ty);
        } else {
            given.push((name, ty));
        }
    }
    // What the constructor takes is seen where the object is made and not in its
    // functions, where the name can be that of a property of a base class.
    in_scope(r, |r| {
        for (name, ty) in &given {
            r.scopes.bind(name, ty.clone());
        }
        let parts = [constructor, child_of_kind(node, "delegation_specifiers")];
        for part in parts.into_iter().flatten() {
            walk(r, part);
        }
    });
    r.given_to_constructor.push(given);
    body(r, node);
    r.given_to_constructor.pop();
    r.scopes.close();
    r.classes.pop();
    r.generics.pop();
}

/// What a class, an object or a companion has between its braces.
fn body<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let body = child_of_kind(node, "class_body").or_else(|| child_of_kind(node, "enum_class_body"));
    let Some(body) = body else { return };
    for member in children(body) {
        match member.kind() {
            "companion_object" => {
                if let Some(inner) = child_of_kind(member, "class_body") {
                    properties(r, inner);
                }
            }
            "enum_entry" => {
                let this = r.this();
                if let Some(name) = children(member).into_iter().find(|c| c.kind() == "identifier") {
                    r.scopes.bind(r.src.text(name), this);
                }
            }
            _ => {}
        }
    }
    properties(r, body);
    inside(r, body);
}

/// The functions and the code of a companion, whose properties the class has bound.
fn members<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    if let Some(body) = child_of_kind(node, "class_body") {
        inside(r, body);
    }
}

/// Binds the properties of a class or a file, also those a function above them uses.
fn properties<'a>(r: &mut Reader<'a>, body: Node<'a>) {
    for member in children(body)
        .into_iter()
        .filter(|m| m.kind() == "property_declaration")
    {
        let Some(declared) = child_of_kind(member, "variable_declaration") else {
            continue;
        };
        let Some(name) = children(declared).into_iter().find(|c| c.kind() == "identifier") else {
            continue;
        };
        let name = r.src.text(name);
        // `val Order.label: Label` is of the orders, and not of this class.
        if child_of_kind(member, "user_type").is_some() || child_of_kind(member, "nullable_type").is_some() {
            continue;
        }
        let ty = with_constructor(r, |r| declared_type(r, member, declared));
        r.field(name, &ty, line_of(declared), is_private(member));
        r.scopes.bind(name, ty);
    }
}

/// The names that the constructor takes are seen by what makes the object.
fn with_constructor<'a, T>(r: &mut Reader<'a>, read: impl FnOnce(&mut Reader<'a>) -> T) -> T {
    r.scopes.open();
    for (name, ty) in r.given_to_constructor.last().cloned().unwrap_or_default() {
        r.scopes.bind(name, ty);
    }
    let found = read(r);
    r.scopes.close();
    found
}

/// The type of a property or a variable: as it is written, or that of its value.
fn declared_type<'a>(r: &Reader<'a>, node: Node<'a>, declared: Node<'a>) -> Type {
    if let Some(written) = written_type(declared) {
        return type_of(r, written);
    }
    if let Some(delegate) = child_of_kind(node, "property_delegate") {
        return lazy(r, delegate);
    }
    value_of(node).map_or(Type::default(), |value| type_of_value(r, value))
}

fn written_type(node: Node) -> Option<Node> {
    children(node).into_iter().find(|c| TYPES.contains(&c.kind()))
}

/// The value of a declaration: what stands behind the `=`.
fn value_of(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).skip_while(|c| c.kind() != "=").nth(1);
    found
}

/// `by lazy { Order(1) }`: the last line of the lambda.
fn lazy<'a>(r: &Reader<'a>, delegate: Node<'a>) -> Type {
    let last = || {
        let call = child_of_kind(delegate, "call_expression")?;
        let name = children(call).first().copied()?;
        let lambda = child_of_kind(child_of_kind(call, "annotated_lambda")?, "lambda_literal")?;
        let last = children(lambda).last().copied()?;
        (r.src.text(name) == "lazy").then(|| type_of_value(r, last))
    };
    last().unwrap_or_default()
}

/// A local variable, or a property that is bound already: then only its code is read.
fn variable<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let is_property = node
        .parent()
        .is_some_and(|p| matches!(p.kind(), "class_body" | "enum_class_body" | "source_file"));
    if is_property {
        with_constructor(r, |r| inside(r, node));
        return;
    }
    inside(r, node);
    if let Some(several) = child_of_kind(node, "multi_variable_declaration") {
        names(r, several);
    }
    if let Some(declared) = child_of_kind(node, "variable_declaration") {
        let ty = declared_type(r, node, declared);
        if let Some(name) = children(declared).into_iter().find(|c| c.kind() == "identifier") {
            r.scopes.bind(r.src.text(name), ty);
        }
    }
}

/// `(key, value)`: what is taken apart. The type of a part is written only when it
/// stands behind the name.
fn names<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    for part in children(node) {
        if let Some(name) = children(part).into_iter().find(|c| c.kind() == "identifier") {
            let ty = written_type(part).map_or(Type::default(), |t| type_of(r, t));
            r.scopes.bind(r.src.text(name), ty);
        }
    }
}

fn function<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let generics = generics(r, node);
    r.generics.push(generics);
    let parts = children(node);
    let at = parts.iter().position(|c| c.kind() == "function_value_parameters");
    let (before, behind) = parts.split_at(at.unwrap_or(parts.len()));
    // `fun Order.label()`: what an order has comes before what is around the function.
    match before.iter().any(|c| TYPES.contains(&c.kind())) {
        true => r.scopes.open_with_own_this(),
        false => r.scopes.open(),
    }
    parameters(r, node);
    let written = behind.iter().find(|c| TYPES.contains(&c.kind()));
    let body = child_of_kind(node, "function_body");
    let value = body
        .and_then(|b| children(b).first().copied())
        .filter(|b| b.kind() != "block");
    let ty = match (written, value) {
        (Some(written), _) => type_of(r, *written),
        (None, Some(value)) => type_of_value(r, value),
        (None, None) => Type::default(),
    };
    // A function in a function is no member of the class.
    let is_local = node.parent().is_some_and(|p| p.kind() == "block");
    if !is_local {
        r.result(r.src.named(node), ty, line_of(node));
    }
    if let Some(body) = body {
        walk(r, body);
    }
    r.scopes.close();
    r.generics.pop();
}

fn parameters<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let given = child_of_kind(node, "function_value_parameters")
        .map(children)
        .unwrap_or_default();
    let mut is_vararg = false;
    for parameter in given {
        if parameter.kind() == "parameter_modifiers" {
            is_vararg = r.src.text(parameter).contains("vararg");
            continue;
        }
        if let Some((name, ty)) = parameter_of(r, parameter) {
            let ty = match std::mem::take(&mut is_vararg) {
                true => Type {
                    name: "Array".to_string(),
                    args: vec![ty],
                },
                false => ty,
            };
            r.scopes.bind(name, ty);
        }
    }
}

fn parameter_of<'a>(r: &Reader<'a>, node: Node<'a>) -> Option<(&'a str, Type)> {
    let name = children(node).into_iter().find(|c| c.kind() == "identifier")?;
    let ty = written_type(node).map_or(Type::default(), |t| type_of(r, t));
    Some((r.src.text(name), ty))
}

fn each<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let parts = children(node);
    let Some((declared, rest)) = parts.split_first() else {
        return;
    };
    if let Some(over) = rest.first() {
        walk(r, *over);
    }
    let one = rest
        .first()
        .map_or(Type::default(), |over| type_of_value(r, *over).one());
    in_scope(r, |r| {
        match declared.kind() {
            "variable_declaration" => {
                if let Some(name) = children(*declared).into_iter().find(|c| c.kind() == "identifier") {
                    let ty = written_type(*declared).map_or(one, |t| type_of(r, t));
                    r.scopes.bind(r.src.text(name), ty);
                }
            }
            _ => names(r, *declared),
        }
        rest.iter().skip(1).for_each(|part| walk(r, *part));
    });
}

/// `if (shape is Circle) { ... }`: in it, `shape` is a circle. After
/// `if (shape !is Circle) return` it is one from then on.
fn condition<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let Some(condition) = node.child_by_field_name("condition") else {
        return inside(r, node);
    };
    walk(r, condition);
    let branches = children(node).into_iter().filter(|c| c.id() != condition.id());
    // `if (a) else b()` has no first branch.
    let has_first = child_after(node, ")").is_some_and(|c| c.kind() != "else" && c.kind() != ";");
    let branches: Vec<Node> = branches.collect();
    for (n, branch) in branches.iter().enumerate() {
        let holds = n == 0 && has_first;
        let narrowed = narrowed(r, condition, holds);
        in_scope(r, |r| {
            narrowed.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
            walk(r, *branch);
        });
    }
    if has_first && branches.first().copied().is_some_and(leaves) {
        let narrowed = narrowed(r, condition, false);
        narrowed.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
    }
}

fn child_after<'a>(node: Node<'a>, token: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).skip_while(|c| c.kind() != token).nth(1);
    found
}

/// The variables that a condition gives another type when it holds, or when it does
/// not.
fn narrowed<'a>(r: &Reader<'a>, node: Node<'a>, holds: bool) -> Vec<(&'a str, Type)> {
    if is_too_long(node) {
        return Vec::new();
    }
    let of_parts = |holds: bool| {
        let parts = children(node).into_iter();
        parts.flat_map(|part| narrowed(r, part, holds)).collect()
    };
    let has = |sign: &str| child_of_kind(node, sign).is_some();
    match node.kind() {
        "is_expression" if has(if holds { "is" } else { "!is" }) => {
            let parts = (node.child_by_field_name("left"), node.child_by_field_name("right"));
            match parts {
                (Some(name), Some(ty)) if name.kind() == "identifier" => vec![(r.src.text(name), type_of(r, ty))],
                _ => Vec::new(),
            }
        }
        "parenthesized_expression" => of_parts(holds),
        "unary_expression" if has("!") => of_parts(!holds),
        // `a || b` says nothing of either when it holds, and `a && b` when it does not.
        "binary_expression" if has(if holds { "&&" } else { "||" }) => of_parts(holds),
        _ => Vec::new(),
    }
}

/// `shape is Circle && shape.radius()`: on the right side the left one holds.
fn binary<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let parts = (node.child_by_field_name("left"), node.child_by_field_name("right"));
    let (Some(left), Some(right)) = parts else {
        return inside(r, node);
    };
    walk(r, left);
    let narrowed = match () {
        _ if child_of_kind(node, "&&").is_some() => narrowed(r, left, true),
        _ if child_of_kind(node, "||").is_some() => narrowed(r, left, false),
        _ => Vec::new(),
    };
    in_scope(r, |r| {
        narrowed.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
        walk(r, right);
    });
}

/// Whether nothing behind it is reached.
fn leaves(node: Node) -> bool {
    match node.kind() {
        "return_expression" | "throw_expression" | "break_expression" | "continue_expression" => true,
        "block" => children(node)
            .last()
            .is_some_and(|last| last.kind() != "block" && leaves(*last)),
        _ => false,
    }
}

fn when<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    r.scopes.open();
    let mut subject = None;
    for part in children(node) {
        match part.kind() {
            "when_subject" => {
                inside(r, part);
                let parts = children(part);
                if let Some(declared) = child_of_kind(part, "variable_declaration") {
                    let name = children(declared).into_iter().find(|c| c.kind() == "identifier");
                    let ty = match written_type(declared) {
                        Some(written) => type_of(r, written),
                        None => parts.last().map_or(Type::default(), |v| type_of_value(r, *v)),
                    };
                    if let Some(name) = name {
                        subject = Some(r.src.text(name));
                        r.scopes.bind(r.src.text(name), ty);
                    }
                } else if let Some(name) = parts.first().filter(|p| p.kind() == "identifier") {
                    subject = Some(r.src.text(*name));
                }
            }
            "when_entry" => {
                let mut cursor = part.walk();
                let conditions: Vec<Node> = part.children_by_field_name("condition", &mut cursor).collect();
                // `is Circle, is Square ->` leaves open which of them it is.
                let narrowed = match (conditions.as_slice(), subject) {
                    ([only], Some(subject)) if only.kind() == "type_test" && child_of_kind(*only, "is").is_some() => {
                        let written = written_type(*only);
                        written.map(|t| vec![(subject, type_of(r, t))]).unwrap_or_default()
                    }
                    ([only], None) => narrowed(r, *only, true),
                    _ => Vec::new(),
                };
                conditions.iter().for_each(|c| walk(r, *c));
                in_scope(r, |r| {
                    narrowed.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
                    let rest = children(part).into_iter();
                    rest.filter(|c| !conditions.contains(c)).for_each(|c| walk(r, c));
                });
            }
            _ => walk(r, part),
        }
    }
    r.scopes.close();
}

fn lambda<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let given = r.given.take().unwrap_or_default();
    match std::mem::take(&mut r.has_own_this) {
        true => r.scopes.open_with_own_this(),
        false => r.scopes.open(),
    }
    match child_of_kind(node, "lambda_parameters") {
        None => r.scopes.bind("it", given),
        Some(parameters) => {
            let parts = children(parameters);
            for part in &parts {
                let name = children(*part).into_iter().find(|c| c.kind() == "identifier");
                match (part.kind(), name) {
                    ("variable_declaration", Some(name)) => {
                        let ty = match written_type(*part) {
                            Some(written) => type_of(r, written),
                            None if parts.len() == 1 => given.clone(),
                            None => Type::default(),
                        };
                        r.scopes.bind(r.src.text(name), ty);
                    }
                    _ => names(r, *part),
                }
            }
        }
    }
    let code = children(node).into_iter().filter(|c| c.kind() != "lambda_parameters");
    code.for_each(|c| walk(r, c));
    r.scopes.close();
}

fn call<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let parts = children(node);
    let Some((called, rest)) = parts.split_first() else {
        return;
    };
    let mut given = Type::default();
    let mut name = "";
    if let ("navigation_expression", [object, member]) = (called.kind(), &children(*called)[..]) {
        name = r.src.text(*member);
        if let Some(first) = first_of_chain(*object) {
            r.called_on(first, line_of(*member));
        } else if r.scopes.is_in_own_this() && starts_with_this(*object) {
            r.found.other_this.insert(line_of(*member));
        }
        given = match GIVES_ITSELF.contains(&name) {
            true => type_of_value(r, *object),
            false => type_of_value(r, *object).to_lambda(name),
        };
    } else if let Some(function) = plain_name(r, *called) {
        name = function;
    }
    walk(r, *called);
    for part in rest {
        if let Some(lambda) = child_of_kind(*part, "lambda_literal").filter(|_| part.kind() == "annotated_lambda") {
            r.given = Some(given.clone());
            r.has_own_this = WITH_OWN_THIS.contains(&name);
            walk(r, lambda);
        } else {
            walk(r, *part);
        }
    }
    // `require(shape is Circle)`
    if matches!(name, "check" | "require") {
        let first = rest
            .iter()
            .find(|p| p.kind() == "value_arguments")
            .map(|p| children(*p));
        let condition = first.and_then(|a| children(*a.first()?).first().copied());
        let narrowed = condition.map(|c| narrowed(r, c, true)).unwrap_or_default();
        narrowed.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
    }
}

/// `with` of `with(order) { ... }`, where the call that has the lambda calls a call.
fn plain_name<'a>(r: &Reader<'a>, node: Node<'a>) -> Option<&'a str> {
    let called = match node.kind() {
        "call_expression" => children(node).first().copied()?,
        _ => node,
    };
    (called.kind() == "identifier").then(|| r.src.text(called))
}

/// The name a chain starts with: `mapper` of `mapper.all()!!.first`.
fn first_of_chain(node: Node) -> Option<Node> {
    let mut node = node;
    loop {
        match node.kind() {
            "identifier" => return Some(node),
            // `order` of `order!!`, and no element of it.
            "unary_expression" if child_of_kind(node, "!!").is_none() => return None,
            "navigation_expression" | "call_expression" | "unary_expression" => {
                node = children(node).first().copied()?
            }
            _ => return None,
        }
    }
}

/// `this.data.load()`, without the label of a class (`this@Shop`).
fn starts_with_this(node: Node) -> bool {
    let mut node = node;
    loop {
        match node.kind() {
            "this_expression" => return children(node).is_empty(),
            "navigation_expression" | "call_expression" | "unary_expression" | "parenthesized_expression" => {
                match children(node).first() {
                    Some(first) => node = *first,
                    None => return false,
                }
            }
            _ => return false,
        }
    }
}

fn is_private(node: Node) -> bool {
    let modifiers = child_of_kind(node, "modifiers").map(children).unwrap_or_default();
    let mut visible = modifiers.into_iter().filter(|m| m.kind() == "visibility_modifier");
    visible.any(|m| child_of_kind(m, "private").is_some())
}

/// `T` of `<T : Order>` is an `Order`. Without a bound nothing is known of it.
fn generics<'a>(r: &Reader<'a>, node: Node<'a>) -> HashMap<&'a str, Type> {
    let mut found = HashMap::new();
    for parameter in child_of_kind(node, "type_parameters").map(children).unwrap_or_default() {
        if let Some(name) = child_of_kind(parameter, "identifier") {
            let ty = written_type(parameter).map_or(Type::default(), |t| type_of(r, t));
            found.insert(r.src.text(name), ty);
        }
    }
    found
}

fn type_of<'a>(r: &Reader<'a>, node: Node<'a>) -> Type {
    if is_too_long(node) {
        return Type::default();
    }
    match node.kind() {
        "user_type" => {
            let parts = children(node);
            let names: Vec<&str> = parts
                .iter()
                .filter(|c| c.kind() == "identifier")
                .map(|c| r.src.text(*c))
                .collect();
            let args = child_of_kind(node, "type_arguments").map(children).unwrap_or_default();
            let of = |arg: Node<'a>| written_type(arg).map_or(Type::default(), |t| type_of(r, t));
            let args: Vec<Type> = args.into_iter().map(of).collect();
            match names.as_slice() {
                [name] => {
                    let found = r.type_named(name);
                    let args = if args.is_empty() { found.args } else { args };
                    Type { name: found.name, args }
                }
                _ => Type {
                    name: names.join("."),
                    args,
                },
            }
        }
        "nullable_type" | "parenthesized_type" => written_type(node).map_or(Type::default(), |t| type_of(r, t)),
        _ => Type::default(),
    }
}

/// The type of a value, as far as the file says it.
fn type_of_value<'a>(r: &Reader<'a>, node: Node<'a>) -> Type {
    value_type(r, node, MAX_STEPS)
}

fn value_type<'a>(r: &Reader<'a>, node: Node<'a>, left: usize) -> Type {
    let Some(left) = left.checked_sub(1) else {
        return Type::default();
    };
    let first = || children(node).first().copied();
    let of_first = || first().map_or(Type::default(), |n| value_type(r, n, left));
    match node.kind() {
        "identifier" => r.type_of_variable(r.src.text(node)),
        "this_expression" if children(node).is_empty() && !r.scopes.is_in_own_this() => r.this(),
        "parenthesized_expression" => of_first(),
        "unary_expression" if child_of_kind(node, "!!").is_some() => of_first(),
        "as_expression" => written_type(node).map_or(Type::default(), |t| type_of(r, t)),
        "index_expression" => of_first().one(),
        // `find(id) ?: return`
        "binary_expression" if child_of_kind(node, "?:").is_some() => {
            let part = |name| node.child_by_field_name(name);
            let of = |name| part(name).map_or(Type::default(), |n| value_type(r, n, left));
            let (one, other) = (of("left"), of("right"));
            match part("right").is_some_and(leaves) || one == other {
                true => one,
                false => Type::default(),
            }
        }
        "if_expression" => {
            let condition = node.child_by_field_name("condition").map(|c| c.id());
            let branches = children(node).into_iter().filter(|c| Some(c.id()) != condition);
            let types: Vec<Type> = branches.map(|b| value_type(r, b, left)).collect();
            match types.as_slice() {
                [one, other] if one == other => one.clone(),
                _ => Type::default(),
            }
        }
        "call_expression" => {
            let called = first();
            let of_list = || {
                let called = called.filter(|c| c.kind() == "navigation_expression")?;
                let [object, member] = children(called)[..] else {
                    return None;
                };
                value_type(r, object, left).of_call(r.src.text(member))
            };
            of_list()
                .or_else(|| required(r, node, left))
                .or_else(|| list_of(r, node, left))
                .unwrap_or_else(|| result_of(written_value(r, node, left)))
        }
        _ => Type::default(),
    }
}

/// `requireNotNull(orders.find(1))` gives what it is given.
fn required<'a>(r: &Reader<'a>, node: Node<'a>, left: usize) -> Option<Type> {
    let name = children(node).first().copied().filter(|n| n.kind() == "identifier")?;
    if !matches!(r.src.text(name), "requireNotNull" | "checkNotNull") {
        return None;
    }
    let given = children(child_of_kind(node, "value_arguments")?).first().copied()?;
    Some(value_type(r, *children(given).last()?, left))
}

/// `listOf(Order(1))`, `mutableListOf<Order>()`
fn list_of<'a>(r: &Reader<'a>, node: Node<'a>, left: usize) -> Option<Type> {
    const MAKES_LISTS: &[&str] = &[
        "arrayListOf",
        "arrayOf",
        "listOf",
        "listOfNotNull",
        "mutableListOf",
        "mutableSetOf",
        "setOf",
    ];
    let name = children(node).first().copied().filter(|n| n.kind() == "identifier")?;
    if !MAKES_LISTS.contains(&r.src.text(name)) {
        return None;
    }
    let written = child_of_kind(node, "type_arguments").and_then(|a| written_type(children(a).first().copied()?));
    let of = match written {
        Some(written) => type_of(r, written),
        None => {
            let given = child_of_kind(node, "value_arguments").map(children).unwrap_or_default();
            let mut types: Vec<Type> = given
                .into_iter()
                .filter_map(|a| children(a).last().map(|v| value_type(r, *v, left)))
                .collect();
            types.dedup();
            match types.as_slice() {
                [only] => only.clone(),
                _ => Type::default(),
            }
        }
    };
    Some(Type {
        name: "List".to_string(),
        args: vec![of],
    })
}

/// A value as a fact has it: its type, and behind it what is read and called.
fn written_value<'a>(r: &Reader<'a>, node: Node<'a>, left: usize) -> Option<String> {
    let left = left.checked_sub(1)?;
    let first = children(node).first().copied();
    match node.kind() {
        "identifier" => r.first_of(r.src.text(node)),
        "this_expression" => {
            let is_own = children(node).is_empty() && !r.scopes.is_in_own_this() && !r.this().name.is_empty();
            is_own.then(|| "this".to_string())
        }
        "super_expression" => Some("super".to_string()),
        "parenthesized_expression" => written_value(r, first?, left),
        "unary_expression" if child_of_kind(node, "!!").is_some() => written_value(r, first?, left),
        "as_expression" => {
            let ty = type_of(r, written_type(node)?);
            Some(ty.noted().to_string()).filter(|name| !name.is_empty())
        }
        "navigation_expression" => {
            let [object, member] = children(node)[..] else {
                return None;
            };
            Some(format!("{}.{}", written_value(r, object, left)?, r.src.text(member)))
        }
        "call_expression" => {
            let called = first?;
            if called.kind() == "call_expression" {
                return None;
            }
            if called.kind() != "identifier" {
                return Some(format!("{}()", written_value(r, called, left)?));
            }
            let name = r.src.text(called);
            // A function that a variable holds, or one that what is `this` here may have.
            match r.scopes.find(name) {
                Known::No => Some(format!("{name}()")),
                Known::Type(_) | Known::Hidden => None,
            }
        }
        _ => None,
    }
}
