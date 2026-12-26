//! What the constants of a module hold, for the calls on them: `api.load()` with
//! `const api = { load() {} }`, and what `export const client = new ApiClient()` is to
//! the files that import it. And what its functions hand back: `useCart().add()` with
//! `return { add }`.
//!
//! The functions of an object literal are symbols under the name of its constant. Such a
//! call surely runs one of them only when the name cannot stand for something else: a
//! `let` is left out, and an object in which something is replaced later.
//!
//! Also which thing of the file other files get under another name: `BaseButton` for
//! `export { BaseButton as Button }`.

use super::super::types::Type;
use super::super::{has_token, Bound, Scopes, TopName, MOST_NAMES};
use super::types::dotted;
use super::{children, File};
use crate::typescript::{is_function_value, unwrap, wrapped, Made, Place, Store};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::Node;

/// What a module exports without a name, and the place of an object that is exported so.
const DEFAULT: &str = "default";

/// Objects inside of objects that are followed.
const MOST_INSIDE: usize = 4;

/// A member of an object literal that is a function, or can hold something with one.
struct Member<'s, 't> {
    name: &'s str,
    line: i64,
    value: Node<'t>,
}

/// An object literal with a place in the module, and its members that can be called.
struct Literal<'s, 't> {
    object: Node<'t>,
    members: Vec<Member<'s, 't>>,
    /// Its functions are symbols of the module itself: `export default { load() {} }`.
    is_default: bool,
}

/// Notes what the constants of the module hold, and what other files can import of it.
/// This comes before the walk, which asks for it.
pub(super) fn note<'t>(file: &File<'_, 't>, scopes: &mut Scopes<'_, 't>) {
    let mut exports = Vec::new();
    let mut wholes = Vec::new();
    let mut literals = Vec::new();
    let mut second = HashMap::new();
    let statements = children(file.root).into_iter();
    for statement in statements.filter(|s| file.place(*s) == Place::Module) {
        if let Some((function, name)) = function_of(statement) {
            let name = scopes.text(name);
            scopes.types.functions.insert(function.id(), name);
            // A script can declare two of one name.
            if let Some((_, Bound::Function(first))) =
                scopes.lookup(name, 1).filter(|(_, b)| b.node() != Some(function))
            {
                scopes.types.assigned.extend([first.id(), function.id()]);
            }
        }
        for constant in constants_of(statement) {
            let (Some(name), Some(value)) = (
                constant.child_by_field_name("name"),
                constant.child_by_field_name("value"),
            ) else {
                continue;
            };
            let place = scopes.text(name);
            scopes.types.constants.insert(place);
            second.extend(only_another(name, value, scopes).map(|other| (place, other)));
            if is_function_value(unwrap(value)) {
                scopes.types.functions.insert(unwrap(value).id(), place);
            }
            if statement.kind() == "export_statement" {
                exports.push((place, name));
            }
            let written = constant.child_by_field_name("type");
            literal(place, value, written, scopes, &mut literals);
        }
        for (name, value) in exported(statement, scopes) {
            if name == DEFAULT {
                literal(DEFAULT, value, None, scopes, &mut literals);
                if statement.kind() == "expression_statement" {
                    wholes.push(value);
                }
            } else if is_function_value(unwrap(value)) {
                // `exports.open = () => {}`
                scopes.types.functions.insert(unwrap(value).id(), name);
            }
            exports.push((name, value));
        }
    }
    // Set a second time, `module.exports` has other parts.
    if let [only] = wholes.as_slice() {
        let parts = parts_of(*only, scopes);
        scopes.types.parts = parts.iter().map(|(name, _)| *name).collect();
        exports.extend(parts);
    }
    for literal in literals {
        fields(literal, "", scopes);
    }
    for store in file.stores {
        kept(store, scopes);
    }
    let module = file.root.id();
    scopes.types.module = module;
    let handed_out = handed_out(&exports, &second, scopes);
    let mut behind = Vec::new();
    let mut noted = HashSet::new();
    for (name, value) in exports {
        let is_same = value.kind() == "identifier" && scopes.text(value) == name;
        let of = match held(value, "", scopes) {
            // A function and a class are symbols, and an import is known by its name.
            Type::Same(_, of) if is_same || !is_import(&of, scopes) => continue,
            of => of,
        };
        let is_import = matches!(of, Type::Same(..));
        if let Some((local, _)) = handed_out.get(name).filter(|_| !is_import) {
            behind.push((*local, line(value), of.clone()));
        }
        noted.insert(name);
        scopes.types.field(module, name, line(value), of, false);
    }
    // Other files are led to it by the name that it has here.
    for (local, line, of) in behind {
        if noted.insert(local) {
            scopes.types.field(module, local, line, of, false);
        }
    }
    let told = handed_out.into_iter().map(|(name, (local, line))| {
        let local = local.to_string();
        (name.to_string(), TopName::HandedOut { local, line })
    });
    scopes.top.names.extend(told);
}

