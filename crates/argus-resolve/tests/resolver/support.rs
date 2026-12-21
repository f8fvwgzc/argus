//! Hand-built resolver inputs and the checks every scenario must pass.

use argus_core::schema::{KeyKind, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{
    fact, file_id, kind, normalize_route, queue_id, service_id, stable_id, symbol_id, table_id, table_id_in, CallSite,
    EdgeRec, EdgeType, FactSite, FileRec, ImportSite, NodeLabel, NodeRec, ResolveInput, Resolved, SymbolRec,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Builds a `ResolveInput` the way the indexer would describe a repository.
#[derive(Default)]
pub struct Repo {
    pub input: ResolveInput,
    seq: i64,
}

fn lang_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "py" => "python",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        // A few of the languages read through a grammar and a tags query.
        "go" => "go",
        "rs" => "rust",
        "rb" => "ruby",
        "java" => "java",
        "kt" => "kotlin",
        "cs" => "csharp",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "cu" | "cuh" => "cuda",
        "m" => "objc",
        "ex" => "elixir",
        _ => "",
    }
}

/// Qualified name of a file's module symbol, as `docs/ARCHITECTURE.md` defines it.
fn module_name(path: &str) -> String {
    let stem = match path.rsplit_once('.') {
        Some((stem, _)) => stem,
        None => path,
    };
    let stem = stem.trim_end_matches("/__init__").trim_end_matches("/index");
    stem.replace('/', ".")
}

impl Repo {
    pub fn new() -> Repo {
        Repo::default()
    }

    fn next(&mut self) -> i64 {
        self.seq += 1;
        self.seq
    }

    fn add_file(&mut self, path: &str, service: &str, is_test: bool) -> String {
        self.input.files.push(FileRec {
            id: file_id(path),
            path: path.to_string(),
            service: service.to_string(),
            lang: lang_of(path).to_string(),
            content_hash: String::new(),
        });
        let module = module_name(path);
        let id = symbol_id(path, &module, kind::MODULE);
        self.input.symbols.push(SymbolRec {
            id: id.clone(),
            name: module.rsplit('.').next().unwrap_or(&module).to_string(),
            qualified_name: module,
            kind: kind::MODULE.to_string(),
            file_path: path.to_string(),
            service: service.to_string(),
            start_line: 1,
            end_line: 100,
            is_test,
            ..SymbolRec::default()
        });
        id
    }

    /// Adds a file and its module symbol. Returns the module symbol's id.
    pub fn file(&mut self, path: &str, service: &str) -> String {
        self.add_file(path, service, false)
    }

    /// A test file: every symbol defined in it is a test symbol.
    pub fn test_file(&mut self, path: &str, service: &str) -> String {
        self.add_file(path, service, true)
    }

    /// Adds a symbol to a file that was added before. `scoped` is its path inside
    /// the module, for example `TaskService.create_task`.
    pub fn def(&mut self, path: &str, scoped: &str, kind: &str) -> String {
        let module = self
            .input
            .symbols
            .iter()
            .find(|s| s.file_path == path && s.kind == kind::MODULE)
            .unwrap_or_else(|| panic!("add the file {path} first"))
            .clone();
        let qualified_name = format!("{}.{scoped}", module.qualified_name);
        let id = symbol_id(path, &qualified_name, kind);
        let line = self.next() * 10;
        self.input.symbols.push(SymbolRec {
            id: id.clone(),
            name: scoped.rsplit('.').next().unwrap_or(scoped).to_string(),
            qualified_name,
            kind: kind.to_string(),
            file_path: path.to_string(),
            service: module.service.clone(),
            start_line: line,
            end_line: line + 5,
            is_test: module.is_test,
            ..SymbolRec::default()
        });
        id
    }

    pub fn function(&mut self, path: &str, name: &str) -> String {
        self.def(path, name, kind::FUNCTION)
    }

    pub fn class(&mut self, path: &str, name: &str) -> String {
        self.def(path, name, kind::CLASS)
    }

    pub fn method(&mut self, path: &str, class: &str, name: &str) -> String {
        self.def(path, &format!("{class}.{name}"), kind::METHOD)
    }

    /// A call `receiver.name()` (or `name()` when the receiver is empty) inside `caller`.
    pub fn call(&mut self, caller: &str, receiver: &str, name: &str, line: i64) {
        let file_path = self
            .input
            .symbols
            .iter()
            .find(|s| s.id == caller)
            .map(|s| s.file_path.clone())
            .unwrap_or_default();
        let seq = self.next().to_string();
        self.input.calls.push(CallSite {
            id: stable_id(&["call", caller, name, &seq]),
            caller_id: caller.to_string(),
            file_path,
            name: name.to_string(),
            receiver: receiver.to_string(),
            line,
        });
    }

    pub fn import(&mut self, path: &str, module: &str, name: &str, alias: &str) {
        self.input.imports.push(ImportSite {
            id: stable_id(&["import", path, module, name, alias]),
            file_path: path.to_string(),
            module: module.to_string(),
            name: name.to_string(),
            alias: alias.to_string(),
        });
    }

    pub fn fact(&mut self, symbol: &str, kind: &str, key: &str, detail: &str, line: i64, literal: bool) {
        let file_path = self
            .input
            .symbols
            .iter()
            .find(|s| s.id == symbol)
            .map(|s| s.file_path.clone())
            .unwrap_or_default();
        self.fact_in(&file_path, symbol, kind, key, detail, line, literal);
    }

