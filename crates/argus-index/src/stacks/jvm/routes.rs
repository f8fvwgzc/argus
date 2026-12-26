//! Routes and HTTP calls written as annotations: Spring MVC and WebFlux,
//! JAX-RS, Micronaut, and the interfaces of HTTP clients (Feign,
//! `@HttpExchange`, MicroProfile), which use the same annotations for the
//! routes they call.

use super::scope::Value;
use super::syntax::{self, Annotation, Class, ClassKind, Method};
use super::{Place, Reader};
use crate::facts::join_route;
use argus_core::fact;
use tree_sitter::Node;

const SPRING: &[&str] = &["org.springframework.web.bind.annotation"];
const STEREOTYPE: &[&str] = &["org.springframework.stereotype"];
const SPRING_DATA_REST: &[&str] = &["org.springframework.data.rest.webmvc"];
const EXCHANGE: &[&str] = &["org.springframework.web.service.annotation"];
const JAXRS: &[&str] = &["jakarta.ws.rs", "javax.ws.rs"];
const MICRONAUT: &[&str] = &["io.micronaut.http.annotation"];
const FEIGN: &[&str] = &[
    "org.springframework.cloud.openfeign",
    "org.springframework.cloud.netflix.feign",
];
const PLAIN_FEIGN: &[&str] = &["feign"];
const MICROPROFILE: &[&str] = &["org.eclipse.microprofile.rest.client.inject"];
const MICRONAUT_CLIENT: &[&str] = &["io.micronaut.http.client.annotation"];

const VERBS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE"];

/// The HTTP method a word names, in capitals.
pub(super) fn verb(word: &str) -> Option<&'static str> {
    VERBS.iter().copied().find(|v| word.eq_ignore_ascii_case(v))
}

/// A path or a part of one, as it stands in a fact.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Path {
    pub key: String,
    /// The whole of it is known.
    pub sure: bool,
}

impl Path {
    pub fn new(key: &str, sure: bool) -> Path {
        Path {
            key: key.to_string(),
            sure,
        }
    }

    /// The path of a router or a class that code in another place puts under one. What is
    /// written here stands behind that, and the mount there says what it is.
    pub fn given() -> Path {
        Path::new("", false)
    }

    pub fn of(value: &Value) -> Path {
        Path {
            key: plain_variables(&value.key()),
            sure: value.literal(),
        }
    }

    pub fn join(&self, path: &Path) -> Path {
        // Spring puts a path in the place of a `*` at the end of the prefix.
        let prefix = match self.key.strip_suffix("/*") {
            Some(open) => open,
            None => &self.key,
        };
        Path {
            key: join_route(prefix, &path.key),
            sure: self.sure && path.sure,
        }
    }

    /// A path a server handles starts with a slash, written or not. One that
    /// starts with an unknown part may have it there.
    pub fn rooted(mut self) -> Path {
        if !self.key.starts_with(['/', '$']) {
            self.key.insert(0, '/');
        }
        self
    }
}

