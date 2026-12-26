//! The routers and applications of a Python file, and what is put into them
//! under a prefix: `include_router` of FastAPI, `mount` and `Mount` of
//! Starlette, `register_blueprint` of Flask.
//!
//! What is put into a router of the same file gives its routes the prefix right
//! here. Of a router in another file, or one that a function makes, a fact says
//! that its routes get the prefix, and the resolver joins the two.

use super::given::Given;
use super::strings::{dotted, expr_text};
use super::{is_http_verb, lines, route_methods, text, Args, Ctx, Scope};
use crate::facts::{self, fact_about, fact_site};
use argus_core::fact;
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// Classes whose objects take routes.
const CLASSES: &[&str] = &[
    "APIRouter",
    "Blueprint",
    "FastAPI",
    "Flask",
    "Quart",
    "Router",
    "Starlette",
];

/// Those of them that serve nothing until they are put into an application.
const PARTS: &[&str] = &["APIRouter", "Blueprint", "Router"];

/// What a parameter or an imported name is called that holds a router.
const USUAL_NAMES: &[&str] = &["api", "app", "application", "blueprint", "router"];

/// Applications that only hand out files.
const ONLY_FILES: &str = "StaticFiles";

/// Most steps from one router to the one it is put into, and most ways to it.
const MOST_STEPS: usize = 12;

/// A router in a variable of the file: the place of the scope that has the
/// name (0 is the file), and the name as it is used, `router` or `self.router`.
pub(super) type Router = (usize, String);

/// A prefix, and whether it is written as a plain string.
type Prefix = (String, bool);

/// The routers of one file.
#[derive(Default)]
pub(super) struct Routers {
    /// What a router gives to everything that is registered on it.
    own: HashMap<Router, Prefix>,
    /// Routers that are made of one of the [`PARTS`].
    parts: HashSet<Router>,
    /// Where a router of this file is put in this file.
    put: HashMap<Router, Vec<Home>>,
    /// Functions of the file that make a router.
    makers: HashSet<String>,
    /// Whether the file has several routers that something of another file can
    /// be meant by, so that the name of the router has to be told.
    are_several: bool,
    /// Whether the file imports FastAPI or Starlette: only there `Route` and
    /// `Mount` are what they say.
    is_web: bool,
}

/// Where something is registered: under which prefix, and on which router.
/// Without one it is on something that has no name, such as `Starlette(routes=[...])`
/// that a function returns.
#[derive(Clone, Debug, PartialEq)]
struct Home {
    prefix: Prefix,
    on: Option<Router>,
    /// Flask: the prefix takes the place of the one that the blueprint has.
    replaces_own: bool,
}

/// What is put into a router.
enum Child {
    /// One of this file.
    Here(Router),
    /// Something that the resolver finds by what is written, and whether it is
    /// written at that place itself.
    Elsewhere(String, bool),
}

fn joined(outer: &Prefix, inner: &Prefix) -> Prefix {
    let text = match (outer.0.as_str(), inner.0.as_str()) {
        (outer, "" | "/") => outer.to_string(),
        (outer, inner) => facts::join_route(outer, inner),
    };
    (text, outer.1 && inner.1)
}

/// The last name of what a call calls.
fn callee<'s>(call: Node, src: &'s [u8]) -> &'s str {
    let function = call.child_by_field_name("function");
    let name = function.and_then(|f| f.child_by_field_name("attribute").or(Some(f)));
    name.map_or("", |n| text(n, src))
}

/// What a method is called on: `app` in `app.mount("/v1", v1)`.
fn receiver(call: Node) -> Option<Node> {
    call.child_by_field_name("function")?.child_by_field_name("object")
}

/// Whether an import is one of FastAPI or Starlette.
pub(super) fn is_web(import: Node, src: &[u8]) -> bool {
    let mut words = text(import, src).split(|c: char| !c.is_alphanumeric() && c != '_');
    words.any(|word| matches!(word, "fastapi" | "starlette"))
}

/// Whether a name says that it holds a router, and no application.
fn is_called_a_part(name: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase();
    last.contains("router") || last.contains("blueprint") || last == "bp" || last.ends_with("_bp")
}

