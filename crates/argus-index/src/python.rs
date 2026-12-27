//! Python extraction: symbols, call sites, import sites and fact sites.

mod constants;
mod django;
pub(crate) mod fixtures;
mod given;
mod lazy;
mod objects;
mod requests;
mod routers;
mod schema;
mod scope;
mod sql;
mod strings;
mod values;

use crate::facts::{self, fact_about, fact_site, Piece, UrlShape};
use crate::names::{self, Ask, Use};
use crate::prose::Doc;
use crate::run::{who_runs, By};
use crate::stacks::is_called_to_run;
use crate::{cap_body, is_of_tests, unique_ids};
use anyhow::{Context, Result};
use argus_core::{
    fact, file_id, kind, lang, property, stable_id, symbol_id, CallSite, FileRec, ImportSite, ParsedFile, SymbolRec,
};
use given::Given;
use requests::Requests;
use routers::Routers;
use scope::{bindings_of, is_builtin, method_names, Bindings};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use strings::{dotted, text_of};
use tree_sitter::{Node, Parser};
use values::Values;

/// Deepest syntax nesting that is followed. Real code stays far below it; the
/// limit keeps a generated file from overflowing the stack.
const MAX_DEPTH: usize = 400;

struct Ctx<'a> {
    src: &'a [u8],
    path: &'a str,
    service: &'a str,
    file_is_test: bool,
    /// Names bound at module level, and the string constants among them.
    module: Bindings<'static>,
    /// Its routers, and which of them is put into which.
    routers: Routers,
    /// Variables bound to an HTTP session or client.
    http_clients: HashSet<String>,
    /// What the file knows of the addresses of requests.
    requests: Requests,
    /// Calls that are a decorator expression, by node id.
    decorator_calls: HashSet<usize>,
    /// Those of them that are read as a route, by the id of their call site.
    route_calls: HashSet<String>,
    /// Strings already searched for SQL (as part of a larger expression, or a
    /// docstring), by node id.
    sql_seen: HashSet<usize>,
    /// Strings that something in this file runs as SQL, by node id.
    running: HashMap<usize, By>,
    /// Strings that something in this file runs as Cypher, by node id: found
    /// once a string of Cypher needs it ([`sql::cypher_runner`]).
    cypher_running: OnceCell<HashMap<usize, By>>,
    /// Whether the file imports a package that sends SQL to a database.
    imports_database: bool,
    /// Whether the file imports a package that sends Cypher to a graph database.
    imports_graph: bool,
    /// What the names of the file are given, once somebody has asked for one.
    given: Option<Given>,
    /// Nodes that may still be read to find the classes of objects.
    nodes_left: usize,
    /// Variables that were asked for a row that is changed, with their function.
    changed_rows: HashSet<(usize, String)>,
    /// The names that can stand for a function or a class.
    values: Values,
    /// The variables at the top of the file that have a symbol, by the nodes of their names.
    constants: HashSet<usize>,
    /// Names whose meaning depends on where they are written.
    asks: Vec<Ask>,
    /// Definitions by node id -> the symbol recorded for each.
    defined: HashMap<usize, String>,
    depth: usize,
    out: ParsedFile,
}

/// Where the visitor is: which symbol owns what it finds, and which names are variables.
#[derive(Clone, Copy)]
struct Scope<'s> {
    /// Qualified name that definitions found here are prefixed with.
    qn: &'s str,
    /// Symbol that facts found here belong to: the innermost enclosing
    /// function, method or class, or the module.
    owner_id: &'s str,
    /// Symbol that calls found here belong to. Differs from `owner_id` only
    /// inside a decorator: the enclosing scope makes that call, while what the
    /// decorator says is about the symbol it decorates.
    caller_id: &'s str,
    /// Symbol that uses the names found here. Differs from `owner_id` only in the value of a
    /// constant: what else is found there is about the module.
    user_id: &'s str,
    /// Directly in a class body (not inside one of its methods).
    in_class: bool,
    /// Name of that class; "" elsewhere.
    class_name: &'s str,
    /// The class around that class (Django's `class Meta`).
    outer_class_id: Option<&'s str>,
    /// Methods of the nearest enclosing class, for `self.method` references.
    methods: Option<&'s HashSet<String>>,
    /// Names bound by the enclosing functions; `None` outside any function.
    locals: Option<&'s Bindings<'s>>,
}

fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    n.utf8_text(src).unwrap_or("")
}

/// First and last line of a node, 1-based.
fn lines(n: Node) -> (i64, i64) {
    (n.start_position().row as i64 + 1, n.end_position().row as i64 + 1)
}

fn module_name(path: &str) -> String {
    let p = path.trim_end_matches(".py").trim_end_matches("/__init__");
    p.replace('/', ".")
}

/// `test_*.py`, `*_test.py`, what pytest reads for them, or anything under a folder for tests.
fn is_test_file(path: &str) -> bool {
    let (folders, base) = path.rsplit_once('/').unwrap_or(("", path));
    let is_named_so = base.starts_with("test_") || base.ends_with("_test.py") || base == "conftest.py";
    is_named_so || is_of_tests(folders.split('/'))
}

