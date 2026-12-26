//! The types that a declaration names: `Order` and `Money` of
//! `Money total(List<Order> orders)`. C#, Go, Java and Kotlin; those of the other
//! languages are read where their names are.
//!
//! What stands in signatures and fields alone is called by nobody, and the graph would
//! know no user of it. A name counts once for each function, and once for each class with
//! all that its fields are made of. Which type it means is for the resolver
//! ([`fact::AS_TYPE`]). Left out are the type parameters around the place and the types
//! that every file of the language has.

use crate::facts::fact_site;
use crate::{jvm_types, receivers};
use argus_core::{fact, go, kind, lang, FactSite, ParsedFile, SymbolRec};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// How a language writes its declarations, as the kinds of nodes in its syntax tree and
/// the names of their fields.
struct Shape {
    /// Declarations, and the parts of each in which types stand.
    declarations: &'static [(&'static [&'static str], &'static [&'static str])],
    /// The declarations of a type among them.
    types: &'static [&'static str],
    /// The name of a type, with what stands in front of it.
    names: &'static [&'static str],
    /// What can stand between a part and such a name.
    around: &'static [&'static str],
    /// The parts that name what a class is made from. That has a link of its own, so that
    /// only what it is made for is taken: `Order` of `Repository<Order>`.
    bases: &'static [&'static str],
}

const CSHARP: Shape = Shape {
    declarations: &[
        (
            &[
                "constructor_declaration",
                "conversion_operator_declaration",
                "delegate_declaration",
                "event_declaration",
                "indexer_declaration",
                "local_function_statement",
                "method_declaration",
                "operator_declaration",
                "property_declaration",
            ],
            &["returns", "type", "parameters", "type_parameter_constraints_clause"],
        ),
        (
            &["event_field_declaration", "field_declaration"],
            &["variable_declaration"],
        ),
        (
            &[
                "class_declaration",
                "interface_declaration",
                "record_declaration",
                "struct_declaration",
            ],
            &["parameter_list", "base_list", "type_parameter_constraints_clause"],
        ),
    ],
    types: &[
        "class_declaration",
        "delegate_declaration",
        "interface_declaration",
        "record_declaration",
        "struct_declaration",
    ],
    names: &["alias_qualified_name", "generic_name", "identifier", "qualified_name"],
    around: &[
        "array_type",
        "function_pointer_parameter",
        "function_pointer_type",
        "nullable_type",
        "parameter",
        "pointer_type",
        "primary_constructor_base_type",
        "ref_type",
        "scoped_type",
        "tuple_element",
        "tuple_type",
        "type_argument_list",
        "type_parameter_constraint",
    ],
    bases: &["base_list"],
};

const GO: Shape = Shape {
    declarations: &[
        (
            &["function_declaration", "method_declaration"],
            &["type_parameters", "parameters", "result"],
        ),
        (&["type_alias", "type_spec"], &["type_parameters", "type"]),
    ],
    types: &["type_alias", "type_spec"],
    names: &["qualified_type", "type_identifier"],
    around: &[
        "array_type",
        "channel_type",
        "field_declaration",
        "field_declaration_list",
        "function_type",
        "generic_type",
        "interface_type",
        "map_type",
        "method_elem",
        "negated_type",
        "parameter_declaration",
        "parameter_list",
        "parenthesized_type",
        "pointer_type",
        "slice_type",
        "struct_type",
        "type_arguments",
        "type_constraint",
        "type_elem",
        "type_parameter_declaration",
        "variadic_parameter_declaration",
    ],
    bases: &[],
};

const JAVA: Shape = Shape {
    declarations: &[
        (
            &[
                "annotation_type_element_declaration",
                "constructor_declaration",
                "method_declaration",
            ],
            &["type_parameters", "type", "parameters", "throws"],
        ),
        (&["constant_declaration", "field_declaration"], &["type"]),
        (
            &[
                "class_declaration",
                "enum_declaration",
                "interface_declaration",
                "record_declaration",
            ],
            &[
                "type_parameters",
                "parameters",
                "superclass",
                "super_interfaces",
                "extends_interfaces",
            ],
        ),
    ],
    types: &[
        "class_declaration",
        "enum_declaration",
        "interface_declaration",
        "record_declaration",
    ],
    names: &["scoped_type_identifier", "type_identifier"],
    around: &[
        "annotated_type",
        "array_type",
        "formal_parameter",
        "generic_type",
        "spread_parameter",
        "type_arguments",
        "type_bound",
        "type_list",
        "type_parameter",
        "wildcard",
    ],
    bases: &["extends_interfaces", "super_interfaces", "superclass"],
};

