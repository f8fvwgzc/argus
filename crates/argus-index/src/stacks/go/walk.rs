//! The way through a file: which name stands for what where it is used.
//!
//! The tree is walked with a stack of our own, never by recursion, so that deep
//! nesting costs memory and no stack. Every expression gets a [`Value`] when the
//! walk leaves it; the node around it takes that value away.

use super::data::{Builder, Query};
use super::imports::{Import, Library};
use super::routes::{Mount, Route, Router};
use super::syntax::{all_of_field, children, expressions, field, is_string, unwrap};
use super::texts::{Key, Text, Written};
use super::types::{Home, Type, Types};
use argus_core::{FactSite, SymbolRec};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// What an expression is, as far as this file tells it.
#[derive(Debug, Clone)]
pub(super) enum Value<'a> {
    Unknown,
    /// A string, or one of a few.
    Text(Text),
    /// A list of strings.
    Texts(Rc<Vec<usize>>),
    Package(Import<'a>),
    /// A value of a type (or a pointer to one, or a list of them).
    Instance(Type<'a>),
    /// A function of this file; for a function literal the one it is written in.
    Function(&'a SymbolRec),
    /// A name this file says nothing about: `h.Create`, `handlers.List`.
    Name(String),
    /// What a call gives back.
    Made(Made<'a>),
    Router(usize),
    /// A route of gorilla/mux while its chain goes on.
    Route(usize),
    /// A handler behind `http.StripPrefix`.
    Stripped(Rc<(Key, Value<'a>)>),
    Query(Query<'a>),
    Builder(Builder),
    /// A resty client or a request made from it.
    Client(usize),
    /// What RabbitMQ's `QueueDeclare` gives back.
    Queue(Text),
    /// A function with several results.
    Results(Rc<Vec<Value<'a>>>),
}

#[derive(Debug, Clone, Default)]
pub(super) struct Made<'a> {
    /// The function that was called, as written.
    pub name: String,
    pub symbol: Option<&'a SymbolRec>,
    /// A function of the project was given to it, so either of the two may be
    /// the one that handles a route.
    pub wraps: bool,
    /// A router that was given to it.
    pub router: Option<usize>,
}

impl Value<'_> {
    /// Whether it can be the handler of a route.
    pub fn may_handle(&self) -> bool {
        matches!(
            self,
            Value::Function(_) | Value::Name(_) | Value::Made(_) | Value::Stripped(_)
        )
    }

    pub fn router(&self) -> Option<usize> {
        match self {
            Value::Router(r) => Some(*r),
            Value::Made(m) => m.router,
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Binding<'a> {
    value: Value<'a>,
    /// The number of scopes that were open when it was bound.
    scope: usize,
}

/// A function that is being read.
#[derive(Debug, Clone, Copy)]
pub(super) struct Frame<'a> {
    pub symbol: &'a SymbolRec,
    /// "" for a function literal.
    pub name: &'a str,
    /// The type a method belongs to.
    pub of: &'a str,
    /// It takes a migration back.
    pub down: bool,
}

/// A function or method of this file.
#[derive(Debug, Clone, Copy)]
pub(super) struct Function<'a> {
    pub node: Node<'a>,
    pub symbol: &'a SymbolRec,
}

/// A call, taken apart.
pub(super) struct Call<'a> {
    pub node: Node<'a>,
    /// The last name of the function.
    pub method: &'a str,
    /// The line of that name and the line the call ends on.
    pub lines: (i64, i64),
    pub receiver: Option<Value<'a>>,
    pub receiver_node: Option<Node<'a>>,
    pub args: Vec<Node<'a>>,
    pub values: Vec<Value<'a>>,
}

impl<'a> Call<'a> {
    pub fn arg(&self, i: usize) -> Option<(&Value<'a>, Node<'a>)> {
        Some((self.values.get(i)?, *self.args.get(i)?))
    }

    /// Each argument with its value.
    pub fn each(&self) -> impl DoubleEndedIterator<Item = (&Value<'a>, Node<'a>)> {
        self.values.iter().zip(self.args.iter().copied())
    }
}

enum Step<'a> {
    Enter(Node<'a>),
    Leave(Node<'a>),
    Open,
    Close,
    EndFunction,
    /// What follows happens only sometimes, until it is said again with `false`.
    Condition(bool),
    /// A function literal: in which call it stands, and whether it takes a migration back.
    Literal(Node<'a>, Option<Node<'a>>, bool),
}

/// The state of reading one file.
pub(super) struct Reader<'a> {
    pub path: &'a str,
    pub types: Types<'a>,
    pub functions: HashMap<&'a str, Function<'a>>,
    /// By type and name.
    pub methods: HashMap<(&'a str, &'a str), Function<'a>>,
    pub classes: HashMap<&'a str, &'a SymbolRec>,
    pub module: &'a SymbolRec,

    values: HashMap<usize, Value<'a>>,
    names: HashMap<&'a str, Vec<Binding<'a>>>,
    scopes: Vec<Vec<&'a str>>,
    frames: Vec<Frame<'a>>,
    pub conditions: usize,

    pub texts: Vec<Written<'a>>,
    /// Bytes of strings that were copied into other strings.
    pub copied: usize,
    pub routers: Vec<Router<'a>>,
    pub routes: Vec<Route<'a>>,
    pub mounts: Vec<Mount>,
    /// Routers given to a call whose result is used: a mount only when it turns
    /// out to be used for nothing but an error.
    pub maybe_mounts: HashMap<usize, Vec<Mount>>,
    pub clients: Vec<Option<Key>>,
    pub facts: Vec<FactSite>,

    /// What `TableName()` of a type gives back; `None` when several things or unknown.
    pub table_names: HashMap<&'a str, Option<Key>>,
    /// Types of this file that stand for a table because of what is done with
    /// them (`AutoMigrate(&User{})`, `db.Create(&user)`), and the library that does it.
    pub stored: HashMap<&'a str, Library>,
    /// Types of this file that take the rows of a query on another table.
    pub scanned: HashSet<&'a str>,
    /// Functions that take a migration back.
    pub down_functions: HashSet<&'a str>,
    /// Functions whose handler this file puts behind `http.StripPrefix`.
    pub stripped: HashSet<String>,
}

/// Longer names are no names: a chain of fields this long is only looked at in parts.
pub(super) const MAX_NAME: usize = 200;

/// Results and parameters of a function that are looked at.
const MAX_PARAMETERS: usize = 32;

impl<'a> Reader<'a> {
    pub fn new(path: &'a str, types: Types<'a>, module: &'a SymbolRec) -> Self {
        Reader {
            path,
            types,
            functions: HashMap::new(),
            methods: HashMap::new(),
            classes: HashMap::new(),
            module,
            values: HashMap::new(),
            names: HashMap::new(),
            scopes: vec![Vec::new()],
            frames: Vec::new(),
            conditions: 0,
            texts: Vec::new(),
            copied: 0,
            routers: Vec::new(),
            routes: Vec::new(),
            mounts: Vec::new(),
            maybe_mounts: HashMap::new(),
            clients: Vec::new(),
            facts: Vec::new(),
            table_names: HashMap::new(),
            stored: HashMap::new(),
            scanned: HashSet::new(),
            down_functions: HashSet::new(),
            stripped: HashSet::new(),
        }
    }

    pub fn text(&self, node: Node) -> &'a str {
        self.types.text(node)
    }

    pub fn has(&self, library: Library) -> bool {
        self.types.imports.has(library)
    }

    /// The symbol that is being read: a function, or the module outside of one.
    pub fn owner(&self) -> &'a SymbolRec {
        self.frames.last().map_or(self.module, |f| f.symbol)
    }

    pub fn frame(&self) -> Option<Frame<'a>> {
        self.frames.last().copied()
    }

    /// The function with a name that is being read, also from a literal inside it.
    pub fn named_frame(&self) -> Option<Frame<'a>> {
        self.frames.first().copied()
    }

    pub fn is_top_level(&self) -> bool {
        self.frames.is_empty()
    }

    // -----------------------------------------------------------------------
    // Names
    // -----------------------------------------------------------------------

    fn close(&mut self) {
        for name in self.scopes.pop().unwrap_or_default() {
            if let Some(bound) = self.names.get_mut(name) {
                bound.pop();
            }
        }
    }

    /// A new name in the innermost scope, or a new value for one made there.
    pub fn bind(&mut self, name: &'a str, value: Value<'a>) {
        if name == "_" || name.is_empty() {
            return;
        }
        let scope = self.scopes.len();
        let bound = self.names.entry(name).or_default();
        match bound.last_mut() {
            Some(b) if b.scope == scope => b.value = value,
            _ => {
                bound.push(Binding { value, scope });
                if let Some(names) = self.scopes.last_mut() {
                    names.push(name);
                }
            }
        }
    }

    /// `name = value`: in the scope of the name it has this value from here on,
    /// deeper inside (a condition, a loop) it may have it.
    fn assign(&mut self, name: &'a str, value: Value<'a>) {
        let scope = self.scopes.len();
        let Some(bound) = self.names.get_mut(name).and_then(|b| b.last_mut()) else {
            return;
        };
        if bound.scope == scope {
            bound.value = value;
            return;
        }
        let old = std::mem::replace(&mut bound.value, Value::Unknown);
        let merged = self.merge(name, old, value);
        if let Some(bound) = self.names.get_mut(name).and_then(|b| b.last_mut()) {
            bound.value = merged;
        }
    }

    /// What a name stands for that had one value and may have another now.
    fn merge(&mut self, name: &str, old: Value<'a>, new: Value<'a>) -> Value<'a> {
        match (old, new) {
            (Value::Text(old), Value::Text(new)) => Value::Text(old.or(new)),
            (Value::Router(old), Value::Router(new)) if old != new => Value::Router(self.either_router(name, old)),
            (Value::Query(old), Value::Query(new)) => Value::Query(old.or(new)),
            (old @ Value::Instance(_), _) | (old @ Value::Router(_), _) | (old @ Value::Query(_), _) => old,
            _ => Value::Unknown,
        }
    }

    /// What a name that is used stands for.
    fn lookup(&mut self, name: &'a str) -> Value<'a> {
        if let Some(bound) = self.names.get(name).and_then(|b| b.last()) {
            if let Value::Text(t) = &bound.value {
                for id in &t.ids {
                    self.texts[*id].shared = true;
                }
            }
            return bound.value.clone();
        }
        if let Some(import) = self.types.imports.get(name) {
            return Value::Package(import);
        }
        if let Some(function) = self.functions.get(name) {
            return Value::Function(function.symbol);
        }
        Value::Name(name.to_string())
    }

    pub fn is_bound(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|b| !b.is_empty())
    }

    /// Adds text to the end of the string a name stands for.
    pub fn append_to(&mut self, name: &'a str, more: &Value<'a>, node: Node<'a>) {
        let scope = self.scopes.len();
        let Some(bound) = self.names.get_mut(name).and_then(|b| b.last_mut()) else {
            return;
        };
        let sometimes = bound.scope != scope;
        if let Value::Text(text) = std::mem::replace(&mut bound.value, Value::Unknown) {
            let longer = self.append(text, more, node, sometimes);
            if let Some(bound) = self.names.get_mut(name).and_then(|b| b.last_mut()) {
                bound.value = Value::Text(longer);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Types as values
    // -----------------------------------------------------------------------

    /// What a variable of a type is.
    pub fn value_of_type(&mut self, of: Type<'a>) -> Value<'a> {
        if of.list {
            return Value::Instance(of);
        }
        if let Some(router) = self.router_of_type(&of) {
            return Value::Router(router);
        }
        if let Some(query) = Query::of_type(&of) {
            return Value::Query(query);
        }
        match of.home {
            Home::Package(Library::Resty) if matches!(of.name, "Client" | "Request") => {
                self.clients.push(None);
                Value::Client(self.clients.len() - 1)
            }
            Home::Package(Library::Strings) if of.name == "Builder" => Value::Text(Text::empty()),
            _ => Value::Instance(of),
        }
    }

    /// The types of the parameters or the results of a function.
    fn types_of_list(&self, list: Option<Node<'a>>) -> Vec<Option<Type<'a>>> {
        let Some(list) = list else { return Vec::new() };
        if list.kind() != "parameter_list" {
            return vec![self.types.of(list)];
        }
        let mut out = Vec::new();
        for p in children(list).into_iter().take(MAX_PARAMETERS) {
            let of = field(p, "type").and_then(|t| self.types.of(t));
            let names = all_of_field(p, "name").len().clamp(1, MAX_PARAMETERS);
            out.extend(std::iter::repeat_n(of, names));
        }
        out
    }

    pub fn parameter_types(&self, function: &Function<'a>) -> Vec<Option<Type<'a>>> {
        self.types_of_list(field(function.node, "parameters"))
    }

    pub fn result_types(&self, function: &Function<'a>) -> Vec<Option<Type<'a>>> {
        self.types_of_list(field(function.node, "result"))
    }

    /// Gives the parameters of a function (and its named results) their types.
    fn bind_parameters(&mut self, function: Node<'a>, router: Option<usize>) {
        for p in field(function, "type_parameters").map(children).unwrap_or_default() {
            for name in all_of_field(p, "name") {
                self.bind(self.text(name), Value::Unknown);
            }
        }
        let mut router = router;
        for list in ["receiver", "parameters", "result"] {
            let Some(list) = field(function, list).filter(|l| l.kind() == "parameter_list") else {
                continue;
            };
            for p in children(list) {
                let of = field(p, "type").and_then(|t| self.types.of(t));
                let variadic = p.kind() == "variadic_parameter_declaration";
                for name in all_of_field(p, "name") {
                    let name = self.text(name);
                    let value = match of {
                        // The parameter of `func(r chi.Router) {...}` inside `r.Route(...)`.
                        Some(of) if router.is_some() && self.is_router_type(&of) => {
                            Value::Router(router.take().unwrap_or_default())
                        }
                        // A type parameter (`var x T`) is no type of the project.
                        Some(of) if of.home == Home::Here && self.is_bound(of.name) => Value::Unknown,
                        Some(of) if variadic => Value::Instance(Type { list: true, ..of }),
                        Some(of) => self.value_of_type(of),
                        None => Value::Unknown,
                    };
                    self.bind(name, value);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // The walk
    // -----------------------------------------------------------------------

    /// Reads the file: first the constants and variables of the package, which
    /// functions above them may use, then the functions.
    pub fn read(&mut self, root: Node<'a>) {
        let top = children(root);
        let is_value = |n: &&Node| matches!(n.kind(), "const_declaration" | "var_declaration");
        for node in top.iter().filter(is_value) {
            self.walk(*node);
        }
        for node in top.iter().filter(|n| !is_value(n)) {
            if matches!(node.kind(), "function_declaration" | "method_declaration") {
                self.walk(*node);
                self.values.clear();
            }
        }
    }

    fn walk(&mut self, start: Node<'a>) {
        let mut steps = vec![Step::Enter(start)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(node) => self.enter(node, &mut steps),
                Step::Leave(node) => self.leave(node),
                Step::Open => self.scopes.push(Vec::new()),
                Step::Close => self.close(),
                Step::EndFunction => {
                    self.close();
                    self.frames.pop();
                }
                Step::Condition(true) => self.conditions += 1,
                Step::Condition(false) => self.conditions = self.conditions.saturating_sub(1),
                Step::Literal(node, call, down) => self.enter_literal(node, call, down, &mut steps),
            }
        }
    }

    fn enter(&mut self, node: Node<'a>, steps: &mut Vec<Step<'a>>) {
        let enter_all = |steps: &mut Vec<Step<'a>>, nodes: Vec<Node<'a>>| {
            steps.extend(nodes.into_iter().rev().map(Step::Enter));
        };
        match node.kind() {
            // Types say nothing here; the tags in them are strings.
            "type_declaration" | "slice_type" | "map_type" | "struct_type" | "interface_type" | "pointer_type"
            | "function_type" | "qualified_type" | "type_identifier" | "array_type" | "generic_type"
            | "channel_type" => {}
            "identifier" => {
                let value = self.lookup(self.text(node));
                self.values.insert(node.id(), value);
            }
            "interpreted_string_literal" | "raw_string_literal" => {
                let value = self.write(node);
                self.values.insert(node.id(), Value::Text(value));
            }
            "function_declaration" | "method_declaration" => self.enter_function(node, steps),
            "func_literal" => steps.push(Step::Literal(node, None, false)),
            "call_expression" => {
                steps.push(Step::Leave(node));
                for arg in arguments(node).into_iter().rev() {
                    steps.push(match unwrap(arg) {
                        literal if literal.kind() == "func_literal" => Step::Literal(literal, Some(node), false),
                        _ => Step::Enter(arg),
                    });
                }
                match field(node, "function") {
                    // The method is no field: only what it is called on is a value.
                    Some(f) if f.kind() == "selector_expression" => {
                        steps.extend(field(f, "operand").map(Step::Enter));
                    }
                    Some(f) if f.kind() == "identifier" => {}
                    Some(f) => steps.push(Step::Enter(f)),
                    None => {}
                }
            }
            "composite_literal" => {
                steps.push(Step::Leave(node));
                steps.extend(field(node, "body").map(Step::Enter));
            }
            "keyed_element" => {
                let (key, value) = (field(node, "key").map(unwrap), field(node, "value").map(unwrap));
                let takes_back = key.is_some_and(|k| is_down(self.text(k)));
                match value {
                    Some(v) if v.kind() == "func_literal" => steps.push(Step::Literal(v, None, takes_back)),
                    Some(v) => steps.push(Step::Enter(v)),
                    None => {}
                }
                steps.extend(key.filter(|k| is_string(*k)).map(Step::Enter));
            }
            "block" | "func_body" => {
                steps.push(Step::Close);
                enter_all(steps, children(node));
                steps.push(Step::Open);
            }
            "if_statement" => {
                steps.push(Step::Close);
                steps.push(Step::Condition(false));
                steps.extend(field(node, "alternative").map(Step::Enter));
                steps.extend(field(node, "consequence").map(Step::Enter));
                steps.push(Step::Condition(true));
                steps.extend(field(node, "condition").map(Step::Enter));
                steps.extend(field(node, "initializer").map(Step::Enter));
                steps.push(Step::Open);
            }
            "expression_case" | "default_case" | "type_case" | "communication_case" => {
                steps.push(Step::Condition(false));
                steps.push(Step::Close);
                enter_all(steps, children(node));
                steps.push(Step::Open);
                steps.push(Step::Condition(true));
            }
            "for_statement" | "expression_switch_statement" | "type_switch_statement" | "select_statement" => {
                steps.push(Step::Close);
                enter_all(steps, children(node));
                steps.push(Step::Open);
            }
            kind => {
                if HAS_VALUE.contains(&kind) {
                    steps.push(Step::Leave(node));
                }
                enter_all(steps, children(node));
            }
        }
    }

    fn enter_function(&mut self, node: Node<'a>, steps: &mut Vec<Step<'a>>) {
        let Some(name) = field(node, "name").map(|n| self.text(n)) else {
            return;
        };
        let of = self.receiver_type(node).unwrap_or("");
        let known = if node.kind() == "method_declaration" {
            self.methods.get(&(of, name))
        } else {
            self.functions.get(name)
        };
        let frame = Frame {
            symbol: known.map_or(self.module, |f| f.symbol),
            name,
            of,
            down: is_down(name),
        };
        self.frames.push(frame);
        self.scopes.push(Vec::new());
        self.bind_parameters(node, None);
        steps.push(Step::EndFunction);
        steps.extend(field(node, "body").map(Step::Enter));
    }

    /// The name of the type a method belongs to.
    pub fn receiver_type(&self, method: Node<'a>) -> Option<&'a str> {
        let receiver = children(field(method, "receiver")?).into_iter().next()?;
        self.types.of(field(receiver, "type")?).map(|t| t.name)
    }

    fn enter_literal(&mut self, node: Node<'a>, call: Option<Node<'a>>, down: bool, steps: &mut Vec<Step<'a>>) {
        let outer = self.frame();
        let owner = self.owner();
        self.values.insert(node.id(), Value::Function(owner));
        let down = down || outer.is_some_and(|f| f.down) || call.is_some_and(|c| self.takes_back(c, node));
        let router = call.and_then(|c| self.router_for_callback(c));
        self.frames.push(Frame {
            symbol: owner,
            name: "",
            of: "",
            down,
        });
        self.scopes.push(Vec::new());
        self.bind_parameters(node, router);
        steps.push(Step::EndFunction);
        steps.extend(field(node, "body").map(Step::Enter));
    }

    /// The last function given to goose's `AddMigration(up, down)`.
    fn takes_back(&self, call: Node<'a>, literal: Node<'a>) -> bool {
        let args = arguments(call);
        args.len() > 1
            && args.last().is_some_and(|a| unwrap(*a).id() == literal.id())
            && matches!(self.receiver_of(call), Some(Value::Package(i)) if i.library == Library::Migrations)
    }

    /// The value a method is called on, while its arguments are read.
    pub fn receiver_of(&self, call: Node<'a>) -> Option<&Value<'a>> {
        let function = field(call, "function").filter(|f| f.kind() == "selector_expression")?;
        self.values.get(&unwrap(field(function, "operand")?).id())
    }

    /// Looks at the value of a node without taking it away.
    pub fn peek(&self, node: Node<'a>) -> Option<&Value<'a>> {
        self.values.get(&unwrap(node).id())
    }

    fn take(&mut self, node: Node<'a>) -> Value<'a> {
        self.values.remove(&unwrap(node).id()).unwrap_or(Value::Unknown)
    }

    fn leave(&mut self, node: Node<'a>) {
        let value = match node.kind() {
            "selector_expression" => self.selector(node),
            "unary_expression" => {
                let operand = field(node, "operand");
                let value = operand.map_or(Value::Unknown, |o| self.take(o));
                match field(node, "operator").map(|o| o.kind()) {
                    Some("&" | "*") => value,
                    _ => Value::Unknown,
                }
            }
            "binary_expression" => {
                let (Some(left), Some(right)) = (field(node, "left"), field(node, "right")) else {
                    return;
                };
                let values = (self.take(left), self.take(right));
                if field(node, "operator").is_none_or(|o| o.kind() != "+") {
                    return;
                }
                self.concatenate(node, (values.0, left), (values.1, right))
            }
            "call_expression" => self.call(node),
            "composite_literal" => self.composite(node),
            "index_expression" => match field(node, "operand").map(|o| self.take(o)) {
                Some(Value::Instance(of)) if of.list => Value::Instance(of.element()),
                _ => Value::Unknown,
            },
            "slice_expression" => field(node, "operand").map_or(Value::Unknown, |o| self.take(o)),
            "type_assertion_expression" => match field(node, "type").and_then(|t| self.types.of(t)) {
                Some(of) => self.value_of_type(of),
                None => Value::Unknown,
            },
            "type_conversion_expression" => {
                let inner = field(node, "operand").map_or(Value::Unknown, |o| self.take(o));
                match (inner, field(node, "type").and_then(|t| self.types.of(t))) {
                    (text @ Value::Text(_), _) => text,
                    (_, Some(of)) => Value::Instance(of),
                    _ => Value::Unknown,
                }
            }
            "short_var_declaration" => return self.declare(node, "left", "right"),
            "const_spec" | "var_spec" => return self.declare(node, "name", "value"),
            "assignment_statement" => return self.assignment(node),
            "range_clause" => return self.range(node),
            "return_statement" => return self.returned(node),
            "expression_statement" | "go_statement" | "defer_statement" => {
                for child in children(node) {
                    self.call_for_its_effect(child);
                }
                return;
            }
            _ => return,
        };
        self.values.insert(node.id(), value);
    }

    /// `a.b` that is not called.
    fn selector(&mut self, node: Node<'a>) -> Value<'a> {
        let (Some(operand), Some(name)) = (field(node, "operand"), field(node, "field")) else {
            return Value::Unknown;
        };
        let name = self.text(name);
        let base = self.take(operand);
        let written = self.text(node);
        // `s.api = r.Group("/api")` in this function.
        if written.len() <= MAX_NAME && self.is_bound(written) {
            return self.lookup(written);
        }
        match base {
            Value::Package(import) => match import.library {
                Library::Http if name.starts_with("Method") => self.constant(node, &name[6..].to_ascii_uppercase()),
                Library::Http if name == "DefaultClient" => Value::Instance(Type {
                    home: Home::Package(Library::Http),
                    name: "Client",
                    written: "http.Client",
                    path: "net/http",
                    list: false,
                }),
                Library::Http if name == "DefaultServeMux" => Value::Router(self.default_mux()),
                Library::Squirrel if name == "StatementBuilder" => Value::Builder(Builder::squirrel()),
                _ => Value::Name(written.to_string()),
            },
            Value::Instance(of) if !of.list => {
                if let Some(of) = self.types.field_type(&of, name) {
                    return self.value_of_type(of);
                }
                if of.home == Home::Here {
                    if let Some(method) = self.methods.get(&(of.name, name)) {
                        return Value::Function(method.symbol);
                    }
                }
                match name_of(operand, self.text(operand), written) {
                    // `NewOrders(db).List`: the method is in another file of the package.
                    Value::Unknown if of.may_be_model() => Value::Name(format!("{}.{name}", of.written)),
                    value => value,
                }
            }
            Value::Queue(queue) if name == "Name" => Value::Text(queue),
            // `(*Handler).List`
            Value::Name(of) if self.types.declared.contains_key(of.as_str()) => {
                match self.methods.get(&(of.as_str(), name)) {
                    Some(method) => Value::Function(method.symbol),
                    None => Value::Unknown,
                }
            }
            Value::Name(_) | Value::Unknown | Value::Instance(_) => name_of(operand, self.text(operand), written),
            _ => Value::Unknown,
        }
    }

    fn declare(&mut self, node: Node<'a>, left: &str, right: &str) {
        let names: Vec<Node<'a>> = all_of_field(node, left)
            .into_iter()
            .flat_map(|n| expressions(Some(n)))
            .collect();
        let values = expressions(field(node, right));
        let is_package_variable = node.kind() == "var_spec" && self.is_top_level();
        let declared = field(node, "type");
        let mut bound = self.values_for(&names, &values);
        if let Some(of) = declared.and_then(|t| self.types.of(t)) {
            for value in &mut bound {
                if matches!(value, Value::Unknown | Value::Name(_) | Value::Made(_)) {
                    *value = self.typed(of, values.is_empty());
                }
            }
        }
        for (name, value) in names.iter().zip(bound) {
            let name = self.text(*name);
            let ids: Vec<usize> = match &value {
                Value::Text(t) => t.ids.clone(),
                Value::Texts(ids) => ids.to_vec(),
                _ => Vec::new(),
            };
            for id in ids {
                self.texts[id].variable = name;
                // Any file of the package can give it another value.
                self.texts[id].may_change |= is_package_variable;
            }
            if let (true, Some(router)) = (is_package_variable, value.router()) {
                self.routers[router].escapes = true;
            }
            self.bind(name, value);
        }
        if names.iter().all(|n| matches!(self.text(*n), "err" | "_")) {
            values.iter().for_each(|v| self.call_for_its_effect(*v));
        }
    }

    /// A variable with a type. A string without a value is empty and may get one.
    fn typed(&mut self, of: Type<'a>, without_value: bool) -> Value<'a> {
        let is_text = of.home == Home::Language && of.name == "string" && !of.list;
        match of.home {
            _ if is_text && without_value => Value::Text(Text::empty()),
            Home::Here if self.is_bound(of.name) => Value::Unknown,
            _ => self.value_of_type(of),
        }
    }

    /// One value for each name: `a, b = x, y`, or `a, b = f()`.
    fn values_for(&mut self, names: &[Node<'a>], values: &[Node<'a>]) -> Vec<Value<'a>> {
        let mut taken: Vec<Value<'a>> = values.iter().map(|v| self.take(*v)).collect();
        if let [Value::Results(results)] = taken.as_slice() {
            taken = results.to_vec();
        }
        taken.resize(names.len(), Value::Unknown);
        taken
    }

    fn assignment(&mut self, node: Node<'a>) {
        let names = expressions(field(node, "left"));
        let values = expressions(field(node, "right"));
        let operator = field(node, "operator").map_or("=", |o| o.kind());
        for name in &names {
            self.values.remove(&unwrap(*name).id());
        }
        if operator == "+=" {
            if let (Some(name), Some(value)) = (names.first(), values.first()) {
                let more = self.take(*value);
                self.append_to(self.text(*name), &more, *value);
            }
            return;
        }
        let bound = self.values_for(&names, &values);
        for (name, value) in names.iter().zip(bound) {
            let text = self.text(*name);
            match name.kind() {
                "identifier" => self.assign(text, value),
                "selector_expression" if text.len() <= MAX_NAME => {
                    if let Some(router) = value.router() {
                        self.routers[router].escapes = true;
                    }
                    self.bind(text, value);
                }
                _ => {}
            }
        }
        if names.iter().all(|n| matches!(self.text(*n), "err" | "_")) {
            values.iter().for_each(|v| self.call_for_its_effect(*v));
        }
    }

    /// `for i, x := range xs`.
    fn range(&mut self, node: Node<'a>) {
        let names = expressions(field(node, "left"));
        let over = field(node, "right").map_or(Value::Unknown, |r| self.take(r));
        let element = match over {
            Value::Texts(ids) => Value::Text(Text::each_of(&ids)),
            Value::Instance(of) if of.list => self.value_of_type(of.element()),
            _ => Value::Unknown,
        };
        if let Some(index) = names.first() {
            self.bind(self.text(*index), Value::Unknown);
        }
        if let Some(name) = names.get(1) {
            self.bind(self.text(*name), element);
        }
    }

    fn returned(&mut self, node: Node<'a>) {
        let values: Vec<Node<'a>> = children(node).into_iter().flat_map(|l| expressions(Some(l))).collect();
        let Some(frame) = self.frame() else { return };
        for node in &values {
            let value = self.take(*node);
            if let Some(router) = value.router() {
                self.router_returned(router, frame.name);
            }
            if frame.name == "TableName" {
                let key = match &value {
                    Value::Text(_) => Some(self.key(&value, *node)),
                    _ => None,
                };
                // Two different answers are none that is known.
                let same = self.table_names.get(frame.of).is_none_or(|old| *old == key);
                self.table_names.insert(frame.of, key.filter(|_| same));
            }
            self.query_goes_on(&value, self.lines(*node));
        }
    }

    pub fn lines(&self, node: Node) -> (i64, i64) {
        (node.start_position().row as i64 + 1, node.end_position().row as i64 + 1)
    }

    // -----------------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------------

    fn call(&mut self, node: Node<'a>) -> Value<'a> {
        let Some(function) = field(node, "function") else {
            return Value::Unknown;
        };
        let args: Vec<Node<'a>> = arguments(node).into_iter().map(unwrap).collect();
        let values: Vec<Value<'a>> = args.iter().map(|a| self.take(*a)).collect();
        let (name, receiver_node) = match function.kind() {
            "selector_expression" => (field(function, "field"), field(function, "operand")),
            "identifier" => (Some(function), None),
            _ => (None, None),
        };
        let Some(name) = name else {
            return self.call_of_an_expression(function, values);
        };
        let receiver = receiver_node.map(|r| self.take(r));
        let call = Call {
            node,
            method: self.text(name),
            lines: (self.lines(name).0, self.lines(node).1),
            receiver,
            receiver_node,
            args,
            values,
        };
        let value = match &call.receiver {
            None => self.bare_call(&call),
            Some(Value::Package(import)) => self.package_call(&call, *import),
            Some(Value::Instance(of)) => {
                let own = self.methods.contains_key(&(of.name, call.method)) && of.home == Home::Here;
                match self.types.embedded_library(of).filter(|_| !own) {
                    // `type Database struct { *gorm.DB }`: its methods are those of what it embeds.
                    Some(embedded) => {
                        let receiver = self.value_of_type(embedded);
                        let call = Call {
                            receiver: Some(receiver),
                            ..call
                        };
                        let value = self.method_call(&call);
                        self.after_call(&call);
                        return value;
                    }
                    None => self.method_call(&call),
                }
            }
            Some(_) => self.method_call(&call),
        };
        self.after_call(&call);
        value
    }

    /// `(*User)(nil)` is a value of that type; `func() {...}()` and `f(a)(b)` are unknown.
    fn call_of_an_expression(&mut self, function: Node<'a>, values: Vec<Value<'a>>) -> Value<'a> {
        let is_conversion =
            function.kind() == "parenthesized_expression" && unwrap(function).kind() == "unary_expression";
        match self.types.of(function).filter(|_| is_conversion) {
            Some(of) => Value::Instance(of),
            None => self.wrapped("", None, values, false),
        }
    }

    fn bare_call(&mut self, call: &Call<'a>) -> Value<'a> {
        let first = call.values.first().cloned().unwrap_or(Value::Unknown);
        if self.is_bound(call.method) {
            return self.wrapped("", None, call.values.clone(), false);
        }
        match call.method {
            "new" | "make" => {
                let of = call.args.first().and_then(|t| self.types.of(*t));
                return of.map_or(Value::Unknown, |of| self.value_of_type(of));
            }
            "append" | "string" => return first,
            _ => {}
        }
        if let Some(function) = self.functions.get(call.method).copied() {
            return self.call_of_this_file(call, &function);
        }
        if self.types.declared.contains_key(call.method) {
            // `Topic("orders")`
            return match first {
                Value::Text(_) => first,
                _ => field(call.node, "function")
                    .and_then(|f| self.types.of(f))
                    .map_or(Value::Unknown, Value::Instance),
            };
        }
        if is_language_function(call.method) {
            return Value::Unknown;
        }
        self.wrapped(call.method, None, call.values.clone(), false)
    }

    /// The results of a function written in this file.
    pub fn call_of_this_file(&mut self, call: &Call<'a>, function: &Function<'a>) -> Value<'a> {
        let results = self.result_types(function);
        let name = self.callee(call);
        // What takes a handler and gives one back passes it through.
        let passes = self
            .parameter_types(function)
            .iter()
            .flatten()
            .any(|t| is_handler_type(t));
        let made = self.wrapped(&name, Some(function.symbol), call.values.clone(), passes);
        let mut values: Vec<Value<'a>> = Vec::new();
        for of in results {
            values.push(match of {
                Some(of) if !is_handler_type(&of) && !self.types.is_interface(&of) => {
                    let value = self.value_of_type(of);
                    self.router_made_by(&value, &name);
                    value
                }
                _ => made.clone(),
            });
        }
        match values.len() {
            0 => made,
            1 => values.remove(0),
            _ => Value::Results(Rc::new(values)),
        }
    }

    /// What a call gives back of which nothing is known but what it was given.
    /// `passes` says that it gives back the handler it is given.
    pub fn wrapped(
        &mut self,
        name: &str,
        symbol: Option<&'a SymbolRec>,
        values: Vec<Value<'a>>,
        passes: bool,
    ) -> Value<'a> {
        let router = values.iter().find_map(Value::router);
        let function = values.iter().find(|v| matches!(v, Value::Function(_)));
        // `auth(h.Create)`: the function that is given is the handler, not the wrapper.
        if let (Some(function), None) = (function, router) {
            return function.clone();
        }
        let mut given = values.into_iter().filter(Value::may_handle);
        let first = given.next();
        if let (true, Some(first)) = (passes, &first) {
            return first.clone();
        }
        Value::Made(Made {
            name: name.to_string(),
            symbol,
            wraps: first.is_some() || name.is_empty(),
            router,
        })
    }

    /// The function a call names, as written: `users.Register`,
    /// `Resource.Routes` for `Resource{}.Routes()` and for `NewResource().Routes()`
    /// when this file says what that gives back; otherwise only the last name.
    pub fn callee(&self, call: &Call<'a>) -> String {
        let Some(receiver) = call.receiver_node.map(unwrap) else {
            return call.method.to_string();
        };
        let of = match receiver.kind() {
            "identifier" | "selector_expression" => Some(self.text(receiver)),
            "composite_literal" => field(receiver, "type").map(|t| self.text(t)),
            "unary_expression" => field(receiver, "operand")
                .filter(|o| o.kind() == "composite_literal")
                .and_then(|o| field(o, "type"))
                .map(|t| self.text(t)),
            "call_expression" if field(receiver, "function").is_some_and(|f| self.text(f) == "new") => {
                arguments(receiver).first().map(|t| self.text(*t))
            }
            _ => None,
        };
        let of = of.or(match &call.receiver {
            Some(Value::Instance(of)) if of.may_be_model() => Some(of.written),
            _ => None,
        });
        match of.filter(|of| is_plain_name(of)) {
            Some(of) => format!("{of}.{}", call.method),
            None => call.method.to_string(),
        }
    }

    /// The last name of what a method is called on: `db` for `s.db`, `GetDB` for
    /// `common.GetDB()`.
    pub fn receiver_label(&self, call: &Call<'a>) -> &'a str {
        let mut node = match call.receiver_node {
            Some(n) => unwrap(n),
            None => return "",
        };
        if node.kind() == "call_expression" {
            match field(node, "function") {
                Some(f) => node = f,
                None => return "",
            }
        }
        match node.kind() {
            "selector_expression" => field(node, "field").map_or("", |f| self.text(f)),
            "identifier" => self.text(node),
            _ => "",
        }
    }
}

/// Expressions and statements whose value is made, or used, when the walk leaves them.
const HAS_VALUE: &[&str] = &[
    "assignment_statement",
    "binary_expression",
    "const_spec",
    "defer_statement",
    "expression_statement",
    "go_statement",
    "index_expression",
    "range_clause",
    "return_statement",
    "selector_expression",
    "short_var_declaration",
    "slice_expression",
    "type_assertion_expression",
    "type_conversion_expression",
    "unary_expression",
    "var_spec",
];

pub(super) fn arguments(call: Node) -> Vec<Node> {
    field(call, "arguments").map(children).unwrap_or_default()
}

fn is_language_function(name: &str) -> bool {
    matches!(
        name,
        "cap"
            | "clear"
            | "close"
            | "complex"
            | "copy"
            | "delete"
            | "imag"
            | "len"
            | "max"
            | "min"
            | "panic"
            | "print"
            | "println"
            | "real"
            | "recover"
            | "byte"
            | "rune"
            | "bool"
            | "error"
            | "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "float32"
            | "float64"
            | "complex64"
            | "complex128"
    )
}

/// The name of a function that takes a migration back.
fn is_down(name: &str) -> bool {
    let lower = name.trim_matches(['"', '`']).to_ascii_lowercase();
    lower.starts_with("down") || lower.starts_with("rollback") || lower.starts_with("migratedown")
}

/// A name with dots and nothing else.
pub(super) fn is_plain_name(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_NAME && text.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

fn name_of<'a>(operand: Node, operand_text: &str, written: &str) -> Value<'a> {
    let of_name = matches!(operand.kind(), "identifier" | "selector_expression");
    if of_name && is_plain_name(operand_text) && is_plain_name(written) {
        Value::Name(written.to_string())
    } else {
        Value::Unknown
    }
}

/// `http.HandlerFunc`, `gin.HandlerFunc`, `fiber.Handler`, ...
fn is_handler_type(of: &Type) -> bool {
    let known = matches!(of.home, Home::Package(l) if l != Library::Other);
    known && matches!(of.name, "Handler" | "HandlerFunc" | "MiddlewareFunc")
}
