//! HTTP facts: the endpoints that a file calls (`fetch`, axios, got, ky, superagent,
//! node's `http`), as far as the call says it. What needs more is read in
//! [`super::requests`], and the routes that a file exposes in [`super::routers`].

use super::addresses::{default_of, results_of};
use super::strings::dotted;
use super::{first_name, has_spread, is_function_value, object_prop, requests, routers, text, unwrap, Ctx, Scope};
use crate::facts::{self as shared, UrlShape};
use tree_sitter::Node;

/// What the object of a `.get("/x", ...)` call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// Is named like something that takes routes: an Express app or a router.
    Router,
    /// Sends requests.
    HttpClient,
    Unknown,
}

/// Modules and packages whose name alone says "HTTP client".
const HTTP_MODULES: &[&str] = &["axios", "http", "https", "got", "ky", "superagent", "needle"];

/// A package whose `http.get("/orders", ...)` answers a request in place of the server.
pub(super) const MOCKS: &str = "msw";

/// Packages that are called directly: `axios(config)`, `got(url)`, `ky(url)`.
const HTTP_CALLABLES: &[&str] = &["axios", "got", "ky"];

pub(super) fn is_http_verb(word: &str) -> bool {
    ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
        .iter()
        .any(|v| word.eq_ignore_ascii_case(v))
}

/// The HTTP method a verb-named function stands for.
pub(super) fn verb_method(verb: &str) -> String {
    match verb {
        "all" | "All" => "ANY".to_string(),
        "del" => "DELETE".to_string(),
        _ => verb.to_ascii_uppercase(),
    }
}

pub(super) fn is_route_verb(name: &str) -> bool {
    matches!(
        name,
        "get" | "post" | "put" | "patch" | "delete" | "del" | "head" | "options" | "all"
    )
}

/// Whether a variable is called like something that takes routes. `last` is the last
/// part of its name, in small letters.
pub(super) fn is_called_a_router(last: &str) -> bool {
    last.ends_with("app")
        || last.contains("router")
        || last.ends_with("routes")
        || matches!(last, "server" | "express" | "fastify")
}

impl Ctx<'_> {
    pub(super) fn role(&self, object: Node) -> Role {
        let Some(name) = dotted(object, self.src) else {
            return Role::Unknown;
        };
        if self.http_clients.contains_key(&name) {
            return Role::HttpClient;
        }
        let last = name
            .rsplit('.')
            .next()
            .unwrap_or(&name)
            .trim_start_matches(['_', '$'])
            .to_ascii_lowercase();
        if HTTP_MODULES.contains(&last.as_str()) {
            return Role::HttpClient;
        }
        if is_called_a_router(&last) {
            return Role::Router;
        }
        let requests = ["axios", "http", "client"].iter().any(|w| last.contains(w)) || last.ends_with("api");
        if requests {
            return Role::HttpClient;
        }
        Role::Unknown
    }

    /// Whether a call on it says what a request is answered with, and sends none.
    pub(super) fn is_mock(&self, object: Node) -> bool {
        // Asked for each link of a chain, and each time the whole chain is walked.
        if !self.has_mocks {
            return false;
        }
        let source = first_name(object).and_then(|name| self.import_sources.get(text(name, self.src)));
        source.is_some_and(|(module, _)| module == MOCKS)
    }

    /// The method of the request that a function of SWR sends to the key it is given.
    fn method_of_key(&self, function: &str) -> Option<&'static str> {
        let (module, name) = self.import_sources.get(function)?;
        match (module.as_str(), name.as_str()) {
            ("swr" | "swr/immutable", "default") | ("swr", "preload") => Some("GET"),
            ("swr/mutation", "default") => Some("ANY"),
            _ => None,
        }
    }

    /// The URL written at `url`. A path given to a client made with
    /// `axios.create({ baseURL })` is joined to that base.
    fn url_of(&self, url: Node, client: Option<&str>, scope: &Scope) -> Option<(String, bool)> {
        let (key, literal) = self.key_of(url, scope.locals)?;
        let base = client.and_then(|c| self.http_clients.get(c)).and_then(|b| b.as_ref());
        match base {
            Some((base, base_literal)) if shared::url_shape(&key) != Some(UrlShape::Absolute) => Some((
                format!("{}/{}", base.trim_end_matches('/'), key.trim_start_matches('/')),
                literal && *base_literal,
            )),
            _ => Some((key, literal)),
        }
    }

    /// The method named by the options of `fetch(url, options)`: `GET` when
    /// nothing says otherwise, `ANY` when the options cannot be read.
    fn options_method(&self, options: Option<Node>, scope: &Scope) -> String {
        let Some(options) = options else {
            return "GET".to_string();
        };
        match options.kind() {
            // `http.get(url, callback)`
            "arrow_function" | "function_expression" => "GET".to_string(),
            "object" => match object_prop(options, "method", self.src) {
                Some(value) => match self.key_of(value, scope.locals) {
                    Some((verb, _)) if is_http_verb(&verb) => verb.to_ascii_uppercase(),
                    _ => "ANY".to_string(),
                },
                None if has_spread(options) => "ANY".to_string(),
                None => "GET".to_string(),
            },
            _ => "ANY".to_string(),
        }
    }
}

/// A request that a call sends by what is written there.
pub(super) struct Sent<'t> {
    /// The address, or what has it.
    pub(super) address: Node<'t>,
    pub(super) method: Method<'t>,
    /// What it is called on: `api` in `api.get("/orders")` and in `api("/orders")`.
    pub(super) client: Option<Node<'t>>,
    /// Whether that is a client by its name. Of anything else only a whole URL makes a
    /// request: `cache.get("/k")` is none.
    pub(super) is_sure: bool,
    /// `useSWR("/api/books", fetcher)`: the fetcher is given the key and sends the
    /// request, so that the address is asked is only likely.
    pub(super) is_key: bool,
}