/// The name in the file of what a constant is only another name of: `BaseButton` of `const
/// Button = BaseButton`. Not when the constant has a symbol, as one of a library has.
fn only_another<'s>(constant: Node, value: Node, scopes: &Scopes<'s, '_>) -> Option<&'s str> {
    let other = name_in(value, scopes)?;
    let is_known = scopes.lookup(other, scopes.frames.len()).is_some();
    (is_known && !scopes.constants.contains(&constant.id())).then_some(other)
}

/// The name that a value is: `Card`, `Card as Shown`, and not `await card`.
fn name_in<'s>(value: Node, scopes: &Scopes<'s, '_>) -> Option<&'s str> {
    let name = unwrap(value);
    let mut around = Some(name).filter(|n| n.kind() == "identifier")?;
    while around != value {
        around = around.parent().filter(|n| n.kind() != "await_expression")?;
    }
    Some(scopes.text(name))
}

/// What the module exports under another name than the one that the file has for it: by that
/// name, the one in the file and the line. `second` has the constants that are only other
/// names. Nothing of a name that is exported for two things.
fn handed_out<'s>(
    exports: &[(&'s str, Node)],
    second: &HashMap<&'s str, &'s str>,
    scopes: &Scopes<'s, '_>,
) -> BTreeMap<&'s str, (&'s str, i64)> {
    let mut found: BTreeMap<&str, (Option<&str>, i64)> = BTreeMap::new();
    for (name, value) in exports {
        // `export default connect(state)(Card)`: who imports it gets `Card`.
        let around = || wrapped(*value, scopes.src).filter(|_| *name == DEFAULT);
        let local = name_in(*value, scopes).or_else(|| name_in(around()?, scopes));
        let local = local.map(|local| {
            let steps = std::iter::successors(Some(local), |name| second.get(name).copied());
            steps.take(MOST_NAMES).last().unwrap_or(local)
        });
        let known = found.entry(name).or_insert((local, line(*value)));
        if known.0 != local {
            known.0 = None;
        }
    }
    let told = found
        .into_iter()
        .filter_map(|(name, (local, line))| Some((name, (local?, line))));
    told.filter(|(name, (local, _))| name != local).collect()
}

/// Notes the object literal that the function `maker` of the module hands back at one of its
/// `return`s: what it has stands at `useCart().add`.
pub(super) fn handed_back<'t>(maker: &str, object: Node<'t>, scopes: &mut Scopes<'_, 't>) {
    let mut literals = Vec::new();
    let place = format!("{maker}()");
    place_of(object, place, Type::Unknown, MOST_INSIDE, scopes, &mut literals);
    for literal in literals {
        fields(literal, maker, scopes);
    }
}

/// Notes what a store gives when it is called: the object that the function gives which the
/// library is given, or the ones that it is given itself (`actions` of Pinia).
fn kept<'t>(store: &Store<'t>, scopes: &mut Scopes<'_, 't>) {
    let (node, name) = (store.name.id(), scopes.text(store.name));
    let members = store.members.iter().map(|m| (m.value.id(), m.place.clone()));
    scopes.types.members.extend(members);
    if !store.from.is_empty() {
        scopes.types.stores.insert(node);
    }
    if store.made == Made::Slice {
        actions(store, scopes);
    }
    for from in &store.from {
        let of = if is_function_value(*from) {
            scopes.types.functions.insert(from.id(), name);
            if store.made == Made::Zustand {
                scopes.types.states.insert(from.id(), name);
            }
            Type::Call(from.id())
        } else {
            handed_back(name, *from, scopes);
            scopes.types.held(from.id()).unwrap_or_default()
        };
        scopes.types.returns(node, line(store.name), of, false, false);
    }
}