const KOTLIN: Shape = Shape {
    declarations: &[
        (
            &["function_declaration", "secondary_constructor"],
            &[
                "type_parameters",
                "function_value_parameters",
                "function_type",
                "non_nullable_type",
                "nullable_type",
                "parenthesized_type",
                "user_type",
                "type_constraints",
            ],
        ),
        // A `val` in a function is a variable, and one in the body of a class is a field.
        (&["class_body", "enum_class_body"], &["property_declaration"]),
        (
            &["class_declaration", "object_declaration"],
            &[
                "type_parameters",
                "primary_constructor",
                "delegation_specifiers",
                "type_constraints",
            ],
        ),
        (
            &["type_alias"],
            &[
                "type_parameters",
                "function_type",
                "non_nullable_type",
                "nullable_type",
                "parenthesized_type",
                "user_type",
            ],
        ),
    ],
    types: &["class_declaration", "object_declaration", "type_alias"],
    names: &["user_type"],
    around: &[
        "class_parameter",
        "class_parameters",
        "constructor_invocation",
        "delegation_specifier",
        "explicit_delegation",
        "function_type",
        "function_type_parameters",
        "non_nullable_type",
        "nullable_type",
        "parameter",
        "parenthesized_type",
        "type_arguments",
        "type_constraint",
        "type_parameter",
        "type_projection",
        "variable_declaration",
    ],
    bases: &["delegation_specifiers"],
};

/// Rust reads its declarations in its own walk ([`crate::names::rust`]), and here only
/// which names are in one.
const RUST: Shape = Shape {
    declarations: &[],
    types: &[],
    names: &["scoped_type_identifier", "type_identifier"],
    around: &[
        "abstract_type",
        "array_type",
        "bounded_type",
        "const_parameter",
        "dynamic_type",
        "enum_variant",
        "enum_variant_list",
        "field_declaration",
        "field_declaration_list",
        "function_type",
        "generic_type",
        "higher_ranked_trait_bound",
        "ordered_field_declaration_list",
        "parameter",
        "parameters",
        "pointer_type",
        "reference_type",
        "removed_trait_bound",
        "trait_bounds",
        "tuple_type",
        "type_arguments",
        "type_binding",
        "type_parameter",
        "type_parameters",
        "where_clause",
        "where_predicate",
    ],
    bases: &[],
};

/// What a type is made for: `<Order>`.
const ARGUMENTS: &[&str] = &["type_argument_list", "type_arguments"];

/// Packages and namespaces that come with the language: nothing in them is of the
/// repository.
const OF_THE_LANGUAGE: &[&str] = &["System.", "java.", "javax.", "kotlin.", "kotlinx."];

fn shape(language: &str) -> Option<&'static Shape> {
    match language {
        lang::CSHARP => Some(&CSHARP),
        lang::GO => Some(&GO),
        lang::JAVA => Some(&JAVA),
        lang::KOTLIN => Some(&KOTLIN),
        _ => None,
    }
}

impl Shape {
    /// The names of types in a part of a declaration, in the order of the file.
    fn names_in<'t>(&self, part: Node<'t>) -> Vec<Node<'t>> {
        let mut found = Vec::new();
        let mut open = vec![(part, self.bases.contains(&part.kind()))];
        while let Some((node, is_base)) = open.pop() {
            let is_base = is_base && !ARGUMENTS.contains(&node.kind());
            let is_name = self.names.contains(&node.kind());
            if is_name && !is_base {
                found.push(node);
            }
            // Behind the name, and in the last part of `Shop.Page<Order>`, stands what it
            // is made for.
            let inner = match is_name {
                true => children_in(node, &["generic_name", "type_argument_list", "type_arguments"]),
                false => self.types_below(node),
            };
            open.extend(inner.into_iter().rev().map(|n| (n, is_base || is_name)));
        }
        found
    }

    /// The children of a node that are types or have some in them.
    fn types_below<'t>(&self, node: Node<'t>) -> Vec<Node<'t>> {
        // `Order first = null` says which of its parts is the type.
        if node.child_by_field_name("type").is_some() {
            return children_in(node, &["parameter", "type", "type_arguments"]);
        }
        children_where(node, |field, kind| {
            field != Some("name") && (self.around.contains(&kind) || self.names.contains(&kind))
        })
    }
}