/// Whether a call makes a router or puts something into one, going by the name.
pub(super) fn is_about_routers(call: Node, src: &[u8]) -> bool {
    let name = callee(call, src);
    let puts = [
        "Mount",
        "Route",
        "add_api_route",
        "include_router",
        "mount",
        "register_blueprint",
    ];
    CLASSES.contains(&name) || puts.contains(&name)
}

impl Routers {
    /// Whether a function of this file that a call calls makes a router.
    pub(super) fn makes_one(&self, call: Node, src: &[u8]) -> bool {
        !self.makers.is_empty() && self.makers.contains(callee(call, src))
    }

    /// Whether a call can be given a router of this file, a parameter or an
    /// imported one: `add_routes(app)`. What makes an object of a class registers
    /// nothing as a rule: `TestClient(app)`.
    pub(super) fn is_given_one(&self, call: Node, src: &[u8]) -> bool {
        if callee(call, src).starts_with(|c: char| c.is_uppercase()) {
            return false;
        }
        let args = Args::of(call, src);
        let mut names = args.values().filter_map(|n| dotted(n, src));
        names.any(|name| {
            let last = name.rsplit('.').next().unwrap_or(&name);
            USUAL_NAMES.contains(&last) || self.own.keys().any(|(_, own)| *own == name)
        })
    }
}

/// Whether an assignment can give a router a second name: `api_router = router`.
pub(super) fn is_alias(assignment: Node) -> bool {
    let is = |field: &str, kinds: &[&str]| {
        let side = assignment.child_by_field_name(field);
        side.is_some_and(|side| kinds.contains(&side.kind()))
    };
    is("left", &["identifier"]) && is("right", &["identifier", "attribute"])
}

/// Reads the routers of a file. `calls` are its calls that have to do with them,
/// `decorators` the calls of its decorators, `aliases` what [`is_alias`] says.
pub(super) fn read(calls: &[Node], decorators: &[Node], aliases: &[Node], is_web: bool, ctx: &mut Ctx) {
    if calls.is_empty() {
        return;
    }
    ctx.routers.is_web = is_web;
    let mut calls = calls.to_vec();
    calls.sort_by_key(Node::start_byte);
    let mut named = BTreeSet::new();
    for call in &calls {
        if CLASSES.contains(&callee(*call, ctx.src)) {
            let home = home_of(*call, ctx);
            if let Some(router) = home.on.clone().filter(|_| home.prefix.0.is_empty()) {
                let own = own_prefix(*call, ctx);
                ctx.routers.own.insert(router.clone(), own);
                if PARTS.contains(&callee(*call, ctx.src)) {
                    ctx.routers.parts.insert(router.clone());
                }
                named.insert(router);
            }
            // `Starlette(routes=routes)`
            if let Some(routes) = Args::of(*call, ctx.src).keyword("routes") {
                link(routes, home, ctx);
            }
            if let Some(maker) = function_around(*call, ctx.src) {
                ctx.routers.makers.insert(maker.to_string());
            }
        } else if let Some((child, home)) = put(*call, ctx) {
            named.extend(home.on.clone());
            link(child, home, ctx);
        }
    }
    for alias in aliases {
        let side = |field| alias.child_by_field_name(field);
        let (Some(name), Some(router)) = (side("left"), side("right")) else {
            continue;
        };
        let (Some(name), Some(router)) = (router_at(name, ctx), router_at(router, ctx)) else {
            continue;
        };
        let is_new = name != router && !ctx.routers.own.contains_key(&name);
        if is_new && ctx.routers.own.contains_key(&router) {
            if ctx.routers.parts.contains(&router) {
                ctx.routers.parts.insert(name.clone());
            }
            ctx.routers.own.insert(name.clone(), (String::new(), true));
            let home = Home {
                prefix: (String::new(), true),
                on: Some(name),
                replaces_own: false,
            };
            ctx.routers.put.entry(router).or_default().push(home);
        }
    }
    for decorator in decorators {
        named.extend(receiver(*decorator).and_then(|on| router_at(on, ctx)));
    }
    let outermost: BTreeSet<Router> = named
        .into_iter()
        .flat_map(|router| ways(&router, &ctx.routers))
        .filter_map(|home| home.on)
        .filter(|(scope, _)| *scope == 0)
        .collect();
    ctx.routers.are_several = outermost.len() > 1;
}

