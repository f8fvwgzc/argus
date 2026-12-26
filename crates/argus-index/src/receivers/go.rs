//! Go: parameters, receivers, results and variables in their blocks, and the
//! fields of structs.
//!
//! A type of another package is given with the package in front, as the code has
//! it (`store.Orders`): what the file imports under that name is for the resolver.

use super::{children, is_too_long, line_of, operands, Found, Scopes, Source, Type, MAX_DEPTH};
use argus_core::fact;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Types of the language itself that have no members of the repository.
const PLAIN: &[&str] = &[
    "any",
    "bool",
    "byte",
    "comparable",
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

pub(super) fn is_of_language(name: &str) -> bool {
    PLAIN.contains(&name)
}

/// Functions of the language itself, beside `new`, `make` and `append`.
const FUNCTIONS: &[&str] = &[
    "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "max", "min", "panic", "print", "println",
    "real", "recover",
];

/// Steps that are followed in one expression.
const LONGEST: usize = 24;

struct Walk<'a> {
    src: Source<'a>,
    scopes: Scopes<'a>,
    /// The names that the packages have in the file.
    packages: HashSet<&'a str>,
    /// The type parameters around the place, with the one type they are bound to.
    parameters: Vec<HashMap<&'a str, Type>>,
    /// The fields of the structs of this file.
    structs: HashMap<&'a str, HashMap<&'a str, Type>>,
    /// The types the file declares.
    declared: HashSet<&'a str>,
    found: Found<'a>,
    depth: usize,
}

pub(super) fn read<'a>(src: Source<'a>, root: Node<'a>) -> Found<'a> {
    let mut walk = Walk {
        src,
        scopes: Scopes::default(),
        packages: HashSet::new(),
        parameters: Vec::new(),
        structs: HashMap::new(),
        declared: HashSet::new(),
        found: Found::default(),
        depth: 0,
    };
    walk.scopes.frames.push(HashMap::new());
    walk.declarations(root);
    walk.children(root);
    walk.found
}

fn field<'a>(node: Node<'a>, name: &str) -> Option<Node<'a>> {
    node.child_by_field_name(name)
}

fn all_of_field<'a>(node: Node<'a>, name: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    let found = node
        .children_by_field_name(name, &mut cursor)
        .filter(|n| n.is_named())
        .collect();
    found
}

/// The expressions of a list.
fn expressions(list: Option<Node>) -> Vec<Node> {
    match list {
        Some(n) if n.kind() == "expression_list" => children(n),
        Some(n) => vec![n],
        None => Vec::new(),
    }
}

/// The name a package has when the import gives it none: that of its folder,
/// without what stands for a version (`shop/v2`, `yaml.v3`).
fn package_of(path: &str) -> &str {
    let is_version = |part: &str| part.strip_prefix('v').is_some_and(|n| n.parse::<u32>().is_ok());
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    match (parts.next(), last.rsplit_once('.')) {
        (Some(before), _) if is_version(last) => before,
        (_, Some((name, version))) if is_version(version) => name,
        _ => last,
    }
}

impl<'a> Walk<'a> {
    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    fn type_in(&self, node: Node<'a>, name: &str) -> Type {
        field(node, name).map_or_else(Type::default, |ty| self.written(ty))
    }

    fn written(&self, node: Node<'a>) -> Type {
        match node.kind() {
            _ if is_too_long(node) => Type::default(),
            "pointer_type" | "parenthesized_type" | "type_constraint" | "type_elem" => match children(node)[..] {
                [only] => self.written(only),
                _ => Type::default(),
            },
            "generic_type" => self.type_in(node, "type"),
            "slice_type" | "array_type" | "implicit_length_array_type" => Type::many(self.type_in(node, "element")),
            "map_type" => Type::many(self.type_in(node, "value")),
            "channel_type" => Type {
                is_channel: true,
                ..Type::many(self.type_in(node, "value"))
            },
            "type_identifier" | "identifier" => {
                let name = self.src.text(node);
                if let Some(bound) = self.parameters.iter().rev().find_map(|p| p.get(name)) {
                    return bound.clone();
                }
                if PLAIN.contains(&name) && !self.declared.contains(name) {
                    return Type::default();
                }
                Type::named(name)
            }
            "qualified_type" => {
                let package = field(node, "package").map_or("", |p| self.src.text(p));
                let name = field(node, "name").map_or("", |n| self.src.text(n));
                Type::named(format!("{package}.{name}"))
            }
            _ => Type::default(),
        }
    }

