//! Fact sites become the non-call edges and the nodes they point at: API
//! endpoints, database tables, queues, base classes and referenced symbols.

use crate::clients::Told;
use crate::edges::{edge, Evidence, Output, Prov};
use crate::folders::{imported, Projects};
use crate::implied::Implied;
use crate::lookup::{At, Found, Resolver};
use crate::model_classes::{ModelClasses, TableOf};
use crate::mounts::{Mounts, Prefix};
use crate::python_views::{is_of_view, Views};
use crate::requests::{Requests, Wanted};
use crate::routes::{
    closer, has_hole, has_rest, http_method, is_open_at_a_hole, methods_agree, routes_match, Front, ANY,
};
use crate::shapes::shape_of;
use crate::symbols::{Index, Lang, Want};
use crate::tables::Tables;
use crate::targets::{Named, Targets};
use crate::typed::{Member, Typed};
use crate::types::Meant;
use argus_core::schema::SchemaSite;
use argus_core::{
    described, endpoint_id, endpoint_id_in, fact, kind, lang, method, normalize_route, queue_id, EdgeType, FactSite,
    NodeLabel, NodeRec, ResolveInput, SymbolRec,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Counted next to the stored edges of a type, for what has none: a call to a
/// URL no service of the repository exposes, a query for a class that stands for
/// no known table, a prefix for a router that is not found.
pub(crate) const EXTERNAL: &str = "external";
/// The same for a name that several classes or routers have.
pub(crate) const AMBIGUOUS: &str = "ambiguous";

/// A route some symbol of the repository handles.
struct Endpoint<'a> {
    id: String,
    method: String,
    route: String,
    /// The services that have a handler for it. Each of several has a node of its own,
    /// and a URL path cannot say which of them a client calls.
    services: BTreeSet<String>,
    /// Those that have one in a test, which is a stand-in for the real one.
    in_tests: BTreeSet<String>,
    /// The folders of the programs that serve it, `None` for one that is not known.
    programs: BTreeSet<Option<&'a str>>,
    /// Whether the folder of a file makes the route, and no code declares it.
    is_by_folder: bool,
}

impl<'a> Endpoint<'a> {
    fn new(id: String, r: &Registered<'a>, route: &str) -> Endpoint<'a> {
        Endpoint {
            id,
            method: r.method.clone(),
            route: route.to_string(),
            services: BTreeSet::new(),
            in_tests: BTreeSet::new(),
            programs: BTreeSet::new(),
            is_by_folder: r.project.is_some(),
        }
    }

    /// Adds who serves it.
    fn is_served(&mut self, r: &Registered<'a>, projects: &Projects<'a>) {
        let services = match r.is_in_test() {
            true => &mut self.in_tests,
            false => &mut self.services,
        };
        services.insert(r.serves().service.clone());
        let file = evidence(r.registers, r.fact).file;
        self.programs.insert(r.project.or_else(|| projects.program(file)));
    }
}

/// One handler of one route.
struct Registered<'a> {
    fact: &'a FactSite,
    registers: &'a SymbolRec,
    handler: &'a SymbolRec,
    prov: Prov,
    method: String,
    /// Normalized, with all that is in front.
    route: String,
    /// The same with the parts that a client may leave out, when there are some.
    whole: Option<String>,
    project: Option<&'a str>,
}

impl<'a> Registered<'a> {
    /// A folder is served by the project it is in, wherever the handler is.
    fn serves(&self) -> &'a SymbolRec {
        match self.project {
            Some(_) => self.registers,
            None => self.handler,
        }
    }

    fn is_in_test(&self) -> bool {
        self.registers.is_test || self.handler.is_test
    }
}

