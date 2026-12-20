//! Routes: net/http, gin, echo, fiber, chi and gorilla/mux.
//!
//! A router is remembered with the prefix it has inside this file. Where that
//! starts is only known at the end: a router can be mounted after its routes
//! were added. So routes are collected first and become facts last.

use super::imports::{Import, Library};
use super::syntax::{field, unwrap};
use super::texts::Key;
use super::types::{Home, Type};
use super::walk::{arguments, Call, Made, Reader, Value};
use crate::facts::{fact_about, fact_site, join_route};
use argus_core::{fact, SymbolRec};
use std::collections::HashMap;
use std::rc::Rc;
use tree_sitter::Node;

#[derive(Debug)]
pub(super) struct Router<'a> {
    pub library: Library,
    /// The router it is a group of, in the end; itself when it is none.
    base: usize,
    /// What stands between its base and it.
    path: Key,
    /// Only for a base: it came in from outside with a prefix nobody can see here.
    open: bool,
    /// Only for a base: where this file puts it under another router.
    mounted: Vec<(usize, Key)>,
    /// Only for a base: the function that gives it back.
    returned_by: Option<&'a str>,
    /// The function of this file that made it, as the call names it: that one has
    /// routes too, which are read in it.
    made_by: String,
    /// Only for a base: it is given away in a field, so it can be mounted elsewhere.
    pub escapes: bool,
    /// Methods every route of it has (`r.Methods("GET").Subrouter()`).
    methods: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Route<'a> {
    router: usize,
    path: Key,
    /// None: any.
    methods: Vec<String>,
    handler: Option<Handler<'a>>,
    owner: &'a SymbolRec,
    lines: (i64, i64),
}

/// Who answers a route: a symbol of this file, or a name.
#[derive(Debug, Clone, Default)]
pub(super) struct Handler<'a> {
    symbol: Option<&'a SymbolRec>,
    target: String,
}

impl<'a> Handler<'a> {
    pub fn symbol(&self) -> Option<&'a SymbolRec> {
        self.symbol
    }

    pub fn target(&self) -> &str {
        &self.target
    }
}

#[derive(Debug)]
pub(super) struct Mount {
    router: usize,
    /// What comes behind the prefix of the router.
    path: Key,
    target: String,
    owner: String,
    lines: (i64, i64),
}

/// A prefix and whether it is all there is.
type Start = (String, bool);

/// Mounts of mounts are followed this far, and a router can stand in this many places.
const MAX_MOUNT_DEPTH: usize = 8;
const MAX_PLACES: usize = 8;

/// A longer prefix is no route; it only grows in a file made to be slow.
const MAX_PREFIX: usize = 2_000;

/// How a router reads the first argument and where the handler stands.
#[derive(Clone, Copy, PartialEq)]
enum Handlers {
    /// The last argument; middleware stands in front of it.
    Last,
    /// The second one; middleware stands behind it (echo).
    Second,
}

fn upper_verb(name: &str) -> bool {
    matches!(
        name,
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" | "CONNECT" | "TRACE"
    )
}

fn title_verb(name: &str) -> bool {
    matches!(
        name,
        "Get" | "Post" | "Put" | "Patch" | "Delete" | "Head" | "Options" | "Connect" | "Trace"
    )
}

/// `(method, path)` of a pattern of `http.ServeMux`: `GET example.com/x/{$}` is
/// `GET` and `/x/`. `None` when it is no pattern.
fn pattern(text: &str) -> Option<(Option<String>, String)> {
    let text = text.trim();
    let (method, rest) = match text.split_once([' ', '\t']) {
        Some((first, rest)) if !first.is_empty() && first.chars().all(|c| c.is_ascii_uppercase()) => {
            (Some(first.to_string()), rest.trim_start())
        }
        _ => (None, text),
    };
    let path = if rest.starts_with("${") {
        rest
    } else {
        &rest[rest.find('/')?..]
    };
    if path.contains(char::is_whitespace) && !path.contains("${") {
        return None;
    }
    Some((method, path.strip_suffix("{$}").unwrap_or(path).to_string()))
}

