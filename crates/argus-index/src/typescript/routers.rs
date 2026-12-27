//! The servers of a TypeScript or JavaScript file: the variables that hold an
//! application or a router, the routes that are registered on them, and what is put
//! into them under a prefix: `use` of Express and Koa, `register` of Fastify, `route`
//! of Hono, the modules of NestJS. A function that handles a route where that is
//! registered becomes a symbol, so that what it calls belongs to its route alone.
//!
//! What is put into a router of the same file gives its routes the prefix right here.
//! Of a router in another file, or one that a function makes or is given, a fact says
//! that its routes get the prefix, and the resolver joins the two.

mod nest;

use super::blocks::sanitise;
use super::http::{self, Role};
use super::imports::loaded_module;
use super::places::{Name, Places};
use super::strings::{dotted, expr_text, text_of};
use super::symbols::{define_function, FunctionDef};
use super::{
    arguments, has_spread, is_function_value, object_prop, text, unwrap, visit, Ctx, Extent, Scope, MAX_DEPTH,
};
use crate::facts::{self, fact_about, fact_site, Piece};
use argus_core::{fact, kind, symbol_id};
pub(super) use nest::{controller, is_route_of_library, route_decorator, Controller};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Methods that register a route, or put something into a router.
const METHODS: &[&str] = &[
    "all", "del", "delete", "get", "group", "guard", "head", "on", "openapi", "options", "patch", "post", "put",
    "register", "route", "use",
];

/// Types of a variable or a parameter that takes routes.
const TYPES: &[&str] = &[
    "Application",
    "Elysia",
    "Express",
    "FastifyInstance",
    "Hono",
    "IRouter",
    "Koa",
    "OpenAPIHono",
    "Router",
];

/// What the first parameter of a function is called that answers requests.
const REQUESTS: &[&str] = &[
    "_c", "_ctx", "_req", "_request", "c", "context", "ctx", "req", "request",
];

/// Functions that serve the application that they are given.
const SERVES: &[&str] = &["createAdaptorServer", "getRequestListener", "handle", "serve"];

/// Packages of pages with something of their own that is called `Router`.
const OF_PAGES: &[&str] = &[
    "angular",
    "expo",
    "inertia",
    "inertiajs",
    "next",
    "react",
    "svelte",
    "tanstack",
    "trpc",
    "vue",
    "wouter",
];

/// Most steps from one router to the one it is put into, most ways to it, and most
/// names that a value is followed through.
const MOST_STEPS: usize = 12;

/// Most routes that one path stands for with the parts that can be left out.
const MOST_WAYS: usize = 8;

/// How many calls can wrap a handler: `wrap(async (req, res) => {})`.
const MOST_WRAPPERS: usize = 3;

/// A prefix, and whether it is written as a plain string.
type Prefix = (String, bool);

/// What a call or a construction makes.
#[derive(Clone, Copy, PartialEq)]
enum Made {
    /// An application: it serves what is on it.
    Application,
    /// A router: it serves nothing until it is put into an application.
    Part,
    /// `new Hono()` is one or the other.
    Either,
}

/// A router that this file makes.
#[derive(PartialEq)]
struct Own {
    made: Made,
    /// What everything on it gets: `/tags` of `new Router({ prefix: "/tags" })`.
    prefix: Prefix,
    /// What is registered through the variable gets this too: `/v1` for
    /// `const app = new Hono().basePath("/v1")`.
    base: Prefix,
}

/// Where something is registered: under which prefix, and on which router.
#[derive(Clone, PartialEq)]
struct Home {
    prefix: Prefix,
    on: Name,
}

/// What is put into a router.
enum Child {
    /// One of this file.
    Here(Name),
    /// Something that the resolver finds by what is written, and whether it is written
    /// at that place itself.
    Elsewhere(String, bool),
}

/// Something of another file, or of another function, that is put into a router.
struct Mount<'t> {
    call: Node<'t>,
    home: Home,
    target: String,
    detail: &'static str,
    is_sure: bool,
}

struct Route<'t> {
    call: Node<'t>,
    /// Which one it is of a list that the call is given.
    nth: Option<usize>,
    home: Home,
    methods: Vec<String>,
    paths: Vec<Prefix>,
}

/// A fact, but for the symbol and the lines.
#[derive(Clone, PartialEq)]
struct Said {
    kind: &'static str,
    key: String,
    detail: String,
    target: String,
    literal: bool,
}

/// A route that a call registers.
#[derive(Clone)]
struct Told {
    /// Which one it is of a list that the call is given.
    nth: Option<usize>,
    /// The name of the function that handles it, when that is written in the call.
    handler: Option<String>,
    said: Vec<Said>,
}

/// What a call says about the routes of the program.
#[derive(Clone, Default)]
struct Registered {
    routes: Vec<Told>,
    others: Vec<Said>,
}

impl Registered {
    fn add(&mut self, said: Said) {
        if !self.others.contains(&said) {
            self.others.push(said);
        }
    }
}

/// What a file says about the routes of the program, by the ids of its nodes.
#[derive(Default)]
pub(super) struct Routers {
    calls: HashMap<usize, Registered>,
    /// What its routers are for other files.
    told: Vec<Said>,
}

fn none() -> Prefix {
    (String::new(), true)
}

fn joined(outer: &Prefix, inner: &Prefix) -> Prefix {
    let text = match (outer.0.as_str(), inner.0.as_str()) {
        (outer, "" | "/") => outer.trim_end_matches('/').to_string(),
        (outer, inner) => facts::join_route(outer, inner),
    };
    (text, outer.1 && inner.1)
}

/// What a call calls. The grammar takes `await make<App>(options)` for a call of
/// `await make`.
pub(super) fn called(call: Node) -> Option<Node> {
    let field = match call.kind() {
        "new_expression" => "constructor",
        _ => "function",
    };
    call.child_by_field_name(field).map(unwrap)
}

/// `app` and `use` for `app.use("/orders", orders)`.
pub(super) fn method_of<'t, 's>(call: Node<'t>, src: &'s [u8]) -> Option<(Node<'t>, &'s str)> {
    let function = called(call).filter(|f| call.kind() == "call_expression" && f.kind() == "member_expression")?;
    let method = text(function.child_by_field_name("property")?, src);
    Some((function.child_by_field_name("object")?, method))
}

/// The lines of what a call registers. In a chain that is `.get("/", list)` alone, and
/// not all the calls in front of it.
fn lines_of(call: Node) -> (i64, i64) {
    let method = called(call).and_then(|f| f.child_by_field_name("property"));
    let start = method.unwrap_or(call).start_position().row;
    (start as i64 + 1, call.end_position().row as i64 + 1)
}

/// The class that a call decorates: `@Module({ ... }) export class OrdersModule {}`.
///
/// The parent of a node is looked for from the root of the file, so that is not asked for
/// every call.
fn decorated<'s>(call: Node, src: &'s [u8]) -> Option<&'s str> {
    let around = call.parent().filter(|d| d.kind() == "decorator")?.parent()?;
    let class = around.child_by_field_name("declaration").unwrap_or(around);
    let class = class
        .child_by_field_name("name")
        .filter(|_| class.kind().contains("class"));
    class.map(|name| text(name, src))
}

fn elements(list: Node) -> Vec<Node> {
    let mut c = list.walk();
    let found: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
    found
}