/// The name of the outermost function around a node.
fn function_around<'s>(node: Node, src: &'s [u8]) -> Option<&'s str> {
    let mut name = None;
    let mut at = node;
    while let Some(around) = at.parent() {
        if around.kind() == "function_definition" {
            name = around.child_by_field_name("name").map(|n| text(n, src));
        }
        at = around;
    }
    name
}

/// Notes where the routers of this file are that `child` stands for.
fn link(child: Node, home: Home, ctx: &mut Ctx) {
    for child in children(child, ctx) {
        if let Child::Here(router) = child {
            ctx.routers.put.entry(router).or_default().push(home.clone());
        }
    }
}

/// What `APIRouter(prefix="/books")` and `Blueprint(..., url_prefix="/books")`
/// give to their routes. `FastAPI(root_path="/proxy")` is what a server in front
/// of it has taken away, and changes nothing that is served here.
fn own_prefix(call: Node, ctx: &mut Ctx) -> Prefix {
    let keyword = match callee(call, ctx.src) {
        "APIRouter" => "prefix",
        "Blueprint" => "url_prefix",
        _ => return (String::new(), true),
    };
    given_prefix(Args::of(call, ctx.src).keyword(keyword), ctx)
}

/// A prefix that a call is given; one that this file does not spell out stays
/// as a hole.
fn given_prefix(node: Option<Node>, ctx: &mut Ctx) -> Prefix {
    let Some(node) = node else {
        return (String::new(), true);
    };
    if let Some(known) = ctx.key_of(node, None) {
        return known;
    }
    if node.kind() == "identifier" {
        let held = ctx.reader(node).value(node);
        if let Some((prefix, _)) = held.and_then(|held| ctx.key_of(held, None)) {
            return (prefix, false);
        }
    }
    (format!("${{{}}}", expr_text(node, ctx.src)), false)
}

/// The router in a variable, as `router` or `self.router`.
fn router_at(node: Node, ctx: &mut Ctx) -> Option<Router> {
    let name = dotted(node, ctx.src)?;
    let scope = ctx.given(node).place_of(&name, node.start_byte());
    Some((scope, name))
}

/// Where the router, the list or the route at `node` is put by what is written
/// around it: `app = ...`, `routes=[...]` of a `Mount`, `app.mount("/v1", ...)`.
fn home_of(node: Node, ctx: &mut Ctx) -> Home {
    let mut prefix = (String::new(), true);
    let mut on = None;
    let mut at = node;
    while let Some(around) = at.parent() {
        match around.kind() {
            "list"
            | "tuple"
            | "expression_list"
            | "parenthesized_expression"
            | "list_splat"
            | "binary_operator"
            | "conditional_expression"
            | "argument_list" => {}
            "keyword_argument" => {
                let name = around.child_by_field_name("name").map_or("", |n| text(n, ctx.src));
                if !matches!(name, "app" | "routes") {
                    break;
                }
            }
            "assignment" => {
                let target = around.child_by_field_name("left");
                on = target.and_then(|t| router_at(t, ctx));
                break;
            }
            "call" => match callee(around, ctx.src) {
                "Mount" if ctx.routers.is_web => {
                    let path = Args::of(around, ctx.src).get(0, "path");
                    prefix = joined(&given_prefix(path, ctx), &prefix);
                }
                // `app.mount("/v1", Starlette(routes=[...]))`
                "mount" if ctx.routers.is_web => {
                    let path = Args::of(around, ctx.src).get(0, "path");
                    prefix = joined(&given_prefix(path, ctx), &prefix);
                    on = receiver(around).and_then(|r| router_at(r, ctx));
                    break;
                }
                // `routes.append(Route(...))`
                "append" | "extend" | "insert" => {
                    on = receiver(around).and_then(|r| router_at(r, ctx));
                    break;
                }
                name if CLASSES.contains(&name) => {}
                _ => break,
            },
            _ => break,
        }
        at = around;
    }
    Home {
        prefix,
        on,
        replaces_own: false,
    }
}

