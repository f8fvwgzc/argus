//! Names that are used without a call: a value that is read (`{ ...defaults }`,
//! `role === Role.Admin`) and a type that is written (`order: Order`).
//!
//! What the file says decides what such a name is. One that it neither defines nor
//! imports is a variable, a type parameter or comes with the language, and is left out.
//!
//! A name is looked at from what is around it, never the other way round: to ask a node
//! for its parent takes as long as the file is wide and deep.

use super::imports::loaded_by;
use super::strings::dotted;
use super::{children_of_kind, lines, text, Ctx, Scope};
use crate::facts::{fact_about, fact_site};
use argus_core::{fact, kind, FactSite};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// The types that are written in a file.
#[derive(Default)]
pub(super) struct Types {
    /// What says that one is used, and where that stands.
    said: Vec<(FactSite, usize)>,
    /// Type parameters: name -> where it stands for the parameter.
    parameters: HashMap<String, Vec<(usize, usize)>>,
}

/// The longest `typeof a.b.c` that is looked into: tree-sitter calls itself for each name
/// in one, and a file that a program has made can have any number of them.
const LONGEST_TYPEOF: usize = 1_000;

/// Notes what `node`, a part of `around`, says without a call.
pub(super) fn note(node: Node, around: Node, ctx: &mut Ctx, scope: &Scope) {
    match node.kind() {
        "identifier" | "shorthand_property_identifier" | "member_expression" | "non_null_expression" => {
            if is_read(node, around) {
                read(node, ctx, scope);
            }
        }
        "type_parameters" => parameters(node, around, ctx),
        _ => {}
    }
}

/// Whether `around` reads the value of `node`. What is called, handed to a call or
/// rendered is noted there, and `a` of `a.b` with the whole of it.
pub(super) fn is_read(node: Node, around: Node) -> bool {
    let is = |field: &str| around.child_by_field_name(field).is_some_and(|n| n.id() == node.id());
    match around.kind() {
        "call_expression" => !is("function"),
        "new_expression" => !is("constructor"),
        "member_expression" | "nested_identifier" => !is("object"),
        "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element" => !is("name"),
        "assignment_expression" | "assignment_pattern" | "object_assignment_pattern" => !is("left"),
        "variable_declarator" => !is("name"),
        "required_parameter" | "optional_parameter" => !is("pattern"),
        "arrow_function" => !is("parameter"),
        "arguments" | "non_null_expression" | "decorator" => false,
        // The names in a pattern are given a value there: `const { save: keep } = store;`
        "array_pattern" | "object_pattern" | "pair_pattern" | "rest_pattern" => false,
        _ => true,
    }
}

/// Notes that the value of `whole` is read, when it is a name or starts with one:
/// `defaults`, `Role.Admin.label`.
pub(super) fn read(whole: Node, ctx: &mut Ctx, scope: &Scope) {
    let mut name = whole;
    let mut member = None;
    while let Some(inner) = match name.kind() {
        "member_expression" => {
            member = name.child_by_field_name("property");
            name.child_by_field_name("object")
        }
        "non_null_expression" => name.named_child(0),
        _ => None,
    } {
        name = inner;
    }
    if let Some(member) = member.filter(|_| name.kind() == "this") {
        // `this.total` is what a function of `computed` gives.
        let written = format!("this.{}", text(member, ctx.src));
        let is_new = || !ctx.used.contains(&(scope.owner_id.to_string(), written.clone()));
        if ctx.is_on_this(name, &written[5..]) && is_new() {
            ctx.reference(whole, &written, scope.owner_id, scope);
        }
        return;
    }
    if !matches!(name.kind(), "identifier" | "shorthand_property_identifier") {
        return;
    }
    // `$cart.total` of Svelte is a part of what the store holds, and none of the store.
    if ctx.markup.is_some_and(|notes| notes.is_store(name)) {
        member = None;
    }
    let first = text(name, ctx.src);
    if ctx.is_variable(first, scope.locals) {
        return;
    }
    // `Role.Admin`: the resolver knows whether `Role` is a module, an enum or an object.
    let written = match member.filter(|m| m.kind() == "property_identifier") {
        Some(member) => format!("{first}.{}", text(member, ctx.src)),
        None => first.to_string(),
    };
    if ctx.used.insert((scope.owner_id.to_string(), written.clone())) {
        let (owner, at) = (scope.owner_id, lines(whole));
        let said = fact_site(ctx.path, owner, fact::REFERENCE, &written, fact::AS_VALUE, at, true);
        ctx.ask_about(name, said);
    }
}