/// The routes of a path with parts that a request can leave out: `/orders` and
/// `/orders/:page` for `/orders/:page?`, and for `/orders{/:page}` of Express 5. One that
/// is not understood stays as it is written.
fn with_and_without((path, is_certain): Prefix) -> Vec<Prefix> {
    let mut whole = String::new();
    for (at, part) in path.split('/').enumerate() {
        match part.strip_suffix('?').filter(|part| part.starts_with(':')) {
            Some(part) => whole.push_str(&format!("{{/{part}}}")),
            None if at == 0 => whole.push_str(part),
            None => whole.push_str(&format!("/{part}")),
        }
    }
    let mut parts = whole.split("{/");
    let mut paths = vec![parts.next().unwrap_or_default().to_string()];
    for part in parts {
        let is_plain = |part: &str| !part.contains('{') && paths.len() < MOST_WAYS;
        let Some((part, behind)) = part.split_once('}').filter(|(part, _)| is_plain(part)) else {
            return vec![(path, false)];
        };
        let with: Vec<String> = paths.iter().map(|path| format!("{path}/{part}{behind}")).collect();
        paths.iter_mut().for_each(|path| path.push_str(behind));
        paths.extend(with);
    }
    paths.into_iter().map(|path| (path, is_certain)).collect()
}

/// The handler that the options of a route name, also as a method: `{ handler() {} }`.
/// Hapi has it one level deeper: `{ options: { handler } }`.
fn handler_in<'t>(options: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let is_it = |m: &Node| {
        let name = m
            .child_by_field_name("name")
            .filter(|_| m.kind() == "method_definition");
        name.is_some_and(|name| text(name, src) == "handler")
    };
    let mut options = options;
    loop {
        let written = object_prop(options, "handler", src).map(unwrap);
        let found = written.or_else(|| elements(options).into_iter().find(is_it));
        if found.is_some() {
            return found;
        }
        let inner = object_prop(options, "options", src).or_else(|| object_prop(options, "config", src));
        options = inner.filter(|inner| inner.kind() == "object")?;
    }
}

/// What handles a route: the last thing that a call is given, or the last of a list.
fn handler_of<'t>(args: &[Node<'t>], src: &[u8]) -> Option<Node<'t>> {
    let mut left = args.to_vec();
    loop {
        let last = unwrap(left.pop()?);
        let found = match last.kind() {
            "array" => {
                left = elements(last);
                None
            }
            "object" => handler_in(last, src),
            _ => Some(last),
        };
        if found.is_some() {
            return found;
        }
    }
}

/// The same for one of a list of routes.
fn handler_at<'t>(args: &[Node<'t>], nth: Option<usize>, src: &[u8]) -> Option<Node<'t>> {
    match nth {
        Some(nth) => handler_of(&[nth_of(args, nth)?], src),
        None => handler_of(args, src),
    }
}

fn nth_of<'t>(args: &[Node<'t>], nth: usize) -> Option<Node<'t>> {
    elements(unwrap(*args.first()?)).get(nth).copied()
}

/// The function that is written as a handler, also inside of what wraps it:
/// `wrap(async (req, res) => {})`.
fn function_in(value: Node, steps: usize) -> Option<Node> {
    if is_function_value(value) || value.kind() == "method_definition" {
        return Some(value);
    }
    if value.kind() != "call_expression" || steps == 0 {
        return None;
    }
    let mut found = arguments(value)
        .into_iter()
        .filter_map(|a| function_in(unwrap(a), steps - 1));
    found.next().filter(|_| found.next().is_none())
}

fn last_name(name: &str) -> String {
    let last = name.rsplit('.').next().unwrap_or(name);
    last.trim_start_matches(['_', '$']).to_ascii_lowercase()
}

/// Whether a variable is called like an application, and not like a part of one.
fn is_called_an_application(name: &str) -> bool {
    let last = last_name(name);
    last.ends_with("app") || ["application", "express", "fastify", "server"].contains(&last.as_str())
}

/// Whether what a package gives can be a router, going by its name.
fn can_be_a_router(name: &str) -> bool {
    let last = last_name(name);
    last.contains("rout") || last.ends_with("app") || last.ends_with("api") || last.ends_with("controller")
}

/// Whether a name says that it holds a path: `apiPrefix`, `ROUTES.orders`, or one of an
/// enum, `Routes.Orders`.
fn is_called_a_path(name: &str) -> bool {
    let is_big = |c: char| c.is_uppercase();
    let is_loud = |word: &str| word.contains(is_big) && !word.contains(|c: char| c.is_lowercase());
    let has_sign = |word: &str| {
        let signs = ["base", "endpoint", "path", "prefix", "url", "version"];
        let word = last_name(word);
        !word.contains("database") && signs.iter().any(|sign| word.contains(sign))
    };
    let is_of_enum = name.contains('.') && name.split('.').all(|word| word.starts_with(is_big));
    is_of_enum || name.split('.').any(|word| is_loud(word) || has_sign(word))
}

fn is_package_of_pages(module: &str) -> bool {
    let mut words = module.split(|c: char| !c.is_alphanumeric());
    !is_by_path(module) && words.any(|word| OF_PAGES.contains(&word))
}

/// Whether an import is of the program itself: `./orders`, `@/orders`, `~/orders`.
fn is_by_path(module: &str) -> bool {
    module.starts_with(['.', '/', '~', '#']) || module.starts_with("@/")
}

/// Whether a file can have a server in it: only then it is read for one.
fn can_have_one(src: &[u8]) -> bool {
    let is_sign = |at: usize| {
        let rest = &src[at + 1..];
        let follows = |word: &str, next: &[u8]| {
            rest.starts_with(word.as_bytes()) && rest.get(word.len()).is_some_and(|c| next.contains(c))
        };
        match src[at] {
            b'.' => METHODS.iter().any(|method| follows(method, b"(<")),
            // `registerOrders(app)`
            b'(' => ["api", "app", "fastify", "router", "server"]
                .iter()
                .any(|name| follows(name, b",)")),
            b'@' => follows("Module", b"("),
            b'N' => rest.starts_with(b"estFactory"),
            _ => false,
        }
    };
    (0..src.len()).any(is_sign)
}

/// Reads the servers of a file.
pub(super) fn read(root: Node, ctx: &mut Ctx) -> Routers {
    if !can_have_one(ctx.src) {
        return Routers::default();
    }
    let mut reader = Reader {
        src: ctx.src,
        places: Places::of(root, ctx.src),
        rows: HashMap::new(),
        holders: HashMap::new(),
        own: HashMap::new(),
        given: HashSet::new(),
        put: HashMap::new(),
        served: HashSet::new(),
        mounts: Vec::new(),
        routes: Vec::new(),
        loaded: Vec::new(),
        element: None,
        members: std::cell::RefCell::default(),
        ctx,
    };
    let calls = std::mem::take(&mut reader.places.calls);
    // One that others are made on begins with them, and comes after them.
    for call in calls.iter().rev() {
        reader.note_row(*call);
    }
    reader.note_holders();
    for call in &calls {
        reader.note_made(*call);
        reader.note_wrapped(*call);
    }
    for call in &calls {
        reader.note_put(*call);
        reader.note_served(*call);
    }
    for call in &calls {
        reader.note_route(*call);
    }
    let mut routers = Routers::default();
    reader.tell_nest(&calls, &mut routers);
    reader.tell(&mut routers);
    for [module, name, alias] in std::mem::take(&mut reader.loaded) {
        ctx.import(&module, &name, &alias, false);
    }
    routers
}

/// Calls in a row as `app.basePath("/v1").get("/orders", list)`, up to one of them. Each
/// goes on from what is known of the one in front, so that a long row takes no longer than
/// many short ones: a whole server can be one expression.
#[derive(Clone)]
struct Row<'t> {
    /// What the first of them is made on, or the call that makes a router.
    root: Node<'t>,
    made: Option<Made>,
    /// Whether each hands back what it is made on.
    hands_back: bool,
    /// What they put in front of everything that comes behind them.
    base: Prefix,
    /// The path of `router.route("/orders")` and that call, when only methods come behind.
    route: Option<(Node<'t>, Node<'t>)>,
    /// The path that a method was given last.
    path: Option<Node<'t>>,
}