    /// A fact written in `path` whose symbol id need not be a symbol of the input.
    #[allow(clippy::too_many_arguments)]
    pub fn fact_in(&mut self, path: &str, symbol: &str, kind: &str, key: &str, detail: &str, line: i64, literal: bool) {
        let seq = self.next().to_string();
        self.input.facts.push(FactSite {
            id: stable_id(&["fact", symbol, kind, key, &seq]),
            symbol_id: symbol.to_string(),
            file_path: path.to_string(),
            kind: kind.to_string(),
            key: key.to_string(),
            detail: detail.to_string(),
            line,
            end_line: line,
            literal,
            target: String::new(),
        });
    }

    /// Names the symbol the fact added last is about, as it is written.
    pub fn target(&mut self, written: &str) {
        self.input.facts.last_mut().expect("add a fact first").target = written.to_string();
    }

    /// A route that `by` registers for a handler it names.
    pub fn route_to(&mut self, by: &str, route: &str, handler: &str, line: i64) {
        self.fact(by, fact::API_EXPOSE, route, "GET", line, true);
        self.target(handler);
    }

    /// `by` puts the routes of `router` under a prefix.
    pub fn mount(&mut self, by: &str, prefix: &str, router: &str, line: i64) {
        self.fact(by, fact::API_MOUNT, prefix, "", line, true);
        self.target(router);
    }

    /// What the router in a variable of `module` is for other files: its prefix,
    /// and the variable that they mount.
    pub fn router(&mut self, module: &str, variable: &str, prefix: &str, on: &str) {
        self.fact(module, fact::API_ROUTER, variable, prefix, 1, true);
        self.target(on);
    }

    /// Reads the table of a model class that is named as `class`.
    pub fn reads(&mut self, by: &str, class: &str, line: i64) {
        self.fact(by, fact::DB_READ, "", "", line, true);
        self.target(class);
    }

    /// What a statement or a class in a file says about a database, after
    /// everything that was said before.
    pub fn says(&mut self, path: &str, source: SchemaSource, certain: bool, op: SchemaOp) -> &mut SchemaSite {
        let seq = self.next();
        self.input.schema.push(SchemaSite {
            id: stable_id(&["schema", path, &seq.to_string()]),
            symbol_id: String::new(),
            file_path: path.to_string(),
            line: seq,
            end_line: seq,
            seq,
            source,
            certain,
            step: String::new(),
            after: Vec::new(),
            op,
        });
        self.input.schema.last_mut().expect("just added")
    }

    /// `CREATE TABLE` in a migration.
    pub fn creates(&mut self, path: &str, table: &str) -> &mut SchemaSite {
        let def = TableDef {
            name: table.to_string(),
            ..TableDef::default()
        };
        self.says(path, SchemaSource::Migration, true, SchemaOp::CreateTable(def))
    }

    /// A class that stands for a table, as the schema reader describes it.
    pub fn table_class(&mut self, path: &str, class: &str, table: &str, certain: bool) {
        let def = TableDef {
            name: table.to_string(),
            type_name: class.to_string(),
            ..TableDef::default()
        };
        self.says(path, SchemaSource::Model, certain, SchemaOp::CreateTable(def));
    }

    /// Id of the module symbol of a file.
    pub fn id_of_module(&self, path: &str) -> String {
        let mut all = self.input.symbols.iter();
        let module = all.find(|s| s.file_path == path && s.kind == kind::MODULE);
        module.expect("add the file first").id.clone()
    }

    /// The symbol with this id, to change it.
    pub fn symbol(&mut self, id: &str) -> &mut SymbolRec {
        let mut all = self.input.symbols.iter_mut();
        all.find(|s| s.id == id).expect("a symbol")
    }

    /// Id of the symbol with this qualified name.
    pub fn id(&self, qualified_name: &str) -> String {
        let found: Vec<&SymbolRec> = self
            .input
            .symbols
            .iter()
            .filter(|s| s.qualified_name == qualified_name && s.kind != kind::MODULE)
            .collect();
        assert_eq!(found.len(), 1, "{qualified_name}: {} symbols", found.len());
        found[0].id.clone()
    }
}

// ---------------------------------------------------------------------------
// Running and reading results
// ---------------------------------------------------------------------------

/// Resolve, then check what must hold for every input: honest provenance, a
/// sorted and consistent output, and the same output whatever the input order.
pub fn run(repo: &Repo) -> Resolved {
    let res = argus_resolve::resolve(&repo.input);
    check(&repo.input, &res);
    assert_same(&res, &argus_resolve::resolve(&repo.input), "a second run");
    for seed in 1..=4 {
        assert_same(
            &res,
            &argus_resolve::resolve(&shuffled(&repo.input, seed)),
            "shuffled input",
        );
    }
    res
}

pub fn assert_same(a: &Resolved, b: &Resolved, what: &str) {
    assert_eq!(a.nodes, b.nodes, "nodes differ on {what}");
    assert_eq!(a.edges, b.edges, "edges differ on {what}");
    assert_eq!(a.stats, b.stats, "stats differ on {what}");
    assert_eq!(a.schema, b.schema, "the schema differs on {what}");
}

/// The same records in another order. A small generator keeps the tests free of
/// dependencies and the order reproducible.
pub fn shuffled(input: &ResolveInput, seed: u64) -> ResolveInput {
    let mut out = input.clone();
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    shuffle(&mut out.files, &mut state);
    shuffle(&mut out.symbols, &mut state);
    shuffle(&mut out.calls, &mut state);
    shuffle(&mut out.imports, &mut state);
    shuffle(&mut out.facts, &mut state);
    shuffle(&mut out.schema, &mut state);
    out
}

fn shuffle<T>(items: &mut [T], state: &mut u64) {
    for i in (1..items.len()).rev() {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let j = (*state >> 33) as usize % (i + 1);
        items.swap(i, j);
    }
}

