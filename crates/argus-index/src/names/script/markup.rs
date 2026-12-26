//! What a name in the markup of a component means. The markup sees what its script does;
//! when that exports the options of Vue, only what they name: `save` of `methods`.

use super::super::{children, Bindings, Bound, Frame, Scopes};
use super::{declarations, of_function, walk, File};
use crate::typescript::{is_function_value, unwrap, Component, Options, Place};
use std::collections::HashSet;
use tree_sitter::Node;

/// Walks over the file, and over its markup with the names that it sees.
pub(super) fn walk_children<'t>(file: &File<'_, 't>, component: &Component<'t>, scopes: &mut Scopes<'_, 't>) {
    let is_markup = |n: &Node| file.place(*n) == Place::Markup;
    let (markup, script): (Vec<Node>, Vec<Node>) = children(file.root).into_iter().partition(is_markup);
    scopes.deeper(|s| {
        for child in script {
            walk(child, s);
        }
        let Some(options) = component.options.as_ref().filter(|o| o.is_all) else {
            return walk_markup(markup, Frame::default(), s);
        };
        let inside = |s: &mut Scopes<'_, 't>| {
            let names = names(component, options, s);
            s.within(names.known, |s| walk_markup(markup, names.values, s));
        };
        match options.function("setup", s.src) {
            Some(setup) => at_the_end_of(setup, s, inside),
            None => inside(s),
        }
    });
}

/// Walks over the markup, in which `values` are names of its own.
fn walk_markup<'s, 't>(markup: Vec<Node<'t>>, values: Frame<'s, 't>, scopes: &mut Scopes<'s, 't>) {
    scopes.around_markup = Some(scopes.frames.len());
    scopes.within(values, |s| markup.into_iter().for_each(|n| walk(n, s)));
    scopes.around_markup = None;
}

/// Runs `inside` with the names that a function has at the end of its body.
fn at_the_end_of<'s, 't>(function: Node<'t>, scopes: &mut Scopes<'s, 't>, inside: impl FnOnce(&mut Scopes<'s, 't>)) {
    let own = of_function(function, scopes).frame();
    scopes.within(own, |s| {
        let mut found = Bindings::default();
        if let Some(body) = function.child_by_field_name("body") {
            declarations(body, s, &mut found);
        }
        s.within(found.frame(), inside);
    });
}

/// The names of the options, for the markup.
struct Names<'s, 't> {
    known: Frame<'s, 't>,
    /// Those of what the component is given, of its data, and of what the script calls
    /// otherwise: a function of another file that is called so is not meant.
    values: Frame<'s, 't>,
}

fn names<'s, 't>(component: &Component<'t>, options: &Options<'t>, scopes: &Scopes<'s, 't>) -> Names<'s, 't> {
    let (mut found, mut values) = (Bindings::default(), Bindings::default());
    let mut sees = HashSet::new();
    let mut parts = options.parts_with_names(scopes.src);
    if let Some(setup) = options.function("setup", scopes.src) {
        let objects = handed_back(setup).into_iter();
        parts.extend(objects.map(|object| ("setup".to_string(), object)));
    }
    let members = parts.iter().flat_map(|(part, node)| {
        let members = children(*node).into_iter();
        members.map(|member| (part.as_str(), member))
    });
    for (part, member) in members {
        let Some((name, value)) = member_of(member, scopes) else {
            continue;
        };
        let bound = match value.kind() {
            _ if part == "props" => None,
            // What a component above gives is most often called like the function that it is.
            _ if part == "inject" => Some(Bound::Value),
            // `components: { OrderCard }`: the name of something around the options.
            "identifier" | "shorthand_property_identifier" if scopes.text(value) == name => {
                sees.insert(name);
                continue;
            }
            // `methods: { money: formatMoney }`: an import is known by the name that it binds.
            "identifier" => {
                let meant = scopes.definition(scopes.text(value), scopes.frames.len(), &mut Vec::new());
                meant.filter(|bound| !matches!(bound, Bound::Import(..)))
            }
            "method_definition" | "call_expression" => Some(Bound::Function(value)),
            _ if is_function_value(value) => Some(Bound::Function(value)),
            // `total: { get() {}, set(value) {} }`
            "object" => {
                let first = children(value).first().copied();
                Some(first.map_or(Bound::Value, Bound::Function))
            }
            // `addItem: cart.addItem`
            "member_expression" => Some(Bound::Value),
            // `open: false`, and a field of a class
            _ => None,
        };
        match bound {
            Some(bound) => found.add(name, bound),
            None => values.add(name, Bound::Value),
        }
    }
    if let Some(data) = options.function("data", scopes.src) {
        let own = of_function(data, scopes).settle();
        let members = handed_back(data).into_iter().flat_map(children);
        for (name, value) in members.filter_map(|m| member_of(m, scopes)) {
            // `data() { return { formatMoney } }` with a function that is imported.
            match scopes.text(value) == name && !own.contains_key(name) {
                true => drop(sees.insert(name)),
                false => values.add(name, Bound::Value),
            }
        }
    }
    // A component that is only imported is shown too: a class says elsewhere what it uses.
    sees.extend(component.tags(scopes.src));
    let known = Frame {
        sees: Some(sees),
        ..found.frame()
    };
    Names {
        known,
        values: values.frame(),
    }
}

/// The name that a part of the options gives the markup, and what it stands for.
fn member_of<'s, 't>(member: Node<'t>, scopes: &Scopes<'s, 't>) -> Option<(&'s str, Node<'t>)> {
    let (key, value) = match member.kind() {
        // `props: ["order"]`
        "shorthand_property_identifier" | "string" => (member, member),
        "method_definition" => (member.child_by_field_name("name")?, member),
        "pair" => (member.child_by_field_name("key")?, member.child_by_field_name("value")?),
        "public_field_definition" => (
            member.child_by_field_name("name")?,
            member.child_by_field_name("value").unwrap_or(member),
        ),
        "field_definition" => (
            member.child_by_field_name("property")?,
            member.child_by_field_name("value").unwrap_or(member),
        ),
        _ => return None,
    };
    Some((scopes.text(key).trim_matches(['"', '\'']), unwrap(value)))
}

/// The objects that the `return`s of a function hand back.
fn handed_back(function: Node) -> Vec<Node> {
    let Some(body) = function.child_by_field_name("body") else {
        return Vec::new();
    };
    if body.kind() != "statement_block" {
        return Some(unwrap(body))
            .filter(|n| n.kind() == "object")
            .into_iter()
            .collect();
    }
    let returns = children(body).into_iter().filter(|n| n.kind() == "return_statement");
    let values = returns.flat_map(children).map(unwrap);
    values.filter(|n| n.kind() == "object").collect()
}
