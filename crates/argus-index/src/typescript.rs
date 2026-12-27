//! TypeScript and JavaScript extraction: symbols, call sites, import sites and fact sites.

mod addresses;
mod blocks;
mod calls;
mod comments;
mod component;
mod constants;
mod data;
mod fetches;
mod folders;
mod http;
mod imports;
mod modules;
mod objects;
mod places;
mod prisma;
mod requests;
mod routers;
mod schema;
mod scope;
mod stores;
mod strings;
mod symbols;
mod uses;

use crate::facts::{self as shared, fact_site, Piece};
use crate::markup::{self, Notes};
use crate::names::{self, Ask, Use};
use crate::{is_of_tests, lang_of, unique_ids};
use anyhow::{Context, Result};
use argus_core::{bound, fact, file_id, kind, lang, symbol_id, FactSite, FileRec, ParsedFile, SymbolRec};
use blocks::{sanitise, test_block, test_callee, TestKind};
use comments::module_doc;
pub(crate) use component::{Component, Options, Place};
pub(crate) use constants::wrapped;
use constants::Held;
pub(crate) use folders::dependencies;
pub(crate) use imports::loads_module;
pub(crate) use modules::{module_names, workspace_folders};
pub(crate) use places::names_in;
use prisma::Clients;
use requests::Requests;
use routers::{Controller, Routers};
use scope::{is_builtin, Bindings};
use std::collections::{BTreeSet, HashMap, HashSet};
pub(crate) use stores::{parameter, Made, Store};
use stores::{Kept, Stores};
use strings::{dotted, text_of};
use symbols::{
    assignment, class_declaration, define_function, enumeration, export, function_declaration, interface,
    member_of_store, namespace, type_alias, type_name, variables, FunctionDef,
};
use tree_sitter::{Language, Node, Parser};

/// Deepest syntax nesting that is followed. Real code stays far below it; the
/// limit keeps a generated file from overflowing the stack.
const MAX_DEPTH: usize = 400;

struct Ctx<'a> {
    src: &'a [u8],
    /// The file as it is shown: it says more than `src` where that is taken out of markup.
    shown: &'a [u8],
    /// What is known of the markup in it.
    markup: Option<&'a Notes>,
    path: &'a str,
    service: &'a str,
    file_is_test: bool,
    /// Qualified name of the module symbol: the root of every qualified name in the file.
    module_qn: String,
    /// Names bound at module level, and the string constants among them.
    module: Bindings<'static>,
    /// Local name bound by an import -> (module specifier, imported name).
    import_sources: HashMap<String, (String, String)>,
    /// Whether one of them is of the package that answers requests in place of the server.
    has_mocks: bool,
    /// The servers of the file: their routes, and what is put into them.
    routers: Routers,
    /// What the file says about the clients of Prisma in it.
    clients: Clients,
    /// What it says about requests whose address needs more than the call.
    requests: Requests,
    /// Variables bound to an HTTP client, with its base URL when one is written
    /// (and whether that is a literal).
    http_clients: HashMap<String, Option<(String, bool)>>,
    /// Variables bound to an AMQP channel.
    channels: HashSet<String>,
    /// Variables bound to a NestJS message client.
    message_clients: HashSet<String>,
    /// Variables bound to a job queue: name -> (queue name, the name is a literal).
    queues: HashMap<String, (String, bool)>,
    /// Variables that hold a repository of TypeORM: name -> the class of its rows,
    /// empty when the file says several.
    repositories: HashMap<String, String>,
    /// Variables bound to a connection of Knex.
    knex: HashSet<String>,
    /// Drizzle tables of this file: name -> (table, the name is certain).
    tables: HashMap<String, (String, bool)>,
    /// `const u = alias(users, "u")`: another name for a table.
    table_aliases: HashMap<String, String>,
    uses_drizzle: bool,
    /// Imports the NestJS microservices package.
    uses_messages: bool,
    /// The methods that take a query of a graph database: those of the drivers
    /// the file imports.
    graph_methods: Vec<&'static str>,
    /// Strings already searched for SQL as part of a larger expression, by node id.
    sql_seen: HashSet<usize>,
    /// Strings that something in this file runs as SQL, by node id.
    running: HashSet<usize>,
    /// `export default name;` statements, settled when every symbol is known.
    default_exports: Vec<DefaultExport>,
    /// The methods this file answers because of the folder it is in, settled with them.
    answers: Vec<folders::Answer>,
    /// Names whose meaning depends on where they are written.
    asks: Vec<Ask>,
    /// Owners and the names they were already seen to use.
    used: HashSet<(String, String)>,
    /// The types that are written in the file, as far as it has been read.
    types: uses::Types,
    /// Definitions by node id -> the symbol recorded for each.
    defined: HashMap<usize, String>,
    /// What the constants at the top of the file hold that have a symbol, by the node
    /// of the name.
    constants: HashMap<usize, Held>,
    /// The stores of the file, and the functions in them.
    stores: Kept,
    /// The functions that `this` has in the options of a component.
    on_this: HashSet<String>,
    /// Tags of components that the script calls otherwise.
    renamed: HashMap<String, component::Renamed>,
    depth: usize,
    out: ParsedFile,
}

