//! Types as they are written, and what the file declares.

use super::imports::{Imports, Library};
use super::syntax::{all_of_field, children, field, is_string, unquote};
use std::collections::HashMap;
use tree_sitter::Node;

/// Where a named type comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Home {
    /// This package: this file or another one.
    Here,
    /// The language itself (`string`, `int64`, `any`).
    Language,
    Package(Library),
}

/// The name of a type without `*` and `[]` around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Type<'a> {
    pub home: Home,
    pub name: &'a str,
    /// With its package in front, as in the code: `models.User`.
    pub written: &'a str,
    /// The import path of its package, "" for this package.
    pub path: &'a str,
    /// A slice or an array of it.
    pub list: bool,
}

impl<'a> Type<'a> {
    pub fn is(&self, library: Library, name: &str) -> bool {
        self.home == Home::Package(library) && self.name == name
    }

    pub fn element(mut self) -> Self {
        self.list = false;
        self
    }

    /// Whether it can be the class of a table: a type of the project.
    pub fn may_be_model(&self) -> bool {
        matches!(self.home, Home::Here | Home::Package(Library::Other))
    }
}

const LANGUAGE_TYPES: &[&str] = &[
    "any",
    "bool",
    "byte",
    "complex128",
    "complex64",
    "error",
    "float32",
    "float64",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "rune",
    "string",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
];

/// One field of a struct.
#[derive(Debug, Clone)]
pub(super) struct Field<'a> {
    /// The name of the type for an embedded field.
    pub name: &'a str,
    pub embedded: bool,
    /// `None` for a map, a function, a struct without a name, ...
    pub type_: Option<Type<'a>>,
    pub pointer: bool,
    /// The type as written, without a `*` in front.
    pub type_text: &'a str,
    /// The text of its tag, without the quotes around it.
    pub tag: String,
    pub line: i64,
}

#[derive(Debug)]
pub(super) enum Shape<'a> {
    Struct(Vec<Field<'a>>),
    Interface,
    /// Another name for a type (`type Router = chi.Router`).
    Alias(Type<'a>),
    /// A type of its own over another one (`type Status string`).
    Over,
}

/// A type this file declares at its top level.
#[derive(Debug)]
pub(super) struct Declared<'a> {
    pub node: Node<'a>,
    pub shape: Shape<'a>,
    pub generic: bool,
}

#[derive(Debug, Default)]
pub(super) struct Types<'a> {
    pub text: &'a str,
    pub imports: Imports<'a>,
    pub declared: HashMap<&'a str, Declared<'a>>,
    /// The names of the declared types in the order of the file.
    pub order: Vec<&'a str>,
}

/// Aliases of aliases are followed this far.
const MAX_ALIASES: usize = 8;

impl<'a> Types<'a> {
    pub fn text(&self, node: Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or("")
    }