/// Parse one Python file into symbols, call sites, import sites and fact sites.
pub fn parse_python(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile> {
    let path = rel_path;
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
    let tree = crate::within::parse(&mut parser, src).context("tree-sitter parse failed")?;
    let root = tree.root_node();
    let file_is_test = is_test_file(path);
    let given = names::python::given_once(root, src);
    // Nobody looks for what a file of tests has.
    let of_program = if file_is_test { &[][..] } else { &given };
    let constants = constants::of_file(of_program, src);
    let mut ctx = Ctx {
        src,
        path,
        service,
        file_is_test,
        module: bindings_of(root, src, None),
        routers: Routers::default(),
        http_clients: HashSet::new(),
        requests: Requests::default(),
        decorator_calls: HashSet::new(),
        route_calls: HashSet::new(),
        sql_seen: HashSet::new(),
        running: who_runs(root, src, &is_called_to_run),
        cypher_running: OnceCell::new(),
        imports_database: false,
        imports_graph: false,
        given: None,
        nodes_left: objects::MOST_NODES,
        changed_rows: HashSet::new(),
        values: Values::default(),
        constants: constants.iter().map(|name| name.id()).collect(),
        asks: Vec::new(),
        defined: HashMap::new(),
        depth: 0,
        out: ParsedFile::default(),
    };
    let clients = ctx.prescan(root);
    requests::read(&given, &clients, &mut ctx);
    ctx.values
        .learn_constants(constants.iter().map(|name| text(*name, src)));
    ctx.out.file = Some(FileRec {
        id: file_id(path),
        path: path.to_string(),
        service: service.to_string(),
        lang: lang::PYTHON.into(),
        content_hash: hash.to_string(),
    });
    let module = module_name(path);
    let module_id = symbol_id(path, &module, kind::MODULE);
    ctx.out.symbols.push(SymbolRec {
        id: module_id.clone(),
        name: module.rsplit('.').next().unwrap_or(&module).to_string(),
        qualified_name: module.clone(),
        kind: kind::MODULE.into(),
        signature: String::new(),
        doc: docstring(root, src).line,
        prose: String::new(),
        body: String::new(),
        file_path: path.to_string(),
        service: service.to_string(),
        start_line: 1,
        end_line: root.end_position().row as i64 + 1,
        is_test: ctx.file_is_test,
    });
    let scope = Scope {
        qn: &module,
        owner_id: &module_id,
        caller_id: &module_id,
        user_id: &module_id,
        in_class: false,
        class_name: "",
        outer_class_id: None,
        methods: None,
        locals: None,
    };
    visit(root, &mut ctx, &scope);
    // `@router.post("/orders")` calls no method `post` that some class here has.
    let route_calls = std::mem::take(&mut ctx.route_calls);
    ctx.out.calls.retain(|call| !route_calls.contains(&call.id));
    routers::tell_prefixes(&module_id, &mut ctx);
    requests::tell_others(&module_id, &mut ctx);
    django::read(root, &module_id, &mut ctx);
    ctx.out.schema = schema::read(root, &ctx);
    ctx.defined.insert(root.id(), module_id.clone());
    let constants = std::mem::take(&mut ctx.constants);
    let meanings = names::python::meanings(root, src, &ctx.asks, constants, &ctx.out.imports, file_is_test);
    let types = meanings.type_facts(path, &ctx.asks, &ctx.defined);
    let type_uses = meanings.type_uses(path, &module_id, &ctx.defined);
    let lazy = lazy::exports(root, &mut ctx);
    let at_top = meanings.top_facts(path, &module_id, &ctx.out.imports, &lazy);
    names::tell(path, ctx.asks, &meanings, &ctx.defined, &mut ctx.out);
    crate::members::add(&mut ctx.out, path, lang::PYTHON, root, src);
    crate::kept::add(&mut ctx.out, path, lang::PYTHON, root, src, false);
    ctx.out.facts.extend(types);
    ctx.out.facts.extend(type_uses);
    ctx.out.facts.extend(at_top);
    unique_ids(&mut ctx.out);
    Ok(ctx.out)
}

fn docstring(body: Node, src: &[u8]) -> Doc {
    let mut c = body.walk();
    let first = body.named_children(&mut c).find(|n| n.kind() != "comment");
    if let Some(stmt) = first {
        if stmt.kind() == "expression_statement" {
            if let Some(s) = stmt.named_child(0) {
                if s.kind() == "string" {
                    let t = text(s, src).trim_matches(|ch| ch == '"' || ch == '\'');
                    let line = t.trim().lines().next().unwrap_or("").trim();
                    return Doc::new(line.chars().take(200).collect(), t.lines());
                }
            }
        }
    }
    Doc::default()
}

fn visit(node: Node, ctx: &mut Ctx, scope: &Scope) {
    if ctx.depth >= MAX_DEPTH {
        return;
    }
    ctx.depth += 1;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        values::note(child, node, ctx, scope);
        match child.kind() {
            "decorated_definition" => {
                // Decorator expressions are calls made by the enclosing scope.
                let mut c2 = child.walk();
                let decorators: Vec<Node> = child
                    .named_children(&mut c2)
                    .filter(|d| d.kind() == "decorator")
                    .collect();
                let def = child.child_by_field_name("definition");
                // What a decorator says (a route, a task name, a dependency) is
                // about the symbol it decorates, whose lines include it.
                let decorated = def.and_then(|d| symbol_key(d, ctx, scope)).map(|k| k.id);
                let decorated = decorated.as_deref().unwrap_or(scope.owner_id);
                let inside = Scope {
                    owner_id: decorated,
                    user_id: decorated,
                    ..*scope
                };
                for d in &decorators {
                    if let Some(call) = decorator_expr(*d).filter(|e| e.kind() == "call") {
                        ctx.decorator_calls.insert(call.id());
                    }
                    visit(*d, ctx, &inside);
                }
                if let Some(id) = def.and_then(|d| define(d, child, ctx, scope)) {
                    for d in &decorators {
                        decorator_facts(*d, ctx, scope, &id);
                    }
                }
            }
            "function_definition" | "class_definition" => {
                define(child, child, ctx, scope);
            }
            "call" => {
                record_call(child, ctx, scope.caller_id);
                call_facts(child, ctx, scope);
                let is_about_routers = routers::is_about_routers(child, ctx.src)
                    || ctx.routers.makes_one(child, ctx.src)
                    || ctx.routers.is_given_one(child, ctx.src);
                if is_about_routers {
                    routers::call_facts(child, ctx, scope);
                }
                if sql::is_format(child, ctx.src) {
                    sql::text_facts(child, ctx, scope);
                }
                visit(child, ctx, scope);
            }
            "import_statement" => record_import(child, ctx),
            "import_from_statement" => record_import_from(child, ctx),
            "expression_statement" => {
                sql::skip_docstring(child, ctx);
                routers::list_facts(child, ctx, scope);
                if scope.in_class {
                    model_table(child, ctx, scope);
                    django::class_facts(child, ctx, scope.owner_id);
                }
                visit(child, ctx, scope);
            }
            "assignment" | "augmented_assignment" => {
                objects::field_facts(child, ctx, scope);
                // What makes the value of a constant is its own, as the body of a function is.
                let constant = constants::define(child, ctx, scope);
                let inside = Scope {
                    caller_id: constant.as_deref().unwrap_or(scope.caller_id),
                    user_id: constant.as_deref().unwrap_or(scope.user_id),
                    ..*scope
                };
                visit(child, ctx, &inside);
            }
            "string" | "concatenated_string" | "binary_operator" => {
                sql::text_facts(child, ctx, scope);
                // Interpolations can hold calls.
                visit(child, ctx, scope);
            }
            "type" => ctx.in_type(|ctx| visit(child, ctx, scope)),
            // The bases of a class.
            "argument_list" if node.kind() == "class_definition" => ctx.in_type(|ctx| visit(child, ctx, scope)),
            _ => visit(child, ctx, scope),
        }
    }
    ctx.depth -= 1;
}