/// Notes what `cartSlice.actions` has: for each reducer a function that the library makes of
/// it, under the same name.
fn actions<'t>(slice: &Store<'t>, scopes: &mut Scopes<'_, 't>) {
    let Some(made) = slice.name.parent().and_then(|d| d.child_by_field_name("value")) else {
        return;
    };
    let name = scopes.text(slice.name);
    let (whole, actions) = (unwrap(made).id(), slice.name.id());
    scopes.types.holds(whole, name.to_string(), Type::Unknown);
    scopes.types.holds(actions, format!("{name}.actions"), Type::Unknown);
    let of = scopes.types.held(actions).unwrap_or_default();
    scopes.types.field(whole, "actions", line(slice.name), of, false);
    for reducer in slice.members.iter().filter(|m| m.is_sure && m.is_action()) {
        let key = reducer
            .node
            .child_by_field_name("key")
            .or(reducer.node.child_by_field_name("name"));
        if let Some(name) = key.and_then(|key| name_of(key, scopes)).filter(|name| is_plain(name)) {
            let of = Type::Same(reducer.value.id(), reducer.place.clone());
            scopes.types.field(actions, name, line(reducer.node), of, false);
        }
    }
}

fn line(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

fn is_import(name: &str, scopes: &Scopes) -> bool {
    matches!(scopes.lookup(name, scopes.frames.len()), Some((_, Bound::Import(..))))
}

/// Notes that `module.exports` or a member of it is set at a place that [`exported`] does
/// not read, like a branch: then it can be something else than what stands at the top.
fn exported_again<'s>(left: Node, name: &'s str, scopes: &mut Scopes<'s, '_>) {
    let module = scopes.types.module;
    let mut around = std::iter::successors(left.parent(), |n| n.parent());
    let statement = around.find(|n| n.kind() != "assignment_expression");
    let is_at_top = statement
        .and_then(|s| s.parent())
        .is_some_and(|around| around.id() == module);
    if !is_at_top {
        let mut names = vec![name];
        if name == DEFAULT {
            names.append(&mut scopes.types.parts);
        }
        for name in names {
            scopes.types.field(module, name, line(left), Type::Unknown, false);
            scopes.top.names.remove(name);
        }
    }
    if name != DEFAULT {
        scopes.types.replaces(format!("{DEFAULT}.{name}"));
    } else if !is_at_top {
        scopes.types.replaces(DEFAULT.to_string());
    }
}

/// The function that a statement of the module declares, and its name.
fn function_of<'t>(statement: Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let declaration = match statement.kind() {
        "export_statement" => statement.child_by_field_name("declaration")?,
        _ => statement,
    };
    let is_function = declaration.kind() == "function_declaration";
    is_function.then_some((declaration, declaration.child_by_field_name("name")?))
}

/// The declarators `name = value` of `const` in a statement of the module.
fn constants_of<'t>(statement: Node<'t>) -> Vec<Node<'t>> {
    let declaration = match statement.kind() {
        "export_statement" => statement.child_by_field_name("declaration"),
        _ => Some(statement),
    };
    let is_constant = |d: &Node| d.kind() == "lexical_declaration" && has_token(*d, "const");
    let mut declarators = declaration.filter(is_constant).map(children).unwrap_or_default();
    declarators.retain(|d| d.child_by_field_name("name").is_some_and(|n| n.kind() == "identifier"));
    declarators
}

/// What a statement exports besides what it declares: the name that other files use, and
/// the value or the name that stands for it.
fn exported<'s, 't>(statement: Node<'t>, scopes: &Scopes<'s, 't>) -> Vec<(&'s str, Node<'t>)> {
    match statement.kind() {
        // `export { a } from "./b"` is read as an import.
        "export_statement" if statement.child_by_field_name("source").is_none() => {
            if let Some(value) = statement.child_by_field_name("value") {
                return vec![(DEFAULT, value)];
            }
            let clauses = children(statement).into_iter().filter(|n| n.kind() == "export_clause");
            let specifiers = clauses.flat_map(children).filter(|n| n.kind() == "export_specifier");
            specifiers
                .filter_map(|s| {
                    let name = s.child_by_field_name("name")?;
                    let alias = s.child_by_field_name("alias").unwrap_or(name);
                    // `export { load as "load-orders" }`
                    Some((scopes.text(alias).trim_matches(['"', '\'']), name))
                })
                .collect()
        }
        "expression_statement" => of_common_js(statement, scopes),
        _ => Vec::new(),
    }
}

/// `module.exports = client`, `exports.client = client`, `module.exports.client = client`, and
/// more than one of them in a row: `exports = module.exports = client`.
fn of_common_js<'s, 't>(statement: Node<'t>, scopes: &Scopes<'s, 't>) -> Vec<(&'s str, Node<'t>)> {
    let mut names = Vec::new();
    let mut value = children(statement).into_iter().next();
    while let Some(assigned) = value.filter(|n| n.kind() == "assignment_expression") {
        let left = assigned.child_by_field_name("left");
        names.extend(left.and_then(|left| exported_name(left, scopes)));
        value = assigned.child_by_field_name("right");
    }
    names.into_iter().filter_map(|name| Some((name, value?))).collect()
}