/// Adds the edges of all facts. Returns the classes that stand for tables.
/// `sites` are those of `input`, completed ([`crate::schema::completed`]), and
/// `called` is every name that is called.
pub(crate) fn resolve<'a>(
    typed: &Typed<'_, 'a>,
    tables: &'a Tables<'a>,
    input: &'a ResolveInput,
    sites: &'a [SchemaSite],
    called: &HashSet<String>,
    out: &mut Output,
) -> ModelClasses<'a> {
    let resolver = typed.resolver;
    let facts = in_fixed_order(&input.facts);
    let targets = Targets::new(resolver, &input.facts, sites);
    let models = ModelClasses::new(&targets, tables, &facts, sites);
    let projects = Projects::new(input, &facts);
    // Every exposed route must be known before the first client call is matched.
    let endpoints = expose(&targets, &projects, &facts, called, out);
    let requests = Requests::new(typed, &facts);
    let queues = Told::new(&facts, fact::QUEUE_OBJECT);
    let written = |f: &'a FactSite| (f.key.as_str(), Prov::written(f.literal));
    for f in facts {
        let Some(owner) = owner(resolver.ix, f) else {
            continue;
        };
        match f.kind.as_str() {
            fact::DB_READ => table(&targets, tables, &models, owner, f, EdgeType::ReadsFrom, out),
            fact::DB_WRITE => table(&targets, tables, &models, owner, f, EdgeType::WritesTo, out),
            fact::API_CALL => api_call(owner, f, &requests, &endpoints, &projects, out),
            fact::QUEUE_PUBLISH if f.key.is_empty() => {
                let file = file_of(owner, f);
                if let Some((of, prov)) = queues.of(resolver.ix, resolver.imports, file, &f.target) {
                    let prov = prov.weaker(Prov::written(of.literal));
                    queue(owner, f, (&of.detail, prov), EdgeType::Publishes, out);
                }
            }
            _ if f.key.trim().is_empty() => {}
            fact::QUEUE_PUBLISH => {
                queue(owner, f, written(f), EdgeType::Publishes, out);
                if let Some((task, prov)) = resolver.tasks.sent(resolver.ix, resolver.imports, f) {
                    out.add_edge(edge(&owner.id, &task.id, EdgeType::Calls, prov, evidence(owner, f)));
                }
            }
            fact::QUEUE_CONSUME => queue(owner, f, written(f), EdgeType::Consumes, out),
            fact::ASKS_FIXTURE => {
                if let Some((fixture, prov)) = resolver.fixtures.of(resolver, owner, &f.key) {
                    out.add_edge(edge(&owner.id, &fixture.id, EdgeType::Calls, prov, evidence(owner, f)));
                }
            }
            fact::INHERITS => named(resolver, owner, f, EdgeType::Inherits, out),
            fact::IMPLEMENTS if owner.kind == kind::CONSTANT => type_use(resolver, owner, f, out),
            fact::IMPLEMENTS => named(resolver, owner, f, EdgeType::Implements, out),
            fact::REFERENCE if f.detail == fact::AS_TYPE => type_use(resolver, owner, f, out),
            fact::REFERENCE if f.detail == fact::AS_VALUE => value_use(resolver, owner, f, out),
            fact::REFERENCE if f.detail == fact::AS_HELD => held_use(typed, owner, f, out),
            fact::REFERENCE if f.detail == fact::AS_EXPORT => export_use(typed, owner, f, out),
            fact::REFERENCE => named(resolver, owner, f, EdgeType::References, out),
            // `api_expose`, `api_mount`, `api_by_folder` and `web_project` are handled
            // above, `table_model` below;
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
///
/// `api_by_folder`: the same for a file whose folders are the route. Two projects of
/// the repository that both have it are two programs, and have an endpoint each.
fn expose<'a>(
    targets: &Targets<'_, 'a>,
    projects: &Projects<'a>,
    facts: &[&'a FactSite],
    called: &HashSet<String>,
    out: &mut Output,
) -> Vec<Endpoint<'a>> {
    let ix = targets.resolver.ix;
    let mut mounts = Mounts::new(targets, facts, called);
    for (count, what) in [(mounts.external, EXTERNAL), (mounts.ambiguous, AMBIGUOUS)] {
        for _ in 0..count {
            out.stats.add(EdgeType::ExposesApi, what);
        }
    }
    let implied = Implied::new(ix, facts);
    let mut registered: Vec<Registered<'a>> = Vec::new();
    let mut add = |f: &'a FactSite, registers, handler, found: Prov, prefixes: &[Prefix]| {
        for prefix in prefixes {
            let (whole, under) = prefix.of(&f.key, &f.detail);
            // A hole in a route that has no prefix is the reader's to judge.
            let is_written = f.literal && (prefix.text.is_empty() || !has_hole(&f.key));
            let whole = normalize_route(&whole);
            let shorter = implied
                .shorter(handler, f, &whole)
                .filter(|short| prefix.text.is_empty() && *short != whole);
            let (route, whole) = match shorter {
                Some(route) => (route, Some(whole)),
                None => (whole, None),
            };
            registered.push(Registered {
                fact: f,
                registers,
                handler,
                prov: Prov::written(is_written).weaker(found).weaker(under),
                method: http_method(&f.detail),
                route,
                whole,
                project: None,
            });
        }
    };
    let mut served: HashSet<&str> = HashSet::new();
    for f in facts.iter().filter(|f| f.kind == fact::API_EXPOSE && !is_of_view(f)) {
        let Some(registers) = owner(ix, f) else { continue };
        let (handler, found) = match targets.handler(registers, At::fact(registers, f), &f.target) {
            Named::One(handler, prov) => (handler, prov),
            Named::Several | Named::Nothing => (registers, Prov::SAME_FILE),
        };
        served.insert(&handler.id);
        add(f, registers, handler, found, &mounts.prefixes(ix, f));
    }
    let documented = facts.iter().filter(|f| f.kind == fact::API_DOCUMENTED);
    let documented = documented.filter_map(|f| Some((*f, ix.sym(&f.symbol_id)?)));
    // One with a target is on a router that other files can mount too.
    let (in_others, documented): (Vec<_>, Vec<_>) = documented.partition(|(f, _)| !f.target.is_empty());
    for (f, handler) in in_others {
        add(f, handler, handler, Prov::SAME_FILE, &mounts.prefixes_in_others(ix, f));
    }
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
            vec![Prefix::none(Prov::INFERRED_BARE)]
        } else {
            continue;
        };
        add(f, handler, handler, Prov::SAME_FILE, &prefixes);
    }
    let views = Views::new(targets.resolver, facts);
    for f in facts.iter().filter(|f| is_of_view(f)) {
        let Some(registers) = owner(ix, f) else { continue };
        let view = targets.handler(registers, At::fact(registers, f), &f.target);
        let answers = views.answers(f, registers, view);
        for prefix in mounts.prefixes(ix, f) {
            let (route, under) = prefix.of(&f.key, "");
            registered.extend(answers.iter().map(|answer| Registered {
                fact: f,
                registers,
                handler: answer.by,
                prov: Prov::written(f.literal).weaker(under).weaker(answer.prov),
                method: http_method(answer.method),
                route: normalize_route(&format!("{}{}", route.trim_end_matches('/'), answer.behind)),
                whole: None,
                project: None,
            }));
        }
    }
    // What is given to the wrapper of one export, when it is a function.
    let mut given: BTreeMap<(&str, i64, i64, &str), Vec<Registered<'a>>> = BTreeMap::new();
    for f in facts.iter().filter(|f| f.kind == fact::API_BY_FOLDER) {
        let (Some(registers), Some(served)) = (owner(ix, f), projects.served(f)) else {
            continue;
        };
        let named = match f.target.as_str() {
            "" => None,
            _ => imported(targets.resolver, f),
        };
        let (handler, found) = match named {
            Some(named) => named,
            // The export itself is there, whatever it stands for. A name that was
            // only given to a wrapper can be anything.
            None if f.literal || f.target.is_empty() => (registers, Prov::SAME_FILE),
            None => continue,
        };
        let routes = served.routes.into_iter().map(|route| Registered {
            fact: f,
            registers,
            handler,
            prov: Prov::written(f.literal && served.is_sure).weaker(found),
            method: http_method(&f.detail),
            route,
            whole: None,
            project: Some(served.project),
        });
        match f.literal {
            true => registered.extend(routes),
            false => {
                let export = (f.file_path.as_str(), f.line, f.end_line, f.detail.as_str());
                given.entry(export).or_default().extend(routes);
            }
        }
    }
    // Of two functions nobody says which one answers.
    given.retain(|_, all| all.iter().all(|r| r.handler.id == all[0].handler.id));
    registered.extend(given.into_values().flatten());
    endpoints_of(&registered, projects, out)
}

