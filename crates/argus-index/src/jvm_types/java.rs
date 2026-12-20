//! Java: fields, parameters, variables, loops, resources, caught exceptions,
//! patterns, the components of records, and what Lombok makes of a field.

use super::{child_of_kind, children, is_too_long, line_of, result_of, Known, Reader, Type, MAX_DEPTH, MAX_STEPS};
use std::collections::HashMap;
use tree_sitter::Node;

/// The annotations of Lombok that make a field `log`, and its type.
const LOGS: &[(&str, &str)] = &[
    ("CommonsLog", "org.apache.commons.logging.Log"),
    ("Flogger", "com.google.common.flogger.FluentLogger"),
    ("JBossLog", "org.jboss.logging.Logger"),
    ("Log", "java.util.logging.Logger"),
    ("Log4j", "org.apache.log4j.Logger"),
    ("Log4j2", "org.apache.logging.log4j.Logger"),
    ("Slf4j", "org.slf4j.Logger"),
    ("XSlf4j", "org.slf4j.ext.XLogger"),
];

/// The annotations of Lombok that let other classes read a private field.
const GETTERS: &[&str] = &["Data", "Getter", "Value"];

pub(super) fn walk<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    if r.depth > MAX_DEPTH {
        return;
    }
    r.depth += 1;
    match node.kind() {
        "annotation" | "marker_annotation" | "import_declaration" | "package_declaration" => {}
        "class_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration" => class(r, node),
        "method_declaration" | "constructor_declaration" | "compact_constructor_declaration" => method(r, node),
        "class_body" => body(r, node),
        "field_declaration" | "constant_declaration" => {
            for declarator in declarators(node) {
                if let Some(value) = declarator.child_by_field_name("value") {
                    walk(r, value);
                }
            }
        }
        "block" | "constructor_body" | "switch_block" => {
            r.scopes.open();
            for child in children(node) {
                match child.kind() {
                    "switch_block_statement_group" => children(child).into_iter().for_each(|c| statement(r, c)),
                    _ => statement(r, child),
                }
            }
            r.scopes.close();
        }
        "switch_rule" => in_scope(r, |r| inside(r, node)),
        "local_variable_declaration" => variables(r, node),
        "if_statement" => condition(r, node),
        "for_statement" => in_scope(r, |r| {
            children(node).into_iter().for_each(|child| walk(r, child));
        }),
        "enhanced_for_statement" => each(r, node),
        "try_with_resources_statement" => resources(r, node),
        "catch_clause" => in_scope(r, |r| {
            if let Some(caught) = child_of_kind(node, "catch_formal_parameter") {
                let types = child_of_kind(caught, "catch_type").map(children).unwrap_or_default();
                let ty = match types.as_slice() {
                    [only] => type_of(r, *only),
                    _ => Type::default(),
                };
                let name = r.src.named(caught);
                r.scopes.bind(name, ty);
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk(r, body);
            }
        }),
        "instanceof_expression" => {
            inside(r, node);
            if let (Some(name), Some(ty)) = (node.child_by_field_name("name"), node.child_by_field_name("right")) {
                let ty = type_of(r, ty);
                r.scopes.bind(r.src.text(name), ty);
            }
        }
        // `case Circle c`, `case Line(Point from, var to)`
        "type_pattern" | "record_pattern_component" => {
            if let [.., ty, name] = children(node)[..] {
                if name.kind() == "identifier" {
                    let ty = written_type(r, ty, None);
                    r.scopes.bind(r.src.text(name), ty);
                }
            }
            inside(r, node);
        }
        "lambda_expression" => lambda(r, node),
        "method_invocation" => call(r, node),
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

/// A statement of a block. The variables it declares stay for the next ones. The
/// name of a pattern ends with it, but for `if (!(shape instanceof Circle c)) return;`.
fn statement<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    match node.kind() {
        "local_variable_declaration" | "if_statement" | "switch_label" | "class_declaration" => walk(r, node),
        _ => in_scope(r, |r| walk(r, node)),
    }
}

fn class<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let class = r.src.class(node);
    let generics = generics(r, node);
    r.generics.push(generics);
    r.classes.push(class);
    r.scopes.open_members();
    let annotations = annotations(r, node);
    if let Some((_, ty)) = LOGS.iter().find(|(name, _)| annotations.contains(name)) {
        r.scopes.bind("log", Type::named(*ty));
    }
    // What a record is made of can be read by everyone.
    for component in node.child_by_field_name("parameters").map(children).unwrap_or_default() {
        if let Some((name, ty)) = parameter(r, component) {
            r.field(name, &ty, line_of(component), false);
            r.scopes.bind(name, ty);
        }
    }
    let is_read = annotations.iter().any(|a| GETTERS.contains(a));
    if let Some(body) = node.child_by_field_name("body") {
        fields(r, body, is_read);
        members(body).into_iter().for_each(|member| walk(r, member));
    }
    r.scopes.close();
    r.classes.pop();
    r.generics.pop();
}

