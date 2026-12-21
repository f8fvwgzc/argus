//! The walk over a file: what the names in scope stand for, and who gets to
//! read which expression.

use super::endpoints::Prefix;
use super::fluent::{Draft, EntityBuilder};
use super::names::{declared, Names};
use super::queries::{Row, Use};
use super::sql::{Idle, TableUse};
use super::strings::{is_plus, is_string, Text};
use super::syntax::{child_of_kind, children, parameters, simple_name, Chain, Type};
use crate::facts::{fact_about, fact_site};
use crate::stacks::{schema_site, Found, Source};
use argus_core::schema::{SchemaOp, SchemaSource};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// What a variable does for one of the frameworks.
#[derive(Debug, Clone, Default)]
pub(super) enum Role {
    #[default]
    None,
    /// `WebApplication.CreateBuilder(args)`.
    AppBuilder,
    /// Registers routes below a prefix.
    Routes(Prefix),
    /// An `IApplicationBuilder`, which registers none itself.
    Pipeline(Prefix),
    /// A `ModelBuilder`.
    Model,
    /// An `EntityTypeBuilder<T>`, or the builder of a type it owns.
    Entity(EntityBuilder),
    /// The `t` of `ToTable("x", t => ...)`.
    TableOptions(usize),
    /// A `MigrationBuilder`; true in `Up`.
    Migration(bool),
}

/// A variable, parameter, field or property.
#[derive(Debug, Clone, Default)]
pub(super) struct Var<'a> {
    pub ty: Type<'a>,
    pub role: Role,
    /// The expression it was given last.
    pub value: Option<Node<'a>>,
    /// It is a constant.
    pub fixed: bool,
    /// A field, a property or a parameter of the class.
    pub member: bool,
    /// The `BaseAddress` of an HTTP client.
    pub base: Option<(String, bool)>,
    /// It is a row of a set, or the entry of one, that was not changed so far.
    pub row: Option<Row<'a>>,
    /// The name in the `QueueDeclare` it is the result of.
    pub queue: Option<Node<'a>>,
}

impl<'a> Var<'a> {
    pub fn with_role(role: Role) -> Var<'a> {
        Var { role, ..Var::default() }
    }
}

/// A part of the file with names of its own.
pub(super) struct Frame<'a> {
    /// The variables that end with it.
    vars: Vec<&'a str>,
    /// The symbol that what happens here belongs to.
    pub symbol: &'a str,
    pub class: Option<usize>,
    /// The name of the method around it.
    pub method: &'a str,
    /// It may not run, or run more than once.
    pub conditional: bool,
    /// Directly in a class: what stands here are members.
    pub in_class: bool,
    /// What it returns is a query: `IQueryable<Order> All() => context.Orders`.
    returns_query: bool,
}

/// Types under which the rows of a set are handed on.
const QUERIES: &[&str] = &[
    "IQueryable",
    "IEnumerable",
    "IAsyncEnumerable",
    "IOrderedQueryable",
    "DbSet",
    "IDbSet",
];

enum Step<'a> {
    Enter(Node<'a>),
    Leave,
}

pub(super) struct Reader<'s, 'a> {
    pub src: &'s Source<'a>,
    pub names: Names<'a>,
    pub found: Found,
    frames: Vec<Frame<'a>>,
    /// The variables by name, each with the number of the frame it stands in.
    /// The last one hides the others.
    vars: HashMap<&'a str, Vec<(usize, Var<'a>)>>,
    /// Nodes that were read as a part of something bigger.
    pub seen: HashSet<usize>,
    /// What a call hands to the lambda it takes, by the node of the lambda.
    pub handed: HashMap<usize, Vec<Var<'a>>>,
    /// The texts of constants, by the node of their value.
    pub constant_texts: RefCell<HashMap<usize, Option<Rc<Text<'a>>>>>,
    /// The entities the fluent API describes.
    pub drafts: Vec<Draft<'a>>,
    pub draft_of: HashMap<(&'a str, &'a str), usize>,
    /// `HasDefaultSchema("sales")`.
    pub default_schema: Option<String>,
    /// The facts a text gave where it is written, by its node.
    pub sql_facts: HashMap<usize, Idle>,
    /// The tables of constants with SQL in them, by the node of their value.
    pub constant_tables: HashMap<usize, Rc<Vec<TableUse>>>,
    /// Constants with SQL in them, and the ones that were seen to run.
    pub idle_sql: Vec<(usize, Vec<argus_core::FactSite>)>,
    pub run: HashSet<usize>,
    /// What is done with the sets of a context.
    pub uses: Vec<Use<'a>>,
    pub words: Words,
}