/// Notes that an object is written for the type `interface`, and which other types that
/// names: `Provider` and `Order` of `Provider<Order>`.
pub(super) fn implemented(interface: Node, ctx: &mut Ctx, scope: &Scope) {
    let name = interface
        .child_by_field_name("name")
        .filter(|_| interface.kind() == "generic_type");
    let name = name.unwrap_or(interface);
    let Some(written) = dotted(name, ctx.src) else { return };
    let said = fact_site(
        ctx.path,
        scope.owner_id,
        fact::IMPLEMENTS,
        &written,
        "",
        lines(name),
        true,
    );
    ctx.types.said.push((said, name.start_byte()));
    ctx.used.insert((scope.owner_id.to_string(), format!("{written}:")));
    types(interface, ctx, scope);
}

/// Notes every type that is written in `node`, a type or something with types in it.
pub(super) fn types(node: Node, ctx: &mut Ctx, scope: &Scope) {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "type_identifier" | "nested_type_identifier" => one_type(n, ctx, scope),
            "comment" | "string" | "template_string" | "property_identifier" => {}
            "type_query" if n.byte_range().len() > LONGEST_TYPEOF => {}
            "member_expression" if of_module(n, ctx, scope) => {}
            _ => {
                // The name of a type parameter is made there: `<T extends Order>`,
                // `infer T`, `[K in Keys]`.
                let made = match n.kind() {
                    "type_parameter" | "mapped_type_clause" => n.child_by_field_name("name"),
                    "infer_type" => n.named_child(0),
                    _ => None,
                };
                if let Some(made) = made.filter(|_| n.kind() != "type_parameter") {
                    ctx.types.parameter(made, node, ctx.src);
                }
                let mut cursor = n.walk();
                let inner: Vec<Node> = n.named_children(&mut cursor).collect();
                for part in inner.into_iter().rev().filter(|p| Some(*p) != made) {
                    // `typeof orderSchema`, `typeof Role.Admin`
                    note(part, n, ctx, scope);
                    stack.push(part);
                }
            }
        }
    }
}

/// Notes `Order` of `import("./orders").Order`, a type that has no name in the file.
fn of_module(whole: Node, ctx: &mut Ctx, scope: &Scope) -> bool {
    let mut member = whole;
    while let Some(inner) = member
        .child_by_field_name("object")
        .filter(|o| o.kind() == "member_expression")
    {
        member = inner;
    }
    let module = member
        .child_by_field_name("object")
        .and_then(|call| loaded_by(call, ctx.src));
    let (Some(module), Some(name)) = (module, member.child_by_field_name("property")) else {
        return false;
    };
    let (owner, name, at) = (scope.owner_id, text(name, ctx.src), lines(whole));
    let said = fact_site(ctx.path, owner, fact::REFERENCE, name, fact::AS_EXPORT, at, true);
    ctx.out.facts.push(fact_about(&module, said));
    true
}

