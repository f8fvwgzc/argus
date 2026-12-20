//! Routes: axum, actix-web, poem and rocket build a tree of groups, each with a
//! prefix, that hold routes and other groups. A group is written as one chain of
//! calls or kept in a variable; both are nodes here, and a route is given once
//! for every way from its node up to a node that nothing in the function holds.

use super::names::{strip_type_arguments, type_name, VarKind};
use super::text::{one_line, For};
use super::tree::{last_segment, path_before, At, Chain, Step, NONE};
use super::{File, Out};
use crate::facts::{join_route, url_shape};
use argus_core::fact;
use std::collections::HashMap;

/// The most prefixes one group is given under, and the longest one.
const MOST_PREFIXES: usize = 16;
const LONGEST_PREFIX: usize = 1000;

/// Crates whose routers are read here.
const ROUTER_CRATES: &[&str] = &["axum", "aide", "utoipa_axum", "actix_web", "poem", "rocket"];

pub(super) fn read(file: &File, out: &mut Out) {
    if file.names.mentions(&["actix_web", "rocket", "utoipa", "utoipa_axum"]) {
        attributes(file, out);
    }
    if file.names.mentions(ROUTER_CRATES) {
        let mut groups = Groups::new(file);
        groups.read();
        groups.give(out);
    }
    if file.names.mentions(&["warp"]) {
        for chain in &file.chains {
            warp(file, chain, out);
        }
    }
}

// ---------------------------------------------------------------------------
// `#[get("/x")]` on a function
// ---------------------------------------------------------------------------

fn http_verb(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        "head" => "HEAD",
        "options" => "OPTIONS",
        "trace" => "TRACE",
        "connect" => "CONNECT",
        _ => return None,
    })
}

/// The methods named in the text of an expression: `MethodFilter::GET.or(MethodFilter::POST)`.
fn verbs_in(text: &str) -> Vec<&'static str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| word.chars().all(|c| c.is_ascii_uppercase()))
        .filter_map(http_verb)
        .collect()
}

/// Route attributes of actix-web and rocket, and those of utoipa for a function
/// that has none of them.
fn attributes(file: &File, out: &mut Out) {
    let tree = file.tree;
    for at in 0..tree.len() {
        if tree.kind(at) != "function_item" {
            continue;
        }
        let before = out.facts.len();
        framework_attributes(file, at, out);
        if out.facts.len() == before {
            documented(file, at, out);
        }
    }
}

/// `#[utoipa::path(get, path = "/x")]` describes a route. The router of
/// utoipa-axum that names the function makes the route from it, in this file or in
/// another one; with anything else it is what the author believes.
fn documented(file: &File, at: At, out: &mut Out) {
    let tree = file.tree;
    for attribute in file.names.attributes(tree, at) {
        let Some(tokens) = attribute.tokens else { continue };
        if file.names.expand(tree, attribute.path, attribute.at) != "utoipa::path" {
            continue;
        }
        let text = |name: &str| Some(file.strings.key_of_tokens(&tree.option(tokens, name)?));
        // `path = ""` is the path of the router itself.
        let Some((path, known)) = text("path").filter(|(p, _)| p.is_empty() || p.starts_with('/')) else {
            continue;
        };
        let (context, context_known) = text("context_path").unwrap_or((String::new(), true));
        let mut methods: Vec<&str> = Vec::new();
        for group in tree.groups(tokens) {
            match group.as_slice() {
                [verb] if tree.kind(*verb) == "identifier" => methods.extend(http_verb(tree.text(*verb))),
                [name, list] if tree.text(*name) == "method" => {
                    methods.extend(tree.groups(*list).iter().filter_map(|v| http_verb(tree.text(v[0]))));
                }
                _ => {}
            }
        }
        let key = if context.is_empty() {
            path
        } else {
            join_route(&context, &path)
        };
        let owner = tree.get(at).lines.0;
        let lines = (tree.get(attribute.at).lines.0, owner);
        for method in methods {
            let literal = known && context_known;
            out.fact_on(file, owner, lines, fact::API_DOCUMENTED, &key, method, literal, "");
        }
    }
}

fn framework_attributes(file: &File, at: At, out: &mut Out) {
    let tree = file.tree;
    for attribute in file.names.attributes(tree, at) {
        let Some(tokens) = attribute.tokens else { continue };
        let name = last_segment(attribute.path);
        if name != "route" && http_verb(name).is_none() {
            continue;
        }
        let path = file.names.expand(tree, attribute.path, attribute.at);
        if !of_framework(file, &path, &["actix_web", "rocket"]) {
            continue;
        }
        let groups = tree.groups(tokens);
        let written = groups
            .iter()
            .find(|g| g.len() == 1 && file.strings.is_literal(g[0]))
            .map(|g| g[0])
            .or_else(|| {
                let named = tree.option(tokens, "uri").or_else(|| tree.option(tokens, "path"))?;
                Some(named[0]).filter(|n| file.strings.is_literal(*n))
            });
        let Some((key, literal)) = written.and_then(|w| file.strings.key(w)) else {
            continue;
        };
        let methods: Vec<&str> = match http_verb(name) {
            Some(verb) => vec![verb],
            None => groups
                .iter()
                .flat_map(|g| match g.as_slice() {
                    // rocket: `#[route(GET, uri = "/x")]`
                    [verb] if tree.kind(*verb) == "identifier" => http_verb(tree.text(*verb)),
                    // `method = "GET"`, `method = GET`
                    [name, _, verb] if tree.text(*name) == "method" => http_verb(tree.text(*verb).trim_matches('"')),
                    _ => None,
                })
                .collect(),
        };
        let prefix = module_scopes(file, at);
        let key = if prefix.is_empty() {
            key
        } else {
            join_route(&prefix, &key)
        };
        let owner = tree.get(at).lines.0;
        let lines = (tree.get(attribute.at).lines.0, owner);
        let methods = if methods.is_empty() { vec!["ANY"] } else { methods };
        for method in methods {
            out.fact_on(file, owner, lines, fact::API_EXPOSE, &key, method, literal, "");
        }
    }
}

