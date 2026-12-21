//! Java and Kotlin.
//!
//! The file is read in two rounds. The first collects what it declares: its
//! imports, classes, fields and constants. The second goes through the code
//! and looks at every chain of calls. Classes with annotations (controllers,
//! entities, repositories, listeners) are read from the first round alone.
//!
//! A name counts for a framework when the file imports it (by name or with a
//! wildcard), writes it with its package, or is in that package itself.
//!
//! Files of tests give nothing: a controller or an entity made up for a test is
//! no part of the system.

mod clients;
mod data;
mod entities;
mod exposed;
mod graph;
mod jpql;
mod ktor;
mod queues;
mod router;
mod routes;
mod scope;
mod syntax;

use super::{schema_site, Found, Source};
use crate::facts::fact_about;
use argus_core::lang;
use argus_core::schema::{SchemaOp, SchemaSource};
use scope::{Imports, Scope, Value, Var};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use syntax::{Annotation, Chain, Class, Field, Method};
use tree_sitter::Node;

/// What a file that has anything for [`read`] names at least once.
const MARKS: &[&str] = &[
    "springframework",
    "persistence",
    "ws.rs",
    "java.sql",
    "javax.sql",
    "java.net.http",
    "io.ktor",
    "micronaut",
    "jetbrains.exposed",
    "apache.ibatis",
    "apache.kafka",
    "org.hibernate",
    "org.jooq",
    "org.jdbi",
    "org.flywaydb",
    "io.vertx",
    "r2dbc",
    "microprofile",
    "io.quarkus",
    "awspring",
    "feign",
    "org.neo4j",
];

/// Whether the text can have anything for [`read`]. A class that only calls a
/// repository names no framework: the repository is in another file.
pub(crate) fn may_have(text: &str) -> bool {
    let calls = data::INHERITED_WRITES.iter().chain(data::INHERITED_READS);
    MARKS.iter().chain(calls).any(|m| text.contains(m))
}

pub(crate) fn read(src: &Source) -> Found {
    if is_test(src) {
        return Found::default();
    }
    let mut reader = Reader::new(src);
    reader.declarations();
    reader.annotated();
    reader.code();
    reader.found
}

/// Whether the file belongs to the tests: it is in a folder for tests, or it is
/// named like a test and uses a test framework. A name alone says nothing, an
/// entity can be called `LabTest`.
fn is_test(src: &Source) -> bool {
    let (folders, file) = src.path.rsplit_once('/').unwrap_or(("", src.path));
    let mut segments = folders.split('/').collect::<Vec<_>>();
    // What follows `src/main` are packages, and a package may be called `test`.
    if let Some(main) = segments.windows(2).position(|w| w[0] == "src" && is_source_set(w[1])) {
        segments.truncate(main);
    }
    let in_tests = segments
        .iter()
        .any(|s| matches!(*s, "test" | "tests" | "Tests" | "testFixtures" | "__tests__") || s.ends_with("Test"));
    let stem = file.split('.').next().unwrap_or(file);
    let named = ["Test", "Tests", "IT", "Spec"].iter().any(|end| stem.ends_with(end));
    let frameworks = ["org.junit", "org.testng", "kotlin.test", "io.kotest", "spock.lang"];
    in_tests || (named && frameworks.iter().any(|f| src.text.contains(f)))
}

/// `main`, and `commonMain` or `jvmMain` of Kotlin's projects for several platforms.
fn is_source_set(folder: &str) -> bool {
    folder == "main" || folder.ends_with("Main")
}

/// The symbol a fact belongs to, and the first and last line of it.
type Spot<'s> = (&'s str, (i64, i64));

/// Where in the code the reader is.
#[derive(Debug, Clone, Copy)]
struct Ctx<'a> {
    /// The id of the symbol the code belongs to.
    owner: &'a str,
    frame: usize,
    class: Option<usize>,
    /// The innermost block, by the id of its node.
    block: usize,
    /// Behind a condition or in a loop: it may not happen.
    conditional: bool,
    /// The router whose routes are registered here, an index into
    /// [`Reader::routers`].
    router: Option<usize>,
    /// In a method annotated with Spring's `@Bean`.
    bean: bool,
    /// In the `migrate` method of a Flyway migration.
    migration: bool,
    /// Written as a statement of its own, not inside another expression.
    is_statement: bool,
}