/// What a call puts into a router, and where that is.
fn put<'t>(call: Node<'t>, ctx: &mut Ctx) -> Option<(Node<'t>, Home)> {
    let args = Args::of(call, ctx.src);
    let on = |ctx: &mut Ctx| receiver(call).and_then(|r| router_at(r, ctx));
    match callee(call, ctx.src) {
        "include_router" => {
            let home = Home {
                prefix: given_prefix(args.keyword("prefix"), ctx),
                on: on(ctx),
                replaces_own: false,
            };
            Some((args.get(0, "router")?, home))
        }
        "register_blueprint" => {
            let prefix = args.keyword("url_prefix");
            let home = Home {
                prefix: given_prefix(prefix, ctx),
                on: on(ctx),
                replaces_own: prefix.is_some(),
            };
            Some((args.get(0, "blueprint")?, home))
        }
        "mount" if ctx.routers.is_web || is_between_routers(call, &args, ctx) => {
            let prefix = given_prefix(args.get(0, "path"), ctx);
            let home = Home {
                prefix,
                on: on(ctx),
                replaces_own: false,
            };
            Some((args.get(1, "app")?, home)).filter(|(_, home)| is_path(&home.prefix.0))
        }
        "Mount" if ctx.routers.is_web => {
            let around = home_of(call, ctx);
            let prefix = joined(&around.prefix, &given_prefix(args.get(0, "path"), ctx));
            let child = args.get(1, "app").or_else(|| args.keyword("routes"))?;
            Some((child, Home { prefix, ..around }))
        }
        _ => None,
    }
}

/// Whether `mount` can be that of an application in a file that does not import
/// FastAPI itself: both sides come from other files, or are known to be routers.
fn is_between_routers(call: Node, args: &Args, ctx: &mut Ctx) -> bool {
    let mut is_one = |node: Option<Node>| {
        let name = node.and_then(|n| n.child_by_field_name("function").unwrap_or(n).into());
        let Some(name) = name.and_then(|n: Node| dotted(n, ctx.src).map(|name| (n, name))) else {
            return false;
        };
        let router = router_at(name.0, ctx);
        router.is_some_and(|r| ctx.routers.own.contains_key(&r))
            || !ctx.given(name.0).is_variable(&name.1, name.0.start_byte())
    };
    is_one(receiver(call)) && is_one(args.get(1, "app"))
}

/// `session.mount("https://", adapter)` puts no routes anywhere.
fn is_path(prefix: &str) -> bool {
    prefix.is_empty() || prefix.starts_with('/') || prefix.starts_with("${")
}

/// What an expression stands for where a router is expected.
fn children(node: Node, ctx: &mut Ctx) -> Vec<Child> {
    let mut found = Vec::new();
    add_children(node, true, 0, ctx, &mut found);
    found
}

fn add_children(node: Node, is_direct: bool, steps: usize, ctx: &mut Ctx, found: &mut Vec<Child>) {
    if steps > MOST_STEPS {
        return;
    }
    match node.kind() {
        "identifier" | "attribute" => {
            let Some(name) = dotted(node, ctx.src) else {
                // `Books().router`
                return add_holder(node.child_by_field_name("object"), ctx, found);
            };
            let object = node.child_by_field_name("object");
            if let Some(things) = object.and_then(|object| ctx.reader(object).each(object)) {
                // `for module in (books, loans): app.include_router(module.router)`
                let member = name.split_once('.').map_or("", |(_, member)| member);
                for thing in things {
                    let Some(module) = dotted(thing, ctx.src) else { continue };
                    if !ctx.given(thing).is_variable(&module, thing.start_byte()) {
                        found.push(Child::Elsewhere(format!("{module}.{member}"), false));
                    }
                }
                return;
            }
            let things = ctx.reader(node).each(node);
            if let Some(things) = things {
                // `for router in [books.router, loans.router]:`
                for thing in things {
                    add_children(thing, false, steps + 1, ctx, found);
                }
                return;
            }
            let value = ctx.reader(node).value(node);
            let Some(value) = value else {
                // Of a parameter nothing is known; what is left is imported.
                if !ctx.given(node).is_variable(&name, node.start_byte()) {
                    found.push(Child::Elsewhere(name, is_direct));
                } else if let Some(object) = object {
                    // `books = Books()`, and then `books.router`
                    let made = ctx.reader(object).value(object);
                    add_holder(made, ctx, found);
                }
                return;
            };
            found.extend(router_at(node, ctx).map(Child::Here));
            let makes = value.kind() == "call" && !CLASSES.contains(&callee(value, ctx.src));
            if makes || matches!(value.kind(), "identifier" | "attribute") {
                add_children(value, is_direct, steps + 1, ctx, found);
            }
        }
        "call" => {
            let function = node.child_by_field_name("function").and_then(|f| dotted(f, ctx.src));
            let name = callee(node, ctx.src);
            if name == ONLY_FILES || CLASSES.contains(&name) {
                // The routes of a router that is made right here climb to it.
            } else if name.ends_with("Middleware") {
                // `WSGIMiddleware(flask_app)` hands on to what it wraps.
                if let Some(wrapped) = Args::of(node, ctx.src).get(0, "app") {
                    add_children(wrapped, is_direct, steps + 1, ctx, found);
                }
            } else if let Some(function) = function {
                found.push(Child::Elsewhere(format!("{function}()"), is_direct));
            }
        }
        _ => {}
    }
}

