//! The names a function gives its own parameters and variables.

use super::{is_itself, MAX_DEPTH};
use argus_core::lang;
use std::collections::HashSet;
use tree_sitter::Node;

/// Where a language makes a name that only the function knows: the kind of the
/// node, and the field with the name or the pattern: "" for the whole node, "first"
/// for its first name, "head" for its first part, whatever that is.
type Makers = &'static [(&'static str, &'static str)];

fn makers(lang: &str) -> Makers {
    match lang {
        lang::RUST => &[
            ("let_declaration", "pattern"),
            ("for_expression", "pattern"),
            ("parameter", "pattern"),
            ("let_condition", "pattern"),
            ("closure_parameters", ""),
            ("match_pattern", ""),
        ],
        lang::TYPESCRIPT | lang::JAVASCRIPT => &[
            ("required_parameter", "pattern"),
            ("optional_parameter", "pattern"),
            ("formal_parameters", ""),
            ("variable_declarator", "name"),
            ("arrow_function", "parameter"),
            ("for_in_statement", "left"),
            ("catch_clause", "parameter"),
        ],
        lang::PYTHON => &[
            ("parameters", ""),
            ("lambda_parameters", ""),
            ("assignment", "left"),
            ("for_statement", "left"),
            ("for_in_clause", "left"),
            ("named_expression", "name"),
            ("as_pattern_target", ""),
        ],
        lang::GO => &[
            ("parameter_declaration", "name"),
            ("variadic_parameter_declaration", "name"),
            ("short_var_declaration", "left"),
            ("var_spec", "name"),
            ("const_spec", "name"),
            ("range_clause", "left"),
            ("receive_statement", "left"),
            ("type_switch_statement", "alias"),
        ],
        lang::JAVA | lang::GROOVY => &[
            ("formal_parameter", "name"),
            ("variable_declarator", "name"),
            ("enhanced_for_statement", "name"),
            ("catch_formal_parameter", "name"),
            ("resource", "name"),
            ("instanceof_expression", "name"),
            ("inferred_parameters", ""),
            ("lambda_expression", "parameters"),
        ],
        lang::CSHARP => &[
            ("parameter", "name"),
            ("implicit_parameter", ""),
            ("variable_declarator", "name"),
            ("foreach_statement", "left"),
            ("catch_declaration", "name"),
            ("declaration_expression", "name"),
            ("declaration_pattern", "name"),
            ("from_clause", "name"),
        ],
        lang::KOTLIN => &[
            ("parameter", "first"),
            ("variable_declaration", "first"),
            ("catch_block", "first"),
        ],
        lang::C | lang::CPP | lang::CUDA | lang::OBJC => &[
            ("parameter_declaration", "declarator"),
            ("optional_parameter_declaration", "declarator"),
            ("init_declarator", "declarator"),
            ("declaration", "declarator"),
            ("for_range_loop", "declarator"),
        ],
        lang::RUBY => &[
            ("method_parameters", ""),
            ("block_parameters", ""),
            ("lambda_parameters", ""),
            ("assignment", "left"),
            ("for", "pattern"),
            ("exception_variable", ""),
        ],
        // Every `$name` is one, unless it says `global`.
        lang::PHP => &[("variable_name", "")],
        lang::SWIFT => &[
            ("parameter", "name"),
            ("lambda_parameter", "name"),
            ("property_declaration", "name"),
            ("for_statement", "item"),
            ("value_binding_pattern", ""),
            ("if_statement", "bound_identifier"),
            ("guard_statement", "bound_identifier"),
        ],
        lang::SCALA => &[
            ("parameter", "name"),
            ("val_definition", "pattern"),
            ("var_definition", "pattern"),
            ("binding", "name"),
            ("case_clause", "pattern"),
            ("enumerator", "head"),
            ("lambda_expression", "parameters"),
        ],
        _ => &[],
    }
}

/// The names `function` binds itself, in its parameters and its body.
pub(super) fn of(function: Node, lang: &str, src: &[u8]) -> HashSet<String> {
    let mut found = Found {
        makers: makers(lang),
        lang,
        src,
        names: HashSet::new(),
    };
    if !found.makers.is_empty() {
        found.look(function, 0);
    }
    found.names
}

struct Found<'a> {
    makers: Makers,
    lang: &'a str,
    src: &'a [u8],
    names: HashSet<String>,
}

impl Found<'_> {
    fn look(&mut self, node: Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for (_, field) in self.makers.iter().filter(|(kind, _)| *kind == node.kind()) {
            match *field {
                "" => self.take(node, depth),
                "first" => {
                    let mut cursor = node.walk();
                    let name = node
                        .named_children(&mut cursor)
                        .find(|c| c.kind().ends_with("identifier"));
                    if let Some(name) = name {
                        self.take(name, depth);
                    }
                }
                // A guard alone binds nothing.
                "head" => {
                    let head = node.named_child(0).filter(|h| h.kind() != "guard");
                    if let Some(head) = head {
                        self.take(head, depth);
                    }
                }
                field => {
                    let mut cursor = node.walk();
                    let parts: Vec<Node> = node.children_by_field_name(field, &mut cursor).collect();
                    for part in parts {
                        if self.binds(part) {
                            self.take(part, depth);
                        }
                    }
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.look(child, depth + 1);
        }
    }

    /// `self.total = 1` and `rows[0] = 1` change something and bind no name.
    fn binds(&self, left: Node) -> bool {
        !matches!(self.lang, lang::PYTHON | lang::RUBY)
            || matches!(
                left.kind(),
                "identifier" | "pattern_list" | "tuple_pattern" | "list_pattern" | "left_assignment_list"
            )
    }

    /// The names in a pattern.
    fn take(&mut self, pattern: Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let kind = pattern.kind();
        if matches!(kind, "identifier" | "simple_identifier" | "variable_name") {
            let name = pattern.utf8_text(self.src).unwrap_or("");
            // `None` and `LIMIT` in a Rust pattern are compared with, not bound.
            let is_constant = self.lang == lang::RUST && name.starts_with(char::is_uppercase);
            if !is_itself(name) && !is_constant {
                self.names.insert(name.to_string());
            }
            return;
        }
        if kind.starts_with("scoped_") || kind.contains("type") && !kind.starts_with("typed_") {
            return;
        }
        let is_pattern_of_type = matches!(kind, "tuple_struct_pattern" | "struct_pattern");
        let has_default = kind.contains("parameter") || kind == "assignment_pattern";
        let mut cursor = pattern.walk();
        if !cursor.goto_first_child() {
            return;
        }
        loop {
            let field = cursor.field_name().unwrap_or("");
            let is_bound = !(field == "type" && (is_pattern_of_type || has_default)
                || matches!(field, "value" | "right" | "default_value" | "condition") && has_default
                || field == "condition");
            if is_bound {
                self.take(cursor.node(), depth + 1);
            }
            if !cursor.goto_next_sibling() {
                return;
            }
        }
    }
}
