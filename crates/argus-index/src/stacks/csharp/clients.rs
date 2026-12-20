//! Requests to other services: `HttpClient` and Refit interfaces.

use super::endpoints::{plain_route, verb};
use super::syntax::{attributes, child_of_kind, children, Args, Chain, Type};
use super::walk::Reader;
use crate::facts::{url_shape, UrlShape};
use argus_core::fact;
use tree_sitter::Node;

/// How many `new Uri(...)` may stand in each other.
const DEEPEST_URL: usize = 4;

/// The HTTP method of a call on an `HttpClient`.
fn client_verb(name: &str) -> Option<&'static str> {
    Some(match name {
        "GetAsync"
        | "GetByteArrayAsync"
        | "GetFromJsonAsAsyncEnumerable"
        | "GetFromJsonAsync"
        | "GetStreamAsync"
        | "GetStringAsync" => "GET",
        "PostAsync" | "PostAsJsonAsync" => "POST",
        "PutAsync" | "PutAsJsonAsync" => "PUT",
        "PatchAsync" | "PatchAsJsonAsync" => "PATCH",
        "DeleteAsync" | "DeleteFromJsonAsync" => "DELETE",
        _ => return None,
    })
}

impl<'a> Reader<'_, 'a> {
    pub(super) fn request_chain(&mut self, chain: &Chain<'a>) {
        for (i, link) in chain.links.iter().enumerate() {
            let Some(verb) = client_verb(link.name) else { continue };
            let Some(url) = link.arg("requestUri", 0) else { continue };
            let receiver = self.receiver(chain, i);
            let is_client = receiver.ty.name == "HttpClient" || (receiver.is_call && receiver.name == "CreateClient");
            // A type that is written and is another one: a cache, a repository.
            if !is_client && !receiver.ty.name.is_empty() {
                continue;
            }
            let Some((key, certain)) = self.url_of(url) else {
                continue;
            };
            let name = receiver.name.to_ascii_lowercase();
            let called_one = name.contains("http") || name.ends_with("client");
            let shape = url_shape(&key);
            if !(is_client || shape == Some(UrlShape::Absolute) || (called_one && shape.is_some())) {
                continue;
            }
            let base = self.variable(receiver.name).filter(|_| !receiver.is_call);
            let base = base.and_then(|v| v.base.clone());
            let (key, certain) = match base {
                Some((base, base_certain)) if shape != Some(UrlShape::Absolute) => {
                    (joined(&base, &key), certain && base_certain)
                }
                _ => (key, certain),
            };
            if !key.is_empty() {
                self.fact(fact::API_CALL, &key, verb, link.node, certain);
            }
        }
    }

    /// The URL an expression says: a text or `new Uri(...)`.
    pub(super) fn url_of(&self, node: Node<'a>) -> Option<(String, bool)> {
        self.url_below(node, 0)
    }

    fn url_below(&self, node: Node<'a>, depth: usize) -> Option<(String, bool)> {
        let src = self.src;
        if depth >= DEEPEST_URL {
            return None;
        }
        let args = match node.kind() {
            "object_creation_expression" => {
                let ty = node.child_by_field_name("type").map(|t| Type::of(src, t).name);
                node.child_by_field_name("arguments").filter(|_| ty == Some("Uri"))
            }
            "implicit_object_creation_expression" => child_of_kind(node, "argument_list"),
            "invocation_expression" if src.text(node).starts_with("QueryHelpers.AddQueryString(") => {
                let args = Args::of(src, node.child_by_field_name("arguments")?);
                let (url, _) = self.url_below(args.get("uri", 0)?, depth + 1)?;
                return Some((url, false));
            }
            _ => return self.written(node),
        };
        let args = Args::of(src, args?);
        let (url, certain) = self.written(args.get("uriString", 0)?)?;
        let relative = args
            .get("relativeUri", 1)
            .filter(|r| !src.text(*r).starts_with("UriKind"));
        match relative {
            Some(relative) => {
                let (path, path_certain) = self.url_below(relative, depth + 1)?;
                Some((joined(&url, &path), certain && path_certain))
            }
            None => Some((url, certain)),
        }
    }

    /// The `BaseAddress` in `new HttpClient { BaseAddress = new Uri("...") }`.
    pub(super) fn base_of_new_client(&self, value: Node<'a>) -> Option<(String, bool)> {
        self.assigned(value, "BaseAddress").and_then(|v| self.url_of(v))
    }

    /// The value an object initializer gives to a property.
    fn assigned(&self, creation: Node<'a>, property: &str) -> Option<Node<'a>> {
        let initializer = child_of_kind(creation, "initializer_expression")?;
        children(initializer).into_iter().find_map(|a| {
            let left = a.child_by_field_name("left")?;
            (self.src.text(left) == property)
                .then(|| a.child_by_field_name("right"))
                .flatten()
        })
    }

    /// `new HttpRequestMessage(HttpMethod.Get, "/orders")`, sent later on.
    pub(super) fn request_created(&mut self, node: Node<'a>) {
        let src = self.src;
        let ty = node.child_by_field_name("type");
        if ty.is_none_or(|t| Type::of(src, t).name != "HttpRequestMessage") {
            return;
        }
        let args = node.child_by_field_name("arguments");
        let args = args.map_or_else(Args::default, |a| Args::of(src, a));
        let method = args.get("method", 0).or_else(|| self.assigned(node, "Method"));
        let url = args.get("requestUri", 1).or_else(|| self.assigned(node, "RequestUri"));
        let Some((key, certain)) = url.and_then(|u| self.url_of(u)) else {
            return;
        };
        let method = match method {
            // The method of a message made without one.
            None => "GET".to_string(),
            Some(m) => self.method_of(m),
        };
        if !key.is_empty() {
            self.fact(fact::API_CALL, &key, &method, node, certain);
        }
    }

    /// `HttpMethod.Get` or `new HttpMethod("PATCH")`.
    fn method_of(&self, node: Node<'a>) -> String {
        let written = self.src.text(node);
        if let Some(verb) = written.rsplit_once("HttpMethod.").and_then(|(_, v)| verb(v)) {
            return verb.to_string();
        }
        let args = node.child_by_field_name("arguments").map(|a| Args::of(self.src, a));
        let text = args.and_then(|a| self.text_of(a.get("method", 0)?).whole());
        let is_verb = |t: &String| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphabetic());
        text.filter(is_verb)
            .map_or_else(|| "ANY".to_string(), |t| t.to_ascii_uppercase())
    }

    /// Refit: the methods of an interface with `[Get("/orders/{id}")]` on them.
    pub(super) fn refit_interface(&mut self, index: usize) {
        let src = self.src;
        let class = &self.names.classes[index];
        if !class.is_interface() {
            return;
        }
        let mut found = Vec::new();
        for method in class.methods() {
            for attribute in attributes(src, method) {
                let Some(verb) = verb(attribute.name) else { continue };
                let Some(path) = attribute.args.get("path", 0) else {
                    continue;
                };
                let text = self.text_of(path);
                let key = text.key();
                // Refit wants the slash, which tells it from other attributes.
                if !text.is_text || !(key.starts_with('/') || self.words.rest_ease) {
                    continue;
                }
                let (route, plain) = plain_route(&key);
                let owner = self
                    .names
                    .symbol(src, method)
                    .map_or(self.frame().symbol, |s| s.id.as_str());
                found.push((owner, route, verb, attribute.node, plain && text.certain));
            }
        }
        for (owner, route, verb, node, certain) in found {
            self.fact_of(owner, fact::API_CALL, &route, verb, node, certain, "");
        }
    }
}

/// A path below the address of a client, as .NET joins them: a path that starts
/// with a slash starts at the host, and what stands behind the last slash of the
/// address is replaced.
fn joined(base: &str, path: &str) -> String {
    let host_end = base.find("://").map_or(0, |i| i + 3);
    let host_end = base[host_end..].find('/').map_or(base.len(), |i| i + host_end);
    if path.starts_with('/') {
        return format!("{}{path}", &base[..host_end]);
    }
    let folder = base.rfind('/').filter(|i| *i >= host_end);
    format!("{}/{path}", &base[..folder.unwrap_or(base.len())])
}