/// Identity of the symbol a definition creates.
struct SymbolKey {
    name: String,
    kind: &'static str,
    qn: String,
    id: String,
}

fn symbol_key(def: Node, ctx: &Ctx, scope: &Scope) -> Option<SymbolKey> {
    let name = text(def.child_by_field_name("name")?, ctx.src).to_string();
    let kind = if def.kind() == "class_definition" {
        kind::CLASS
    } else if scope.in_class {
        kind::METHOD
    } else {
        kind::FUNCTION
    };
    let qn = format!("{}.{name}", scope.qn);
    let id = symbol_id(ctx.path, &qn, kind);
    Some(SymbolKey { name, kind, qn, id })
}

/// Records the symbol for a function or class and visits its inside. `outer` is
/// the definition with its decorators. Returns the symbol id.
fn define(def: Node, outer: Node, ctx: &mut Ctx, scope: &Scope) -> Option<String> {
    let SymbolKey { name, kind, qn, id } = symbol_key(def, ctx, scope)?;
    let is_class = kind == kind::CLASS;
    ctx.defined.insert(def.id(), id.clone());
    let body = def.child_by_field_name("body");
    let sig_end = body.map(|b| b.start_byte()).unwrap_or(def.end_byte());
    let mut c = outer.walk();
    let mark = outer
        .named_children(&mut c)
        .filter(|d| d.kind() == "decorator" && !is_class)
        .find_map(|d| property::mark(text(decorator_expr(d)?, ctx.src)));
    let signature: String = (mark.unwrap_or_default().to_string()
        + &String::from_utf8_lossy(&ctx.src[def.start_byte()..sig_end]))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(':')
        .chars()
        .take(240)
        .collect();
    let doc = body.map(|b| docstring(b, ctx.src)).unwrap_or_default();
    ctx.out.symbols.push(SymbolRec {
        id: id.clone(),
        name: name.clone(),
        qualified_name: qn.clone(),
        kind: kind.into(),
        signature,
        doc: doc.line,
        prose: doc.prose,
        body: cap_body(&ctx.src[outer.start_byte()..outer.end_byte()]),
        file_path: ctx.path.to_string(),
        service: ctx.service.to_string(),
        start_line: outer.start_position().row as i64 + 1,
        end_line: outer.end_position().row as i64 + 1,
        is_test: ctx.file_is_test || name.starts_with("test_") || (is_class && name.starts_with("Test")),
    });
    // Base classes and default arguments are evaluated in the outer scope,
    // but for the call graph we attribute everything inside to this symbol.
    if is_class {
        inherits(def, ctx, &id);
        let methods = method_names(def, ctx.src);
        let inner = Scope {
            qn: &qn,
            owner_id: &id,
            caller_id: &id,
            user_id: &id,
            in_class: true,
            class_name: &name,
            outer_class_id: scope.in_class.then_some(scope.owner_id),
            methods: Some(&methods),
            locals: scope.locals,
        };
        visit(def, ctx, &inner);
    } else {
        fixtures::facts(def, outer, ctx, &id);
        let locals = bindings_of(def, ctx.src, scope.locals);
        let inner = Scope {
            qn: &qn,
            owner_id: &id,
            caller_id: &id,
            user_id: &id,
            in_class: false,
            class_name: "",
            outer_class_id: None,
            methods: scope.methods,
            locals: Some(&locals),
        };
        visit(def, ctx, &inner);
    }
    Some(id)
}