/// What a class tells the code inside it.
struct ClassInfo {
    id: String,
    /// Methods and function-valued fields, for `this.method` references.
    methods: HashSet<String>,
    /// What `@Controller("orders")` of NestJS puts in front of the routes of its methods.
    controller: Option<Controller>,
    /// What a method of it is. The markup of a component calls its functions by their names.
    method: &'static str,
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
    /// The nearest enclosing class.
    class: Option<&'s ClassInfo>,
    /// Names bound by the enclosing functions and classes; `None` at module
    /// level, where the module's own bindings apply.
    locals: Option<&'s Bindings<'s>>,
    /// Inside a `describe`, `it` or `test` block.
    in_test: bool,
}

/// Where a definition starts and ends. The two differ when decorators stand in
/// front of a method as siblings of it.
#[derive(Clone, Copy)]
struct Extent<'t> {
    first: Node<'t>,
    last: Node<'t>,
}

impl<'t> Extent<'t> {
    fn of(node: Node<'t>) -> Self {
        Extent {
            first: node,
            last: node,
        }
    }
}

struct DefaultExport {
    name: String,
    scope_qn: String,
    line: i64,
    /// By `module.exports = name` or `export = name`: [`fact::WHOLE`].
    is_whole: bool,
}

fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    n.utf8_text(src).unwrap_or("")
}

/// First and last line of a node, 1-based.
fn lines(n: Node) -> (i64, i64) {
    (n.start_position().row as i64 + 1, n.end_position().row as i64 + 1)
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The grammar for a path: TSX for `.tsx`, JavaScript (which includes JSX) for
/// `.js`, `.jsx`, `.mjs` and `.cjs`, TypeScript for everything else.
pub(crate) fn grammar(path: &str) -> Language {
    match path.rsplit('.').next().unwrap_or("") {
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
        _ => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
    }
}

/// The file path without its extension; `index.*` stands for its directory,
/// like `__init__.py`.
pub(crate) fn module_path(path: &str) -> &str {
    let (dir, file) = match path.rsplit_once('/') {
        Some((dir, file)) => (dir, file),
        None => ("", path),
    };
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if stem == "index" && !dir.is_empty() {
        dir
    } else {
        &path[..path.len() - (file.len() - stem.len())]
    }
}

/// `*.test.*`, `*.spec.*`, or anything under a folder for tests.
fn is_test_file(path: &str) -> bool {
    let (folders, base) = path.rsplit_once('/').unwrap_or(("", path));
    base.contains(".test.") || base.contains(".spec.") || is_of_tests(folders.split('/'))
}

/// What is read of a file.
struct Written<'a> {
    path: &'a str,
    /// The text that is parsed.
    code: &'a [u8],
    /// The file, which has the same lines in it.
    shown: &'a [u8],
    language: Language,
    /// It has a compiler that checks the types.
    is_typed: bool,
    markup: Option<&'a Notes>,
}

