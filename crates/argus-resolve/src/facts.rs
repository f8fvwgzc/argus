//! Fact sites become the non-call edges and the nodes they point at: API
//! endpoints, database tables, queues, base classes and referenced symbols.

use crate::edges::{edge, Evidence, Output, Prov};
use crate::lookup::{At, Found, Resolver};
use crate::model_classes::{ModelClasses, TableOf};
use crate::mounts::{Mounts, Prefix};
use crate::routes::{has_hole, http_method, join_route, methods_agree, routes_match};
use crate::symbols::{Index, Want};
use crate::tables::Tables;
use crate::targets::{Named, Targets};
use argus_core::{
    described, endpoint_id, fact, kind, method, normalize_route, queue_id, CallSite, EdgeType, FactSite, NodeLabel,
    NodeRec, ResolveInput, SymbolRec,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Counted next to the stored edges of a type, for what has none: a call to a
/// URL no service of the repository exposes, a query for a class that stands for
/// no known table, a prefix for a router that is not found.
pub(crate) const EXTERNAL: &str = "external";
/// The same for a name that several classes or routers have.
pub(crate) const AMBIGUOUS: &str = "ambiguous";

/// A route some symbol of the repository handles.
struct Endpoint {
    id: String,
    method: String,
    route: String,
    /// The services that have a handler for it. The endpoint id is the method
    /// and the route, so two services exposing `GET /health` share one node;
    /// a URL path cannot say which of them a client calls.
    services: BTreeSet<String>,
}

/// Adds the edges of all facts. Returns the classes that stand for tables.
pub(crate) fn resolve<'a>(
    resolver: &Resolver<'_, 'a>,
    tables: &'a Tables<'a>,
    input: &'a ResolveInput,
    out: &mut Output,
) -> ModelClasses<'a> {
    let facts = in_fixed_order(&input.facts);
    let targets = Targets::new(resolver, &input.facts, &input.schema);
    let models = ModelClasses::new(&targets, tables, &facts, &input.schema);
    // Every exposed route must be known before the first client call is matched.
    let endpoints = expose(&targets, &facts, &input.calls, out);
    for f in facts {
        let Some(owner) = owner(resolver.ix, f) else {
            continue;
        };
        match f.kind.as_str() {
            fact::DB_READ => table(&targets, tables, &models, owner, f, EdgeType::ReadsFrom, out),
            fact::DB_WRITE => table(&targets, tables, &models, owner, f, EdgeType::WritesTo, out),
            _ if f.key.trim().is_empty() => {}
            fact::API_CALL => api_call(owner, f, &endpoints, out),
            fact::QUEUE_PUBLISH => queue(owner, f, EdgeType::Publishes, out),
            fact::QUEUE_CONSUME => queue(owner, f, EdgeType::Consumes, out),
            fact::INHERITS => named(resolver, owner, f, EdgeType::Inherits, out),
            fact::IMPLEMENTS => named(resolver, owner, f, EdgeType::Implements, out),
            fact::REFERENCE => named(resolver, owner, f, EdgeType::References, out),
            // `api_expose` and `api_mount` are handled above, `table_model` below;
            // `default_export` is read by import resolution.
            _ => {}
        }
    }
    // A model class stands for its table in both directions.
    for (class, said) in &models.by_symbol {
        for said in said {
            for edge_type in [EdgeType::ReadsFrom, EdgeType::WritesTo] {
                tables.touch(class, &said.of.table, edge_type, said.prov, said.evidence, out);
            }
        }
    }
    models
}

/// The symbol a fact belongs to. When the indexer could not name it (a route
/// handler imported from another file) the id matches no symbol; what the fact
/// says still happens in its file, so the file's module symbol owns it. Facts
/// about one particular class or symbol have no such fallback.
fn owner<'a>(ix: &Index<'a>, f: &FactSite) -> Option<&'a SymbolRec> {
    ix.sym(&f.symbol_id).or_else(|| match f.kind.as_str() {
        fact::INHERITS | fact::IMPLEMENTS | fact::DEFAULT_EXPORT => None,
        // Unless it names the class itself.
        fact::TABLE_MODEL if f.target.is_empty() => None,
        _ => ix.module_of(&f.file_path),
    })
}

