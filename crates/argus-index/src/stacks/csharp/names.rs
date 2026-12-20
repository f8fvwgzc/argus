//! What a file declares: its classes with their bases, members and constants,
//! its enums and type parameters. Read once, before the walk, because C# code
//! uses names before the line they are declared on.

use super::syntax::{attributes, child_of_kind, children, modifiers, Attribute, Type};
use crate::stacks::Source;
use argus_core::{kind, SymbolRec};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// A class, record, struct or interface.
pub(super) struct Class<'a> {
    pub node: Node<'a>,
    pub name: &'a str,
    pub modifiers: Vec<&'a str>,
    pub attributes: Vec<Attribute<'a>>,
    /// The base class and the interfaces, as written.
    pub bases: Vec<Type<'a>>,
    /// What is declared in its body, also behind `#if`.
    pub members: Vec<Node<'a>>,
    pub constants: HashMap<&'a str, Constant<'a>>,
    /// The type of each property.
    pub properties: HashMap<&'a str, Node<'a>>,
    /// The class around it.
    pub outer: Option<usize>,
    /// The file says `#nullable enable` before it.
    pub nullable: bool,
    /// It derives from something called a `DbContext`.
    pub is_db_context: bool,
    /// It derives from something called a context of any kind.
    pub is_context: bool,
    pub is_migration: bool,
}

/// A field with a value.
#[derive(Debug, Clone, Copy)]
pub(super) struct Constant<'a> {
    pub value: Node<'a>,
    /// `const` or `static readonly`: it never has another value.
    pub fixed: bool,
}

impl<'a> Class<'a> {
    pub fn has(&self, modifier: &str) -> bool {
        self.modifiers.contains(&modifier)
    }

    pub fn attribute(&self, name: &str) -> Option<&Attribute<'a>> {
        self.attributes.iter().find(|a| a.name == name)
    }

    pub fn base(&self, name: &str) -> Option<&Type<'a>> {
        self.bases.iter().find(|b| b.name == name)
    }

    pub fn is_interface(&self) -> bool {
        self.node.kind() == "interface_declaration"
    }

    /// The base class: the first base that is not named like an interface.
    pub fn base_class(&self) -> Option<&Type<'a>> {
        self.bases.first().filter(|b| !is_interface_name(b.name))
    }

    pub fn methods(&self) -> impl Iterator<Item = Node<'a>> + '_ {
        let methods = self.members.iter().filter(|m| m.kind() == "method_declaration");
        methods.copied()
    }

    pub fn is_generic(&self) -> bool {
        child_of_kind(self.node, "type_parameter_list").is_some()
    }
}

/// `IOrderService`: an I and another capital after it.
pub(super) fn is_interface_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next() == Some('I') && chars.next().is_some_and(char::is_uppercase)
}

#[derive(Default)]
pub(super) struct Names<'a> {
    pub classes: Vec<Class<'a>>,
    /// The class of a declaration node.
    pub by_node: HashMap<usize, usize>,
    by_name: HashMap<&'a str, Vec<usize>>,
    pub enums: HashSet<&'a str>,
    /// `T`, `TEntity`: names that stand for a type nobody can see here.
    pub type_parameters: HashSet<&'a str>,
    /// The symbols by name and first line.
    symbols: HashMap<(&'a str, i64), &'a SymbolRec>,
    /// The methods and functions by their qualified name.
    functions: HashMap<&'a str, &'a SymbolRec>,
    /// The functions by name; `None` when several have it.
    function_names: HashMap<&'a str, Option<&'a SymbolRec>>,
}