pub(super) enum Method<'t> {
    /// `api.get(...)`
    Is(String),
    /// The one that the options have.
    Of(Option<Node<'t>>),
}

/// A request as the call alone says it, with what stands at the top of its file.
pub(super) struct Said {
    pub(super) key: String,
    pub(super) method: String,
    pub(super) literal: bool,
}

/// The request that a call sends, when its own words say that it can be one.
pub(super) fn sent<'t>(call: Node<'t>, args: &[Node<'t>], ctx: &Ctx) -> Option<Sent<'t>> {
    let first = *args.first()?;
    let plain = |method| Sent {
        address: first,
        method,
        client: None,
        is_sure: true,
        is_key: false,
    };
    // `axios({ url, method })`, `got(url, options)`, `axios.request({ url, method })`
    let by_options = |client, is_sure| {
        let (address, options) = url_and_options(args, ctx.src)?;
        Some(Sent {
            address,
            client: Some(client),
            is_sure,
            ..plain(Method::Of(options))
        })
    };
    if let Some(class) = call.child_by_field_name("constructor") {
        // `new EventSource("/orders/events")`
        return (text(class, ctx.src) == "EventSource").then(|| plain(Method::Is("GET".to_string())));
    }
    let function = super::function_of(call)?;
    if function.kind() == "identifier" {
        let name = text(function, ctx.src);
        if name == "fetch" {
            return Some(plain(Method::Of(args.get(1).copied())));
        }
        if HTTP_CALLABLES.contains(&name) || ctx.http_clients.contains_key(name) {
            return by_options(function, true);
        }
        let method = ctx.method_of_key(name)?;
        return Some(Sent {
            address: key_in(first),
            is_key: true,
            ..plain(Method::Is(method.to_string()))
        });
    }
    if function.kind() != "member_expression" {
        return None;
    }
    let object = default_of(function.child_by_field_name("object")?);
    if ctx.is_mock(object) {
        return None;
    }
    match text(function.child_by_field_name("property")?, ctx.src) {
        "all" => None,
        verb if is_route_verb(verb) => {
            let role = ctx.role(object);
            (role != Role::Router).then(|| Sent {
                client: Some(object),
                is_sure: role == Role::HttpClient,
                ..plain(Method::Is(verb_method(verb)))
            })
        }
        // A test asks the program that it has: `app.request("/orders")` of Hono, and
        // `app.inject({ method: "GET", url: "/orders" })` of Fastify.
        "request" => by_options(object, ctx.role(object) != Role::Unknown),
        "inject" if ctx.role(object) == Role::Router => by_options(object, true),
        "fetch" if matches!(text(object, ctx.src), "window" | "globalThis" | "self") => {
            Some(plain(Method::Of(args.get(1).copied())))
        }
        // `navigator.sendBeacon("/visits", data)`
        "sendBeacon" => Some(plain(Method::Is("POST".to_string()))),
        _ => None,
    }
}

/// The address in the key of a request, which can be a function that gives one or nothing:
/// `useSWR(() => id && `/orders/${id}`, fetcher)`. What a fetcher makes of a list, only its
/// own code says.
pub(super) fn key_in(key: Node) -> Node {
    let function = unwrap(key);
    if !is_function_value(function) {
        return key;
    }
    let is_something = |result: &Node| !matches!(unwrap(*result).kind(), "null" | "undefined" | "false");
    let mut results = results_of(function).into_iter().filter(is_something);
    let only = results.next().filter(|_| results.next().is_none());
    only.map_or(key, unwrap)
}

/// The URL and the options among the arguments of a request: either
/// `(url, options)` or one object with a `url` in it.
fn url_and_options<'t>(args: &[Node<'t>], src: &[u8]) -> Option<(Node<'t>, Option<Node<'t>>)> {
    let first = *args.first()?;
    if first.kind() == "object" {
        return Some((object_prop(first, "url", src)?, Some(first)));
    }
    Some((first, args.get(1).copied()))
}

impl Ctx<'_> {
    /// What is written of the address and the method of a request.
    fn said(&self, sent: &Sent, scope: &Scope) -> Vec<Said> {
        let client = sent.client.and_then(|client| dotted(client, self.src));
        let method = match &sent.method {
            Method::Is(method) => method.clone(),
            Method::Of(options) => self.options_method(*options, scope),
        };
        // Without a key nothing is asked: `useSWR(id ? "/api/books" : null, fetcher)`.
        let fields: &[&str] = match sent.address.kind() {
            "ternary_expression" if sent.is_key => &["consequence", "alternative"],
            "binary_expression" if sent.is_key => &["right"],
            _ => &[],
        };
        let sides = fields
            .iter()
            .filter_map(|field| sent.address.child_by_field_name(field));
        let mut addresses: Vec<Node> = sides.collect();
        if addresses.is_empty() {
            addresses.push(sent.address);
        }
        let of = |address: Node| {
            let (key, literal) = self.url_of(address, client.as_deref(), scope)?;
            let is_request = match shared::url_shape(&key)? {
                UrlShape::Absolute => true,
                UrlShape::Path => sent.is_sure,
            };
            is_request.then(|| Said {
                key,
                method: method.clone(),
                literal: literal && !sent.is_key,
            })
        };
        addresses.into_iter().filter_map(of).collect()
    }
}

/// HTTP facts from one call.
pub(super) fn call_facts(call: Node, args: &[Node], ctx: &mut Ctx, scope: &Scope) {
    if routers::call_facts(call, args, ctx, scope) {
        return;
    }
    let said = sent(call, args, ctx).map_or(Vec::new(), |sent| ctx.said(&sent, scope));
    requests::tell(call, said, ctx, scope);
}
