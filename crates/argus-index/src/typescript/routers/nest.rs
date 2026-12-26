//! The controllers and the modules of NestJS. A module puts its controllers and the
//! modules that it imports into the application, which can have a prefix for all of
//! them. `RouterModule` gives the controllers of one module a path of their own.

use super::{called, decorated, elements, joined, method_of, none, Prefix, Reader, Registered, Routers, Said};
use crate::facts::fact_site;
use crate::typescript::http::verb_method;
use crate::typescript::strings::{dotted, expr_text};
use crate::typescript::{
    arguments, callee_name, decorator_expr, has_spread, lines, object_prop, text, unwrap, Ctx, Scope,
};
use argus_core::fact;
use tree_sitter::Node;

/// Most routes that an application is seen to leave out of its prefix.
const MOST_LEFT_OUT: usize = 100;

/// The class with this in its name as the reader of the resolver has it: what is put
/// into a module, and the module itself.
fn as_router(class: &str) -> String {
    format!("{class}()")
}

/// The controllers of a module, which can have a path that the modules it imports do
/// not have.
fn controllers_of(module: &str) -> String {
    format!("{module}().controllers")
}

fn put(prefix: &Prefix, class: &str, detail: &str, is_sure: bool) -> Said {
    Said {
        kind: fact::API_MOUNT,
        key: prefix.0.clone(),
        detail: detail.to_string(),
        target: class.to_string(),
        literal: prefix.1 && is_sure,
    }
}

fn on(router: String, key: &str, is_served: bool) -> Said {
    Said {
        kind: fact::API_ROUTER,
        key: router,
        detail: key.to_string(),
        target: String::new(),
        literal: is_served,
    }
}