/// What the file uses, by the words in its text. Looked for once, because it
/// takes a look at the whole file.
pub(super) struct Words {
    /// Entity Framework.
    pub ef: bool,
    /// Something in the file registers routes.
    pub routes: bool,
    /// Controllers of ASP.NET, old or new.
    pub mvc: bool,
    /// Web API 2.
    pub web_api: bool,
    pub kafka: bool,
    pub service_bus: bool,
    pub rest_ease: bool,
    /// Changes of rows are saved.
    pub saves: bool,
    /// The driver of Neo4j.
    pub neo4j: bool,
    /// Neo4jClient, whose queries are made of clauses.
    pub neo4j_client: bool,
}

impl Words {
    fn of(text: &str) -> Words {
        let any = |words: &[&str]| words.iter().any(|w| text.contains(w));
        Words {
            ef: any(EF_WORDS),
            routes: any(ROUTE_WORDS),
            mvc: any(&["AspNetCore.Mvc", "System.Web."]),
            web_api: any(&["System.Web.Http"]),
            kafka: any(&["Confluent.Kafka"]),
            service_bus: any(&["ServiceBus"]),
            rest_ease: any(&["RestEase"]),
            saves: any(&["SaveChanges"]),
            neo4j: any(&["Neo4j.Driver"]),
            neo4j_client: any(&["Neo4jClient"]),
        }
    }
}

/// Words that only a file with Entity Framework in it has.
const EF_WORDS: &[&str] = &[
    "EntityFramework",
    "System.Data.Entity",
    "DbContext",
    "DbSet<",
    "SaveChanges",
    "ToListAsync",
    "FindAsync",
    "OrDefaultAsync",
    "AsNoTracking",
    "AnyAsync",
    "FirstAsync",
    "SingleAsync",
    "CountAsync",
    "ExecuteUpdate",
    "ExecuteDelete",
];

const ROUTE_WORDS: &[&str] = &[
    "WebApplication",
    "EndpointRouteBuilder",
    "RouteGroupBuilder",
    "UseEndpoints",
];

impl<'s, 'a> Reader<'s, 'a> {
    pub fn new(src: &'s Source<'a>) -> Reader<'s, 'a> {
        Reader {
            src,
            names: Names::of(src),
            found: Found::default(),
            vars: HashMap::new(),
            frames: vec![Frame {
                vars: Vec::new(),
                symbol: src.symbols.first().map_or("", |s| s.id.as_str()),
                class: None,
                method: "",
                conditional: false,
                in_class: false,
                returns_query: false,
            }],
            seen: HashSet::new(),
            handed: HashMap::new(),
            constant_texts: RefCell::default(),
            drafts: Vec::new(),
            draft_of: HashMap::new(),
            default_schema: None,
            sql_facts: HashMap::new(),
            constant_tables: HashMap::new(),
            idle_sql: Vec::new(),
            run: HashSet::new(),
            uses: Vec::new(),
            words: Words::of(src.text),
        }
    }

    pub fn read(mut self) -> Found {
        self.walk();
        self.model_sites();
        self.idle_sql_facts();
        self.found.facts.sort_by_key(|f| f.line);
        self.found
    }