/// actix-web's `#[scope("/api")]` on the modules around a function.
fn module_scopes(file: &File, at: At) -> String {
    let tree = file.tree;
    let mut prefix = String::new();
    let mut scope = tree.get(at).scope;
    for _ in 0..16 {
        let holder = tree.parent(scope);
        if holder == NONE {
            break;
        }
        for attribute in file.names.attributes(tree, holder) {
            if last_segment(attribute.path) != "scope" {
                continue;
            }
            let path = file.names.expand(tree, attribute.path, attribute.at);
            let first = attribute.tokens.and_then(|t| tree.groups(t).first().map(|g| g[0]));
            if let Some((key, _)) = first
                .filter(|f| of_framework(file, &path, &["actix_web"]) && file.strings.is_literal(*f))
                .and_then(|f| file.strings.key(f))
            {
                prefix = join_route(&key, &prefix);
            }
        }
        scope = tree.get(scope).scope;
    }
    prefix.trim_end_matches('/').to_string()
}

/// Whether an expanded path belongs to one of these crates. A name that no
/// `use` declaration explains (a star import, `#[macro_use]`) counts when the
/// file names the crate.
fn of_framework(file: &File, path: &str, crates: &[&str]) -> bool {
    match path.split_once("::") {
        Some((first, _)) if crates.contains(&first) => true,
        Some(_) => false,
        None => file.names.mentions(crates),
    }
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

/// What holds routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    /// A chain of calls, by its last call.
    Chain(At),
    /// A variable or parameter.
    Var(usize),
}

enum What {
    Route { method: String, target: String },
    Mount { target: String },
}

struct Entry {
    path: String,
    literal: bool,
    lines: (i64, i64),
    what: What,
}

#[derive(Default)]
struct Group {
    /// The prefix it has itself: `web::scope("/api")`.
    own: Option<(String, bool)>,
    entries: Vec<Entry>,
    /// The groups that hold it, and the prefix each gives it.
    held_by: Vec<(usize, String, bool)>,
}

struct Groups<'f, 'a> {
    file: &'f File<'a>,
    known: HashMap<Holder, usize>,
    list: Vec<Group>,
    /// Holders that are known but not read yet.
    todo: Vec<Holder>,
    chains: HashMap<At, usize>,
    /// Whether a chain builds a router, by its last call.
    routers: HashMap<At, bool>,
}

/// What an argument of `.route(path, x)` handles: the methods with their handlers.
type Handlers = Vec<(String, String)>;

impl<'f, 'a> Groups<'f, 'a> {
    fn new(file: &'f File<'a>) -> Self {
        let chains = file.names.tops.iter().enumerate().map(|(i, top)| (*top, i)).collect();
        Groups {
            file,
            known: HashMap::new(),
            list: Vec::new(),
            todo: Vec::new(),
            chains,
            routers: HashMap::new(),
        }
    }

    fn chain(&self, top: At) -> Option<&'f Chain<'a>> {
        self.chains.get(&top).map(|i| &self.file.chains[*i])
    }

    fn group(&mut self, holder: Holder) -> usize {
        if let Some(id) = self.known.get(&holder) {
            return *id;
        }
        let id = self.list.len();
        self.list.push(Group::default());
        self.known.insert(holder, id);
        self.todo.push(holder);
        id
    }

    fn read(&mut self) {
        let tops: Vec<At> = self.file.names.tops.clone();
        for top in tops {
            if self.is_router(top) {
                self.group(Holder::Chain(top));
            }
        }
        // `routes![...]` that no `.mount(...)` takes: returned, or in a variable.
        let tree = self.file.tree;
        for at in 0..tree.len() {
            if tree.kind(at) == "macro_invocation" && self.routes_macro(at).is_some() && returned(self.file, at) {
                let id = self.group(Holder::Chain(at));
                self.attach(at, id, String::new(), true, tree.get(at).lines);
            }
        }
        while let Some(holder) = self.todo.pop() {
            match holder {
                Holder::Chain(top) => self.read_chain(top),
                Holder::Var(var) => self.read_var(var),
            }
        }
    }

    /// A variable holds what it is given; an assignment in a branch may leave
    /// what was there.
    fn read_var(&mut self, id: usize) {
        let var = self.file.names.vars.get(id).value.clone();
        let group = self.group(Holder::Var(id));
        if let Some(value) = var.value {
            let lines = self.file.tree.get(value).lines;
            self.attach(value, group, String::new(), true, lines);
        }
        if let Some(before) = var.before.filter(|_| var.maybe) {
            let held = self.group(Holder::Var(before));
            self.hold(held, group, String::new(), true);
        }
    }

    fn hold(&mut self, inner: usize, outer: usize, prefix: String, literal: bool) {
        if inner != outer {
            self.list[inner].held_by.push((outer, prefix, literal));
        }
    }