/// The parts of `module.exports = { store: save }` that have a name of their own there. What
/// stands before `...others` can be another one.
fn parts_of<'s, 't>(value: Node<'t>, scopes: &Scopes<'s, 't>) -> Vec<(&'s str, Node<'t>)> {
    let object = Some(unwrap(value)).filter(|v| v.kind() == "object");
    let mut parts = Vec::new();
    for member in object.map(children).unwrap_or_default() {
        let key = member.child_by_field_name("key").and_then(|key| name_of(key, scopes));
        match (member.kind(), key) {
            ("pair", Some(name)) => {
                let value = member.child_by_field_name("value");
                parts.extend(value.filter(|v| v.kind() == "identifier").map(|v| (name, v)));
            }
            ("pair" | "spread_element", None) => parts.clear(),
            _ => {}
        }
    }
    parts
}

/// The name that an assignment to `module.exports` or to a member of it exports.
fn exported_name<'s>(left: Node, scopes: &Scopes<'s, '_>) -> Option<&'s str> {
    let (root, written) = dotted(left, scopes)?;
    if !matches!(root, "module" | "exports") || scopes.lookup(root, scopes.frames.len()).is_some() {
        return None;
    }
    if written == "module.exports" {
        return Some(DEFAULT);
    }
    let name = written
        .strip_prefix("module.exports.")
        .or(written.strip_prefix("exports."))?;
    (!name.contains('.')).then_some(name)
}

/// What a value is that stands in the module, or in the function `maker` of it: a constant,
/// or something that is made there. A function, a class or an import is the one of that name.
fn held<'s, 't>(value: Node<'t>, maker: &str, scopes: &mut Scopes<'s, 't>) -> Type<'s> {
    let frames = scopes.frames.len();
    if !matches!(value.kind(), "identifier" | "shorthand_property_identifier") {
        return scopes.value(value, frames);
    }
    let name = scopes.text(value);
    match scopes.lookup(name, frames) {
        Some((0, Bound::Function(node) | Bound::Class(node) | Bound::Import(node, _))) => {
            Type::Same(node.id(), name.to_string())
        }
        Some((_, Bound::Function(node))) => Type::Same(node.id(), format!("{maker}.{name}")),
        Some((scope, bound)) if bound.is_variable() && (scope > 0 || scopes.types.constants.contains(name)) => {
            scopes.variable(scope, name, value.start_byte())
        }
        _ => Type::Unknown,
    }
}

/// Notes the object literal that stands for `place`, when `value` is one, and those in it.
fn literal<'s, 't>(
    place: &str,
    value: Node<'t>,
    written: Option<Node<'t>>,
    scopes: &mut Scopes<'s, 't>,
    found: &mut Vec<Literal<'s, 't>>,
) {
    let object = unwrap(value);
    if object.kind() != "object" {
        return;
    }
    let written = written.or_else(|| type_around(value));
    let of = written.map_or(Type::Unknown, |w| scopes.written(w, scopes.frames.len()));
    place_of(object, place.to_string(), of, MOST_INSIDE, scopes, found);
}

/// The type in `{ ... } as Api` and `{ ... } satisfies Api`.
fn type_around<'t>(value: Node<'t>) -> Option<Node<'t>> {
    let mut parts = children(value);
    parts.retain(|n| n.kind() != "comment");
    match value.kind() {
        "as_expression" | "satisfies_expression" => parts.get(1).copied(),
        "parenthesized_expression" => type_around(*parts.first()?),
        _ => None,
    }
}

/// Notes that the object literal at `object` stands at `place`, and the ones in it at
/// places behind that. Says whether anything can be called there: a table of texts is
/// not noted.
fn place_of<'s, 't>(
    object: Node<'t>,
    place: String,
    of: Type<'s>,
    left: usize,
    scopes: &mut Scopes<'s, 't>,
    found: &mut Vec<Literal<'s, 't>>,
) -> bool {
    let Some(mut members) = members(object, scopes) else {
        return false;
    };
    members.retain(|member| {
        let is_object = member.value.kind() == "object";
        !is_object
            || (left > 0 && {
                let (inner, of) = (format!("{place}.{}", member.name), of.clone().field(member.name));
                place_of(member.value, inner, of, left - 1, scopes, found)
            })
    });
    if members.is_empty() {
        return false;
    }
    let is_default = place == DEFAULT;
    scopes.types.holds(object.id(), place, of);
    found.push(Literal {
        object,
        members,
        is_default,
    });
    true
}