    /// The named type in a type expression, through `*`, `[]`, parentheses and
    /// type arguments.
    pub fn of(&self, node: Node<'a>) -> Option<Type<'a>> {
        let mut node = node;
        let mut list = false;
        loop {
            match node.kind() {
                "pointer_type" | "parenthesized_type" | "type_elem" | "type_constraint" => {
                    node = *children(node).first()?;
                }
                // An element of a slice or a pointer written as an expression.
                "unary_expression" => node = field(node, "operand")?,
                "parenthesized_expression" => node = *children(node).first()?,
                "slice_type" | "array_type" | "implicit_length_array_type" => {
                    list = true;
                    node = field(node, "element")?;
                }
                "generic_type" => node = field(node, "type")?,
                "type_identifier" | "identifier" => return self.named(self.text(node), list),
                "qualified_type" => {
                    let (package, name) = (field(node, "package")?, field(node, "name")?);
                    return self.qualified(node, self.text(package), self.text(name), list);
                }
                "selector_expression" => {
                    let (package, name) = (field(node, "operand")?, field(node, "field")?);
                    return self.qualified(node, self.text(package), self.text(name), list);
                }
                _ => return None,
            }
        }
    }

    fn named(&self, name: &'a str, list: bool) -> Option<Type<'a>> {
        let mut name = name;
        for _ in 0..MAX_ALIASES {
            match self.declared.get(name).map(|d| &d.shape) {
                Some(Shape::Alias(of)) if of.home == Home::Here => name = of.name,
                Some(Shape::Alias(of)) => {
                    return Some(Type {
                        list: list || of.list,
                        ..*of
                    })
                }
                _ => break,
            }
        }
        let known = LANGUAGE_TYPES.contains(&name) && !self.declared.contains_key(name);
        Some(Type {
            home: if known { Home::Language } else { Home::Here },
            name,
            written: name,
            path: "",
            list,
        })
    }

    fn qualified(&self, node: Node<'a>, package: &str, name: &'a str, list: bool) -> Option<Type<'a>> {
        let import = self.imports.get(package);
        Some(Type {
            home: Home::Package(import.map_or(Library::Other, |i| i.library)),
            name,
            written: self.text(node),
            path: import.map_or("", |i| i.path),
            list,
        })
    }

    /// Reads the type declarations of the file. The shapes need the names of
    /// all aliases, so the aliases come first.
    pub fn declare(&mut self, declarations: &[Node<'a>]) {
        let specs: Vec<Node<'a>> = declarations.iter().flat_map(|d| children(*d)).collect();
        for spec in specs.iter().filter(|s| s.kind() == "type_alias") {
            let (Some(name), Some(of)) = (field(*spec, "name"), field(*spec, "type")) else {
                continue;
            };
            if let Some(of) = self.of(of) {
                self.insert(self.text(name), *spec, Shape::Alias(of));
            }
        }
        for spec in specs.iter().filter(|s| s.kind() == "type_spec") {
            let (Some(name), Some(of)) = (field(*spec, "name"), field(*spec, "type")) else {
                continue;
            };
            let shape = match of.kind() {
                "struct_type" => Shape::Struct(self.fields(of)),
                "interface_type" => Shape::Interface,
                _ => Shape::Over,
            };
            self.insert(self.text(name), *spec, shape);
        }
    }

    fn insert(&mut self, name: &'a str, node: Node<'a>, shape: Shape<'a>) {
        let generic = field(node, "type_parameters").is_some();
        self.order.push(name);
        self.declared.insert(name, Declared { node, shape, generic });
    }

    fn fields(&self, struct_type: Node<'a>) -> Vec<Field<'a>> {
        let list = children(struct_type).into_iter().next();
        let declarations = list.map(children).unwrap_or_default();
        let mut out = Vec::new();
        for declaration in declarations.iter().filter(|d| d.kind() == "field_declaration") {
            let Some(written) = field(*declaration, "type") else {
                continue;
            };
            let names = all_of_field(*declaration, "name");
            let text = self.text(*declaration);
            let tag = field(*declaration, "tag")
                .filter(|t| is_string(*t))
                .map(|t| unquote(self.text(t)))
                .unwrap_or_default();
            let of = self.of(written);
            let make = |name: &'a str, at: Node, embedded: bool, pointer: bool| Field {
                name,
                embedded,
                type_: of,
                pointer,
                type_text: self.text(written).trim_start_matches('*').trim_start(),
                tag: tag.clone(),
                line: at.start_position().row as i64 + 1,
            };
            if names.is_empty() {
                // An embedded type: the `*` is no part of its type node.
                if let Some(of) = of {
                    out.push(make(of.name, *declaration, true, text.starts_with('*')));
                }
                continue;
            }
            let pointer = written.kind() == "pointer_type";
            out.extend(names.iter().map(|n| make(self.text(*n), *n, false, pointer)));
        }
        out
    }

    pub fn struct_fields(&self, name: &str) -> Option<&[Field<'a>]> {
        match &self.declared.get(name)?.shape {
            Shape::Struct(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn is_interface(&self, t: &Type) -> bool {
        t.home == Home::Here && matches!(self.declared.get(t.name).map(|d| &d.shape), Some(Shape::Interface))
    }

    /// The type of a field of a type of this file, also through the structs it embeds.
    pub fn field_type(&self, of: &Type<'a>, name: &str) -> Option<Type<'a>> {
        let mut level = vec![of.name];
        for _ in 0..MAX_ALIASES {
            let fields: Vec<&Field<'a>> = level
                .iter()
                .filter_map(|t| self.struct_fields(t))
                .flatten()
                .take(MAX_FIELDS)
                .collect();
            if let Some(found) = fields.iter().find(|f| f.name == name) {
                return found.type_;
            }
            let embedded = fields.iter().filter(|f| f.embedded).filter_map(|f| f.type_);
            level = embedded.filter(|t| t.home == Home::Here).map(|t| t.name).collect();
            if level.is_empty() {
                return None;
            }
        }
        None
    }

    /// The type of a package the reader knows that a struct of this file
    /// embeds (`type Database struct { *gorm.DB }`).
    pub fn embedded_library(&self, of: &Type<'a>) -> Option<Type<'a>> {
        let fields = self.struct_fields(of.name).filter(|_| of.home == Home::Here)?;
        fields
            .iter()
            .filter(|f| f.embedded)
            .filter_map(|f| f.type_)
            .find(|t| matches!(t.home, Home::Package(l) if !matches!(l, Library::Other | Library::Standard)))
    }
}

/// The most fields that are looked at for one name.
const MAX_FIELDS: usize = 2_000;
