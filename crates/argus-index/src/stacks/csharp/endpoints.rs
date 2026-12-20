//! Minimal APIs (`app.MapGroup("/orders").MapGet("/{id}", Get)`), the builders
//! that are handed from one method to another, and FastEndpoints.

use super::names::Class;
use super::strings::LONGEST_NAME;
use super::syntax::{children, hole_text, simple_name, Args, Chain, Link, Type};
use super::walk::{Reader, Role, Var};
use argus_core::fact;
use tree_sitter::Node;

/// What stands in front of the routes a builder registers.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Prefix {
    /// "" for the root, `/api/orders`, or `${routes}/orders` behind a builder
    /// that came in from somewhere else.
    pub route: String,
    pub certain: bool,
}

impl Prefix {
    pub fn root() -> Prefix {
        Prefix {
            route: String::new(),
            certain: true,
        }
    }

    /// The prefix of a builder somebody else made.
    pub fn unknown(name: &str) -> Prefix {
        Prefix {
            route: format!("${{{name}}}"),
            certain: false,
        }
    }

    /// This prefix with a route behind it.
    pub fn with(&self, (route, certain): (String, bool)) -> Prefix {
        if self.route.len() + route.len() > LONGEST_NAME {
            return Prefix::unknown("route");
        }
        Prefix {
            route: match route.as_str() {
                "/" if !self.route.is_empty() => self.route.clone(),
                _ => format!("{}{route}", self.route),
            },
            certain: self.certain && certain,
        }
    }

    /// The whole route when a handler is registered right here.
    fn key(&self) -> String {
        if self.route.is_empty() {
            "/".to_string()
        } else {
            self.route.clone()
        }
    }
}

/// A route template as a plain path from the root: `orders/{id:int?}` becomes
/// `/orders/{id}`. The version in `v{version:apiVersion}` is a hole, because
/// clients write a number there. False with any hole in it.
pub(super) fn plain_route(template: &str) -> (String, bool) {
    let mut certain = true;
    let mut out = String::from("/");
    let mut push = |text: &str| {
        for c in text.chars() {
            if c != '/' || !out.ends_with('/') {
                out.push(c);
            }
        }
    };
    let mut rest = template.trim();
    while let Some(at) = rest.find(['$', '{', '}']) {
        push(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("${") {
            let end = rest.find('}').map_or(rest.len(), |e| e + 1);
            push(&rest[..end]);
            certain = false;
            rest = &rest[end..];
        } else if let Some(after) = rest.strip_prefix("{{").or_else(|| rest.strip_prefix("}}")) {
            push(&rest[..1]);
            rest = after;
        } else if rest.starts_with('{') {
            let end = parameter_end(rest);
            let parameter = rest[1..end].trim_start_matches('*');
            let name = parameter.split([':', '=', '?']).next().unwrap_or("").trim();
            if parameter.contains("apiVersion") {
                push(&format!("${{{name}}}"));
                certain = false;
            } else {
                push(&format!("{{{name}}}"));
            }
            rest = rest.get(end + 1..).unwrap_or("");
        } else {
            push(&rest[..1]);
            rest = &rest[1..];
        }
    }
    push(rest);
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    (out, certain)
}

/// Where the `}` of a parameter is. A brace inside a regular expression is
/// written twice: `{year:regex(^\d{{4}}$)}`.
fn parameter_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut doubled = 0;
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'{' if bytes.get(i + 1) == Some(&b'{') => {
                doubled += 1;
                i += 1;
            }
            b'}' if doubled > 0 && bytes.get(i + 1) == Some(&b'}') => {
                doubled -= 1;
                i += 1;
            }
            b'}' => return i,
            _ => {}
        }
        i += 1;
    }
    text.len()
}

/// The HTTP method of `MapGet`, `[HttpGet]`, `GetAsync`, ...
pub(super) fn verb(name: &str) -> Option<&'static str> {
    Some(match name {
        "Get" => "GET",
        "Post" => "POST",
        "Put" => "PUT",
        "Delete" => "DELETE",
        "Patch" => "PATCH",
        "Head" => "HEAD",
        "Options" => "OPTIONS",
        _ => return None,
    })
}

/// What an app calls on its pipeline to register routes.
const STARTS_ROUTES: &[&str] = &["UseEndpoints", "UseMvc", "UseMvcWithDefaultRoute"];

