//! HTTP calls (reqwest, ureq, hyper, the test requests of actix-web) and
//! messages (rdkafka, lapin, async-nats).

use super::names::VarKind;
use super::text::one_line;
use super::tree::{last_segment, At, Chain, Step};
use super::{File, Out};
use crate::facts::url_shape;
use argus_core::fact;

const CLIENT_CRATES: &[&str] = &["reqwest", "reqwest_middleware", "ureq", "awc"];
const REQUEST_CRATES: &[&str] = &["http", "hyper", "axum", "actix_web", "reqwest"];
const QUEUE_CRATES: &[&str] = &["rdkafka", "lapin", "async_nats", "nats"];

pub(super) fn read(file: &File, out: &mut Out) {
    let clients = file.names.mentions(CLIENT_CRATES);
    let requests = file.names.mentions(REQUEST_CRATES);
    let queues = file.names.mentions(QUEUE_CRATES);
    if !(clients || requests || queues) {
        return;
    }
    for chain in &file.chains {
        if clients {
            free_call(file, chain, out);
            for at in 0..chain.steps.len() {
                client_call(file, chain, at, out);
            }
        }
        if requests {
            built_request(file, chain, out);
        }
        if queues {
            message(file, chain, out);
        }
    }
}

fn verb(name: &str) -> Option<&'static str> {
    Some(match name {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        "head" => "HEAD",
        _ => return None,
    })
}

/// The method an expression names: `Method::POST`, `"POST"`.
fn method_of(file: &File, at: At) -> String {
    let word = match file.strings.key(at) {
        Some((text, _)) => text,
        None => last_segment(file.tree.text(file.tree.strip(at))).to_string(),
    };
    verb(&word.to_ascii_lowercase())
        .filter(|_| word.chars().all(|c| c.is_ascii_uppercase()))
        .map_or_else(
            || {
                if word == "OPTIONS" {
                    word.clone()
                } else {
                    "ANY".to_string()
                }
            },
            str::to_string,
        )
}

fn call_fact(file: &File, lines: (i64, i64), url: At, method: &str, out: &mut Out) {
    let Some((key, literal)) = file.strings.key(url).or_else(|| completed(file, url)) else {
        return;
    };
    if url_shape(&key).is_some() {
        out.fact(file, lines, fact::API_CALL, &key, method, literal);
    }
}

/// `self.url("/orders")`, `api(&format!("/orders/{id}"))`: a function that puts
/// the address in front of the path it is given.
fn completed(file: &File, url: At) -> Option<(String, bool)> {
    let tree = file.tree;
    let call = tree.strip(url);
    let arguments = tree.arguments(call);
    let [path] = arguments.as_slice() else {
        return None;
    };
    let (key, _) = file.strings.key(*path)?;
    if !key.starts_with('/') {
        return url_shape(&key).map(|_| (key, false));
    }
    let function = tree.callee(call).map_or("", |f| tree.text(f));
    Some((format!("${{{}}}{key}", one_line(function)), false))
}

/// `reqwest::get(url)`, `ureq::post(url)`, `ureq::request("GET", url)`.
fn free_call(file: &File, chain: &Chain, out: &mut Out) {
    let tree = file.tree;
    let Some(callee) = tree.called_path(chain.base) else {
        return;
    };
    let path = file.path(callee);
    let client = ["reqwest::", "ureq::"].iter().any(|c| path.starts_with(c));
    if !client {
        return;
    }
    let lines = tree.get(chain.base).lines;
    match (last_segment(&path), tree.arguments(chain.base).as_slice()) {
        ("request", [method, url]) => call_fact(file, lines, *url, &method_of(file, *method), out),
        (name, [url]) => {
            if let Some(method) = verb(name) {
                call_fact(file, lines, *url, method, out);
            }
        }
        _ => {}
    }
}

/// `client.get(url).send()`.
fn client_call(file: &File, chain: &Chain, at: usize, out: &mut Out) {
    let step = &chain.steps[at];
    let arguments = file.tree.arguments(step.call);
    let (method, url) = match (step.name, arguments.as_slice()) {
        ("request", [method, url]) => (method_of(file, *method), *url),
        (name, [url]) => match verb(name) {
            Some(method) => (method.to_string(), *url),
            None => return,
        },
        _ => return,
    };
    if is_client(file, chain, at) || chain.steps[at + 1..].iter().any(sends) {
        call_fact(file, step.lines, url, &method, out);
    }
}

/// Calls that only a request of these crates has.
fn sends(step: &Step) -> bool {
    matches!(
        step.name,
        "send"
            | "bearer_auth"
            | "basic_auth"
            | "header"
            | "headers"
            | "json"
            | "form"
            | "multipart"
            | "query"
            | "timeout"
            | "send_json"
            | "send_string"
            | "send_form"
            | "set"
            | "call"
    )
}

fn is_client_type(written: &str) -> bool {
    written
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| matches!(word, "Client" | "ClientWithMiddleware" | "Agent" | "HttpClient"))
}