    fn read_chain(&mut self, top: At) {
        let file = self.file;
        let tree = file.tree;
        let Some(chain) = self.chain(top) else { return };
        let mut group = self.group(Holder::Chain(top));
        match tree.kind(chain.base) {
            "identifier" => {
                if let Some(id) = file.names.vars.find(tree.text(chain.base), chain.base) {
                    let held = self.group(Holder::Var(id));
                    if file.names.vars.get(id).value.kind == VarKind::Parameter {
                        // `cfg.service(x);` changes what the parameter stands for.
                        group = held;
                    } else {
                        self.hold(held, group, String::new(), true);
                    }
                }
            }
            "call_expression" if self.resource(chain.base).is_some() => {
                self.attach_call(top, group, "", true, tree.get(top).lines);
                return;
            }
            "call_expression" => match self.base_prefix(chain.base) {
                Some(own) => self.list[group].own = own,
                None => self.mount(chain.base, group, String::new(), true, tree.get(chain.base).lines),
            },
            // `routes!(list, create).layer(...)`
            "macro_invocation" => self.attach(chain.base, group, String::new(), true, tree.get(chain.base).lines),
            // `self.orders_router().merge(...)`
            "self" => {
                if let (Some(first), Some(own)) = (chain.steps.first(), file.names.own_type(tree, chain.base)) {
                    if chain.steps.len() > 1 {
                        let target = format!("{own}::{}", first.name);
                        self.add(group, String::new(), true, first.lines, What::Mount { target });
                    }
                }
            }
            _ => {}
        }
        for step in &chain.steps {
            self.step(step, group);
        }
    }

    /// For the call a router starts with: `Some(prefix)` when it makes an empty
    /// one, `None` when it is a function of the project.
    #[allow(clippy::type_complexity, reason = "a prefix that may be missing")]
    fn base_prefix(&self, call: At) -> Option<Option<(String, bool)>> {
        let file = self.file;
        let callee = file.tree.called_path(call)?;
        let path = file.path(callee);
        let name = last_segment(&path);
        let holder = last_segment(path_before(&path));
        let known = |crates: &[&str]| {
            let first = path.split("::").next().unwrap_or("");
            crates.contains(&first) || (!file.names.is_used(first, call) && file.names.mentions(crates))
        };
        let makes = matches!(name, "new" | "default" | "with_openapi" | "with_state");
        let empty = match holder {
            "Router" | "OpenApiRouter" | "ApiRouter" => makes && known(&["axum", "aide", "utoipa_axum"]),
            "App" => makes && known(&["actix_web"]),
            "Route" => makes && known(&["poem"]),
            "rocket" | "Rocket" => matches!(name, "build" | "ignite" | "custom") && known(&["rocket"]),
            _ => false,
        };
        if empty {
            return Some(None);
        }
        let prefixed = match holder {
            "Scope" => name == "new" && known(&["actix_web"]),
            "web" => name == "scope" && known(&["actix_web"]),
            "actix_web" => name == "scope",
            _ => false,
        };
        if prefixed || (path == "scope" && file.names.mentions(&["actix_web"])) {
            let first = file.tree.arguments(call).first().copied();
            return Some(Some(first.map_or((String::new(), true), |p| self.prefix(p))));
        }
        None
    }

    /// The prefix written at `at`; a hole when it cannot be read.
    fn prefix(&self, at: At) -> (String, bool) {
        self.file
            .strings
            .key(at)
            .unwrap_or_else(|| (format!("${{{}}}", one_line(self.file.tree.text(at))), false))
    }

    /// Whether a chain of calls builds a router, for a reason seen in this file.
    fn is_router(&mut self, top: At) -> bool {
        // The chains that start from the value of another: followed down, then
        // all answered with what the last one says.
        let mut asked = Vec::new();
        let mut at = top;
        let answer = loop {
            if let Some(known) = self.routers.get(&at) {
                break *known;
            }
            asked.push(at);
            if asked.len() > 64 {
                break false;
            }
            match self.router_or_next(at) {
                Ok(answer) => break answer,
                Err(next) => at = next,
            }
        };
        for at in asked {
            self.routers.insert(at, answer);
        }
        answer
    }

    /// The answer for one chain, or the chain that has it.
    fn router_or_next(&self, top: At) -> Result<bool, At> {
        let file = self.file;
        let tree = file.tree;
        let Some(chain) = self.chain(top) else { return Ok(false) };
        if chain.steps.iter().any(|s| self.is_router_step(s)) {
            return Ok(true);
        }
        // These say nothing alone: a setting is merged too, a service is a word.
        let joins = chain
            .steps
            .iter()
            .any(|s| matches!(s.name, "merge" | "service" | "configure"));
        match tree.kind(chain.base) {
            "call_expression" => {
                if self.base_prefix(chain.base).is_some() {
                    return Ok(true);
                }
                Ok(joins && self.makes_router(chain.base) || returned(file, top))
            }
            "identifier" => {
                let Some(id) = file.names.vars.find(tree.text(chain.base), chain.base) else {
                    return Ok(false);
                };
                let var = &file.names.vars.get(id).value;
                if var.declared.is_some_and(|t| is_router_type(tree.text(t))) {
                    return Ok(true);
                }
                match var.value.map(|v| tree.strip(v)) {
                    Some(value) if joins && self.makes_router(value) => Ok(true),
                    Some(value) if self.chains.contains_key(&value) => Err(value),
                    _ => Ok(self.configures(chain.base, id)),
                }
            }
            _ => Ok(false),
        }
    }

    /// Whether the function called is one of this file that returns a router.
    fn makes_router(&self, call: At) -> bool {
        let tree = self.file.tree;
        let Some(callee) = tree.called_path(call) else {
            return false;
        };
        let function = self.file.names.functions.get(last_segment(tree.text(callee)));
        let returns = function.and_then(|f| tree.child(*f, "return_type"));
        returns.is_some_and(|t| is_router_type(tree.text(t)))
    }