pub fn edge<'r>(res: &'r Resolved, edge_type: EdgeType, from: &str, to: &str) -> Option<&'r EdgeRec> {
    res.edges
        .iter()
        .find(|e| e.edge_type == edge_type && e.from == from && e.to == to)
}

/// The edge must exist with exactly this provenance.
pub fn expect<'r>(
    res: &'r Resolved,
    edge_type: EdgeType,
    from: &str,
    to: &str,
    method: &str,
    confidence: f64,
) -> &'r EdgeRec {
    let e = edge(res, edge_type, from, to)
        .unwrap_or_else(|| panic!("no {edge_type} edge {from} -> {to}; edges: {:#?}", res.edges));
    assert_eq!(
        (e.method.as_str(), e.confidence),
        (method, confidence),
        "{edge_type} {from} -> {to}"
    );
    e
}

pub fn edges_from<'r>(res: &'r Resolved, edge_type: EdgeType, from: &str) -> Vec<&'r EdgeRec> {
    res.edges
        .iter()
        .filter(|e| e.edge_type == edge_type && e.from == from)
        .collect()
}

pub fn node<'r>(res: &'r Resolved, label: NodeLabel, id: &str) -> &'r NodeRec {
    res.nodes
        .iter()
        .find(|n| n.label == label && n.id == id)
        .unwrap_or_else(|| panic!("no {label:?} node {id}; nodes: {:#?}", res.nodes))
}

/// Id of the only table of this name.
pub fn table_called(res: &Resolved, name: &str) -> String {
    let called = |n: &&NodeRec| n.label == NodeLabel::DbTable && n.name == name;
    let found: Vec<&NodeRec> = res.nodes.iter().filter(called).collect();
    assert_eq!(found.len(), 1, "tables called {name}: {found:#?}");
    found[0].id.clone()
}

// ---------------------------------------------------------------------------
// Which tables a name means
// ---------------------------------------------------------------------------

/// What a name of a table in a file stands for, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Meaning {
    pub ids: BTreeSet<String>,
    /// Nothing about it is a guess.
    pub is_sure: bool,
    /// Every one of them is of the service of the file.
    pub is_of_service: bool,
    /// They are of a folder that is only the database of the services.
    pub is_shared: bool,
    pub why: &'static str,
}

fn plain_name(name: &str) -> String {
    let name = name.replace(['"', '`', '\'', '[', ']'], "").trim().to_lowercase();
    match name.split('.').collect::<Vec<_>>().as_slice() {
        [.., "public" | "dbo" | "main", table] => table.to_string(),
        _ => name,
    }
}

fn last_part(name: &str) -> &str {
    name.split('.').next_back().unwrap_or("")
}

/// How much of the way to two files is the same: the folders from the root on,
/// and more than any number of folders when it is one file.
fn shared_way(a: &str, b: &str) -> usize {
    if a == b {
        return usize::MAX;
    }
    let folders = |path: &str| -> Vec<String> {
        let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
        parts.pop();
        parts
    };
    let (a, b) = (folders(a), folders(b));
    a.iter().zip(&b).take_while(|(a, b)| a == b).count()
}

/// The service of the file at `path`.
fn service_of<'i>(input: &'i ResolveInput, path: &str) -> &'i str {
    let file = input.files.iter().find(|f| f.path == path);
    file.map_or("", |f| f.service.as_str())
}

/// Whether a service is no more than the database of the others: all it does is
/// describe one. Names of folders that hold tests are left to the tests of this
/// rule.
fn is_only_a_database(input: &ResolveInput, service: &str) -> bool {
    let folder = |path: &str| {
        path.rsplit_once('/')
            .map_or(String::new(), |(folder, _)| folder.to_string())
    };
    let of_service = |path: &str| service_of(input, path) == service;
    let sites = input.schema.iter().filter(|s| s.source != SchemaSource::Model);
    let described: Vec<&str> = sites.map(|s| s.file_path.as_str()).filter(|p| of_service(p)).collect();
    let is_above = |path: &str| {
        let here = folder(path);
        described
            .iter()
            .any(|d| here.is_empty() || folder(d) == here || d.starts_with(&format!("{here}/")))
    };
    let runs_them = |path: &str| {
        let ending = |path: &str| path.rsplit('.').next().map(str::to_string);
        path.ends_with("/env.py") && is_above(path)
            || described
                .iter()
                .any(|d| folder(d) == folder(path) && ending(d) == ending(path))
    };
    let is_step = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or("");
        described.contains(&path) && name.starts_with(|c: char| c.is_ascii_digit())
    };
    let works = |path: &str| {
        let kinds = [
            fact::DB_READ,
            fact::DB_WRITE,
            fact::TABLE_MODEL,
            fact::API_EXPOSE,
            fact::API_MOUNT,
            fact::API_DOCUMENTED,
            fact::QUEUE_PUBLISH,
            fact::QUEUE_CONSUME,
        ];
        let mut facts = input.facts.iter();
        facts.any(|f| f.file_path == path && kinds.contains(&f.kind.as_str()) && f.detail != fact::GIVEN)
    };
    let has_code = |path: &str| {
        let mut symbols = input.symbols.iter();
        symbols.any(|s| s.file_path == path && ![kind::MODULE, kind::ENUM].contains(&s.kind.as_str()))
    };
    let is_test = |path: &str| path.split('/').any(|part| part == "tests") || path.contains(".test.");
    let mut files = input.files.iter().map(|f| f.path.as_str()).filter(|p| of_service(p));
    !described.is_empty()
        && input.files.iter().any(|f| f.service != service)
        && files.all(|path| {
            let is_seed = is_above(path) && path.rsplit('/').next().is_some_and(|name| name.starts_with("seed"));
            is_test(path) || is_step(path) || is_seed || !works(path) && (runs_them(path) || !has_code(path))
        })
}