/// The class of an object that holds a router: `Books()`. Which of its routers is
/// meant is not told, so it is not sure.
fn add_holder(object: Option<Node>, ctx: &Ctx, found: &mut Vec<Child>) {
    let Some(call) = object.filter(|o| o.kind() == "call") else {
        return;
    };
    let name = call.child_by_field_name("function").and_then(|f| dotted(f, ctx.src));
    let is_class = callee(call, ctx.src).starts_with(|c: char| c.is_uppercase());
    if let Some(name) = name.filter(|_| is_class) {
        found.push(Child::Elsewhere(format!("{name}()"), false));
    }
}

/// Every way from a router outwards, as far as this file goes: the prefix that
/// its routes get, and the last router on the way.
fn ways(router: &Router, routers: &Routers) -> Vec<Home> {
    let mut found = Vec::new();
    add_ways(
        router,
        (String::new(), true),
        &mut vec![router.clone()],
        routers,
        &mut found,
    );
    found
}

fn add_ways(router: &Router, inner: Prefix, way: &mut Vec<Router>, routers: &Routers, found: &mut Vec<Home>) {
    let none = (String::new(), true);
    let with_own = joined(routers.own.get(router).unwrap_or(&none), &inner);
    let homes = routers.put.get(router).map_or(&[][..], Vec::as_slice);
    let mut goes_on = false;
    for home in homes {
        if found.len() > MOST_STEPS || home.on.as_ref().is_some_and(|on| way.contains(on)) {
            continue;
        }
        goes_on = true;
        let prefix = match home.replaces_own {
            true => joined(&home.prefix, &inner),
            false => joined(&home.prefix, &with_own),
        };
        match &home.on {
            Some(on) if way.len() < MOST_STEPS => {
                way.push(on.clone());
                add_ways(on, prefix, way, routers, found);
                way.pop();
            }
            on => found.push(Home {
                prefix,
                on: on.clone(),
                replaces_own: false,
            }),
        }
    }
    if !goes_on {
        found.push(Home {
            prefix: with_own,
            on: Some(router.clone()),
            replaces_own: false,
        });
    }
}

/// The ways of something that is registered at `home`.
fn ways_from(home: Home, routers: &Routers) -> Vec<Home> {
    let Some(on) = &home.on else {
        return vec![home];
    };
    let outer = ways(on, routers).into_iter().map(|way| Home {
        prefix: joined(&way.prefix, &home.prefix),
        ..way
    });
    outer.collect()
}

