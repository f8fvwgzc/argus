//! Ktor's routes: `routing { route("/orders") { get("/{id}") { ... } } }`, and
//! functions that extend `Route`, which somebody else puts under a path.

use super::router::{Handler, Router};
use super::routes::{verb, Path, UNKNOWN_PREFIX};
use super::syntax::{self, last_segment, Chain, Link};
use super::{Call, Ctx, Reader};
use argus_core::fact;
use tree_sitter::Node;

pub(super) const PACKAGES: &[&str] = &[
    "io.ktor.server.routing",
    "io.ktor.routing",
    "io.ktor.server.resources",
    "io.ktor.resources",
];

const ROUTING: &[&str] = &["io.ktor.server.routing", "io.ktor.routing"];

/// Blocks of these register no routes: they answer one, or set something up.
const NO_ROUTES: &[&str] = &[
    "install",
    "intercept",
    "webSocket",
    "webSocketRaw",
    "sse",
    "static",
    "staticFiles",
    "staticResources",
    "staticZip",
    "singlePageApplication",
    "swaggerUI",
    "openAPI",
    "launch",
];

/// Whether a function extending this type registers routes.
pub(super) fn is_route(name: &str) -> bool {
    matches!(name, "Route" | "Routing" | "RoutingRoot" | "RootRoute")
}

impl<'a> Reader<'a> {
    /// The router of a function that extends `Route`. `Routing` is the root
    /// itself; under which path a `Route` is, only the caller says.
    pub(super) fn route_function(&mut self, function: Node<'a>) -> Option<usize> {
        if !self.uses.ktor_server {
            return None;
        }
        let ty = syntax::receiver_type(function, self.text)?;
        self.router_of_type(&ty.name)
    }