/// Parse one TypeScript or JavaScript file (`.ts`, `.tsx`, `.js`, `.jsx`, `.mjs`,
/// `.cjs`) into symbols, call sites, import sites and fact sites.
pub fn parse_typescript(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile> {
    let written = Written {
        path: rel_path,
        code: src,
        shown: src,
        language: grammar(rel_path),
        is_typed: lang_of(rel_path).is_none_or(|lang| lang == lang::TYPESCRIPT),
        markup: None,
    };
    parse(&written, service, hash)
}

/// The same for a file of Vue, Svelte or Astro: a component with a script and markup.
pub(crate) fn parse_component(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile> {
    let script = markup::script(rel_path, src).context("no file with markup")?;
    let written = Written {
        path: rel_path,
        code: &script.text,
        shown: src,
        language: script.language,
        is_typed: script.is_typed,
        markup: Some(&script.notes),
    };
    parse(&written, service, hash)
}

fn parse(written: &Written, service: &str, hash: &str) -> Result<ParsedFile> {
    let (path, src) = (written.path, written.code);
    let mut parser = Parser::new();
    parser.set_language(&written.language)?;
    let tree = crate::within::parse(&mut parser, src).context("tree-sitter parse failed")?;
    let root = tree.root_node();
    let component = written.markup.and_then(|notes| component::read(root, notes, src));
    let module_path = module_path(path);
    let module = module_path.replace('/', ".");
    let module_id = symbol_id(path, &module, kind::MODULE);
    let mut constants = constants::of_file(root, path, src);
    if let Some(component) = &component {
        // No other file can import a value from the inside of a component.
        let is_of_module = |c: &constants::Constant| component.place(c.name.start_byte()) == Place::Module;
        constants.retain(|c| c.held == Held::Function || is_of_module(c));
    }
    let mut module_names = Bindings::of(root, src, None);
    module_names.have_symbols(constants.iter().map(|c| text(c.name, src)));
    let mut ctx = Ctx {
        src,
        shown: written.shown,
        markup: written.markup,
        path,
        service,
        file_is_test: is_test_file(path) && folders::way_of(path).is_none(),
        module_qn: module.clone(),
        module: module_names,
        constants: constants.iter().map(|c| (c.name.id(), c.held)).collect(),
        import_sources: HashMap::new(),
        has_mocks: false,
        routers: Routers::default(),
        clients: Clients::default(),
        requests: Requests::default(),
        http_clients: HashMap::new(),
        channels: HashSet::new(),
        message_clients: HashSet::new(),
        queues: HashMap::new(),
        repositories: HashMap::new(),
        knex: HashSet::new(),
        tables: HashMap::new(),
        table_aliases: HashMap::new(),
        uses_drizzle: false,
        uses_messages: false,
        graph_methods: Vec::new(),
        sql_seen: HashSet::new(),
        running: crate::run::texts_that_run(root, src),
        default_exports: Vec::new(),
        answers: Vec::new(),
        asks: Vec::new(),
        used: HashSet::new(),
        types: uses::Types::default(),
        defined: HashMap::new(),
        stores: Kept::default(),
        on_this: HashSet::new(),
        renamed: HashMap::new(),
        depth: 0,
        out: ParsedFile::default(),
    };
    imports::prescan(root, &mut ctx);
    let stores = Stores::of(root, src, &ctx.import_sources);
    ctx.keep(&stores);
    ctx.routers = routers::read(root, &mut ctx);
    ctx.clients = prisma::read(root, &ctx);
    ctx.requests = requests::read(root, &ctx);
    ctx.uses_drizzle = schema::drizzle::is_imported(&ctx);
    ctx.uses_messages = ctx.imports_from(data::MESSAGE_PACKAGE);
    ctx.graph_methods = data::graph_methods(&ctx);
    ctx.answers = folders::answers(root, &ctx);
    ctx.tables = schema::drizzle::table_objects(root, &ctx);
    ctx.out.file = Some(FileRec {
        id: file_id(path),
        path: path.to_string(),
        service: service.to_string(),
        lang: lang_of(path).unwrap_or(lang::TYPESCRIPT).into(),
        content_hash: hash.to_string(),
    });
    ctx.out.symbols.push(SymbolRec {
        id: module_id.clone(),
        name: module_path.rsplit('/').next().unwrap_or(module_path).to_string(),
        qualified_name: module.clone(),
        kind: kind::MODULE.into(),
        signature: String::new(),
        doc: module_doc(root, src),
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
        class: None,
        locals: None,
        in_test: false,
    };
    match &component {
        Some(component) => component::visit(root, component, &mut ctx, &scope),
        None => visit_children(root, &mut ctx, &scope),
    }
    ctx.settle_exports();
    uses::settle_types(&mut ctx);
    routers::tell_prefixes(&module_id, &mut ctx);
    prisma::tell_clients(&module_id, &mut ctx);
    data::tell_queues(&module_id, root, &mut ctx);
    requests::tell_others(&module_id, &mut ctx);
    folders::settle(&mut ctx);
    folders::settings(root, &mut ctx);
    ctx.out.schema = schema::read(root, &ctx);
    let with_symbol = ctx.constants.keys().copied().collect();
    ctx.defined.insert(root.id(), module_id.clone());
    let file = names::script::File {
        root,
        is_typed: written.is_typed,
        stores: &stores.all,
        component: component.as_ref(),
        notes: written.markup,
    };
    let meanings = names::script::meanings(&file, src, &ctx.asks, with_symbol);
    if let Some(component) = &component {
        ctx.asks.retain(|ask| !component.is_property(ask, &meanings));
    }
    let types = meanings.type_facts(path, &ctx.asks, &ctx.defined);
    let globals = names::script::globals(&file, src, &ctx.asks, &meanings);
    let is_module = globals.is_some();
    let globals = globals
        // Nothing is asked about a file that only hands names on.
        .filter(|_| !ctx.asks.is_empty() || ctx.out.symbols.len() > 1)
        .map(|names| {
            let said = fact_site(path, &module_id, fact::BOUND, bound::GLOBALS, bound::NONE, (1, 1), true);
            shared::fact_about(&names.join("\n"), said)
        });
    let at_top = meanings.top_facts(path, &module_id, &[], &HashSet::new());
    names::tell(path, ctx.asks, &meanings, &ctx.defined, &mut ctx.out);
    crate::members::add(&mut ctx.out, path, lang::TYPESCRIPT, root, src);
    crate::kept::add(&mut ctx.out, path, lang::TYPESCRIPT, root, src, is_module);
    ctx.out.facts.extend(types);
    ctx.out.facts.extend(at_top);
    ctx.out.facts.extend(globals);
    unique_ids(&mut ctx.out);
    Ok(ctx.out)
}

// ---------------------------------------------------------------------------
// Small syntax helpers
// ---------------------------------------------------------------------------

/// Looks through parentheses, `await`, `as T`, `satisfies T` and `!` to the
/// expression they wrap.
pub(crate) fn unwrap(node: Node) -> Node {
    let mut cur = node;
    for _ in 0..8 {
        let wraps = matches!(
            cur.kind(),
            "parenthesized_expression"
                | "await_expression"
                | "as_expression"
                | "satisfies_expression"
                | "non_null_expression"
        );
        let mut c = cur.walk();
        let inner = cur.named_children(&mut c).find(|n| n.kind() != "comment");
        match inner {
            Some(inner) if wraps => cur = inner,
            _ => break,
        }
    }
    cur
}

/// What a call calls. The grammar takes `await load<Order>(id)` for a call of `await load`,
/// and `void load<Order>(id)` for one of `void load`.
pub(crate) fn function_of(call: Node) -> Option<Node> {
    let function = call.child_by_field_name("function")?;
    match function.kind() {
        "await_expression" | "unary_expression" => function.named_child(0),
        _ => Some(function),
    }
}

pub(crate) fn is_function_value(node: Node) -> bool {
    matches!(
        node.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    )
}

/// A class expression: `const C = class extends Base {}`.
pub(crate) fn is_class_value(node: Node) -> bool {
    node.kind() == "class"
}

/// Argument expressions of a call or a construction, comments left out.
pub(crate) fn arguments<'t>(call: Node<'t>) -> Vec<Node<'t>> {
    let Some(list) = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "arguments")
    else {
        return Vec::new();
    };
    let mut c = list.walk();
    let args: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
    args
}

