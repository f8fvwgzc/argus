//! Functions and classes that are handed on or read without a call:
//! `serializer_class = OrderSerializer`, `{"csv": export_csv}`, `return OrderSerializer`,
//! `status == Status.PAID`, `except OrderError`.
//!
//! A name is looked at only when the file defines it or imports it, and the scopes around it
//! say whether it is that one. What a call is given is noted with the call.

use super::scope::Bindings;
use super::strings::dotted;
use super::{lines, text, Ctx, Scope};
use argus_core::fact;
use std::collections::HashSet;
use tree_sitter::Node;

/// The names of a file that can stand for a function or a class.
#[derive(Default)]
pub(super) struct Values {
    /// What the file defines anywhere, imports, or gives a second name.
    names: HashSet<String>,
    /// Modules as they are imported whole: `shop.models` of `import shop.models`.
    modules: HashSet<String>,
    /// What each symbol was seen to name.
    seen: HashSet<(String, String)>,
    /// Inside of a type or of the bases of a class, which are read elsewhere.
    in_type: bool,
}

impl Values {
    /// Learns the names of the file from each of its nodes.
    pub(super) fn learn(&mut self, node: Node, src: &[u8]) {
        let named = |field: &str| node.child_by_field_name(field).filter(|n| n.kind() == "identifier");
        match node.kind() {
            "function_definition" | "class_definition" => {
                self.names.extend(named("name").map(|n| text(n, src).to_string()));
            }
            // `run = tasks.run`, `Orders = list[Order]`
            "assignment" => {
                let right = node.child_by_field_name("right").map_or("", |right| right.kind());
                if matches!(right, "identifier" | "attribute" | "subscript" | "binary_operator") {
                    self.names.extend(named("left").map(|n| text(n, src).to_string()));
                }
            }
            "import_statement" | "import_from_statement" => {
                let mut c = node.walk();
                for name in node.children_by_field_name("name", &mut c) {
                    let local = text(name.child_by_field_name("alias").unwrap_or(name), src);
                    self.names.insert(local.split('.').next().unwrap_or(local).to_string());
                    if node.kind() == "import_statement" {
                        self.modules.insert(local.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    /// Learns the names of variables that have a symbol.
    pub(super) fn learn_constants<'n>(&mut self, names: impl Iterator<Item = &'n str>) {
        self.names.extend(names.map(str::to_string));
    }

    /// `whole` as far as it can name a symbol: `Status.PAID` of `Status.PAID.value`, and
    /// `shop.models.Order` of `shop.models.Order.id` after `import shop.models`. `None` for
    /// a name that the file does not know, for a variable and for a whole module.
    fn known(&self, whole: &str, locals: Option<&Bindings>) -> Option<String> {
        let first = whole.split('.').next().unwrap_or(whole);
        if !self.names.contains(first) || locals.is_some_and(|l| l.holds(first)) {
            return None;
        }
        let is_front = |module: &&String| {
            let rest = whole.strip_prefix(module.as_str());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        let module = self.modules.iter().filter(is_front).map(|m| m.len()).max();
        let front = module.unwrap_or(first.len());
        let member = whole[front..].split('.').nth(1);
        match member {
            Some(member) => Some(format!("{}.{member}", &whole[..front])),
            None => module.is_none().then(|| first.to_string()),
        }
    }
}

impl Ctx<'_> {
    /// Runs `inside` where names are types, which [`crate::names`] reads.
    pub(super) fn in_type(&mut self, inside: impl FnOnce(&mut Self)) {
        let around = std::mem::replace(&mut self.values.in_type, true);
        inside(self);
        self.values.in_type = around;
    }
}

/// Notes what `node`, a part of `around`, names without calling it.
pub(super) fn note(node: Node, around: Node, ctx: &mut Ctx, scope: &Scope) {
    let is_name = matches!(node.kind(), "identifier" | "attribute");
    if !is_name || ctx.values.in_type || !is_read(node, around) {
        return;
    }
    let Some(whole) = dotted(node, ctx.src) else { return };
    let own = whole.strip_prefix("self.").or(whole.strip_prefix("cls."));
    let written = match own {
        Some(member) => {
            let member = member.split('.').next().unwrap_or(member);
            let is_method = scope.methods.is_some_and(|m| m.contains(member));
            is_method.then(|| format!("self.{member}"))
        }
        None => ctx.values.known(&whole, scope.locals),
    };
    let Some(written) = written else { return };
    if !ctx.values.seen.insert((scope.user_id.to_string(), written.clone())) {
        return;
    }
    match own {
        Some(_) => ctx.fact(scope.user_id, fact::REFERENCE, &written, "", lines(node), true),
        None => ctx.mention(
            node,
            &written,
            (fact::REFERENCE, fact::AS_VALUE),
            scope.user_id,
            lines(node),
        ),
    }
}

/// Whether `around` reads the value of `node`. What is called, handed to a call or used as
/// a decorator is noted there, and `a` of `a.b` with the whole of it.
fn is_read(node: Node, around: Node) -> bool {
    let is = |field: &str| around.child_by_field_name(field).is_some_and(|n| n.id() == node.id());
    match around.kind() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => is("right"),
        "default_parameter" | "typed_default_parameter" | "named_expression" => is("value"),
        "except_clause" => !is("alias"),
        "lambda" | "list_comprehension" | "set_comprehension" | "generator_expression" => is("body"),
        "as_pattern"
        | "assert_statement"
        | "await"
        | "binary_operator"
        | "boolean_operator"
        | "comparison_operator"
        | "conditional_expression"
        | "dictionary_splat"
        | "elif_clause"
        | "expression_list"
        | "if_clause"
        | "if_statement"
        | "interpolation"
        | "list"
        | "list_splat"
        | "match_statement"
        | "not_operator"
        | "pair"
        | "parenthesized_expression"
        | "raise_statement"
        | "return_statement"
        | "set"
        | "slice"
        | "subscript"
        | "tuple"
        | "unary_operator"
        | "while_statement"
        | "with_item"
        | "yield" => true,
        _ => false,
    }
}