    /// Goes through the file from top to bottom. The steps still to take are on
    /// a list and not on the stack: code can be nested deeper than that.
    fn walk(&mut self) {
        let mut steps = vec![Step::Enter(self.src.root)];
        while let Some(step) = steps.pop() {
            let Step::Enter(node) = step else {
                self.close();
                continue;
            };
            let open = self.frames.len();
            let inside = self.enter(node);
            steps.extend((open..self.frames.len()).map(|_| Step::Leave));
            if inside {
                steps.extend(children(node).into_iter().rev().map(Step::Enter));
            }
        }
    }

    /// Reads one node; false when nothing inside it is of interest.
    fn enter(&mut self, node: Node<'a>) -> bool {
        match node.kind() {
            "attribute_list" | "using_directive" | "enum_declaration" | "extern_alias_directive" => return false,
            "class_declaration" | "record_declaration" | "struct_declaration" | "interface_declaration" => {
                return self.enter_class(node);
            }
            "method_declaration" | "constructor_declaration" | "local_function_statement" => {
                return self.enter_method(node);
            }
            "property_declaration" => self.enter_property(node),
            "lambda_expression" | "anonymous_method_expression" => self.enter_lambda(node),
            "foreach_statement" => {
                self.branch();
                if let Some(source) = node.child_by_field_name("right") {
                    let row = self.row_of_each(source);
                    if let Some(name) = node.child_by_field_name("left").filter(|_| row.is_some()) {
                        let name = self.src.text(name);
                        self.set(name, Var { row, ..Var::default() });
                    }
                    self.read_set(source);
                }
            }
            "if_statement"
            | "switch_statement"
            | "switch_expression"
            | "for_statement"
            | "while_statement"
            | "do_statement"
            | "catch_clause"
            | "conditional_expression"
            | "preproc_if" => self.branch(),
            "variable_declaration" if !self.frame().in_class => self.declare(node),
            "assignment_expression" => self.assign(node),
            "query_expression" => self.query_with_clauses(node),
            "from_clause" | "join_clause" => {
                // `from line in context.Lines`, `join part in context.Parts on ...`
                let sources = children(node).into_iter();
                if let Some(source) = sources.into_iter().find(|n| n.kind() == "member_access_expression") {
                    self.read_set(source);
                }
            }
            "return_statement" | "arrow_expression_clause" if self.frame().returns_query => {
                if let Some(value) = children(node).first() {
                    self.read_set(*value);
                }
            }
            "cast_expression" => {
                let to = node.child_by_field_name("type").map(|t| Type::of(self.src, t).name);
                if to.is_some_and(|to| QUERIES.contains(&to)) {
                    if let Some(value) = node.child_by_field_name("value") {
                        self.read_set(value);
                    }
                }
            }
            "object_creation_expression" | "implicit_object_creation_expression" => {
                if !self.seen.contains(&node.id()) {
                    self.command_created(node);
                    self.request_created(node);
                }
            }
            "invocation_expression" | "member_access_expression" | "conditional_access_expression" => {
                if !self.seen.contains(&node.id()) {
                    self.chain(node);
                }
            }
            _ if (is_string(node) || is_plus(node)) && !self.seen.contains(&node.id()) => self.idle_text(node),
            _ => {}
        }
        true
    }

    fn chain(&mut self, node: Node<'a>) {
        let chain = Chain::of(self.src, node);
        self.seen.extend(chain.nodes.iter().copied());
        if chain.links.is_empty() {
            return;
        }
        if self.builder_chain(&chain) || self.graph_chain(&chain) {
            return;
        }
        let ran = self.sql_chain(&chain);
        if !ran {
            self.query_chain(&chain);
        }
        self.request_chain(&chain);
        self.message_chain(&chain);
    }

    // -----------------------------------------------------------------------
    // Scopes
    // -----------------------------------------------------------------------