fn children_of_kind<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut c = node.walk();
    let found: Vec<Node> = node.named_children(&mut c).filter(|n| n.kind() == kind).collect();
    found
}

/// Where a definition starts when its decorators are left out.
fn after_decorators(node: Node) -> usize {
    let mut c = node.walk();
    let start = node
        .children(&mut c)
        .find(|n| !matches!(n.kind(), "decorator" | "comment"))
        .map_or(node.start_byte(), |n| n.start_byte());
    start
}

/// The expression after `@`.
fn decorator_expr(decorator: Node) -> Option<Node> {
    let mut c = decorator.walk();
    let expr = decorator.named_children(&mut c).find(|n| n.kind() != "comment");
    expr
}

/// The last segment of what a call calls: `Get` in `@Get()` and in `@nest.Get()`.
fn callee_name<'a>(call: Node, src: &'a [u8]) -> Option<&'a str> {
    let f = call.child_by_field_name("function")?;
    match f.kind() {
        "identifier" => Some(text(f, src)),
        "member_expression" => f.child_by_field_name("property").map(|p| text(p, src)),
        _ => None,
    }
}

/// The name of a class member or an object key, when it is written as a name.
/// Computed keys, numbers and strings that are not identifiers have none.
fn member_name(node: Option<Node>, src: &[u8]) -> Option<String> {
    let node = node?;
    match node.kind() {
        "property_identifier" | "private_property_identifier" | "identifier" => Some(text(node, src).to_string()),
        "string" => strings::plain_string(node, src).filter(|s| {
            !s.is_empty()
                && !s.starts_with(|c: char| c.is_ascii_digit())
                && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        }),
        _ => None,
    }
}

/// The value of `name` in an object literal: `{ name: value }` or the shorthand `{ name }`.
fn object_prop<'t>(object: Node<'t>, name: &str, src: &[u8]) -> Option<Node<'t>> {
    let mut c = object.walk();
    let found = object.named_children(&mut c).find_map(|member| match member.kind() {
        "pair" => {
            let key = member_name(member.child_by_field_name("key"), src)?;
            (key == name).then(|| member.child_by_field_name("value")).flatten()
        }
        "shorthand_property_identifier" => (text(member, src) == name).then_some(member),
        _ => None,
    });
    found
}

