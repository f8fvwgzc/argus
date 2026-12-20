//! One view of the Java and the Kotlin syntax tree: annotations, types, class
//! and method declarations, and chains of calls (`client.get().uri("/x")`).
//!
//! Nothing here walks down the tree without a bound: a chain is followed in a
//! loop, and everything else looks at the children of one node.

use tree_sitter::Node;

/// The named children of a node, without comments.
pub(super) fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|c| !is_comment(c.kind()))
        .collect()
}

pub(super) fn is_comment(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment")
}

/// Every child, the signs between the named ones too.
fn all_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).filter(|c| !is_comment(c.kind())).collect()
}

pub(super) fn child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// The named child that follows the sign `token` (`=` in `val a: T = value`).
fn child_after<'a>(node: Node<'a>, token: &str) -> Option<Node<'a>> {
    all_children(node)
        .into_iter()
        .skip_while(|c| c.kind() != token)
        .skip(1)
        .find(|c| c.is_named())
}

/// An argument of a call or an annotation.
#[derive(Debug, Clone, Copy)]
pub(super) struct Arg<'a> {
    /// "" when it is given by position.
    pub name: &'a str,
    pub value: Node<'a>,
}

#[derive(Debug, Clone)]
pub(super) struct Annotation<'a> {
    /// As written, with its package when that is written.
    pub name: &'a str,
    pub args: Vec<Arg<'a>>,
    pub node: Node<'a>,
}

impl<'a> Annotation<'a> {
    /// The argument with one of these names. `value` also finds the arguments
    /// given by position.
    pub fn arg(&self, names: &[&str]) -> Option<Node<'a>> {
        self.args
            .iter()
            .find(|a| names.contains(&a.name) || (a.name.is_empty() && names.contains(&"value")))
            .map(|a| a.value)
    }

    /// Every value of the argument with one of these names: the elements of an
    /// array, and in Kotlin the arguments of `@GetMapping("/a", "/b")`.
    pub fn values(&self, names: &[&str], text: &'a str) -> Vec<Node<'a>> {
        self.args
            .iter()
            .filter(|a| names.contains(&a.name) || (a.name.is_empty() && names.contains(&"value")))
            .flat_map(|a| elements(a.value, text))
            .collect()
    }

    /// Whether a flag is written as `true` or `false`.
    pub fn flag(&self, name: &str, text: &str) -> Option<bool> {
        match slice(self.arg(&[name])?, text) {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

/// A type as written.
#[derive(Debug, Clone, Default)]
pub(super) struct Type<'a> {
    /// Without type arguments, `?` and annotations: `List`, `b.Base`.
    pub name: String,
    pub args: Vec<Node<'a>>,
}

impl Type<'_> {
    /// The last part of the name.
    pub fn simple(&self) -> &str {
        last_segment(&self.name)
    }
}

pub(super) fn last_segment(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

pub(super) fn slice<'a>(node: Node, text: &'a str) -> &'a str {
    text.get(node.byte_range()).unwrap_or("")
}

/// The text of a node on one line.
pub(super) fn one_line(node: Node, text: &str) -> String {
    slice(node, text).split_whitespace().collect::<Vec<_>>().join(" ")
}

const KOTLIN_TYPES: &[&str] = &[
    "user_type",
    "nullable_type",
    "non_nullable_type",
    "parenthesized_type",
    "function_type",
];

fn is_kotlin_type(node: &Node) -> bool {
    KOTLIN_TYPES.contains(&node.kind())
}