/// When two facts describe the same node (one table spelled `Orders` and
/// `orders`, one route with two handlers), the first one names it. Sorting makes
/// "first" independent of the order the store returned the facts in.
fn in_fixed_order(facts: &[FactSite]) -> Vec<&FactSite> {
    let mut sorted: Vec<&FactSite> = facts.iter().collect();
    sorted.sort_by(|a, b| {
        (
            &a.file_path,
            a.line,
            a.end_line,
            &a.kind,
            &a.key,
            &a.detail,
            &a.target,
            &a.symbol_id,
            a.literal,
            &a.id,
        )
            .cmp(&(
                &b.file_path,
                b.line,
                b.end_line,
                &b.kind,
                &b.key,
                &b.detail,
                &b.target,
                &b.symbol_id,
                b.literal,
                &b.id,
            ))
    });
    sorted
}

fn evidence<'e>(owner: &'e SymbolRec, f: &'e FactSite) -> Evidence<'e> {
    let file = if f.file_path.is_empty() {
        &owner.file_path
    } else {
        &f.file_path
    };
    Evidence::lines(file, f.line, f.end_line)
}

/// `api_expose`: one ApiEndpoint node per (method, normalized route) and an
/// `EXPOSES_API` edge from each handler. An empty route is the root. A route in a
/// router that is mounted under several prefixes is one endpoint for each. The
/// handler that a fact names has the edge when it is found, and otherwise the
/// symbol that registers the route.
///
/// `api_documented`: the same for a route that is written above its handler and
/// that a router takes from there. When routers are seen to name such handlers and
/// none names this one, it is not served, and nothing is said about it.
fn expose<'a>(
    targets: &Targets<'_, 'a>,
    facts: &[&'a FactSite],
    calls: &[CallSite],
    out: &mut Output,
) -> Vec<Endpoint> {
    let ix = targets.resolver.ix;
    let mut mounts = Mounts::new(targets, facts, calls);
    for (count, what) in [(mounts.external, EXTERNAL), (mounts.ambiguous, AMBIGUOUS)] {
        for _ in 0..count {
            out.stats.add(EdgeType::ExposesApi, what);
        }
    }
    let mut endpoints: BTreeMap<String, Endpoint> = BTreeMap::new();
    let mut add = |f: &FactSite, registers: &SymbolRec, handler: &SymbolRec, found: Prov, prefixes: &[Prefix]| {
        let method = http_method(&f.detail);
        for prefix in prefixes {
            let route = normalize_route(&join_route(&prefix.text, &f.key));
            // A hole in a route that has no prefix is the reader's to judge.
            let is_written = f.literal && (prefix.text.is_empty() || !has_hole(&f.key));
            let prov = Prov::written(is_written).weaker(found).weaker(prefix.prov);
            let id = endpoint_id(&method, &route);
            let mut node = NodeRec::bare(
                &id,
                NodeLabel::ApiEndpoint,
                &format!("{method} {route}"),
                &route,
                &method,
            );
            // The lines are those of the registration, also when the handler
            // is in another file.
            node.file_path = evidence(registers, f).file.to_string();
            node.service = handler.service.clone();
            node.start_line = f.line;
            node.end_line = f.end_line.max(f.line);
            out.add_node(node);
            out.add_edge(edge(
                &handler.id,
                &id,
                EdgeType::ExposesApi,
                prov,
                evidence(registers, f),
            ));
            endpoints
                .entry(id.clone())
                .or_insert_with(|| Endpoint {
                    id,
                    method: method.clone(),
                    route,
                    services: BTreeSet::new(),
                })
                .services
                .insert(handler.service.clone());
        }
    };
    let mut served: HashSet<&str> = HashSet::new();
    for f in facts.iter().filter(|f| f.kind == fact::API_EXPOSE) {
        let Some(registers) = owner(ix, f) else { continue };
        let (handler, found) = match targets.handler(registers, At::fact(registers, f), &f.target) {
            Named::One(handler, prov) => (handler, prov),
            Named::Several | Named::Nothing => (registers, Prov::SAME_FILE),
        };
        served.insert(&handler.id);
        add(f, registers, handler, found, &mounts.prefixes(ix, f));
    }
    let documented = facts.iter().filter(|f| f.kind == fact::API_DOCUMENTED);
    let documented: Vec<_> = documented.filter_map(|f| Some((*f, ix.sym(&f.symbol_id)?))).collect();
    // The services where a router is seen to name one of these handlers.
    let is_named = |s: &SymbolRec| mounts.names(s) || mounts.may_name(ix, s) || served.contains(s.id.as_str());
    let named = documented.iter().filter(|(_, s)| is_named(s));
    let seen: HashSet<&str> = named.map(|(_, s)| s.service.as_str()).collect();
    for (f, handler) in documented {
        let prefixes = if mounts.names(handler) {
            mounts.prefixes(ix, f)
        } else if served.contains(handler.id.as_str()) {
            // The router says the route itself.
            continue;
        } else if mounts.may_name(ix, handler) || !seen.contains(handler.service.as_str()) {
            // A router there is, but not one that could be followed.
            vec![Prefix {
                text: String::new(),
                prov: Prov::INFERRED_BARE,
            }]
        } else {
            continue;
        };
        add(f, handler, handler, Prov::SAME_FILE, &prefixes);
    }
    endpoints.into_values().collect()
}