/// Whether a text can be the path of a route: `tasks.Handle("mail:send", f)` has none.
fn is_path(text: &str) -> bool {
    text.starts_with('/') || text.starts_with("${")
}

impl<'a> Reader<'a> {
    fn add_router(&mut self, library: Library, open: bool) -> usize {
        let id = self.routers.len();
        self.routers.push(Router {
            library,
            base: id,
            path: Key {
                text: String::new(),
                literal: true,
            },
            open,
            mounted: Vec::new(),
            returned_by: None,
            made_by: String::new(),
            escapes: false,
            methods: Vec::new(),
        });
        id
    }

    /// The router `http.HandleFunc` adds to.
    pub fn default_mux(&mut self) -> usize {
        self.add_router(Library::Http, false)
    }

    /// A group of a router.
    fn group(&mut self, of: usize, path: &Key) -> usize {
        let parent = &self.routers[of];
        let text = if parent.path.text.len() > MAX_PREFIX {
            parent.path.text.clone()
        } else {
            join_route(&parent.path.text, &path.text)
        };
        let path = Key {
            // `join_route` makes a `/` of nothing.
            text: if parent.path.text.is_empty() && path.text.is_empty() {
                String::new()
            } else {
                text
            },
            literal: parent.path.literal && path.literal,
        };
        let (library, base, methods) = (parent.library, parent.base, parent.methods.clone());
        let id = self.add_router(library, false);
        self.routers[id].base = base;
        self.routers[id].path = path;
        self.routers[id].methods = methods;
        id
    }

    /// A variable that holds one of several routers: its prefix is a hole.
    pub fn either_router(&mut self, name: &str, one: usize) -> usize {
        let library = self.routers[one].library;
        let id = self.add_router(library, true);
        self.routers[id].path = Key {
            text: format!("${{{name}}}"),
            literal: false,
        };
        id
    }

    pub fn is_router_type(&self, of: &Type<'a>) -> bool {
        whole_or_open(of).is_some()
    }

    /// The router a variable of a type holds. The type says whether something
    /// can stand in front of its routes.
    pub fn router_of_type(&mut self, of: &Type<'a>) -> Option<usize> {
        let open = whole_or_open(of)?;
        let Home::Package(library) = of.home else { return None };
        Some(self.add_router(library, open))
    }

    /// The router a function of this file gives back.
    pub fn router_made_by(&mut self, value: &Value<'a>, function: &str) {
        if let Value::Router(router) = value {
            self.routers[*router].made_by = function.to_string();
        }
    }

    /// `return r`: what calls the function may mount it.
    pub fn router_returned(&mut self, router: usize, function: &'a str) {
        let base = self.routers[router].base;
        if !function.is_empty() {
            self.routers[base].returned_by = Some(function);
        }
    }

    // -----------------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------------