/// All of what [`object_prop`] finds in an object, for one that is asked again and again.
fn object_props<'t>(object: Node<'t>, src: &[u8]) -> HashMap<String, Node<'t>> {
    let mut found = HashMap::new();
    let mut c = object.walk();
    for member in object.named_children(&mut c) {
        let one = match member.kind() {
            "pair" => member_name(member.child_by_field_name("key"), src).zip(member.child_by_field_name("value")),
            "shorthand_property_identifier" => Some((text(member, src).to_string(), member)),
            _ => None,
        };
        if let Some((name, value)) = one {
            found.entry(name).or_insert(value);
        }
    }
    found
}

fn has_spread(object: Node) -> bool {
    !children_of_kind(object, "spread_element").is_empty()
}

/// What an assignment to `exports` or `module.exports` exports.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExportsTarget {
    /// `module.exports = ...`
    Whole,
    /// `exports.name = ...`, `module.exports.name = ...`
    Named(String),
}

pub(crate) fn exports_target(left: Node, src: &[u8]) -> Option<ExportsTarget> {
    let written = dotted(left, src)?;
    if written == "module.exports" {
        return Some(ExportsTarget::Whole);
    }
    let name = written
        .strip_prefix("module.exports.")
        .or_else(|| written.strip_prefix("exports."))?;
    (!name.contains('.')).then(|| ExportsTarget::Named(name.to_string()))
}

// ---------------------------------------------------------------------------
// Visitor
// ---------------------------------------------------------------------------

fn visit_children(node: Node, ctx: &mut Ctx, scope: &Scope) {
    if ctx.depth >= MAX_DEPTH {
        return;
    }
    ctx.depth += 1;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        visit_in(child, node, ctx, scope);
    }
    ctx.depth -= 1;
}

/// [`visit`] for a part of `around`, which says what a name in it is used for.
fn visit_in(node: Node, around: Node, ctx: &mut Ctx, scope: &Scope) {
    if let Some(notes) = ctx.markup {
        if component::of_markup(node, around, notes, ctx, scope) {
            return;
        }
    }
    uses::note(node, around, ctx, scope);
    visit(node, ctx, scope);
}

fn visit(node: Node, ctx: &mut Ctx, scope: &Scope) {
    match node.kind() {
        // Imports were read by the prescan.
        "comment" | "import_statement" => {}
        // An overload, `declare function`: it has no body, and makes no symbol.
        "function_signature" => uses::types_of_signature(node, ctx, scope),
        // Types make no calls.
        "type_annotation"
        | "type_arguments"
        | "type_parameters"
        | "asserts_annotation"
        | "type_predicate_annotation" => uses::types(node, ctx, scope),
        "as_expression" | "satisfies_expression" if ctx.depth < MAX_DEPTH => {
            ctx.depth += 1;
            let mut c = node.walk();
            let parts: Vec<Node> = node.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
            for (i, part) in parts.into_iter().enumerate() {
                match i {
                    0 => visit_in(part, node, ctx, scope),
                    _ => uses::types(part, ctx, scope),
                }
            }
            ctx.depth -= 1;
        }
        "export_statement" => export(node, ctx, scope),
        "function_declaration" | "generator_function_declaration" => {
            function_declaration(node, node, ctx, scope);
        }
        "class_declaration" | "abstract_class_declaration" => {
            class_declaration(node, node, &[], ctx, scope);
        }
        "interface_declaration" => {
            interface(node, node, ctx, scope);
        }
        "type_alias_declaration" => {
            type_alias(node, node, ctx, scope);
        }
        "enum_declaration" => {
            enumeration(node, node, ctx, scope);
        }
        "internal_module" | "module" => namespace(node, ctx, scope),
        "lexical_declaration" | "variable_declaration" => variables(node, node, ctx, scope),
        "assignment_expression" => assignment(node, ctx, scope),
        "call_expression" => call(node, ctx, scope),
        "new_expression" => {
            let args = arguments(node);
            calls::record_new(node, ctx, scope.caller_id);
            http::call_facts(node, &args, ctx, scope);
            data::new_facts(node, &args, ctx, scope);
            ctx.references(&args, scope);
            visit_children(node, ctx, scope);
        }
        "string" | "template_string" | "binary_expression" => {
            data::sql_facts(node, ctx, scope);
            // Interpolations and operands can hold calls.
            visit_children(node, ctx, scope);
        }
        // `<Layout.Header />` runs the component, as a call would.
        "jsx_opening_element" | "jsx_self_closing_element" => {
            if let Some(name) = node.child_by_field_name("name") {
                ctx.component(name, scope);
            }
            visit_children(node, ctx, scope);
        }
        // `onClick={handleClick}` passes a name on, like an argument.
        "jsx_attribute" => {
            let passed: Vec<Node> = children_of_kind(node, "jsx_expression")
                .into_iter()
                .filter_map(|e| e.named_child(0))
                .collect();
            ctx.references(&passed, scope);
            visit_children(node, ctx, scope);
        }
        "pair" | "method_definition" if ctx.stores.members.contains_key(&node.id()) => {
            member_of_store(node, ctx, scope)
        }
        // A handler that is written in its route is a symbol, and was read as one.
        _ if ctx.defined.contains_key(&node.id()) => {}
        _ => visit_children(node, ctx, scope),
    }
}

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