/// The id of a call site, of which a line can have several.
fn call_id(call: Node, path: &str, caller_id: &str, name: &str) -> String {
    let start = call.start_position();
    let (line, column) = (start.row + 1, start.column);
    stable_id(&["call", path, caller_id, name, &line.to_string(), &column.to_string()])
}

fn record_call(call: Node, ctx: &mut Ctx, owner_id: &str) {
    let Some(f) = call.child_by_field_name("function") else {
        return;
    };
    let (name, receiver) = match f.kind() {
        "identifier" => (text(f, ctx.src).to_string(), String::new()),
        "attribute" => {
            let attr = f
                .child_by_field_name("attribute")
                .map(|a| text(a, ctx.src))
                .unwrap_or("");
            let obj = f.child_by_field_name("object").map(|o| text(o, ctx.src)).unwrap_or("");
            let recv = if obj == "self" || obj == "cls" {
                "self".to_string()
            } else {
                obj.chars().take(80).collect()
            };
            (attr.to_string(), recv)
        }
        _ => return,
    };
    if name.is_empty() {
        return;
    }
    let line = lines(call).0;
    ctx.ask(f, owner_id, line);
    ctx.out.calls.push(CallSite {
        id: call_id(call, ctx.path, owner_id, &name),
        caller_id: owner_id.to_string(),
        file_path: ctx.path.to_string(),
        name,
        receiver,
        line,
    });
}

fn push_import(ctx: &mut Ctx, module: &str, name: &str, alias: &str) {
    ctx.out.imports.push(ImportSite {
        id: stable_id(&["import", ctx.path, module, name, alias]),
        file_path: ctx.path.to_string(),
        module: module.to_string(),
        name: name.to_string(),
        alias: alias.to_string(),
    });
}

fn record_import(node: Node, ctx: &mut Ctx) {
    let mut c = node.walk();
    for n in node.children_by_field_name("name", &mut c) {
        match n.kind() {
            "dotted_name" => {
                let m = text(n, ctx.src).to_string();
                // `import a.b` binds `a`, but calls are written `a.b.f()`.
                push_import(ctx, &m, "", &m);
            }
            "aliased_import" => {
                let m = n
                    .child_by_field_name("name")
                    .map(|x| text(x, ctx.src))
                    .unwrap_or("")
                    .to_string();
                let a = n
                    .child_by_field_name("alias")
                    .map(|x| text(x, ctx.src))
                    .unwrap_or("")
                    .to_string();
                push_import(ctx, &m, "", &a);
            }
            _ => {}
        }
    }
}