/// Reads a type; `None` for one without a name (a function type).
pub(super) fn type_of<'a>(node: Node<'a>, text: &'a str) -> Option<Type<'a>> {
    let mut node = node;
    // `@NotNull String`, `(Owner)?`: a few wrappers at most.
    for _ in 0..8 {
        let inner = match node.kind() {
            "nullable_type" | "non_nullable_type" | "parenthesized_type" => {
                children(node).into_iter().find(is_kotlin_type)
            }
            "annotated_type" => children(node).into_iter().find(|c| !c.kind().ends_with("annotation")),
            "type_projection" => children(node).into_iter().find(is_kotlin_type),
            _ => break,
        };
        node = inner?;
    }
    let mut found = Type::default();
    match node.kind() {
        "type_identifier" | "scoped_type_identifier" | "integral_type" | "floating_point_type" | "boolean_type" => {
            found.name = without_spaces(slice(node, text));
        }
        "generic_type" => {
            for c in children(node) {
                if c.kind() == "type_arguments" {
                    found.args = children(c);
                } else {
                    found.name = without_spaces(slice(c, text));
                }
            }
        }
        "array_type" => found.name = without_spaces(slice(node, text)),
        "user_type" => {
            for c in children(node) {
                match c.kind() {
                    "identifier" => {
                        if !found.name.is_empty() {
                            found.name.push('.');
                        }
                        found.name.push_str(slice(c, text));
                    }
                    "type_arguments" => found.args = children(c),
                    _ => {}
                }
            }
        }
        _ => return None,
    }
    (!found.name.is_empty()).then_some(found)
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

/// The annotations written in front of a declaration.
pub(super) fn annotations<'a>(declaration: Node<'a>, text: &'a str) -> Vec<Annotation<'a>> {
    let Some(modifiers) = child_of_kind(declaration, "modifiers") else {
        return Vec::new();
    };
    children(modifiers)
        .into_iter()
        .flat_map(|m| annotation(m, text))
        .collect()
}

/// The annotations a node stands for: one, several in Kotlin's `@[A B]`, or
/// none when it is something else.
fn annotation<'a>(node: Node<'a>, text: &'a str) -> Vec<Annotation<'a>> {
    match node.kind() {
        "marker_annotation" | "annotation" => {}
        _ => return Vec::new(),
    }
    if let Some(name) = node.child_by_field_name("name") {
        let args = node.child_by_field_name("arguments");
        return vec![Annotation {
            name: slice(name, text),
            args: args.map_or(Vec::new(), |a| arguments(a, text)),
            node,
        }];
    }
    children(node)
        .into_iter()
        .filter_map(|c| match c.kind() {
            "user_type" => Some(Annotation {
                name: slice(c, text),
                args: Vec::new(),
                node,
            }),
            "constructor_invocation" => Some(Annotation {
                name: slice(child_of_kind(c, "user_type")?, text),
                args: child_of_kind(c, "value_arguments").map_or(Vec::new(), |a| arguments(a, text)),
                node,
            }),
            _ => None,
        })
        .collect()
}

/// The annotations in an `annotated_expression` in front of a Kotlin class. The
/// grammar can read `@Controller @RequestMapping("/orders")` as a statement:
/// an annotated text in parentheses.
pub(super) fn loose_annotations<'a>(node: Node<'a>, text: &'a str) -> Vec<Annotation<'a>> {
    let mut found: Vec<Annotation<'a>> = Vec::new();
    let mut node = Some(node);
    for _ in 0..64 {
        let Some(n) = node.take() else { break };
        for part in children(n) {
            match part.kind() {
                "annotated_expression" => node = Some(part),
                "parenthesized_expression" => {
                    if let Some(last) = found.last_mut() {
                        last.args = arguments(part, text);
                        return found;
                    }
                }
                _ => found.extend(annotation(part, text)),
            }
        }
    }
    // Anything else is a statement with annotations.
    Vec::new()
}

/// The annotations given as the value of an argument: `@Index(...)`,
/// `{@Index(...), ...}`, and in Kotlin, without the `@`, `[Index(...)]`.
pub(super) fn nested_annotations<'a>(value: Node<'a>, text: &'a str) -> Vec<Annotation<'a>> {
    elements(value, text)
        .into_iter()
        .flat_map(|n| {
            if n.kind() != "call_expression" {
                return annotation(n, text);
            }
            let parts = children(n);
            let (Some(name), Some(args)) = (parts.first(), child_of_kind(n, "value_arguments")) else {
                return Vec::new();
            };
            vec![Annotation {
                name: slice(*name, text),
                args: arguments(args, text),
                node: n,
            }]
        })
        .collect()
}

/// The arguments between the parentheses of a call or an annotation.
pub(super) fn arguments<'a>(list: Node<'a>, text: &'a str) -> Vec<Arg<'a>> {
    children(list)
        .into_iter()
        .filter_map(|a| match a.kind() {
            "element_value_pair" => Some(Arg {
                name: slice(a.child_by_field_name("key")?, text),
                value: a.child_by_field_name("value")?,
            }),
            "value_argument" => {
                let parts = all_children(a);
                match parts.iter().position(|p| p.kind() == "=") {
                    Some(eq) => Some(Arg {
                        name: slice(*parts.first()?, text),
                        value: parts.get(eq + 1..)?.iter().copied().find(Node::is_named)?,
                    }),
                    None => Some(Arg {
                        name: "",
                        value: parts.into_iter().find(Node::is_named)?,
                    }),
                }
            }
            _ => Some(Arg { name: "", value: a }),
        })
        .collect()
}

/// The elements of an array that is written out, or the value itself.
pub(super) fn elements<'a>(value: Node<'a>, text: &'a str) -> Vec<Node<'a>> {
    match value.kind() {
        "element_value_array_initializer" | "array_initializer" | "collection_literal" => children(value),
        "call_expression" => {
            let is_array = children(value)
                .first()
                .is_some_and(|f| matches!(slice(*f, text), "arrayOf" | "listOf" | "setOf"));
            match child_of_kind(value, "value_arguments") {
                Some(args) if is_array => arguments(args, text).into_iter().map(|a| a.value).collect(),
                _ => vec![value],
            }
        }
        _ => vec![value],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClassKind {
    Class,
    Interface,
    /// Kotlin's `object`, a companion too.
    Object,
    Enum,
    Annotation,
}

/// A class, interface or object of the file.
#[derive(Debug, Clone)]
pub(super) struct Class<'a> {
    pub name: &'a str,
    pub kind: ClassKind,
    pub node: Node<'a>,
    pub is_abstract: bool,
    pub is_companion: bool,
    pub annotations: Vec<Annotation<'a>>,
    pub type_parameters: Vec<&'a str>,
    pub bases: Vec<Base<'a>>,
    pub fields: Vec<Field<'a>>,
    pub methods: Vec<Method<'a>>,
    /// The class it is written in, as an index into the classes of the file.
    pub outer: Option<usize>,
}

/// What a class extends or implements.
#[derive(Debug, Clone)]
pub(super) struct Base<'a> {
    pub ty: Type<'a>,
    /// A class, not an interface.
    pub is_class: bool,
    /// What Kotlin gives to its constructor: `Table("users")`.
    pub args: Vec<Arg<'a>>,
}

#[derive(Debug, Clone)]
pub(super) struct Field<'a> {
    pub name: &'a str,
    /// The line the name is on.
    pub line: i64,
    pub ty: Option<Type<'a>>,
    /// The type as it is written, on one line.
    pub ty_text: String,
    pub annotations: Vec<Annotation<'a>>,
    pub is_static: bool,
    /// Cannot be assigned again.
    pub is_final: bool,
    pub is_transient: bool,
    /// Kotlin: computed by a getter or a delegate, nothing is stored.
    pub is_computed: bool,
    pub value: Option<Node<'a>>,
    pub node: Node<'a>,
}