/// The names of types in a declaration of Rust: a function, a type.
pub(crate) fn names_of_rust(declaration: Node) -> Vec<Node> {
    RUST.types_below(declaration)
        .into_iter()
        .flat_map(|part| RUST.names_in(part))
        .collect()
}

/// A type that a declaration names.
pub(crate) struct TypeUse<'s> {
    /// The id of the function or the class that names it.
    pub owner: &'s str,
    /// As the file says it to the resolver: `Order`, `model.Order`, `crate::model::Order`.
    pub name: &'s str,
    pub line: i64,
}

/// One fact for each owner and name.
pub(crate) fn facts<'s>(path: &str, uses: impl IntoIterator<Item = TypeUse<'s>>) -> Vec<FactSite> {
    let mut seen = HashSet::new();
    let uses = uses.into_iter().filter(|used| seen.insert((used.owner, used.name)));
    let fact = |used: TypeUse| {
        let at = (used.line, used.line);
        fact_site(path, used.owner, fact::REFERENCE, used.name, fact::AS_TYPE, at, true)
    };
    uses.map(fact).collect()
}

/// Adds the types that the declarations of a file name. `root` is the syntax tree of the
/// whole file.
pub(crate) fn add(parsed: &mut ParsedFile, path: &str, language: &str, root: Node, src: &[u8]) {
    let Some(shape) = shape(language) else { return };
    let mut walk = Walk::new(parsed, language, shape, src);
    walk.file(root);
    let found = facts(path, walk.found);
    parsed.facts.extend(found);
}

/// A declaration around the place that is read.
struct Scope<'s> {
    /// How many nodes stand around it.
    depth: u32,
    /// The id of the function or the class that the types in it are named by.
    owner: Option<&'s str>,
    /// Its type parameters.
    parameters: Vec<&'s str>,
}

struct Walk<'s> {
    language: &'s str,
    shape: &'static Shape,
    src: &'s [u8],
    symbols: HashMap<&'s str, Vec<&'s SymbolRec>>,
    /// The first name of a type that the file defines or imports, and whether it comes
    /// with the language.
    known: HashMap<&'s str, bool>,
    scopes: Vec<Scope<'s>>,
    found: Vec<TypeUse<'s>>,
}