    /// `get<Orders> { }` without parentheses, which the grammar takes for two
    /// comparisons: `(get < Orders) > { }`. Returns its block.
    pub(super) fn typed_route(&mut self, node: Node<'a>, ctx: &Ctx<'a>) -> Option<Node<'a>> {
        let sides = |n: Node<'a>, sign: &str| {
            let is_sign = n.kind() == "binary_expression"
                && n.child_by_field_name("operator")
                    .is_some_and(|o| syntax::slice(o, self.text) == sign);
            let (left, right) = (n.child_by_field_name("left")?, n.child_by_field_name("right")?);
            is_sign.then_some((left, right))
        };
        let (inner, block) = sides(node, ">")?;
        let (name, ty) = sides(inner, "<")?;
        if block.kind() != "lambda_literal" || name.kind() != "identifier" {
            return None;
        }
        let link = Link {
            name: syntax::slice(name, self.text),
            is_call: true,
            args: Vec::new(),
            lambda: Some(block),
            types: vec![ty],
            lines: self.src.lines(node),
        };
        if !is_verb(link.name) {
            return None;
        }
        let chain = Chain {
            root: None,
            links: vec![link],
        };
        self.ktor_route(&Call { chain: &chain, at: 0 }, ctx);
        Some(block)
    }

    fn router_of_type(&mut self, ty: &str) -> Option<usize> {
        if !is_route(last_segment(ty)) {
            return None;
        }
        self.imports.from(ty, ROUTING)?;
        if last_segment(ty) == "Route" {
            self.add_router(Path::new(UNKNOWN_PREFIX, false), None)
        } else {
            self.add_router(Path::new("", true), None)
        }
    }

    pub(super) fn ktor_route(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Ctx<'a> {
        let link = call.link();
        let block = link.block();
        let on = |router: Option<usize>| Ctx { router, ..*ctx };
        if link.name == "routing" && block.is_some() && self.imports.from("routing", ROUTING).is_some() {
            return on(self.add_router(Path::new("", true), None));
        }
        let router = if call.is_bare() {
            ctx.router.or_else(|| self.loose_router(call))
        } else {
            // `route.get("/x") { }` on a parameter of type `Route`.
            let ty = self.receiver_type(call, ctx);
            ty.and_then(|t| self.router_of_type(&t))
        };
        let Some(router) = router else { return *ctx };
        let Router { prefix, method } = self.routers[router].clone();
        if self.functions.contains(link.name) && !self.route_functions.contains(link.name) {
            return *ctx;
        }
        match link.name {
            "route" if block.is_some() => {
                let path = match link.arg(0, &["path"]) {
                    Some(p) => prefix.join(&self.ktor_path(p, ctx)),
                    None => prefix,
                };
                let method = self.http_method(link.arg(1, &["method"])).or(method);
                on(self.add_router(path, method))
            }
            "method" if block.is_some() => {
                let method = self.http_method(link.arg(0, &["method"])).or(method);
                on(self.add_router(prefix, method))
            }
            "handle" if block.is_some() => {
                let method = method.unwrap_or("ANY");
                self.expose_at(&prefix, method, &Handler::Inline, link.lines, ctx);
                on(None)
            }
            name if is_verb(name) => {
                let path = self.verb_path(call, &prefix, ctx);
                let last = link.args.last().map(|a| a.value);
                let handler = match last {
                    _ if block.is_some() => Some(Handler::Inline),
                    Some(last) if syntax::method_reference(last, self.text).is_some() => Some(self.handler(last, ctx)),
                    // `get("/orders", listOrders)` with a block in a variable.
                    Some(last) if link.args.len() == 2 && last.kind() == "identifier" => {
                        Some(Handler::Named(syntax::slice(last, self.text).to_string()))
                    }
                    _ => None,
                };
                if let (Some(path), Some(handler)) = (path, handler) {
                    self.expose_at(&path, verb(name).unwrap_or("ANY"), &handler, link.lines, ctx);
                }
                on(None)
            }
            name if NO_ROUTES.contains(&name) => on(None),
            _ => {
                if block.is_none() && call.is_bare() && ctx_is_statement(call, ctx) && self.may_be_routes(link.name) {
                    let target = link.name;
                    self.fact(
                        (ctx.owner, link.lines),
                        fact::API_MOUNT,
                        &prefix.key,
                        "",
                        prefix.sure,
                        target,
                    );
                }
                // `authenticate { get("/x") { } }` and other blocks around routes.
                on(Some(router))
            }
        }
    }

    /// A router for `get("/x") { }` in a block whose receiver is not written
    /// here (`val orders: Route.() -> Unit = { ... }`).
    fn loose_router(&mut self, call: &Call<'a, '_>) -> Option<usize> {
        let link = call.link();
        let has_path = link
            .arg(0, &["path"])
            .is_some_and(|a| matches!(a.kind(), "string_literal"));
        let registers = link.name == "route" || is_verb(link.name);
        if !registers || !has_path || link.block().is_none() || self.functions.contains(link.name) {
            return None;
        }
        self.imports.from(link.name, ROUTING)?;
        self.add_router(Path::new(UNKNOWN_PREFIX, false), None)
    }

    fn ktor_path(&self, node: Node<'a>, ctx: &Ctx<'a>) -> Path {
        Path::of(&self.scope.eval(node, ctx.frame))
    }

    /// The path of `get("/x") { }`, `get { }` and `get<Orders> { }`. `None` when
    /// it is written on a class of another file.
    fn verb_path(&self, call: &Call<'a, '_>, prefix: &Path, ctx: &Ctx<'a>) -> Option<Path> {
        let link = call.link();
        let first = link.arg(0, &["path"]).filter(|a| !syntax::is_lambda(*a));
        if let Some(path) = first.filter(|a| syntax::method_reference(*a, self.text).is_none()) {
            return Some(prefix.join(&self.ktor_path(path, ctx)));
        }
        match link.types.first() {
            Some(ty) => {
                let name = match syntax::type_of(*ty, self.text) {
                    Some(ty) => ty.name,
                    None => syntax::one_line(*ty, self.text),
                };
                Some(prefix.join(&self.resource_path(last_segment(&name))?))
            }
            None => Some(prefix.clone()),
        }
    }

    /// The path of a class with `@Resource("/orders")`, below the one of the
    /// class its `parent` is of.
    fn resource_path(&self, ty: &str) -> Option<Path> {
        let mut index = *self.class_names.get(ty)?;
        let mut path: Option<Path> = None;
        for _ in 0..16 {
            let class = &self.classes[index];
            let resource = class.annotations.iter().find(|a| {
                self.imports
                    .from(a.name, &["io.ktor.resources", "io.ktor.server.locations"])
                    .is_some()
                    && matches!(last_segment(a.name), "Resource" | "Location")
            })?;
            let own = Path::of(&self.annotation_text(resource.arg(&["value", "path"])?, self.class_frames[index]));
            path = Some(match path {
                Some(below) => own.join(&below),
                None => own,
            });
            let parent = class.fields.iter().find_map(|f| {
                let outer = class.outer?;
                let is_outer = f.ty.as_ref()?.simple() == self.classes[outer].name;
                is_outer.then_some(outer)
            });
            match parent {
                Some(outer) => index = outer,
                None => return path,
            }
        }
        None
    }

    /// Whether a function called between routes may register more of them: it
    /// extends `Route` in this file, or it is of another file of the project.
    fn may_be_routes(&self, name: &str) -> bool {
        if self.route_functions.contains(name) {
            return true;
        }
        let of_library = self.imports.path(name).is_some_and(|p| {
            ["io.ktor.", "kotlin.", "kotlinx.", "java.", "javax.", "org.slf4j."]
                .iter()
                .any(|l| p.starts_with(l))
        });
        let of_language = matches!(name, "println" | "print" | "error" | "require" | "check" | "TODO");
        name.starts_with(char::is_lowercase) && !of_library && !of_language
    }
}

fn ctx_is_statement(call: &Call, ctx: &Ctx) -> bool {
    ctx.is_statement && call.chain.links.len() == call.at + 1
}

/// Ktor's functions for the HTTP methods are in small letters.
fn is_verb(name: &str) -> bool {
    name.chars().all(|c| c.is_ascii_lowercase()) && verb(name).is_some_and(|v| v != "TRACE")
}
