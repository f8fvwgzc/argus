//! Spring's routes written as code: `route(GET("/x"), handler::list)`, the
//! builder `route().GET("/x", handler::list).build()`, and Kotlin's
//! `router { "/api".nest { GET("/x", handler::list) } }`.

use super::routes::{verb, Path};
use super::syntax::{self, Link};
use super::{Call, Ctx, Reader};
use argus_core::fact;
use tree_sitter::Node;

pub(super) const PACKAGES: &[&str] = &[
    "org.springframework.web.reactive.function.server",
    "org.springframework.web.servlet.function",
];

/// What the code inside a block registers its routes on.
#[derive(Debug, Clone)]
pub(super) struct Router {
    pub prefix: Path,
    /// The HTTP method all its routes have, when one is given around them.
    pub method: Option<&'static str>,
}

/// Longer prefixes are not followed: nobody writes them, and a file made to
/// nest blocks ten thousand deep must not take forever.
const PREFIX: usize = 2_000;

/// Who answers a route.
pub(super) enum Handler<'a> {
    /// A symbol of this file, by its id.
    Here(&'a str),
    /// A method that may be in another file, as written or with the type of the
    /// variable it is called on (`OrderHandler.list`).
    Named(String),
    /// A block where the route is written.
    Inline,
}

/// What a predicate says: `GET("/x").and(accept(JSON))`.
#[derive(Default)]
struct Predicate {
    routes: Vec<(&'static str, Path)>,
    paths: Vec<Path>,
    methods: Vec<&'static str>,
}

impl Predicate {
    /// The routes it describes: the ones of `GET("/x")`, or each path with
    /// each method.
    fn routes(self) -> Vec<(&'static str, Path)> {
        if !self.routes.is_empty() {
            return self.routes;
        }
        let methods = if self.methods.is_empty() {
            vec!["ANY"]
        } else {
            self.methods
        };
        self.paths
            .iter()
            .flat_map(|p| methods.iter().map(|m| (*m, p.clone())))
            .collect()
    }
}

/// Conditions of a route that are no path and no method.
const CONDITIONS: &[&str] = &[
    "accept",
    "contentType",
    "headers",
    "param",
    "queryParam",
    "pathExtension",
    "all",
    "version",
    "method",
    "methods",
    "path",
    "pathPrefix",
];

impl<'a> Reader<'a> {
    /// Reads a call that may register a route, and returns where its arguments
    /// and its block are: on the same router, on a nested one, or on none.
    pub(super) fn route_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Ctx<'a> {
        let inside = if self.uses.spring_router {
            self.spring_route(call, ctx)
        } else if self.uses.ktor_server {
            self.ktor_route(call, ctx)
        } else {
            *ctx
        };
        Ctx {
            is_statement: false,
            ..inside
        }
    }

    pub(super) fn add_router(&mut self, prefix: Path, method: Option<&'static str>) -> Option<usize> {
        if prefix.key.len() > PREFIX {
            return None;
        }
        self.routers.push(Router { prefix, method });
        Some(self.routers.len() - 1)
    }

    /// The prefix of the routes written here. A function that returns routes
    /// may be put under a path by its caller, except a `@Bean`.
    fn spring_prefix(&self, ctx: &Ctx<'a>) -> Path {
        match ctx.router {
            Some(r) => self.routers[r].prefix.clone(),
            None if ctx.bean => Path::new("", true),
            None => Path::given(),
        }
    }