impl<'t> Row<'t> {
    fn begin(root: Node<'t>, made: Option<Made>) -> Row<'t> {
        Row {
            root,
            made,
            hands_back: true,
            base: none(),
            route: None,
            path: None,
        }
    }

    /// Whether it begins with a call and not with a name.
    fn is_of_call(&self) -> bool {
        matches!(self.root.kind(), "call_expression" | "new_expression")
    }
}

struct Reader<'c, 's, 't> {
    ctx: &'c Ctx<'s>,
    src: &'s [u8],
    places: Places<'s, 't>,
    /// What stands in front of a call, by the id of its node.
    rows: HashMap<usize, Row<'t>>,
    /// The variable that holds what a node gives, by the id of that, and what the calls
    /// behind the node put in front of what is registered through the variable.
    holders: HashMap<usize, (Name, Prefix)>,
    /// The routers that a variable gets: more than one when two blocks declare it, or when
    /// it is given a new one. Which of them a call is on is not known.
    own: HashMap<Name, Vec<Own>>,
    /// What a function that is written in a call is given to register on.
    given: HashSet<Name>,
    /// Where a router of this file is put in this file.
    put: HashMap<Name, Vec<Home>>,
    /// Those that the file is seen to serve.
    served: HashSet<Name>,
    mounts: Vec<Mount<'t>>,
    routes: Vec<Route<'t>>,
    /// Modules that a call loads for itself, as import sites: the module, what is taken
    /// from it, and a name for that.
    loaded: Vec<[String; 3]>,
    /// The list that a call is made for each element of, by the id of its node, and the
    /// element that is looked at.
    element: Option<(usize, Node<'t>)>,
    /// The members of the objects that paths were looked up in, by the id of the object.
    members: std::cell::RefCell<HashMap<usize, HashMap<String, Node<'t>>>>,
}

impl<'s, 't> Reader<'_, 's, 't> {
    // -----------------------------------------------------------------------
    // Texts and names
    // -----------------------------------------------------------------------

    /// A text of the file, read through its constants. One that is not written at the
    /// place itself is no literal.
    fn text(&self, node: Node<'t>, steps: usize) -> Option<Prefix> {
        let Some(written) = text_of(node, self.src) else {
            let held = self.value_of(node).filter(|_| steps < MOST_STEPS)?;
            return self.text(held, steps + 1).map(|(text, _)| (text, false));
        };
        let mut whole = String::new();
        for piece in &written.pieces {
            match piece {
                Piece::Text(text) => whole.push_str(text),
                Piece::Hole(name) => {
                    let held = self.places.value(&self.places.at(name, node));
                    let held = held.and_then(|held| text_of(held, self.src)).filter(|t| t.plain);
                    match held.and_then(|t| facts::plain_text(&t.pieces)) {
                        Some(text) => whole.push_str(&text),
                        None => whole.push_str(&facts::template_key(std::slice::from_ref(piece))),
                    }
                }
            }
        }
        Some((whole, written.plain))
    }

    /// What a constant of the file holds, or a member of one: `ROUTES.orders`.
    fn value_of(&self, node: Node<'t>) -> Option<Node<'t>> {
        let (mut object, mut members) = (node, Vec::new());
        let value = loop {
            let name = dotted(object, self.src)?;
            let at = self.places.at(&name, object);
            if let Some(value) = self.places.value(&at).or_else(|| self.value_in_loop(&at)) {
                break value;
            }
            if members.len() == MOST_STEPS {
                return None;
            }
            members.push(text(object.child_by_field_name("property")?, self.src));
            object = object.child_by_field_name("object")?;
        };
        members.into_iter().rev().try_fold(value, |value, member| {
            let object = Some(value).filter(|value| value.kind() == "object")?;
            let mut known = self.members.borrow_mut();
            let members = known
                .entry(object.id())
                .or_insert_with(|| super::object_props(object, self.src));
            members.get(member).copied().map(unwrap)
        })
    }

    /// What a name of a loop stands for at the element that is looked at.
    fn value_in_loop(&self, name: &Name) -> Option<Node<'t>> {
        let (list, element) = self.element?;
        let each = self.places.each(name).filter(|each| each.list.id() == list)?;
        match each.member {
            Some(member) => object_prop(element, member, self.src).map(unwrap),
            None => Some(element),
        }
    }