/// The endpoints of all handlers, with their nodes and edges. `GET /health` of two services
/// is two nodes, each with its own handler and line. A request says only the path, so in what
/// is returned the two are one endpoint of two services.
fn endpoints_of<'a>(registered: &[Registered<'a>], projects: &Projects<'a>, out: &mut Output) -> Vec<Endpoint<'a>> {
    let mut programs: HashMap<(&str, &str), BTreeSet<Option<&str>>> = HashMap::new();
    let mut services: HashMap<(&str, &str), BTreeSet<&str>> = HashMap::new();
    for r in registered {
        let route = (r.method.as_str(), r.route.as_str());
        programs.entry(route).or_default().insert(r.project);
        if r.project.is_none() && !r.is_in_test() {
            services.entry(route).or_default().insert(&r.serves().service);
        }
    }
    let asked = |r: &Registered| match r.project {
        Some(project) if programs[&(r.method.as_str(), r.route.as_str())].len() > 1 => {
            endpoint_id_in(project, &r.method, &r.route)
        }
        _ => endpoint_id(&r.method, &r.route),
    };
    let own = |r: &Registered| {
        let among = services.get(&(r.method.as_str(), r.route.as_str()));
        match among.is_some_and(|all| r.project.is_none() && all.len() > 1) {
            true => endpoint_id_in(&r.serves().service, &r.method, &r.route),
            false => asked(r),
        }
    };
    // What a test registers is a stand-in, so the program says first where an endpoint is.
    let (in_tests, in_programs): (Vec<_>, Vec<_>) = registered.iter().partition(|r| r.is_in_test());
    for r in in_programs.into_iter().chain(in_tests) {
        let (method, route, f, id) = (&r.method, &r.route, r.fact, own(r));
        let mut node = NodeRec::bare(&id, NodeLabel::ApiEndpoint, &format!("{method} {route}"), route, method);
        // The lines are those of the registration, also when the handler
        // is in another file.
        node.file_path = evidence(r.registers, f).file.to_string();
        node.service = r.serves().service.clone();
        node.start_line = f.line;
        node.end_line = f.end_line.max(f.line);
        out.add_node(node);
        out.add_edge(edge(
            &r.handler.id,
            &id,
            EdgeType::ExposesApi,
            r.prov,
            evidence(r.registers, f),
        ));
    }
    let mut endpoints: BTreeMap<String, Endpoint<'a>> = BTreeMap::new();
    for r in registered {
        let endpoint = endpoints.entry(asked(r));
        let endpoint = endpoint.or_insert_with(|| Endpoint::new(own(r), r, &r.route));
        endpoint.is_served(r, projects);
    }
    // A client can also write what it may leave out, and means the same endpoint.
    for r in registered {
        let Some(whole) = &r.whole else { continue };
        let endpoint = endpoints.entry(endpoint_id(&r.method, whole));
        let endpoint = endpoint.or_insert_with(|| Endpoint::new(own(r), r, whole));
        endpoint.is_served(r, projects);
    }
    endpoints.into_values().collect()
}

