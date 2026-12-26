//! What sends a request as `fetch` does, but under another name: `doFetch` in
//! `const doFetch = options.fetch ?? fetch`, `ask` in `(ask: typeof fetch) => ask("/orders")`,
//! and a few functions of packages (`useFetch` of Nuxt, `fetchEventSource`).

use super::addresses::{is_package, name_of, Addresses};
use super::routers::method_of;
use super::{arguments, function_of, is_function_value, text, unwrap};
use tree_sitter::Node;

/// The function under the names that it has without an import.
const FETCH: &[&str] = &["fetch", "globalThis.fetch", "self.fetch", "window.fetch"];

/// Functions of packages that are given the same, and where they are from. Those of Nuxt
/// need no import.
const OF_PACKAGES: &[(&str, &[&str])] = &[
    ("fetchEventSource", &["@microsoft/fetch-event-source"]),
    ("useFetch", &["", "#app", "#imports", "nuxt/app"]),
    ("useLazyFetch", &["", "#app", "#imports", "nuxt/app"]),
];

/// Most values that are looked at to see whether something is `fetch`.
const MOST_VALUES: usize = 30;

/// The two things that `a ?? b` and `a ? b : c` can be.
const SIDES: &[&str] = &["left", "right", "consequence", "alternative"];

impl<'t> Addresses<'_, '_, 't> {
    /// Whether a function is `fetch`, or one that sends a request for the same arguments.
    pub(super) fn is_like_fetch(&self, function: Node<'t>) -> bool {
        let name = text(function, self.ctx.src);
        let known = OF_PACKAGES.iter().find(|(known, _)| *known == name);
        let is_known = known.is_some_and(|(_, packages)| {
            let module = self
                .ctx
                .import_sources
                .get(name)
                .map_or("", |(module, _)| module.as_str());
            packages.contains(&module) && !self.places.is_bound(&self.places.at(name, function))
        });
        is_known || self.is_fetch(function, &mut MOST_VALUES.clone())
    }

    /// Whether something is `fetch` by what it is given, or by its type.
    fn is_fetch(&self, value: Node<'t>, left: &mut usize) -> bool {
        let Some(fewer) = left.checked_sub(1) else { return false };
        *left = fewer;
        let value = unwrap(value);
        match value.kind() {
            // `options.fetch ?? fetch`
            "binary_expression" | "ternary_expression" => {
                sides_of(value).into_iter().any(|side| self.is_fetch(side, left))
            }
            // `fetch.bind(globalThis)`
            "call_expression" => method_of(value, self.ctx.src)
                .is_some_and(|(object, method)| method == "bind" && self.is_fetch(object, left)),
            _ if is_function_value(value) => self.only_calls_fetch(value, left),
            _ => name_of(value, self.ctx.src).is_some_and(|name| self.stands_for_fetch(&name, value, left)),
        }
    }

    /// `(input, init) => fetch(input, init)`
    fn only_calls_fetch(&self, function: Node<'t>, left: &mut usize) -> bool {
        let Some(call) = only_result(function) else {
            return false;
        };
        let place = self.places.around(function);
        let is_same = |(at, arg): (usize, Node)| text(arg, self.ctx.src) == self.places.argument(place, at);
        let args = arguments(call);
        let is_handed_on = !args.is_empty() && args.into_iter().enumerate().all(is_same);
        is_handed_on && function_of(call).is_some_and(|called| self.is_fetch(called, left))
    }

    fn stands_for_fetch(&self, name: &str, node: Node<'t>, left: &mut usize) -> bool {
        let at = self.places.at(name, node);
        if !self.places.is_bound(&at) {
            // `import fetch from "node-fetch"`
            let imported = self.ctx.import_sources.get(name);
            return FETCH.contains(&name) && imported.is_none_or(|(module, _)| is_package(module));
        }
        let values = self.all_of(&at);
        if values.iter().any(|value| self.is_fetch(*value, left)) {
            return true;
        }
        // `const send: typeof fetch = (path) => fetch("/api" + path)` does more than `fetch`.
        let is_own = self.places.definition(&at).is_some() || values.into_iter().any(can_be_written_there);
        let declared = self.places.declared(&at);
        let alias = self.places.type_of(&at).and_then(|name| self.places.alias(name));
        let mut types = declared.into_iter().chain(alias);
        !is_own && types.any(|declared| is_type_of_fetch(text(declared, self.ctx.src)))
    }
}

/// What a function gives that does nothing else.
fn only_result(function: Node) -> Option<Node> {
    let body = function.child_by_field_name("body")?;
    if body.kind() != "statement_block" {
        return Some(unwrap(body));
    }
    let only = body.named_child(0).filter(|_| body.named_child_count() == 1)?;
    let result = only.named_child(0).filter(|_| only.kind() == "return_statement");
    result.map(unwrap)
}

fn sides_of(value: Node) -> Vec<Node> {
    SIDES
        .iter()
        .filter_map(|side| value.child_by_field_name(side))
        .map(unwrap)
        .collect()
}

/// `(path) => ...`, `options.send ?? ((path) => ...)`
fn can_be_written_there(value: Node) -> bool {
    let value = unwrap(value);
    is_function_value(value) || sides_of(value).into_iter().any(is_function_value)
}

/// `typeof fetch`, `typeof globalThis.fetch | undefined`
fn is_type_of_fetch(written: &str) -> bool {
    let of = written.trim_start_matches([':', '?', ' ']).strip_prefix("typeof ");
    let name = of.and_then(|of| of.split(|c: char| !c.is_alphanumeric() && c != '.').next());
    name.is_some_and(|name| FETCH.contains(&name))
}