#[derive(Debug, Clone)]
pub(super) struct Method<'a> {
    pub name: &'a str,
    pub annotations: Vec<Annotation<'a>>,
    pub returns: Option<Type<'a>>,
    pub returns_text: String,
    pub has_body: bool,
    pub is_static: bool,
    pub has_parameters: bool,
    pub node: Node<'a>,
}

/// A parameter of a method.
#[derive(Debug, Clone)]
pub(super) struct Parameter<'a> {
    pub name: &'a str,
    pub ty: Option<Type<'a>>,
}

fn has_modifier(declaration: Node, word: &str, text: &str) -> bool {
    let Some(modifiers) = child_of_kind(declaration, "modifiers") else {
        return false;
    };
    all_children(modifiers)
        .iter()
        .any(|m| !m.kind().ends_with("annotation") && slice(*m, text) == word)
}

/// Whether a node declares a class, an interface or an object.
pub(super) fn is_class(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "record_declaration"
            | "enum_declaration"
            | "annotation_type_declaration"
            | "object_declaration"
            | "companion_object"
    )
}

/// Reads a declaration, without the classes written inside it.
pub(super) fn class<'a>(node: Node<'a>, outer: Option<usize>, text: &'a str) -> Option<Class<'a>> {
    let companion = node.kind() == "companion_object";
    let name = match node.child_by_field_name("name") {
        Some(name) => slice(name, text),
        None if companion => "Companion",
        None => return None,
    };
    let kind = match node.kind() {
        "interface_declaration" => ClassKind::Interface,
        "enum_declaration" => ClassKind::Enum,
        "annotation_type_declaration" => ClassKind::Annotation,
        "object_declaration" | "companion_object" => ClassKind::Object,
        _ if child_of_kind(node, "interface").is_some() => ClassKind::Interface,
        _ if has_modifier(node, "enum", text) => ClassKind::Enum,
        _ if has_modifier(node, "annotation", text) => ClassKind::Annotation,
        _ => ClassKind::Class,
    };
    let mut found = Class {
        name,
        kind,
        node,
        is_abstract: has_modifier(node, "abstract", text),
        is_companion: companion,
        annotations: annotations(node, text),
        type_parameters: type_parameters(node, text),
        bases: bases(node, text),
        fields: Vec::new(),
        methods: Vec::new(),
        outer,
    };
    // The components of a Java record and Kotlin's constructor properties.
    if let Some(parameters) = node.child_by_field_name("parameters") {
        found.fields.extend(record_components(parameters, text));
    }
    if let Some(constructor) = child_of_kind(node, "primary_constructor") {
        found.fields.extend(constructor_properties(constructor, text));
    }
    let body = node
        .child_by_field_name("body")
        .or_else(|| child_of_kind(node, "class_body"))
        .or_else(|| child_of_kind(node, "enum_class_body"));
    for member in body.map_or(Vec::new(), members) {
        match member.kind() {
            "field_declaration" | "constant_declaration" => {
                found
                    .fields
                    .extend(java_fields(member, kind == ClassKind::Interface, text));
            }
            "property_declaration" => found.fields.extend(property(member, text)),
            "method_declaration" | "function_declaration" => found.methods.extend(method(member, text)),
            _ => {}
        }
    }
    Some(found)
}