/// Where a request goes.
enum Goes<'e, 'a> {
    To(&'e Endpoint<'a>),
    /// Several can be meant, and this is what is asked of them: the method and the route.
    Open(String, String),
    Nowhere,
}

/// `api_call`: an edge to the endpoint that a request goes to. The request is taken as the
/// call and what it is made of say it, and where that leads to nothing as the call alone
/// says it.
fn api_call<'a>(
    owner: &'a SymbolRec,
    f: &'a FactSite,
    requests: &Requests<'_, 'a>,
    endpoints: &[Endpoint],
    projects: &Projects,
    out: &mut Output,
) {
    let mut asked = requests.asked(owner, f).peekable();
    let is_one = asked.peek().is_some();
    for wanted in asked {
        match goes(owner, f, &wanted, endpoints, projects) {
            Goes::Nowhere => {}
            Goes::To(only) => {
                let call = edge(&owner.id, &only.id, EdgeType::CallsApi, wanted.prov, evidence(owner, f));
                return out.add_edge(call);
            }
            Goes::Open(method, route) => {
                let name = format!("{method} {route}");
                let id = format!("unresolved:{name}");
                let node = NodeRec::bare(&id, NodeLabel::ApiEndpoint, &name, &route, kind::UNRESOLVED);
                out.add_node(node);
                let ev = evidence(owner, f);
                return out.add_edge(edge(&owner.id, &id, EdgeType::CallsApi, Prov::UNRESOLVED, ev));
            }
        }
    }
    if is_one {
        out.stats.add(EdgeType::CallsApi, EXTERNAL);
    }
}