    /// Whether the variable is the parameter of a closure given to `.configure(...)`.
    fn configures(&self, at: At, id: usize) -> bool {
        let tree = self.file.tree;
        if self.file.names.vars.get(id).value.kind != VarKind::Parameter {
            return false;
        }
        let mut holder = at;
        for _ in 0..64 {
            holder = tree.parent(holder);
            if holder == NONE || tree.kind(holder) == "function_item" {
                return false;
            }
            if tree.kind(holder) == "closure_expression" {
                return super::sql::called_with(self.file, holder) == Some("configure");
            }
        }
        false
    }

    /// Calls that only a router of a framework has, with the arguments it takes.
    fn is_router_step(&self, step: &Step<'a>) -> bool {
        let file = self.file;
        let arguments = file.tree.arguments(step.call);
        let axum = file.names.mentions(&["axum", "aide", "utoipa_axum"]);
        let path = |at: &At| {
            let key = file.strings.key(*at);
            key.is_some_and(|(k, _)| k.starts_with('/'))
        };
        match (step.name, arguments.as_slice()) {
            ("route" | "api_route", [at, handler]) => {
                (axum && path(at) && self.methods(*handler).is_some()) || self.endpoint(*handler).is_some()
            }
            ("route_service" | "nest_service" | "nest" | "nest_api_service", [at, _]) if axum => path(at),
            ("nest" | "at", [at, _]) => file.names.mentions(&["poem"]) && path(at),
            ("mount", [at, what]) => {
                file.names.mentions(&["rocket"]) && path(at) && self.routes_macro(file.tree.strip(*what)).is_some()
            }
            ("routes", [what]) => {
                let what = file.tree.strip(*what);
                let what = self.chain(what).map_or(what, |c| c.base);
                self.routes_macro(what).is_some()
            }
            ("service", [what]) => {
                let what = file.tree.strip(*what);
                self.chain(what)
                    .is_some_and(|c| file.tree.kind(c.base) == "call_expression" && self.is_resource_or_scope(c.base))
            }
            _ => false,
        }
    }

    fn is_resource_or_scope(&self, call: At) -> bool {
        self.resource(call).is_some() || matches!(self.base_prefix(call), Some(Some(_)))
    }

    /// The paths of `web::resource("/x")` and `web::resource(["/x", "/y"])`.
    fn resource(&self, call: At) -> Option<Vec<(String, bool)>> {
        let file = self.file;
        let path = file.path(file.tree.called_path(call)?);
        let makes = matches!(last_segment(&path), "resource")
            || (last_segment(&path) == "new" && last_segment(path_before(&path)) == "Resource");
        if !makes || !file.names.mentions(&["actix_web"]) {
            return None;
        }
        let first = file.tree.strip(*file.tree.arguments(call).first()?);
        if file.tree.kind(first) == "array_expression" {
            return Some(file.tree.children(first).map(|p| self.prefix(p)).collect());
        }
        Some(vec![self.prefix(first)])
    }

    fn step(&mut self, step: &Step<'a>, group: usize) {
        let file = self.file;
        let arguments = file.tree.arguments(step.call);
        let axum = file.names.mentions(&["axum", "aide", "utoipa_axum"]);
        let actix = file.names.mentions(&["actix_web"]);
        let lines = step.lines;
        match (step.name, arguments.as_slice()) {
            ("route" | "api_route", [path, handler]) => {
                let handlers = self.endpoint(*handler).map(|e| vec![e]);
                let handlers = handlers.or_else(|| self.methods(*handler).filter(|_| axum));
                self.routes(group, *path, handlers, lines);
            }
            ("at", [path, handler]) if file.names.mentions(&["poem"]) => {
                let handlers = self.methods(*handler).unwrap_or_else(|| {
                    let target = self.handler(*handler);
                    vec![("ANY".to_string(), target)]
                });
                self.routes(group, *path, Some(handlers), lines);
            }
            ("route_service", [path, service]) if axum => {
                let handlers = vec![("ANY".to_string(), self.handler(*service))];
                self.routes(group, *path, Some(handlers), lines);
            }
            ("nest_service", [path, service]) if axum => {
                // A router is a service too.
                if self.holds_routes(*service) {
                    let (prefix, literal) = self.prefix(*path);
                    self.attach(*service, group, prefix, literal, lines);
                } else {
                    self.routes(group, *path, Some(vec![("ANY".to_string(), String::new())]), lines);
                }
            }
            ("nest" | "nest_api_service" | "nest_no_strip" | "mount", [path, inner]) => {
                let (prefix, literal) = self.prefix(*path);
                self.attach(*inner, group, prefix, literal, lines);
            }
            ("routes", [list]) if file.names.mentions(&["utoipa_axum"]) => {
                self.attach(*list, group, String::new(), true, lines);
            }
            ("merge", [inner]) if axum => self.attach(*inner, group, String::new(), true, lines),
            ("service" | "configure", [inner]) if actix => self.attach(*inner, group, String::new(), true, lines),
            _ => {}
        }
    }

    /// Adds the routes of one path.
    fn routes(&mut self, group: usize, path: At, handlers: Option<Handlers>, lines: (i64, i64)) {
        let Some((path, literal)) = self.file.strings.key(path) else {
            return;
        };
        // `.route("snapshot", h)` of something else, or a path nobody can read.
        let actix = self.file.names.mentions(&["actix_web"]);
        if !(path.starts_with('/') || url_shape(&path).is_some() || (actix && handlers.is_some())) {
            return;
        }
        // The route is there, but what it answers to is made somewhere else.
        let (handlers, readable) = match handlers {
            Some(handlers) => (handlers, true),
            None => (vec![("ANY".to_string(), String::new())], false),
        };
        for (method, target) in handlers {
            let what = What::Route { method, target };
            self.add(group, path.clone(), literal && readable, lines, what);
        }
    }