impl<'a> Names<'a> {
    pub fn of(src: &Source<'a>) -> Names<'a> {
        let mut names = Names::default();
        for s in src.symbols {
            names.symbols.entry((s.name.as_str(), s.start_line)).or_insert(s);
            if matches!(s.kind.as_str(), kind::METHOD | kind::FUNCTION) {
                names.functions.entry(s.qualified_name.as_str()).or_insert(s);
                let only = names.function_names.entry(s.name.as_str());
                only.and_modify(|o| *o = None).or_insert(Some(s));
            }
        }
        names.declarations(src);
        names
    }

    fn declarations(&mut self, src: &Source<'a>) {
        let mut nullable = false;
        let mut open: Vec<(Node<'a>, Option<usize>)> = vec![(src.root, None)];
        while let Some((node, outer)) = open.pop() {
            match node.kind() {
                "preproc_nullable" => nullable = src.text(node).contains("enable"),
                "class_declaration" | "record_declaration" | "struct_declaration" | "interface_declaration" => {
                    let Some(name) = node.child_by_field_name("name") else {
                        continue;
                    };
                    let index = self.classes.len();
                    let class = self.class(src, node, src.text(name), outer, nullable);
                    // In the order they are written: the stack gives the last one first.
                    open.extend(class.members.iter().rev().map(|m| (*m, Some(index))));
                    self.by_node.insert(node.id(), index);
                    self.by_name.entry(class.name).or_default().push(index);
                    self.classes.push(class);
                }
                "enum_declaration" => {
                    self.enums.extend(node.child_by_field_name("name").map(|n| src.text(n)));
                }
                "method_declaration" => self.type_parameters_of(src, node),
                "compilation_unit"
                | "namespace_declaration"
                | "file_scoped_namespace_declaration"
                | "declaration_list"
                | "preproc_if"
                | "preproc_elif"
                | "preproc_else"
                | "ERROR" => open.extend(children(node).into_iter().rev().map(|n| (n, outer))),
                _ => {}
            }
        }
    }

    fn type_parameters_of(&mut self, src: &Source<'a>, declaration: Node<'a>) {
        if let Some(list) = child_of_kind(declaration, "type_parameter_list") {
            let names = children(list).into_iter().filter_map(|p| p.child_by_field_name("name"));
            self.type_parameters.extend(names.map(|n| src.text(n)));
        }
    }

    fn class(
        &mut self,
        src: &Source<'a>,
        node: Node<'a>,
        name: &'a str,
        outer: Option<usize>,
        nullable: bool,
    ) -> Class<'a> {
        self.type_parameters_of(src, node);
        let bases = child_of_kind(node, "base_list").map_or_else(Vec::new, children);
        let bases = bases.into_iter().filter(|b| b.kind() != "argument_list");
        let mut members = Vec::new();
        let mut open = node.child_by_field_name("body").map_or_else(Vec::new, children);
        open.reverse();
        while let Some(member) = open.pop() {
            if member.kind().starts_with("preproc_") && member.kind() != "preproc_nullable" {
                open.extend(children(member).into_iter().rev());
            } else {
                members.push(member);
            }
        }
        let bases: Vec<Type> = bases.map(|b| Type::of(src, b)).filter(|b| !b.name.is_empty()).collect();
        let derives = |end: &str| bases.iter().any(|b| b.name.ends_with(end));
        Class {
            node,
            name,
            modifiers: modifiers(src, node),
            attributes: attributes(src, node),
            is_db_context: derives("DbContext"),
            is_context: derives("Context"),
            is_migration: bases.iter().any(|b| b.name == "Migration"),
            bases,
            constants: constants(src, &members),
            properties: properties(src, &members),
            members,
            outer,
            nullable,
        }
    }

    /// The symbol of a declaration: its name and the line it starts on.
    pub fn symbol(&self, src: &Source<'a>, declaration: Node<'a>) -> Option<&'a SymbolRec> {
        let name = src.text(declaration.child_by_field_name("name")?);
        self.symbols.get(&(name, src.lines(declaration).0)).copied()
    }

    /// The class of this name, when the file declares one and only one.
    pub fn class_named(&self, name: &str) -> Option<usize> {
        match self.by_name.get(name)?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The method `name` of the class symbol `class`.
    pub fn method_of(&self, class: &SymbolRec, name: &str) -> Option<&'a SymbolRec> {
        let qualified = format!("{}.{name}", class.qualified_name);
        self.functions.get(qualified.as_str()).copied()
    }

    /// The only function or method of the file with this name.
    pub fn function_named(&self, name: &str) -> Option<&'a SymbolRec> {
        self.function_names.get(name).copied().flatten()
    }

    /// The value of a constant written `Name` in class `from` or `Class.Name`.
    pub fn constant(&self, from: Option<usize>, class: Option<&str>, name: &str) -> Option<Constant<'a>> {
        if let Some(class) = class {
            let class = self.class_named(class)?;
            return self.classes[class].constants.get(name).copied();
        }
        let mut at = from;
        // Classes are rarely nested; the bound keeps a file made to be slow fast.
        for _ in 0..16 {
            let class = &self.classes[at?];
            if let Some(found) = class.constants.get(name) {
                return Some(*found);
            }
            at = class.outer;
        }
        None
    }
}

fn properties<'a>(src: &Source<'a>, members: &[Node<'a>]) -> HashMap<&'a str, Node<'a>> {
    let properties = members.iter().filter(|m| m.kind() == "property_declaration");
    let typed = properties.filter_map(|p| Some((p.child_by_field_name("name")?, p.child_by_field_name("type")?)));
    typed.map(|(name, ty)| (src.text(name), ty)).collect()
}

fn constants<'a>(src: &Source<'a>, members: &[Node<'a>]) -> HashMap<&'a str, Constant<'a>> {
    let mut found = HashMap::new();
    for field in members.iter().filter(|m| m.kind() == "field_declaration") {
        let modifiers = modifiers(src, *field);
        let fixed = modifiers.contains(&"const") || (modifiers.contains(&"static") && modifiers.contains(&"readonly"));
        let Some(declaration) = child_of_kind(*field, "variable_declaration") else {
            continue;
        };
        for (name, value) in declared(src, declaration) {
            if let Some(value) = value {
                found.insert(name, Constant { value, fixed });
            }
        }
    }
    found
}

/// The names a `variable_declaration` declares, each with its value.
pub(super) fn declared<'a>(src: &Source<'a>, declaration: Node<'a>) -> Vec<(&'a str, Option<Node<'a>>)> {
    let mut found = Vec::new();
    for d in children(declaration) {
        if d.kind() != "variable_declarator" {
            continue;
        }
        if let Some(name) = d.child_by_field_name("name") {
            let value = children(d)
                .into_iter()
                .rfind(|v| *v != name && v.kind() != "bracketed_argument_list");
            found.push((src.text(name), value));
        }
    }
    found
}