fn members(body: Node<'_>) -> Vec<Node<'_>> {
    children(body)
        .into_iter()
        .flat_map(|m| {
            if m.kind() == "enum_body_declarations" {
                children(m)
            } else {
                vec![m]
            }
        })
        .collect()
}

fn type_parameters<'a>(node: Node<'a>, text: &'a str) -> Vec<&'a str> {
    let Some(list) = child_of_kind(node, "type_parameters") else {
        return Vec::new();
    };
    children(list)
        .into_iter()
        .filter_map(|p| {
            children(p)
                .into_iter()
                .find(|c| matches!(c.kind(), "type_identifier" | "identifier"))
        })
        .map(|n| slice(n, text))
        .collect()
}

fn bases<'a>(node: Node<'a>, text: &'a str) -> Vec<Base<'a>> {
    let mut out = Vec::new();
    let mut add = |ty: Option<Type<'a>>, is_class: bool, args: Vec<Arg<'a>>| {
        if let Some(ty) = ty {
            out.push(Base { ty, is_class, args });
        }
    };
    for part in children(node) {
        match part.kind() {
            "superclass" => {
                for c in children(part) {
                    add(type_of(c, text), true, Vec::new());
                }
            }
            "super_interfaces" | "extends_interfaces" => {
                for list in children(part) {
                    for c in children(list) {
                        add(type_of(c, text), false, Vec::new());
                    }
                }
            }
            "delegation_specifiers" => {
                for specifier in children(part) {
                    let Some(inner) = children(specifier).into_iter().find(|c| c.kind() != "annotation") else {
                        continue;
                    };
                    match inner.kind() {
                        "constructor_invocation" => {
                            let ty = child_of_kind(inner, "user_type").and_then(|t| type_of(t, text));
                            let args =
                                child_of_kind(inner, "value_arguments").map_or(Vec::new(), |a| arguments(a, text));
                            add(ty, true, args);
                        }
                        // `Base by other` hands the interface to another object.
                        "explicit_delegation" => {
                            let ty = children(inner).first().and_then(|t| type_of(*t, text));
                            add(ty, false, Vec::new());
                        }
                        _ => add(type_of(inner, text), false, Vec::new()),
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn line_of(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

fn java_fields<'a>(node: Node<'a>, in_interface: bool, text: &'a str) -> Vec<Field<'a>> {
    let annotations = annotations(node, text);
    let ty_node = node.child_by_field_name("type");
    let ty = ty_node.and_then(|t| type_of(t, text));
    let ty_text = ty_node.map_or(String::new(), |t| one_line(t, text));
    let is_static = in_interface || has_modifier(node, "static", text);
    let is_final = in_interface || has_modifier(node, "final", text);
    let is_transient = has_modifier(node, "transient", text);
    children(node)
        .into_iter()
        .filter(|d| d.kind() == "variable_declarator")
        .filter_map(|d| {
            let name = d.child_by_field_name("name")?;
            let dimensions = d.child_by_field_name("dimensions").map_or("", |x| slice(x, text));
            Some(Field {
                name: slice(name, text),
                line: line_of(name),
                ty: ty.clone(),
                ty_text: format!("{ty_text}{dimensions}"),
                annotations: annotations.clone(),
                is_static,
                is_final,
                is_transient,
                is_computed: false,
                value: d.child_by_field_name("value"),
                node,
            })
        })
        .collect()
}

fn record_components<'a>(parameters: Node<'a>, text: &'a str) -> Vec<Field<'a>> {
    children(parameters)
        .into_iter()
        .filter_map(|p| {
            let name = p.child_by_field_name("name")?;
            let ty = p.child_by_field_name("type")?;
            Some(Field {
                name: slice(name, text),
                line: line_of(name),
                ty: type_of(ty, text),
                ty_text: one_line(ty, text),
                annotations: annotations(p, text),
                is_static: false,
                is_final: true,
                is_transient: false,
                is_computed: false,
                value: None,
                node: p,
            })
        })
        .collect()
}

/// The parameters of a Kotlin constructor written with `val` or `var`.
fn constructor_properties<'a>(constructor: Node<'a>, text: &'a str) -> Vec<Field<'a>> {
    class_parameters(constructor)
        .into_iter()
        .filter_map(|p| {
            let is_final = child_of_kind(p, "val").is_some();
            if !is_final && child_of_kind(p, "var").is_none() {
                return None;
            }
            let name = child_of_kind(p, "identifier")?;
            let ty = children(p).into_iter().find(is_kotlin_type);
            Some(Field {
                name: slice(name, text),
                line: line_of(name),
                ty: ty.and_then(|t| type_of(t, text)),
                ty_text: ty.map_or(String::new(), |t| one_line(t, text)),
                annotations: annotations(p, text),
                is_static: false,
                // A default value, which the caller may replace.
                is_final: false,
                is_transient: false,
                is_computed: false,
                value: child_after(p, "="),
                node: p,
            })
        })
        .collect()
}

fn class_parameters(constructor: Node<'_>) -> Vec<Node<'_>> {
    child_of_kind(constructor, "class_parameters").map_or(Vec::new(), children)
}

/// Every parameter of Kotlin's primary constructor, a property or not.
pub(super) fn constructor_parameters<'a>(class: Node<'a>, text: &'a str) -> Vec<Parameter<'a>> {
    let Some(constructor) = child_of_kind(class, "primary_constructor") else {
        return Vec::new();
    };
    class_parameters(constructor)
        .into_iter()
        .filter_map(|p| {
            Some(Parameter {
                name: slice(child_of_kind(p, "identifier")?, text),
                ty: children(p)
                    .into_iter()
                    .find(is_kotlin_type)
                    .and_then(|t| type_of(t, text)),
            })
        })
        .collect()
}

/// A Kotlin property, of a class, a file or a function.
pub(super) fn property<'a>(node: Node<'a>, text: &'a str) -> Option<Field<'a>> {
    let variable = child_of_kind(node, "variable_declaration")?;
    let name = child_of_kind(variable, "identifier")?;
    let ty = children(variable).into_iter().find(is_kotlin_type);
    let value = child_after(node, "=");
    let getter = child_of_kind(node, "getter").is_some_and(|g| child_of_kind(g, "function_body").is_some());
    let delegated = child_of_kind(node, "property_delegate").is_some();
    // A receiver (`val Route.x`) makes it a function in disguise.
    let extension = children(node).iter().any(is_kotlin_type);
    Some(Field {
        name: slice(name, text),
        line: line_of(name),
        ty: ty.and_then(|t| type_of(t, text)),
        ty_text: ty.map_or(String::new(), |t| one_line(t, text)),
        annotations: annotations(node, text),
        is_static: false,
        is_final: child_of_kind(node, "val").is_some() && !getter && !has_modifier(node, "open", text),
        is_transient: false,
        is_computed: extension || delegated || (getter && value.is_none()),
        value,
        node,
    })
}

fn method<'a>(node: Node<'a>, text: &'a str) -> Option<Method<'a>> {
    let name = node.child_by_field_name("name")?;
    let parameters = node
        .child_by_field_name("parameters")
        .or_else(|| child_of_kind(node, "function_value_parameters"));
    let returns = node.child_by_field_name("type").or_else(|| {
        children(node)
            .into_iter()
            .skip_while(|c| c.kind() != "function_value_parameters")
            .find(is_kotlin_type)
    });
    Some(Method {
        name: slice(name, text),
        annotations: annotations(node, text),
        returns: returns.and_then(|t| type_of(t, text)),
        returns_text: returns.map_or(String::new(), |t| one_line(t, text)),
        has_body: node.child_by_field_name("body").is_some() || child_of_kind(node, "function_body").is_some(),
        is_static: has_modifier(node, "static", text),
        has_parameters: parameters.is_some_and(|p| !children(p).is_empty()),
        node,
    })
}

/// The type a Kotlin function extends: `Route` in `fun Route.orders()`.
pub(super) fn receiver_type<'a>(function: Node<'a>, text: &'a str) -> Option<Type<'a>> {
    let name = function.child_by_field_name("name")?;
    children(function)
        .into_iter()
        .take_while(|c| c.start_byte() < name.start_byte())
        .find(is_kotlin_type)
        .and_then(|t| type_of(t, text))
}

/// The parameters of a method or constructor.
pub(super) fn parameters<'a>(function: Node<'a>, text: &'a str) -> Vec<Parameter<'a>> {
    let list = function
        .child_by_field_name("parameters")
        .or_else(|| child_of_kind(function, "function_value_parameters"));
    list.map_or(Vec::new(), children)
        .into_iter()
        .filter_map(|p| {
            if let (Some(name), Some(ty)) = (p.child_by_field_name("name"), p.child_by_field_name("type")) {
                return Some(Parameter {
                    name: slice(name, text),
                    ty: type_of(ty, text),
                });
            }
            (p.kind() == "parameter").then_some(())?;
            Some(Parameter {
                name: slice(child_of_kind(p, "identifier")?, text),
                ty: children(p)
                    .into_iter()
                    .find(is_kotlin_type)
                    .and_then(|t| type_of(t, text)),
            })
        })
        .collect()
}

/// One step of a chain: a name, or a call of it.
#[derive(Debug, Clone)]
pub(super) struct Link<'a> {
    pub name: &'a str,
    pub is_call: bool,
    pub args: Vec<Arg<'a>>,
    /// Kotlin's block after the parentheses.
    pub lambda: Option<Node<'a>>,
    /// The types in `get<Order>()`.
    pub types: Vec<Node<'a>>,
    /// First and last line of the name and its arguments.
    pub lines: (i64, i64),
}

impl<'a> Link<'a> {
    /// The argument at a position, when it is given without a name or with one
    /// of `names`.
    pub fn arg(&self, at: usize, names: &[&str]) -> Option<Node<'a>> {
        self.args
            .iter()
            .find(|a| !a.name.is_empty() && names.contains(&a.name))
            .or_else(|| self.args.get(at).filter(|a| a.name.is_empty()))
            .map(|a| a.value)
    }

    /// The block given to the call, behind it or between its parentheses.
    pub fn block(&self) -> Option<Node<'a>> {
        self.lambda
            .or_else(|| self.args.last().map(|a| a.value).filter(|v| is_lambda(*v)))
    }
}

pub(super) fn is_lambda(node: Node) -> bool {
    matches!(
        node.kind(),
        "lambda_expression" | "lambda_literal" | "anonymous_function" | "annotated_lambda"
    )
}

/// `client.get().uri("/x")` as its steps, in the order they are written:
/// `client`, `get()`, `uri("/x")`. `this.` is left out.
#[derive(Debug, Clone, Default)]
pub(super) struct Chain<'a> {
    /// What the first step is called on, when that is no name: a string, a
    /// `new X()`, an expression in parentheses.
    pub root: Option<Node<'a>>,
    pub links: Vec<Link<'a>>,
}

/// Takes a call or a dotted name apart.
pub(super) fn chain<'a>(node: Node<'a>, text: &'a str) -> Chain<'a> {
    let mut links: Vec<Link<'a>> = Vec::new();
    let mut root = None;
    let mut cur = node;
    // The block of a Kotlin call that has its parentheses one node further in.
    let mut block: Option<Node<'a>> = None;
    loop {
        let next = match cur.kind() {
            "method_invocation" => {
                let Some(name) = cur.child_by_field_name("name") else {
                    break;
                };
                let args = cur.child_by_field_name("arguments");
                links.push(Link {
                    name: slice(name, text),
                    is_call: true,
                    args: args.map_or(Vec::new(), |a| arguments(a, text)),
                    lambda: None,
                    types: Vec::new(),
                    lines: (line_of(name), cur.end_position().row as i64 + 1),
                });
                cur.child_by_field_name("object")
            }
            "field_access" => {
                let Some(name) = cur.child_by_field_name("field") else {
                    break;
                };
                links.push(plain_link(name, text));
                cur.child_by_field_name("object")
            }
            "call_expression" => {
                let parts = children(cur);
                let Some(&callee) = parts.first() else { break };
                let args = parts.iter().copied().find(|p| p.kind() == "value_arguments");
                let types = parts.iter().copied().find(|p| p.kind() == "type_arguments");
                let lambda = parts
                    .iter()
                    .copied()
                    .find(|p| p.kind() == "annotated_lambda")
                    .and_then(|l| child_of_kind(l, "lambda_literal"));
                if args.is_none() && callee.kind() == "call_expression" && block.is_none() {
                    block = lambda;
                    cur = callee;
                    continue;
                }
                let (name, object) = match callee.kind() {
                    "identifier" => (callee, None),
                    "navigation_expression" => {
                        let parts = children(callee);
                        match (parts.first(), parts.last()) {
                            (Some(object), Some(name)) if parts.len() > 1 => (*name, Some(*object)),
                            _ => {
                                root = Some(callee);
                                break;
                            }
                        }
                    }
                    _ => {
                        // `handler(x)(y)`: what is called has no name.
                        root = Some(callee);
                        links.push(Link {
                            name: "",
                            is_call: true,
                            args: args.map_or(Vec::new(), |a| arguments(a, text)),
                            lambda: lambda.or(block.take()),
                            types: Vec::new(),
                            lines: (line_of(callee), cur.end_position().row as i64 + 1),
                        });
                        break;
                    }
                };
                links.push(Link {
                    name: slice(name, text).trim_matches('`'),
                    is_call: true,
                    args: args.map_or(Vec::new(), |a| arguments(a, text)),
                    lambda: lambda.or(block.take()),
                    types: types.map_or(Vec::new(), children),
                    lines: (line_of(name), cur.end_position().row as i64 + 1),
                });
                object
            }
            "navigation_expression" => {
                let parts = children(cur);
                let (Some(object), Some(name)) = (parts.first(), parts.last()) else {
                    break;
                };
                if parts.len() < 2 {
                    root = Some(*object);
                    break;
                }
                links.push(plain_link(*name, text));
                Some(*object)
            }
            "identifier" | "type_identifier" => {
                links.push(plain_link(cur, text));
                None
            }
            "scoped_identifier" => {
                links.extend(children(cur).last().map(|n| plain_link(*n, text)));
                children(cur).first().copied()
            }
            "this" | "this_expression" => None,
            "parenthesized_expression" => children(cur).first().copied(),
            // `x!!`
            "unary_expression" if slice(cur, text).ends_with("!!") => cur.child_by_field_name("argument"),
            _ => {
                root = Some(cur);
                None
            }
        };
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    links.reverse();
    Chain { root, links }
}

fn plain_link<'a>(name: Node<'a>, text: &'a str) -> Link<'a> {
    Link {
        name: slice(name, text).trim_matches('`'),
        is_call: false,
        args: Vec::new(),
        lambda: None,
        types: Vec::new(),
        lines: (line_of(name), line_of(name)),
    }
}

/// `Owner` in `Owner.class`, `Owner::class` and `Owner::class.java`.
pub(super) fn class_literal<'a>(node: Node<'a>, text: &'a str) -> Option<&'a str> {
    let written = slice(node, text);
    let name = match node.kind() {
        "class_literal" => written.strip_suffix("class")?.trim_end().strip_suffix('.')?,
        "callable_reference" | "navigation_expression" => {
            written
                .split_once("::")
                .filter(|(_, rest)| {
                    let rest = rest.trim();
                    rest == "class"
                        || rest
                            .strip_prefix("class")
                            .is_some_and(|r| r.trim_start().starts_with(".java"))
                })?
                .0
        }
        _ => return None,
    };
    let name = name.trim();
    let is_name = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    is_name.then_some(name)
}

/// `handler::list`: what stands before the `::` ("" for `this` and nothing)
/// and the name after it.
pub(super) fn method_reference<'a>(node: Node<'a>, text: &'a str) -> Option<(&'a str, &'a str)> {
    if !matches!(
        node.kind(),
        "method_reference" | "callable_reference" | "navigation_expression"
    ) {
        return None;
    }
    let (object, name) = slice(node, text).rsplit_once("::")?;
    let (object, name) = (object.trim(), name.trim());
    let object = object.strip_prefix("this.").unwrap_or(object);
    let dotted = |s: &str| s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$'));
    if !dotted(object) || !dotted(name) || matches!(name, "class" | "new" | "") {
        return None;
    }
    Some((if object == "this" { "" } else { object }, name))
}