fn record_import_from(node: Node, ctx: &mut Ctx) {
    let module = node
        .child_by_field_name("module_name")
        .map(|m| text(m, ctx.src))
        .unwrap_or("")
        .to_string();
    let mut c = node.walk();
    for n in node.children_by_field_name("name", &mut c) {
        match n.kind() {
            "dotted_name" => {
                let name = text(n, ctx.src).to_string();
                push_import(ctx, &module, &name, &name);
            }
            "aliased_import" => {
                let name = n
                    .child_by_field_name("name")
                    .map(|x| text(x, ctx.src))
                    .unwrap_or("")
                    .to_string();
                let a = n
                    .child_by_field_name("alias")
                    .map(|x| text(x, ctx.src))
                    .unwrap_or("")
                    .to_string();
                push_import(ctx, &module, &name, &a);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Facts
// ---------------------------------------------------------------------------

/// Arguments of a call.
struct Args<'t, 's> {
    positional: Vec<Node<'t>>,
    keyword: Vec<(&'s str, Node<'t>)>,
}

impl<'t, 's> Args<'t, 's> {
    fn of(call: Node<'t>, src: &'s [u8]) -> Self {
        let mut args = Args {
            positional: Vec::new(),
            keyword: Vec::new(),
        };
        // `f(x for x in xs)` has a generator in place of the argument list.
        let Some(list) = call
            .child_by_field_name("arguments")
            .filter(|l| l.kind() == "argument_list")
        else {
            return args;
        };
        let mut c = list.walk();
        for n in list.named_children(&mut c) {
            match n.kind() {
                "comment" | "list_splat" | "dictionary_splat" => {}
                "keyword_argument" => {
                    if let (Some(k), Some(v)) = (n.child_by_field_name("name"), n.child_by_field_name("value")) {
                        args.keyword.push((text(k, src), v));
                    }
                }
                _ => args.positional.push(n),
            }
        }
        args
    }

    fn keyword(&self, name: &str) -> Option<Node<'t>> {
        self.keyword.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
    }

    /// The argument passed by keyword `name` or at position `pos`.
    fn get(&self, pos: usize, name: &str) -> Option<Node<'t>> {
        self.keyword(name).or_else(|| self.positional.get(pos).copied())
    }

    fn values(&self) -> impl Iterator<Item = Node<'t>> + '_ {
        self.positional
            .iter()
            .copied()
            .chain(self.keyword.iter().map(|(_, v)| *v))
    }
}

fn is_http_verb(word: &str) -> bool {
    ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
        .iter()
        .any(|v| word.eq_ignore_ascii_case(v))
}

/// The expression after `@`.
fn decorator_expr(decorator: Node) -> Option<Node> {
    let mut c = decorator.walk();
    let expr = decorator.named_children(&mut c).find(|n| n.kind() != "comment");
    expr
}

/// The name that an expression starts with: `load` in `load()`, `util` in
/// `util.slug()`, in `util.Repo().save()` and in `util.repos["a"].save()`.
fn first_name(expr: Node) -> Option<Node> {
    first_in(expr).map(|(name, _)| name)
}

/// [`first_name`], and whether it is called itself there.
fn first_in(expr: Node) -> Option<(Node, bool)> {
    let mut root = expr;
    let mut called = false;
    while let Some(inner) = match root.kind() {
        "attribute" => root.child_by_field_name("object"),
        "call" => root.child_by_field_name("function"),
        "subscript" => root.child_by_field_name("value"),
        _ => None,
    } {
        called = root.kind() == "call";
        root = inner;
    }
    (root.kind() == "identifier").then_some((root, called))
}

impl Ctx<'_> {
    /// Asks what the name in front of the call of `callee` means there. `owner`
    /// and `line` are those of the call.
    fn ask(&mut self, callee: Node, owner: &str, line: i64) {
        if let Some((name, called)) = first_in(callee) {
            let used = if name == callee {
                Use::Called
            } else {
                Use::Receiver { typed: !called }
            };
            self.asks.push(Ask::new(name, self.src, owner, line, used));
        }
    }

    /// Says that `owner` names what is `written` at `node` without calling it,
    /// when that can be a symbol: what the scopes around it bind the name to is
    /// known when the whole file has been read. `as_what` is the kind of the fact and
    /// its detail.
    fn mention(&mut self, node: Node, written: &str, as_what: (&str, &str), owner: &str, at: (i64, i64)) {
        if let Some(name) = first_name(node) {
            let (kind, detail) = as_what;
            let said = fact_site(self.path, owner, kind, written, detail, at, true);
            let place = self.out.facts.len();
            let used = Use::Mentioned { said, place };
            self.asks.push(Ask::new(name, self.src, owner, at.0, used));
        }
    }

    fn fact(&mut self, symbol_id: &str, kind: &str, key: &str, detail: &str, at: (i64, i64), literal: bool) {
        if key.is_empty() {
            return;
        }
        self.out
            .facts
            .push(fact_site(self.path, symbol_id, kind, key, detail, at, literal));
    }

    /// The string a variable was assigned, when it was assigned once in the
    /// nearest scope that binds it.
    fn const_pieces<'b>(&'b self, name: &str, locals: Option<&'b Bindings<'b>>) -> Option<&'b Vec<Piece>> {
        match locals {
            Some(l) if l.holds(name) => l.string(name),
            _ => self.module.string(name),
        }
    }

    fn const_text(&self, name: &str, locals: Option<&Bindings>) -> Option<String> {
        self.const_pieces(name, locals).and_then(|p| facts::plain_text(p))
    }

    /// Pieces as one key. A hole that is a constant of this file is filled in;
    /// any other hole stays as `${expr}`.
    fn render(&self, pieces: &[Piece], locals: Option<&Bindings>) -> String {
        let mut out = String::new();
        for p in pieces {
            match p {
                Piece::Text(t) => out.push_str(t),
                Piece::Hole(e) => match self.const_text(e, locals) {
                    Some(value) => out.push_str(&value),
                    None => out.push_str(&facts::template_key(std::slice::from_ref(p))),
                },
            }
        }
        out
    }

    /// A name written at `node` (route, URL, queue, table) as `(key, literal)`.
    /// A variable assigned once to a string is read through, and is not literal.
    /// `None` when the expression is not a string this file spells out.
    fn key_of(&self, node: Node, locals: Option<&Bindings>) -> Option<(String, bool)> {
        if let Some(t) = text_of(node, self.src) {
            return Some((self.render(&t.pieces, locals), t.plain));
        }
        if node.kind() == "identifier" {
            let pieces = self.const_pieces(text(node, self.src), locals)?;
            return Some((self.render(pieces, locals), false));
        }
        None
    }

    /// Finds routers and HTTP client variables anywhere in the file, and returns the latter
    /// with what they are given.
    fn prescan<'t>(&mut self, root: Node<'t>) -> Vec<(Node<'t>, Node<'t>)> {
        let mut clients = Vec::new();
        let (mut of_routers, mut routes, mut aliases, mut is_web) = (Vec::new(), Vec::new(), Vec::new(), false);
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            self.values.learn(n, self.src);
            match n.kind() {
                "assignment" => {
                    if let (Some(left), Some(right)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) {
                        clients.extend(self.note_binding(left, right).then_some((left, right)));
                    }
                    aliases.extend(Some(n).filter(|n| routers::is_alias(*n)));
                }
                "import_statement" | "import_from_statement" => {
                    self.requests.learn(n, self.src);
                    self.imports_database |= sql::is_of_database(n, self.src);
                    self.imports_graph |= sql::imports_one_of(n, self.src, sql::GRAPH_LIBRARIES);
                    is_web |= routers::is_web(n, self.src);
                }
                "call" if routers::is_about_routers(n, self.src) => of_routers.push(n),
                "decorator" => routes.extend(decorator_expr(n).filter(|e| e.kind() == "call")),
                // `with requests.Session() as s:`
                "as_pattern" => {
                    let alias = n.child_by_field_name("alias").and_then(|a| a.named_child(0));
                    if let (Some(value), Some(alias)) = (n.named_child(0), alias) {
                        clients.extend(self.note_binding(alias, value).then_some((alias, value)));
                    }
                }
                _ => {}
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
        routers::read(&of_routers, &routes, &aliases, is_web, self);
        clients
    }

    /// Whether a variable is given an HTTP session or client.
    fn note_binding(&mut self, target: Node, value: Node) -> bool {
        if value.kind() != "call" {
            return false;
        }
        let Some(name) = dotted(target, self.src) else {
            return false;
        };
        let Some(callee) = value.child_by_field_name("function").and_then(|f| dotted(f, self.src)) else {
            return false;
        };
        let class = callee.rsplit('.').next().unwrap_or("");
        if matches!(
            class,
            "Session" | "session" | "Client" | "AsyncClient" | "ClientSession"
        ) {
            self.http_clients.insert(name);
            return true;
        }
        false
    }

    /// `requests`, `httpx`, a variable bound to a session or client, or a name that says so.
    fn is_http_receiver(&self, object: &str) -> bool {
        if self.http_clients.contains(object) {
            return true;
        }
        let last = object
            .rsplit('.')
            .next()
            .unwrap_or(object)
            .trim_start_matches('_')
            .to_ascii_lowercase();
        ["requests", "httpx", "session", "client", "http"]
            .iter()
            .any(|w| last.contains(w))
    }

    /// `requests.get(url)`, `session.post(url)`, `conn.request("PUT", url)`.
    fn api_call(&mut self, call: Node, object: Node, method: &str, args: &Args, scope: &Scope) {
        let (verb, url) = if method == "request" {
            let verb = args
                .get(0, "method")
                .and_then(|n| self.key_of(n, scope.locals))
                .map(|(m, _)| m);
            (verb.filter(|m| is_http_verb(m)), args.get(1, "url"))
        } else {
            (Some(method.to_string()), args.get(0, "url"))
        };
        let Some(url) = url else { return };
        // `cache.get("/k")` is not HTTP: a bare path needs an HTTP client in front, or the
        // unmistakable `request("GET", "/k")`.
        let is_sure = (method == "request" && verb.is_some()) || self.is_http_receiver(text(object, self.src));
        let http_method = verb.map_or_else(|| "ANY".to_string(), |v| v.to_ascii_uppercase());
        let said = self
            .key_of(url, scope.locals)
            .filter(|(key, _)| match facts::url_shape(key) {
                Some(UrlShape::Absolute) => true,
                Some(UrlShape::Path) => is_sure,
                None => false,
            });
        let sure = if is_sure { http_method.as_str() } else { "" };
        let written = said.as_ref().map(|(key, _)| key.as_str());
        let asked = requests::asked((object, method, sure), url, written, self, scope.locals);
        if said.is_none() && asked.is_none() {
            return;
        }
        let is_plain = || text_of(url, self.src).is_some_and(|text| text.plain);
        let (key, literal, method) = match said {
            Some((key, literal)) => (key, literal, http_method.as_str()),
            None => (String::new(), is_plain(), sure),
        };
        let site = fact_site(
            self.path,
            scope.owner_id,
            fact::API_CALL,
            &key,
            method,
            lines(call),
            literal,
        );
        let target = asked.map_or(String::new(), |request| request.to_string());
        self.out.facts.push(fact_about(&target, site));
    }

    /// pika `basic_publish(exchange, routing_key, body)`. On the default exchange
    /// (`""`) the routing key is the queue name; otherwise the exchange is the target.
    fn pika_publish(&mut self, call: Node, args: &Args, scope: &Scope) {
        let Some((exchange, exchange_literal)) = args.get(0, "exchange").and_then(|n| self.key_of(n, scope.locals))
        else {
            return;
        };
        if !exchange.is_empty() {
            self.fact(
                scope.owner_id,
                fact::QUEUE_PUBLISH,
                &exchange,
                "exchange",
                lines(call),
                exchange_literal,
            );
            return;
        }
        let Some((queue, queue_literal)) = args.get(1, "routing_key").and_then(|n| self.key_of(n, scope.locals)) else {
            return;
        };
        self.fact(
            scope.owner_id,
            fact::QUEUE_PUBLISH,
            &queue,
            "queue",
            lines(call),
            exchange_literal && queue_literal,
        );
    }

    /// pika `basic_consume(queue, on_message_callback)`; before pika 1.0 the
    /// callback came first.
    fn pika_consume(&mut self, call: Node, args: &Args, scope: &Scope) {
        let queue = args
            .get(0, "queue")
            .and_then(|n| self.key_of(n, scope.locals))
            .or_else(|| args.positional.get(1).and_then(|n| self.key_of(*n, scope.locals)));
        if let Some((queue, literal)) = queue {
            self.fact(
                scope.owner_id,
                fact::QUEUE_CONSUME,
                &queue,
                "queue",
                lines(call),
                literal,
            );
        }
    }

    /// celery `app.send_task("name")`.
    fn celery_send(&mut self, call: Node, args: &Args, scope: &Scope) {
        if let Some((name, literal)) = args.get(0, "name").and_then(|n| self.key_of(n, scope.locals)) {
            self.fact(
                scope.owner_id,
                fact::QUEUE_PUBLISH,
                &name,
                "topic",
                lines(call),
                literal,
            );
        }
    }

    /// A `reference` fact for a name passed around without being called. A
    /// builtin, or an attribute of `self` that is not a method, is no symbol.
    fn reference(&mut self, node: Node, name: &str, owner: &str, scope: &Scope) {
        let (root, member) = name.split_once('.').unwrap_or((name, ""));
        if root == "self" || root == "cls" {
            if scope.methods.is_some_and(|m| m.contains(member)) {
                let key = format!("self.{member}");
                self.fact(owner, fact::REFERENCE, &key, "", lines(node), true);
            }
        } else if !is_builtin(root) {
            self.mention(node, name, (fact::REFERENCE, ""), owner, lines(node));
        }
    }

    /// Names passed as arguments: `register(handler)`, `Depends(get_db)`, `session.query(Order)`.
    fn references(&mut self, args: &Args, scope: &Scope) {
        for arg in args.values() {
            let Some(name) = dotted(arg, self.src) else { continue };
            // `cur.execute(GET_ORDER)`: SQL kept in a module constant is run by
            // the function that passes it on. Reached through a variable, so not literal.
            let module_constant = scope.locals.is_some_and(|l| !l.holds(&name));
            if module_constant && self.module.string(&name).is_some() {
                sql::constant_facts(arg, &name, self, scope);
            }
            self.reference(arg, &name, scope.user_id, scope);
        }
    }
}

