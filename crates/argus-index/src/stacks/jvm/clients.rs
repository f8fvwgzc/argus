//! HTTP calls written as code: `RestTemplate`, `WebClient`, `RestClient`,
//! `java.net.http` and Ktor's client.

use super::routes::{verb, Path};
use super::scope::{is_stringlike, Imports, Value};
use super::syntax::{self, Chain, Link};
use super::{Call, Ctx, Reader};
use crate::facts::{url_shape, Piece, UrlShape};
use argus_core::fact;
use tree_sitter::Node;

const REACTIVE: &str = "org.springframework.web.reactive.function.client";
const WEB_CLIENT: &str = "org.springframework.web.client";
const JAVA_HTTP: &str = "java.net.http";

/// What sends requests with `client.get().uri("/x")`.
const FLUENT: &[&str] = &["WebClient", "RestClient"];

/// Whether a file works with `WebClient` or `RestClient`.
pub(super) fn uses_fluent_client(imports: &Imports) -> bool {
    imports.uses(REACTIVE)
        || imports.from("RestClient", &[WEB_CLIENT]).is_some()
        || imports.path("Builder").is_some_and(|p| p.contains(".RestClient."))
}

/// The methods of `RestTemplate` and the HTTP method each one sends. `None`:
/// it is given as the second argument.
const REST_TEMPLATE: &[(&str, Option<&str>)] = &[
    ("getForObject", Some("GET")),
    ("getForEntity", Some("GET")),
    ("postForObject", Some("POST")),
    ("postForEntity", Some("POST")),
    ("postForLocation", Some("POST")),
    ("patchForObject", Some("PATCH")),
    ("headForHeaders", Some("HEAD")),
    ("optionsForAllow", Some("OPTIONS")),
    ("put", Some("PUT")),
    ("delete", Some("DELETE")),
    ("exchange", None),
    ("execute", None),
];

/// A builder can be given what another one makes, so many inside of each other.
const MOST_BUILDERS: usize = 8;

/// Names that every collection has too: the receiver must be a `RestTemplate`.
const COMMON: &[&str] = &["put", "delete", "execute", "exchange"];

impl<'a> Reader<'a> {
    /// The address an expression makes: a text, `URI.create(...)`,
    /// `UriComponentsBuilder.fromUriString(...).path(...)`.
    pub(super) fn address(&self, node: Node<'a>, frame: usize) -> Value {
        self.address_within(node, frame, MOST_BUILDERS)
    }

    fn address_within(&self, node: Node<'a>, frame: usize, left: usize) -> Value {
        let mut node = node;
        for _ in 0..4 {
            match self.address_inside(node) {
                Some(inner) => node = inner,
                None => break,
            }
        }
        if !matches!(node.kind(), "method_invocation" | "call_expression") {
            return self.scope.eval(node, frame);
        }
        let chain = syntax::chain(node, self.text);
        self.built_address(&chain, frame, left)
            .unwrap_or_else(|| self.scope.eval(node, frame))
    }