/// The members of an object literal by which a function can be reached. Nothing when what
/// stands further down can replace one of them: `{ load() {}, ...other }`.
fn members<'s, 't>(object: Node<'t>, scopes: &Scopes<'s, 't>) -> Option<Vec<Member<'s, 't>>> {
    let mut found: Vec<Member> = Vec::new();
    let mut names = HashSet::new();
    for member in children(object) {
        let (key, value) = match member.kind() {
            "comment" => continue,
            "method_definition" if has_token(member, "set") => continue,
            "method_definition" => (member.child_by_field_name("name"), member),
            "pair" => match member.child_by_field_name("value") {
                Some(value) => (member.child_by_field_name("key"), unwrap(value)),
                None => continue,
            },
            "shorthand_property_identifier" => (Some(member), member),
            _ => (None, member),
        };
        let Some(name) = key.and_then(|key| name_of(key, scopes)) else {
            match found.is_empty() {
                true => continue,
                false => return None,
            }
        };
        if !names.insert(name) {
            return None;
        }
        if can_be_called(value) && is_plain(name) {
            let line = line(member);
            found.push(Member { name, line, value });
        }
    }
    Some(found)
}

/// The key of a member as it is written. `[name]` can be any.
fn name_of<'s>(key: Node, scopes: &Scopes<'s, '_>) -> Option<&'s str> {
    match key.kind() {
        "computed_property_name" => None,
        "string" => Some(scopes.text(key).trim_matches(['"', '\''])),
        _ => Some(scopes.text(key)),
    }
}

fn is_plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
}

/// Whether a value is a function or can have one: no text, number or list.
fn can_be_called(value: Node) -> bool {
    is_function_value(value)
        || matches!(
            value.kind(),
            "method_definition"
                | "object"
                | "identifier"
                | "shorthand_property_identifier"
                | "new_expression"
                | "call_expression"
        )
}

/// Notes what is in an object literal, once it is known where all of them stand.
fn fields<'s, 't>(literal: Literal<'s, 't>, maker: &str, scopes: &mut Scopes<'s, 't>) {
    let object = literal.object.id();
    for Member { name, line, value } in literal.members {
        let is_getter = value.kind() == "method_definition" && has_token(value, "get");
        let place = scopes.types.members.get(&value.id());
        let of_store = place.map(|place| Type::Same(value.id(), place.clone()));
        let of = match value.kind() {
            _ if is_getter => match value.child_by_field_name("return_type") {
                Some(written) => scopes.written(written, scopes.frames.len()),
                None => continue,
            },
            "object" => scopes.types.held(value.id()).unwrap_or_default(),
            "method_definition" | "arrow_function" | "function_expression" | "generator_function" => {
                scopes.types.method(object, name, value.id());
                match of_store {
                    Some(member) => member,
                    None if literal.is_default => Type::Same(value.id(), name.to_string()),
                    None => continue,
                }
            }
            _ => of_store.unwrap_or_else(|| held(value, maker, scopes)),
        };
        scopes.types.field(object, name, line, of, false);
    }
}

/// Notes that something is put in an object that a constant of the module can hold:
/// `api.load = other`, `api[name] = other`.
pub(super) fn replaced(left: Node, scopes: &mut Scopes<'_, '_>) {
    if let Some(name) = exported_name(left, scopes) {
        exported_again(left, name, scopes);
        return;
    }
    let mut names = Vec::new();
    let mut at = unwrap(left);
    loop {
        let name = match at.kind() {
            "member_expression" => at.child_by_field_name("property").map(|p| scopes.text(p)),
            // It can be any of them.
            "subscript_expression" => {
                names.clear();
                Some("*")
            }
            _ => None,
        };
        let (Some(name), Some(object)) = (name, at.child_by_field_name("object")) else {
            break;
        };
        names.push(name);
        at = unwrap(object);
    }
    if names.is_empty() || at.kind() != "identifier" {
        return;
    }
    let root = scopes.text(at);
    if matches!(scopes.lookup(root, scopes.frames.len()), Some((0, bound)) if bound.is_variable()) {
        names.push(root);
        names.reverse();
        scopes.types.replaces(names.join("."));
    }
}