/// What the framework itself puts on a builder: no method of this project.
const FRAMEWORK_MAPS: &[&str] = &[
    "MapAreaControllerRoute",
    "MapAreaRoute",
    "MapBananaCakePop",
    "MapBlazorHub",
    "MapCarter",
    "MapControllerRoute",
    "MapControllers",
    "MapDefaultControllerRoute",
    "MapDynamicControllerRoute",
    "MapDynamicPageRoute",
    "MapGraphQL",
    "MapGraphQLHttp",
    "MapGraphQLSchema",
    "MapGraphQLWebSocket",
    "MapGrpcReflectionService",
    "MapGrpcService",
    "MapHangfireDashboard",
    "MapIdentityApi",
    "MapMcp",
    "MapMetrics",
    "MapODataServiceRoute",
    "MapOpenApi",
    "MapPrometheusScrapingEndpoint",
    "MapRazorComponents",
    "MapRazorPages",
    "MapReverseProxy",
    "MapRoute",
    "MapScalarApiReference",
    "MapShortCircuit",
    "MapSpaFallbackRoute",
    "MapStaticAssets",
    "MapSwagger",
    "MapWhen",
];

/// True when a method called on a builder is one of this project that
/// registers more routes.
fn registers_routes(name: &str) -> bool {
    if name.starts_with("Map") {
        return !FRAMEWORK_MAPS.contains(&name) && !name.starts_with("MapFallback");
    }
    let framework = [
        "UseEndpoints",
        "AddEndpointFilter",
        "AddEndpointFilterFactory",
        "UseRouting",
        "UseRouter",
        "NewVersionedApi",
        "UseEndpointRouting",
    ];
    (name.contains("Endpoint") || name.contains("Routes") || name.ends_with("Api") || name.ends_with("Apis"))
        && !name.contains("OpenApi")
        && !name.contains("Swagger")
        && !framework.contains(&name)
        && !name.starts_with("With")
        && !name.starts_with("Produces")
}