/// The tables `name` means in the file at `path`, worked out by looking at every
/// table of every database.
pub fn tables_named(input: &ResolveInput, res: &Resolved, name: &str, path: &str) -> Meaning {
    let wanted = plain_name(name);
    let found = tables_by_name(input, res, name, &wanted, path);
    // A schema that no table is written in, and that no product keeps for itself.
    let schema = wanted.rsplit_once('.').map(|(before, _)| last_part(before).to_string());
    let is_free = |schema: &String| {
        let products = ["auth", "information_schema", "mysql", "performance_schema"];
        let more = ["pg_catalog", "storage", "sys", "temp"];
        let tables = res.schema.databases.iter().flat_map(|d| &d.tables);
        let mut written = tables.filter_map(|t| {
            let name = plain_name(&t.name);
            let (before, _) = name.rsplit_once('.')?;
            Some(last_part(before).to_string())
        });
        !products.contains(&schema.as_str()) && !more.contains(&schema.as_str()) && written.all(|w| w != *schema)
    };
    if found.why != "unknown" || !schema.as_ref().is_some_and(is_free) {
        return found;
    }
    let mut bare = res.clone();
    for database in &mut bare.schema.databases {
        database.tables.retain(|t| !t.name.contains('.'));
    }
    let guess = tables_by_name(input, &bare, name, last_part(&wanted), path);
    match guess.why {
        "unknown" => found,
        "too many" => guess,
        _ => Meaning {
            is_sure: false,
            why: "in the schema that is not written",
            ..guess
        },
    }
}

fn tables_by_name(input: &ResolveInput, res: &Resolved, name: &str, wanted: &str, path: &str) -> Meaning {
    let service = service_of(input, path);
    // (id, its service, folders it shares with the file, whether it is sure)
    let mut candidates: Vec<(String, &str, usize, bool)> = Vec::new();
    let mut is_unclear = false;
    for database in &res.schema.databases {
        let exact = database.tables.iter().filter(|t| plain_name(&t.name) == wanted);
        let of_last = || {
            let same = database
                .tables
                .iter()
                .filter(|t| last_part(&plain_name(&t.name)) == wanted);
            same.collect::<Vec<_>>()
        };
        let (found, is_exact) = match exact.collect::<Vec<_>>().as_slice() {
            [] => (of_last(), false),
            exact => (exact.to_vec(), true),
        };
        is_unclear |= found.len() > 1;
        let [table] = found.as_slice() else { continue };
        let of_file = service_of(input, &table.place.file);
        // The migrations of another service make the tables of its classes.
        let mut classes = database.tables.iter().flat_map(|t| &t.models);
        let is_joined = classes.any(|class| service_of(input, &class.file) == service);
        candidates.push((
            table_id_in(&database.id(), &table.name),
            match is_joined && !is_only_a_database(input, of_file) {
                true => service,
                false => of_file,
            },
            shared_way(path, &table.place.file),
            table.certain && is_exact,
        ));
    }
    let is_of_service = candidates.iter().any(|c| c.1 == service);
    let is_shared = |c: &(String, &str, usize, bool)| is_only_a_database(input, c.1);
    let is_elsewhere = !is_of_service && !candidates.iter().any(is_shared);
    if is_of_service {
        candidates.retain(|c| c.1 == service);
    } else if !is_elsewhere {
        candidates.retain(is_shared);
    }
    let is_only = candidates.len() == 1;
    let nearest = candidates.iter().map(|c| c.2).max();
    candidates.retain(|c| Some(c.2) == nearest);
    if candidates.is_empty() || candidates.len() > 16 {
        return Meaning {
            ids: BTreeSet::from([table_id(match plain_name(name).contains('.') {
                true => name,
                false => last_part(name),
            })]),
            is_sure: candidates.is_empty() && !is_unclear,
            is_of_service: false,
            is_shared: false,
            why: match (candidates.is_empty(), is_unclear) {
                (false, _) => "too many",
                (true, true) => "in several schemas",
                (true, false) => "unknown",
            },
        };
    }
    Meaning {
        is_sure: is_only && candidates[0].3 && !is_elsewhere,
        is_of_service,
        is_shared: !is_of_service && !is_elsewhere,
        why: match (is_only, candidates.len()) {
            (true, _) if is_elsewhere => "the only one, of another service",
            (true, _) if candidates[0].3 && !is_of_service => "the only one, shared",
            (true, _) if candidates[0].3 => "the only one",
            (true, _) => "the only one, not certain",
            (false, 1) => "the nearest",
            _ => "equally near",
        },
        ids: candidates.into_iter().map(|c| c.0).collect(),
    }
}