/// A call: a test block, or a call site with the facts it carries.
fn call(node: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some(block) = test_block(node, ctx.src) else {
        let args = arguments(node);
        // `it.todo("later")` and `describe.each(table)` are the test framework's, not calls into the code.
        let framework = node
            .child_by_field_name("function")
            .is_some_and(|f| f.kind() != "identifier" && test_callee(f, ctx.src).is_some());
        if !framework && !component::is_on_a_store(node, ctx, scope) {
            calls::record_call(node, ctx, scope.caller_id);
            // `await load<Order>(id)` looks like a name that is read ([`function_of`]).
            let opened = function_of(node).filter(|f| node.child_by_field_name("function") != Some(*f));
            if let Some(name) = opened.and_then(|f| dotted(f, ctx.src)) {
                ctx.used.insert((scope.owner_id.to_string(), name));
            }
        }
        component::loaded_by(node, ctx, scope);
        component::registered(node, &args, ctx, scope);
        component::mounted(node, &args, ctx, scope);
        http::call_facts(node, &args, ctx, scope);
        data::call_facts(node, &args, ctx, scope);
        objects::call_facts(node, &args, ctx, scope);
        if !routers::visit_route(node, &args, ctx, scope) {
            ctx.references(&args, scope);
            visit_children(node, ctx, scope);
        }
        return;
    };
    // `it.each(table)`: the table is evaluated by the enclosing scope. The test
    // function itself is the framework's and is not recorded as a call.
    let mut callee = node.child_by_field_name("function");
    while let Some(f) = callee {
        if let Some(table) = f.child_by_field_name("arguments") {
            visit(table, ctx, scope);
        }
        callee = f
            .child_by_field_name("function")
            .or_else(|| f.child_by_field_name("object"));
    }
    let name = sanitise(&block.title);
    match block.kind {
        // The titles of the suites around a test are part of its qualified name.
        TestKind::Suite => {
            let qn = format!("{}.{name}", scope.qn);
            let inside = Scope {
                qn: &qn,
                in_test: true,
                ..*scope
            };
            if let Some(args) = node.child_by_field_name("arguments") {
                visit(args, ctx, &inside);
            }
        }
        // The callback is a function symbol named after the test.
        TestKind::Case => {
            for arg in arguments(node) {
                if arg.id() != block.callback.id() {
                    visit(arg, ctx, scope);
                }
            }
            let def = FunctionDef {
                func: block.callback,
                name: &name,
                kind: kind::FUNCTION,
                extent: Extent::of(node),
                sig_start: node.start_byte(),
                is_test: true,
            };
            define_function(def, ctx, scope);
        }
    }
}

// ---------------------------------------------------------------------------
// Facts
// ---------------------------------------------------------------------------

/// The name that an expression starts with: `load` in `load()`, `util` in
/// `util.slug()` and in `new util.Repo().save()`. A type starts with none, because
/// types have names of their own.
pub(crate) fn first_name(expr: Node) -> Option<Node> {
    first_in(expr).map(|(name, _)| name)
}

/// [`first_name`], and whether it is called itself there.
fn first_in(expr: Node) -> Option<(Node, bool)> {
    let mut root = expr;
    let mut called = false;
    while let Some(inner) = match root.kind() {
        "member_expression" | "nested_identifier" => root.child_by_field_name("object"),
        "call_expression" => root.child_by_field_name("function"),
        "new_expression" => root.child_by_field_name("constructor"),
        "non_null_expression" | "await_expression" => root.named_child(0),
        _ => None,
    } {
        called = matches!(root.kind(), "call_expression" | "new_expression");
        root = inner;
    }
    matches!(root.kind(), "identifier" | "shorthand_property_identifier").then_some((root, called))
}