/// `api_call`: a URL path that fits an exposed route is a name match, not proof,
/// so the edge is inferred even when the URL is a literal. Several fitting
/// routes, or one route that several services expose, are several candidates:
/// an unresolved edge to a placeholder endpoint.
fn api_call(owner: &SymbolRec, f: &FactSite, endpoints: &[Endpoint], out: &mut Output) {
    let method = http_method(&f.detail);
    let route = normalize_route(&f.key);
    let mut fitting: Vec<&Endpoint> = endpoints
        .iter()
        .filter(|e| methods_agree(&e.method, &method) && routes_match(&e.route, &route))
        .collect();
    // The same path written out beats one that only fits through a parameter.
    if fitting.iter().any(|e| e.route == route) {
        fitting.retain(|e| e.route == route);
    }
    match fitting.as_slice() {
        [] => out.stats.add(EdgeType::CallsApi, EXTERNAL),
        [only] if only.services.len() < 2 => {
            let prov = if f.literal {
                Prov::INFERRED_HIGH
            } else {
                Prov::INFERRED_BARE
            };
            out.add_edge(edge(&owner.id, &only.id, EdgeType::CallsApi, prov, evidence(owner, f)));
        }
        _ => {
            let name = format!("{method} {route}");
            let id = format!("unresolved:{name}");
            out.add_node(NodeRec::bare(
                &id,
                NodeLabel::ApiEndpoint,
                &name,
                &route,
                kind::UNRESOLVED,
            ));
            out.add_edge(edge(
                &owner.id,
                &id,
                EdgeType::CallsApi,
                Prov::UNRESOLVED,
                evidence(owner, f),
            ));
        }
    }
}

/// `db_read`, `db_write`: an edge to the table the fact names, to the one of the
/// property it names (`context.Orders`), or to the one of the model class it
/// names. Without a class of that name, or with several, there is no edge, and it
/// is counted, unless the fact has a name for the table too.
fn table<'a>(
    targets: &Targets<'_, 'a>,
    tables: &'a Tables<'a>,
    models: &ModelClasses<'a>,
    owner: &'a SymbolRec,
    f: &'a FactSite,
    edge_type: EdgeType,
    out: &mut Output,
) {
    let resolver = targets.resolver;
    let ev = evidence(owner, f);
    let written = Prov::written(f.literal);
    if f.detail == described::COUNTS {
        let service = resolver.ix.file(ev.file).map_or(owner.service.as_str(), |f| &f.service);
        let meant = tables.meant(&f.key, service, ev.file);
        if !meant.is_described() {
            return out.stats.add(edge_type, EXTERNAL);
        }
        return tables.touch(&owner.id, &meant, edge_type, Prov::INFERRED_BARE, ev, out);
    }
    if let Some(names) = f.detail.strip_prefix(fact::BY_FIELDS) {
        return through_fields(targets, tables, models, owner, f, (names, edge_type), out);
    }
    let found = if f.key.trim().is_empty() {
        if f.target.trim().is_empty() {
            return;
        }
        if f.detail == fact::BY_OBJECT {
            return through_object(targets, tables, models, owner, f, edge_type, out);
        }
        match models.table(resolver, owner, ev.file, &f.target) {
            Named::One(found, prov) => Named::One(vec![found], prov),
            Named::Several => Named::Several,
            Named::Nothing => Named::Nothing,
        }
    } else {
        // Only a name that is not written as that of a table can be a property, or
        // the one a generated client has for a class (`prisma.orderItem`).
        let property = match f.literal {
            true => Named::Nothing,
            false if !f.target.trim().is_empty() => match models.table(resolver, owner, ev.file, &f.target) {
                Named::One(found, prov) => Named::One(vec![found], prov),
                _ => Named::Nothing,
            },
            false => models.of_property(resolver.ix, ev.file, &f.key),
        };
        if let Named::Nothing = property {
            let service = resolver.ix.file(ev.file).map_or(owner.service.as_str(), |f| &f.service);
            let meant = tables.meant(&f.key, service, ev.file);
            return tables.touch(&owner.id, &meant, edge_type, written, ev, out);
        }
        property
    };
    match found {
        Named::One(found, prov) => {
            for of in found {
                let prov = prov.weaker(written).weaker(Prov::written(of.is_sure()));
                tables.touch(&owner.id, &of.table, edge_type, prov, ev, out);
            }
        }
        Named::Several => out.stats.add(edge_type, AMBIGUOUS),
        Named::Nothing => out.stats.add(edge_type, EXTERNAL),
    }
}