/// Facts from one call: HTTP client calls, queue calls, and names passed as arguments.
fn call_facts(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some(f) = call.child_by_field_name("function") else {
        return;
    };
    let args = Args::of(call, ctx.src);
    if f.kind() == "attribute" {
        let method = f
            .child_by_field_name("attribute")
            .map(|a| text(a, ctx.src))
            .unwrap_or("");
        match method {
            // `@router.get("/x")` declares a route; it is not a client call.
            "get" | "post" | "put" | "patch" | "delete" | "request" if !ctx.decorator_calls.contains(&call.id()) => {
                if let Some(object) = f.child_by_field_name("object") {
                    ctx.api_call(call, object, method, &args, scope);
                }
            }
            "basic_publish" => ctx.pika_publish(call, &args, scope),
            "basic_consume" => ctx.pika_consume(call, &args, scope),
            "send_task" => ctx.celery_send(call, &args, scope),
            "usefixtures" | "getfixturevalue" => fixtures::call_facts(call, &args, ctx, scope),
            _ => {}
        }
        if let Some(object) = f.child_by_field_name("object") {
            objects::call_facts(call, object, method, &args, ctx, scope);
        }
    }
    objects::statement_facts(call, &args, ctx, scope);
    ctx.references(&args, scope);
}

/// Decorators that make a function a task, which a worker runs: `@shared_task` and
/// `@app.task` of Celery, `@actor` of Dramatiq, `@job("low")` of RQ.
const OF_TASKS: [&str; 5] = ["actor", "job", "periodic_task", "shared_task", "task"];