    /// A function of the package of a framework.
    pub fn router_package_call(&mut self, call: &Call<'a>, import: Import<'a>) -> Option<Value<'a>> {
        let library = import.library;
        let made = match (library, call.method) {
            (Library::Gin, "Default" | "New")
            | (Library::Echo, "New")
            | (Library::Fiber, "New")
            | (Library::Chi, "NewRouter" | "NewMux")
            | (Library::Mux, "NewRouter")
            | (Library::Http, "NewServeMux") => self.add_router(library, false),
            (Library::Http, "HandleFunc" | "Handle") => {
                let mux = self.default_mux();
                return Some(self.router_call(call, mux, true));
            }
            (Library::Http, "StripPrefix") => {
                let (prefix, handler) = (call.arg(0)?, call.arg(1)?);
                let key = self.key(prefix.0, prefix.1);
                // One inside another is one with both prefixes, however many there are.
                let both = match handler.0 {
                    Value::Stripped(inner) => {
                        let key = Key {
                            text: join_prefix(&key.text, &inner.0.text),
                            literal: key.literal && inner.0.literal,
                        };
                        (key, inner.1.clone())
                    }
                    handler => (key, handler.clone()),
                };
                return Some(Value::Stripped(Rc::new(both)));
            }
            _ => return None,
        };
        Some(Value::Router(made))
    }

    /// A method of a router. `known` is false when only its name says that it
    /// is one, in a file that imports the framework.
    pub fn router_call(&mut self, call: &Call<'a>, router: usize, known: bool) -> Value<'a> {
        let same = Value::Router(router);
        let library = self.routers[router].library;
        let method = call.method;
        match library {
            Library::Gin | Library::Echo => match method {
                _ if upper_verb(method) => self.expose(call, router, Some(vec![method.to_string()]), 0, library),
                "Any" => self.expose(call, router, Some(Vec::new()), 0, library),
                "Handle" | "Match" | "Add" => {
                    let methods = self.methods_of(call.arg(0));
                    self.expose(call, router, methods, 1, library)
                }
                "Group" => self.group_of(call, router),
                "Use" | "Static" | "StaticFile" | "StaticFS" => same,
                _ => Value::Unknown,
            },
            Library::Fiber => match method {
                _ if title_verb(method) => {
                    self.expose(call, router, Some(vec![method.to_ascii_uppercase()]), 0, library)
                }
                "All" => self.expose(call, router, Some(Vec::new()), 0, library),
                "Add" => {
                    let methods = self.methods_of(call.arg(0));
                    self.expose(call, router, methods, 1, library)
                }
                "Group" => self.group_of(call, router),
                "Route" => self.route_block(call, router),
                "Mount" | "Use" => self.mount(call, router),
                "Static" | "Name" => same,
                _ => Value::Unknown,
            },
            Library::Chi => match method {
                _ if title_verb(method) => {
                    self.expose(call, router, Some(vec![method.to_ascii_uppercase()]), 0, library);
                    Value::Unknown
                }
                "Method" | "MethodFunc" => {
                    let methods = self.methods_of(call.arg(0));
                    self.expose(call, router, methods, 1, library);
                    Value::Unknown
                }
                "Handle" | "HandleFunc" => self.handle(call, router, known),
                "Route" | "Group" => self.route_block(call, router),
                "Mount" => self.mount(call, router),
                "With" => same,
                _ => Value::Unknown,
            },
            Library::Mux => match method {
                "HandleFunc" | "Handle" => self.handle(call, router, known),
                "StrictSlash" | "SkipClean" | "UseEncodedPath" => same,
                "Use" | "Walk" | "Get" | "GetRoute" | "ServeHTTP" | "Match" => Value::Unknown,
                _ => {
                    let root = Key {
                        text: String::new(),
                        literal: true,
                    };
                    let route = self.add_route(call, router, root, Vec::new(), None);
                    self.route_call(call, route)
                }
            },
            _ => match method {
                "HandleFunc" | "Handle" => self.handle(call, router, known),
                _ => Value::Unknown,
            },
        }
    }

    /// `r.Group("/x", middleware...)`.
    fn group_of(&mut self, call: &Call<'a>, router: usize) -> Value<'a> {
        let Some((path, node)) = call.arg(0) else {
            return Value::Router(router);
        };
        let key = self.key(path, node);
        Value::Router(self.group(router, &key))
    }

    /// `r.Route("/x", func(r chi.Router) {...})` and chi's `r.Group(func...)`:
    /// a literal was read with its own router; a function by name mounts.
    fn route_block(&mut self, call: &Call<'a>, router: usize) -> Value<'a> {
        let inner = self.group_for_block(call.method, call.arg(0), router);
        let block = if call.method == "Group" {
            call.arg(0)
        } else {
            call.arg(1)
        };
        if let Some((value, node)) = block {
            if node.kind() != "func_literal" {
                self.add_mount(call, inner, value, node);
            }
        }
        Value::Router(inner)
    }

    fn group_for_block(&mut self, method: &str, first: Option<(&Value<'a>, Node<'a>)>, router: usize) -> usize {
        match first.filter(|_| method != "Group") {
            Some((path, node)) => {
                let key = self.key(path, node);
                self.group(router, &key)
            }
            None => router,
        }
    }

    /// The router a function literal gets as its parameter, when it is given to
    /// `Route` or `Group` of a router. Asked while the call is still being read.
    pub fn router_for_callback(&mut self, call: Node<'a>) -> Option<usize> {
        let function = field(call, "function").filter(|f| f.kind() == "selector_expression")?;
        let method = field(function, "field").map(|f| self.text(f))?;
        if !matches!(method, "Route" | "Group") {
            return None;
        }
        let router = match self.receiver_of(call) {
            Some(Value::Router(r)) => *r,
            Some(Value::Name(_) | Value::Made(_) | Value::Unknown) | None => {
                let library = [Library::Chi, Library::Fiber].into_iter().find(|l| self.has(*l))?;
                self.add_router(library, true)
            }
            _ => return None,
        };
        let first = arguments(call).first().copied().map(unwrap);
        let value = first.and_then(|f| self.peek(f).cloned()).unwrap_or(Value::Unknown);
        Some(self.group_for_block(method, first.map(|f| (&value, f)), router))
    }

    /// chi's `r.Mount("/x", handler)`, fiber's `app.Mount("/x", sub)` and
    /// `app.Use("/x", sub)`.
    fn mount(&mut self, call: &Call<'a>, router: usize) -> Value<'a> {
        let (Some((path, path_node)), Some((value, node))) = (call.arg(0), call.arg(1)) else {
            return Value::Router(router);
        };
        let prefix = self.key(path, path_node);
        let is_mount = call.method == "Mount";
        match value.router() {
            Some(sub) if self.routers[sub].library == self.routers[router].library => {
                self.put_router_under(call, sub, router, prefix);
            }
            // Another kind of router sees the whole path, its routes say it all.
            Some(_) => {}
            None if is_mount => {
                let inner = self.group(router, &prefix);
                self.add_mount(call, inner, value, node);
            }
            None => {}
        }
        Value::Router(router)
    }

    /// Puts a router under another one, with what the function that made it registers.
    fn put_router_under(&mut self, call: &Call<'a>, sub: usize, router: usize, prefix: Key) {
        let made_by = self.routers[sub].made_by.clone();
        if !made_by.is_empty() {
            let inner = self.group(router, &prefix);
            let mount = self.mount_of(call, inner, &made_by);
            self.mounts.push(mount);
            self.note_stripped(&made_by);
        }
        self.put_under(sub, router, prefix);
    }

    /// The routes a function of this file gives back do not see the whole path.
    fn note_stripped(&mut self, function: &str) {
        let name = function.rsplit('.').next().unwrap_or("");
        self.stripped.insert(name.to_string());
    }

    fn put_under(&mut self, sub: usize, router: usize, prefix: Key) {
        let base = self.routers[sub].base;
        if base != self.routers[router].base && self.routers[base].mounted.len() < MAX_PLACES {
            self.routers[base].mounted.push((router, prefix));
        }
    }

    /// What `value` registers stands behind the prefix of `router`.
    fn add_mount(&mut self, call: &Call<'a>, router: usize, value: &Value<'a>, node: Node<'a>) {
        let target = match value {
            Value::Function(symbol) => symbol.name.clone(),
            Value::Name(name) => name.clone(),
            Value::Made(Made { name, wraps: false, .. }) => name.clone(),
            Value::Instance(of) => of.written.to_string(),
            _ => self.hole(node),
        };
        if !target.is_empty() && target != "..." {
            let mount = self.mount_of(call, router, target.trim_end_matches("()"));
            self.mounts.push(mount);
        }
    }

    fn mount_of(&self, call: &Call<'a>, router: usize, target: &str) -> Mount {
        Mount {
            router,
            path: Key {
                text: String::new(),
                literal: true,
            },
            target: target.to_string(),
            owner: self.owner().id.clone(),
            lines: call.lines,
        }
    }

    /// `Handle(pattern, handler)` and `HandleFunc`: any method unless the
    /// pattern names one.
    fn handle(&mut self, call: &Call<'a>, router: usize, known: bool) -> Value<'a> {
        let (Some((path, path_node)), Some((value, node))) = (call.arg(0), call.arg(1)) else {
            return Value::Unknown;
        };
        let keys = self.keys(path, path_node).into_iter();
        let patterns: Vec<(Option<String>, Key)> = keys
            .filter_map(|key| {
                let (method, text) = pattern(&key.text)?;
                Some((method, Key { text, ..key }))
            })
            .collect();
        if patterns.is_empty() || (!known && !value.may_handle()) {
            return Value::Unknown;
        }
        if let Value::Stripped(stripped) = value {
            let (prefix, inner) = (&stripped.0, &stripped.1);
            if let Some(sub) = inner.router() {
                self.put_router_under(call, sub, router, prefix.clone());
                return Value::Unknown;
            }
            if let Value::Made(made) = inner {
                if !made.wraps {
                    if made.symbol.is_some() {
                        self.note_stripped(&made.name);
                    }
                    let inner_router = self.group(router, prefix);
                    self.add_mount(call, inner_router, inner, node);
                }
            }
        } else if value.router().is_some() {
            // The routes of a router that is handed on see the whole path.
            return Value::Unknown;
        }
        let handler = self.handler(value);
        let mut last = None;
        for (method, key) in patterns {
            let methods = method.into_iter().collect();
            last = Some(self.add_route(call, router, key, methods, Some(handler.clone())));
        }
        match last {
            Some(route) if self.routers[router].library == Library::Mux => Value::Route(route),
            _ => Value::Unknown,
        }
    }

    /// The methods that a `"GET"` or a `[]string{"GET", "POST"}` names.
    /// `None` when that is not known.
    fn methods_of(&self, value: Option<(&Value<'a>, Node<'a>)>) -> Option<Vec<String>> {
        let ids: &[usize] = match value {
            Some((Value::Text(t), _)) if t.certain => &t.ids,
            Some((Value::Texts(ids), _)) => ids,
            _ => return None,
        };
        let texts = ids
            .iter()
            .filter_map(|id| crate::facts::plain_text(&self.texts[*id].pieces));
        let names: Vec<String> = texts
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_uppercase()))
            .collect();
        (!names.is_empty()).then_some(names)
    }

    /// A route whose path is the argument at `at`.
    fn expose(
        &mut self,
        call: &Call<'a>,
        router: usize,
        methods: Option<Vec<String>>,
        at: usize,
        library: Library,
    ) -> Value<'a> {
        // A method that is not known is written as any, and is not certain.
        let known = methods.is_some();
        let methods = methods.unwrap_or_default();
        let same = Value::Router(router);
        let place = if library == Library::Echo {
            Handlers::Second
        } else {
            Handlers::Last
        };
        if call.args.len() < at + 2 {
            return same;
        }
        let Some((path, node)) = call.arg(at) else { return same };
        let handler = match place {
            Handlers::Second => call.arg(at + 1),
            Handlers::Last => call.arg(call.args.len() - 1),
        };
        let handler = handler.map(|(value, _)| self.handler(value)).unwrap_or_default();
        for mut key in self.keys(path, node) {
            key.literal &= known;
            self.add_route(call, router, key, methods.clone(), Some(handler.clone()));
        }
        same
    }

    fn add_route(
        &mut self,
        call: &Call<'a>,
        router: usize,
        path: Key,
        methods: Vec<String>,
        handler: Option<Handler<'a>>,
    ) -> usize {
        self.routes.push(Route {
            router,
            path,
            methods,
            handler,
            owner: self.owner(),
            lines: call.lines,
        });
        self.routes.len() - 1
    }

    /// Who handles what a value is given for.
    pub fn handler(&self, value: &Value<'a>) -> Handler<'a> {
        let by_name = |target: &str| Handler {
            symbol: None,
            target: target.to_string(),
        };
        match value {
            Value::Function(symbol) => Handler {
                symbol: Some(symbol),
                target: String::new(),
            },
            Value::Name(name) => by_name(name),
            Value::Made(made) if made.wraps => Handler::default(),
            Value::Made(Made { symbol: Some(s), .. }) => Handler {
                symbol: Some(s),
                target: String::new(),
            },
            Value::Made(made) => by_name(&made.name),
            Value::Stripped(inner) => self.handler(&inner.1),
            Value::Instance(of) if of.home == Home::Here => {
                let serve = self.methods.get(&(of.name, "ServeHTTP")).map(|f| f.symbol);
                match serve.or_else(|| self.classes.get(of.name).copied()) {
                    Some(symbol) => Handler {
                        symbol: Some(symbol),
                        target: String::new(),
                    },
                    None => by_name(of.written),
                }
            }
            Value::Instance(of) if of.home == Home::Package(Library::Other) => by_name(of.written),
            _ => Handler::default(),
        }
    }

    /// A step in the chain of a gorilla route: `.Methods("GET")`, `.Subrouter()`.
    pub fn route_call(&mut self, call: &Call<'a>, id: usize) -> Value<'a> {
        let same = Value::Route(id);
        match call.method {
            "Methods" => {
                let mut methods = Vec::new();
                for (value, node) in call.each() {
                    let Some(named) = self.methods_of(Some((value, node))) else {
                        self.routes[id].methods.clear();
                        self.routes[id].path.literal = false;
                        return same;
                    };
                    methods.extend(named);
                }
                self.routes[id].methods = methods;
                same
            }
            "Path" | "PathPrefix" => {
                if let Some((path, node)) = call.arg(0) {
                    let key = self.key(path, node);
                    let old = &self.routes[id].path;
                    self.routes[id].path = Key {
                        text: join_route(&old.text, &key.text),
                        literal: old.literal && key.literal,
                    };
                }
                same
            }
            "Handler" | "HandlerFunc" => {
                if let Some((value, node)) = call.arg(0) {
                    self.route_handler(call, id, value, node);
                }
                same
            }
            "Subrouter" => {
                let (router, path) = (self.routes[id].router, self.routes[id].path.clone());
                let methods = std::mem::take(&mut self.routes[id].methods);
                let sub = self.group(router, &path);
                if !methods.is_empty() {
                    self.routers[sub].methods = methods;
                }
                Value::Router(sub)
            }
            "Name" | "Host" | "Queries" | "Headers" | "HeadersRegexp" | "Schemes" | "MatcherFunc" | "BuildVarsFunc"
            | "NewRoute" => same,
            _ => Value::Unknown,
        }
    }

    fn route_handler(&mut self, call: &Call<'a>, id: usize, value: &Value<'a>, node: Node<'a>) {
        let router = self.routes[id].router;
        if let Value::Stripped(stripped) = value {
            if let Some(sub) = stripped.1.router() {
                return self.put_router_under(call, sub, router, stripped.0.clone());
            }
            if matches!(&stripped.1, Value::Made(m) if !m.wraps) {
                let inner = self.group(router, &stripped.0);
                self.add_mount(call, inner, &stripped.1, node);
            }
        } else if value.router().is_some() {
            return;
        }
        self.routes[id].handler = Some(self.handler(value));
        self.routes[id].lines.1 = call.lines.1;
    }

    /// A call on something this file does not say the type of, in a file that
    /// imports a framework: `s.router.GET("/x", s.list)`.
    pub fn unknown_router_call(&mut self, call: &Call<'a>) -> Option<Value<'a>> {
        let method = call.method;
        let with = |libraries: &[Library]| libraries.iter().copied().find(|l| self.has(*l));
        let library = match method {
            _ if upper_verb(method) => with(&[Library::Gin, Library::Echo]),
            "Any" | "Match" | "Add" => with(&[Library::Gin, Library::Echo]),
            _ if title_verb(method) => with(&[Library::Chi, Library::Fiber]),
            "HandleFunc" | "Handle" => with(&[Library::Mux, Library::Chi, Library::Http]),
            "Group" => with(&[Library::Gin, Library::Echo, Library::Fiber, Library::Chi]),
            "Route" | "Mount" => with(&[Library::Chi, Library::Fiber]),
            "PathPrefix" => with(&[Library::Mux]),
            _ => None,
        }?;
        let label = self.receiver_label(call).to_ascii_lowercase();
        if label.contains("client") || label.contains("cache") {
            return None;
        }
        // Others have a `Get` too: a route has a path and a handler.
        let is_block =
            matches!(method, "Group" | "Route") && call.args.last().is_some_and(|a| a.kind() == "func_literal");
        let first = if matches!(method, "Match" | "Add") { 1 } else { 0 };
        let path = call
            .arg(first)
            .map(|(v, n)| (self.key(v, n), matches!(v, Value::Text(_))));
        let has_path = path.is_some_and(|(key, text)| text && (is_path(&key.text) || pattern(&key.text).is_some()));
        let has_handler = call.args.len() > first + 1 && call.values.last().is_some_and(Value::may_handle);
        let fits = match method {
            "Group" | "PathPrefix" => has_path || is_block,
            "Route" => is_block && has_path,
            "HandleFunc" | "Handle" => has_handler,
            _ => has_path && has_handler,
        };
        if !fits {
            return None;
        }
        let router = self.add_router(library, true);
        Some(self.router_call(call, router, false))
    }

    /// Looks at a call that is no call of a router for the routers it is given:
    /// `users.Register(v1.Group("/users"))`.
    pub fn routers_given(&mut self, call: &Call<'a>) {
        if matches!(&call.receiver, Some(Value::Package(i)) if i.library != Library::Other)
            || matches!(
                &call.receiver,
                Some(Value::Router(_) | Value::Route(_) | Value::Stripped(_))
            )
        {
            return;
        }
        let given: Vec<(usize, usize)> = call
            .values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| match v {
                Value::Router(r) => Some((i, *r)),
                _ => None,
            })
            .collect();
        if given.is_empty() {
            return;
        }
        let own = match &call.receiver {
            None => self.functions.get(call.method).copied(),
            Some(Value::Instance(of)) => self.methods.get(&(of.name, call.method)).copied(),
            _ => None,
        };
        if call.receiver.is_none() && (self.is_bound(call.method) || matches!(call.method, "append" | "new")) {
            return;
        }
        let parameters = own.map(|f| self.parameter_types(&f));
        let target = self.callee(call);
        // Two routers for one function: which routes belong to which is not told.
        let several = given.len() > 1;
        for (at, router) in given {
            let mut mount = self.mount_of(call, router, &target);
            mount.path.literal = !several;
            if let Some(parameters) = &parameters {
                let of = parameters.get(at).or(parameters.last()).copied().flatten();
                if of.is_some_and(|of| self.is_router_type(&of)) {
                    self.mounts.push(mount);
                }
                continue;
            }
            let record = &self.routers[router];
            // `withLogging(mux)` takes any handler and gives one back.
            let is_handler = !matches!(record.library, Library::Fiber) && record.path.text.is_empty();
            let only_a_group = matches!(record.library, Library::Gin | Library::Echo) && record.open;
            if is_handler && !only_a_group {
                self.maybe_mounts.entry(call.node.id()).or_default().push(mount);
            } else {
                self.mounts.push(mount);
            }
        }
    }

    /// A call whose result nobody uses (or only its error) did something with
    /// the router it was given.
    pub fn call_for_its_effect(&mut self, node: Node<'a>) {
        if let Some(mounts) = self.maybe_mounts.remove(&unwrap(node).id()) {
            self.mounts.extend(mounts);
        }
    }

    // -----------------------------------------------------------------------
    // Facts
    // -----------------------------------------------------------------------

    /// Where a base router stands: its prefixes, each with whether it is the whole one.
    fn starts(&self, base: usize, depth: usize, known: &mut HashMap<usize, Rc<Vec<Start>>>) -> Rc<Vec<Start>> {
        if let Some(starts) = known.get(&base) {
            return starts.clone();
        }
        let router = &self.routers[base];
        let mut out: Vec<Start> = Vec::new();
        if depth < MAX_MOUNT_DEPTH {
            for (under, prefix) in &router.mounted {
                let outer = &self.routers[*under];
                for (start, whole) in self.starts(outer.base, depth + 1, known).iter() {
                    if out.len() < MAX_PLACES {
                        let middle = join_prefix(start, &outer.path.text);
                        out.push((
                            join_prefix(&middle, &prefix.text),
                            *whole && outer.path.literal && prefix.literal,
                        ));
                    }
                }
            }
        }
        if out.is_empty() {
            // Whoever gets a router of chi or fiber can mount it, and then its
            // routes do not see what stands in front of them.
            let relative = matches!(router.library, Library::Chi | Library::Fiber);
            let given_away = relative && (router.returned_by.is_some() || router.escapes);
            let stripped = router.returned_by.is_some_and(|f| self.stripped.contains(f));
            out.push((String::new(), !router.open && !given_away && !stripped));
        }
        let out = Rc::new(out);
        known.insert(base, out.clone());
        out
    }

    /// Turns what was collected into facts.
    pub fn route_facts(&mut self) {
        let mut known = HashMap::new();
        let mut facts = Vec::new();
        for route in &self.routes {
            let Some(handler) = &route.handler else { continue };
            let router = &self.routers[route.router];
            let methods = if route.methods.is_empty() {
                &router.methods
            } else {
                &route.methods
            };
            let any = ["ANY".to_string()];
            let methods = if methods.is_empty() { &any[..] } else { methods };
            for (start, whole) in self.starts(router.base, 0, &mut known).iter() {
                let prefix = join_prefix(start, &router.path.text);
                let mut key = if prefix.is_empty() {
                    route.path.text.clone()
                } else {
                    join_route(&prefix, &route.path.text)
                };
                // `r.GET("ping", ...)` answers `/ping`.
                if *whole && !is_path(&key) {
                    key.insert(0, '/');
                }
                let literal = *whole && router.path.literal && route.path.literal;
                let owner = handler.symbol.unwrap_or(route.owner);
                for method in methods {
                    let site = fact_site(
                        self.path,
                        &owner.id,
                        fact::API_EXPOSE,
                        &key,
                        method,
                        route.lines,
                        literal,
                    );
                    facts.push(fact_about(&handler.target, site));
                }
            }
        }
        for mount in &self.mounts {
            let router = &self.routers[mount.router];
            for (start, whole) in self.starts(router.base, 0, &mut known).iter() {
                let prefix = join_prefix(start, &router.path.text);
                let literal = *whole && router.path.literal && mount.path.literal;
                let key = prefix.trim_end_matches('/');
                let site = fact_site(self.path, &mount.owner, fact::API_MOUNT, key, "", mount.lines, literal);
                facts.push(fact_about(&mount.target, site));
            }
        }
        self.facts.extend(facts);
    }
}

fn join_prefix(start: &str, more: &str) -> String {
    if start.is_empty() {
        return more.to_string();
    }
    if more.is_empty() || start.len() > MAX_PREFIX {
        return start.to_string();
    }
    join_route(start, more)
}

/// For the type of a router: whether a prefix can stand in front that only the
/// place it comes from knows. An engine of gin or echo and a `ServeMux` see the
/// whole path of a request.
fn whole_or_open(of: &Type) -> Option<bool> {
    let Home::Package(library) = of.home else { return None };
    if of.list {
        return None;
    }
    match (library, of.name) {
        (Library::Gin, "Engine") | (Library::Echo, "Echo") | (Library::Http, "ServeMux") => Some(false),
        (Library::Gin, "RouterGroup" | "IRouter" | "IRoutes")
        | (Library::Echo, "Group")
        | (Library::Fiber, "App" | "Router" | "Group")
        | (Library::Chi, "Router" | "Mux" | "Routes")
        | (Library::Mux, "Router") => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_of_net_http() {
        let some = |method: Option<&str>, path: &str| Some((method.map(str::to_string), path.to_string()));
        assert_eq!(pattern("/x"), some(None, "/x"));
        assert_eq!(pattern("GET /x/{id}"), some(Some("GET"), "/x/{id}"));
        assert_eq!(pattern("POST  example.com/x/{$}"), some(Some("POST"), "/x/"));
        assert_eq!(pattern("example.com/"), some(None, "/"));
        assert_eq!(pattern("GET ${base}/x"), some(Some("GET"), "${base}/x"));
        assert_eq!(pattern("mail:welcome"), None);
        assert_eq!(pattern("user.created"), None);
        assert_eq!(pattern("a sentence / with words"), None);
        assert_eq!(pattern(""), None);
    }
}