/// `db_read`, `db_write` of a call on an object: the table of its class, or the
/// tables that the class reads or writes for others
/// (`interface Owners extends JpaRepository<Owner, Long>`). What the reader
/// guessed is dropped when the class is only guessed too.
fn through_object<'a>(
    targets: &Targets<'_, 'a>,
    tables: &'a Tables<'a>,
    models: &ModelClasses<'a>,
    owner: &'a SymbolRec,
    f: &'a FactSite,
    edge_type: EdgeType,
    out: &mut Output,
) {
    let resolver = targets.resolver;
    let ev = evidence(owner, f);
    let written = Prov::written(f.literal);
    let is_known = |prov: &Prov| f.literal || prov.method == method::STATIC;
    let mut touch = |of: &TableOf<'a>, prov: Prov| {
        let prov = prov.weaker(written).weaker(Prov::written(of.is_sure()));
        tables.touch(&owner.id, &of.table, edge_type, prov, ev, out);
    };
    if let Named::One(of, prov) = models.table(resolver, owner, ev.file, &f.target) {
        if is_known(&prov) {
            touch(&of, prov);
        }
        return;
    }
    let Named::One(class, found) = targets.class(owner, At::fact(owner, f), &f.target) else {
        return;
    };
    if !is_known(&found) {
        return;
    }
    for said in models.said_by(class) {
        if said.kind != f.kind {
            continue;
        }
        if let Named::One(of, prov) = models.table(resolver, class, &class.file_path, &said.target) {
            touch(&of, prov.weaker(found).weaker(Prov::written(said.literal)));
        }
    }
}

/// `db_read`, `db_write` of a query that names fields of a model, as in
/// `Preload("Author.User")`: each field leads to a class, and the next one is a
/// field of that. A field that is none of the class ends it, and is counted.
fn through_fields<'a>(
    targets: &Targets<'_, 'a>,
    tables: &'a Tables<'a>,
    models: &ModelClasses<'a>,
    owner: &'a SymbolRec,
    f: &'a FactSite,
    (names, edge_type): (&'a str, EdgeType),
    out: &mut Output,
) {
    let (resolver, ev) = (targets.resolver, evidence(owner, f));
    let mut prov = Prov::written(f.literal);
    let mut found = match f.key.trim() {
        "" => targets.class(owner, At::fact(owner, f), &f.target),
        // `context.Orders`: the class is the one whose rows it holds.
        set => models.class_of_property(resolver.ix, ev.file, set),
    };
    let mut names = names.split('.').peekable();
    while let Some(name) = names.next() {
        let class = match found {
            Named::One(class, by) => {
                prov = prov.weaker(by);
                class
            }
            Named::Several => return out.stats.add(edge_type, AMBIGUOUS),
            Named::Nothing => return out.stats.add(edge_type, EXTERNAL),
        };
        let file = class.file_path.as_str();
        let touch = |target: &'a str, out: &mut Output| {
            if let Named::One(of, found) = models.table(resolver, class, file, target) {
                let prov = prov.weaker(found).weaker(Prov::written(of.is_sure()));
                tables.touch(&owner.id, &of.table, edge_type, prov, ev, out);
            }
        };
        let mut next = None;
        for relation in models.relations(class, name) {
            next = Some(relation.class.as_str());
            match edge_type {
                EdgeType::ReadsFrom => touch(&relation.class, out),
                // Only the last field is what is written.
                _ if names.peek().is_some() || !relation.through.is_empty() => {}
                _ if relation.holds_key => touch(&class.name, out),
                _ => touch(&relation.class, out),
            }
            let is_touched = edge_type == EdgeType::ReadsFrom || names.peek().is_none();
            if is_touched && !relation.through.is_empty() {
                let service = resolver.ix.file(file).map_or(class.service.as_str(), |f| &f.service);
                let meant = tables.meant(&relation.through, service, file);
                let prov = prov.unless_literal(!relation.guessed);
                tables.touch(&owner.id, &meant, edge_type, prov, ev, out);
            }
        }
        let Some(next) = next else {
            return out.stats.add(edge_type, EXTERNAL);
        };
        let at = At {
            user: &class.id,
            file,
            line: class.start_line,
        };
        found = targets.class(class, at, next);
    }
}