    fn add(&mut self, group: usize, path: String, literal: bool, lines: (i64, i64), what: What) {
        self.list[group].entries.push(Entry {
            path,
            literal,
            lines,
            what,
        });
    }

    /// Whether the value is a router this file shows: one written here or a
    /// variable that holds one.
    fn holds_routes(&mut self, at: At) -> bool {
        let tree = self.file.tree;
        let at = tree.strip(at);
        if self.chains.contains_key(&at) {
            return self.is_router(at);
        }
        if tree.kind(at) != "identifier" {
            return false;
        }
        let var = self.file.names.vars.find(tree.text(at), at);
        let value = var.and_then(|v| self.file.names.vars.get(v).value.value);
        match value.map(|v| tree.strip(v)) {
            Some(value) if self.chains.contains_key(&value) => self.is_router(value),
            _ => false,
        }
    }

    /// Puts what stands at `at` under a prefix of a group.
    fn attach(&mut self, at: At, group: usize, prefix: String, literal: bool, lines: (i64, i64)) {
        let file = self.file;
        let tree = file.tree;
        let mut open = vec![at];
        let mut left = 256;
        while let Some(at) = open.pop() {
            left -= 1;
            if left == 0 {
                return;
            }
            let at = tree.strip(at);
            match tree.kind(at) {
                "call_expression" => self.attach_call(at, group, &prefix, literal, lines),
                "identifier" => {
                    let name = tree.text(at);
                    match file.names.vars.find(name, at) {
                        Some(id) => {
                            let held = self.group(Holder::Var(id));
                            self.hold(held, group, prefix.clone(), literal);
                        }
                        None => {
                            let target = file.path(at);
                            self.add(group, prefix.clone(), literal, lines, What::Mount { target });
                        }
                    }
                }
                "scoped_identifier" => {
                    let target = file.path(at);
                    self.add(group, prefix.clone(), literal, lines, What::Mount { target });
                }
                "macro_invocation" => {
                    for (target, lines) in self.routes_macro(at).unwrap_or_default() {
                        self.add(group, prefix.clone(), literal, lines, What::Mount { target });
                    }
                }
                "closure_expression" => {
                    // `.configure(|cfg| { cfg.service(x); })`
                    let parameter = tree.child(at, "parameters").and_then(|p| tree.children(p).next());
                    let parameter = parameter.map(|p| tree.child(p, "pattern").unwrap_or(p));
                    let id = parameter.and_then(|p| file.names.vars.find(tree.text(p), p));
                    if let Some(id) = id {
                        let held = self.group(Holder::Var(id));
                        self.hold(held, group, prefix.clone(), literal);
                    }
                }
                "tuple_expression" => open.extend(tree.children(at)),
                "if_expression" => {
                    open.extend(tree.child(at, "consequence"));
                    open.extend(tree.child(at, "alternative"));
                }
                "else_clause" => open.extend(tree.children(at)),
                "match_expression" => {
                    if let Some(body) = tree.child(at, "body") {
                        open.extend(tree.children(body).filter_map(|arm| tree.child(arm, "value")));
                    }
                }
                "block" => open.extend(tree.children(at).last()),
                "expression_statement" if !tree.text(at).ends_with(';') => open.extend(tree.children(at).last()),
                _ => {}
            }
        }
    }

    fn attach_call(&mut self, at: At, group: usize, prefix: &str, literal: bool, lines: (i64, i64)) {
        let file = self.file;
        let tree = file.tree;
        let Some(chain) = self.chain(at) else { return };
        if tree.kind(chain.base) == "call_expression" {
            if let Some(paths) = self.resource(chain.base) {
                for (method, target, lines) in self.resource_handlers(chain) {
                    for (path, known) in &paths {
                        let what = What::Route {
                            method: method.clone(),
                            target: target.clone(),
                        };
                        let path = if prefix.is_empty() {
                            path.clone()
                        } else {
                            join_route(prefix, path)
                        };
                        self.add(group, path, *known && literal, lines, what);
                    }
                }
                return;
            }
            if chain.steps.is_empty() && self.base_prefix(chain.base).is_none() {
                self.mount(at, group, prefix.to_string(), literal, lines);
                return;
            }
        }
        let own_method = match (tree.kind(chain.base), chain.steps.as_slice()) {
            ("self", [only]) => file.names.own_type(tree, at).map(|own| format!("{own}::{}", only.name)),
            _ => None,
        };
        if let Some(target) = own_method {
            self.add(group, prefix.to_string(), literal, lines, What::Mount { target });
            return;
        }
        let held = self.group(Holder::Chain(at));
        self.hold(held, group, prefix.to_string(), literal);
    }