/// Facts from a call that puts a router into another one, or a route.
pub(super) fn call_facts(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let name = callee(call, ctx.src);
    if matches!(name, "Route" | "add_api_route") {
        return route_facts(call, ctx, scope);
    }
    if let Some((child, home)) = put(call, ctx) {
        let detail = if home.replaces_own { fact::REPLACES } else { "" };
        return mount_facts(child, home, detail, call, ctx, scope);
    }
    if CLASSES.contains(&name) {
        // `Starlette(routes=routes)` with the list of another file.
        if let Some(routes) = Args::of(call, ctx.src).keyword("routes") {
            let home = home_of(call, ctx);
            mount_facts(routes, home, "", call, ctx, scope);
        }
        return;
    }
    if scope.locals.is_none() && ctx.routers.makers.contains(name) {
        // `app = create_app()`: who mounts `app` mounts what the function makes.
        let home = home_of(call, ctx);
        let is_put = home.on.as_ref().is_some_and(|on| ctx.routers.put.contains_key(on));
        if home.on.is_some() && !is_put {
            add_mounts(&[home], &format!("{name}()"), "", true, call, ctx, scope);
        }
    }
    give_facts(call, ctx, scope);
}

/// `add_routes(v1)`: what the function registers on the router that it is given
/// is where that router is.
fn give_facts(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let function = call.child_by_field_name("function").and_then(|f| dotted(f, ctx.src));
    let Some(function) = function.filter(|_| ctx.routers.is_given_one(call, ctx.src)) else {
        return;
    };
    let mut given = Vec::new();
    // Which of two the function means is not told. One that another call makes is
    // not seen to be a router.
    let mut is_sure = true;
    for value in Args::of(call, ctx.src).values() {
        let Some(router) = router_at(value, ctx) else {
            is_sure &= value.kind() != "call";
            continue;
        };
        let is_usual = || {
            let last = router.1.rsplit('.').next().unwrap_or(&router.1);
            USUAL_NAMES.contains(&last)
        };
        if ctx.routers.own.contains_key(&router) || is_usual() {
            given.push(router);
        } else {
            is_sure &= !is_called_a_part(&router.1);
        }
    }
    is_sure &= given.len() == 1;
    for router in given {
        let ways = ways(&router, &ctx.routers);
        add_mounts(&ways, &function, fact::GIVEN, is_sure, call, ctx, scope);
    }
}

/// `routers = [books.router, loans.router]`: who takes the list takes them all.
pub(super) fn list_facts(statement: Node, ctx: &mut Ctx, scope: &Scope) {
    let assignment = statement.named_child(0).filter(|a| a.kind() == "assignment");
    let field = |name| assignment.and_then(|a| a.child_by_field_name(name));
    let (Some(target), Some(list)) = (field("left"), field("right")) else {
        return;
    };
    if scope.locals.is_some() || scope.in_class || !matches!(list.kind(), "list" | "tuple") {
        return;
    }
    let mut c = list.walk();
    let things: Vec<Node> = list.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
    let is_router = |thing: &Node| dotted(*thing, ctx.src).is_some_and(|name| is_called_a_part(&name));
    if things.is_empty() || !things.iter().all(is_router) {
        return;
    }
    let Some(on) = router_at(target, ctx) else { return };
    let home = Home {
        prefix: (String::new(), true),
        on: Some(on),
        replaces_own: false,
    };
    for thing in things {
        mount_facts(thing, home.clone(), "", thing, ctx, scope);
    }
}

/// Facts for the routers of other files that `child` stands for and that are put
/// at `home`. `detail` is that of the facts.
fn mount_facts(child: Node, home: Home, detail: &str, at: Node, ctx: &mut Ctx, scope: &Scope) {
    for child in children(child, ctx) {
        if let Child::Elsewhere(target, is_direct) = child {
            let ways = ways_from(home.clone(), &ctx.routers);
            add_mounts(&ways, &target, detail, is_direct, at, ctx, scope);
        }
    }
}

fn add_mounts(ways: &[Home], target: &str, detail: &str, is_sure: bool, at: Node, ctx: &mut Ctx, scope: &Scope) {
    for way in ways {
        let mount = fact_site(
            ctx.path,
            scope.owner_id,
            fact::API_MOUNT,
            &way.prefix.0,
            detail,
            lines(at),
            is_sure && way.prefix.1,
        );
        ctx.out.facts.push(fact_about(target, mount));
        let key = if ways.len() > 1 { way.prefix.0.as_str() } else { "" };
        tell_router(way, key, at, ctx, scope);
    }
}