/// The edges the foreign keys give, with whether each is static.
pub fn keys_between_tables(input: &ResolveInput, res: &Resolved) -> BTreeMap<(String, String), bool> {
    let mut found = BTreeMap::new();
    for database in &res.schema.databases {
        for table in &database.tables {
            let from = table_id_in(&database.id(), &table.name);
            for key in table.keys.iter().filter(|k| k.kind == KeyKind::Foreign) {
                let Some(to) = key.to.as_ref().filter(|to| !to.by_type) else {
                    continue;
                };
                let wanted = plain_name(&to.table);
                let named = |of: &dyn Fn(&str) -> bool| {
                    let tables = database.tables.iter().filter(|t| of(&plain_name(&t.name)));
                    tables.collect::<Vec<_>>()
                };
                let (exact, loose) = (named(&|n| n == wanted), named(&|n| last_part(n) == wanted));
                let sure = table.certain && !key.guessed;
                let (ids, sure) = match (exact.as_slice(), loose.as_slice()) {
                    ([one], _) => (vec![table_id_in(&database.id(), &one.name)], sure && one.certain),
                    ([], [one]) => (vec![table_id_in(&database.id(), &one.name)], false),
                    _ => {
                        let file = if key.file.is_empty() {
                            &table.place.file
                        } else {
                            &key.file
                        };
                        let meaning = tables_named(input, res, &to.table, file);
                        // A class can be about a table the services share; a file of
                        // SQL is run in one database.
                        let is_class = table.models.iter().any(|m| m.file == table.place.file);
                        if !meaning.is_of_service && !(meaning.is_shared && is_class) {
                            continue;
                        }
                        let sure = sure && meaning.is_sure && meaning.is_of_service;
                        (meaning.ids.into_iter().collect(), sure)
                    }
                };
                for id in ids {
                    *found.entry((from.clone(), id)).or_insert(false) |= sure;
                }
            }
        }
    }
    found
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------

pub fn check(input: &ResolveInput, res: &Resolved) {
    assert_sorted_and_unique(res);
    assert_provenance(res);
    assert_static_is_justified(input, res);
    assert_ends_exist(input, res);
    assert_tables_are_nodes(input, res);
    assert_keys_are_edges(input, res);
    assert_stats_count_the_edges(res);
}

/// Each table of each database is a node that says where it is, and nothing
/// else claims to be one.
fn assert_tables_are_nodes(input: &ResolveInput, res: &Resolved) {
    let mut wanted: Vec<NodeRec> = Vec::new();
    for database in &res.schema.databases {
        for table in &database.tables {
            wanted.push(NodeRec {
                file_path: table.place.file.clone(),
                service: service_of(input, &table.place.file).to_string(),
                start_line: table.place.line,
                end_line: table.place.line,
                ..NodeRec::bare(
                    &table_id_in(&database.id(), &table.name),
                    NodeLabel::DbTable,
                    &table.name,
                    &table.name,
                    &database.id(),
                )
            });
        }
    }
    wanted.sort_by(|a, b| a.id.cmp(&b.id));
    let of_database = |n: &&NodeRec| n.label == NodeLabel::DbTable && !n.kind.is_empty();
    let found: Vec<NodeRec> = res.nodes.iter().filter(of_database).cloned().collect();
    assert_eq!(found, wanted, "the tables of the databases");
}

fn assert_keys_are_edges(input: &ResolveInput, res: &Resolved) {
    let keys = res.edges.iter().filter(|e| e.edge_type == EdgeType::RefersTo);
    let found: BTreeMap<(String, String), bool> = keys
        .map(|e| ((e.from.clone(), e.to.clone()), e.method == "static"))
        .collect();
    assert_eq!(
        found,
        keys_between_tables(input, res),
        "REFERS_TO and whether each is static"
    );
}

fn assert_sorted_and_unique(res: &Resolved) {
    for pair in res.nodes.windows(2) {
        assert!(
            (pair[0].label, &pair[0].id) < (pair[1].label, &pair[1].id),
            "nodes out of order: {pair:#?}"
        );
    }
    for pair in res.edges.windows(2) {
        let key = |e: &EdgeRec| (e.edge_type, e.from.clone(), e.to.clone());
        assert!(
            key(&pair[0]) < key(&pair[1]),
            "edges out of order or duplicated: {pair:#?}"
        );
    }
}

/// Every edge is in the confidence band of its method, has evidence, and an
/// unresolved edge points at a placeholder and nowhere else.
pub fn assert_provenance(res: &Resolved) {
    let placeholders: HashSet<&str> = res
        .nodes
        .iter()
        .filter(|n| n.kind == kind::UNRESOLVED)
        .map(|n| n.id.as_str())
        .collect();
    for e in &res.edges {
        // A category refers to the one above it, in its own table.
        assert!(e.from != e.to || e.edge_type == EdgeType::RefersTo, "self edge: {e:?}");
        assert!(!e.evidence_file.is_empty(), "no evidence file: {e:?}");
        assert!(e.start_line <= e.end_line, "line range: {e:?}");
        match e.method.as_str() {
            "static" => assert!((0.90..=0.95).contains(&e.confidence), "static band: {e:?}"),
            "inferred" => assert!((0.40..=0.60).contains(&e.confidence), "inferred band: {e:?}"),
            "unresolved" => assert_eq!(e.confidence, 0.0, "unresolved band: {e:?}"),
            other => panic!("unknown method {other}: {e:?}"),
        }
        assert_eq!(
            e.method == "unresolved",
            placeholders.contains(e.to.as_str()),
            "only unresolved edges point at placeholders: {e:?}"
        );
        assert!(
            !placeholders.contains(e.from.as_str()),
            "edge from a placeholder: {e:?}"
        );
    }
    for id in placeholders {
        assert!(id.starts_with("unresolved:"), "placeholder id {id}");
    }
}

/// The last part of a name as written: `Create` of `orders.Create`.
fn last_name(written: &str) -> &str {
    let mut parts = written.split(|c: char| !c.is_alphanumeric() && c != '_');
    parts.rfind(|p| !p.is_empty()).unwrap_or("")
}

/// The names that `written` in a file can stand for: its own, and the ones that
/// an import gives another name to, through files that hand it on. "default"
/// stands for a symbol of any name.
fn names_for<'i>(input: &'i ResolveInput, written: &'i str) -> HashSet<&'i str> {
    let mut names = HashSet::from([last_name(written)]);
    for _ in 0..4 {
        let more: Vec<&str> = input
            .imports
            .iter()
            .filter(|i| !i.name.is_empty() && names.contains(i.alias.as_str()))
            .map(|i| i.name.as_str())
            .collect();
        names.extend(more);
    }
    names
}

fn stands_for(input: &ResolveInput, written: &str, name: &str) -> bool {
    let names = names_for(input, written);
    !name.is_empty() && (names.contains(name) || names.contains("default"))
}

/// The tables a literal fact names without a doubt: the one it is written with,
/// or those of the classes that have the name it names.
fn tables_of(input: &ResolveInput, res: &Resolved, f: &FactSite) -> BTreeSet<String> {
    let sure = |name: &str, path: &str| {
        let meaning = tables_named(input, res, name, path);
        if meaning.is_sure {
            meaning.ids
        } else {
            BTreeSet::new()
        }
    };
    if !f.key.trim().is_empty() {
        let mut ids = sure(&f.key, &f.file_path);
        if f.kind != fact::TABLE_MODEL && !f.detail.is_empty() {
            // Sure only of a table that a database has.
            let described = res
                .nodes
                .iter()
                .filter(|n| n.label == NodeLabel::DbTable && !n.kind.is_empty());
            let described: BTreeSet<&str> = described.map(|n| n.id.as_str()).collect();
            ids.retain(|id| described.contains(id.as_str()));
        }
        return ids;
    }
    let name = |id: &str| {
        input
            .symbols
            .iter()
            .find(|s| s.id == id)
            .map_or("", |s| s.name.as_str())
    };
    let by_fact = input.facts.iter().filter(|m| {
        let class = match m.target.as_str() {
            "" => name(&m.symbol_id),
            written => last_name(written),
        };
        m.kind == fact::TABLE_MODEL && m.literal && stands_for(input, &f.target, class)
    });
    let by_class = input.schema.iter().filter_map(|s| match &s.op {
        SchemaOp::CreateTable(def) if s.certain && stands_for(input, &f.target, last_name(&def.type_name)) => {
            Some((def.name.as_str(), s.file_path.as_str()))
        }
        _ => None,
    });
    let named = by_fact.map(|m| (m.key.as_str(), m.file_path.as_str())).chain(by_class);
    let mut tables: BTreeSet<String> = named.flat_map(|(name, path)| sure(name, path)).collect();
    // A call on a repository: what that class does with the class it names.
    if f.detail == fact::BY_OBJECT {
        let said = input.facts.iter().filter(|m| m.kind == f.kind && m.literal);
        let of_it = said.filter(|m| m.detail != fact::BY_OBJECT && !m.target.is_empty());
        let of_it = of_it.filter(|m| stands_for(input, &f.target, name(&m.symbol_id)));
        tables.extend(of_it.flat_map(|m| tables_of(input, res, m)));
    }
    tables
}

/// True when `rest` is made of the prefixes of mounts and routers, all of them
/// written out when `literal` is asked for.
fn is_mounted_at(input: &ResolveInput, rest: &str, literal: bool) -> bool {
    let keys: Vec<String> = input
        .facts
        .iter()
        .filter(|f| f.literal || !literal)
        .filter_map(|f| match f.kind.as_str() {
            fact::API_MOUNT => Some(normalize_route(&f.key)),
            fact::API_ROUTER => Some(normalize_route(&f.detail)),
            _ => None,
        })
        .filter(|key| key != "/")
        .collect();
    let mut open = vec![rest];
    while let Some(rest) = open.pop() {
        if rest.is_empty() {
            return true;
        }
        open.extend(keys.iter().filter_map(|key| rest.strip_prefix(key.as_str())));
    }
    false
}

/// Whether an `api_expose` fact, with the prefixes some mounts put in front,
/// gives this endpoint.
pub fn exposes(input: &ResolveInput, res: &Resolved, f: &FactSite, endpoint: &str, literal: bool) -> bool {
    let endpoint = node(res, NodeLabel::ApiEndpoint, endpoint);
    let method = if f.detail.is_empty() { "ANY" } else { f.detail.as_str() };
    let bare = |route: &str| if route == "/" { String::new() } else { route.to_string() };
    let whole = bare(&endpoint.qualified_name);
    // Under a prefix nothing is cut from the front of a route.
    let routes = [
        bare(&normalize_route(&f.key)),
        bare(&normalize_route(&format!("/{}", f.key))),
    ];
    // But for the own prefix of a router that a mount replaces.
    let is_replaced = |f: &FactSite| f.kind == fact::API_MOUNT && f.detail == fact::REPLACES;
    let own = input.facts.iter().filter(|own| {
        let is_own = own.kind == fact::API_ROUTER && !own.detail.is_empty() && !own.target.is_empty();
        is_own && own.file_path == f.file_path && input.facts.iter().any(is_replaced)
    });
    let cut = own.filter_map(|own| routes[0].strip_prefix(normalize_route(&own.detail).as_str()));
    let routes: Vec<&str> = routes.iter().map(String::as_str).chain(cut).collect();
    let fits = |route: &&str| {
        let rest = whole.strip_suffix(route);
        rest.is_some_and(|rest| is_mounted_at(input, rest, literal))
    };
    let is_route = f.kind == fact::API_EXPOSE || f.kind == fact::API_DOCUMENTED;
    is_route && method.eq_ignore_ascii_case(&endpoint.kind) && routes.iter().any(fits)
}

/// Whether a path of Rust (`super::books::list`) is the end of a qualified name.
/// Its files are never imported by name; the modules are the way to them.
fn is_rust_path_to(written: &str, qualified_name: &str) -> bool {
    let is_module = |part: &&str| !matches!(*part, "crate" | "self" | "super" | "mod" | "main");
    let path: Vec<&str> = written.split("::").filter(is_module).collect();
    let name: Vec<&str> = qualified_name.split('.').filter(is_module).collect();
    written.contains("::") && name.ends_with(&path)
}

/// Whether a literal fact names the node `to`, for an edge of this type.
fn justifies(input: &ResolveInput, res: &Resolved, f: &FactSite, edge_type: EdgeType, to: &str) -> bool {
    match (f.kind.as_str(), edge_type) {
        (fact::API_EXPOSE | fact::API_DOCUMENTED, EdgeType::ExposesApi) => exposes(input, res, f, to, true),
        // The way from the folders to the route has its own tests.
        (fact::API_BY_FOLDER, EdgeType::ExposesApi) => {
            let endpoint = node(res, NodeLabel::ApiEndpoint, to);
            endpoint.kind == f.detail && endpoint.file_path == f.file_path && endpoint.start_line == f.line
        }
        (fact::DB_READ, EdgeType::ReadsFrom)
        | (fact::DB_WRITE, EdgeType::WritesTo)
        | (fact::TABLE_MODEL, EdgeType::ReadsFrom | EdgeType::WritesTo) => tables_of(input, res, f).contains(to),
        (fact::QUEUE_PUBLISH, EdgeType::Publishes) | (fact::QUEUE_CONSUME, EdgeType::Consumes) => {
            queue_id(&f.key) == to
        }
        _ => false,
    }
}

/// Whether the type that has the target is written where the call is: in front of
/// the name (`crate::store::Ledger::open()`), or as the type of something the
/// caller, its class or a function has. The parts of a class have one name.
fn names_the_type(input: &ResolveInput, e: &EdgeRec) -> bool {
    let target = input.symbols.iter().find(|s| s.id == e.to).expect("a target");
    let mut parts = target.qualified_name.rsplit('.');
    let (name, owner) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let caller = input.symbols.iter().find(|s| s.id == e.from).expect("a caller");
    if caller.qualified_name.rsplit('.').nth(1) == Some(owner) {
        return true;
    }
    let is_owner = |written: &str| {
        let mut parts = written.split(['<', '[', '>']);
        parts.any(|part| [name, owner].contains(&part.rsplit(['.', ':']).next().unwrap_or(part)))
    };
    let mut calls = input.calls.iter().filter(|c| c.caller_id == e.from);
    let kinds = [
        fact::TYPED,
        fact::FIELD,
        fact::RETURNS,
        fact::INHERITS,
        fact::IMPLEMENTS,
    ];
    let mut facts = input.facts.iter().filter(|f| kinds.contains(&f.kind.as_str()));
    calls.any(|c| c.name == name && c.receiver.split(['(', ')']).any(is_owner))
        || facts.any(|f| is_owner(&f.key) || is_owner(&f.detail))
}

/// True when the Go file `a` imports the folder of `b`: the path a `go.mod` gives
/// its own folder, or the one it replaces with another, and the way from there.
fn is_go_import(input: &ResolveInput, a: &str, b: &str) -> bool {
    let folder = |path: &str| path.rsplit_once('/').map_or("", |(folder, _)| folder).to_string();
    let paths = input.imports.iter().filter(|i| i.file_path.ends_with("go.mod"));
    let mut names = paths.filter_map(|i| {
        let mut start = folder(&i.file_path);
        let mut rest = i.alias.as_str();
        while let Some(up) = rest.strip_prefix("../") {
            (start, rest) = (folder(&start), up);
        }
        let start = [start.as_str(), rest]
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>();
        let to = folder(b);
        let below = to.strip_prefix(start.join("/").as_str())?;
        Some(format!("{}/{}", i.module, below.trim_start_matches('/')))
    });
    names.any(|name| {
        input
            .imports
            .iter()
            .any(|i| i.file_path == a && name.trim_end_matches('/') == i.module)
    })
}

/// A static edge must follow from the source: the two symbols share a file, the
/// file of one imports the file of the other (directly or through one
/// re-exporting file) or its package of Go, or a literal fact names the target. Worked out here
/// from the input, without the resolver's own rules.
pub fn assert_static_is_justified(input: &ResolveInput, res: &Resolved) {
    let file_of: HashMap<&str, &str> = input
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.file_path.as_str()))
        .collect();
    let path_of: HashMap<&str, &str> = input.files.iter().map(|f| (f.id.as_str(), f.path.as_str())).collect();
    let imports: HashSet<(&str, &str)> = res
        .edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::Imports)
        .map(|e| (path_of[e.from.as_str()], path_of[e.to.as_str()]))
        .collect();
    let reaches = |a: &str, b: &str| {
        imports.contains(&(a, b))
            || is_go_import(input, a, b)
            || imports
                .iter()
                .any(|(from, mid)| *from == a && imports.contains(&(*mid, b)))
    };
    for e in res.edges.iter().filter(|e| e.method == "static") {
        match e.edge_type {
            EdgeType::Calls | EdgeType::Inherits | EdgeType::Implements | EdgeType::References => {
                let (a, b) = (file_of[e.from.as_str()], file_of[e.to.as_str()]);
                let folder = |path: &str| path.rsplit_once('/').map_or("", |(f, _)| f).to_string();
                let is_package = a.ends_with(".go") && b.ends_with(".go") && folder(a) == folder(b);
                let written = || is_package || names_the_type(input, e);
                assert!(
                    a == b || reaches(a, b) || written(),
                    "static edge between unrelated files: {e:?}"
                );
                if e.confidence > 0.90 {
                    assert_eq!(a, b, "the same-file band across files: {e:?}");
                }
            }
            EdgeType::Imports => assert_eq!(e.confidence, 0.90, "{e:?}"),
            // All of them are worked out again by `assert_keys_are_edges`.
            EdgeType::RefersTo => {}
            EdgeType::ExposesApi
            | EdgeType::ReadsFrom
            | EdgeType::WritesTo
            | EdgeType::Publishes
            | EdgeType::Consumes => {
                // The fact names the symbol, or names no symbol and sits in its
                // file, or its target does: a symbol its file can see.
                let file = file_of[e.from.as_str()];
                let named = input.symbols.iter().find(|s| s.id == e.from);
                let name = named.map_or("", |s| s.name.as_str());
                let whole_name = named.map_or("", |s| s.qualified_name.as_str());
                let owns = |f: &FactSite| {
                    let named = stands_for(input, &f.target, name);
                    f.symbol_id == e.from
                        || (!file_of.contains_key(f.symbol_id.as_str()) && file == f.file_path)
                        || (named && (f.file_path == file || reaches(&f.file_path, file)))
                        || is_rust_path_to(&f.target, whole_name)
                };
                let literal = input
                    .facts
                    .iter()
                    .filter(|f| f.literal && owns(f))
                    .any(|f| justifies(input, res, f, e.edge_type, &e.to));
                // Or the class itself is what a certain site gives the table to.
                let is_model = || {
                    let mut sites = input.schema.iter().filter(|s| s.certain && s.file_path == file);
                    sites.any(|s| match &s.op {
                        SchemaOp::CreateTable(def) if last_name(&def.type_name) == name => {
                            let meaning = tables_named(input, res, &def.name, file);
                            meaning.is_sure && meaning.ids.contains(&e.to)
                        }
                        _ => false,
                    })
                };
                // Or a view is written there that reads the table.
                let is_view = || {
                    let mut sites = input.schema.iter().filter(|s| s.certain && s.symbol_id == e.from);
                    sites.any(|s| match &s.op {
                        SchemaOp::View { reads, .. } => reads.iter().any(|name| {
                            let meaning = tables_named(input, res, name, &s.file_path);
                            meaning.is_sure && meaning.ids.contains(&e.to)
                        }),
                        _ => false,
                    })
                };
                assert!(
                    literal || is_model() || is_view(),
                    "static edge without a literal fact: {e:?}"
                );
            }
            EdgeType::CallsApi => panic!("CALLS_API is never static: {e:?}"),
            EdgeType::TestedBy => {
                let call = edge(res, EdgeType::Calls, &e.to, &e.from).expect("TESTED_BY without its call");
                assert_eq!(
                    (call.method.as_str(), call.confidence),
                    ("static", e.confidence),
                    "{e:?}"
                );
            }
            // Checked by the tests of the derived edges.
            EdgeType::DependsOn => {}
            EdgeType::Contains => panic!("the resolver does not write CONTAINS: {e:?}"),
        }
    }
}