/// Notes the types that a value is cast to: `Order` of `[] as Order[]`. Who looks through a
/// cast ([`super::unwrap`]) does not see them.
pub(super) fn casts(value: Node, ctx: &mut Ctx, scope: &Scope) {
    let mut said = value;
    loop {
        let is_cast = match said.kind() {
            "as_expression" | "satisfies_expression" => true,
            "parenthesized_expression" | "await_expression" | "non_null_expression" => false,
            _ => return,
        };
        let mut cursor = said.walk();
        let mut parts = said.named_children(&mut cursor).filter(|n| n.kind() != "comment");
        let Some(inner) = parts.next() else { return };
        if let Some(written) = parts.next().filter(|_| is_cast) {
            types(written, ctx, scope);
        }
        said = inner;
    }
}

/// The types of a signature that has no body: an overload, `declare function`.
pub(super) fn types_of_signature(signature: Node, ctx: &mut Ctx, scope: &Scope) {
    types_of_parts(signature, ["type_parameters", "parameters", "return_type"], ctx, scope);
}

fn types_of_parts(whole: Node, fields: [&str; 3], ctx: &mut Ctx, scope: &Scope) {
    for field in fields {
        if let Some(part) = whole.child_by_field_name(field) {
            note(part, whole, ctx, scope);
            types(part, ctx, scope);
        }
    }
}

/// The types that an interface or the alias of a type is made of. What it extends is
/// noted there.
pub(super) fn types_of_declaration(declaration: Node, ctx: &mut Ctx, scope: &Scope) {
    types_of_parts(declaration, ["type_parameters", "body", "value"], ctx, scope);
    for clause in children_of_kind(declaration, "extends_type_clause") {
        let mut cursor = clause.walk();
        let bases: Vec<Node> = clause.children_by_field_name("type", &mut cursor).collect();
        for given in bases.into_iter().flat_map(|b| children_of_kind(b, "type_arguments")) {
            types(given, ctx, scope);
        }
    }
}

fn one_type(name: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some(written) = dotted(name, ctx.src) else { return };
    // A type and a value of one name are two things.
    if ctx.used.insert((scope.owner_id.to_string(), format!("{written}:"))) {
        let (owner, at) = (scope.owner_id, lines(name));
        let said = fact_site(ctx.path, owner, fact::REFERENCE, &written, fact::AS_TYPE, at, true);
        ctx.types.said.push((said, name.start_byte()));
    }
}

/// The type parameters of a function, a class or a type: `list` belongs to `around`.
fn parameters(list: Node, around: Node, ctx: &mut Ctx) {
    for parameter in children_of_kind(list, "type_parameter") {
        if let Some(name) = parameter.child_by_field_name("name") {
            ctx.types.parameter(name, around, ctx.src);
        }
    }
}

impl Types {
    fn parameter(&mut self, name: Node, around: Node, src: &[u8]) {
        let places = self.parameters.entry(text(name, src).to_string()).or_default();
        let place = (around.start_byte(), around.end_byte());
        if places.last() != Some(&place) {
            places.push(place);
        }
    }

    fn is_parameter(&self, name: &str, at: usize) -> bool {
        let places = self.parameters.get(name);
        places.is_some_and(|p| p.iter().any(|(start, end)| (*start..*end).contains(&at)))
    }
}

/// Writes down the types that the file defines or imports. The others are of the
/// language or of a library that is known everywhere.
pub(super) fn settle_types(ctx: &mut Ctx) {
    let mut known: HashSet<&str> = ctx.out.imports.iter().map(|i| i.alias.as_str()).collect();
    let is_type = |k: &str| matches!(k, kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM);
    let own = ctx.out.symbols.iter().filter(|s| is_type(&s.kind));
    known.extend(own.map(|s| s.name.as_str()));
    let types = std::mem::take(&mut ctx.types);
    let is_one = |said: &FactSite, at: usize| {
        let first = said.key.split('.').next().unwrap_or(&said.key);
        known.contains(first) && !types.is_parameter(first, at)
    };
    let said = types.said.iter().filter(|(said, at)| is_one(said, *at));
    let said: Vec<FactSite> = said.map(|(said, _)| said.clone()).collect();
    ctx.out.facts.extend(said);
}
