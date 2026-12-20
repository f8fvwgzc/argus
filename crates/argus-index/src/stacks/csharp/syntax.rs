//! The C# syntax tree, as the readers need it: children, types, attributes,
//! arguments and call chains.

use crate::stacks::Source;
use std::rc::Rc;
use tree_sitter::Node;

/// The named children of a node, without comments.
pub(super) fn children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).filter(|n| n.kind() != "comment");
    found.collect()
}

pub(super) fn child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).find(|n| n.kind() == kind);
    found
}

/// Source text of an expression on one line, as it can stand in a `${...}` hole:
/// short, and without the signs that would end the hole or split a path.
pub(super) fn hole_text(written: &str) -> String {
    let mut out = String::new();
    for c in written.chars().take(200) {
        if c.is_whitespace() {
            continue;
        }
        if matches!(c, '/' | '{' | '}' | '?' | '#' | '$' | '"') {
            break;
        }
        out.push(c);
        if out.len() >= 60 {
            break;
        }
    }
    out
}

/// A type as written, taken apart.
#[derive(Debug, Clone, Default)]
pub(super) struct Type<'a> {
    /// The last name: `Order` for `Shop.Order?`, `List` for `List<Order>`.
    pub name: &'a str,
    /// The type arguments. Shared, because a variable's type is asked for often.
    pub args: Rc<[Node<'a>]>,
    /// Written with a `?`.
    pub optional: bool,
    pub array: bool,
    /// A keyword such as `int` or `string`.
    pub keyword: bool,
}

impl<'a> Type<'a> {
    pub fn of(src: &Source<'a>, node: Node<'a>) -> Type<'a> {
        let mut ty = Type::default();
        let mut cur = node;
        loop {
            let next = match cur.kind() {
                "nullable_type" => {
                    ty.optional |= !ty.array;
                    cur.child_by_field_name("type")
                }
                "array_type" => {
                    ty.array = true;
                    cur.child_by_field_name("type")
                }
                "qualified_name" | "alias_qualified_name" => cur.child_by_field_name("name"),
                "primary_constructor_base_type" => cur.child_by_field_name("type"),
                "generic_name" => {
                    if let Some(list) = child_of_kind(cur, "type_argument_list") {
                        ty.args = children(list).into();
                    }
                    child_of_kind(cur, "identifier")
                }
                "identifier" => {
                    ty.name = src.text(cur);
                    None
                }
                "predefined_type" => {
                    ty.name = src.text(cur);
                    ty.keyword = true;
                    None
                }
                _ => None,
            };
            match next {
                Some(n) => cur = n,
                None => return ty,
            }
        }
    }

    /// The type in a `Nullable<T>` written out, or the type itself.
    pub fn unwrapped(self, src: &Source<'a>) -> Type<'a> {
        match (self.name, &self.args[..]) {
            ("Nullable", [inner]) if !self.array => Type {
                optional: true,
                ..Type::of(src, *inner)
            },
            _ => self,
        }
    }

    /// The name of the n-th type argument.
    pub fn arg(&self, src: &Source<'a>, n: usize) -> &'a str {
        self.args.get(n).map_or("", |a| Type::of(src, *a).name)
    }
}

/// `[HttpGet("{id}", Name = "x")]`.
#[derive(Debug, Clone)]
pub(super) struct Attribute<'a> {
    /// The last name, without the ending `Attribute`.
    pub name: &'a str,
    pub args: Args<'a>,
    pub node: Node<'a>,
}

/// The attributes written on a declaration.
pub(super) fn attributes<'a>(src: &Source<'a>, declaration: Node<'a>) -> Vec<Attribute<'a>> {
    let mut found = Vec::new();
    for list in children(declaration) {
        if list.kind() != "attribute_list" {
            continue;
        }
        for node in children(list) {
            let Some(name) = node.child_by_field_name("name").filter(|_| node.kind() == "attribute") else {
                continue;
            };
            let name = Type::of(src, name).name;
            let args = child_of_kind(node, "attribute_argument_list");
            found.push(Attribute {
                name: name.strip_suffix("Attribute").filter(|n| !n.is_empty()).unwrap_or(name),
                args: args.map_or_else(Args::default, |list| Args::of(src, list)),
                node,
            });
        }
    }
    found
}

pub(super) fn modifiers<'a>(src: &Source<'a>, declaration: Node<'a>) -> Vec<&'a str> {
    let found = children(declaration).into_iter().filter(|n| n.kind() == "modifier");
    found.map(|n| src.text(n)).collect()
}

/// The arguments of a call or an attribute.
#[derive(Debug, Clone, Default)]
pub(super) struct Args<'a>(pub Vec<(Option<&'a str>, Node<'a>)>);

impl<'a> Args<'a> {
    /// Reads an `argument_list` or an `attribute_argument_list`.
    pub fn of(src: &Source<'a>, list: Node<'a>) -> Args<'a> {
        let mut found = Vec::new();
        for arg in children(list) {
            if !matches!(arg.kind(), "argument" | "attribute_argument") {
                continue;
            }
            let name = arg.child_by_field_name("name");
            let value = children(arg).into_iter().rfind(|n| Some(*n) != name);
            if let Some(value) = value {
                found.push((name.map(|n| src.text(n)), value));
            }
        }
        Args(found)
    }

    /// The argument with this name.
    pub fn named(&self, name: &str) -> Option<Node<'a>> {
        self.0.iter().find(|(n, _)| *n == Some(name)).map(|(_, v)| *v)
    }

    /// The argument with this name, or the one at this position without a name.
    pub fn get(&self, name: &str, position: usize) -> Option<Node<'a>> {
        self.named(name).or_else(|| match self.0.get(position) {
            Some((None, value)) => Some(*value),
            _ => None,
        })
    }

    /// The arguments without a name.
    pub fn unnamed(&self) -> impl Iterator<Item = Node<'a>> + '_ {
        self.0.iter().filter(|(n, _)| n.is_none()).map(|(_, v)| *v)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// One step of a call chain: `.Where(x => ...)`, or `.Orders` without arguments.
#[derive(Debug, Clone)]
pub(super) struct Link<'a> {
    pub name: &'a str,
    pub types: Rc<[Node<'a>]>,
    /// `None` when it is a member and no call.
    pub args: Option<Args<'a>>,
    /// The whole expression up to and with this step.
    pub node: Node<'a>,
}

impl<'a> Link<'a> {
    /// The n-th argument, by name or position.
    pub fn arg(&self, name: &str, position: usize) -> Option<Node<'a>> {
        self.args.as_ref()?.get(name, position)
    }

    pub fn is_call(&self) -> bool {
        self.args.is_some()
    }
}