struct Reader<'a> {
    src: &'a Source<'a>,
    text: &'a str,
    imports: Imports<'a>,
    scope: Scope<'a>,
    classes: Vec<Class<'a>>,
    /// The first class with each name, an index into `classes`.
    class_names: HashMap<&'a str, usize>,
    /// The frame of each class.
    class_frames: Vec<usize>,
    /// The class each declaration is, by the id of its node.
    class_of: HashMap<usize, usize>,
    /// Symbols by name and first line.
    symbols: HashMap<(&'a str, i64), &'a str>,
    /// Symbols by name alone. `None` when several have it.
    named: HashMap<&'a str, Option<&'a str>>,
    /// Functions of the file that extend Ktor's `Route`, and all others.
    route_functions: HashSet<&'a str>,
    functions: HashSet<&'a str>,
    routers: Vec<router::Router>,
    /// Calls that another call has already been read with, by what they start at.
    done: HashSet<usize>,
    uses: Uses,
    found: Found,
}

/// What the imports of the file say it works with.
#[derive(Debug, Default)]
struct Uses {
    spring_router: bool,
    ktor_server: bool,
    spring_client: bool,
    sql: bool,
    jpa: bool,
    jooq: bool,
    exposed: bool,
    /// Neo4j: its driver, Spring Data Neo4j or OGM.
    graph: bool,
}

