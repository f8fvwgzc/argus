//! Names as people and models write them, and names as answers print them.
//!
//! One thing of the code has many spellings: `create_order`,
//! `routes.create_order`, `orders_api/routes.py::create_order`,
//! `orders_api/routes.py:12`, `create_order()`. [`meanings`] gives everything a
//! spelling can stand for; who asked decides what to do with several.

use crate::components;
use crate::roles::Roles;
use crate::second_names;
use crate::traverse::resources_named;
use crate::whole_type::one_of_each;
use anyhow::Result;
use argus_core::{file_id, kind, lang, normalize_route, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::collections::BTreeSet;

/// The method of an endpoint that answers every one.
pub(crate) const ANY: &str = "ANY";

/// What can stand in front of the route of an endpoint.
pub(crate) const METHODS: [&str; 8] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", ANY];

/// A target as a model writes it, cleaned of what is not part of the name:
/// back-ticks and quotes, `def `/`fn `/`class ` in front, a call's
/// parentheses, `file:` in front, a `:line`, `:from-to` or `#L10` at the end,
/// backslashes, `./` and doubled slashes. `path::name` and `path#name` are
/// split into the file and the symbol in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub text: String,
    pub symbol: Option<String>,
    /// The line or line range that was written after the path.
    pub lines: Option<(usize, usize)>,
}

pub fn clean_target(raw: &str) -> Target {
    let mut t = raw
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\''))
        .trim()
        .to_string();
    for lead in [
        "file:",
        "def ",
        "fn ",
        "func ",
        "function ",
        "class ",
        "async def ",
        "pub fn ",
    ] {
        if let Some(rest) = t.strip_prefix(lead) {
            t = rest.trim().to_string();
        }
    }
    // An endpoint (`GET /orders/{id}`) keeps its spaces and braces.
    let endpoint = t
        .split_once(' ')
        .is_some_and(|(verb, _)| verb.chars().all(|c| c.is_ascii_uppercase()) && !verb.is_empty());
    let mut symbol = None;
    let mut lines = None;
    if !endpoint {
        if let Some(at) = t.find('(').filter(|at| *at > 0) {
            t.truncate(at);
        }
        if t.contains('\\') {
            t = t.replace('\\', "/");
        }
        let range = |text: &str| -> Option<(usize, usize)> {
            let text = text.trim_start_matches(['L', 'l']);
            let (a, b) = text.split_once('-').unwrap_or((text, text));
            let a = a.parse::<usize>().ok()?;
            let b = b.trim_start_matches(['L', 'l']).parse::<usize>().ok()?;
            Some((a, b.max(a)))
        };
        if let Some((left, right)) = t.rsplit_once('#') {
            if !left.is_empty() && !right.is_empty() {
                match range(right) {
                    Some(r) => lines = Some(r),
                    None => symbol = Some(right.to_string()),
                }
                t = left.to_string();
            }
        }
        let pathlike = |p: &str| {
            p.contains('/')
                || p.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
                })
        };
        if let Some((left, right)) = t.split_once("::") {
            if pathlike(left) && !right.is_empty() && !right.contains('/') {
                symbol = Some(right.to_string());
                t = left.to_string();
            }
        }
        // `path:12`, `path:10-20`, `path:12:5` (line and column).
        for _ in 0..2 {
            let Some((left, right)) = t.rsplit_once(':') else { break };
            if left.is_empty() || left.ends_with(':') || !right.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                break;
            }
            let Some(r) = range(right) else { break };
            lines = Some(r);
            t = left.to_string();
        }
        if t.contains('/') {
            let absolute = t.starts_with('/') || t.starts_with("~/");
            let parts: Vec<&str> = t
                .split('/')
                .filter(|p| !p.is_empty() && *p != "." && *p != "~")
                .collect();
            t = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
        }
    }
    Target {
        text: t.trim().to_string(),
        symbol,
        lines,
    }
}

/// The languages that can call each other by name. (The resolver's families.)
pub(crate) fn family(path: &str) -> &'static str {
    match argus_index::lang_of(path) {
        Some(script) if lang::is_script(script) => "script",
        Some(lang::C | lang::CPP | lang::OBJC | lang::CUDA | lang::SWIFT) => "c",
        Some(lang::JAVA | lang::KOTLIN | lang::SCALA | lang::GROOVY) => "jvm",
        Some(lang::ELIXIR | lang::ERLANG) => "beam",
        Some(lang::LUA | lang::LUAU) => "lua",
        Some(other) => other,
        None => "",
    }
}