/// `a.B.C(1).D<T>()`, from left to right.
#[derive(Debug, Clone)]
pub(super) struct Chain<'a> {
    /// What the first step is taken on; `None` for a call without a receiver
    /// (`Find(1).Name`).
    pub root: Option<Node<'a>>,
    pub links: Vec<Link<'a>>,
    /// Every node the chain is made of, so that the walk does not start again
    /// in the middle of it.
    pub nodes: Vec<usize>,
}

impl<'a> Chain<'a> {
    /// Takes an expression apart. Parentheses, casts, `await` and `!` around a
    /// part are looked through. Chains can be very long, so this is a loop.
    pub fn of(src: &Source<'a>, node: Node<'a>) -> Chain<'a> {
        let mut links: Vec<Link<'a>> = Vec::new();
        let mut nodes = Vec::new();
        // The arguments of a call whose name comes next.
        let mut call: Option<(Args<'a>, Node<'a>)> = None;
        let mut cur = node;
        let root = loop {
            nodes.push(cur.id());
            let next = match cur.kind() {
                "invocation_expression" if call.is_none() => {
                    let args = cur.child_by_field_name("arguments");
                    call = Some((args.map_or_else(Args::default, |a| Args::of(src, a)), cur));
                    let function = cur.child_by_field_name("function");
                    if let Some(f) = function.filter(|f| matches!(f.kind(), "identifier" | "generic_name")) {
                        nodes.push(f.id());
                        let (args, whole) = call.take().unwrap_or((Args::default(), cur));
                        links.push(link(src, f, Some(args), whole));
                        break None;
                    }
                    function
                }
                "member_access_expression" => {
                    if let Some(name) = cur.child_by_field_name("name") {
                        let (args, whole) = call.take().map_or((None, cur), |(a, w)| (Some(a), w));
                        links.push(link(src, name, args, whole));
                    }
                    cur.child_by_field_name("expression")
                }
                "conditional_access_expression" => {
                    let binding = child_of_kind(cur, "member_binding_expression");
                    let Some(name) = binding.and_then(|b| b.child_by_field_name("name")) else {
                        break Some(cur);
                    };
                    let (args, whole) = call.take().map_or((None, cur), |(a, w)| (Some(a), w));
                    links.push(link(src, name, args, whole));
                    cur.child_by_field_name("condition")
                }
                "parenthesized_expression" | "await_expression" | "postfix_unary_expression" if call.is_none() => {
                    children(cur).first().copied()
                }
                "cast_expression" if call.is_none() => cur.child_by_field_name("value"),
                _ => None,
            };
            match next {
                Some(n) => cur = n,
                None => break Some(cur),
            }
        };
        links.reverse();
        Chain { root, links, nodes }
    }

    /// The names of a chain that has no call: `Orders.Create`.
    pub fn dotted(&self, src: &Source<'a>) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(root) = self.root {
            parts.push(simple_name(src, root)?);
        }
        for link in &self.links {
            if link.is_call() {
                return None;
            }
            parts.push(link.name);
        }
        Some(parts.join("."))
    }
}

fn link<'a>(src: &Source<'a>, name: Node<'a>, args: Option<Args<'a>>, node: Node<'a>) -> Link<'a> {
    let ty = Type::of(src, name);
    Link {
        name: ty.name,
        types: ty.args,
        args,
        node,
    }
}

/// `order`, `this`, or the last part of a name that stands alone.
pub(super) fn simple_name<'a>(src: &Source<'a>, node: Node<'a>) -> Option<&'a str> {
    match node.kind() {
        "identifier" => Some(src.text(node)),
        "this" | "this_expression" => Some("this"),
        "predefined_type" => Some(src.text(node)),
        _ if src.text(node) == "this" => Some("this"),
        _ => None,
    }
}

/// The parameters of a method, a lambda or a primary constructor: name, type
/// and node.
pub(super) fn parameters<'a>(src: &Source<'a>, list: Node<'a>) -> Vec<(&'a str, Option<Node<'a>>)> {
    if list.kind() != "parameter_list" {
        // `x => ...`
        return vec![(src.text(list), None)];
    }
    let mut found = Vec::new();
    for p in children(list) {
        if p.kind() != "parameter" {
            continue;
        }
        if let Some(name) = p.child_by_field_name("name") {
            found.push((src.text(name), p.child_by_field_name("type")));
        }
    }
    found
}

/// The number an expression is, when it is written as one.
pub(super) fn number<'a>(src: &Source<'a>, node: Node<'a>) -> Option<&'a str> {
    (node.kind() == "integer_literal").then(|| src.text(node))
}

/// `true` unless the argument says `false`.
pub(super) fn is_not_false(src: &Source, node: Option<Node>) -> bool {
    node.is_none_or(|n| src.text(n) != "false")
}

/// Text with one space between its words.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