/// The body of an anonymous class.
fn body<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    r.classes.push(super::Class { name: "", symbol: None });
    r.scopes.open_members();
    fields(r, node, false);
    members(node).into_iter().for_each(|member| walk(r, member));
    r.scopes.close();
    r.classes.pop();
}

fn members(body: Node) -> Vec<Node> {
    let of = |member: Node<'_>| member.kind() == "enum_body_declarations";
    let all = children(body);
    all.into_iter()
        .flat_map(|m| if of(m) { children(m) } else { vec![m] })
        .collect()
}

/// Binds the fields of a class, also those a method above them uses.
fn fields<'a>(r: &mut Reader<'a>, body: Node<'a>, is_read: bool) {
    for member in members(body) {
        match member.kind() {
            "enum_constant" => {
                let this = r.this();
                r.scopes.bind(r.src.named(member), this);
            }
            "field_declaration" | "constant_declaration" => {
                let Some(written) = member.child_by_field_name("type") else {
                    continue;
                };
                let is_read = is_read || annotations(r, member).iter().any(|a| GETTERS.contains(a));
                let modifiers = child_of_kind(member, "modifiers");
                let is_private = modifiers.is_some_and(|m| child_of_kind(m, "private").is_some()) && !is_read;
                for declarator in declarators(member) {
                    let ty = with_dimensions(type_of(r, written), declarator);
                    let name = r.src.named(declarator);
                    r.field(name, &ty, line_of(declarator), is_private);
                    r.scopes.bind(name, ty);
                }
            }
            _ => {}
        }
    }
}

fn method<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let generics = generics(r, node);
    r.generics.push(generics);
    if let Some(written) = node.child_by_field_name("type") {
        let ty = type_of(r, written);
        r.result(r.src.named(node), ty, line_of(node));
    }
    r.scopes.open();
    for node in node.child_by_field_name("parameters").map(children).unwrap_or_default() {
        if let Some((name, ty)) = parameter(r, node) {
            r.scopes.bind(name, ty);
        }
    }
    if let Some(body) = node.child_by_field_name("body") {
        walk(r, body);
    }
    r.scopes.close();
    r.generics.pop();
}

fn parameter<'a>(r: &Reader<'a>, node: Node<'a>) -> Option<(&'a str, Type)> {
    match node.kind() {
        "formal_parameter" => {
            let ty = written_type(r, node.child_by_field_name("type")?, None);
            Some((r.src.named(node), with_dimensions(ty, node)))
        }
        // `Order... orders` is an array.
        "spread_parameter" => {
            let declarator = child_of_kind(node, "variable_declarator")?;
            let written = children(node)
                .into_iter()
                .find(|c| !matches!(c.kind(), "modifiers" | "variable_declarator"))?;
            Some((r.src.named(declarator), array_of(type_of(r, written))))
        }
        _ => None,
    }
}

fn variables<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let Some(written) = node.child_by_field_name("type") else {
        return;
    };
    for declarator in declarators(node) {
        let value = declarator.child_by_field_name("value");
        if let Some(value) = value {
            in_scope(r, |r| walk(r, value));
        }
        let ty = with_dimensions(written_type(r, written, value), declarator);
        r.scopes.bind(r.src.named(declarator), ty);
    }
}

/// `if (shape instanceof Circle c) { ... }`: `c` is there when the condition holds.
/// After `if (!(shape instanceof Circle c)) return;` it is there from then on.
fn condition<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let condition = node.child_by_field_name("condition");
    let names = |r: &Reader<'a>, holds: bool| condition.map_or(Vec::new(), |c| patterns(r, c, holds));
    if let Some(condition) = condition {
        in_scope(r, |r| walk(r, condition));
    }
    for (branch, holds) in [("consequence", true), ("alternative", false)] {
        let Some(branch) = node.child_by_field_name(branch) else {
            continue;
        };
        let names = names(r, holds);
        in_scope(r, |r| {
            names.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
            walk(r, branch);
        });
    }
    if node.child_by_field_name("consequence").is_some_and(leaves) {
        let names = names(r, false);
        names.into_iter().for_each(|(name, ty)| r.scopes.bind(name, ty));
    }
}