/// Whether the object of a call is a client: by its type, by what it was made
/// with, or by its name.
fn is_client(file: &File, chain: &Chain, at: usize) -> bool {
    let tree = file.tree;
    let base = chain.base;
    let before = &chain.steps[..at];
    if before.iter().any(|s| s.name == "build") {
        return true;
    }
    match tree.kind(base) {
        "identifier" => {
            let name = tree.text(base);
            let var = file.names.vars.find(name, base).map(|v| &file.names.vars.get(v).value);
            if let Some(declared) = var.and_then(|v| v.declared) {
                return is_client_type(tree.text(declared));
            }
            if let Some(value) = var.filter(|v| v.kind != VarKind::Pattern).and_then(|v| v.value) {
                if is_client_type(tree.text(value)) {
                    return true;
                }
            }
            names_client(name)
        }
        // `self.client`
        "field_expression" => {
            let name = tree.child(base, "field").map_or("", |f| tree.text(f));
            match file.names.field_type(name) {
                Some(declared) => is_client_type(tree.text(declared)) || names_client(name),
                None => names_client(name),
            }
        }
        // `Client::new().get(url)`
        "call_expression" => tree.called_path(base).is_some_and(|p| is_client_type(tree.text(p))),
        _ => before.last().is_some_and(|s| names_client(s.name)),
    }
}

fn names_client(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with("client") || matches!(name.as_str(), "http" | "agent" | "reqwest")
}

/// `Request::builder().method("POST").uri(url)`, `Request::get(url)`,
/// `TestRequest::post().uri("/orders")`.
fn built_request(file: &File, chain: &Chain, out: &mut Out) {
    let tree = file.tree;
    let Some(callee) = tree.called_path(chain.base) else {
        return;
    };
    // Expanded, because the type is often renamed: `Request as HttpRequest`.
    let path = super::names::strip_type_arguments(&file.path(callee));
    let mut parts = path.rsplit("::");
    let (Some(function), Some(holder)) = (parts.next(), parts.next()) else {
        return;
    };
    if !matches!(holder, "Request" | "TestRequest") {
        return;
    }
    let mut method = match function {
        "builder" | "default" | "with_uri" => "GET".to_string(),
        name => match verb(name) {
            Some(method) => method.to_string(),
            None => return,
        },
    };
    let mut lines = tree.get(chain.base).lines;
    let mut url = tree.arguments(chain.base).first().copied();
    for step in &chain.steps {
        let first = tree.arguments(step.call).first().copied();
        match (step.name, first) {
            ("method", Some(named)) => method = method_of(file, named),
            ("uri", Some(written)) => {
                url = Some(written);
                lines = step.lines;
            }
            _ => {}
        }
    }
    if let Some(url) = url {
        call_fact(file, lines, url, &method, out);
    }
}

fn message(file: &File, chain: &Chain, out: &mut Out) {
    let tree = file.tree;
    let mentions = |name: &str| file.names.mentions(&[name]);
    if mentions("rdkafka") {
        if let Some(callee) = tree.called_path(chain.base) {
            let path = super::names::strip_type_arguments(tree.text(callee));
            let record = path.ends_with("FutureRecord::to") || path.ends_with("BaseRecord::to");
            let topic = tree.arguments(chain.base).first().copied().filter(|_| record);
            if let Some(topic) = topic {
                queue(
                    file,
                    tree.get(chain.base).lines,
                    topic,
                    fact::QUEUE_PUBLISH,
                    "topic",
                    out,
                );
            }
        }
    }
    let nats = mentions("async_nats") || mentions("nats");
    for step in &chain.steps {
        let arguments = tree.arguments(step.call);
        match (step.name, arguments.as_slice()) {
            ("subscribe", [topics]) if mentions("rdkafka") => {
                let list = tree.strip(*topics);
                if tree.kind(list) == "array_expression" {
                    for topic in tree.children(list) {
                        queue(file, step.lines, topic, fact::QUEUE_CONSUME, "topic", out);
                    }
                }
            }
            ("basic_publish", [exchange, key, ..]) if mentions("lapin") => {
                // On the default exchange the routing key is the queue.
                match file.strings.key(*exchange) {
                    Some((name, _)) if name.is_empty() => {
                        queue(file, step.lines, *key, fact::QUEUE_PUBLISH, "queue", out);
                    }
                    Some(_) => queue(file, step.lines, *exchange, fact::QUEUE_PUBLISH, "exchange", out),
                    None => {}
                }
            }
            ("basic_consume", [name, ..]) if mentions("lapin") => {
                queue(file, step.lines, *name, fact::QUEUE_CONSUME, "queue", out);
            }
            ("publish" | "publish_with_headers" | "publish_with_reply" | "request", [subject, _, ..]) if nats => {
                queue(file, step.lines, *subject, fact::QUEUE_PUBLISH, "topic", out);
            }
            ("subscribe", [subject]) if nats => {
                queue(file, step.lines, *subject, fact::QUEUE_CONSUME, "topic", out);
            }
            ("queue_subscribe", [subject, _]) if nats => {
                queue(file, step.lines, *subject, fact::QUEUE_CONSUME, "topic", out);
            }
            _ => {}
        }
    }
}

/// A queue whose name, or a part of it, is written in this file.
fn queue(file: &File, lines: (i64, i64), name: At, kind: &str, detail: &str, out: &mut Out) {
    let Some((key, literal)) = file.strings.key(name) else {
        return;
    };
    if !key.is_empty() {
        out.fact(file, lines, kind, &key, detail, literal);
    }
}