/// A URL path that fits an exposed route is a name match, not proof, so the edge is
/// inferred even when the URL is a literal. Several fitting routes, or one route that
/// several services expose, are several candidates: an unresolved edge to a placeholder
/// endpoint.
///
/// A path without a host goes to the program that sent the page: the one the
/// request is written in, when that has a fitting route. A host of the internet is
/// seldom this program (`https://api.example.com/v1/models` and a proxy with the same
/// path), and nothing says when it is: such a request stays open, and a route for all
/// the rest of a path (`/api/{...}`) does not count for it at all.
///
/// What a test registers is nothing that the program calls.
fn goes<'e, 'a>(
    owner: &SymbolRec,
    f: &FactSite,
    wanted: &Wanted,
    endpoints: &'e [Endpoint<'a>],
    projects: &Projects<'a>,
) -> Goes<'e, 'a> {
    let method = http_method(&wanted.method);
    let mut route = normalize_route(&wanted.address);
    let front = Front::of(&wanted.address);
    let own = projects.program(evidence(owner, f).file);
    let app = own.filter(|folder| projects.is_app(folder));
    let services = |e: &Endpoint| match owner.is_test {
        true => e.services.union(&e.in_tests).count(),
        false => e.services.len(),
    };
    let is_own = |e: &&Endpoint| own.is_some() && e.programs.contains(&own);
    let fits = |route: &str| -> Vec<&'e Endpoint<'a>> {
        let fitting = endpoints
            .iter()
            .filter(|e| methods_agree(&e.method, &method) && routes_match(&e.route, route));
        fitting
            .filter(|e| front != Front::Public || !has_rest(&e.route))
            .filter(|e| owner.is_test || !e.services.is_empty())
            .collect()
    };
    let mut fitting = fits(&route);
    let mut is_open = front == Front::Public;
    let is_base = matches!((front, app), (Front::Hole(hole), Some(app)) if projects.is_base_path(app, hole));
    if let (Front::Hole(_), Some(app)) = (front, app) {
        // `${basePath}/api/cars` asks for `/staff/api/cars`.
        let behind = normalize_route(&format!("{}{route}", projects.base_path(app)));
        let here: Vec<&Endpoint> = fits(&behind).into_iter().filter(is_own).collect();
        if behind != route && !here.is_empty() {
            // Any other hole can be the address of another program too.
            is_open = !is_base && !fitting.is_empty();
            if !is_open {
                (fitting, route) = (here, behind);
            }
        }
    }
    if front == Front::Nothing || is_base {
        if fitting.iter().any(is_own) {
            fitting.retain(is_own);
        } else if app.is_some() {
            // The program has no such route. One of another program that goes by folders
            // is at another address, unless the path begins with the base path of that.
            let has_no_base = |p: &Option<&str>| p.is_none_or(|p| projects.base_path(p).is_empty());
            let is_apart = |e: &&Endpoint| e.is_by_folder && e.programs.iter().all(has_no_base);
            is_open = fitting.iter().all(is_apart);
            if !is_open {
                fitting.retain(|e| !is_apart(e));
            }
        }
    }
    closest(&mut fitting, &method, &route, projects);
    match fitting.as_slice() {
        [] => Goes::Nowhere,
        [only] if services(only) < 2 && !is_open => Goes::To(only),
        _ => Goes::Open(method, route),
    }
}