    /// `orders::router(state)`: the routes that function registers.
    fn mount(&mut self, call: At, group: usize, prefix: String, literal: bool, lines: (i64, i64)) {
        let file = self.file;
        let tree = file.tree;
        let Some(callee) = tree.called_path(call) else { return };
        let target = file.path(callee);
        // `Router::from(router)` is the same router as one of another crate.
        let converts = last_segment(&target) == "from" && is_router_type(path_before(&target));
        if converts || matches!(target.as_str(), "Ok" | "Some" | "Box::new") {
            for argument in tree.arguments(call) {
                self.attach(argument, group, prefix.clone(), literal, lines);
            }
            return;
        }
        // `SwaggerUi::new("/docs")` makes a value of a crate. A type of this
        // file, or any other function of a type, may well return a router.
        let maker = last_segment(path_before(&target)).starts_with(char::is_uppercase)
            && (last_segment(&target) == "new"
                || last_segment(&target) == "default"
                || last_segment(&target) == "builder"
                || last_segment(&target).starts_with("from")
                || last_segment(&target).starts_with("with_"));
        if maker {
            return;
        }
        // A closure kept in a variable is no function that can be found by name.
        let is_variable =
            tree.kind(callee) == "identifier" && file.names.vars.find(tree.text(callee), callee).is_some();
        if !is_variable {
            self.add(group, prefix.clone(), literal, lines, What::Mount { target });
        }
        // `with_auth(orders::router())` hands on what it is given.
        let takes = self.router_parameters(callee);
        for (i, argument) in tree.arguments(call).into_iter().enumerate() {
            if takes.contains(&i) || self.holds_routes(argument) {
                self.attach(argument, group, prefix.clone(), literal, lines);
            }
        }
    }