/// Notes that `def_id` is a task when its decorator says so, and the name it is given.
fn task_fact(expr: Node, ctx: &mut Ctx, scope: &Scope, def_id: &str) {
    let made_by = match expr.kind() {
        "call" => expr.child_by_field_name("function"),
        _ => Some(expr),
    };
    let Some(made_by) = made_by.and_then(|n| dotted(n, ctx.src)) else {
        return;
    };
    if !OF_TASKS.contains(&made_by.rsplit('.').next().unwrap_or(&made_by)) {
        return;
    }
    let args = (expr.kind() == "call").then(|| Args::of(expr, ctx.src));
    match args.and_then(|args| args.keyword("name")) {
        Some(name) => {
            let (name, literal) = ctx.key_of(name, scope.locals).unwrap_or((made_by, false));
            ctx.fact(def_id, fact::TASK, &name, fact::HAS_NAME, lines(expr), literal);
        }
        None => ctx.fact(def_id, fact::TASK, &made_by, "", lines(expr), true),
    }
}

/// Facts a decorator declares about the symbol `def_id` it decorates.
fn decorator_facts(decorator: Node, ctx: &mut Ctx, scope: &Scope, def_id: &str) {
    let Some(expr) = decorator_expr(decorator) else { return };
    task_fact(expr, ctx, scope, def_id);
    django::decorator_facts(decorator, expr, ctx, def_id);
    if expr.kind() != "call" {
        // `@login_required`: the decorated symbol references the decorator.
        let Some(name) = dotted(expr, ctx.src) else { return };
        let is_accessor = [".setter", ".getter", ".deleter"].iter().any(|s| name.ends_with(s));
        if !is_accessor {
            ctx.reference(expr, &name, def_id, scope);
        }
        return;
    }
    let Some(f) = expr.child_by_field_name("function") else {
        return;
    };
    let args = Args::of(expr, ctx.src);
    let (object, name) = match f.kind() {
        "attribute" => (
            f.child_by_field_name("object"),
            f.child_by_field_name("attribute")
                .map(|a| text(a, ctx.src))
                .unwrap_or(""),
        ),
        "identifier" => (None, text(f, ctx.src)),
        _ => return,
    };
    let is_route = match (object, name) {
        // FastAPI `@app.get("/x")`, Flask `@bp.post("/x")`.
        (Some(object), "get" | "post" | "put" | "patch" | "delete" | "head" | "options") => {
            let method = name.to_ascii_uppercase();
            ctx.expose(expr, object, &[method], args.get(0, "path"), scope, def_id)
        }
        // Flask `@app.route("/x", methods=[...])`, FastAPI `@router.api_route(...)`.
        (Some(object), "route" | "api_route") => {
            let methods = route_methods(&args, ctx.src);
            let route = args.get(0, if name == "route" { "rule" } else { "path" });
            ctx.expose(expr, object, &methods, route, scope, def_id)
        }
        // celery `@app.task(name="orders.process")`, `@shared_task(name=...)`: the function consumes that task.
        (_, "task" | "shared_task") => {
            if let Some((task, literal)) = args.keyword("name").and_then(|n| ctx.key_of(n, scope.locals)) {
                ctx.fact(def_id, fact::QUEUE_CONSUME, &task, "topic", lines(expr), literal);
            }
            false
        }
        _ => false,
    };
    if is_route {
        let call = call_id(expr, ctx.path, scope.caller_id, name);
        ctx.route_calls.insert(call);
    }
}