impl Ctx<'_> {
    /// Notes the stores of the file. One with functions in it is a symbol, also when no
    /// other file can import it: `const cartSlice = createSlice({ ... })`.
    fn keep(&mut self, stores: &Stores) {
        self.stores = stores.kept();
        for store in stores.all.iter().filter(|s| !s.members.is_empty()) {
            self.constants.entry(store.name.id()).or_insert(Held::Constant);
            self.module.have_symbols([text(store.name, self.src)].into_iter());
        }
    }

    /// Says which function of a store the symbol `id` is made of: `addItem` of
    /// `const { addItem } = cartSlice.actions` makes what the reducer of that name takes.
    fn made_of(&mut self, part: Node, id: &str) {
        let Some(place) = self.stores.parts.get(&part.id()) else {
            return;
        };
        let member = symbol_id(self.path, &format!("{}.{place}", self.module_qn), kind::FUNCTION);
        let (name, at) = (text(part, self.src), lines(part));
        self.fact(id, fact::REFERENCE, name, fact::AS_VALUE, at, true);
        self.fact(id, fact::BOUND, name, &member, at, true);
    }

    /// Asks what the name in front of the call of `callee` means there. `owner`
    /// and `line` are those of the call.
    fn ask(&mut self, callee: Node, owner: &str, line: i64) {
        if let Some((name, called)) = first_in(callee) {
            let used = match callee.kind() {
                "identifier" | "non_null_expression" | "await_expression" => Use::Called,
                _ => Use::Receiver { typed: !called },
            };
            self.asks.push(Ask::new(name, self.src, owner, line, used));
        }
    }

    /// Says that `owner` names what is `written` at `node` without calling it,
    /// when that can be a symbol: what the scopes around it bind the name to is
    /// known when the whole file has been read.
    fn mention(&mut self, node: Node, written: &str, kind: &str, owner: &str, scope: &Scope) {
        let at = lines(node);
        let said = fact_site(self.path, owner, kind, written, "", at, true);
        let root = written.split('.').next().unwrap_or("");
        match first_name(node) {
            Some(name) => self.ask_about(name, said),
            None if self.is_variable(root, scope.locals) => {}
            None => self.out.facts.push(said),
        }
    }

    /// Writes `said` down when `name`, which it is about, can stand for a symbol.
    fn ask_about(&mut self, name: Node, said: FactSite) {
        let (owner, line, place) = (said.symbol_id.clone(), said.line, self.out.facts.len());
        let used = Use::Mentioned { said, place };
        self.asks.push(Ask::new(name, self.src, &owner, line, used));
    }

    /// Says that the facts recorded since `from` are about what is named at
    /// `node`: the handler of a route or a queue, the class of a table. They move
    /// to it when this file defines it as a symbol of that `kind`, and name it
    /// when it is imported. With an inline callback, or a variable, they stay with
    /// the enclosing symbol.
    fn about(&mut self, node: Node, from: usize, kind: &'static str) {
        let (Some(name), Some(written), Some(first)) =
            (first_name(node), dotted(node, self.src), self.out.facts.get(from))
        else {
            return;
        };
        let used = Use::About {
            facts: from..self.out.facts.len(),
            written,
            kind,
        };
        self.asks
            .push(Ask::new(name, self.src, &first.symbol_id, first.line, used));
    }

    fn fact(&mut self, symbol_id: &str, kind: &str, key: &str, detail: &str, at: (i64, i64), literal: bool) {
        if key.is_empty() {
            return;
        }
        self.out
            .facts
            .push(fact_site(self.path, symbol_id, kind, key, detail, at, literal));
    }

    fn is_variable(&self, name: &str, locals: Option<&Bindings>) -> bool {
        locals.is_some_and(|l| l.holds(name)) || self.module.holds(name)
    }

    /// The string a constant holds, when the nearest scope that binds the name
    /// declares it once, as a `const` string.
    fn const_pieces<'b>(&'b self, name: &str, locals: Option<&'b Bindings<'b>>) -> Option<&'b Vec<Piece>> {
        match locals {
            Some(l) if l.holds(name) => l.string(name),
            _ => self.module.string(name),
        }
    }

    fn const_text(&self, name: &str, locals: Option<&Bindings>) -> Option<String> {
        self.const_pieces(name, locals).and_then(|p| shared::plain_text(p))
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
                    None => out.push_str(&shared::template_key(std::slice::from_ref(p))),
                },
            }
        }
        out
    }

    /// A name written at `node` (route, URL, queue, table) as `(key, literal)`.
    /// A constant holding a string is read through, and is not literal.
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

    /// A `reference` fact for a name passed around without being called. A
    /// global, a member of `this` that is not a method, or a path deeper than
    /// `Name.member` is no symbol.
    fn reference(&mut self, node: Node, name: &str, owner: &str, scope: &Scope) {
        let (root, member) = name.split_once('.').unwrap_or((name, ""));
        let can_be = match root {
            "this" => scope.class.is_some_and(|c| c.methods.contains(member)) || self.is_on_this(node, member),
            "super" => false,
            _ => !member.contains('.') && !is_builtin(root),
        };
        if can_be {
            self.used.insert((owner.to_string(), name.to_string()));
            self.mention(node, name, fact::REFERENCE, owner, scope);
        }
    }

    /// Whether `this` at `node` is a component whose options have a function of this name.
    fn is_on_this(&self, node: Node, name: &str) -> bool {
        self.on_this.contains(name) && !calls::is_other_this(node, self)
    }

    /// Names passed as arguments: `router.use(auth)`, `consume("q", onMessage)`,
    /// `query(GET_ORDER)`.
    fn references(&mut self, args: &[Node], scope: &Scope) {
        for arg in args {
            let Some(name) = dotted(*arg, self.src) else { continue };
            // `db.query(GET_ORDER)`: SQL kept in a module constant is run by the
            // function that passes it on. Reached through a variable, so not literal.
            let module_constant = scope.locals.is_some_and(|l| !l.holds(&name));
            match self.module.string(&name).filter(|_| module_constant).cloned() {
                Some(pieces) => self.sql_pieces(&pieces, lines(*arg), scope, false),
                None => self.reference(*arg, &name, scope.owner_id, scope),
            }
        }
    }

    /// `<Card />` and `<Layout.Header />` mention the component they render.
    /// A lower-case tag is an HTML element.
    fn component(&mut self, name: Node, scope: &Scope) {
        let Some(written) = dotted(name, self.src) else { return };
        if written.contains('.') || written.starts_with(char::is_uppercase) {
            self.reference(name, &written, scope.owner_id, scope);
            calls::record_element(name, self, scope.caller_id);
        }
    }

    /// An `inherits` or `implements` fact for the base written at `node`. A base
    /// that is a variable of this file (`const Base = mixin(Model)`) has no
    /// symbol to stand for it and is left out.
    fn base(&mut self, owner: &str, kind: &str, node: Node, scope: &Scope) {
        if let Some(name) = type_name(node, self.src) {
            self.mention(node, &name, kind, owner, scope);
        }
    }

    /// The symbol of the file that is exported as `name` from the scope `scope_qn`:
    /// the nearest enclosing scope that declares it wins. Two candidates in one
    /// scope are never narrowed down to one.
    fn exported(
        &self,
        by_qn: &HashMap<String, BTreeSet<(String, String)>>,
        name: &str,
        scope_qn: &str,
    ) -> Option<String> {
        let mut scope = scope_qn;
        loop {
            if let Some(found) = by_qn.get(&format!("{scope}.{name}")) {
                let of_kind = |kinds: &[&str]| -> Vec<&String> {
                    found
                        .iter()
                        .filter(|(kind, _)| kinds.contains(&kind.as_str()))
                        .map(|(_, id)| id)
                        .collect()
                };
                // A value before a type of the same name: `export default Foo`
                // exports the class, not the interface merged with it.
                let mut fits = of_kind(&[kind::FUNCTION, kind::CLASS, kind::ENUM, kind::CONSTANT]);
                if fits.is_empty() {
                    fits = of_kind(&[kind::INTERFACE, kind::TYPE]);
                }
                if let [only] = fits.as_slice() {
                    return Some((*only).clone());
                }
            }
            if scope.len() <= self.module_qn.len() {
                return None;
            }
            scope = scope.rsplit_once('.')?.0;
        }
    }

    /// Marks the symbols that an `export default name` names, which can stand
    /// above them in the file.
    fn settle_exports(&mut self) {
        let mut by_qn: HashMap<String, BTreeSet<(String, String)>> = HashMap::new();
        for s in &self.out.symbols {
            by_qn
                .entry(s.qualified_name.clone())
                .or_default()
                .insert((s.kind.clone(), s.id.clone()));
        }
        for export in std::mem::take(&mut self.default_exports) {
            if let Some(id) = self.exported(&by_qn, &export.name, &export.scope_qn) {
                let detail = if export.is_whole { fact::WHOLE } else { "" };
                let at = (export.line, export.line);
                self.fact(&id, fact::DEFAULT_EXPORT, &export.name, detail, at, true);
            }
        }
    }
}

#[cfg(test)]
mod component_tests;
#[cfg(test)]
mod prisma_tests;
#[cfg(test)]
mod requests_tests;
#[cfg(test)]
mod router_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod tests;