/// The names that the patterns of a condition give when it holds, or when it does not.
fn patterns<'a>(r: &Reader<'a>, node: Node<'a>, holds: bool) -> Vec<(&'a str, Type)> {
    if is_too_long(node) {
        return Vec::new();
    }
    let of_parts = |holds: bool| {
        let parts = children(node).into_iter();
        parts.flat_map(|part| patterns(r, part, holds)).collect()
    };
    let has = |sign: &str| child_of_kind(node, sign).is_some();
    match node.kind() {
        "instanceof_expression" if holds => {
            match (node.child_by_field_name("name"), node.child_by_field_name("right")) {
                (Some(name), Some(ty)) => vec![(r.src.text(name), type_of(r, ty))],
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

/// Whether nothing behind the statement is reached from it.
fn leaves(node: Node) -> bool {
    match node.kind() {
        "return_statement" | "throw_statement" | "break_statement" | "continue_statement" | "yield_statement" => true,
        "block" => children(node)
            .last()
            .is_some_and(|last| last.kind() != "block" && leaves(*last)),
        _ => false,
    }
}

fn each<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let value = node.child_by_field_name("value");
    if let Some(value) = value {
        walk(r, value);
    }
    let ty = match node.child_by_field_name("type") {
        Some(written) if r.src.text(written) == "var" => value.map_or(Type::default(), |v| type_of_value(r, v).one()),
        Some(written) => type_of(r, written),
        None => Type::default(),
    };
    in_scope(r, |r| {
        r.scopes.bind(r.src.named(node), ty);
        if let Some(body) = node.child_by_field_name("body") {
            walk(r, body);
        }
    });
}

fn resources<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    in_scope(r, |r| {
        for resource in node.child_by_field_name("resources").map(children).unwrap_or_default() {
            let value = resource.child_by_field_name("value");
            if let Some(value) = value {
                walk(r, value);
            }
            if let Some(written) = resource.child_by_field_name("type") {
                let ty = written_type(r, written, value);
                r.scopes.bind(r.src.named(resource), ty);
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            walk(r, body);
        }
    });
    let rest = children(node).into_iter();
    rest.filter(|c| matches!(c.kind(), "catch_clause" | "finally_clause"))
        .for_each(|clause| walk(r, clause));
}

fn lambda<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let given = r.given.take().unwrap_or_default();
    in_scope(r, |r| {
        match node.child_by_field_name("parameters") {
            Some(only) if only.kind() == "identifier" => r.scopes.bind(r.src.text(only), given),
            Some(several) => {
                for parameter in children(several) {
                    match self::parameter(r, parameter) {
                        Some((name, ty)) => r.scopes.bind(name, ty),
                        None => r.scopes.bind(r.src.text(parameter), Type::default()),
                    }
                }
            }
            None => {}
        }
        if let Some(body) = node.child_by_field_name("body") {
            walk(r, body);
        }
    });
}

fn call<'a>(r: &mut Reader<'a>, node: Node<'a>) {
    let object = node.child_by_field_name("object");
    let name = node.child_by_field_name("name");
    if let (Some(object), Some(name)) = (object, name) {
        if let Some(first) = first_of_chain(object) {
            r.called_on(first, line_of(name));
        }
        walk(r, object);
    }
    let given = object.map_or(Type::default(), |object| {
        type_of_value(r, object).to_lambda(r.src.named(node))
    });
    for argument in node.child_by_field_name("arguments").map(children).unwrap_or_default() {
        r.given = (argument.kind() == "lambda_expression").then(|| given.clone());
        walk(r, argument);
    }
    r.given = None;
}

/// The name a chain starts with: `mapper` of `mapper.all().first`.
fn first_of_chain(node: Node) -> Option<Node> {
    let mut node = node;
    loop {
        match node.kind() {
            "identifier" => return Some(node),
            "field_access" | "method_invocation" => node = node.child_by_field_name("object")?,
            _ => return None,
        }
    }
}

fn declarators(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let found = node.children_by_field_name("declarator", &mut cursor);
    found.collect()
}

fn annotations<'a>(r: &Reader<'a>, node: Node<'a>) -> Vec<&'a str> {
    let modifiers = child_of_kind(node, "modifiers").map(children).unwrap_or_default();
    modifiers
        .into_iter()
        .filter(|m| m.kind().ends_with("annotation"))
        .map(|m| r.src.named(m).rsplit('.').next().unwrap_or(""))
        .collect()
}

/// `T` of `<T extends Order>` is an `Order`. Without a bound nothing is known of it.
fn generics<'a>(r: &Reader<'a>, node: Node<'a>) -> HashMap<&'a str, Type> {
    let mut found = HashMap::new();
    for parameter in child_of_kind(node, "type_parameters").map(children).unwrap_or_default() {
        let Some(name) = child_of_kind(parameter, "type_identifier") else {
            continue;
        };
        let bounds = child_of_kind(parameter, "type_bound").map(children).unwrap_or_default();
        let ty = match bounds.as_slice() {
            [only] => type_of(r, *only),
            _ => Type::default(),
        };
        found.insert(r.src.text(name), ty);
    }
    found
}

/// The type of a variable: as it is written, or that of its value for `var`.
fn written_type<'a>(r: &Reader<'a>, written: Node<'a>, value: Option<Node<'a>>) -> Type {
    match r.src.text(written) == "var" {
        true => value.map_or(Type::default(), |v| type_of_value(r, v)),
        false => type_of(r, written),
    }
}