impl<'s> Walk<'s> {
    fn new(parsed: &'s ParsedFile, language: &'s str, shape: &'static Shape, src: &'s [u8]) -> Walk<'s> {
        let mut walk = Walk {
            language,
            shape,
            src,
            symbols: HashMap::new(),
            known: HashMap::new(),
            scopes: Vec::new(),
            found: Vec::new(),
        };
        for import in &parsed.imports {
            let is_of_language = match language {
                lang::GO => go::is_standard_package(&import.module),
                _ => OF_THE_LANGUAGE.iter().any(|package| import.module.starts_with(package)),
            };
            walk.known.insert(&import.alias, is_of_language);
        }
        for s in &parsed.symbols {
            walk.symbols.entry(&s.name).or_default().push(s);
            if is_type(s) {
                walk.known.insert(&s.name, false);
            }
        }
        walk
    }

    fn text(&self, node: Node) -> &'s str {
        std::str::from_utf8(&self.src[node.byte_range()]).unwrap_or("")
    }

    /// Goes through the whole file, from the outside to the inside.
    fn file(&mut self, root: Node) {
        let mut cursor = root.walk();
        // The cursor counts the nodes around it each time that it is asked for them.
        let mut depth = 0;
        loop {
            let node = cursor.node();
            while self.scopes.last().is_some_and(|scope| scope.depth >= depth) {
                self.scopes.pop();
            }
            let mut all = self.shape.declarations.iter();
            if let Some((_, parts)) = all.find(|(kinds, _)| kinds.contains(&node.kind())) {
                self.declaration(node, parts, depth);
            }
            if cursor.goto_first_child() {
                depth += 1;
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
                depth -= 1;
            }
        }
    }

    fn declaration(&mut self, node: Node, parts: &[&str], depth: u32) {
        let around = self.scopes.last().and_then(|scope| scope.owner);
        self.scopes.push(Scope {
            depth,
            owner: self.symbol(node).or(around),
            parameters: self.type_parameters(node),
        });
        for part in children_in(node, parts) {
            for name in self.shape.names_in(part) {
                self.note(name);
            }
        }
    }

    /// The symbol of a declaration. A field has none, and is one of the class around.
    fn symbol(&self, node: Node) -> Option<&'s str> {
        // The grammar of Kotlin has the name of a `typealias` in another field.
        let in_field = |field| node.child_by_field_name(field);
        let name = in_field("name").or_else(|| in_field("type").filter(|_| node.kind() == "type_alias"))?;
        let line = line_of(name);
        let is_of_type = self.shape.types.contains(&node.kind());
        let called = self.symbols.get(self.text(name))?.iter();
        // A constructor has the name of its class, and a class can have one of its own name
        // around it.
        let fits = called.filter(|s| is_type(s) == is_of_type && s.start_line <= line && line <= s.end_line);
        fits.max_by_key(|s| s.start_line).map(|s| s.id.as_str())
    }

    /// `T` of `class Box<T extends Order>` and of `func (b *Box[T]) Put(one T)`.
    fn type_parameters(&self, node: Node) -> Vec<&'s str> {
        let mut found = Vec::new();
        for list in children_in(node, &["type_parameter_list", "type_parameters"]) {
            for parameter in children_in(list, &["type_parameter", "type_parameter_declaration"]) {
                let mut names = children_in(parameter, &["name"]);
                if names.is_empty() {
                    names = children_in(parameter, &["identifier", "type_identifier"]);
                    names.truncate(1);
                }
                found.extend(names.into_iter().map(|name| self.text(name)));
            }
        }
        for receiver in children_in(node, &["receiver"]) {
            let (_, list) = self.text(receiver).split_once('[').unwrap_or_default();
            let names = list.split([',', ']']).map(str::trim);
            found.extend(names.filter(|name| !name.is_empty()));
        }
        found
    }

    fn note(&mut self, node: Node) {
        let Some(name) = self.name(node) else { return };
        let first = name.split('.').next().unwrap_or(name);
        let is_parameter = self.scopes.iter().any(|scope| scope.parameters.contains(&first));
        let Some(owner) = self.scopes.last().and_then(|scope| scope.owner) else {
            return;
        };
        if !is_parameter && !self.is_of_language(name, first) {
            let line = line_of(node);
            self.found.push(TypeUse { owner, name, line });
        }
    }

    /// `Shop.Page` of `global::Shop.Page<Order>`.
    fn name(&self, node: Node) -> Option<&'s str> {
        let written = self.text(node).split('<').next()?.trim();
        let name = written.strip_prefix("global::").unwrap_or(written);
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
        (!name.is_empty() && name.chars().all(is_name)).then_some(name)
    }

    /// Whether the language has the type, and the file says nothing else of the `first` part
    /// of its name: `string`, `List`.
    fn is_of_language(&self, name: &str, first: &str) -> bool {
        match (self.known.get(first), self.language) {
            (Some(is_of_language), _) => *is_of_language,
            _ if OF_THE_LANGUAGE.iter().any(|package| name.starts_with(package)) => true,
            (None, lang::JAVA | lang::KOTLIN) => jvm_types::is_of_language(first),
            (None, _) => receivers::is_of_language(self.language, first),
        }
    }
}

fn is_type(s: &SymbolRec) -> bool {
    matches!(s.kind.as_str(), kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM)
}

/// The children of a node that have one of these kinds or stand in one of these fields.
fn children_in<'t>(node: Node<'t>, wanted: &[&str]) -> Vec<Node<'t>> {
    children_where(node, |field, kind| {
        wanted.contains(&kind) || field.is_some_and(|field| wanted.contains(&field))
    })
}

/// The children of a node for which `is_wanted` says so, by their field and kind.
fn children_where<'t>(node: Node<'t>, is_wanted: impl Fn(Option<&str>, &str) -> bool) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    let mut found = Vec::new();
    let mut is_more = cursor.goto_first_child();
    while is_more {
        let child = cursor.node();
        if child.is_named() && is_wanted(cursor.field_name(), child.kind()) {
            found.push(child);
        }
        is_more = cursor.goto_next_sibling();
    }
    found
}

fn line_of(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}