    /// `Cache` of `func (b *Box[Cache]) Value() Cache`: the receiver of a method of a
    /// generic type names its type parameters, whatever the type calls them.
    /// Nothing is known of them here.
    fn of_receiver(&self, method: Node<'a>) -> HashMap<&'a str, Type> {
        let mut found = HashMap::new();
        let receiver = field(method, "receiver").filter(|l| l.kind() == "parameter_list");
        for parameter in receiver.map_or_else(Vec::new, children) {
            let mut ty = field(parameter, "type");
            while let Some(around) = ty.filter(|t| matches!(t.kind(), "pointer_type" | "parenthesized_type")) {
                ty = children(around).first().copied();
            }
            let arguments = ty
                .filter(|t| t.kind() == "generic_type")
                .and_then(|t| field(t, "type_arguments"));
            for argument in arguments.map_or_else(Vec::new, children) {
                let name = children(argument)
                    .first()
                    .copied()
                    .filter(|n| n.kind() == "type_identifier");
                if let Some(name) = name {
                    found.insert(self.src.text(name), Type::default());
                }
            }
        }
        found
    }

    fn type_parameters(&self, node: Node<'a>) -> HashMap<&'a str, Type> {
        let mut found = HashMap::new();
        for parameter in field(node, "type_parameters").map_or_else(Vec::new, children) {
            let of = self.type_in(parameter, "type");
            for name in all_of_field(parameter, "name") {
                found.insert(self.src.text(name), of.clone());
            }
        }
        found
    }

    // -----------------------------------------------------------------------
    // Values
    // -----------------------------------------------------------------------

    fn value(&self, node: Node<'a>, steps: usize) -> Type {
        if steps == 0 {
            return Type::default();
        }
        let part = |name: &str| field(node, name).map_or_else(Type::default, |n| self.value(n, steps - 1));
        match node.kind() {
            "identifier" => self.scopes.find(self.src.text(node)).cloned().unwrap_or_default(),
            "parenthesized_expression" | "literal_element" => match children(node).first() {
                Some(inner) => self.value(*inner, steps - 1),
                None => Type::default(),
            },
            "composite_literal" | "type_assertion_expression" | "type_conversion_expression" => {
                self.type_in(node, "type")
            }
            "unary_expression" => match field(node, "operator").map_or("", |o| self.src.text(o)) {
                "&" | "*" => part("operand"),
                "<-" => part("operand").one(),
                _ => Type::default(),
            },
            "index_expression" => part("operand").one(),
            "slice_expression" => part("operand"),
            "selector_expression" => {
                let on = part("operand");
                let fields = self.structs.get(on.name.as_str());
                let name = field(node, "field").map_or("", |n| self.src.text(n));
                fields.and_then(|f| f.get(name)).cloned().unwrap_or_default()
            }
            "call_expression" => self.result(node, steps - 1),
            _ => Type::default(),
        }
    }

    /// What a call gives, the first of it when it gives more.
    fn result(&self, call: Node<'a>, steps: usize) -> Type {
        let Some(mut function) = field(call, "function") else {
            return Type::default();
        };
        // `NewList[Order]()`
        while matches!(function.kind(), "index_expression" | "parenthesized_expression") {
            let inner = field(function, "operand").or_else(|| children(function).first().copied());
            match inner {
                Some(inner) => function = inner,
                None => return Type::default(),
            }
        }
        let first = || {
            let arguments = field(call, "arguments").map_or_else(Vec::new, children);
            arguments.first().copied()
        };
        match function.kind() {
            "identifier" => {
                let name = self.src.text(function);
                match name {
                    _ if self.scopes.find(name).is_some() => Type::default(),
                    "new" | "make" => first().map_or_else(Type::default, |ty| self.written(ty)),
                    "append" => first().map_or_else(Type::default, |list| self.value(list, steps)),
                    _ if self.declared.contains(name) => Type::named(name),
                    _ if PLAIN.contains(&name) || FUNCTIONS.contains(&name) => Type::default(),
                    _ => Type::named(format!("{name}()")),
                }
            }
            "selector_expression" => {
                let (Some(on), Some(name)) = (field(function, "operand"), field(function, "field")) else {
                    return Type::default();
                };
                let (text, name) = (self.src.text(on), self.src.text(name));
                if self.packages.contains(text) && self.scopes.find(text).is_none() {
                    return Type::named(text).calls(name);
                }
                let on = self.value(on, steps);
                if on.holds.is_some() {
                    return Type::default();
                }
                on.calls(name)
            }
            _ => Type::default(),
        }
    }

    // -----------------------------------------------------------------------
    // What the file declares
    // -----------------------------------------------------------------------

    /// Go uses what a file declares above the line it stands on.
    fn declarations(&mut self, root: Node<'a>) {
        let top = children(root);
        let of_kind = |kind: &str| -> Vec<Node<'a>> {
            let found = top.iter().copied().filter(|n| n.kind() == kind);
            found.flat_map(children).collect()
        };
        for spec in of_kind("import_declaration") {
            let specs = if spec.kind() == "import_spec_list" {
                children(spec)
            } else {
                vec![spec]
            };
            for spec in specs {
                self.import(spec);
            }
        }
        let types = of_kind("type_declaration");
        for ty in &types {
            self.declared.extend(field(*ty, "name").map(|n| self.src.text(n)));
        }
        for ty in types {
            if let Some(body) = field(ty, "type").filter(|b| b.kind() == "struct_type") {
                self.parameters.push(self.type_parameters(ty));
                self.struct_of(ty, body);
                self.parameters.pop();
            }
        }
        for spec in of_kind("var_declaration") {
            let specs = if spec.kind() == "var_spec_list" {
                children(spec)
            } else {
                vec![spec]
            };
            for spec in specs {
                self.variables(spec);
            }
        }
    }

    /// Binds the names of a `var`.
    fn variables(&mut self, spec: Node<'a>) {
        let values = expressions(field(spec, "value"));
        let written = field(spec, "type").map(|ty| self.written(ty));
        self.bind(&all_of_field(spec, "name"), &values, written);
    }

    fn import(&mut self, spec: Node<'a>) {
        let path = field(spec, "path").map_or("", |p| self.src.text(p).trim_matches(['"', '`']));
        self.packages.insert(match field(spec, "name") {
            Some(name) if matches!(name.kind(), "dot" | "blank_identifier") => return,
            Some(name) => self.src.text(name),
            None => package_of(path),
        });
    }

    fn struct_of(&mut self, spec: Node<'a>, body: Node<'a>) {
        let symbol = self.src.declared(spec);
        let mut fields = HashMap::new();
        for declaration in children(body).into_iter().flat_map(children) {
            let Some(written) = field(declaration, "type") else {
                continue;
            };
            let ty = self.written(written);
            let mut names: Vec<&str> = all_of_field(declaration, "name")
                .into_iter()
                .map(|n| self.src.text(n))
                .collect();
            if names.is_empty() {
                // An embedded type is a field with the name of the type.
                let text = self.src.text(written).split('[').next().unwrap_or("");
                names.extend(text.trim_start_matches('*').rsplit('.').next());
            }
            for name in names {
                if let Some(symbol) = symbol.filter(|_| !ty.name.is_empty()) {
                    let fact = self.src.fact(symbol, fact::FIELD, name, &ty.name, line_of(declaration));
                    self.found.facts.push(fact);
                }
                fields.insert(name, ty.clone());
            }
        }
        if let Some(name) = field(spec, "name") {
            self.structs.insert(self.src.text(name), fields);
        }
    }

    // -----------------------------------------------------------------------
    // The walk
    // -----------------------------------------------------------------------

    fn children(&mut self, node: Node<'a>) {
        self.all(children(node));
    }

    fn all(&mut self, nodes: Vec<Node<'a>>) {
        for node in nodes {
            self.visit(node);
        }
    }

    /// Reads what is inside a node with names of its own.
    fn within(&mut self, node: Node<'a>) {
        self.scopes.frames.push(HashMap::new());
        self.children(node);
        self.scopes.frames.pop();
    }

    fn visit(&mut self, node: Node<'a>) {
        if self.depth >= MAX_DEPTH {
            self.found.is_cut = true;
            return;
        }
        self.depth += 1;
        self.enter(node);
        self.depth -= 1;
    }

    fn enter(&mut self, node: Node<'a>) {
        match node.kind() {
            "import_declaration" | "type_declaration" => {}
            "function_declaration" | "method_declaration" | "func_literal" => self.function(node),
            "block"
            | "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "expression_case"
            | "default_case"
            | "communication_case" => self.within(node),
            "type_switch_statement" => self.type_switch(node),
            "short_var_declaration" | "receive_statement" => {
                self.all(expressions(field(node, "right")));
                self.short_variables(node);
            }
            "var_spec" => {
                self.all(expressions(field(node, "value")));
                self.variables(node);
            }
            "const_spec" => self.constants(node),
            "range_clause" => self.range(node),
            "call_expression" => self.calls(node),
            "binary_expression" => self.all(operands(node)),
            _ => self.children(node),
        }
    }

    fn short_variables(&mut self, node: Node<'a>) {
        let values = expressions(field(node, "right"));
        self.bind(&expressions(field(node, "left")), &values, None);
    }

    fn constants(&mut self, node: Node<'a>) {
        for name in all_of_field(node, "name") {
            self.scopes.bind(self.src.text(name), Type::default());
        }
    }

    /// `for at, one := range all`, or `for one := range channel`.
    fn range(&mut self, node: Node<'a>) {
        let source = field(node, "right");
        if let Some(source) = source {
            self.visit(source);
        }
        let of = source.map_or_else(Type::default, |s| self.value(s, LONGEST));
        let names = expressions(field(node, "left"));
        let at = usize::from(!of.is_channel);
        let one = of.one();
        for (i, name) in names.iter().enumerate().filter(|(_, n)| n.kind() == "identifier") {
            let ty = if i == at { one.clone() } else { Type::default() };
            self.scopes.bind(self.src.text(*name), ty);
        }
    }

    fn function(&mut self, node: Node<'a>) {
        let mut parameters = self.type_parameters(node);
        parameters.extend(self.of_receiver(node));
        self.parameters.push(parameters);
        if let (Some(result), Some(symbol)) = (field(node, "result"), self.src.declared(node)) {
            self.gives(symbol, result);
        }
        self.scopes.frames.push(HashMap::new());
        for list in ["receiver", "parameters", "result"] {
            let list = field(node, list).filter(|l| l.kind() == "parameter_list");
            for parameter in list.map_or_else(Vec::new, children) {
                let ty = self.type_in(parameter, "type");
                let ty = if parameter.kind() == "variadic_parameter_declaration" {
                    Type::many(ty)
                } else {
                    ty
                };
                for name in all_of_field(parameter, "name") {
                    self.scopes.bind(self.src.text(name), ty.clone());
                }
            }
        }
        if let Some(body) = field(node, "body") {
            // The parameters and the body are one scope: `store := ...` in the body
            // cannot give a parameter of that name another type.
            self.children(body);
        }
        self.scopes.frames.pop();
        self.parameters.pop();
    }

    /// Notes the first result of a function: what `order, err := find(1)` puts
    /// in `order`.
    fn gives(&mut self, symbol: &str, result: Node<'a>) {
        let mut beside = "";
        let written = if result.kind() == "parameter_list" {
            let results = children(result);
            let second = results.get(1).and_then(|r| field(*r, "type"));
            beside = second.map_or("", |ty| self.src.text(ty));
            results.first().and_then(|r| field(*r, "type"))
        } else {
            Some(result)
        };
        let Some(written) = written else { return };
        let ty = self.written(written);
        if !ty.name.is_empty() {
            let around = if beside == "error" { beside } else { "" };
            let fact = self.src.fact(symbol, fact::RETURNS, &ty.name, around, line_of(written));
            self.found.facts.push(fact);
        }
    }

    /// Gives the names on the left their types. A name that this scope has
    /// already is only given another value by `:=`.
    fn bind(&mut self, names: &[Node<'a>], values: &[Node<'a>], written: Option<Type>) {
        let types: Vec<Type> = match (written, values) {
            (Some(ty), _) => names.iter().map(|_| ty.clone()).collect(),
            (None, [one]) => vec![self.value(*one, LONGEST)],
            (None, values) => values.iter().map(|v| self.value(*v, LONGEST)).collect(),
        };
        let mut types = types.into_iter();
        for name in names {
            let ty = types.next().unwrap_or_default();
            let text = self.src.text(*name);
            if name.kind() == "identifier" && !self.scopes.has_here(text) {
                self.scopes.bind(text, ty);
            }
        }
    }

    /// `switch shape := given.(type) { case *Circle: ... }`
    fn type_switch(&mut self, node: Node<'a>) {
        self.scopes.frames.push(HashMap::new());
        for part in ["initializer", "value"] {
            if let Some(part) = field(node, part) {
                self.visit(part);
            }
        }
        let alias = expressions(field(node, "alias")).first().map(|n| self.src.text(*n));
        let given = field(node, "value").map_or_else(Type::default, |v| self.value(v, LONGEST));
        let cases = children(node).into_iter();
        for case in cases.filter(|c| matches!(c.kind(), "type_case" | "default_case")) {
            self.scopes.frames.push(HashMap::new());
            if let Some(alias) = alias {
                // Under more than one type it stays what it was.
                let ty = match all_of_field(case, "type")[..] {
                    [only] if self.src.text(only) != "nil" => self.written(only),
                    _ => given.clone(),
                };
                self.scopes.bind(alias, ty);
            }
            self.children(case);
            self.scopes.frames.pop();
        }
        self.scopes.frames.pop();
    }

    /// The calls of a chain (`s.store.Find(1).Cancel()`), down to the name it
    /// starts with.
    fn calls(&mut self, node: Node<'a>) {
        let mut lines = Vec::new();
        let mut cur = node;
        loop {
            let next = match cur.kind() {
                "call_expression" => {
                    if let Some(arguments) = field(cur, "arguments") {
                        self.visit(arguments);
                    }
                    let function = field(cur, "function").filter(|f| f.kind() != "identifier");
                    if let Some(name) = function.and_then(|f| field(f, "field")) {
                        lines.push(line_of(name));
                    }
                    function
                }
                "selector_expression" | "index_expression" | "slice_expression" => {
                    if let Some(index) = field(cur, "index") {
                        self.visit(index);
                    }
                    field(cur, "operand")
                }
                "identifier" => {
                    let name = self.src.text(cur);
                    self.found.called_on(name, self.scopes.find(name), &lines);
                    return;
                }
                _ => {
                    self.visit(cur);
                    return;
                }
            };
            match next {
                Some(next) => cur = next,
                None => return,
            }
        }
    }
}