fn array_of(ty: Type) -> Type {
    Type {
        name: "[]".to_string(),
        args: vec![ty],
    }
}

/// `Order orders[]`
fn with_dimensions(ty: Type, node: Node) -> Type {
    match node.child_by_field_name("dimensions") {
        Some(_) => array_of(ty),
        None => ty,
    }
}

fn type_of<'a>(r: &Reader<'a>, node: Node<'a>) -> Type {
    if is_too_long(node) {
        return Type::default();
    }
    match node.kind() {
        "type_identifier" => r.type_named(r.src.text(node)),
        "scoped_type_identifier" => {
            let name = r.src.text(node);
            match name.contains(|c: char| c.is_whitespace() || matches!(c, '<' | '@')) {
                true => Type::default(),
                false => Type::named(name),
            }
        }
        "generic_type" => {
            let parts = children(node);
            let name = parts.first().map_or(Type::default(), |n| type_of(r, *n)).name;
            let args = child_of_kind(node, "type_arguments").map(children).unwrap_or_default();
            let args = args.into_iter().map(|a| type_of(r, a)).collect();
            Type { name, args }
        }
        // `? extends Order` gives an `Order`, and `? super Order` anything.
        "wildcard" if child_of_kind(node, "super").is_none() => {
            children(node).last().map_or(Type::default(), |n| type_of(r, *n))
        }
        "annotated_type" => children(node).last().map_or(Type::default(), |n| type_of(r, *n)),
        "array_type" => {
            let of = node.child_by_field_name("element");
            array_of(of.map_or(Type::default(), |n| type_of(r, n)))
        }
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
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "identifier" => r.type_of_variable(r.src.text(node)),
        "this" => r.this(),
        "parenthesized_expression" => children(node)
            .first()
            .map_or(Type::default(), |n| value_type(r, *n, left)),
        "cast_expression" | "object_creation_expression" => field("type").map_or(Type::default(), |n| type_of(r, n)),
        "array_creation_expression" => array_of(field("type").map_or(Type::default(), |n| type_of(r, n))),
        "array_access" => field("array").map_or(Type::default(), |n| value_type(r, n, left).one()),
        "ternary_expression" => {
            let of = |name| field(name).map_or(Type::default(), |n| value_type(r, n, left));
            let (one, other) = (of("consequence"), of("alternative"));
            if one == other {
                one
            } else {
                Type::default()
            }
        }
        "method_invocation" => {
            let of_list = field("object").and_then(|o| value_type(r, o, left).of_call(r.src.named(node)));
            of_list.unwrap_or_else(|| result_of(written_value(r, node, left)))
        }
        _ => Type::default(),
    }
}

/// A value as a fact has it: its type, and behind it what is read and called.
fn written_value<'a>(r: &Reader<'a>, node: Node<'a>, left: usize) -> Option<String> {
    let left = left.checked_sub(1)?;
    let object = node.child_by_field_name("object");
    match node.kind() {
        "identifier" => r.first_of(r.src.text(node)),
        "this" => (!r.this().name.is_empty()).then(|| "this".to_string()),
        "super" => Some("super".to_string()),
        "parenthesized_expression" => written_value(r, *children(node).first()?, left),
        "cast_expression" | "object_creation_expression" => {
            let ty = type_of(r, node.child_by_field_name("type")?);
            Some(ty.noted().to_string()).filter(|name| !name.is_empty())
        }
        "field_access" => {
            let field = r.src.text(node.child_by_field_name("field")?);
            Some(format!("{}.{field}", written_value(r, object?, left)?))
        }
        "method_invocation" => {
            let name = r.src.named(node);
            match object {
                Some(object) => Some(format!("{}.{name}()", written_value(r, object, left)?)),
                None if matches!(r.scopes.find(name), Known::Hidden) => None,
                None => Some(format!("{name}()")),
            }
        }
        _ => None,
    }
}