/// Of several endpoints that fit a request, the ones that it can go to.
fn closest(fitting: &mut Vec<&Endpoint>, method: &str, route: &str, projects: &Projects) {
    // SvelteKit asks `fallback` only for a method that has no function of its own.
    let of_method = fitting.iter().filter(|e| e.is_by_folder && e.method == method);
    let of_method: Vec<(&str, &BTreeSet<Option<&str>>)> = of_method.map(|e| (e.route.as_str(), &e.programs)).collect();
    fitting.retain(|e| {
        let is_passed_over = e.is_by_folder && e.method == ANY && method != ANY;
        !(is_passed_over && of_method.contains(&(e.route.as_str(), &e.programs)))
    });
    // The same path written out beats one that only fits through a parameter.
    if fitting.iter().any(|e| e.route == route) {
        fitting.retain(|e| e.route == route);
    } else if fitting.len() > 1 && !fitting.iter().any(|e| is_open_at_a_hole(&e.route, route)) {
        // A route that names the path beats one for all the rest, also that of another
        // program.
        if fitting.iter().any(|e| !has_rest(&e.route)) {
            fitting.retain(|e| !has_rest(&e.route));
        }
        // Where folders make the routes, the closest one is asked.
        let programs: BTreeSet<Option<&str>> = fitting.iter().flat_map(|e| e.programs.iter().copied()).collect();
        if programs.len() == 1 && programs.iter().flatten().any(|p| projects.is_app(p)) {
            fitting.sort_by(|a, b| closer(&a.route, &b.route));
            let first = fitting[0].route.clone();
            fitting.retain(|e| e.route == first);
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
    if f.detail == described::COUNTS || f.detail == described::SURE {
        let service = resolver.ix.file(ev.file).map_or(owner.service.as_str(), |f| &f.service);
        let meant = tables.meant(&f.key, service, ev.file);
        let is_sure = f.detail == described::SURE;
        if !meant.is_described() && !is_sure {
            return out.stats.add(edge_type, EXTERNAL);
        }
        let found = match is_sure && meant.is_described() {
            true => written,
            false => Prov::INFERRED_BARE,
        };
        return tables.touch(&owner.id, &meant, edge_type, found, ev, out);
    }
    if [fact::BY_CLIENT, described::BY_CLIENT, described::IF_CLIENT].contains(&f.detail.as_str()) {
        return through_client(targets, tables, models, owner, f, edge_type, out);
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
        // Only a name that is not written as that of a table can be a property.
        let property = match f.literal {
            true => Named::Nothing,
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
            // The import surely leads to a table, and the call is written like one on it.
            let is_shown = f.detail == fact::BY_SHAPE && prov.method == method::STATIC;
            let written = if is_shown { Prov::LITERAL } else { written };
            for of in found {
                let prov = prov.weaker(written).weaker(Prov::written(of.is_sure()));
                tables.touch(&owner.id, &of.table, edge_type, prov, ev, out);
            }
        }
        Named::Several => out.stats.add(edge_type, AMBIGUOUS),
        Named::Nothing => out.stats.add(edge_type, EXTERNAL),
    }
}

/// `db_read`, `db_write` through a client of Prisma (`db.orderItem.create(...)`): the
/// table of the model in the schema that is nearest to where the client is made. A name
/// that no schema has is that of a table when the client is one of Prisma for sure, or is
/// called like one. What is only called like a database can be that of another library.
fn through_client<'a>(
    targets: &Targets<'_, 'a>,
    tables: &'a Tables<'a>,
    models: &ModelClasses<'a>,
    owner: &'a SymbolRec,
    f: &'a FactSite,
    edge_type: EdgeType,
    out: &mut Output,
) {
    let (ix, imports, ev) = (targets.resolver.ix, targets.resolver.imports, evidence(owner, f));
    let made = match f.literal {
        true => Some((ev.file, Prov::LITERAL)),
        false => models.clients.made_in(ix, imports, ev.file, &f.target),
    };
    if made.is_none() && f.detail == described::IF_CLIENT {
        return;
    }
    let (file, prov) = made.unwrap_or((ev.file, Prov::INFERRED_RECEIVER));
    let is_any_database = made.is_none() && f.detail != fact::BY_CLIENT;
    // `const db = new Dexie("shop")`
    let is_of_library = || !f.target.is_empty() && imports.is_of_library(ev.file, f.target.trim_end_matches("()"));
    let found = models
        .of_client(ix, file, &f.key)
        .filter(|_| !is_any_database || !is_of_library());
    if let Some((found, is_only)) = found {
        for of in found {
            let prov = prov.weaker(Prov::written(is_only && of.is_sure()));
            tables.touch(&owner.id, &of.table, edge_type, prov, ev, out);
        }
        return;
    }
    if is_any_database {
        return out.stats.add(edge_type, EXTERNAL);
    }
    let service = ix.file(ev.file).map_or(owner.service.as_str(), |f| &f.service);
    let meant = tables.meant(&f.key, service, ev.file);
    tables.touch(&owner.id, &meant, edge_type, Prov::INFERRED_BARE, ev, out);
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

/// `queue_publish`, `queue_consume`: a Queue node with this name and one edge.
fn queue(owner: &SymbolRec, f: &FactSite, (name, prov): (&str, Prov), edge_type: EdgeType, out: &mut Output) {
    let id = queue_id(name);
    let queue_kind = if f.detail.is_empty() {
        "queue"
    } else {
        f.detail.as_str()
    };
    out.add_node(NodeRec::bare(&id, NodeLabel::Queue, name, name, queue_kind));
    out.add_edge(edge(&owner.id, &id, edge_type, prov, evidence(owner, f)));
}

/// `inherits`, `implements`, `reference`: the written name is looked up like a
/// call, against classes and interfaces (any symbol for a reference).
fn named<'a>(resolver: &Resolver<'_, 'a>, owner: &'a SymbolRec, f: &FactSite, edge_type: EdgeType, out: &mut Output) {
    let Some((prefix, name)) = written_name(&f.key) else {
        return;
    };
    let file = file_of(owner, f);
    let at = At {
        user: &owner.id,
        file,
        line: f.line,
    };
    let is_script = resolver.ix.lang(file) == Lang::Script;
    let is_python = resolver.ix.lang(file) == Lang::Python;
    let is_rust = resolver.ix.lang_name(file) == lang::RUST;
    // `class Runner implements Handler`, where `type Handler = { run(): void }`. What a class
    // extends is a value, and no type is one.
    let can_be_type = is_script && (edge_type == EdgeType::Implements || owner.kind == kind::INTERFACE);
    let (near, wide) = match edge_type {
        EdgeType::References if is_script => (Want::Value, Want::Any),
        EdgeType::References => (Want::Nameable, Want::Any),
        _ if can_be_type => (Want::BaseOrType, Want::Base),
        _ if is_rust => (Want::Trait, Want::Trait),
        _ => (Want::Base, Want::Base),
    };
    // The languages whose imports only say what types mean. A base that is none of
    // the repository must not become the class of it that has the same name.
    let of_package = edge_type != EdgeType::References
        && (resolver.types.knows_packages(file) || matches!(resolver.ix.lang_name(file), lang::CSHARP | lang::RUST));
    let hit = match prefix {
        _ if of_package => {
            // Rust: the whole path that the name is imported from.
            let written = if f.target.is_empty() { &f.key } else { &f.target };
            let end = written.find(['<', '[', '(']).unwrap_or(written.len());
            match resolver.types.named(owner, file, &written[..end]) {
                Meant::One(target, _) if is_rust && !near.admits(&target.kind) => None,
                Meant::One(target, true) if target.file_path == file => Some((target, Prov::SAME_FILE)),
                Meant::One(target, true) => Some((target, Prov::IMPORTED)),
                Meant::One(target, false) => Some((target, Prov::INFERRED_BARE)),
                Meant::Outside => return,
                Meant::Several(_) | Meant::Unclear => None,
            }
        }
        None => resolver.bare(at, name, near),
        Some("self" | "this" | "cls") => resolver.own_member(owner, name, wide).map(|s| (s, Prov::SAME_FILE)),
        Some(receiver) => resolver.on_receiver(at, receiver, name, near, wide).or_else(|| {
            // `open(Role.Admin)` hands over a part of `Role`.
            let is_whole = edge_type == EdgeType::References && (is_script || is_python);
            resolver.bare(at, first_of(receiver), near).filter(|_| is_whole)
        }),
    };
    let found = match hit {
        Some((target, prov)) => Found::Symbol(target, prov),
        None => resolver.anywhere(owner, at, (prefix.unwrap_or(""), name), wide, Prov::INFERRED_BARE),
    };
    match found {
        Found::Symbol(target, prov) => {
            let prov = prov.unless_literal(f.literal);
            // `class Orders : IOrders` does not say which of its bases is a class.
            let edge_type = match of_package && target.kind == kind::INTERFACE && owner.kind != kind::INTERFACE {
                true => EdgeType::Implements,
                false => edge_type,
            };
            let edge = edge(&owner.id, &target.id, edge_type, prov, evidence(owner, f));
            match edge_type {
                EdgeType::References => out.add_reference(edge, false),
                _ => out.add_edge(edge),
            }
        }
        // An ambiguous base is a dependency the graph must not lose. An ambiguous
        // reference is only a mention, and is not stored.
        Found::Ambiguous if edge_type != EdgeType::References => {
            out.add_unresolved_symbol(&owner.id, name, edge_type, evidence(owner, f));
        }
        Found::Ambiguous | Found::External | Found::Dropped => {}
    }
}

/// `reference` to a type that is written for something. What the file says decides: the
/// type is in it, or an import, a package or a namespace leads to it. One that is only
/// called so is none, and a class says nothing with its own name in its own members.
/// `implements` of an object (`const stripe: Provider = { charge() {} }`) is told the same way.
fn type_use<'a>(resolver: &Resolver<'_, 'a>, owner: &'a SymbolRec, f: &FactSite, out: &mut Output) {
    let end = f.key.find(['<', '[', '(']).unwrap_or(f.key.len());
    let written = f.key[..end].trim();
    let file = file_of(owner, f);
    let first = first_of(written);
    let is_imported = || resolver.imports.binds(file, first) || resolver.types.imports_by_name(file, first);
    let (target, prov) = match resolver.types.without_alias(owner, file, written) {
        Meant::One(target, true) if target.file_path == file => (target, Prov::SAME_FILE),
        Meant::One(target, true) => (target, Prov::IMPORTED),
        // The import is there, and which file it means is a guess.
        Meant::One(target, false) if is_imported() => (target, Prov::INFERRED_BARE),
        _ => return,
    };
    if is_inside(owner, target) {
        return;
    }
    let prov = prov.unless_literal(f.literal);
    let is_base = || {
        let lang = resolver.ix.lang_name(&target.file_path);
        Want::Base.admits(&target.kind) || shape_of(target, lang).is_some()
    };
    if f.kind == fact::IMPLEMENTS && is_base() {
        out.add_edge(edge(
            &owner.id,
            &target.id,
            EdgeType::Implements,
            prov,
            evidence(owner, f),
        ));
        return;
    }
    let edge = edge(&owner.id, &target.id, EdgeType::References, prov, evidence(owner, f));
    out.add_reference(edge, true);
}