/// The name of a symbol inside its file: `Cart.total` of `shop.cart.Cart.total`
/// in `shop/cart.py`. Empty for the module symbol, which is the file itself.
pub fn local_name(n: &NodeRec) -> &str {
    if matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT) {
        return "";
    }
    let whole = n.qualified_name.as_str();
    let stem = match n.file_path.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem,
        _ => n.file_path.as_str(),
    };
    let module = stem.replace('/', ".");
    // A package is its folder: `shop/__init__.py` is `shop`, and so is `shop/index.ts`.
    let index = match argus_index::lang_of(&n.file_path) {
        Some(script) if lang::is_script(script) => ".index",
        _ => ".__init__",
    };
    let package = module.strip_suffix(index).unwrap_or(&module);
    [module.as_str(), package]
        .iter()
        .find_map(|m| whole.strip_prefix(m)?.strip_prefix('.'))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(if whole.is_empty() { &n.name } else { whole })
}

/// How an answer names a node in a sentence.
pub fn display_name(n: &NodeRec) -> String {
    match n.label {
        NodeLabel::Symbol => match local_name(n) {
            "" => n.file_path.clone(),
            name => name.to_string(),
        },
        NodeLabel::File | NodeLabel::Repository => n.file_path.clone(),
        _ => n.name.clone(),
    }
}

/// Everything in the graph that `raw` can stand for, as a person or a model
/// writes it: an id, a name, a qualified name or the end of one, a path or the
/// end of one, `path::name`, `path:line`, a service, an endpoint (with or
/// without its HTTP method), a table, a queue, the tag of a component, or else the name
/// that another file has for it. A module is given as its file.
/// First what people write, then what is generated or copied, last what is for
/// tests; then by qualified name. Empty when nothing fits.
pub fn meanings(store: &dyn GraphStore, raw: &str) -> Result<Vec<NodeRec>> {
    let target = clean_target(raw);
    let text = target.text.as_str();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut found: Vec<NodeRec> = Vec::new();
    if let Some(symbol) = &target.symbol {
        // `path::name`: that name inside the files the path fits.
        let name = symbol.replace("::", ".");
        for file in files_called(store, text)? {
            let inside = store.symbols_of_file(&file)?;
            found.extend(inside.into_iter().filter(|n| is_called(n, &name)));
        }
        if found.is_empty() {
            found = ends_with(store, &format!("{text}.{name}"))?;
        }
        return ordered(store, found);
    }
    if let Some((line, _)) = target.lines {
        // `path:line`: the innermost symbol around that line.
        for file in files_called(store, text)? {
            let line = line as i64;
            let around = store
                .symbols_of_file(&file)?
                .into_iter()
                .filter(|n| n.start_line <= line && line <= n.end_line)
                .min_by_key(|n| (n.kind == kind::MODULE, n.end_line - n.start_line));
            found.extend(around);
        }
        return ordered(store, found);
    }
    let dotted = text.replace("::", ".");
    let mut spellings: Vec<&str> = vec![raw.trim(), text, &dotted];
    spellings.dedup();
    for name in spellings {
        let ids: Vec<String> = store.find(name)?.into_iter().map(|h| h.id).collect();
        found.extend(store.nodes(&ids)?);
        found.extend(store.nodes(&[name.to_string(), file_id(name.trim_start_matches("./"))])?);
    }
    for label in [
        NodeLabel::Service,
        NodeLabel::ApiEndpoint,
        NodeLabel::DbTable,
        NodeLabel::Queue,
    ] {
        found.extend(resources_named(store, label, text)?);
    }
    if found.is_empty() && text.contains('/') {
        found = endpoints_at(store, text)?;
    }
    if found.is_empty() {
        found = ends_with(store, &dotted)?;
    }
    if found.is_empty() {
        let ids: Vec<String> = files_called(store, text)?.iter().map(|p| file_id(p)).collect();
        found = store.nodes(&ids)?;
    }
    if found.is_empty() {
        found = components::called(store, text)?;
    }
    if found.is_empty() {
        found = second_names::called(store, text)?;
    }
    ordered(store, one_of_each(store, found)?)
}