impl<'a> Reader<'a> {
    fn new(src: &'a Source<'a>) -> Reader<'a> {
        let imports = Imports::of(src.root, src.text);
        let uses = Uses {
            spring_router: imports.uses_any(router::PACKAGES),
            ktor_server: imports.uses_any(ktor::PACKAGES),
            spring_client: clients::uses_fluent_client(&imports),
            sql: imports.uses_any(data::SQL_PACKAGES),
            jpa: imports.uses_any(data::JPA_PACKAGES),
            jooq: imports.uses("org.jooq"),
            exposed: imports.uses(exposed::PACKAGE),
            graph: imports.uses_any(graph::PACKAGES),
        };
        let mut named = HashMap::new();
        for s in src.symbols {
            named
                .entry(s.name.as_str())
                .and_modify(|only| *only = None)
                .or_insert(Some(s.id.as_str()));
        }
        Reader {
            src,
            text: src.text,
            named,
            imports,
            scope: Scope::new(src.text, src.lang == lang::KOTLIN),
            classes: Vec::new(),
            class_names: HashMap::new(),
            class_frames: Vec::new(),
            class_of: HashMap::new(),
            symbols: src
                .symbols
                .iter()
                .map(|s| ((s.name.as_str(), s.start_line), s.id.as_str()))
                .collect(),
            route_functions: HashSet::new(),
            functions: HashSet::new(),
            routers: Vec::new(),
            done: HashSet::new(),
            uses,
            found: Found::default(),
        }
    }

    // -----------------------------------------------------------------------
    // First round: what the file declares
    // -----------------------------------------------------------------------

    fn declarations(&mut self) {
        let mut left: Vec<(Node<'a>, Option<usize>)> = vec![(self.src.root, None)];
        let mut assignments = Vec::new();
        // Annotations the grammar takes for a statement of their own.
        let mut loose: HashMap<usize, Node<'a>> = HashMap::new();
        while let Some((node, outer)) = left.pop() {
            let mut outer = outer;
            let kind = node.kind();
            if syntax::is_class(kind) {
                if let Some(mut class) = syntax::class(node, outer, self.text) {
                    if let Some(before) = loose.remove(&node.id()) {
                        class
                            .annotations
                            .splice(0..0, syntax::loose_annotations(before, self.text));
                    }
                    outer = Some(self.add_class(class));
                }
            } else if kind == "function_declaration" {
                self.add_function(node);
            } else if matches!(kind, "assignment_expression" | "assignment") {
                assignments.push((node, outer));
            }
            let inner = syntax::children(node);
            for pair in inner.windows(2) {
                if pair[0].kind() == "annotated_expression" && syntax::is_class(pair[1].kind()) {
                    loose.insert(pair[1].id(), pair[0]);
                }
            }
            left.extend(inner.into_iter().rev().map(|c| (c, outer)));
        }
        let top: Vec<Field> = syntax::children(self.src.root)
            .into_iter()
            .filter(|n| n.kind() == "property_declaration")
            .filter_map(|n| syntax::property(n, self.text))
            .collect();
        let mut fields: Vec<(usize, Field<'a>)> = top.into_iter().map(|f| (0, f)).collect();
        for (class, frame) in self.classes.iter().zip(&self.class_frames) {
            fields.extend(class.fields.iter().map(|f| (*frame, f.clone())));
        }
        self.declare_fields(&fields);
        // `this.client = builder.baseUrl("http://...").build()` in a constructor.
        for (node, class) in assignments {
            let (Some(name), Some(value)) = (node.child_by_field_name("left"), node.child_by_field_name("right"))
            else {
                continue;
            };
            let frame = class.map_or(0, |c| self.class_frames[c]);
            let Some(base) = self.base_address(value, frame) else {
                continue;
            };
            let name = syntax::slice(name, self.text);
            let name = name.strip_prefix("this.").unwrap_or(name);
            if let Some(var) = self.scope.frames[frame].vars.get_mut(name) {
                var.base = Some(Rc::new(base));
            }
        }
    }

    fn add_class(&mut self, class: Class<'a>) -> usize {
        let index = self.classes.len();
        // The members of a companion are those of the class around it.
        let outer_frame = class.outer.map_or(0, |o| self.class_frames[o]);
        let frame = if class.is_companion && class.outer.is_some() {
            outer_frame
        } else {
            let frame = self.scope.add_frame(outer_frame);
            self.imports.declared.insert(class.name);
            self.scope
                .classes
                .entry(class.name)
                .and_modify(|f| *f = None)
                .or_insert(Some(frame));
            frame
        };
        for p in syntax::constructor_parameters(class.node, self.text) {
            let var = Var {
                ty: p.ty.map_or(String::new(), |t| t.name),
                ..Var::default()
            };
            self.scope.declare(frame, p.name, var);
        }
        self.class_of.insert(class.node.id(), index);
        self.class_names.entry(class.name).or_insert(index);
        self.class_frames.push(frame);
        self.classes.push(class);
        index
    }

    fn add_function(&mut self, node: Node<'a>) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let name = syntax::slice(name, self.text);
        let extends_route = syntax::receiver_type(node, self.text).is_some_and(|t| ktor::is_route(t.simple()));
        if extends_route {
            self.route_functions.insert(name);
        } else {
            self.functions.insert(name);
        }
    }

    /// Reads the fields and the texts in them. A constant may name one that is
    /// written after it, so the texts are read twice.
    fn declare_fields(&mut self, fields: &[(usize, Field<'a>)]) {
        for (frame, field) in fields {
            let mut ty = field.ty.as_ref().map_or(String::new(), |t| t.name.clone());
            if let (true, Some(value)) = (ty.is_empty(), field.value) {
                ty = scope::made_type(value, self.text).unwrap_or_default();
            }
            let setting = field.annotations.iter().find(|a| self.is_spring_value(a));
            let mut values = Vec::new();
            if let Some(text) = setting.and_then(|a| a.arg(&["value"])) {
                values.push(Rc::new(self.scope.eval(text, *frame).with_placeholders()));
            }
            let var = Var {
                ty,
                values,
                ..Var::default()
            };
            self.scope.declare(*frame, field.name, var);
        }
        for round in 0..2 {
            for (frame, field) in fields {
                let Some(node) = field.value.filter(|v| scope::is_stringlike(*v)) else {
                    continue;
                };
                let known = self.scope.frames[*frame].vars.get(field.name);
                let done = known.is_some_and(|v| v.values.iter().any(|v| v.literal()));
                if field.is_computed || (round == 1 && done) {
                    continue;
                }
                let mut value = self.scope.eval(node, *frame);
                value.certain &= field.is_final;
                if !value.has_text() {
                    continue;
                }
                if let Some(var) = self.scope.frames[*frame].vars.get_mut(field.name) {
                    var.values = vec![Rc::new(value)];
                }
            }
        }
        for (frame, field) in fields {
            let Some(base) = field.value.and_then(|v| self.base_address(v, *frame)) else {
                continue;
            };
            if let Some(var) = self.scope.frames[*frame].vars.get_mut(field.name) {
                var.base = Some(Rc::new(base));
            }
        }
    }

    fn is_spring_value(&self, annotation: &Annotation) -> bool {
        let packages = ["org.springframework.beans.factory.annotation"];
        self.imports.from(annotation.name, &packages) == Some("Value")
    }

    // -----------------------------------------------------------------------
    // Classes with annotations
    // -----------------------------------------------------------------------

    fn annotated(&mut self) {
        let classes = std::mem::take(&mut self.classes);
        for (index, class) in classes.iter().enumerate() {
            let at = Place {
                id: self.class_id(class),
                frame: self.class_frames[index],
            };
            self.annotation_routes(class, &at);
            self.entity(class, &at, &classes);
            self.graph_class(class, &at, &classes);
            self.exposed_table(class, &at, &classes);
            self.repository(class, &at);
            self.mapper(class, &at);
            self.listeners(class, &at);
        }
        self.classes = classes;
    }

    fn class_id(&self, class: &Class<'a>) -> &'a str {
        self.symbol(class.name, class.node)
            .unwrap_or_else(|| self.src.owner(class.node))
    }

    /// The symbol a declaration is, by its name and first line.
    fn symbol(&self, name: &'a str, node: Node) -> Option<&'a str> {
        let line = node.start_position().row as i64 + 1;
        self.symbols.get(&(name, line)).copied()
    }

    fn method_id(&self, method: &Method<'a>, at: &Place<'a>) -> &'a str {
        self.symbol(method.name, method.node).unwrap_or(at.id)
    }

    // -----------------------------------------------------------------------
    // Second round: the code
    // -----------------------------------------------------------------------

    fn code(&mut self) {
        let file = Ctx {
            owner: self.src.symbols.first().map_or("", |s| s.id.as_str()),
            frame: 0,
            class: None,
            block: 0,
            conditional: false,
            router: None,
            bean: false,
            migration: false,
            is_statement: false,
        };
        let mut left = vec![(self.src.root, file)];
        while let Some((node, ctx)) = left.pop() {
            self.visit(node, ctx, &mut left);
        }
    }

    fn visit(&mut self, node: Node<'a>, ctx: Ctx<'a>, left: &mut Vec<(Node<'a>, Ctx<'a>)>) {
        let (at, mut ctx) = (ctx, ctx);
        let kind = node.kind();
        ctx.is_statement = matches!(kind, "block" | "lambda_literal" | "function_body" | "statements");
        match kind {
            // Read with what they belong to.
            "modifiers"
            | "import_declaration"
            | "import"
            | "package_declaration"
            | "package_header"
            | "string_content"
            | "string_fragment" => return,
            "method_invocation" | "call_expression" => return self.calls(node, at, left),
            "object_creation_expression" => self.creation(node, &ctx),
            "binary_expression" if self.uses.ktor_server => {
                if let Some(block) = self.typed_route(node, &ctx) {
                    ctx.router = None;
                    return left.push((block, ctx));
                }
            }
            "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration"
            | "function_declaration"
            | "secondary_constructor" => ctx = self.function(node, ctx),
            "local_variable_declaration" => self.java_locals(node, &ctx),
            "resource" => self.java_local(node, node, &ctx),
            "property_declaration" => ctx = self.kotlin_property(node, ctx),
            "assignment_expression" | "assignment" => self.assignment(node, &ctx),
            "block" | "lambda_literal" | "function_body" => ctx.block = node.id(),
            "lambda_expression"
            | "if_expression"
            | "if_statement"
            | "switch_expression"
            | "switch_statement"
            | "when_expression"
            | "for_statement"
            | "enhanced_for_statement"
            | "while_statement"
            | "do_statement"
            | "do_while_statement"
            | "ternary_expression"
            | "catch_clause"
            | "catch_block" => {
                ctx.block = node.id();
                ctx.conditional = true;
            }
            _ if syntax::is_class(kind) => {
                if let Some(&class) = self.class_of.get(&node.id()) {
                    ctx = Ctx {
                        owner: self.class_id(&self.classes[class]),
                        frame: self.class_frames[class],
                        class: Some(class),
                        block: node.id(),
                        conditional: false,
                        router: None,
                        bean: false,
                        migration: false,
                        is_statement: false,
                    };
                }
            }
            _ => {}
        }
        left.extend(syntax::children(node).into_iter().rev().map(|c| (c, ctx)));
    }

    /// Enters a method: its parameters are names of their own.
    fn function(&mut self, node: Node<'a>, ctx: Ctx<'a>) -> Ctx<'a> {
        let frame = self.scope.add_frame(ctx.frame);
        for p in syntax::parameters(node, self.text) {
            let var = Var {
                ty: p.ty.map_or(String::new(), |t| t.name),
                block: node.id(),
                ..Var::default()
            };
            self.scope.declare(frame, p.name, var);
        }
        let name = node
            .child_by_field_name("name")
            .map_or("", |n| syntax::slice(n, self.text));
        let bean = syntax::annotations(node, self.text)
            .iter()
            .any(|a| self.imports.from(a.name, &["org.springframework.context.annotation"]) == Some("Bean"));
        Ctx {
            owner: self.symbol(name, node).unwrap_or(ctx.owner),
            frame,
            block: node.id(),
            conditional: false,
            router: self.route_function(node),
            bean,
            migration: name == "migrate" && ctx.class.is_some_and(|c| self.is_migration(&self.classes[c])),
            ..ctx
        }
    }

    fn java_locals(&mut self, node: Node<'a>, ctx: &Ctx<'a>) {
        for declarator in syntax::children(node) {
            if declarator.kind() == "variable_declarator" {
                self.java_local(node, declarator, ctx);
            }
        }
    }

    /// `String sql = "..."`, and the resource of a `try`.
    fn java_local(&mut self, declaration: Node<'a>, declarator: Node<'a>, ctx: &Ctx<'a>) {
        let Some(name) = declarator.child_by_field_name("name") else {
            return;
        };
        let ty = declaration
            .child_by_field_name("type")
            .and_then(|t| syntax::type_of(t, self.text))
            .map(|t| t.name)
            .filter(|t| t != "var");
        let value = declarator.child_by_field_name("value");
        self.local(syntax::slice(name, self.text), ty, value, ctx);
    }

    /// A property of Kotlin: a field was read before, a local one is new here.
    fn kotlin_property(&mut self, node: Node<'a>, ctx: Ctx<'a>) -> Ctx<'a> {
        let Some(field) = syntax::property(node, self.text) else {
            return ctx;
        };
        let in_class = ctx.class.is_some_and(|c| self.class_frames[c] == ctx.frame);
        if ctx.frame != 0 && !in_class {
            self.local(field.name, field.ty.map(|t| t.name), field.value, &ctx);
            return ctx;
        }
        Ctx {
            owner: self.symbol(field.name, node).unwrap_or(ctx.owner),
            ..ctx
        }
    }

    fn local(&mut self, name: &'a str, ty: Option<String>, value: Option<Node<'a>>, ctx: &Ctx<'a>) {
        let ty = ty
            .or_else(|| value.and_then(|v| scope::made_type(v, self.text)))
            .unwrap_or_default();
        let mut var = Var {
            block: ctx.block,
            ..Var::default()
        };
        if let Some(value) = value {
            var.base = self.base_address(value, ctx.frame).map(Rc::new);
            let makes_text = matches!(
                syntax::last_segment(&ty),
                "StringBuilder" | "StringBuffer" | "URI" | "String" | "CharSequence"
            );
            let is_null = matches!(syntax::slice(value, self.text), "null");
            if !is_null && (makes_text || scope::is_stringlike(value)) {
                let mut texts = self.scope.texts(value, ctx.frame);
                if let [_] = texts.as_slice() {
                    texts = vec![self.address(value, ctx.frame)];
                }
                let known = |text: Value| if text.has_text() { text } else { hole(name) };
                var.values = texts.into_iter().map(|t| Rc::new(known(t))).collect();
            }
        }
        var.ty = ty;
        self.scope.declare(ctx.frame, name, var);
    }

    fn assignment(&mut self, node: Node<'a>, ctx: &Ctx<'a>) {
        let (Some(to), Some(value)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            return;
        };
        let operator = node
            .child_by_field_name("operator")
            .map_or("=", |o| syntax::slice(o, self.text));
        if !matches!(operator, "=" | "+=") {
            return;
        }
        let text = scope::is_stringlike(value).then(|| self.address(value, ctx.frame));
        let text = text.filter(Value::has_text);
        self.scope.assign(
            syntax::slice(to, self.text),
            ctx.frame,
            ctx.block,
            text,
            operator == "+=",
        );
    }

    /// Reads a chain of calls, and puts its arguments on the list of what is
    /// still to be read.
    fn calls(&mut self, node: Node<'a>, ctx: Ctx<'a>, left: &mut Vec<(Node<'a>, Ctx<'a>)>) {
        let chain = syntax::chain(node, self.text);
        let mut inner = Vec::new();
        self.fluent_request(&chain, &ctx);
        self.built_text(&chain, &ctx);
        for (i, link) in chain.links.iter().enumerate() {
            if !link.is_call {
                continue;
            }
            let call = Call { chain: &chain, at: i };
            let inside = self.route_call(&call, &ctx);
            self.client_call(&call, &ctx);
            self.data_call(&call, &ctx);
            self.queue_call(&call, &ctx);
            let blocks = link.args.iter().map(|a| a.value).chain(link.lambda);
            inner.extend(blocks.map(|b| (b, inside)));
        }
        left.extend(inner.into_iter().rev());
        // What the chain starts with runs first.
        left.extend(chain.root.filter(|r| r.id() != node.id()).map(|r| (r, ctx)));
    }

    /// `builder.append("... ")`: the text in the variable grows.
    fn built_text(&mut self, chain: &Chain<'a>, ctx: &Ctx<'a>) {
        let Some(name) = chain.links.first().filter(|l| !l.is_call && chain.root.is_none()) else {
            return;
        };
        let name = name.name;
        let is_builder = self
            .scope
            .type_of(name, ctx.frame)
            .is_some_and(|t| matches!(t, "StringBuilder" | "StringBuffer"));
        if !is_builder {
            return;
        }
        for link in chain.links.iter().filter(|l| l.name == "append") {
            let Some(arg) = link.arg(0, &[]) else { continue };
            let text = self.scope.eval(arg, ctx.frame);
            self.scope.assign(name, ctx.frame, ctx.block, Some(text), true);
        }
    }

    // -----------------------------------------------------------------------
    // Results
    // -----------------------------------------------------------------------

    /// Adds a fact. `target` is "" when it is about no other symbol.
    fn fact(&mut self, at: Spot, kind: &str, key: &str, detail: &str, sure: bool, target: &str) {
        let (owner, lines) = at;
        let fact = crate::facts::fact_site(self.src.path, owner, kind, key, detail, lines, sure);
        self.found.facts.push(fact_about(target, fact));
    }

    fn site(&mut self, owner: &str, lines: (i64, i64), source: SchemaSource, certain: bool, op: SchemaOp) {
        let seq = self.found.schema.len() as i64;
        let site = schema_site(self.src.path, owner, lines, seq, source, certain, op);
        self.found.schema.push(site);
    }

    /// The text of an argument of an annotation, with Spring's placeholders as holes.
    fn annotation_text(&self, node: Node<'a>, frame: usize) -> Value {
        self.scope.eval(node, frame).with_placeholders()
    }

    /// The class behind a variable when its type is written, else the variable.
    fn type_or_name(&self, name: &str, frame: usize) -> String {
        self.scope.type_of(name, frame).unwrap_or(name).to_string()
    }

    /// The type of what a call is made on, when it is written in this file.
    fn receiver_type(&self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Option<String> {
        let links = &call.chain.links[..call.at];
        match (call.chain.root, links) {
            (Some(root), []) => scope::made_type(root, self.text),
            (None, [only]) if !only.is_call => self.scope.type_of(only.name, ctx.frame).map(str::to_string),
            // Kotlin's `JdbcTemplate(source).query(...)`.
            (None, [only]) if self.scope.kotlin && only.name.starts_with(char::is_uppercase) => {
                Some(only.name.to_string())
            }
            _ => None,
        }
    }
}

/// A text that is not known, called by the name of its variable.
fn hole(name: &str) -> Value {
    Value {
        pieces: vec![crate::facts::Piece::Hole(name.to_string())],
        certain: true,
        lines: (0, 0),
    }
}

/// The symbol and the names of a class.
struct Place<'a> {
    id: &'a str,
    frame: usize,
}

/// One call in its chain.
struct Call<'a, 'c> {
    chain: &'c Chain<'a>,
    at: usize,
}

impl<'a, 'c> Call<'a, 'c> {
    fn link(&self) -> &'c syntax::Link<'a> {
        &self.chain.links[self.at]
    }

    /// The step before this one.
    fn before(&self) -> Option<&'c syntax::Link<'a>> {
        self.chain.links[..self.at].last()
    }

    /// Nothing is written before the name.
    fn is_bare(&self) -> bool {
        self.at == 0 && self.chain.root.is_none()
    }
}

/// The name Spring's naming rule gives a class or field: `firstName` becomes
/// `first_name`. An underscore stands only between a small letter or a digit and
/// a capital that begins a word, so `petID` becomes `petid`.
fn spring_name(name: &str) -> String {
    let chars: Vec<char> = name.chars().map(|c| if c == '.' { '_' } else { c }).collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        let starts_word = i > 0
            && c.is_uppercase()
            && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit())
            && chars.get(i + 1).is_some_and(|n| n.is_lowercase() || n.is_ascii_digit());
        if starts_word {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_rule_for_names() {
        for (name, want) in [
            ("OrderItem", "order_item"),
            ("firstName", "first_name"),
            ("petID", "petid"),
            ("URLShortener", "urlshortener"),
            ("a.b", "a_b"),
            ("x", "x"),
            ("", ""),
        ] {
            assert_eq!(spring_name(name), want);
        }
    }
}