/// `reference` to a value that is read. The file says what it is: `Role.Admin` is a
/// function of the module `Role` or a member with a symbol, and else it is a part of
/// `Role`. A name that the file neither defines nor imports is nothing.
fn value_use<'a>(resolver: &Resolver<'_, 'a>, owner: &'a SymbolRec, f: &FactSite, out: &mut Output) {
    let at = At {
        user: &owner.id,
        file: file_of(owner, f),
        line: f.line,
    };
    let of_member = f
        .key
        .rsplit_once('.')
        .and_then(|(receiver, name)| resolver.on_receiver(at, receiver, name, Want::Value, Want::Any));
    let Some((target, prov)) = of_member.or_else(|| resolver.bare(at, first_of(&f.key), Want::Value)) else {
        return;
    };
    // `return { add }`: a function that is written in it, and not used from elsewhere.
    // What a Python file does at its top is no function: `WRITERS = {"csv": to_csv}`.
    let is_file = owner.kind == kind::MODULE && resolver.ix.lang(at.file) == Lang::Python;
    if is_inside(owner, target) || (is_inside(target, owner) && !is_file) {
        return;
    }
    let prov = prov.unless_literal(f.literal);
    let edge = edge(&owner.id, &target.id, EdgeType::References, prov, evidence(owner, f));
    out.add_reference(edge, false);
}

