//! Call sites: what is called, and on which receiver.

use super::strings::{dotted, expr_text};
use super::{function_of, text, Ctx};
use crate::facts::fact_site;
use crate::names::{Ask, Use};
use argus_core::{bound, fact, stable_id, CallSite};
use tree_sitter::Node;

/// Longest receiver text kept on a call site.
const RECEIVER_CHARS: usize = 80;

/// `f()`, `x.f()`, `this.f()`, `a?.f()`, `` tag`...` ``.
pub(super) fn record_call(call: Node, ctx: &mut Ctx, caller_id: &str) {
    let Some((name, receiver)) = function_of(call).and_then(|f| callee(f, ctx.src)) else {
        return;
    };
    // `require("./x")` is an import, and is recorded as one.
    if receiver.is_empty() && name == "require" {
        return;
    }
    push(call, &name, receiver, ctx, caller_id);
    ask(call, "function", ctx, caller_id);
}

/// `new Foo()` is a bare call to `Foo`; `new ns.Foo()` a call to `Foo` on `ns`.
pub(super) fn record_new(new: Node, ctx: &mut Ctx, caller_id: &str) {
    let Some((name, receiver)) = new.child_by_field_name("constructor").and_then(|c| callee(c, ctx.src)) else {
        return;
    };
    push(new, &name, receiver, ctx, caller_id);
    ask(new, "constructor", ctx, caller_id);
}

/// `<Card />` runs `Card`, and `<Layout.Header />` the `Header` of `Layout`. `tag` is
/// the name in the element.
pub(super) fn record_element(tag: Node, ctx: &mut Ctx, caller_id: &str) {
    if let Some((name, receiver)) = callee(tag, ctx.src) {
        push(tag, &name, receiver, ctx, caller_id);
        ctx.ask(tag, caller_id, tag.start_position().row as i64 + 1);
    }
}

/// The same for a tag that the script calls otherwise: `name`, which stands there at the
/// byte `at`.
pub(super) fn record_renamed_element(tag: Node, name: &str, at: usize, ctx: &mut Ctx, caller_id: &str) {
    push(tag, name, String::new(), ctx, caller_id);
    let line = tag.start_position().row as i64 + 1;
    ctx.asks.push(Ask::for_place(at, name, caller_id, line, Use::Called));
}

fn ask(call: Node, callee: &str, ctx: &mut Ctx, caller_id: &str) {
    if let Some(callee) = call.child_by_field_name(callee) {
        ctx.ask(callee, caller_id, call.start_position().row as i64 + 1);
    }
}

fn push(at: Node, name: &str, receiver: String, ctx: &mut Ctx, caller_id: &str) {
    let line = at.start_position().row as i64 + 1;
    let col = at.start_position().column.to_string();
    if (receiver == "self" || receiver.starts_with("this.")) && is_other_this(at, ctx) {
        let lines = (line, line);
        let hidden = fact_site(ctx.path, caller_id, fact::BOUND, "this", bound::VALUE, lines, true);
        ctx.out.facts.push(hidden);
    }
    ctx.out.calls.push(CallSite {
        id: stable_id(&["call", ctx.path, caller_id, name, &line.to_string(), &col]),
        caller_id: caller_id.to_string(),
        file_path: ctx.path.to_string(),
        name: name.to_string(),
        receiver,
        line,
    });
}

/// Whether `this` is written inside of a class or of a function in a store, but in a
/// function or in the method of an object, where it is whatever that is called on. An
/// arrow function keeps the one around it. In a file with markup a function at the top
/// has no other one.
pub(super) fn is_other_this(node: Node, ctx: &Ctx) -> bool {
    let is_of_store = |node: Node| ctx.stores.members.contains_key(&node.id());
    let mut found = false;
    let mut inner = node;
    while let Some(around) = inner.parent() {
        match around.kind() {
            "class_body" => return found,
            // `clear() {}`, and `clear: function () {}`
            "object" if is_of_store(inner) => return found,
            "function_expression" if around.parent().is_some_and(is_of_store) => return found,
            "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration" => found = true,
            "object" if inner.kind() == "method_definition" => found = true,
            _ => {}
        }
        inner = around;
    }
    found && ctx.markup.is_some()
}

/// Called name and receiver of a callee expression. `None` for a callee that
/// has no name: `(cond ? a : b)()`, `handlers[i]()`, `super()`, `import()`.
fn callee(f: Node, src: &[u8]) -> Option<(String, String)> {
    let mut f = f;
    // `callback!()`
    while f.kind() == "non_null_expression" {
        f = f.named_child(0)?;
    }
    match f.kind() {
        "identifier" => Some((text(f, src).to_string(), String::new())),
        "member_expression" | "nested_identifier" => {
            let property = f.child_by_field_name("property")?;
            if !matches!(property.kind(), "property_identifier" | "private_property_identifier") {
                return None;
            }
            let object = f.child_by_field_name("object")?;
            Some((text(property, src).to_string(), receiver(object, src)))
        }
        _ => None,
    }
}

/// The receiver as the resolver wants it: `self` for `this`, `Foo()` for the
/// result of calling or constructing `Foo`, a dotted name without `?.` and `!`,
/// and the source text for anything else.
fn receiver(object: Node, src: &[u8]) -> String {
    let object = if object.kind() == "non_null_expression" {
        object.named_child(0).unwrap_or(object)
    } else {
        object
    };
    let made_by = match object.kind() {
        "this" => return "self".to_string(),
        "new_expression" => object.child_by_field_name("constructor"),
        "call_expression" => function_of(object),
        _ => None,
    };
    let written = match made_by {
        Some(maker) => dotted(maker, src).map(|name| format!("{name}()")),
        None => dotted(object, src),
    };
    written
        .unwrap_or_else(|| expr_text(object, src))
        .chars()
        .take(RECEIVER_CHARS)
        .collect()
}