    /// The places of the parameters that are routers, for a function of this file.
    fn router_parameters(&self, callee: At) -> Vec<usize> {
        let tree = self.file.tree;
        let function = match tree.kind(callee) {
            "identifier" => self.file.names.functions.get(tree.text(callee)),
            _ => None,
        };
        let Some(parameters) = function.and_then(|f| tree.child(*f, "parameters")) else {
            return Vec::new();
        };
        let types = tree.children(parameters).filter(|p| tree.kind(*p) == "parameter");
        let types = types.map(|p| tree.child(p, "type").map_or("", |t| tree.text(t)));
        types
            .enumerate()
            // `Router<S>`, not `impl Fn(Router) -> Router`.
            .filter(|(_, t)| !t.contains('(') && is_router_type(t.split('<').next().unwrap_or(t)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The handlers named in `routes![a, orders::b]` of rocket and utoipa-axum.
    fn routes_macro(&self, at: At) -> Option<Vec<(String, (i64, i64))>> {
        let file = self.file;
        let tree = file.tree;
        if tree.kind(at) != "macro_invocation" || !file.names.mentions(&["rocket", "utoipa_axum"]) {
            return None;
        }
        let name = tree.text(tree.child(at, "macro")?);
        if !matches!(last_segment(name), "routes" | "openapi_get_routes") {
            return None;
        }
        let tokens = tree.children(at).find(|c| tree.kind(*c) == "token_tree")?;
        let named = tree.groups(tokens).into_iter().map(|g| {
            let path = file.names.expand(tree, &tree.joined(&g), g[0]);
            (path, (tree.get(g[0]).lines.0, tree.get(g[g.len() - 1]).lines.1))
        });
        Some(named.collect())
    }

    /// The methods of `get(list).post(create)`, `any(h)`, `on(MethodFilter::GET, h)`.
    fn methods(&self, at: At) -> Option<Handlers> {
        let file = self.file;
        let tree = file.tree;
        let mut found: Handlers = Vec::new();
        let mut at = tree.strip(at);
        // A variable that holds them, followed a few times.
        for _ in 0..8 {
            let Some(chain) = self.chain(at) else {
                if tree.kind(at) != "identifier" {
                    return None;
                }
                let id = file.names.vars.find(tree.text(at), at)?;
                at = tree.strip(file.names.vars.get(id).value.value?);
                continue;
            };
            let mut added: Handlers = Vec::new();
            for step in &chain.steps {
                added.extend(self.method_call(step.name, step.call).unwrap_or_default());
            }
            let base = chain.base;
            if tree.kind(base) == "identifier" {
                added.extend(found);
                found = added;
                at = base;
                continue;
            }
            let path = file.path(tree.called_path(base)?);
            let first = path.split("::").next().unwrap_or("");
            let known = ["axum", "aide", "poem"].contains(&first)
                || (path_before(&path).is_empty() && !file.names.functions.contains_key(path.as_str()))
                || (first == "routing" && file.names.mentions(&["axum"]));
            if !known {
                return None;
            }
            let name = last_segment(&path);
            let mut all = match name {
                "new" if last_segment(path_before(&path)) == "MethodRouter" => Vec::new(),
                _ => self.method_call(name, base)?,
            };
            all.extend(added);
            all.extend(found);
            return Some(all);
        }
        None
    }

    /// The methods and handlers of one `get(h)`, or `None` when it is no such call.
    fn method_call(&self, name: &str, call: At) -> Option<Handlers> {
        let tree = self.file.tree;
        let arguments = tree.arguments(call);
        let plain = name
            .strip_suffix("_service")
            .or(name.strip_suffix("_with"))
            .unwrap_or(name);
        let service = name.ends_with("_service");
        let target = |at: At| if service { String::new() } else { self.handler(at) };
        match (plain, arguments.as_slice()) {
            ("any", [handler, ..]) => Some(vec![("ANY".to_string(), target(*handler))]),
            ("on", [filter, handler, ..]) => {
                let verbs = verbs_in(tree.text(*filter));
                let verbs = if verbs.is_empty() { vec!["ANY"] } else { verbs };
                Some(verbs.into_iter().map(|v| (v.to_string(), target(*handler))).collect())
            }
            (verb, [handler, ..]) => Some(vec![(http_verb(verb)?.to_string(), target(*handler))]),
            _ => None,
        }
    }

    /// actix-web: `web::get().to(h)`, `web::method(Method::GET).to(h)`.
    fn endpoint(&self, at: At) -> Option<(String, String)> {
        let file = self.file;
        let tree = file.tree;
        let chain = self.chain(tree.strip(at))?;
        if !file.names.mentions(&["actix_web"]) {
            return None;
        }
        let path = file.path(tree.called_path(chain.base)?);
        let before = path_before(&path);
        if !(before == "web" || before == "actix_web::web") {
            return None;
        }
        let name = last_segment(&path);
        let mut method = match name {
            "method" => verbs_in(tree.text(chain.base)).first().copied().unwrap_or("ANY"),
            "route" | "to" => "ANY",
            verb => http_verb(verb)?,
        };
        let mut target = String::new();
        for step in &chain.steps {
            match step.name {
                "to" => {
                    target = tree
                        .arguments(step.call)
                        .first()
                        .map_or(String::new(), |h| self.handler(*h))
                }
                "method" => method = verbs_in(tree.text(step.call)).last().copied().unwrap_or("ANY"),
                // `guard(guard::Get())`
                "guard" => {
                    let guard = tree.arguments(step.call).first().and_then(|g| tree.called_path(*g));
                    if let Some(verb) = guard.and_then(|g| http_verb(last_segment(tree.text(g)))) {
                        method = verb;
                    }
                }
                _ => {}
            }
        }
        Some((method.to_string(), target))
    }

    /// `web::resource("/x").route(web::get().to(a)).post(b)`.
    fn resource_handlers(&self, chain: &Chain<'a>) -> Vec<(String, String, (i64, i64))> {
        let tree = self.file.tree;
        let mut found = Vec::new();
        for step in &chain.steps {
            let first = tree.arguments(step.call).first().copied();
            let Some(first) = first else { continue };
            match step.name {
                "route" => found.extend(self.endpoint(first).map(|(m, t)| (m, t, step.lines))),
                "to" => found.push(("ANY".to_string(), self.handler(first), step.lines)),
                verb if http_verb(verb).is_some() => found.push((
                    http_verb(verb).unwrap_or("ANY").to_string(),
                    self.handler(first),
                    step.lines,
                )),
                _ => {}
            }
        }
        found
    }

    fn handler(&self, at: At) -> String {
        handler(self.file, at)
    }

    /// The prefixes of every group, then a fact for each entry under each.
    fn give(&self, out: &mut Out) {
        let prefixes = self.prefixes();
        for (group, prefixes) in self.list.iter().zip(&prefixes) {
            for entry in &group.entries {
                for (prefix, known) in prefixes {
                    self.entry(entry, prefix, *known, out);
                }
            }
        }
    }

    fn entry(&self, entry: &Entry, prefix: &str, known: bool, out: &mut Out) {
        let literal = entry.literal && known;
        match &entry.what {
            What::Route { method, target } => {
                // axum serves the "/" of a nested router at the prefix itself.
                let at_prefix = entry.path == "/" && !self.file.names.mentions(&["actix_web", "poem"]);
                let key = if prefix.is_empty() && entry.path.starts_with('/') {
                    entry.path.clone()
                } else if at_prefix {
                    rooted(&join_route(prefix, ""))
                } else {
                    rooted(&join_route(prefix, &entry.path))
                };
                out.fact_for(self.file, entry.lines, fact::API_EXPOSE, &key, method, literal, target);
            }
            What::Mount { target } => {
                let key = joined_prefix(prefix, &entry.path);
                out.fact_for(self.file, entry.lines, fact::API_MOUNT, &key, "", literal, target);
            }
        }
    }

    /// For each group the prefixes it stands under. Goes from the groups that
    /// hold others down, without recursion and without going in circles.
    fn prefixes(&self) -> Vec<Vec<(String, bool)>> {
        let mut done: Vec<Option<Vec<(String, bool)>>> = (0..self.list.len()).map(|_| None).collect();
        let mut asked = vec![false; self.list.len()];
        for start in 0..self.list.len() {
            let mut open = vec![start];
            while let Some(id) = open.last().copied() {
                if done[id].is_some() {
                    open.pop();
                    continue;
                }
                let waiting: Vec<usize> = self.list[id]
                    .held_by
                    .iter()
                    .map(|(outer, _, _)| *outer)
                    .filter(|outer| done[*outer].is_none() && !asked[*outer])
                    .collect();
                if !asked[id] && !waiting.is_empty() {
                    asked[id] = true;
                    open.extend(waiting);
                    continue;
                }
                done[id] = Some(self.prefixes_of(id, &done));
                open.pop();
            }
        }
        done.into_iter().map(Option::unwrap_or_default).collect()
    }

    fn prefixes_of(&self, id: usize, done: &[Option<Vec<(String, bool)>>]) -> Vec<(String, bool)> {
        let group = &self.list[id];
        let mut found: Vec<(String, bool)> = Vec::new();
        for (outer, prefix, literal) in &group.held_by {
            for (before, known) in done[*outer].iter().flatten() {
                let whole = (joined_prefix(before, prefix), *known && *literal);
                if found.len() < MOST_PREFIXES && whole.0.len() < LONGEST_PREFIX && !found.contains(&whole) {
                    found.push(whole);
                }
            }
        }
        if found.is_empty() {
            found.push((String::new(), true));
        }
        if let Some((own, literal)) = &group.own {
            for (prefix, known) in &mut found {
                *prefix = joined_prefix(prefix, own);
                *known &= *literal;
            }
        }
        found
    }
}

/// Two prefixes as one: "" when both are nothing but slashes.
fn joined_prefix(outer: &str, inner: &str) -> String {
    let (outer, inner) = (outer.trim_end_matches('/'), inner.trim_end_matches('/'));
    match (outer.is_empty(), inner.is_empty()) {
        (_, true) => outer.to_string(),
        (true, false) => rooted(inner),
        (false, false) => join_route(outer, inner),
    }
}

fn rooted(path: &str) -> String {
    if path.starts_with('/') || path.starts_with("${") {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

fn is_router_type(written: &str) -> bool {
    written.split(|c: char| !c.is_alphanumeric() && c != '_').any(|word| {
        matches!(
            word,
            "Router" | "OpenApiRouter" | "ApiRouter" | "ServiceConfig" | "Scope" | "Resource" | "Rocket"
        )
    })
}

/// Whether an expression is what its function returns, and the function says
/// that it returns a router or a list of routes.
fn returned(file: &File, at: At) -> bool {
    let tree = file.tree;
    let function = tree.get(at).function;
    if function == NONE {
        return false;
    }
    let returns = tree.child(function, "return_type").map_or("", |t| tree.text(t));
    let routes = tree.kind(at) == "macro_invocation" && returns.contains("Route");
    if !(routes || is_router_type(returns)) {
        return false;
    }
    let mut at = at;
    for _ in 0..16 {
        let parent = tree.parent(at);
        match tree.kind(parent) {
            "return_expression" | "try_expression" | "await_expression" | "parenthesized_expression" => {}
            "block" if tree.get(at).end != tree.get(parent).end => return false,
            "block" if tree.parent(parent) == function => return true,
            "block"
            | "if_expression"
            | "else_clause"
            | "match_arm"
            | "match_block"
            | "match_expression"
            | "expression_statement" => {
                if tree.kind(parent) == "expression_statement" && tree.kind(at) == "return_expression" {
                    return true;
                }
                if tree.kind(parent) == "expression_statement" && tree.text(parent).ends_with(';') {
                    return false;
                }
            }
            _ => return false,
        }
        at = parent;
    }
    false
}

/// The function that handles a route, as the `use` declarations spell it out;
/// "" for a closure, whose code belongs to the function around it.
fn handler(file: &File, at: At) -> String {
    let tree = file.tree;
    let mut at = tree.strip(at);
    for _ in 0..4 {
        match tree.kind(at) {
            "identifier" => {
                if file.names.vars.find(tree.text(at), at).is_some() {
                    return String::new();
                }
                return file.path(at);
            }
            "scoped_identifier" => return file.path(at),
            "generic_function" => match tree.child(at, "function") {
                Some(function) => at = function,
                None => return String::new(),
            },
            // `self.list`, `list.layer(x)`: what the calls start from.
            "call_expression" => {
                let chain = tree.chain(at);
                if chain.steps.is_empty() {
                    return String::new();
                }
                at = chain.base;
            }
            _ => return String::new(),
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// warp
// ---------------------------------------------------------------------------

/// `warp::path!("orders" / u32).and(warp::get()).and_then(show)`. What is put
/// in front of a filter somewhere else cannot be seen, so a route of warp is
/// never certain.
fn warp(file: &File, chain: &Chain, out: &mut Out) {
    let tree = file.tree;
    let Some(last) = chain
        .steps
        .iter()
        .rev()
        .find(|s| matches!(s.name, "map" | "and_then" | "then"))
    else {
        return;
    };
    let mut path = String::new();
    let mut method = "ANY";
    let mut filters = vec![chain.base];
    for step in chain.steps.iter().take_while(|s| !std::ptr::eq(*s, last)) {
        if step.name == "and" {
            filters.extend(tree.arguments(step.call));
        }
    }
    let mut any = false;
    for filter in filters {
        let filter = tree.strip(filter);
        match tree.kind(filter) {
            "macro_invocation" => {
                let name = tree.child(filter, "macro").map_or("", |m| tree.text(m));
                if file.names.expand(tree, name, filter) != "warp::path" {
                    continue;
                }
                let Some(tokens) = tree.children(filter).find(|c| tree.kind(*c) == "token_tree") else {
                    continue;
                };
                any = true;
                for token in tree.groups(tokens).into_iter().flatten() {
                    match tree.kind(token) {
                        "/" | ".." => {}
                        "string_literal" => {
                            let part = file.strings.key(token).map_or(String::new(), |k| k.0);
                            path.push_str(&format!("/{}", part.trim_matches('/')));
                        }
                        _ => path.push_str(&format!("/{{{}}}", tree.text(token))),
                    }
                }
            }
            "call_expression" => {
                let Some(callee) = tree.called_path(filter) else {
                    continue;
                };
                let called = file.path(callee);
                let Some(name) = called.strip_prefix("warp::") else {
                    continue;
                };
                match strip_type_arguments(name).as_str() {
                    "path" | "path::path" => {
                        let first = tree.arguments(filter).first().copied();
                        if let Some(part) = first.and_then(|f| file.strings.of(f, For::Key)) {
                            any = true;
                            path.push_str(&format!("/{}", part.key().0.trim_matches('/')));
                        }
                    }
                    "path::param" => {
                        let of = tree.text(tree.callee(filter).unwrap_or(filter));
                        path.push_str(&format!("/{{{}}}", type_name(last_segment(of))));
                    }
                    "path::end" => any = true,
                    name => method = http_verb(name.trim_start_matches("method::")).unwrap_or(method),
                }
            }
            _ => {}
        }
    }
    if any {
        let key = if path.is_empty() { "/" } else { &path };
        let first = tree.get(chain.base).lines.0;
        let target = tree
            .arguments(last.call)
            .first()
            .map_or(String::new(), |h| handler(file, *h));
        out.fact_for(
            file,
            (first, last.lines.1),
            fact::API_EXPOSE,
            key,
            method,
            false,
            &target,
        );
    }
}