/// `reference` to the function that a variable holds: `onClick={clear}`.
fn held_use<'a>(typed: &Typed<'_, 'a>, owner: &'a SymbolRec, f: &FactSite, out: &mut Output) {
    let at = At {
        user: &owner.id,
        file: file_of(owner, f),
        line: f.line,
    };
    if let Member::Is(target, prov, _) = typed.at_place(owner, at, &f.key) {
        if owner.id != target.id && !is_inside(owner, target) {
            let edge = edge(&owner.id, &target.id, EdgeType::References, prov, evidence(owner, f));
            out.add_reference(edge, false);
        }
    }
}

/// `reference` to what another file exports, by its name there: `default`, and
/// `actions.create` for a function in an object. When that is not known, it is the object.
fn export_use<'a>(typed: &Typed<'_, 'a>, owner: &'a SymbolRec, f: &FactSite, out: &mut Output) {
    let (ix, imports) = (typed.resolver.ix, typed.resolver.imports);
    let Some(module) = imports.unnamed(file_of(owner, f), &f.target) else {
        return;
    };
    let file = module.file.path.as_str();
    let (name, part) = f.key.split_once('.').unwrap_or((&f.key, ""));
    let of_object = typed.exported_in(file, name, part).filter(|_| !part.is_empty());
    let exported = of_object.or_else(|| imports.exported(ix, file, name, name, Want::Nameable));
    if let Some((target, prov)) = exported.filter(|(target, _)| target.id != owner.id) {
        let prov = prov.weaker(module.prov).unless_literal(f.literal);
        let edge = edge(&owner.id, &target.id, EdgeType::References, prov, evidence(owner, f));
        out.add_reference(edge, false);
    }
}

fn file_of<'f>(owner: &'f SymbolRec, f: &'f FactSite) -> &'f str {
    match f.file_path.as_str() {
        "" => &owner.file_path,
        file => file,
    }
}

/// `util` of `util.slug`, `models` of `models::Order`.
fn first_of(written: &str) -> &str {
    written.split(['.', ':']).next().unwrap_or(written)
}

/// Whether `owner` is a member of `outer`, or is defined in one.
pub(crate) fn is_inside(owner: &SymbolRec, outer: &SymbolRec) -> bool {
    let rest = owner.qualified_name.strip_prefix(outer.qualified_name.as_str());
    owner.file_path == outer.file_path && rest.is_some_and(|rest| rest.starts_with('.'))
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