/// `Route("/books", list_books)` of Starlette and `app.add_api_route("/books",
/// list_books)` of FastAPI.
fn route_facts(call: Node, ctx: &mut Ctx, scope: &Scope) {
    let args = Args::of(call, ctx.src);
    let home = match callee(call, ctx.src) {
        "Route" if ctx.routers.is_web => home_of(call, ctx),
        "add_api_route" => Home {
            prefix: (String::new(), true),
            on: receiver(call).and_then(|r| router_at(r, ctx)),
            replaces_own: false,
        },
        _ => return,
    };
    let (Some(path), Some(handler)) = (args.get(0, "path"), args.get(1, "endpoint")) else {
        return;
    };
    let Some((route, literal)) = ctx.key_of(path, scope.locals).filter(|(r, _)| is_path(r)) else {
        return;
    };
    let target = dotted(handler, ctx.src).unwrap_or_default();
    let last = target.rsplit('.').next().unwrap_or("");
    let methods = match args.keyword("methods") {
        // A class answers to the methods that it has.
        None if last.starts_with(|c: char| c.is_uppercase()) => vec!["ANY".to_string()],
        _ => route_methods(&args, ctx.src),
    };
    let ways = ways_from(home, &ctx.routers);
    for way in &ways {
        let (key, is_sure) = joined_route(&way.prefix, &route);
        for method in methods.iter().filter(|m| *m == "ANY" || is_http_verb(m)) {
            let literal = literal && is_sure;
            let route = fact_site(
                ctx.path,
                scope.owner_id,
                fact::API_EXPOSE,
                &key,
                method,
                lines(call),
                literal,
            );
            ctx.out.facts.push(fact_about(&target, route));
        }
        tell_router(way, if ways.len() > 1 { &key } else { "" }, call, ctx, scope);
    }
}

/// The whole route of `route` under a prefix. One of which nothing is written
/// here, `@router.get("")`, gets its path where the router is put in.
fn joined_route(prefix: &Prefix, route: &str) -> Prefix {
    let is_open = prefix.0.is_empty() && route.is_empty();
    (facts::join_route(&prefix.0, route), prefix.1 && !is_open)
}

/// Says which router something is registered on, when the file leaves a doubt or
/// imports the router, or when the router serves nothing by itself. `key` is that
/// of the fact that is meant, when these lines have several.
fn tell_router(way: &Home, key: &str, at: Node, ctx: &mut Ctx, scope: &Scope) {
    let Some(router) = &way.on else { return };
    let is_served = is_served(router, at, ctx);
    let is_imported = !ctx.given(at).is_variable(&router.1, at.start_byte());
    let is_in_doubt = router.0 != 0 || ctx.routers.are_several || scope.locals.is_some() || is_imported;
    if is_in_doubt || !is_served {
        let name = match imported_under(router, at, ctx) {
            Some(original) => original,
            None => written(router, ctx.given(at)),
        };
        ctx.fact(scope.owner_id, fact::API_ROUTER, &name, key, lines(at), is_served);
    }
}

/// The router of another module that a variable of the file holds under a name of
/// its own: `agents.router` for `router = agents.router` after `from . import agents`.
fn imported_under(router: &Router, at: Node, ctx: &mut Ctx) -> Option<String> {
    if router.0 != 0 || ctx.routers.own.contains_key(router) {
        return None;
    }
    let value = ctx.reader(at).held(&router.1, at.start_byte())?;
    let original = dotted(value, ctx.src).filter(|_| value.kind() == "attribute")?;
    let module = original.split('.').next()?;
    let binds = |i: &argus_core::ImportSite| {
        let local = if i.alias.is_empty() { &i.name } else { &i.alias };
        local == module
    };
    ctx.out.imports.iter().any(binds).then_some(original)
}

/// A router as the key of a fact tells it.
fn written((scope, name): &Router, given: &Given) -> String {
    if *scope == 0 {
        return name.clone();
    }
    let class = given.class(*scope);
    if !class.is_empty() {
        let member = name.split_once('.').map_or(name.as_str(), |(_, member)| member);
        return format!("{class}().{member}");
    }
    match given.is_unknown(*scope, name) {
        true => format!("{}({name})", given.function(*scope)),
        false => format!("{}()", given.outermost_function(*scope)),
    }
}