/// `queue_publish`, `queue_consume`: a Queue node and one edge.
fn queue(owner: &SymbolRec, f: &FactSite, edge_type: EdgeType, out: &mut Output) {
    let id = queue_id(&f.key);
    let queue_kind = if f.detail.is_empty() {
        "queue"
    } else {
        f.detail.as_str()
    };
    out.add_node(NodeRec::bare(&id, NodeLabel::Queue, &f.key, &f.key, queue_kind));
    out.add_edge(edge(
        &owner.id,
        &id,
        edge_type,
        Prov::written(f.literal),
        evidence(owner, f),
    ));
}

/// `inherits`, `implements`, `reference`: the written name is looked up like a
/// call, against classes and interfaces (any symbol for a reference).
fn named(resolver: &Resolver, owner: &SymbolRec, f: &FactSite, edge_type: EdgeType, out: &mut Output) {
    let Some((prefix, name)) = written_name(&f.key) else {
        return;
    };
    let (near, wide) = if edge_type == EdgeType::References {
        (Want::Nameable, Want::Any)
    } else {
        (Want::Base, Want::Base)
    };
    let file = if f.file_path.is_empty() {
        owner.file_path.as_str()
    } else {
        f.file_path.as_str()
    };
    let at = At {
        user: &owner.id,
        file,
        line: f.line,
    };
    let hit = match prefix {
        None => resolver.bare(at, name, near),
        Some("self" | "this" | "cls") => resolver.own_member(owner, name, wide).map(|s| (s, Prov::SAME_FILE)),
        Some(receiver) => resolver.on_receiver(at, receiver, name, near, wide),
    };
    let found = match hit {
        Some((target, prov)) => Found::Symbol(target, prov),
        None => resolver.anywhere(owner, at, (prefix.unwrap_or(""), name), wide, Prov::INFERRED_BARE),
    };
    match found {
        Found::Symbol(target, prov) => {
            let prov = prov.unless_literal(f.literal);
            out.add_edge(edge(&owner.id, &target.id, edge_type, prov, evidence(owner, f)));
        }
        // An ambiguous base is a dependency the graph must not lose. An ambiguous
        // reference is only a mention, and is not stored.
        Found::Ambiguous if edge_type != EdgeType::References => {
            out.add_unresolved_symbol(&owner.id, name, edge_type, evidence(owner, f));
        }
        Found::Ambiguous | Found::External | Found::Dropped => {}
    }
}

/// Splits a name as written into its dotted prefix and last segment, without
/// type arguments: `Base`, `models.Base`, `Repository<Order>`, `Generic[T]`.
fn written_name(key: &str) -> Option<(Option<&str>, &str)> {
    let end = key.find(['<', '[', '(']).unwrap_or(key.len());
    let written = key[..end].trim();
    let (prefix, name) = match written.rsplit_once('.') {
        Some((prefix, name)) => (Some(prefix.trim()), name.trim()),
        None => (None, written),
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        None
    } else {
        Some((prefix, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_names_lose_type_arguments_and_keep_their_prefix() {
        assert_eq!(written_name("Base"), Some((None, "Base")));
        assert_eq!(written_name(" models.Base "), Some((Some("models"), "Base")));
        assert_eq!(written_name("a.b.Base"), Some((Some("a.b"), "Base")));
        assert_eq!(written_name("Repository<Order>"), Some((None, "Repository")));
        assert_eq!(written_name("Generic[T]"), Some((None, "Generic")));
        assert_eq!(written_name("mixin(Base)"), Some((None, "mixin")));
        assert_eq!(written_name(""), None);
        assert_eq!(written_name("<T>"), None);
        assert_eq!(written_name("models."), None);
        assert_eq!(written_name("not a name"), None);
    }
}