    /// The text given to `new URI(...)`, `URI.create(...)`, Kotlin's `URI(...)`.
    fn address_inside(&self, node: Node<'a>) -> Option<Node<'a>> {
        let is_address = |name: &str| matches!(name, "URI" | "URL" | "java.net.URI" | "Url");
        match node.kind() {
            "object_creation_expression" => {
                let ty = syntax::slice(node.child_by_field_name("type")?, self.text);
                let args = syntax::children(node.child_by_field_name("arguments")?);
                args.first().copied().filter(|_| is_address(ty) && args.len() == 1)
            }
            "method_invocation" | "call_expression" => {
                let chain = syntax::chain(node, self.text);
                match chain.links.as_slice() {
                    _ if chain.root.is_some() => None,
                    [only] if self.scope.kotlin && is_address(only.name) => only.arg(0, &[]),
                    [.., uri, create] if is_address(uri.name) && create.name == "create" => create.arg(0, &[]),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The steps of a builder that add to a path.
    fn built_address(&self, chain: &Chain<'a>, frame: usize, left: usize) -> Option<Value> {
        let left = left.checked_sub(1)?;
        let first = chain.links.first()?;
        let starts_builder = matches!(first.name, "UriComponentsBuilder" | "ServletUriComponentsBuilder");
        let of_variable = !first.is_call
            && self
                .scope
                .lookup(first.name, frame)
                .is_some_and(|v| v.ty.ends_with("UriComponentsBuilder") && !v.values.is_empty());
        if !starts_builder && !of_variable {
            return None;
        }
        let mut out = Value {
            certain: true,
            ..Value::default()
        };
        if of_variable {
            out = self.scope.lookup(first.name, frame)?.values.first()?.as_ref().clone();
        }
        for link in &chain.links[1..] {
            if matches!(link.name, "fromUriString" | "fromHttpUrl" | "fromPath" | "fromUri") {
                out.append(&self.address_within(link.arg(0, &[])?, frame, left));
            }
        }
        self.append_paths(&mut out, &chain.links, frame);
        Some(out)
    }

    /// `.path("/orders").pathSegment(id)`
    fn append_paths(&self, out: &mut Value, links: &[Link<'a>], frame: usize) {
        for link in links.iter().filter(|l| l.is_call) {
            match link.name {
                "path" | "replacePath" => {
                    if let Some(path) = link.arg(0, &[]) {
                        out.append(&self.scope.eval(path, frame));
                    }
                }
                "pathSegment" => {
                    for part in &link.args {
                        out.push_str("/");
                        out.append(&self.scope.eval(part.value, frame));
                    }
                }
                _ => {}
            }
        }
    }

    /// The address a client is built with: `WebClient.create("http://orders")`,
    /// `builder.baseUrl("http://orders").build()`.
    pub(super) fn base_address(&self, value: Node<'a>, frame: usize) -> Option<Value> {
        if !matches!(value.kind(), "method_invocation" | "call_expression") {
            return None;
        }
        self.base_of_chain(&syntax::chain(value, self.text), frame)
    }

    fn base_of_chain(&self, chain: &Chain<'a>, frame: usize) -> Option<Value> {
        let of_client = chain.links.first().is_some_and(|l| FLUENT.contains(&l.name));
        let link = chain.links.iter().rev().find(|l| {
            matches!(l.name, "baseUrl" | "rootUri") || (l.name == "create" && of_client && !l.args.is_empty())
        })?;
        let base = self.address(link.arg(0, &[])?, frame);
        (!base.pieces.is_empty()).then_some(base)
    }

    /// Adds a call to an address. A text that is only a variable says nothing
    /// about where the call goes, and is left out.
    fn request(&mut self, address: Value, base: Option<Value>, method: &str, lines: (i64, i64), ctx: &Ctx<'a>) {
        if !address.has_text() && base.is_none() {
            return;
        }
        let mut path = Path::of(&address);
        // `host + "orders"`: the slash is in the variable, or the call is broken.
        if let (Some(Piece::Hole(_)), Some(Piece::Text(next))) = (address.pieces.first(), address.pieces.get(1)) {
            if !next.starts_with('/') {
                path.key = path.key.replacen('}', "}/", 1);
            }
        }
        if let Some(base) = base.filter(|_| url_shape(&path.key) != Some(UrlShape::Absolute)) {
            path = Path::of(&base).join(&path);
        } else if url_shape(&path.key).is_none() && !path.key.starts_with("${") && !path.key.is_empty() {
            // `uri("orders/{id}")` below an address that is set somewhere else.
            path = Path::new(&format!("${{base}}/{}", path.key), false);
        }
        if url_shape(&path.key).is_some() {
            self.fact((ctx.owner, lines), fact::API_CALL, &path.key, method, path.sure, "");
        }
    }

    /// `restTemplate.getForObject("http://orders/{id}", Order.class, id)`
    pub(super) fn client_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        if let Some((_, method)) = REST_TEMPLATE.iter().find(|(name, _)| *name == link.name) {
            self.rest_template(call, *method, ctx);
        }
        // `RequestEntity.get("http://orders/{id}", id)`
        let of_entity = call.before().is_some_and(|b| {
            !b.is_call && self.imports.from(b.name, &["org.springframework.http"]) == Some("RequestEntity")
        });
        if let (true, Some(method)) = (of_entity, verb(link.name)) {
            if let Some(url) = link.arg(0, &[]) {
                let address = self.address(url, ctx.frame);
                self.request(address, None, method, link.lines, ctx);
            }
        }
        self.ktor_client(call, ctx);
    }

    fn rest_template(&mut self, call: &Call<'a, '_>, method: Option<&str>, ctx: &Ctx<'a>) {
        let link = call.link();
        if call.is_bare() {
            return;
        }
        let ty = self.receiver_type(call, ctx);
        let is_template = match &ty {
            Some(ty) => self
                .imports
                .from(ty, &[WEB_CLIENT])
                .is_some_and(|n| matches!(n, "RestTemplate" | "RestOperations")),
            // A field of a class above this one: the name of the method must say it.
            None => !COMMON.contains(&link.name) && self.imports.uses(WEB_CLIENT),
        };
        let Some(url) = link.arg(0, &["url"]).filter(|_| is_template) else {
            return;
        };
        let method = match method {
            Some(m) => m,
            // Without one the first argument is a `RequestEntity`.
            None => match self.http_method(link.arg(1, &["method"])) {
                Some(m) => m,
                None if link.args.len() > 2 => "ANY",
                None => return,
            },
        };
        let base = match call.chain.links.first() {
            Some(first) => self.scope.lookup(first.name, ctx.frame).and_then(|v| v.base.clone()),
            None => None,
        };
        let address = self.address(url, ctx.frame);
        self.request(address, base.map(|b| b.as_ref().clone()), method, link.lines, ctx);
    }

    /// Reads a chain that sends a request step by step.
    pub(super) fn fluent_request(&mut self, chain: &Chain<'a>, ctx: &Ctx<'a>) {
        if self.uses.spring_client {
            self.web_client(chain, ctx);
        }
        let starts = chain.links.first().filter(|_| chain.root.is_none());
        let is_java = starts.is_some_and(|l| self.imports.from(l.name, &[JAVA_HTTP]) == Some("HttpRequest"));
        if is_java && chain.links.get(1).is_some_and(|l| l.name == "newBuilder") {
            self.java_request(chain, ctx);
        }
    }

    /// `client.get().uri("/orders/{id}", id).retrieve()`
    fn web_client(&mut self, chain: &Chain<'a>, ctx: &Ctx<'a>) {
        let Some(at) = chain.links.iter().position(|l| l.name == "uri" && l.is_call) else {
            return;
        };
        let link = &chain.links[at];
        let method = chain.links[..at].iter().rev().find_map(|l| match l.name {
            "method" => Some(self.http_method(l.arg(0, &[])).unwrap_or("ANY")),
            name => verb(name).filter(|_| l.is_call && l.args.is_empty()),
        });
        let (Some(method), Some(uri)) = (method, link.arg(0, &[]).or(link.lambda)) else {
            return;
        };
        let address = if syntax::is_lambda(uri) {
            self.address_of_block(uri, ctx.frame)
        } else {
            self.address(uri, ctx.frame)
        };
        let base = self.base_of_chain(chain, ctx.frame).or_else(|| {
            let first = chain.links.first()?;
            let base = self.scope.lookup(first.name, ctx.frame)?.base.clone()?;
            Some(base.as_ref().clone())
        });
        self.request(address, base, method, link.lines, ctx);
    }

    /// `builder -> builder.path("/orders").queryParam("page", page).build()`
    fn address_of_block(&self, lambda: Node<'a>, frame: usize) -> Value {
        let mut out = Value {
            certain: true,
            ..Value::default()
        };
        let body = lambda.child_by_field_name("body").unwrap_or(lambda);
        let last = match body.kind() {
            "block" | "lambda_literal" => syntax::children(body).last().copied(),
            _ => Some(body),
        };
        let expression = match last {
            Some(n) if n.kind() == "return_statement" => syntax::children(n).first().copied(),
            other => other,
        };
        if let Some(e) = expression.filter(|e| matches!(e.kind(), "method_invocation" | "call_expression")) {
            self.append_paths(&mut out, &syntax::chain(e, self.text).links, frame);
        }
        out
    }

    /// `HttpRequest.newBuilder(URI.create("http://orders")).POST(body).build()`
    fn java_request(&mut self, chain: &Chain<'a>, ctx: &Ctx<'a>) {
        let links = &chain.links[1..];
        let uri = links
            .iter()
            .rev()
            .filter(|l| matches!(l.name, "uri" | "newBuilder"))
            .find_map(|l| Some((l, l.arg(0, &[])?)));
        let Some((link, uri)) = uri else { return };
        let method = links.iter().rev().find_map(|l| match l.name {
            "method" => {
                let name = self.scope.eval(l.arg(0, &[])?, ctx.frame).plain();
                Some(name.and_then(|n| verb(&n)).unwrap_or("ANY"))
            }
            name => verb(name).filter(|v| *v == name && l.is_call),
        });
        // Without a method it is a GET, if nothing is added after this chain.
        let default = if links.iter().any(|l| l.name == "build") {
            "GET"
        } else {
            "ANY"
        };
        let address = self.address(uri, ctx.frame);
        self.request(address, None, method.unwrap_or(default), link.lines, ctx);
    }

    /// Ktor's client: `client.get("http://orders/$id")`.
    fn ktor_client(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let method = match link.name {
            "request" => Some("ANY"),
            name => verb(name).filter(|_| name.chars().all(char::is_lowercase)),
        };
        let Some(method) = method else { return };
        let ty = self.receiver_type(call, ctx);
        let is_client = ty.is_some_and(|t| self.imports.from(&t, &["io.ktor.client"]) == Some("HttpClient"));
        if let Some(url) = link
            .arg(0, &["urlString", "url"])
            .filter(|u| is_client && is_stringlike(*u))
        {
            let address = self.address(url, ctx.frame);
            self.request(address, None, method, link.lines, ctx);
        }
    }
}