/// Takes a pattern out of `{id:[a-z/]+}` when it has signs that mean something
/// else in a route, the `?` out of Ktor's `{id?}`, and Micronaut's
/// `{?page,size}`, which is the query. Its `{/id}` is `/{id}`.
fn plain_variables(path: &str) -> String {
    if !path.contains('{') {
        return path.to_string();
    }
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let is_hole = rest[..open].ends_with('$');
        let Some(close) = matching(&rest[open..]).map(|c| open + c) else {
            break;
        };
        let inner = &rest[open + 1..close];
        out.push_str(&rest[..open]);
        match inner.split_once(':') {
            _ if is_hole => out.push_str(&rest[open..=close]),
            _ if inner.starts_with(['?', '&', '#']) => {}
            None if inner.starts_with('/') || inner.ends_with('?') => {
                out.push_str(if inner.starts_with('/') { "/{" } else { "{" });
                out.push_str(inner.trim_matches(['/', '?']));
                out.push('}');
            }
            Some((name, pattern)) if pattern.contains(['/', '?', '#', '{', '}']) => {
                out.push('{');
                out.push_str(name.trim());
                out.push('}');
            }
            _ => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Where the `{` at the start of `text` is closed.
fn matching(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 1 => return Some(i),
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

/// What one annotation says about a route.
#[derive(Debug, Default)]
struct Mapping {
    /// Empty when none is written.
    paths: Vec<Path>,
    /// Empty when none is written. The flag says whether it could be read.
    methods: Vec<(&'static str, bool)>,
    lines: (i64, i64),
}

impl Mapping {
    /// The paths, or the empty one.
    fn paths(&self) -> Vec<Path> {
        if self.paths.is_empty() {
            vec![Path::new("", true)]
        } else {
            self.paths.clone()
        }
    }
}

/// What the annotated methods of a type are.
enum Role {
    /// Handlers of routes. Not sure for an interface, which only a class
    /// somewhere else makes a server of.
    Server { sure: bool },
    /// Calls to another service at this address.
    Client { base: Path },
}

impl<'a> Reader<'a> {
    /// The routes the methods of a class handle or call.
    pub(super) fn annotation_routes(&mut self, class: &Class<'a>, at: &Place<'a>) {
        if class.methods.is_empty() || class.kind == ClassKind::Annotation {
            return;
        }
        let client = self.client_base(class, at);
        self.spring(class, at, client.clone());
        self.exchange(class, at, client.clone());
        self.jaxrs(class, at, client.clone());
        self.micronaut(class, at, client);
        self.request_lines(class, at);
    }

    /// The address of an interface that is annotated as an HTTP client.
    fn client_base(&self, class: &Class<'a>, at: &Place<'a>) -> Option<Path> {
        let text = |a: &Annotation<'a>, names: &[&str]| {
            let value = self.annotation_text(a.arg(names)?, at.frame);
            let path = Path::of(&value);
            (!path.key.is_empty()).then_some(path)
        };
        for a in &class.annotations {
            let path = text(a, &["path"]).unwrap_or(Path::new("", true));
            if self.imports.from(a.name, FEIGN) == Some("FeignClient") {
                let host = text(a, &["url"]).map(with_scheme);
                let service = || {
                    let name = text(a, &["name"]).or_else(|| text(a, &["value", "serviceId"]))?;
                    Some(Path::new(&format!("http://{}", name.key), name.sure))
                };
                let base = host.or_else(service).unwrap_or(Path::new("", true));
                return Some(base.join(&path));
            }
            if self.imports.from(a.name, MICROPROFILE) == Some("RegisterRestClient") {
                return Some(text(a, &["baseUri"]).unwrap_or(Path::new("", true)));
            }
            if self.imports.from(a.name, MICRONAUT_CLIENT) == Some("Client") {
                let base = text(a, &["value", "id"]).map(|id| {
                    if id.key.starts_with('/') || id.key.starts_with("${") {
                        id
                    } else {
                        with_scheme(id)
                    }
                });
                return Some(base.unwrap_or(Path::new("", true)).join(&path));
            }
        }
        None
    }

    fn paths(&self, a: &Annotation<'a>, names: &[&str], at: &Place<'a>) -> Vec<Path> {
        a.values(names, self.text)
            .into_iter()
            .map(|v| Path::of(&self.annotation_text(v, at.frame)))
            .collect()
    }

    /// `method = {RequestMethod.GET, POST}`
    fn methods(&self, a: &Annotation<'a>) -> Vec<(&'static str, bool)> {
        a.values(&["method"], self.text)
            .into_iter()
            .map(|m| {
                let written = syntax::slice(m, self.text).trim_matches('"');
                match verb(syntax::last_segment(written).trim()) {
                    Some(v) => (v, true),
                    None => ("ANY", false),
                }
            })
            .collect()
    }

    /// Adds one fact for each prefix, path and method.
    fn mapped(&mut self, owner: &str, role: &Role, class: &Mapping, method: &Mapping, default: &'static str) {
        let mut methods = class.methods.clone();
        for m in &method.methods {
            if !methods.contains(m) {
                methods.push(*m);
            }
        }
        if methods.is_empty() {
            methods.push((default, true));
        }
        for prefix in class.paths() {
            for path in method.paths() {
                let path = prefix.join(&path);
                for (verb, read) in &methods {
                    let (kind, path) = match role {
                        Role::Server { sure } => {
                            let mut path = path.clone();
                            path.sure &= sure;
                            (fact::API_EXPOSE, path.rooted())
                        }
                        // An address in the annotation stands for itself.
                        Role::Client { .. } if path.key.contains("://") => (fact::API_CALL, path.clone()),
                        Role::Client { base } => {
                            let path = path.clone().rooted();
                            (fact::API_CALL, base.join(&path))
                        }
                    };
                    self.fact((owner, method.lines), kind, &path.key, verb, path.sure && *read, "");
                }
            }
        }
    }

    /// `@RequestMapping` on the class, `@GetMapping` and the others on methods.
    fn spring(&mut self, class: &Class<'a>, at: &Place<'a>, client: Option<Path>) {
        let on_class = class
            .annotations
            .iter()
            .find(|a| self.imports.from(a.name, SPRING) == Some("RequestMapping"));
        let on_class = on_class.map_or(Mapping::default(), |a| Mapping {
            paths: self.paths(a, &["value", "path"], at),
            methods: self.methods(a),
            lines: self.src.lines(a.node),
        });
        // Feign sends a GET when nothing else is said.
        let (role, default) = match client {
            Some(base) => (Role::Client { base }, "GET"),
            None => (
                Role::Server {
                    sure: self.is_controller(class),
                },
                "ANY",
            ),
        };
        for m in &class.methods {
            for a in &m.annotations {
                let methods = match self.imports.from(a.name, SPRING) {
                    Some("RequestMapping") => self.methods(a),
                    Some("GetMapping") => vec![("GET", true)],
                    Some("PostMapping") => vec![("POST", true)],
                    Some("PutMapping") => vec![("PUT", true)],
                    Some("PatchMapping") => vec![("PATCH", true)],
                    Some("DeleteMapping") => vec![("DELETE", true)],
                    _ => continue,
                };
                let mapping = Mapping {
                    paths: self.paths(a, &["value", "path"], at),
                    methods,
                    lines: self.src.lines(a.node),
                };
                let owner = self.method_id(m, at);
                self.mapped(owner, &role, &on_class, &mapping, default);
            }
        }
    }

    fn is_controller(&self, class: &Class<'a>) -> bool {
        class.annotations.iter().any(|a| {
            self.imports.from(a.name, STEREOTYPE) == Some("Controller")
                || self.imports.from(a.name, SPRING) == Some("RestController")
                || matches!(
                    self.imports.from(a.name, SPRING_DATA_REST),
                    Some("RepositoryRestController" | "BasePathAwareController")
                )
        })
    }

    /// Spring's `@HttpExchange` interfaces. A controller can carry them too.
    fn exchange(&mut self, class: &Class<'a>, at: &Place<'a>, client: Option<Path>) {
        let on_class = class
            .annotations
            .iter()
            .find(|a| self.imports.from(a.name, EXCHANGE) == Some("HttpExchange"));
        let on_class = on_class.map_or(Mapping::default(), |a| Mapping {
            paths: self.paths(a, &["value", "url"], at),
            methods: self.methods(a),
            lines: self.src.lines(a.node),
        });
        let role = if self.is_controller(class) {
            Role::Server { sure: true }
        } else {
            let base = client.unwrap_or(Path::new("", true));
            Role::Client { base }
        };
        for m in &class.methods {
            for a in &m.annotations {
                let methods = match self.imports.from(a.name, EXCHANGE) {
                    Some("HttpExchange") => self.methods(a),
                    Some("GetExchange") => vec![("GET", true)],
                    Some("PostExchange") => vec![("POST", true)],
                    Some("PutExchange") => vec![("PUT", true)],
                    Some("PatchExchange") => vec![("PATCH", true)],
                    Some("DeleteExchange") => vec![("DELETE", true)],
                    _ => continue,
                };
                let mapping = Mapping {
                    paths: self.paths(a, &["value", "url"], at),
                    methods,
                    lines: self.src.lines(a.node),
                };
                let owner = self.method_id(m, at);
                self.mapped(owner, &role, &on_class, &mapping, "ANY");
            }
        }
    }

    /// `@Path` on the class and the method, `@GET` and the others on the method.
    fn jaxrs(&mut self, class: &Class<'a>, at: &Place<'a>, client: Option<Path>) {
        let on_class = self.jaxrs_path(&class.annotations, at);
        let role = match client {
            Some(base) => Role::Client { base },
            None => Role::Server {
                sure: class.kind != ClassKind::Interface,
            },
        };
        let prefix = Mapping {
            // A class without a path is reached through a method of another one.
            paths: on_class.map_or(vec![Path::given()], |(paths, _)| paths),
            ..Mapping::default()
        };
        let mut found = Vec::new();
        for m in &class.methods {
            let (paths, at_path) = self
                .jaxrs_path(&m.annotations, at)
                .map_or((Vec::new(), None), |(p, l)| (p, Some(l)));
            let verbs: Vec<_> = m
                .annotations
                .iter()
                .filter_map(|a| {
                    let v = verb(self.imports.from(a.name, JAXRS)?)?;
                    Some((v, self.src.lines(a.node)))
                })
                .collect();
            for (v, lines) in &verbs {
                let lines = at_path.map_or(*lines, |l| (l.0.min(lines.0), l.1.max(lines.1)));
                let mapping = Mapping {
                    paths: paths.clone(),
                    methods: vec![(*v, true)],
                    lines,
                };
                found.push((m, mapping));
            }
            if let (true, Some(lines)) = (verbs.is_empty(), at_path) {
                self.sub_resource(m, at, &prefix.paths, &paths, lines);
            }
        }
        for (m, mapping) in found {
            let owner = self.method_id(m, at);
            self.mapped(owner, &role, &prefix, &mapping, "ANY");
        }
    }

    /// The path and the lines of `@Path`.
    fn jaxrs_path(&self, annotations: &[Annotation<'a>], at: &Place<'a>) -> Option<(Vec<Path>, (i64, i64))> {
        let path = annotations
            .iter()
            .find(|a| self.imports.from(a.name, JAXRS) == Some("Path"))?;
        Some((self.paths(path, &["value"], at), self.src.lines(path.node)))
    }

    /// A method with a path and no HTTP method: what it returns handles the
    /// routes below that path.
    fn sub_resource(&mut self, m: &Method<'a>, at: &Place<'a>, prefixes: &[Path], paths: &[Path], lines: (i64, i64)) {
        let Some(returns) = &m.returns else { return };
        // `Class<OrderItems>` names the class it stands for.
        let target = match (returns.simple(), returns.args.first()) {
            ("Class", Some(of)) => syntax::type_of(*of, self.text).map(|t| t.name),
            ("Object" | "Response" | "String" | "Class", _) => None,
            _ => Some(returns.name.clone()),
        };
        let Some(target) = target else { return };
        let owner = self.method_id(m, at);
        for prefix in prefixes {
            for path in paths {
                let path = prefix.join(path).rooted();
                self.fact((owner, lines), fact::API_MOUNT, &path.key, "", path.sure, &target);
            }
        }
    }

    /// Micronaut: `@Controller("/orders")` and `@Get("/{id}")`.
    fn micronaut(&mut self, class: &Class<'a>, at: &Place<'a>, client: Option<Path>) {
        let controller = class
            .annotations
            .iter()
            .find(|a| self.imports.from(a.name, MICRONAUT) == Some("Controller"));
        let prefix = match controller {
            Some(a) => self.paths(a, &["value"], at),
            None if client.is_some() => Vec::new(),
            // An interface that a controller and a client may share.
            None => vec![Path::given()],
        };
        let on_class = Mapping {
            paths: prefix,
            ..Mapping::default()
        };
        let role = match client {
            Some(base) => Role::Client { base },
            None => Role::Server {
                sure: controller.is_some(),
            },
        };
        for m in &class.methods {
            for a in &m.annotations {
                let Some(v) = self.imports.from(a.name, MICRONAUT).and_then(verb_annotation) else {
                    continue;
                };
                let mapping = Mapping {
                    paths: self.paths(a, &["value", "uri", "uris"], at),
                    methods: vec![(v, true)],
                    lines: self.src.lines(a.node),
                };
                let owner = self.method_id(m, at);
                self.mapped(owner, &role, &on_class, &mapping, "ANY");
            }
        }
    }

    /// Feign without Spring: `@RequestLine("GET /orders/{id}")`.
    fn request_lines(&mut self, class: &Class<'a>, at: &Place<'a>) {
        for m in &class.methods {
            for a in &m.annotations {
                if self.imports.from(a.name, PLAIN_FEIGN) != Some("RequestLine") {
                    continue;
                }
                let Some(line) = a.arg(&["value"]) else { continue };
                let value = self.annotation_text(line, at.frame);
                let key = value.key();
                let Some((method, path)) = key.split_once(' ') else {
                    continue;
                };
                if let Some(method) = verb(method) {
                    let path = Path::new(&plain_variables(path.trim()), value.literal()).rooted();
                    let owner = self.method_id(m, at);
                    let lines = self.src.lines(a.node);
                    self.fact((owner, lines), fact::API_CALL, &path.key, method, path.sure, "");
                }
            }
        }
    }

    /// The HTTP method a constant names: `HttpMethod.POST`, `HttpMethod.Post`.
    pub(super) fn http_method(&self, node: Option<Node<'a>>) -> Option<&'static str> {
        let written = syntax::slice(node?, self.text);
        verb(syntax::last_segment(written).trim())
    }
}

/// `@Get`, `@Post`, ... of Micronaut, which are written like this and not in capitals.
fn verb_annotation(name: &str) -> Option<&'static str> {
    let is_title = name.starts_with(char::is_uppercase) && name.chars().skip(1).all(char::is_lowercase);
    verb(name).filter(|_| is_title)
}

fn with_scheme(address: Path) -> Path {
    if address.key.contains("://") || address.key.starts_with("${") {
        return address;
    }
    Path::new(&format!("http://{}", address.key), address.sure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_of_path_variables_stay_unless_they_would_cut_the_route() {
        assert_eq!(plain_variables("/a/{id:\\d+}/b"), "/a/{id:\\d+}/b");
        assert_eq!(plain_variables("/a/{path:[a-z/]+}/b"), "/a/{path}/b");
        assert_eq!(plain_variables("/a/{id:[0-9]{2}}"), "/a/{id}");
        assert_eq!(plain_variables("/a{?page,size}"), "/a");
        assert_eq!(plain_variables("/a{/id}"), "/a/{id}");
        assert_eq!(plain_variables("/a/{id?}/{rest...}"), "/a/{id}/{rest...}");
        assert_eq!(plain_variables("${BASE}/a/{id}"), "${BASE}/a/{id}");
        assert_eq!(plain_variables("/a/{open"), "/a/{open");
    }

    #[test]
    fn a_path_takes_the_place_of_a_star() {
        let join = |a: &str, b: &str| Path::new(a, true).join(&Path::new(b, true)).key;
        assert_eq!(join("/api/*", "orders"), "/api/orders");
        assert_eq!(join("/api", ""), "/api");
        assert_eq!(join("", ""), "/");
        assert_eq!(join("/api/", "/orders"), "/api/orders");
    }
}