/// Both ends of every edge are nodes the store will have: input symbols and
/// files, services named by them, or derived nodes of the right label.
fn assert_ends_exist(input: &ResolveInput, res: &Resolved) {
    let symbols: HashSet<&str> = input.symbols.iter().map(|s| s.id.as_str()).collect();
    let files: HashSet<&str> = input.files.iter().map(|f| f.id.as_str()).collect();
    let services: HashSet<String> = input.files.iter().map(|f| service_id(&f.service)).collect();
    let derived: HashSet<(NodeLabel, &str)> = res.nodes.iter().map(|n| (n.label, n.id.as_str())).collect();
    let symbol = |id: &str| symbols.contains(id) || derived.contains(&(NodeLabel::Symbol, id));
    let mut targeted: HashSet<(NodeLabel, &str)> = HashSet::new();
    for e in &res.edges {
        let (from_ok, to_label) = match e.edge_type {
            EdgeType::Imports => (files.contains(e.from.as_str()), None),
            EdgeType::DependsOn => (services.contains(&e.from), None),
            EdgeType::RefersTo => {
                let is_table = derived.contains(&(NodeLabel::DbTable, e.from.as_str()));
                (is_table, Some(NodeLabel::DbTable))
            }
            EdgeType::ExposesApi | EdgeType::CallsApi => {
                (symbols.contains(e.from.as_str()), Some(NodeLabel::ApiEndpoint))
            }
            EdgeType::ReadsFrom | EdgeType::WritesTo => (symbols.contains(e.from.as_str()), Some(NodeLabel::DbTable)),
            EdgeType::Publishes | EdgeType::Consumes => (symbols.contains(e.from.as_str()), Some(NodeLabel::Queue)),
            _ => (symbols.contains(e.from.as_str()), Some(NodeLabel::Symbol)),
        };
        assert!(from_ok, "unknown from node: {e:?}");
        let to_ok = match (e.edge_type, to_label) {
            (EdgeType::Imports, _) => files.contains(e.to.as_str()),
            (EdgeType::DependsOn, _) => services.contains(&e.to),
            (_, Some(NodeLabel::Symbol)) => symbol(&e.to),
            (_, Some(label)) => derived.contains(&(label, e.to.as_str())),
            (_, None) => false,
        };
        assert!(to_ok, "unknown to node: {e:?}");
        if let Some(label) = to_label {
            targeted.insert((label, e.to.as_str()));
        }
    }
    for n in &res.nodes {
        // A table of a database is there also when nothing uses it.
        let is_described = n.label == NodeLabel::DbTable && !n.kind.is_empty();
        assert!(
            is_described || targeted.contains(&(n.label, n.id.as_str())),
            "derived node without an edge: {n:?}"
        );
    }
}

fn assert_stats_count_the_edges(res: &Resolved) {
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    for e in &res.edges {
        *tally.entry(format!("{}/{}", e.edge_type, e.method)).or_insert(0) += 1;
    }
    let mut counted = res.stats.counts.clone();
    // What no edge is stored for is counted next to the edges.
    counted.retain(|key, _| !key.ends_with("/external") && !key.ends_with("/ambiguous"));
    assert_eq!(counted, tally, "stats must count exactly the stored edges");
}