impl<'a> Reader<'_, 'a> {
    /// Reads a chain that starts on a builder of one of the frameworks. True
    /// when nothing else can be in it.
    pub(super) fn builder_chain(&mut self, chain: &Chain<'a>) -> bool {
        let (name, first) = self.start(chain);
        let mut role = self.starting_role(chain, name);
        for (i, link) in chain.links.iter().enumerate().skip(first) {
            match role {
                Role::Entity(entity) => {
                    self.entity_links(&entity, &chain.links[i..]);
                    return true;
                }
                Role::TableOptions(draft) => {
                    self.table_options(draft, &chain.links[i..]);
                    return true;
                }
                Role::Migration(up) => {
                    self.migration_links(up, &chain.links[i..]);
                    return true;
                }
                Role::Model => self.model_link(link),
                Role::Routes(ref prefix) => self.route_link(&prefix.clone(), link),
                Role::Pipeline(ref prefix) if STARTS_ROUTES.contains(&link.name) => {
                    self.route_link(&prefix.clone(), link);
                }
                _ => {}
            }
            if self.words.routes && !matches!(role, Role::Routes(_) | Role::Pipeline(_)) {
                self.mounted_by_argument(chain, i);
            }
            role = self.next_role(role, chain, i);
        }
        false
    }

    fn starting_role(&self, chain: &Chain<'a>, name: Option<&str>) -> Role {
        let own_class = matches!((chain.root, name), (None, _) | (_, Some("this")));
        if own_class {
            if let Some(entity) = self.configured_by_class() {
                return Role::Entity(entity);
            }
        }
        let variable = name.and_then(|n| self.variable(n));
        variable.map_or(Role::None, |v| v.role.clone())
    }

    /// What an expression does for a framework.
    pub(super) fn role_of(&mut self, node: Node<'a>) -> Role {
        let chain = Chain::of(self.src, node);
        let (name, first) = self.start(&chain);
        let mut role = self.starting_role(&chain, name);
        for i in first..chain.links.len() {
            if matches!(role, Role::Entity(_) | Role::Migration(_) | Role::TableOptions(_)) {
                break;
            }
            role = self.next_role(role, &chain, i);
        }
        role
    }

    /// What the result of the step `at` is.
    fn next_role(&mut self, role: Role, chain: &Chain<'a>, at: usize) -> Role {
        let link = &chain.links[at];
        match role {
            Role::None if at == 0 && link.is_call() => {
                let on_type = chain.root.and_then(|r| simple_name(self.src, r)) == Some("WebApplication");
                match link.name {
                    "CreateBuilder" | "CreateSlimBuilder" | "CreateEmptyBuilder" if on_type => Role::AppBuilder,
                    "Create" if on_type => Role::Routes(Prefix::root()),
                    _ => Role::None,
                }
            }
            Role::AppBuilder if link.name == "Build" && link.is_call() => Role::Routes(Prefix::root()),
            Role::Routes(prefix) if link.is_call() => match link.name {
                "MapGroup" => {
                    let route = link.arg("prefix", 0);
                    Role::Routes(prefix.with(route.map_or(("/".into(), false), |r| self.route_of(r))))
                }
                name if name.starts_with("Map") && !registers_routes(name) => Role::None,
                name if verb(name.trim_start_matches("Map")).is_some() => Role::None,
                "Map" | "MapMethods" | "MapHealthChecks" | "MapHub" => Role::None,
                // It may well return a group of its own.
                name if registers_routes(name) => Role::Routes(prefix.with((format!("/${{{name}}}"), false))),
                _ => Role::Routes(prefix),
            },
            Role::Pipeline(prefix) if link.is_call() => Role::Pipeline(prefix),
            Role::Model if link.name == "Entity" => self.entity_of(link).map_or(Role::None, Role::Entity),
            _ => Role::None,
        }
    }

    /// A route template in an argument as a plain path.
    pub(super) fn route_of(&self, node: Node<'a>) -> (String, bool) {
        let (text, certain) = self.name_in(node);
        let (route, plain) = plain_route(&text);
        (route, plain && certain)
    }

    /// One call on something that registers routes.
    fn route_link(&mut self, prefix: &Prefix, link: &Link<'a>) {
        let Some(args) = &link.args else { return };
        if self.conventional_route(link) {
            return;
        }
        let handler = args.get("handler", 1).or_else(|| args.get("requestDelegate", 1));
        let pattern = args.get("pattern", 0);
        match link.name {
            "UseEndpoints" | "UseMvc" => {
                if let Some(lambda) = args.get("configure", 0).or_else(|| args.get("configureRoutes", 0)) {
                    self.handed
                        .insert(lambda.id(), vec![Var::with_role(Role::Routes(prefix.clone()))]);
                }
            }
            "MapMethods" => {
                let handler = args.get("handler", 2).or_else(|| args.get("requestDelegate", 2));
                let verbs = args.get("httpMethods", 1);
                if let (Some(pattern), Some(verbs), Some(handler)) = (pattern, verbs, handler) {
                    for verb in self.verbs_in(verbs) {
                        self.expose(prefix, pattern, &verb, handler, link);
                    }
                }
            }
            "Map" => {
                let branch = handler.is_some_and(|h| self.is_branch(h));
                if let (Some(pattern), Some(handler), false) = (pattern, handler, branch) {
                    self.expose(prefix, pattern, "ANY", handler, link);
                }
            }
            "MapHealthChecks" => {
                if let Some(pattern) = pattern {
                    let route = prefix.with(self.route_of(pattern));
                    self.fact(fact::API_EXPOSE, &route.key(), "ANY", link.node, route.certain);
                }
            }
            "MapHub" => {
                if let (Some(pattern), Some(hub)) = (pattern, link.types.first()) {
                    let route = prefix.with(self.route_of(pattern));
                    let hub = Type::of(self.src, *hub).name;
                    self.fact_on(fact::API_EXPOSE, &route.key(), "ANY", link.node, route.certain, hub);
                }
            }
            name => {
                if let Some(verb) = name.strip_prefix("Map").and_then(verb) {
                    if let (Some(pattern), Some(handler)) = (pattern, handler) {
                        self.expose(prefix, pattern, verb, handler, link);
                    }
                } else if name != "MapGroup" && registers_routes(name) {
                    self.mount(prefix, name, link.node);
                }
            }
        }
    }

    /// `app.Map("/x", branch => branch.Run(...))` forks the pipeline; only the
    /// other `Map` registers a route.
    fn is_branch(&self, handler: Node<'a>) -> bool {
        let src = self.src;
        let Some(parameter) = handler
            .child_by_field_name("parameters")
            .filter(|p| p.kind() == "implicit_parameter")
        else {
            return false;
        };
        let body = src.text(handler);
        // It starts with what it registers.
        let body = body
            .char_indices()
            .nth(LONGEST_NAME)
            .map_or(body, |(end, _)| &body[..end]);
        let name = src.text(parameter);
        body.contains(&format!("{name}.Run(")) || body.contains(&format!("{name}.Use"))
    }

    /// The methods in `new[] { "GET", HttpMethods.Post }` or `["GET"]`.
    fn verbs_in(&self, list: Node<'a>) -> Vec<String> {
        let mut found = Vec::new();
        let mut open = vec![list];
        while let Some(node) = open.pop() {
            match node.kind() {
                "collection_expression"
                | "collection_element"
                | "expression_element"
                | "initializer_expression"
                | "array_creation_expression"
                | "implicit_array_creation_expression"
                | "object_creation_expression" => open.extend(children(node).into_iter().rev()),
                "member_access_expression" => {
                    let name = node.child_by_field_name("name").map_or("", |n| self.src.text(n));
                    found.push(name.to_ascii_uppercase());
                }
                "string_literal" => found.extend(self.text_of(node).whole().map(|v| v.to_ascii_uppercase())),
                _ => {}
            }
        }
        found.retain(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphabetic()));
        if found.is_empty() {
            found.push("ANY".to_string());
        }
        found
    }

    fn expose(&mut self, prefix: &Prefix, pattern: Node<'a>, verb: &str, handler: Node<'a>, link: &Link<'a>) {
        let route = prefix.with(self.route_of(pattern));
        let (symbol, target) = self.handler(handler);
        let owner = symbol.unwrap_or(self.frame().symbol);
        self.fact_of(
            owner,
            fact::API_EXPOSE,
            &route.key(),
            verb,
            link.node,
            route.certain,
            &target,
        );
    }

    /// Who handles a route: a symbol of this file, or the name of one that is
    /// somewhere else. Neither for a lambda, which is part of the code around it.
    pub(super) fn handler(&self, node: Node<'a>) -> (Option<&'a str>, String) {
        let src = self.src;
        let mut node = node;
        while let Some(value) = node
            .child_by_field_name("value")
            .filter(|_| node.kind() == "cast_expression")
        {
            node = value;
        }
        let in_class = |class: usize, name: &str| {
            let symbol = self.names.symbol(src, self.names.classes[class].node)?;
            self.names.method_of(symbol, name).map(|s| s.id.as_str())
        };
        match node.kind() {
            "identifier" | "generic_name" => {
                let name = Type::of(src, node).name;
                if self.variable(name).is_some() {
                    return (None, String::new());
                }
                let here = self.frame().class.and_then(|c| in_class(c, name));
                let here = here.or_else(|| self.names.function_named(name).map(|s| s.id.as_str()));
                let target = if here.is_none() { name } else { "" };
                (here, target.to_string())
            }
            "member_access_expression" => {
                let chain = Chain::of(src, node);
                if let (Some("object_creation_expression"), [only]) = (chain.root.map(|r| r.kind()), &chain.links[..]) {
                    // `new Handler().Delete`
                    let on = chain.root.map_or("", |r| self.type_of(r).name);
                    return (None, format!("{on}.{}", only.name));
                }
                let Some(written) = chain.dotted(src) else {
                    return (None, String::new());
                };
                let Some((on, method)) = written.rsplit_once('.') else {
                    return (None, String::new());
                };
                // `handler.Handle` says more with the type of the variable.
                let on = match self.variable(on) {
                    Some(v) if !v.ty.name.is_empty() => v.ty.name.to_string(),
                    _ => on.to_string(),
                };
                let class = match on.as_str() {
                    "this" => self.frame().class,
                    on => self.names.class_named(on.rsplit('.').next().unwrap_or(on)),
                };
                match class.and_then(|c| in_class(c, method)) {
                    Some(symbol) => (Some(symbol), String::new()),
                    None => (None, format!("{on}.{method}")),
                }
            }
            _ => (None, String::new()),
        }
    }

    /// The routes of `target` stand below this prefix.
    fn mount(&mut self, prefix: &Prefix, target: &str, node: Node<'a>) {
        // Nothing is known of a builder that only came in.
        let nothing_known = prefix.route.starts_with("${") && !prefix.route.contains('/');
        let key = if nothing_known { "" } else { prefix.route.as_str() };
        self.fact_on(fact::API_MOUNT, key, "", node, prefix.certain, target);
    }

    /// `OrderEndpoints.Register(app.MapGroup("/orders"))`.
    fn mounted_by_argument(&mut self, chain: &Chain<'a>, at: usize) {
        let link = &chain.links[at];
        let Some(args) = &link.args else { return };
        if link.name.starts_with("ThrowIf") || link.name == "nameof" {
            return;
        }
        for value in args.0.iter().map(|(_, v)| *v).collect::<Vec<_>>() {
            if !matches!(value.kind(), "identifier" | "invocation_expression") {
                continue;
            }
            let Role::Routes(prefix) = self.role_of(value) else {
                continue;
            };
            let receiver = self.receiver(chain, at);
            let made = chain.root.filter(|r| r.kind() == "object_creation_expression");
            let on = match made {
                Some(made) if at == 0 => self.type_of(made).name,
                _ if !receiver.ty.name.is_empty() => receiver.ty.name,
                _ => receiver.name,
            };
            let target = match on {
                "" | "this" => link.name.to_string(),
                on => format!("{on}.{}", link.name),
            };
            self.mount(&prefix, &target, link.node);
        }
    }

    // -----------------------------------------------------------------------
    // FastEndpoints
    // -----------------------------------------------------------------------

    /// `class X : Endpoint<Request>` whose `Configure` names its route.
    pub(super) fn fast_endpoint(&mut self, index: usize) {
        let src = self.src;
        let class = &self.names.classes[index];
        let is_endpoint = class
            .base_class()
            .is_some_and(|b| b.name.starts_with("EndpointWithout") || (b.name == "Endpoint" && !b.args.is_empty()));
        if !is_endpoint {
            return;
        }
        let Some(configure) = method_named(src, class, "Configure") else {
            return;
        };
        let handler = ["HandleAsync", "ExecuteAsync"]
            .iter()
            .find_map(|name| self.names.symbol(src, method_named(src, class, name)?));
        let owner = handler.map_or(self.frame().symbol, |s| s.id.as_str());
        let mut verbs: Vec<&'static str> = Vec::new();
        let mut patterns: Vec<(Node<'a>, Node<'a>)> = Vec::new();
        let mut group = None;
        for call in calls_in(configure) {
            let chain = Chain::of(src, call);
            let Some(link) = chain.links.first().filter(|_| chain.root.is_none()) else {
                continue;
            };
            let args = link.args.clone().unwrap_or_default();
            let mut add = |args: &Args<'a>| patterns.extend(args.unnamed().map(|a| (a, link.node)));
            match link.name {
                "Routes" => add(&args),
                "Verbs" => {
                    let named = args.unnamed().filter_map(|a| src.text(a).rsplit('.').next());
                    verbs.extend(named.filter_map(|v| VERBS.iter().find(|known| v.eq_ignore_ascii_case(known))));
                }
                "Group" => group = link.types.first().map(|t| Type::of(src, *t).name),
                name => {
                    if let Some(verb) = verb(name) {
                        verbs.push(verb);
                        add(&args);
                    }
                }
            }
        }
        // `c.Endpoints.RoutePrefix`, set where the app starts, can stand in front.
        let prefix = Prefix {
            route: group.map_or_else(String::new, |g| format!("/${{{}}}", hole_text(g))),
            certain: false,
        };
        for (pattern, call) in patterns {
            let route = prefix.with(self.route_of(pattern));
            for verb in &verbs {
                self.fact_of(owner, fact::API_EXPOSE, &route.key(), verb, call, false, "");
            }
        }
    }
}

const VERBS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

fn method_named<'a>(src: &crate::stacks::Source<'a>, class: &Class<'a>, name: &str) -> Option<Node<'a>> {
    let mut methods = class.methods();
    methods.find(|m| m.child_by_field_name("name").is_some_and(|n| src.text(n) == name))
}

/// The calls that are statements of a method.
pub(super) fn calls_in(method: Node) -> Vec<Node> {
    let Some(body) = method.child_by_field_name("body") else {
        return Vec::new();
    };
    let statements = children(body).into_iter();
    let calls = statements.filter_map(|s| match s.kind() {
        "expression_statement" => children(s).first().copied(),
        _ => Some(s),
    });
    calls.filter(|c| c.kind() == "invocation_expression").collect()
}