/// Whether what is on a router is served although nothing is seen to put the
/// router anywhere: an application is, a list of routes, a part of an application
/// and what a function is given are not.
fn is_served(router: &Router, at: Node, ctx: &mut Ctx) -> bool {
    if ctx.routers.own.contains_key(router) {
        return !ctx.routers.parts.contains(router);
    }
    let (scope, name) = router;
    if *scope != 0 && ctx.given(at).is_unknown(*scope, name) {
        return false;
    }
    let value = ctx.reader(at).held(name, at.start_byte());
    let is_list = value.is_some_and(|v| matches!(v.kind(), "list" | "tuple" | "binary_operator"));
    !is_list && !is_called_a_part(name)
}

/// Says which prefixes the routers of this file have here, and into which router
/// they are put, for the routes that other files register on them.
pub(super) fn tell_prefixes(module: &str, ctx: &mut Ctx) {
    let mut routers: Vec<&Router> = ctx.routers.own.keys().filter(|(scope, _)| *scope == 0).collect();
    routers.sort();
    let mut told = Vec::new();
    for router in routers {
        for Home { prefix, on, .. } in ways(router, &ctx.routers) {
            let is_itself = on.as_ref() == Some(router);
            if prefix.0.is_empty() && is_itself && !ctx.routers.parts.contains(router) {
                continue;
            }
            let on = match (&on, &ctx.given) {
                (Some(on), Some(given)) => written(on, given),
                _ => "()".to_string(),
            };
            let kind = fact::API_ROUTER;
            let site = fact_site(ctx.path, module, kind, &router.1, &prefix.0, (1, 1), prefix.1);
            told.push(fact_about(&on, site));
        }
    }
    ctx.out.facts.append(&mut told);
}

impl Ctx<'_> {
    /// What the names of the file are given, read with any node of its tree.
    pub(super) fn given(&mut self, node: Node) -> &Given {
        self.reader(node).given
    }

    /// A route decorator on the symbol `def_id`. `object` is what the decorator
    /// was called on (`app`, `router`, `bp`). Tells whether it is one.
    pub(super) fn expose(
        &mut self,
        at: Node,
        object: Node,
        methods: &[String],
        route: Option<Node>,
        scope: &Scope,
        def_id: &str,
    ) -> bool {
        let Some((route, literal)) = route.and_then(|n| self.key_of(n, scope.locals)) else {
            return false;
        };
        // `@mock.patch("pkg.mod.name")` has the same shape; a route starts with a slash.
        if !is_path(&route) {
            return false;
        }
        let router = router_at(object, self);
        if route.is_empty() && !router.as_ref().is_some_and(|r| self.routers.own.contains_key(r)) {
            return false;
        }
        let home = Home {
            prefix: (String::new(), true),
            on: router.clone(),
            replaces_own: false,
        };
        let scope = &Scope {
            owner_id: def_id,
            user_id: def_id,
            ..*scope
        };
        let ways = ways_from(home, &self.routers);
        for way in &ways {
            let (key, is_sure) = joined_route(&way.prefix, &route);
            for method in methods {
                self.fact(def_id, fact::API_EXPOSE, &key, method, lines(at), literal && is_sure);
            }
            tell_router(way, if ways.len() > 1 { &key } else { "" }, at, self, scope);
            // `v1.include_router(books)` here, and `app.include_router(books)` in
            // another file: the route is in both places.
            let Some(router) = router.as_ref().filter(|r| r.0 == 0 && way.on.as_ref() != Some(*r)) else {
                continue;
            };
            let is_whole = way.on.as_ref().is_none_or(|on| is_served(on, at, self));
            if let Some(own) = self.routers.own.get(router).filter(|_| !is_whole) {
                let (key, is_sure) = joined_route(own, &route);
                for method in methods {
                    let site = fact_site(
                        self.path,
                        def_id,
                        fact::API_DOCUMENTED,
                        &key,
                        method,
                        lines(at),
                        literal && is_sure,
                    );
                    self.out.facts.push(fact_about(&router.1, site));
                }
            }
        }
        true
    }
}