impl<'s, 't> Reader<'_, 's, 't> {
    /// The modules of a file, and the applications that are made of one.
    pub(super) fn tell_nest(&self, calls: &[Node<'t>], routers: &mut Routers) {
        for call in calls {
            let name = called(*call).and_then(|f| dotted(f, self.src)).unwrap_or_default();
            let said = match name.as_str() {
                "Module" => match decorated(*call, self.src) {
                    Some(module) => self.module(*call, module),
                    None => continue,
                },
                "NestFactory.create" => self.application(*call, calls),
                _ => continue,
            };
            let registered: &mut Registered = routers.calls.entry(call.id()).or_default();
            registered.others.extend(said);
        }
    }

    /// `@Module({ imports: [ItemsModule], controllers: [OrdersController] })`
    fn module(&self, call: Node<'t>, module: &str) -> Vec<Said> {
        let options = arguments(call).first().copied().map(unwrap);
        let options = options
            .map(|o| self.value_of(o).unwrap_or(o))
            .filter(|o| o.kind() == "object");
        let Some(options) = options else { return Vec::new() };
        let list = |name: &str| object_prop(options, name, self.src).map(unwrap);
        let mut imports = Vec::new();
        let mut paths = Vec::new();
        self.add_modules(list("imports"), 0, &mut imports, &mut paths);
        let mut controllers = Vec::new();
        self.add_modules(list("controllers"), 0, &mut controllers, &mut Vec::new());
        let mut said = Vec::new();
        // Paths that are not written here can be for any module.
        let is_known = paths.iter().all(Option::is_some);
        for class in &imports {
            said.push(put(&none(), class, "", is_known));
        }
        for (path, class) in paths.iter().flatten() {
            said.push(put(path, class, fact::CONTROLLERS, true));
            said.push(on(as_router(module), &path.0, false));
        }
        if !imports.is_empty() {
            said.push(on(as_router(module), "", false));
        }
        // A key of their own keeps the two apart when all stands on one line.
        let nothing = ("/".to_string(), true);
        for class in &controllers {
            said.push(put(&nothing, class, "", true));
        }
        if !controllers.is_empty() {
            said.push(on(controllers_of(module), "/", false));
        }
        said
    }

    /// The classes in a list of a module, and the paths that a `RouterModule` in it
    /// gives to modules: none for one that cannot be read.
    fn add_modules(
        &self,
        list: Option<Node<'t>>,
        steps: usize,
        found: &mut Vec<String>,
        paths: &mut Vec<Option<(Prefix, String)>>,
    ) {
        let Some(list) = list.map(unwrap).filter(|_| steps <= super::MOST_STEPS) else {
            return;
        };
        match list.kind() {
            "array" => {
                for element in elements(list) {
                    self.add_modules(Some(element), steps + 1, found, paths);
                }
            }
            "spread_element" => self.add_modules(list.named_child(0), steps + 1, found, paths),
            "identifier" | "member_expression" | "shorthand_property_identifier" => match self.value_of(list) {
                Some(value) => self.add_modules(Some(value), steps + 1, found, paths),
                None => found.extend(self.class_named(list)),
            },
            "call_expression" => {
                let args = arguments(list);
                let first = args.first().copied().map(unwrap);
                match (method_of(list, self.src), called(list).map(|f| text(f, self.src))) {
                    // `forwardRef(() => OrdersModule)`
                    (None, Some("forwardRef")) => {
                        let class = first.and_then(|f| f.child_by_field_name("body"));
                        self.add_modules(class, steps + 1, found, paths);
                    }
                    (Some((object, "register" | "forRoutes")), _) if text(object, self.src) == "RouterModule" => {
                        self.add_paths(first, &none(), steps + 1, paths);
                    }
                    // `OrdersModule.forRoot(options)`
                    (Some((object, _)), _) => found.extend(self.class_named(object)),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// `[{ path: "admin", module: AdminModule, children: [{ path: "/items", module: ItemsModule }] }]`
    fn add_paths(
        &self,
        routes: Option<Node<'t>>,
        around: &Prefix,
        steps: usize,
        found: &mut Vec<Option<(Prefix, String)>>,
    ) {
        let list = routes
            .map(|r| self.value_of(r).unwrap_or(r))
            .filter(|r| r.kind() == "array");
        let Some(list) = list.filter(|_| steps <= super::MOST_STEPS) else {
            return found.push(None);
        };
        for route in elements(list).into_iter().map(unwrap) {
            let route = self.value_of(route).unwrap_or(route);
            if route.kind() != "object" || has_spread(route) {
                // A module without a path of its own has that of the one around it.
                found.push(self.class_named(route).map(|class| (around.clone(), class)));
                continue;
            }
            let field = |name: &str| object_prop(route, name, self.src).map(unwrap);
            let path = joined(around, &self.prefix(field("path")));
            if let Some(module) = field("module") {
                found.push(self.class_named(module).map(|class| (path.clone(), class)));
            }
            if let Some(children) = field("children") {
                self.add_paths(Some(children), &path, steps + 1, found);
            }
        }
    }

    /// A class of the program, as it is written. What the packages of NestJS have is
    /// not followed.
    fn class_named(&self, node: Node<'t>) -> Option<String> {
        let name = match node.kind() {
            "shorthand_property_identifier" => text(node, self.src).to_string(),
            _ => dotted(node, self.src)?,
        };
        let module = self.origin(node).map(|(module, _)| module).unwrap_or_default();
        (!module.contains("nestjs")).then_some(name)
    }

    /// `const app = await NestFactory.create(AppModule)`, under what
    /// `app.setGlobalPrefix("api")` says.
    fn application(&self, call: Node<'t>, calls: &[Node<'t>]) -> Vec<Said> {
        let args = arguments(call);
        let module = args
            .first()
            .copied()
            .map(unwrap)
            .and_then(|module| match method_of(module, self.src) {
                Some((object, _)) => self.class_named(object),
                None => self.class_named(module),
            });
        let Some(module) = module else { return Vec::new() };
        let (app, _) = self.holder(call);
        let of_app = |node: Node<'t>| dotted(node, self.src).is_some_and(|name| self.places.at(&name, node) == app);
        // Each with the routes that do not get it.
        let mut prefixes: Vec<(Prefix, String)> = Vec::new();
        let mut is_sure = true;
        for other in calls {
            let args = arguments(*other);
            match method_of(*other, self.src) {
                Some((object, "setGlobalPrefix")) if of_app(object) => {
                    let (left_out, is_all) = self.left_out(args.get(1).copied().map(unwrap));
                    is_sure &= is_all;
                    prefixes.push((self.prefix(args.first().copied()), left_out));
                }
                Some((object, "enableVersioning")) if of_app(object) => {
                    let options = args.first().copied().filter(|o| o.kind() == "object");
                    let version = options.and_then(|o| object_prop(o, "defaultVersion", self.src));
                    is_sure &= version.is_none() && options.is_some() == !args.is_empty();
                }
                // `configure(app)` can set one.
                _ if args.iter().any(|a| of_app(unwrap(*a))) => is_sure &= !self.is_of_program(*other),
                _ => {}
            }
        }
        let is_sure = is_sure && prefixes.len() <= 1;
        if prefixes.is_empty() {
            prefixes.push((none(), String::new()));
        }
        let router = self.places.written(&app);
        let several = prefixes.len() > 1;
        let said = prefixes.iter().flat_map(|(prefix, left_out)| {
            let key = if several { prefix.0.as_str() } else { "" };
            [put(prefix, &module, left_out, is_sure), on(router.clone(), key, true)]
        });
        said.collect()
    }

    /// The routes that do not get the prefix of `setGlobalPrefix("api", { exclude: ["health"] })`,
    /// as the detail of its mount has them ([`fact::EXCEPT`]), and whether these are all.
    fn left_out(&self, options: Option<Node<'t>>) -> (String, bool) {
        let Some(options) = options else {
            return (String::new(), true);
        };
        let list = object_prop(options, "exclude", self.src).map(unwrap);
        let list = list
            .map(|list| self.value_of(list).unwrap_or(list))
            .filter(|list| list.kind() == "array" && !has_spread(options));
        let all = list.map(elements).unwrap_or_default();
        let read: Vec<(String, bool)> = all
            .iter()
            .take(MOST_LEFT_OUT)
            .filter_map(|route| self.route_left_out(unwrap(*route)))
            .collect();
        let is_all = list.is_some() && read.len() == all.len() && read.iter().all(|(_, is_plain)| *is_plain);
        let read: Vec<String> = read.into_iter().map(|(route, _)| route).collect();
        let front = if read.is_empty() { "" } else { fact::EXCEPT };
        (format!("{front}{}", read.join(" ")), is_all)
    }

    /// `* /health` for `"health"`, `GET /ready` for `{ path: "ready", method: RequestMethod.GET }`,
    /// and whether it stands for this route alone: `docs/(.*)` stands for more.
    fn route_left_out(&self, route: Node<'t>) -> Option<(String, bool)> {
        let field = |name: &str| object_prop(route, name, self.src).map(unwrap);
        let (path, method) = match route.kind() {
            "object" => (field("path")?, text(field("method")?, self.src)),
            _ => (route, "RequestMethod.ALL"),
        };
        let method = match method.strip_prefix("RequestMethod.")? {
            "ALL" => "*",
            method => method,
        };
        let (path, _) = self.prefix(Some(path));
        let is_plain = |c: char| c.is_alphanumeric() || "/-_.~".contains(c);
        let is_read = !path.contains("${") && !path.contains(char::is_whitespace) && field("version").is_none();
        is_read.then(|| {
            (
                format!("{method} /{}", path.trim_matches('/')),
                path.chars().all(is_plain),
            )
        })
    }

    /// Whether a call calls a function of the program, and none of a package.
    fn is_of_program(&self, call: Node<'t>) -> bool {
        let Some(function) = called(call) else { return false };
        let name = dotted(function, self.src).unwrap_or_default();
        let is_here = self.places.is_definition(&self.places.at(&name, function)) || name.starts_with("this.");
        is_here
            || self
                .origin(function)
                .is_some_and(|(module, _)| !module.contains("nestjs") && super::is_by_path(&module))
    }
}

// ---------------------------------------------------------------------------
// Controllers
// ---------------------------------------------------------------------------

/// What `@Controller({ path: "orders", version: "1" })` says about a class.
pub(in crate::typescript) struct Controller {
    paths: Vec<Prefix>,
    versions: Vec<Prefix>,
}

/// The paths that are written at a node: one, or all of a list, "" for no node. What
/// cannot be read is a `${}` hole.
fn paths_at(written: Option<Node>, ctx: &Ctx, scope: &Scope) -> Vec<Prefix> {
    let Some(written) = written else { return vec![none()] };
    let list = match written.kind() {
        "array" => elements(written),
        _ => vec![written],
    };
    let path = |node: &Node| {
        let hole = || (format!("${{{}}}", expr_text(*node, ctx.src)), false);
        ctx.key_of(*node, scope.locals).unwrap_or_else(hole)
    };
    list.iter().map(path).collect()
}

/// The first parts of the paths for a version of the interface: `v1` for `"1"`. The
/// application can take the version from a header too, so that none is sure. The path that
/// a module gives to its controllers comes behind it ([`fact::API_EXPOSE`]).
fn versions_at(written: Option<Node>, ctx: &Ctx, scope: &Scope) -> Vec<Prefix> {
    match written {
        Some(version) if !text(version, ctx.src).ends_with("VERSION_NEUTRAL") => {
            let of = |(version, _): Prefix| (format!("v{version}"), false);
            paths_at(written, ctx, scope).into_iter().map(of).collect()
        }
        _ => vec![none()],
    }
}

/// What a class is decorated with, when that makes it a controller.
pub(in crate::typescript) fn controller(decorators: &[Node], ctx: &Ctx, scope: &Scope) -> Option<Controller> {
    let call = decorators.iter().find_map(|d| {
        let call = decorator_expr(*d).filter(|e| e.kind() == "call_expression")?;
        callee_name(call, ctx.src)?.ends_with("Controller").then_some(call)
    })?;
    let first = arguments(call).first().copied();
    let options = first.filter(|f| f.kind() == "object");
    let field = |name: &str| options.and_then(|o| object_prop(o, name, ctx.src));
    let path = if options.is_some() { field("path") } else { first };
    Some(Controller {
        paths: paths_at(path, ctx, scope),
        versions: versions_at(field("version"), ctx, scope),
    })
}

/// The call of `@Version("2")` beside another decorator of a method.
fn version_beside<'t>(decorator: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let is_beside = |n: &Node| matches!(n.kind(), "decorator" | "comment");
    let before = std::iter::successors(decorator.prev_named_sibling(), Node::prev_named_sibling);
    let after = std::iter::successors(decorator.next_named_sibling(), Node::next_named_sibling);
    let all = before.take_while(is_beside).chain(after.take_while(is_beside));
    let mut calls = all.filter_map(decorator_expr).filter(|e| e.kind() == "call_expression");
    calls.find(|call| callee_name(*call, src) == Some("Version"))
}

/// Whether a decorator on a method of a controller has the name of one that makes a route.
/// Without `@Controller` on the class these are somebody else's decorators.
fn is_route(name: &str, scope: &Scope) -> bool {
    let verbs = ["Get", "Post", "Put", "Patch", "Delete", "Head", "Options", "All"];
    verbs.contains(&name) && scope.class.is_some_and(|class| class.controller.is_some())
}

/// The same for one of a library, which is no call of a `Get` that the project has. One that
/// is imported from the project itself is a call.
pub(in crate::typescript) fn is_route_of_library(name: &str, ctx: &Ctx, scope: &Scope) -> bool {
    let packages = [
        "@nestjs/common",
        "@midwayjs/core",
        "@midwayjs/decorator",
        "@tsed/common",
        "@tsed/schema",
        "routing-controllers",
    ];
    let module = ctx.import_sources.get(name).map(|(module, _)| module.as_str());
    is_route(name, scope) && module.is_some_and(|module| packages.contains(&module))
}

/// `@Get(":id")` on a method of a controller.
pub(in crate::typescript) fn route_decorator(
    call: Node,
    name: &str,
    args: &[Node],
    def_id: &str,
    ctx: &mut Ctx,
    scope: &Scope,
) {
    let controller = scope.class.and_then(|c| c.controller.as_ref());
    let Some(controller) = controller.filter(|_| is_route(name, scope)) else {
        return;
    };
    // The version of a method takes the place of that of its class.
    let version = call.parent().and_then(|decorator| version_beside(decorator, ctx.src));
    let of_method = version.map(|v| versions_at(arguments(v).first().copied(), ctx, scope));
    let at = lines(call);
    for version in of_method.as_ref().unwrap_or(&controller.versions) {
        for prefix in &controller.paths {
            for path in paths_at(args.first().copied(), ctx, scope) {
                let (route, is_written) = joined(prefix, &path);
                let route = route.trim_start_matches('/');
                let key = match version.0.as_str() {
                    "" => format!("/{route}"),
                    version => format!("/{version}//{route}"),
                };
                ctx.fact(
                    def_id,
                    fact::API_EXPOSE,
                    &key,
                    &verb_method(name),
                    at,
                    is_written && version.1,
                );
            }
        }
    }
    let class = scope.qn.rsplit('.').next().unwrap_or(scope.qn);
    let router = fact_site(ctx.path, def_id, fact::API_ROUTER, &as_router(class), "", at, false);
    ctx.out.facts.push(router);
}