    /// The list that a call is made for each element of, by the id of its node, and the
    /// elements, when they are written in the file.
    fn list_of(&self, call: Node<'t>) -> Option<(usize, Vec<Node<'t>>)> {
        if !self.places.has_loops() {
            return None;
        }
        let of_loop = |name: Node<'t>| self.places.each(&self.places.at(text(name, self.src), name));
        let list = names_used(call).into_iter().find_map(of_loop)?.list;
        let written = unwrap(list);
        let written = match written.kind() {
            "array" => written,
            _ => self.value_of(written).filter(|value| value.kind() == "array")?,
        };
        let element = |element: Node<'t>| {
            let held = self.value_of(element).filter(|value| value.kind() == "object");
            held.unwrap_or(element)
        };
        Some((
            list.id(),
            elements(written).into_iter().map(unwrap).map(element).collect(),
        ))
    }

    /// A prefix that a call is given; one that this file does not spell out stays as a
    /// hole.
    fn prefix(&self, node: Option<Node<'t>>) -> Prefix {
        let Some(node) = node.map(unwrap) else { return none() };
        let hole = || (format!("${{{}}}", expr_text(node, self.src)), false);
        self.text(node, 0).unwrap_or_else(hole)
    }

    /// The package that a name is from, and what it is called there: `express` and
    /// `Router` for `express.Router`. Nothing for what the file has itself.
    fn origin(&self, node: Node<'t>) -> Option<(String, String)> {
        if let Some((module, member)) = loaded_module(node, self.src) {
            return Some((module, member.unwrap_or_else(|| "default".to_string())));
        }
        let name = dotted(node, self.src)?;
        if self.places.is_bound(&self.places.at(&name, node)) {
            return None;
        }
        let (first, member) = name.split_once('.').unwrap_or((&name, ""));
        let (module, original) = self.ctx.import_sources.get(first)?;
        let original = match (member, original.as_str()) {
            ("", "*") => "default",
            ("", original) => original,
            (member, _) => member,
        };
        Some((module.clone(), original.to_string()))
    }

    /// What a call or a construction makes, when that takes routes.
    fn made(&self, node: Node<'t>) -> Option<Made> {
        if !matches!(node.kind(), "call_expression" | "new_expression") {
            return None;
        }
        let maker = called(node)?;
        let (module, name) = self.origin(maker).unwrap_or_default();
        match (module.as_str(), name.as_str()) {
            ("express" | "fastify" | "koa" | "polka", "default") => return Some(Made::Application),
            ("restify", "createServer") | ("@tinyhttp/app", "App") => return Some(Made::Application),
            ("@koa/router" | "koa-router" | "express-promise-router", "default") => return Some(Made::Part),
            ("hono" | "@hono/zod-openapi", "Hono" | "OpenAPIHono") | ("elysia", _) => return Some(Made::Either),
            _ => {}
        }
        if is_package_of_pages(&module) {
            return None;
        }
        // `require("express").Router` is no name.
        let written = dotted(maker, self.src).unwrap_or(name);
        match written.rsplit('.').next()? {
            _ if matches!(written.as_str(), "express" | "fastify" | "Fastify") => Some(Made::Application),
            "Router" | "KoaRouter" => Some(Made::Part),
            "Hono" | "OpenAPIHono" => Some(Made::Either),
            _ => None,
        }
    }

    /// The calls in a row that end with `node`; none when it is no call on something.
    fn row(&self, node: Node<'t>) -> Row<'t> {
        let node = unwrap(node);
        let known = self.rows.get(&node.id()).cloned();
        known.unwrap_or_else(|| Row::begin(node, None))
    }

    fn note_row(&mut self, call: Node<'t>) {
        let made = self.made(call);
        let on = method_of(call, self.src).filter(|_| made.is_none());
        let Some((object, method)) = on else {
            self.rows.insert(call.id(), Row::begin(call, made));
            return;
        };
        let args = arguments(call);
        let first = args.first().copied();
        let is_verb = http::is_route_verb(method);
        let mut row = self.row(object);
        row.hands_back &= row.made.is_some() || self.hands_back(method, call);
        if method == "basePath" {
            row.base = joined(&row.base, &self.prefix(first));
        }
        row.route = match args.as_slice() {
            [path] if method == "route" => Some((*path, call)),
            _ => row.route.filter(|_| is_verb),
        };
        if let Some(path) = first.filter(|path| is_verb && !self.paths(unwrap(*path)).is_empty()) {
            row.path = Some(path);
        }
        self.rows.insert(call.id(), row);
    }

    /// Whether a call hands back what it is made on, as those do that register something.
    /// `app.get("env")` reads a setting.
    fn hands_back(&self, method: &str, call: Node) -> bool {
        match method {
            "basePath" | "register" | "use" | "withTypeProvider" => true,
            _ => METHODS.contains(&method) && arguments(call).len() > 1,
        }
    }

    /// Which variables hold what the calls of the file give, also behind more calls: `books`
    /// in `const books = new Hono().get("/", list)`.
    fn note_holders(&mut self) {
        for (name, value) in std::mem::take(&mut self.places.held) {
            let row = self.row(value);
            if row.is_of_call() {
                let held = || (name.clone(), row.base);
                self.holders.entry(row.root.id()).or_insert_with(held);
            }
            self.holders.entry(value.id()).or_insert((name, none()));
        }
    }

    /// The variable that holds what is made at `node`, and what is put in front of what is
    /// registered through it.
    fn holder(&self, node: Node<'t>) -> (Name, Prefix) {
        let nameless = || ((self.places.around(node), format!("({}", node.start_byte())), none());
        self.holders.get(&node.id()).cloned().unwrap_or_else(nameless)
    }

    /// The router that an expression stands for, and what it puts in front of everything
    /// that is registered through it.
    fn meant(&self, node: Node<'t>, steps: usize) -> Option<(Prefix, Name)> {
        let row = self.row(node);
        if !row.hands_back {
            return None;
        }
        let (prefix, router) = match row.is_of_call() {
            true => (none(), self.holder(row.root).0),
            false => {
                let name = dotted(row.root, self.src)?;
                self.behind(self.places.at(&name, row.root), steps)
            }
        };
        Some((joined(&prefix, &row.base), router))
    }

    /// What a variable stands for: itself, or the router that it is another name for, as
    /// in `const v1 = app.basePath("/v1")`.
    fn behind(&self, name: Name, steps: usize) -> (Prefix, Name) {
        if let Some((last, others)) = self.own.get(&name).and_then(|all| all.split_last()) {
            let is_the_same = others.iter().all(|own| own.base == last.base);
            return ((last.base.0.clone(), last.base.1 && is_the_same), name);
        }
        let is_name = |v: &Node<'t>| !self.row(*v).is_of_call();
        let value = self.places.value(&name).filter(|v| steps < MOST_STEPS && is_name(v));
        let meant = value.and_then(|v| self.meant(v, steps + 1));
        meant
            .filter(|(_, router)| self.is_router(router))
            .unwrap_or((none(), name))
    }

    /// Whether what has this name takes routes, by what it is given, by its type or by
    /// what it is called.
    fn is_router(&self, router: &Name) -> bool {
        if self.own.contains_key(router) || self.given.contains(router) {
            return true;
        }
        if self.places.type_of(router).is_some_and(|t| TYPES.contains(&t)) {
            return true;
        }
        let last = router.1.rsplit('.').next().unwrap_or("");
        // `App` is a component.
        !last.starts_with(|c: char| c.is_uppercase())
            && !self.ctx.http_clients.contains_key(&router.1)
            && http::is_called_a_router(&last_name(last))
            && !self.is_of_pages(router)
    }

    /// Whether a name is one of a package of pages: `router.post("/orders", form)` of
    /// Inertia sends something.
    fn is_of_pages(&self, name: &Name) -> bool {
        let first = name.1.split('.').next().unwrap_or("");
        let imported = self
            .ctx
            .import_sources
            .get(first)
            .filter(|_| !self.places.is_bound(name));
        imported.is_some_and(|(module, _)| is_package_of_pages(module))
    }

    /// Where a method of `object` registers something, when that is a router.
    fn home(&self, object: Node<'t>) -> Option<Home> {
        let (mut prefix, on) = self.meant(object, 0)?;
        // What a list holds when the program runs is not told where it is written.
        prefix.1 &= self.element.is_none();
        self.is_router(&on).then_some(Home { prefix, on })
    }

    /// The same when only the call itself says that it registers a route.
    fn home_perhaps(&self, object: Node<'t>) -> Home {
        let (prefix, on) = self.meant(object, 0).unwrap_or_else(|| (none(), self.holder(object).0));
        Home { prefix, on }
    }

    /// Whether what is on a router is served although nothing is seen to put the router
    /// anywhere: that of an application is, that of a part and what a function is given
    /// are not.
    fn is_served(&self, router: &Name) -> bool {
        let all = self.own_of(router);
        match all.first().map(|own| own.made) {
            Some(Made::Application) if all.iter().all(|own| own.made == Made::Application) => true,
            Some(Made::Part) if all.iter().all(|own| own.made == Made::Part) => false,
            None if self.places.is_parameter(router) => false,
            _ => self.served.contains(router) || is_called_an_application(&router.1),
        }
    }

    // -----------------------------------------------------------------------
    // Reading
    // -----------------------------------------------------------------------

    /// `const orders = Router()`
    fn note_made(&mut self, call: Node<'t>) {
        let row = self.row(call);
        let Some(made) = row.made.filter(|_| row.root.id() == call.id()) else {
            return;
        };
        let (router, base) = self.holder(call);
        let options = arguments(call).first().copied().filter(|o| o.kind() == "object");
        let prefix = options.and_then(|o| object_prop(o, "prefix", self.src));
        let prefix = self.prefix(prefix.filter(|_| made != Made::Application));
        let own = Own { made, prefix, base };
        let all = self.own.entry(router).or_default();
        if all.len() < 2 || (all.len() < MOST_STEPS && !all.contains(&own)) {
            all.push(own);
        }
    }

    fn own_of(&self, router: &Name) -> &[Own] {
        self.own.get(router).map_or(&[], Vec::as_slice)
    }

    /// `app.listen(3000)`, `serve(app)`, `serve({ fetch: app.fetch })`
    fn note_served(&mut self, call: Node<'t>) {
        let args = arguments(call);
        let served = match method_of(call, self.src) {
            Some((object, "fire" | "listen")) => Some(object),
            _ => {
                let function = called(call).filter(|f| call.kind() == "call_expression" && f.kind() != "import");
                let name = function.and_then(|f| dotted(f, self.src)).unwrap_or_default();
                let is_serving = SERVES.contains(&name.rsplit('.').next().unwrap_or(""));
                args.first().copied().filter(|_| is_serving)
            }
        };
        let Some(served) = served.map(unwrap) else { return };
        let served = match served.kind() {
            "object" => object_prop(served, "fetch", self.src).unwrap_or(served),
            _ => served,
        };
        let is_fetch = served
            .child_by_field_name("property")
            .is_some_and(|p| text(p, self.src) == "fetch");
        let served = served
            .child_by_field_name("object")
            .filter(|_| is_fetch)
            .unwrap_or(served);
        self.served.extend(self.meant(served, 0).map(|(_, router)| router));
    }

    /// `export default fp(orders)` of Fastify. What this wraps does not get the prefix it is
    /// registered with, and the file that registers it cannot see that: the function loses its
    /// name, so that nothing is said about where it is.
    fn note_wrapped(&mut self, call: Node<'t>) {
        if !self.is_wrapper(call) {
            return;
        }
        let around = call.parent().and_then(|args| args.parent());
        let method = around
            .and_then(|around| method_of(around, self.src))
            .map(|(_, method)| method);
        if method == Some("register") {
            return;
        }
        let function = arguments(call).first().copied();
        if let Some(name) = function.and_then(|f| dotted(unwrap(f), self.src)) {
            self.places.forget(&name);
        }
    }

    /// Whether a call is one of `fastify-plugin`.
    fn is_wrapper(&self, call: Node<'t>) -> bool {
        let origin = called(call).and_then(|f| self.origin(f));
        origin.is_some_and(|(module, _)| module == "fastify-plugin")
    }

    /// A call that puts something into a router. In a loop over a list that is written in
    /// the file it does so for each element.
    fn note_put(&mut self, call: Node<'t>) {
        let Some((list, elements)) = self.list_of(call) else {
            return self.note_put_once(call);
        };
        for element in elements {
            self.element = Some((list, element));
            self.note_put_once(call);
        }
        self.element = None;
    }

    fn note_put_once(&mut self, call: Node<'t>) {
        let on_router = method_of(call, self.src).and_then(|(object, method)| Some((self.home(object)?, method)));
        let Some((home, method)) = on_router else {
            return self.note_given(call);
        };
        let args = arguments(call);
        match (method, args.as_slice()) {
            ("use", _) => self.note_use(call, home, &args),
            ("register", [plugin, options @ ..]) => {
                self.note_plugin(call, home, unwrap(*plugin), options.first().copied().map(unwrap));
            }
            // `app.route("/orders", orders)` of Hono
            ("route", [path, child]) if !is_function_value(unwrap(*child)) => {
                let prefix = joined(&home.prefix, &self.prefix(Some(*path)));
                self.put(*child, &[Home { prefix, on: home.on }], "", call);
            }
            // `app.group("/admin", (app) => app.get("/stats", stats))` of Elysia
            ("group" | "guard", [.., last]) if is_function_value(unwrap(*last)) => {
                let path = args.first().copied().filter(|_| method == "group");
                let prefix = joined(&home.prefix, &self.prefix(path));
                self.give(unwrap(*last), Home { prefix, on: home.on });
            }
            // `router.prefix("/tags")` of Koa
            ("prefix", [path]) => {
                let given = self.prefix(Some(*path));
                let all = self.own.get_mut(&home.on).map_or(&mut [][..], Vec::as_mut_slice);
                let is_one = all.len() == 1;
                for own in all.iter_mut().filter(|own| own.made == Made::Part) {
                    let is_first = own.prefix.0.is_empty();
                    own.prefix = (given.0.clone(), given.1 && is_first && is_one);
                }
            }
            _ => {}
        }
    }

    /// `app.use("/orders", auth, orders)`
    fn note_use(&mut self, call: Node<'t>, home: Home, args: &[Node<'t>]) {
        let (paths, children) = self.paths_in_front(args);
        let at = |path: &Prefix| Home {
            prefix: joined(&home.prefix, path),
            on: home.on.clone(),
        };
        let homes: Vec<Home> = paths.iter().map(at).collect();
        for child in children.iter().copied().map(unwrap) {
            let is_mount = |f: Node<'t>| self.origin(f).is_some_and(|(module, _)| module == "koa-mount");
            match arguments(child).as_slice() {
                // `app.use(mount("/orders", orders))` of Koa
                [path, inner] if called(child).is_some_and(is_mount) => {
                    let path = self.prefix(Some(*path));
                    self.put(*inner, &[at(&path)], "", call);
                }
                _ => self.put(child, &homes, "", call),
            }
        }
    }

    /// The paths that a call of `use` begins with, and what comes after them.
    fn paths_in_front<'n>(&self, args: &'n [Node<'t>]) -> (Vec<Prefix>, &'n [Node<'t>]) {
        let everywhere = (vec![none()], args);
        let Some((first, rest)) = args.split_first() else {
            return everywhere;
        };
        let first = unwrap(*first);
        let written = self.paths(first);
        if !written.is_empty() {
            return (written, rest);
        }
        let is_path = match first.kind() {
            "regex" => true,
            "identifier" | "member_expression" => {
                let name = dotted(first, self.src).unwrap_or_default();
                !rest.is_empty() && !can_be_a_router(&name) && is_called_a_path(&name)
            }
            _ => false,
        };
        match is_path {
            true => (vec![self.prefix(Some(first))], rest),
            false => everywhere,
        }
    }

    /// The paths that are written at a node: one, or a list of them.
    fn paths(&self, node: Node<'t>) -> Vec<Prefix> {
        let list = match node.kind() {
            "array" => elements(node),
            _ => vec![node],
        };
        let paths: Vec<Prefix> = list.iter().filter_map(|path| self.text(unwrap(*path), 0)).collect();
        let paths = Some(paths).filter(|paths| paths.len() == list.len());
        paths
            .unwrap_or_default()
            .into_iter()
            .flat_map(with_and_without)
            .collect()
    }

    /// `app.register(orders, { prefix: "/orders" })` of Fastify
    fn note_plugin(&mut self, call: Node<'t>, home: Home, plugin: Node<'t>, options: Option<Node<'t>>) {
        let mut prefix = match options {
            None => none(),
            Some(options) if options.kind() == "object" => match object_prop(options, "prefix", self.src) {
                Some(prefix) => self.prefix(Some(prefix)),
                None => (String::new(), !has_spread(options)),
            },
            Some(_) => (String::new(), false),
        };
        let mut plugin = plugin;
        for _ in 0..MOST_STEPS {
            if self.is_wrapper(plugin) {
                // What this wraps registers on the application itself, without the prefix.
                prefix = none();
                let Some(inner) = arguments(plugin).first().copied() else {
                    return;
                };
                plugin = unwrap(inner);
            } else if let Some(held) = self.value_of(plugin) {
                plugin = held;
            } else {
                break;
            }
        }
        let home = Home {
            prefix: joined(&home.prefix, &prefix),
            on: home.on,
        };
        match is_function_value(plugin) {
            true => self.give(plugin, home),
            false => self.put(plugin, &[home], fact::GIVEN, call),
        }
    }

    /// What a function registers that is written in the call is on the router at `home`.
    fn give(&mut self, function: Node<'t>, home: Home) {
        if let Some(name) = self.places.first_parameter(function) {
            self.given.insert(name.clone());
            self.put.entry(name).or_default().push(home);
        }
    }

    /// `registerOrders(app)`, `load({ app, db })`, `new Orders(app)`: what the function
    /// registers on the router that it is given is where that router is.
    fn note_given(&mut self, call: Node<'t>) {
        let Some(function) = called(call) else { return };
        let mut values = Vec::new();
        for arg in arguments(call).into_iter().map(unwrap) {
            match arg.kind() {
                "object" => values.extend(elements(arg).into_iter().filter_map(|m| match m.kind() {
                    "pair" => m.child_by_field_name("value").map(unwrap),
                    _ => Some(m).filter(|m| m.kind() == "shorthand_property_identifier"),
                })),
                _ => values.push(arg),
            }
        }
        let router_at = |value: Node<'t>| match value.kind() {
            "identifier" | "member_expression" => self.home(value),
            "shorthand_property_identifier" => {
                let (prefix, on) = self.behind(self.places.at(text(value, self.src), value), 0);
                self.is_router(&on).then_some(Home { prefix, on })
            }
            _ => None,
        };
        let homes: Vec<Home> = values.into_iter().filter_map(router_at).collect();
        if homes.is_empty() {
            return;
        }
        let Some(target) = self.function_elsewhere(function) else {
            return;
        };
        // Which of two the function means is not told.
        let is_sure = homes.len() == 1;
        for home in homes {
            self.mounts.push(Mount {
                call,
                home,
                target: target.clone(),
                detail: fact::GIVEN,
                is_sure,
            });
        }
    }

    /// A function as the resolver finds it: one of this file or of another one, and none
    /// of a package.
    fn function_elsewhere(&mut self, function: Node<'t>) -> Option<String> {
        // `[addOrders, addUsers].forEach((add) => add(app))`
        let function = self
            .value_of(function)
            .filter(|_| self.element.is_some())
            .unwrap_or(function);
        if let Some(alias) = self.load(function) {
            return Some(alias);
        }
        let name = dotted(function, self.src)?;
        let at = self.places.at(&name, function);
        if self.places.is_definition(&at) || name.starts_with("this.") {
            return Some(name);
        }
        let (module, _) = self.origin(function)?;
        is_by_path(&module).then_some(name)
    }

    /// A name for what `require("./orders")` and `import("./orders")` load, which have
    /// none in the file.
    fn load(&mut self, node: Node<'t>) -> Option<String> {
        let (module, member) = loaded_module(node, self.src)?;
        if !is_by_path(&module) && !can_be_a_router(&module) {
            return None;
        }
        let member = member.unwrap_or_else(|| "*".to_string());
        let known = self.loaded.iter().find(|l| l[0] == module && l[1] == member);
        if let Some([_, _, alias]) = known {
            return Some(alias.clone());
        }
        let stem = module.rsplit('/').next().unwrap_or(&module);
        // No name of the file begins with a number.
        let alias = format!("{}_{}", self.loaded.len() + 1, sanitise(stem));
        self.loaded.push([module, member, alias.clone()]);
        Some(alias)
    }

    /// Notes what `child` stands for as put at each of `homes`.
    fn put(&mut self, child: Node<'t>, homes: &[Home], detail: &'static str, call: Node<'t>) {
        let mut found = Vec::new();
        self.add_children(child, true, detail == fact::GIVEN, 0, &mut found);
        for child in found {
            match child {
                Child::Here(router) => self.put.entry(router).or_default().extend(homes.iter().cloned()),
                Child::Elsewhere(target, is_sure) => {
                    self.mounts.extend(homes.iter().map(|home| Mount {
                        call,
                        home: home.clone(),
                        target: target.clone(),
                        detail,
                        is_sure,
                    }));
                }
            }
        }
    }

    /// What an expression stands for where a router is expected. A function is one only
    /// when it `is_given` a router.
    fn add_children(&mut self, node: Node<'t>, is_direct: bool, is_given: bool, steps: usize, found: &mut Vec<Child>) {
        if steps > MOST_STEPS {
            return;
        }
        let node = unwrap(node);
        if let Some(alias) = self.load(node) {
            return found.push(Child::Elsewhere(alias, is_direct));
        }
        let meant = self.meant(node, 0).map(|(_, router)| router);
        if let Some(router) = meant.filter(|r| self.own.contains_key(r) || self.given.contains(r)) {
            return found.push(Child::Here(router));
        }
        match node.kind() {
            "array" => {
                for element in elements(node) {
                    self.add_children(element, is_direct, is_given, steps + 1, found);
                }
            }
            "identifier" | "member_expression" => {
                if let Some(value) = self.value_of(node) {
                    return self.add_children(value, is_direct, is_given, steps + 1, found);
                }
                let written = dotted(node, self.src).unwrap_or_default();
                let is_function = self.places.is_definition(&self.places.at(&written, node));
                let is_imported = self.is_from_elsewhere(node, &written);
                if is_imported || (is_function && is_given) {
                    found.push(Child::Elsewhere(written, is_direct));
                } else if let Some(class) = self.class_of(node.child_by_field_name("object")) {
                    // `new Orders().router`. Which of its routers is meant is not told.
                    found.push(Child::Elsewhere(format!("{class}()"), false));
                }
            }
            "call_expression" => {
                let Some(function) = called(node) else { return };
                if let Some((object, "middleware" | "routes")) = method_of(node, self.src) {
                    // `app.use(router.routes())` of Koa
                    return self.add_children(object, is_direct, is_given, steps + 1, found);
                }
                if let Some(alias) = self.load(function) {
                    // `require("./orders")(db)`
                    return found.push(Child::Elsewhere(format!("{alias}()"), is_direct));
                }
                let written = dotted(function, self.src).unwrap_or_default();
                let is_function = self.places.is_definition(&self.places.at(&written, function));
                if is_function || written.starts_with("this.") || self.is_from_elsewhere(function, &written) {
                    found.push(Child::Elsewhere(format!("{written}()"), is_direct));
                } else if let Some((object, method)) = method_of(node, self.src) {
                    // `new Orders(db).getRouter()`
                    if let Some(class) = self.class_of(Some(object)) {
                        found.push(Child::Elsewhere(format!("{class}().{method}()"), is_direct));
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether another file can have what is `written` at `node`. Most of what packages
    /// give is no router.
    fn is_from_elsewhere(&self, node: Node<'t>, written: &str) -> bool {
        let origin = self.origin(node);
        origin.is_some_and(|(module, _)| is_by_path(&module) || can_be_a_router(written))
    }

    /// The class of an object, when it is one of the program: `Orders` for
    /// `new Orders(db)` and for a variable that holds that.
    fn class_of(&self, object: Option<Node<'t>>) -> Option<String> {
        let object = unwrap(object?);
        let made = match object.kind() {
            "new_expression" => object,
            _ => self.value_of(object).filter(|v| v.kind() == "new_expression")?,
        };
        let class = called(made)?;
        let name = dotted(class, self.src)?;
        let is_here = self.places.is_definition(&self.places.at(&name, class));
        let is_ours = is_here || self.origin(class).is_some_and(|(module, _)| is_by_path(&module));
        is_ours.then_some(name)
    }

    /// A call that registers a route.
    fn note_route(&mut self, call: Node<'t>) {
        let Some((object, method)) = method_of(call, self.src) else {
            return;
        };
        let args = arguments(call);
        match (method, args.as_slice()) {
            ("route", [options]) => self.note_described(call, object, unwrap(*options)),
            // `app.on(["PUT", "PATCH"], "/orders", save)` of Hono
            ("on", [methods, path, _, ..]) => {
                let methods = self.methods(*methods);
                let is_http = !methods.is_empty() && methods.iter().all(|m| http::is_http_verb(m));
                if let Some(home) = self.home(object).filter(|_| is_http) {
                    self.add_route(call, None, home, methods, self.paths(unwrap(*path)));
                }
            }
            // `app.openapi(createRoute({ method: "get", path: "/orders" }), list)` of Hono
            ("openapi", [route, _, ..]) => {
                let route = unwrap(*route);
                let made = self.value_of(route).unwrap_or(route);
                let options = arguments(made).first().copied().filter(|o| o.kind() == "object");
                let (Some(options), Some(home)) = (options, self.home(object)) else {
                    return;
                };
                let field = |name: &str| object_prop(options, name, self.src).map(unwrap);
                if let (Some(method), Some(path)) = (field("method"), field("path")) {
                    self.add_route(call, None, home, self.methods(method), self.paths(path));
                }
            }
            (verb, _) if http::is_route_verb(verb) => self.note_verb(call, object, verb, &args),
            _ => {}
        }
    }

    /// The methods that are written at a node, in capital letters.
    fn methods(&self, node: Node<'t>) -> Vec<String> {
        let written = self.paths(unwrap(node)).into_iter();
        written.map(|(method, _)| method.to_ascii_uppercase()).collect()
    }

    /// `app.get("/orders", auth, list)`, `router.route("/orders").get(list).post(add)`
    fn note_verb(&mut self, call: Node<'t>, object: Node<'t>, verb: &str, args: &[Node<'t>]) {
        let before = self.row(object);
        let (path, handlers, object) = match (before.route, args) {
            (Some((path, route)), _) => {
                let router = method_of(route, self.src).map(|(router, _)| router);
                (path, args, router.unwrap_or(object))
            }
            (None, [name, path, rest @ ..]) if self.is_named(*name, *path) => (*path, rest, object),
            (None, [first, rest @ ..]) => match self.paths(unwrap(*first)).is_empty() {
                false => (*first, rest, object),
                // Hono takes the path of the call in front: `app.get("/orders", list).post(add)`.
                true => match before.path {
                    Some(path) => (path, args, object),
                    None => return,
                },
            },
            _ => return,
        };
        // `router.post("/orders", { name })` of a page sends something.
        if handler_of(handlers, self.src).is_none() {
            return;
        }
        let home = match self.home(object) {
            Some(home) => home,
            None if before.route.is_some() && self.ctx.role(object) != Role::HttpClient => self.home_perhaps(object),
            None if self.answers(object, handlers) => self.home_perhaps(object),
            None => return,
        };
        let paths = self.paths(unwrap(path));
        self.add_route(call, None, home, vec![http::verb_method(verb)], paths);
    }

    /// `router.get("order", "/orders/:id", show)`: Koa takes a name in front.
    fn is_named(&self, name: Node<'t>, path: Node<'t>) -> bool {
        let is_path = |node: Node<'t>| self.text(unwrap(node), 0).map(|(text, _)| text.starts_with('/'));
        is_path(name) == Some(false) && is_path(path) == Some(true)
    }

    /// Whether a call registers a route although nothing says that `object` is a router:
    /// the function that it is given answers a request.
    fn answers(&self, object: Node<'t>, handlers: &[Node<'t>]) -> bool {
        let root = self.row(object).root;
        let is_of_package = self.origin(root).is_some_and(|(module, _)| !is_by_path(&module));
        let is_of_page = matches!(text(root, self.src), "$" | "jQuery");
        let function = handler_of(handlers, self.src).and_then(|h| function_in(h, MOST_WRAPPERS));
        let first = function.and_then(|f| self.places.first_parameter(f));
        let is_bound = dotted(root, self.src).is_some_and(|name| self.ctx.http_clients.contains_key(&name));
        !is_of_package && !is_of_page && !is_bound && first.is_some_and(|(_, name)| REQUESTS.contains(&name.as_str()))
    }

    /// `fastify.route({ method: "GET", url: "/orders", handler: list })`; Hapi writes
    /// `path`, and takes a list of them too.
    fn note_described(&mut self, call: Node<'t>, object: Node<'t>, options: Node<'t>) {
        let is_list = options.kind() == "array";
        let list = if is_list { elements(options) } else { vec![options] };
        let described = list.into_iter().enumerate().filter(|(_, o)| o.kind() == "object");
        for (nth, options) in described {
            let field = |name: &str| object_prop(options, name, self.src).map(unwrap);
            let (Some(method), Some(path)) = (field("method"), field("url").or_else(|| field("path"))) else {
                continue;
            };
            let methods = match self.methods(method) {
                methods if methods.is_empty() || methods.iter().any(|m| m == "*") => vec!["ANY".to_string()],
                methods => methods,
            };
            let home = self.home(object).unwrap_or_else(|| self.home_perhaps(object));
            let nth = is_list.then_some(nth);
            self.add_route(call, nth, home, methods, self.paths(path));
        }
    }

    fn add_route(&mut self, call: Node<'t>, nth: Option<usize>, home: Home, methods: Vec<String>, paths: Vec<Prefix>) {
        // `app.get("view engine")` reads a setting; a route starts with a slash.
        let is_known = self.own.contains_key(&home.on) || self.given.contains(&home.on);
        let is_known = is_known || self.places.type_of(&home.on).is_some();
        let is_route = |(path, _): &Prefix| {
            path.starts_with('/') || path.starts_with("${") || path == "*" || (path.is_empty() && is_known)
        };
        let paths: Vec<Prefix> = paths.into_iter().filter(is_route).collect();
        if !paths.is_empty() && !methods.is_empty() {
            self.routes.push(Route {
                call,
                nth,
                home,
                methods,
                paths,
            });
        }
    }

    // -----------------------------------------------------------------------
    // Telling
    // -----------------------------------------------------------------------

    /// Every way from a router outwards, as far as this file goes: the prefix that its
    /// routes get, and the last router on the way.
    fn ways(&self, router: &Name) -> Vec<Home> {
        let mut found = Vec::new();
        self.add_ways(router, none(), &mut vec![router.clone()], &mut found);
        found
    }

    fn add_ways(&self, router: &Name, inner: Prefix, way: &mut Vec<Name>, found: &mut Vec<Home>) {
        let homes = self.put.get(router).map_or(&[][..], Vec::as_slice);
        for (nth, prefix) in self.own_prefixes(router).iter().enumerate() {
            if nth > 0 && found.len() > MOST_STEPS {
                break;
            }
            let inner = joined(prefix, &inner);
            let mut goes_on = false;
            for home in homes {
                if found.len() > MOST_STEPS || way.len() > MOST_STEPS || way.contains(&home.on) {
                    continue;
                }
                goes_on = true;
                way.push(home.on.clone());
                self.add_ways(&home.on, joined(&home.prefix, &inner), way, found);
                way.pop();
            }
            if !goes_on {
                found.push(Home {
                    prefix: inner,
                    on: router.clone(),
                });
            }
        }
    }

    /// What the routers of a name put in front of everything that is on them. None of it is
    /// certain when that, or where they are put, can be another one for each of them.
    fn own_prefixes(&self, router: &Name) -> Vec<Prefix> {
        let all = self.own_of(router);
        let mut prefixes: Vec<Prefix> = Vec::new();
        for own in all {
            if !prefixes.contains(&own.prefix) {
                prefixes.push(own.prefix.clone());
            }
        }
        let is_one = all.len() < 2 || (prefixes.len() == 1 && !self.put.contains_key(router));
        for prefix in &mut prefixes {
            prefix.1 &= is_one;
        }
        if prefixes.is_empty() {
            prefixes.push(none());
        }
        prefixes
    }

    /// The ways of something that is registered at `home`.
    fn ways_from(&self, home: &Home) -> Vec<Home> {
        let mut ways = self.ways(&home.on);
        for way in &mut ways {
            way.prefix = joined(&way.prefix, &home.prefix);
        }
        ways
    }

    /// The router on which something is registered. `key` is that of the fact that is
    /// meant, when the lines have several.
    fn on(&self, way: &Home, key: &str) -> Said {
        Said {
            kind: fact::API_ROUTER,
            key: self.places.written(&way.on),
            detail: key.to_string(),
            target: String::new(),
            literal: self.is_served(&way.on),
        }
    }

    /// Everything that the calls say, by the ids of their nodes.
    fn tell(&self, routers: &mut Routers) {
        for mount in &self.mounts {
            let ways = self.ways_from(&mount.home);
            let registered = routers.calls.entry(mount.call.id()).or_default();
            for way in &ways {
                registered.others.push(Said {
                    kind: fact::API_MOUNT,
                    key: way.prefix.0.clone(),
                    detail: mount.detail.to_string(),
                    target: mount.target.clone(),
                    literal: mount.is_sure && way.prefix.1,
                });
                let on = self.on(way, if ways.len() > 1 { &way.prefix.0 } else { "" });
                registered.add(on);
            }
        }
        let mut names = HashSet::new();
        for route in &self.routes {
            let registered = routers.calls.entry(route.call.id()).or_default();
            let ways = self.ways_from(&route.home);
            let mut said = Vec::new();
            for path in &route.paths {
                for way in &ways {
                    let key = facts::join_route(&joined(&way.prefix, path).0, "");
                    for method in &route.methods {
                        said.push(Said {
                            kind: fact::API_EXPOSE,
                            key: key.clone(),
                            detail: method.clone(),
                            target: String::new(),
                            literal: path.1 && way.prefix.1,
                        });
                    }
                    registered.add(self.on(way, if ways.len() > 1 { &key } else { "" }));
                }
            }
            let handler = handler_at(&arguments(route.call), route.nth, self.src);
            let function = handler.and_then(|h| function_in(h, MOST_WRAPPERS));
            registered.routes.push(Told {
                nth: route.nth,
                handler: function.map(|_| self.name_of(route, ways.first(), &mut names)),
                said,
            });
        }
        self.tell_prefixes(routers);
    }

    /// A name for the function that handles a route where it is registered: `GET_orders_id`
    /// for `GET /orders/:id`. The router is in front when there is no path, or when the
    /// file has that name already.
    fn name_of(&self, route: &Route, way: Option<&Home>, taken: &mut HashSet<String>) -> String {
        let prefix = way.map_or_else(none, |way| way.prefix.clone());
        let path = joined(&prefix, &route.paths[0]).0;
        let name = sanitise(&format!("{} {path}", route.methods.join(" ")));
        let router = route.home.on.1.rsplit('.').next().filter(|r| !r.starts_with('('));
        let whole = router.map_or(name.clone(), |router| format!("{}_{name}", sanitise(router)));
        let has_path = !path.trim_matches('/').is_empty();
        let short = has_path.then_some(name);
        let more = (2..).map(|n| format!("{whole}_{n}"));
        let mut names = short.into_iter().chain([whole.clone()]).chain(more);
        names.find(|name| taken.insert(name.clone())).unwrap_or_default()
    }

    /// Says which prefixes the routers of this file have here, and into which router they
    /// are put, for the routes that other files register on them.
    fn tell_prefixes(&self, routers: &mut Routers) {
        let mut own: Vec<&Name> = self
            .own
            .keys()
            .filter(|(place, name)| *place == 0 && !name.starts_with('('))
            .collect();
        own.sort();
        for router in own {
            let base = self.behind(router.clone(), 0).0;
            for Home { prefix, on } in self.ways(router) {
                let prefix = joined(&prefix, &base);
                if prefix.0.is_empty() && on == *router && self.is_served(router) {
                    continue;
                }
                routers.told.push(Said {
                    kind: fact::API_ROUTER,
                    key: self.places.written(router),
                    detail: prefix.0,
                    target: self.places.written(&on),
                    literal: prefix.1,
                });
            }
        }
    }
}

/// The names in what a call is given, without those in functions, and the name of what it
/// calls.
fn names_used(call: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut left = arguments(call);
    left.extend(called(call).filter(|f| f.kind() == "identifier"));
    while let Some(node) = left.pop() {
        if node.kind() == "identifier" {
            found.push(node);
        } else if !is_function_value(node) {
            let mut c = node.walk();
            left.extend(node.named_children(&mut c));
        }
    }
    found
}

/// Facts from a call that registers a route or puts one router into another. False for
/// any other call.
pub(super) fn call_facts(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) -> bool {
    let Some(registered) = ctx.routers.calls.get(&call.id()).cloned() else {
        return false;
    };
    let at = lines_of(call);
    for route in &registered.routes {
        if let Some(id) = define_handler(call, args, route, ctx, scope) {
            ctx.say(&route.said, &id, at);
            continue;
        }
        let recorded = ctx.out.facts.len();
        ctx.say(&route.said, scope.owner_id, at);
        if let Some(handler) = handler_at(args, route.nth, ctx.src) {
            ctx.about(handler, recorded, kind::FUNCTION);
        }
    }
    ctx.say(&registered.others, scope.owner_id, at);
    !registered.routes.is_empty()
}

/// The symbol of a function that handles a route where it is registered, with the whole
/// registration as its text.
fn define_handler(call: Node, args: &[Node], route: &Told, ctx: &mut Ctx, scope: &Scope) -> Option<String> {
    let handler = handler_at(args, route.nth, ctx.src)?;
    let one = route.nth.and_then(|nth| nth_of(args, nth));
    let extent = one.map_or_else(|| extent_of(call, ctx.src), Extent::of);
    let def = FunctionDef {
        func: function_in(handler, MOST_WRAPPERS)?,
        name: route.handler.as_deref()?,
        kind: kind::FUNCTION,
        extent,
        sig_start: extent.first.start_byte(),
        is_test: false,
    };
    Some(define_function(def, ctx, scope))
}

/// Where a call registers a route: the whole statement, or `get("/", list)` alone when
/// other calls stand in front of it.
fn extent_of<'t>(call: Node<'t>, src: &[u8]) -> Extent<'t> {
    let object = |call: Node<'t>| method_of(call, src).map(|(object, _)| object);
    let is_path = |call: &Node<'t>| method_of(*call, src).is_some_and(|(_, method)| method == "route");
    let front = object(call);
    let front = front.filter(is_path).and_then(object).or(front);
    let first = match front.is_some_and(|front| front.kind() == "call_expression") {
        true => called(call).and_then(|f| f.child_by_field_name("property")),
        false => call.parent().filter(|p| p.kind() == "expression_statement"),
    };
    Extent {
        first: first.unwrap_or(call),
        last: call,
    }
}

/// Visits a call that registers one route with a function for a handler. False for any
/// other call. What else the route is given runs for it alone, and belongs to the symbol of
/// the handler: `auth`, `validate(schema)`.
pub(super) fn visit_route(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) -> bool {
    let registered = ctx.routers.calls.get(&call.id());
    let Some(
        [Told {
            handler: Some(name), ..
        }],
    ) = registered.map(|r| r.routes.as_slice())
    else {
        return false;
    };
    let route = symbol_id(ctx.path, &format!("{}.{name}", scope.qn), kind::FUNCTION);
    let given = Scope {
        owner_id: &route,
        caller_id: &route,
        ..*scope
    };
    ctx.references(args, &given);
    if ctx.depth < MAX_DEPTH {
        ctx.depth += 1;
        for (part, scope) in [("function", scope), ("arguments", &given)] {
            if let Some(part) = call.child_by_field_name(part) {
                visit(part, ctx, scope);
            }
        }
        ctx.depth -= 1;
    }
    true
}

/// Says what the routers of the file are for other files.
pub(super) fn tell_prefixes(module: &str, ctx: &mut Ctx) {
    let told = std::mem::take(&mut ctx.routers.told);
    ctx.say(&told, module, (1, 1));
}

impl Ctx<'_> {
    fn say(&mut self, said: &[Said], owner: &str, at: (i64, i64)) {
        for s in said {
            let site = fact_site(self.path, owner, s.kind, &s.key, &s.detail, at, s.literal);
            self.out.facts.push(fact_about(&s.target, site));
        }
    }
}