    pub fn frame(&self) -> &Frame<'a> {
        // The frame of the file is never taken away.
        &self.frames[self.frames.len() - 1]
    }

    fn open(&mut self) -> &mut Frame<'a> {
        let inner = Frame {
            vars: Vec::new(),
            in_class: false,
            returns_query: self.frame().returns_query,
            ..*self.frame()
        };
        self.frames.push(inner);
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn close(&mut self) {
        for name in self.frames.pop().map_or_else(Vec::new, |f| f.vars) {
            if let Some(vars) = self.vars.get_mut(name) {
                vars.pop();
            }
        }
    }

    fn branch(&mut self) {
        self.open().conditional = true;
    }

    pub fn variable(&self, name: &str) -> Option<&Var<'a>> {
        self.vars.get(name)?.last().map(|(_, var)| var)
    }

    pub fn variable_mut(&mut self, name: &str) -> Option<&mut Var<'a>> {
        self.vars.get_mut(name)?.last_mut().map(|(_, var)| var)
    }

    fn set(&mut self, name: &'a str, var: Var<'a>) {
        let frame = self.frames.len() - 1;
        let vars = self.vars.entry(name).or_default();
        match vars.last_mut() {
            Some((of, known)) if *of == frame => *known = var,
            _ => {
                vars.push((frame, var));
                self.frames[frame].vars.push(name);
            }
        }
    }

    fn enter_class(&mut self, node: Node<'a>) -> bool {
        let Some(&index) = self.names.by_node.get(&node.id()) else {
            return false;
        };
        let symbol = self.names.symbol(self.src, node).map(|s| s.id.as_str());
        let frame = self.open();
        frame.class = Some(index);
        frame.method = "";
        frame.conditional = false;
        frame.in_class = true;
        frame.returns_query = false;
        if let Some(symbol) = symbol {
            frame.symbol = symbol;
        }
        self.declare_members(index);
        self.controller(index);
        self.fast_endpoint(index);
        self.entity_class(index);
        self.context_sets(index);
        self.refit_interface(index);
        self.consumer_class(index);
        self.old_configuration(index);
        true
    }

    /// Fields, properties and the parameters of the primary constructor.
    fn declare_members(&mut self, class: usize) {
        let src = self.src;
        let node = self.names.classes[class].node;
        let mut members: Vec<(&'a str, Node<'a>)> = Vec::new();
        let mut bases = Vec::new();
        if let Some(list) = child_of_kind(node, "parameter_list") {
            members.extend(parameters(src, list).into_iter().filter_map(|(n, ty)| Some((n, ty?))));
        }
        for member in &self.names.classes[class].members {
            let typed = match member.kind() {
                "field_declaration" => child_of_kind(*member, "variable_declaration"),
                "property_declaration" => Some(*member),
                _ => None,
            };
            let Some(typed) = typed else { continue };
            let Some(ty) = typed.child_by_field_name("type") else {
                continue;
            };
            match typed.kind() {
                "property_declaration" => {
                    members.extend(typed.child_by_field_name("name").map(|n| (src.text(n), ty)));
                }
                _ => {
                    let declared = declared(src, typed);
                    if Type::of(src, ty).name == "HttpClient" {
                        let given = declared.iter().filter_map(|(n, value)| Some((*n, (*value)?)));
                        bases.extend(given.filter_map(|(n, value)| Some((n, self.base_of_new_client(value)?))));
                    }
                    members.extend(declared.into_iter().map(|(n, _)| (n, ty)));
                }
            }
        }
        for (name, ty) in members {
            let mut var = self.typed(name, ty);
            var.member = true;
            self.set(name, var);
        }
        for (name, base) in bases {
            if let Some(var) = self.variable_mut(name) {
                var.base = Some(base);
            }
        }
    }

    fn enter_method(&mut self, node: Node<'a>) -> bool {
        let src = self.src;
        let name = node.child_by_field_name("name").map_or("", |n| src.text(n));
        let list = node.child_by_field_name("parameters");
        let list = list.map_or_else(Vec::new, |l| parameters(src, l));
        let migrates = |ty: &Option<Node<'a>>| ty.is_some_and(|t| Type::of(src, t).name == "MigrationBuilder");
        // What `Down` takes back was never there.
        if name == "Down" && list.iter().any(|(_, ty)| migrates(ty)) {
            return false;
        }
        let symbol = self.names.symbol(src, node).map(|s| s.id.as_str());
        let local = node.kind() == "local_function_statement";
        let returns = node
            .child_by_field_name("returns")
            .or_else(|| node.child_by_field_name("type"));
        let returns_query = returns.is_some_and(|t| QUERIES.contains(&Type::of(src, t).name));
        let frame = self.open();
        frame.returns_query = returns_query;
        if let Some(symbol) = symbol {
            frame.symbol = symbol;
        }
        if !local {
            frame.method = name;
            frame.conditional = false;
        }
        for (name, ty) in list {
            let var = ty.map_or_else(Var::default, |ty| self.typed(name, ty));
            self.set(name, var);
        }
        true
    }

    fn enter_property(&mut self, node: Node<'a>) {
        let symbol = self.names.symbol(self.src, node).map(|s| s.id.as_str());
        let ty = node.child_by_field_name("type").map(|t| Type::of(self.src, t).name);
        let frame = self.open();
        frame.returns_query = ty.is_some_and(|t| QUERIES.contains(&t));
        frame.conditional = false;
        if let Some(symbol) = symbol {
            frame.symbol = symbol;
        }
    }

    fn enter_lambda(&mut self, node: Node<'a>) {
        let src = self.src;
        let list = node.child_by_field_name("parameters");
        let list = list.map_or_else(Vec::new, |l| parameters(src, l));
        let handed = self.handed.remove(&node.id()).unwrap_or_default();
        self.open().returns_query = false;
        let mut handed = handed.into_iter();
        for (name, ty) in list {
            let mut var = handed.next().unwrap_or_default();
            if let Some(ty) = ty {
                let typed = self.typed(name, ty);
                var.ty = typed.ty;
                if matches!(var.role, Role::None) {
                    var.role = typed.role;
                }
            }
            self.set(name, var);
        }
    }

    /// A variable of this type, which may say what it is there for.
    fn typed(&mut self, name: &'a str, ty: Node<'a>) -> Var<'a> {
        let ty = Type::of(self.src, ty);
        let unknown = || Prefix::unknown(name);
        let role = match ty.name {
            _ if ty.array => Role::None,
            "WebApplicationBuilder" => Role::AppBuilder,
            // It is the root of all routes wherever it goes.
            "WebApplication" => Role::Routes(Prefix::root()),
            "IEndpointRouteBuilder" | "RouteGroupBuilder" | "IVersionedEndpointRouteBuilder" => Role::Routes(unknown()),
            // The host calls `Configure` with the whole pipeline.
            "IApplicationBuilder" if self.frame().method == "Configure" => Role::Pipeline(Prefix::root()),
            "IApplicationBuilder" => Role::Pipeline(unknown()),
            "ModelBuilder" | "DbModelBuilder" => Role::Model,
            "EntityTypeBuilder" => self.entity_role(ty.arg(self.src, 0)),
            "MigrationBuilder" => Role::Migration(self.frame().method == "Up"),
            _ => Role::None,
        };
        Var {
            ty,
            role,
            ..Var::default()
        }
    }

    /// `var name = value;` and `Type name = value;`
    fn declare(&mut self, node: Node<'a>) {
        let src = self.src;
        let ty = node.child_by_field_name("type").filter(|t| t.kind() != "implicit_type");
        let is_const = is_const(src, node);
        for (name, value) in declared(src, node) {
            let mut var = ty.map_or_else(Var::default, |ty| self.typed(name, ty));
            if let Some(value) = value {
                self.give(&mut var, value);
                var.fixed = is_const;
                let is_query = QUERIES.contains(&var.ty.name) && !var.ty.name.ends_with("DbSet");
                if ty.is_some_and(|_| is_query) || (ty.is_none() && self.is_member_of_context(value)) {
                    self.read_set(value);
                }
            }
            self.set(name, var);
        }
    }

    /// What a value says about the variable that gets it.
    fn give(&mut self, var: &mut Var<'a>, value: Node<'a>) {
        var.value = Some(value);
        var.row = self.row_of(value);
        var.queue = self.queue_in(value);
        let given = self.type_of(value);
        if var.ty.name.is_empty() {
            var.ty = given;
        }
        if let role @ (Role::AppBuilder | Role::Routes(_) | Role::Pipeline(_) | Role::Entity(_)) = self.role_of(value) {
            var.role = role;
        }
        if var.ty.name == "HttpClient" {
            var.base = self.base_of_new_client(value);
        }
    }

    /// The type of an expression, when it is written or the variable has one.
    pub fn type_of(&self, value: Node<'a>) -> Type<'a> {
        let src = self.src;
        let mut cur = value;
        for _ in 0..8 {
            match cur.kind() {
                "object_creation_expression" | "cast_expression" => {
                    return cur
                        .child_by_field_name("type")
                        .map_or_else(Type::default, |t| Type::of(src, t));
                }
                "as_expression" => {
                    return cur
                        .child_by_field_name("right")
                        .map_or_else(Type::default, |t| Type::of(src, t));
                }
                "identifier" => {
                    return self
                        .variable(src.text(cur))
                        .map_or_else(Type::default, |v| v.ty.clone());
                }
                "parenthesized_expression" | "await_expression" | "postfix_unary_expression" => {
                    let Some(inner) = children(cur).first().copied() else {
                        break;
                    };
                    cur = inner;
                }
                // `found ? throw new Taken() : new Order()`
                "conditional_expression" => {
                    let sides = ["consequence", "alternative"];
                    let mut sides = sides.iter().filter_map(|side| cur.child_by_field_name(side));
                    let says_type = |n: &Node| !matches!(n.kind(), "throw_expression" | "null_literal");
                    let Some(side) = sides.find(says_type) else { break };
                    cur = side;
                }
                "invocation_expression" => {
                    let chain = Chain::of(src, cur);
                    match chain.links.last().map(|l| (l.name, &l.types[..])) {
                        Some(("Set", [entity])) => {
                            return Type {
                                name: "DbSet",
                                args: Rc::from([*entity]),
                                ..Type::default()
                            };
                        }
                        Some(("GetRequiredService" | "GetService", [service])) => return Type::of(src, *service),
                        Some(("CreateDbContext" | "CreateDbContextAsync", [])) => {
                            return Type {
                                name: "DbContext",
                                ..Type::default()
                            };
                        }
                        _ => {}
                    }
                    let makes_client = chain.links.last().is_some_and(|l| l.name == "CreateClient") && {
                        let from = self.receiver(&chain, chain.links.len() - 1);
                        from.ty.name == "IHttpClientFactory" || from.name.to_lowercase().contains("factory")
                    };
                    return Type {
                        name: if makes_client { "HttpClient" } else { "" },
                        ..Type::default()
                    };
                }
                _ => break,
            }
        }
        Type::default()
    }

    /// `name = value`, `client.BaseAddress = ...`, `command.CommandText = ...`.
    fn assign(&mut self, node: Node<'a>) {
        let src = self.src;
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return;
        };
        let plain = node.child_by_field_name("operator").is_some_and(|o| o.kind() == "=");
        let chain = Chain::of(src, left);
        let variable = match (chain.root.and_then(|r| simple_name(src, r)), chain.links.as_slice()) {
            (Some(name), []) if name != "this" => Some(name),
            (Some("this"), [only]) if !only.is_call() => Some(only.name),
            _ => None,
        };
        if let Some(name) = variable.filter(|_| plain) {
            let Some(mut var) = self.variable(name).cloned() else {
                // `CommandText = "..."` in an object initializer.
                self.member_set(None, name, right);
                return;
            };
            let had = matches!(var.role, Role::Routes(_));
            self.give(&mut var, right);
            var.fixed = false;
            if let Role::Routes(prefix) = &mut var.role {
                // Which of the two it is when it is used nobody can say here.
                prefix.certain &= !had;
            }
            if let Some(place) = self.variable_mut(name) {
                *place = var;
            }
            return;
        }
        if let Some(last) = chain.links.last().filter(|l| !l.is_call()) {
            self.row_changed(self.start(&chain).0, node);
            self.member_set(Some(&chain), last.name, right);
        }
    }

    fn member_set(&mut self, chain: Option<&Chain<'a>>, member: &str, value: Node<'a>) {
        match member {
            "CommandText" => {
                self.run_sql(value, value);
            }
            "BaseAddress" => {
                let on = chain.map(|c| self.receiver(c, c.links.len() - 1).name);
                let base = self.url_of(value);
                if let (Some(var), Some(base)) = (on.and_then(|n| self.variable_mut(n)), base) {
                    var.base = Some(base);
                }
            }
            "State" => {
                if let Some(chain) = chain {
                    self.entry_state_set(chain);
                }
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // What is found
    // -----------------------------------------------------------------------

    /// Adds a fact of the symbol around it.
    pub fn fact(&mut self, kind: &str, key: &str, detail: &str, node: Node, certain: bool) {
        let owner = self.frame().symbol;
        self.fact_of(owner, kind, key, detail, node, certain, "");
    }

    /// [`Reader::fact`] about another symbol.
    pub fn fact_on(&mut self, kind: &str, key: &str, detail: &str, node: Node, certain: bool, target: &str) {
        let owner = self.frame().symbol;
        self.fact_of(owner, kind, key, detail, node, certain, target);
    }

    #[allow(clippy::too_many_arguments, reason = "one per field of a fact")]
    pub fn fact_of(
        &mut self,
        owner: &str,
        kind: &str,
        key: &str,
        detail: &str,
        node: Node,
        certain: bool,
        target: &str,
    ) {
        let lines = self.src.lines(node);
        let fact = fact_site(self.src.path, owner, kind, key, detail, lines, certain);
        self.found.facts.push(fact_about(target, fact));
    }

    pub fn site(&mut self, lines: (i64, i64), source: SchemaSource, certain: bool, op: SchemaOp) {
        let owner = self.frame().symbol;
        self.site_of(owner, lines, source, certain, op);
    }

    pub fn site_of(&mut self, owner: &str, lines: (i64, i64), source: SchemaSource, certain: bool, op: SchemaOp) {
        let seq = self.found.schema.len() as i64;
        let site = schema_site(self.src.path, owner, lines, seq, source, certain, op);
        self.found.schema.push(site);
    }

    // -----------------------------------------------------------------------
    // Receivers
    // -----------------------------------------------------------------------

    /// The variable a chain starts with, looking through `this.`, and the index
    /// of the first step taken on it.
    pub fn start(&self, chain: &Chain<'a>) -> (Option<&'a str>, usize) {
        let Some(root) = chain.root else { return (None, 0) };
        match simple_name(self.src, root) {
            Some("this") => match chain.links.first() {
                Some(first) if !first.is_call() && chain.links.len() > 1 => (Some(first.name), 1),
                _ => (Some("this"), 0),
            },
            name => (name, 0),
        }
    }

    /// What the step `at` of a chain is taken on.
    pub fn receiver(&self, chain: &Chain<'a>, at: usize) -> Receiver<'a> {
        let (root, first) = self.start(chain);
        if at > first {
            let before = &chain.links[at - 1];
            return Receiver {
                name: before.name,
                ty: Type::default(),
                is_call: before.is_call(),
            };
        }
        let name = root.unwrap_or("");
        let ty = self.variable(name).map_or_else(Type::default, |v| v.ty.clone());
        Receiver {
            name,
            ty,
            is_call: root.is_none() && chain.root.is_some(),
        }
    }
}

/// What a step of a chain is taken on: a variable or the step before.
pub(super) struct Receiver<'a> {
    /// The name of the variable, member or method; "" without one.
    pub name: &'a str,
    /// The type of the variable, when it is written.
    pub ty: Type<'a>,
    /// It is the result of a call, not a name.
    pub is_call: bool,
}

/// True for a local `const`. The word stands right before the declaration.
fn is_const(src: &Source, declaration: Node) -> bool {
    let before = src.text.get(..declaration.start_byte()).unwrap_or("");
    before.trim_end().ends_with("const")
}