/// True when `name` is the symbol's name or the end of its qualified name.
fn is_called(n: &NodeRec, name: &str) -> bool {
    n.name == name
        || n.qualified_name
            .strip_suffix(name)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// The symbols whose qualified name ends with `dotted` (`Cart.total`).
fn ends_with(store: &dyn GraphStore, dotted: &str) -> Result<Vec<NodeRec>> {
    let Some((owner, last)) = dotted.rsplit_once('.') else {
        return Ok(Vec::new());
    };
    if owner.is_empty() || last.is_empty() || dotted.contains('/') {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = store.find(last)?.into_iter().map(|h| h.id).collect();
    let mut found = store.nodes(&ids)?;
    found.retain(|n| is_called(n, dotted));
    Ok(found)
}

/// `GET /orders/{id}` whatever its parameter is called, or every endpoint at
/// the route `/orders/{id}`. Several programs of the repository can have it. One
/// for any method answers where none has the method that is asked about.
fn endpoints_at(store: &dyn GraphStore, text: &str) -> Result<Vec<NodeRec>> {
    let (verb, route) = match text.split_once(' ') {
        Some((verb, route)) => (Some(verb), route.trim()),
        None => (None, text),
    };
    if verb.is_none() && !route.starts_with('/') {
        return Ok(Vec::new());
    }
    let route = normalize_route(route);
    let mut found = store.nodes_by_label(NodeLabel::ApiEndpoint, 100_000)?;
    found.retain(|n| n.kind != kind::UNRESOLVED && n.qualified_name == route);
    if let Some(verb) = verb {
        let verb = verb.to_ascii_uppercase();
        let has_own = found.iter().any(|n| n.kind == verb) || !METHODS.contains(&verb.as_str());
        let wanted = if has_own { verb.as_str() } else { ANY };
        found.retain(|n| n.kind == wanted);
    }
    Ok(found)
}

/// The indexed files a path stands for: itself, or those whose path ends with
/// it. An absolute path inside the repository loses the repository's own part.
pub(crate) fn files_called(store: &dyn GraphStore, text: &str) -> Result<Vec<String>> {
    let root = store.repository()?.map(|(root, _)| root).unwrap_or_default();
    let path = text
        .strip_prefix(root.as_str())
        .filter(|rest| !root.is_empty() && rest.starts_with('/'))
        .unwrap_or(text);
    let path = path.trim_start_matches("./").trim_start_matches('/');
    if path.is_empty() {
        return Ok(Vec::new());
    }
    if store.file_info(path)?.is_some() {
        return Ok(vec![path.to_string()]);
    }
    let tail = format!("/{path}");
    let found: BTreeSet<String> = store
        .file_hashes()?
        .into_keys()
        .filter(|p| p.ends_with(&tail))
        .collect();
    Ok(found.into_iter().collect())
}

/// Without repeats and placeholders, a module as its file, what people write first.
fn ordered(store: &dyn GraphStore, found: Vec<NodeRec>) -> Result<Vec<NodeRec>> {
    let is_file =
        |n: &NodeRec| matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT) && n.label == NodeLabel::Symbol;
    let files: BTreeSet<String> = found
        .iter()
        .filter(|n| is_file(n))
        .map(|n| file_id(&n.file_path))
        .collect();
    let files: Vec<String> = files.into_iter().collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<NodeRec> = found
        .into_iter()
        .filter(|n| !is_file(n) && n.kind != kind::UNRESOLVED)
        .chain(store.nodes(&files)?)
        .filter(|n| seen.insert(n.id.clone()))
        .collect();
    out.sort_by(|a, b| {
        (
            a.is_test,
            a.label != NodeLabel::Symbol,
            &a.qualified_name,
            &a.file_path,
            &a.id,
        )
            .cmp(&(
                b.is_test,
                b.label != NodeLabel::Symbol,
                &b.qualified_name,
                &b.file_path,
                &b.id,
            ))
    });
    if out.len() > 1 {
        let roles = Roles::read(store)?;
        out.sort_by_key(|n| roles.place(n));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(qualified_name: &str, kind: &str, path: &str) -> NodeRec {
        NodeRec {
            file_path: path.to_string(),
            ..NodeRec::bare(
                "id",
                NodeLabel::Symbol,
                qualified_name.rsplit('.').next().unwrap(),
                qualified_name,
                kind,
            )
        }
    }

    #[test]
    fn a_name_inside_its_file_does_not_repeat_the_path() {
        for (qualified, kind, path, want) in [
            ("shop.cart.Cart.total", kind::METHOD, "shop/cart.py", "Cart.total"),
            ("shop.helper", kind::FUNCTION, "shop/__init__.py", "helper"),
            ("shop.helper", kind::FUNCTION, "shop/index.ts", "helper"),
            ("ui.card.Card.save", kind::FUNCTION, "ui/card/index.vue", "Card.save"),
            (
                "crates.shop-core.src.lib.Cart.total",
                kind::METHOD,
                "crates/shop-core/src/lib.rs",
                "Cart.total",
            ),
            ("web.src.a.test.run", kind::FUNCTION, "web/src/a.test.ts", "run"),
            ("shop.cart", kind::MODULE, "shop/cart.py", ""),
            ("Elsewhere.total", kind::METHOD, "shop/cart.py", "Elsewhere.total"),
        ] {
            assert_eq!(local_name(&symbol(qualified, kind, path)), want, "{qualified}");
        }
        assert_eq!(
            display_name(&symbol("shop.cart", kind::MODULE, "shop/cart.py")),
            "shop/cart.py"
        );
    }
}