/// HTTP methods of a `route` decorator: the `methods` list, `GET` when there is
/// none, `ANY` when it cannot be read.
fn route_methods(args: &Args, src: &[u8]) -> Vec<String> {
    let any = || vec!["ANY".to_string()];
    let Some(list) = args.keyword("methods") else {
        return vec!["GET".to_string()];
    };
    if !matches!(list.kind(), "list" | "tuple" | "set") {
        return any();
    }
    let mut out = Vec::new();
    let mut c = list.walk();
    for item in list.named_children(&mut c).filter(|n| n.kind() != "comment") {
        match text_of(item, src)
            .filter(|t| t.plain)
            .and_then(|t| facts::plain_text(&t.pieces))
        {
            Some(verb) if is_http_verb(&verb) => out.push(verb.to_ascii_uppercase()),
            _ => return any(),
        }
    }
    if out.is_empty() {
        return any();
    }
    out
}

/// `__tablename__ = "orders"` in a class body (SQLAlchemy), or `db_table = "orders"`
/// in the `Meta` class of a model (Django): the model class maps that table.
fn model_table(stmt: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some(assign) = stmt.named_child(0).filter(|a| a.kind() == "assignment") else {
        return;
    };
    let (Some(left), Some(right)) = (assign.child_by_field_name("left"), assign.child_by_field_name("right")) else {
        return;
    };
    if left.kind() != "identifier" {
        return;
    }
    let owner = match text(left, ctx.src) {
        "__tablename__" => scope.owner_id,
        "db_table" if scope.class_name == "Meta" => match scope.outer_class_id {
            Some(model) => model,
            None => return,
        },
        _ => return,
    };
    let Some((name, literal)) = ctx.key_of(right, scope.locals) else {
        return;
    };
    if let Some(table) = facts::table_name(&name) {
        ctx.fact(owner, fact::TABLE_MODEL, &table, "", lines(assign), literal);
    }
}

/// Base classes of a class. `object` is skipped, and so is a base that is a
/// variable (`Base = declarative_base()`), unless it holds a class of this file.
fn inherits(def: Node, ctx: &mut Ctx, class_id: &str) {
    let Some(bases) = def.child_by_field_name("superclasses") else {
        return;
    };
    let mut c = bases.walk();
    for base in bases.named_children(&mut c) {
        // `Generic[T]` inherits `Generic`.
        let named = if base.kind() == "subscript" {
            base.child_by_field_name("value")
        } else {
            Some(base)
        };
        let Some((named, name)) = named.and_then(|n| Some((n, dotted(n, ctx.src)?))) else {
            continue;
        };
        if name != "object" {
            ctx.mention(named, &name, (fact::INHERITS, ""), class_id, lines(base));
        }
    }
}

#[cfg(test)]
mod constant_tests;
#[cfg(test)]
mod django_tests;
#[cfg(test)]
mod graph_tests;
#[cfg(test)]
mod request_tests;
#[cfg(test)]
mod router_tests;
#[cfg(test)]
mod sql_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod top_tests;
#[cfg(test)]
mod type_use_tests;
#[cfg(test)]
mod value_tests;