    fn spring_route(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Ctx<'a> {
        let link = call.link();
        let outside = Ctx { router: None, ..*ctx };
        let on = |router: Option<usize>| Ctx { router, ..*ctx };
        match link.name {
            "router" | "coRouter" if call.is_bare() && link.block().is_some() => {
                if self.imports.from(link.name, PACKAGES).is_none() {
                    return outside;
                }
                let prefix = self.spring_prefix(ctx);
                on(self.add_router(prefix, None))
            }
            // `beans { bean { router { ... } } }`
            "bean" if call.is_bare() && self.imports.uses("org.springframework.context.support") => {
                Ctx { bean: true, ..outside }
            }
            "route" | "andRoute" if link.args.len() == 2 => {
                let predicate = self.predicate(vec![link.args[0].value], ctx);
                let handler = self.handler(link.args[1].value, ctx);
                self.expose(predicate.routes(), &handler, link.lines, ctx);
                outside
            }
            "nest" | "andNest" => self.nested(call, ctx),
            // The builder's `.path("/orders", b -> b.GET(...))`.
            "path" if link.args.len() == 2 => {
                let path = Path::of(&self.scope.eval(link.args[0].value, ctx.frame));
                let prefix = self.spring_prefix(ctx).join(&path);
                self.mount(link.args[1].value, &prefix, link.lines, ctx);
                on(self.add_router(prefix, None))
            }
            "add" | "and" | "andOther" => {
                let starts = call.chain.links.first().map_or("", |l| l.name);
                let on_router = matches!(starts, "route" | "nest" | "RouterFunctions") || call.is_bare();
                let is_condition = |n: Node<'a>| {
                    let chain = syntax::chain(n, self.text);
                    chain
                        .links
                        .iter()
                        .any(|l| CONDITIONS.contains(&l.name) || is_verb_call(l))
                };
                if let Some(other) = link.arg(0, &[]).filter(|n| on_router && !is_condition(*n)) {
                    let prefix = self.spring_prefix(ctx);
                    self.mount(other, &prefix, link.lines, ctx);
                }
                *ctx
            }
            // `(GET("/x") and accept(JSON)).invoke(handler::list)`
            "invoke" | "" if call.at > 0 || call.chain.root.is_some() => {
                let predicate = self.predicate_before(call, ctx);
                let handler = match link.lambda {
                    Some(_) => Handler::Inline,
                    None => match link.arg(0, &[]) {
                        Some(h) => self.handler(h, ctx),
                        None => return *ctx,
                    },
                };
                self.expose(predicate.routes(), &handler, link.lines, ctx);
                outside
            }
            _ if is_verb_call(link) => {
                self.spring_verb(call, ctx);
                outside
            }
            _ => *ctx,
        }
    }

    /// `GET("/x", handler::list)`, `GET("/x") { ... }`, `.GET("/x", accept(JSON), handler::list)`.
    fn spring_verb(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let (Some(method), Some(path)) = (verb(link.name), link.arg(0, &["pattern"])) else {
            return;
        };
        if !self.done.insert(path.id()) {
            return;
        }
        let path = Path::of(&self.scope.eval(path, ctx.frame));
        let handler = match (link.lambda, link.args.last()) {
            (Some(_), _) => Handler::Inline,
            (None, Some(last)) if link.args.len() > 1 => self.handler(last.value, ctx),
            // The condition alone. What it is for is said by the next step, or
            // somewhere else.
            _ if call.chain.links.len() > call.at + 1 => return,
            _ => {
                let unsure = Path { sure: false, ..path };
                return self.expose(vec![(method, unsure)], &Handler::Inline, link.lines, ctx);
            }
        };
        self.expose(vec![(method, path)], &handler, link.lines, ctx);
    }

    /// `"/api".nest { ... }`, `path("/api").nest { ... }`,
    /// `.nest(path("/api"), b -> ...)`, `nest(path("/api"), orderRoutes())`.
    fn nested(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Ctx<'a> {
        let link = call.link();
        let first = link.arg(0, &[]).filter(|a| !syntax::is_lambda(*a));
        let predicate = match first {
            Some(condition) => self.predicate(vec![condition], ctx),
            None => self.predicate_before(call, ctx),
        };
        let mut prefix = self.spring_prefix(ctx);
        // `accept(JSON).nest { }` adds no path.
        if let Some(path) = predicate.paths.first() {
            prefix = prefix.join(path);
        }
        if let (Some(_), Some(inner)) = (first, link.args.get(1)) {
            self.mount(inner.value, &prefix, link.lines, ctx);
        }
        let method = predicate.methods.first().copied();
        Ctx {
            router: self.add_router(prefix, method),
            ..*ctx
        }
    }

    /// Reads what stands before a step as a predicate.
    fn predicate_before(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Predicate {
        let mut found = Predicate::default();
        let mut left: Vec<Node<'a>> = call.chain.root.into_iter().collect();
        for link in &call.chain.links[..call.at] {
            self.condition(link, ctx, &mut found, &mut left);
        }
        let rest = self.predicate(left, ctx);
        found.routes.extend(rest.routes);
        found.paths.extend(rest.paths);
        found.methods.extend(rest.methods);
        found
    }

    fn predicate(&mut self, nodes: Vec<Node<'a>>, ctx: &Ctx<'a>) -> Predicate {
        let mut found = Predicate::default();
        let mut left = nodes;
        // A condition has a handful of parts.
        for _ in 0..64 {
            let Some(node) = left.pop() else { break };
            match node.kind() {
                "string_literal" | "multiline_string_literal" => {
                    let path = self.scope.eval(node, ctx.frame);
                    found.paths.push(Path::of(&path));
                }
                // `GET("/x") and accept(JSON)`
                "infix_expression" | "parenthesized_expression" | "binary_expression" => {
                    let inner = syntax::children(node);
                    left.extend(inner.into_iter().rev().filter(|c| c.kind() != "identifier"));
                }
                "method_invocation" | "call_expression" => {
                    let chain = syntax::chain(node, self.text);
                    left.extend(chain.root.filter(|r| r.id() != node.id()));
                    for link in &chain.links {
                        self.condition(link, ctx, &mut found, &mut left);
                    }
                }
                _ => {}
            }
        }
        found
    }

    fn condition(&mut self, link: &Link<'a>, ctx: &Ctx<'a>, found: &mut Predicate, left: &mut Vec<Node<'a>>) {
        match link.name {
            "path" | "pathPrefix" => {
                let path = link.arg(0, &["pattern"]).map(|p| self.scope.eval(p, ctx.frame));
                found.paths.extend(path.map(|p| Path::of(&p)));
            }
            "method" | "methods" => {
                let methods = link.args.iter().filter_map(|a| self.http_method(Some(a.value)));
                found.methods.extend(methods);
            }
            "and" | "or" => left.extend(link.args.iter().map(|a| a.value)),
            _ if is_verb_call(link) => {
                if let (Some(method), Some(path)) = (verb(link.name), link.arg(0, &["pattern"])) {
                    self.done.insert(path.id());
                    let path = Path::of(&self.scope.eval(path, ctx.frame));
                    found.routes.push((method, path));
                }
            }
            _ => {}
        }
    }

    fn expose(&mut self, routes: Vec<(&'static str, Path)>, handler: &Handler<'a>, lines: (i64, i64), ctx: &Ctx<'a>) {
        let prefix = self.spring_prefix(ctx);
        let around = ctx.router.and_then(|r| self.routers[r].method);
        for (method, path) in routes {
            let method = if method == "ANY" {
                around.unwrap_or(method)
            } else {
                method
            };
            self.expose_at(&prefix.join(&path), method, handler, lines, ctx);
        }
    }

    /// Adds a route with the symbol that answers it.
    pub(super) fn expose_at(
        &mut self,
        path: &Path,
        method: &str,
        handler: &Handler<'a>,
        lines: (i64, i64),
        ctx: &Ctx<'a>,
    ) {
        let (owner, target) = match handler {
            Handler::Here(id) => (*id, ""),
            Handler::Named(name) => (ctx.owner, name.as_str()),
            Handler::Inline => (ctx.owner, ""),
        };
        let path = path.clone().rooted();
        self.fact((owner, lines), fact::API_EXPOSE, &path.key, method, path.sure, target);
    }

    /// `handler::list`, `this::list`, a lambda, or anything else.
    pub(super) fn handler(&self, node: Node<'a>, ctx: &Ctx<'a>) -> Handler<'a> {
        let Some((object, name)) = syntax::method_reference(node, self.text) else {
            return Handler::Inline;
        };
        let class = if object.is_empty() {
            ctx.class.map(|c| self.classes[c].name.to_string())
        } else {
            Some(self.type_or_name(object, ctx.frame))
        };
        if let Some(id) = class.as_deref().and_then(|c| self.method_of(c, name)) {
            return Handler::Here(id);
        }
        match class {
            Some(class) if !object.is_empty() => Handler::Named(format!("{class}.{name}")),
            // A function of the file, or of another one.
            _ => match self.named.get(name) {
                Some(Some(id)) => Handler::Here(id),
                _ => Handler::Named(name.to_string()),
            },
        }
    }

    /// The id of a method of a class of this file.
    fn method_of(&self, class: &str, method: &str) -> Option<&'a str> {
        let class = &self.classes[*self.class_names.get(class)?];
        let method = class.methods.iter().find(|m| m.name == method)?;
        self.symbol(method.name, method.node)
    }

    /// Notes that the routes another function returns or registers are put
    /// under `prefix`: `orderRoutes()`, `orders.routes()`, `this::orderRoutes`.
    fn mount(&mut self, node: Node<'a>, prefix: &Path, lines: (i64, i64), ctx: &Ctx<'a>) {
        let target = if let Some((object, name)) = syntax::method_reference(node, self.text) {
            if object.is_empty() {
                name.to_string()
            } else {
                format!("{}.{name}", self.type_or_name(object, ctx.frame))
            }
        } else if matches!(node.kind(), "method_invocation" | "call_expression") {
            let chain = syntax::chain(node, self.text);
            let calls = chain.links.iter().filter(|l| l.is_call).count();
            let own = ["route", "nest", "router", "coRouter", "resources"];
            match chain.links.as_slice() {
                _ if chain.root.is_some() || calls != 1 => return,
                [only] if !own.contains(&only.name) => only.name.to_string(),
                [object, call] if call.is_call && object.name != "RouterFunctions" => {
                    format!("{}.{}", self.type_or_name(object.name, ctx.frame), call.name)
                }
                _ => return,
            }
        } else {
            return;
        };
        self.fact(
            (ctx.owner, lines),
            fact::API_MOUNT,
            &prefix.key,
            "",
            prefix.sure,
            &target,
        );
    }
}

/// `GET("/x")`: Spring's functions for the HTTP methods are in capitals.
fn is_verb_call(link: &Link) -> bool {
    link.is_call && !link.args.is_empty() && verb(link.name) == Some(link.name)
}
