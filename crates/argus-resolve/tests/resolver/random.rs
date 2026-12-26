//! Randomly built repositories. Names, paths and keys come from small pools, so
//! collisions, ambiguous names, dangling ids and odd specifiers are the rule.
//! Every input goes through `support::run` (provenance, justified static edges,
//! the same output for shuffled input) and through the checks below, which are
//! worked out from the output and the input without the resolver's own rules.

use crate::support::{assert_same, exposes, is_by_client, node, run, shuffled, tables_named, Repo, Ways};
use argus_core::schema::{Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use argus_core::{
    at_top, described, fact, file_id, kind, modules, normalize_route, service_id, CallSite, EdgeRec, EdgeType,
    FactSite, NodeLabel, ResolveInput, Resolved, SymbolRec,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A small generator: reproducible, and no dependency for the tests.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n.max(1)
    }

    fn pick<'p>(&mut self, pool: &[&'p str]) -> &'p str {
        pool[self.below(pool.len())]
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

const PATHS: &[&str] = &[
    "a/__init__.py",
    "a/util.py",
    "a/models.py",
    "a/tests/test_util.py",
    "b/util.py",
    "b/app.py",
    "b/a.py",
    "b/a/__init__.py",
    "main.py",
    "w/src/index.ts",
    "w/src/app.ts",
    "w/src/util.ts",
    "w/src/util/index.ts",
    "w/src.ts",
    "n/lib.js",
    "n/lib/index.js",
    "n/app.test.ts",
    "n/app.ts",
    "top.ts",
];
const NAMES: &[&str] = &["run_it", "helper", "Repo", "Base", "render", "Thing", "util"];
const MEMBERS: &[&str] = &["save_all", "helper", "render", "fetch_one", "get"];
const RECEIVERS: &[&str] = &[
    "", "", "", "self", "self", "Repo()", "Repo", "util", "ns", "obj", "Base", "lib", "dflt()", "a.util",
];
const PY_MODULES: &[&str] = &[
    ".", "..", "...", ".util", "..util", "...util", "util", "a.util", "a", "b.util", "models", "a.models", "b.a", "",
];
const TS_MODULES: &[&str] = &[
    ".",
    "..",
    "./",
    "../",
    "./util",
    "./util/",
    "../src",
    "./index",
    "./app",
    "../lib",
    "./lib",
    "./lib/",
    "express",
    "./util.js",
    "../../n/lib",
    "./src",
    "./src/util",
    "../../../x",
];
/// Specifiers that only the settings of a project explain.
const NAMED_MODULES: &[&str] = &[
    "@/util",
    "@/app",
    "@/src",
    "~/lib",
    "#util",
    "#lib/app",
    "src/util",
    "util",
    "@w/kit",
    "@w/kit/util",
    "@n/kit/lib",
    "kit",
    "$lib/util",
    "express/app",
    "node:util",
];
/// Settings, and what one line of them can say: its key, its detail, its places.
const SETTINGS: &[(&str, &str, &str, &[&str])] = &[
    ("tsconfig.json", modules::PATH, "@/*", &["./*", "./src/*", "./n/*"]),
    ("tsconfig.json", modules::BASE, "", &[".", "w", "./n/"]),
    (
        "w/tsconfig.json",
        modules::PATH,
        "@/*",
        &["./src/*", "../n/*", "./nowhere/*"],
    ),
    ("w/tsconfig.json", modules::PATH, "*", &["./src/*"]),
    (
        "w/tsconfig.json",
        modules::EXTENDS,
        "",
        &["../tsconfig", "../tsconfig.json", "./tsconfig.json", "@n/kit"],
    ),
    (
        "w/tsconfig.json",
        modules::PARTS,
        "",
        &["./tsconfig.app.json", "../n", "."],
    ),
    (
        "w/tsconfig.app.json",
        modules::PATH,
        "@/util",
        &["./src/util.ts", "./src/util/index"],
    ),
    ("n/jsconfig.json", modules::BASE, "", &[".", "../w/src"]),
    ("w/package.json", modules::PACKAGE, "", &["@w/kit", "kit"]),
    (
        "w/package.json",
        modules::EXPORT,
        ".",
        &["./dist/index.js", "./src/index.ts", ""],
    ),
    ("w/package.json", modules::EXPORT, "./*", &["./src/*.ts", "./dist/*.js"]),
    (
        "w/package.json",
        modules::OWN,
        "#util",
        &["./src/util.ts", "./dist/util.js"],
    ),
    ("w/package.json", modules::USES, "", &["express", "@n/kit"]),
    ("n/package.json", modules::PACKAGE, "", &["@n/kit", "kit"]),
    ("n/package.json", modules::MAIN, "", &["./lib.js", "dist/lib.js"]),
    ("n/package.json", modules::OWN, "#lib/*", &["./*.ts"]),
    ("n/package.json", modules::USES, "", &["@sveltejs/kit", "@w/kit"]),
    ("n/package.json", modules::LINKED, "@w/kit", &["../w", ""]),
    ("package.json", modules::WORKSPACE, "", &["*", "w", "!n"]),
];
const IMPORT_NAMES: &[&str] = &["", "*", "default", "helper", "Repo", "Base", "render", "util", "models"];
const ALIASES: &[&str] = &["", "*", "util", "ns", "Repo", "lib", "dflt", "helper", "Base", "render"];
const ROUTES: &[&str] = &[
    "/orders",
    "/orders/{id}",
    "/orders/:id/",
    "/orders/pending",
    "/",
    "",
    "${B}/orders/${id}",
    "http://h/orders/7",
    "http://h",
    "/health",
    "/{x}",
    "${u}",
    "${B}/${p}",
];
const PREFIXES: &[&str] = &["/v1", "/orders/", "", "/{t}", "/${v}", "api"];
/// Classes, handlers and routers as another place names them.
const TARGETS: &[&str] = &[
    "Repo",
    "Thing",
    "Base",
    "helper",
    "run_it()",
    "util.helper",
    "util.router",
    "ns.Repo",
    "dflt",
    "lib.render",
    "Repo.save_all",
    "this.helper",
    "self.render",
    "a.util",
    "b.a.util",
    "obj.fetch_one",
    "&Repo",
    "",
    "no name",
    "Nowhere",
];
const METHODS: &[&str] = &["GET", "POST", "", "ANY", "get"];
const TABLES: &[&str] = &[
    "orders",
    "Orders",
    "users",
    " ",
    "\"Items\"",
    "auth.users",
    "dbo.orders",
    "sales.orders",
];
/// Files that describe a database: two folders of migrations with one for each
/// dialect in one of them, and snapshots.
const SCHEMA_PATHS: &[(&str, SchemaSource)] = &[
    ("a/db/migrations/0001_a.sql", SchemaSource::Migration),
    ("a/db/migrations/0002_b.sql", SchemaSource::Migration),
    ("b/migrations/sqlite/1.sql", SchemaSource::Migration),
    ("b/migrations/postgres/1.sql", SchemaSource::Migration),
    ("w/src/schema.sql", SchemaSource::Snapshot),
    ("w/db/schema.sql", SchemaSource::Snapshot),
    ("w/db/old.sql", SchemaSource::Snapshot),
    ("schema.sql", SchemaSource::Snapshot),
    ("shared/1.sql", SchemaSource::Migration),
];
const CREATED: &[&str] = &["orders", "public.Orders", "users", "auth.users", "shop.users", "items"];
/// The properties of a context class, also of a name that a table has.
const PROPERTIES: &[&str] = &["orders", "Orders", "users", "", ""];
/// Schemas of Prisma: of a service, of its other folder, and of a folder with only this.
const PRISMA_PATHS: &[&str] = &[
    "w/prisma/schema.prisma",
    "w/src/more.prisma",
    "n/schema.prisma",
    "prisma/schema.prisma",
];
const MODELS: &[&str] = &["Order", "User", "OrderItem", ""];
/// The properties that a client has for its models, and others.
const OF_CLIENTS: &[&str] = &["order", "user", "orderItem", "orders", "Order"];
/// Clients as a file tells them, and as another one names them.
const CLIENTS: &[&str] = &["util", "helper()", "render,default", "default", "Repo", "helper"];
const IMPORTED_CLIENTS: &[&str] = &[
    "util",
    "ns.util",
    "lib",
    "helper()",
    "dflt",
    "Repo",
    "render",
    "ns.helper()",
    "",
];
/// Requests as a reader writes them with the names of another file, and some that no reader
/// writes.
const REQUESTS: &[&str] = &[
    "util.get(/orders)",
    "util.get(orders/${})",
    "ns.util.post(/orders)",
    "render({url:/users,method:POST})",
    "helper(/orders)",
    "helper(/users/7,{method:PUT})",
    "dflt(${util},${})",
    "lib.helper(${ns.helper(/orders)})",
    "this.save(GET,/orders)",
    "helper().get(/orders)",
    "${util}",
    "${util}/orders",
    "${util.orders}",
    "${ns.util.orders}/${}",
    "${helper(${},/items)}",
    "${render}/users/${}",
    "{url:/orders}",
    "util.get(",
];
/// What a file says of its names and functions: addresses, and what is sent for a caller.
const ADDRESSES: &[&str] = &[
    "",
    "/orders",
    "/users/${0}",
    "/orders/${0}${1=}",
    "${util}/orders",
    "${0}",
    "${}${0}",
    "${helper(${0})}",
    "{orders:/orders,users:${util}}",
    "{...${util}}",
    "https://api.example.com/v1",
];
const SENT: &[&str] = &[
    "${0}",
    "/orders${0}",
    "${util}${0}",
    "helper(${0},${1})",
    "util.get(${0})",
    "${render(${0.url})}",
    "this.save(${1})",
];
const SENT_BY: &[&str] = &["GET", "", "${1.method=GET}", "${0}", "ANY"];
const QUEUES: &[&str] = &["q1", "q2", ""];
const WRITTEN: &[&str] = &[
    "Base",
    "Repo",
    "helper",
    "ns.Base",
    "self.helper",
    "util.Repo",
    "Base<T>",
    "render",
    "Thing",
    "Repo.save_all",
    "<T>",
];
/// Routers as the readers of Python and of TypeScript tell them.
const ROUTERS: &[&str] = &[
    "router",
    "api",
    "util.router",
    "helper()",
    "save()",
    "save(app)",
    "Repo().router",
    "Repo().controllers",
    "router,default",
    "()",
];
/// What else a mount says about its router.
const MOUNTED: &[&str] = &[
    "",
    "",
    "",
    "",
    fact::CONTROLLERS,
    fact::GIVEN,
    fact::REPLACES,
    "except GET /orders * /orders/{}",
];
const FACT_KINDS: &[&str] = &[
    fact::API_EXPOSE,
    fact::API_EXPOSE,
    fact::API_MOUNT,
    fact::API_MOUNT,
    fact::API_MOUNT,
    fact::API_ROUTER,
    fact::API_ROUTER,
    fact::API_DOCUMENTED,
    fact::API_CALL,
    fact::API_CALL,
    fact::DB_READ,
    fact::DB_WRITE,
    fact::TABLE_MODEL,
    fact::QUEUE_PUBLISH,
    fact::QUEUE_CONSUME,
    fact::INHERITS,
    fact::IMPLEMENTS,
    fact::REFERENCE,
    fact::REFERENCE,
    fact::DEFAULT_EXPORT,
    "no_such_kind",
];

fn service_of(path: &str) -> &str {
    match path.split_once('/') {
        Some((first, _)) => first,
        None => "",
    }
}

fn random_table(rng: &mut Rng) -> SchemaOp {
    let mut keys = Vec::new();
    for _ in 0..rng.below(3) {
        keys.push(Key {
            kind: if rng.chance(90) {
                KeyKind::Foreign
            } else {
                KeyKind::Unique
            },
            columns: vec![rng.pick(&["id", "order_id", "user_id"]).to_string()],
            to: Some(Reference {
                table: rng
                    .pick(&["orders", "users", "auth.users", "[dbo].[items]", "nowhere"])
                    .to_string(),
                by_type: rng.chance(5),
                ..Reference::default()
            }),
            guessed: rng.chance(20),
            line: rng.below(3) as i64,
            ..Key::default()
        });
    }
    SchemaOp::CreateTable(TableDef {
        name: rng.pick(CREATED).to_string(),
        keys,
        ..TableDef::default()
    })
}

/// Schemas of Prisma, files that make a client of one or hand it on, what is read and
/// written through it, and messages through queues that other files make.
fn add_clients(r: &mut Repo, rng: &mut Rng, scripts: &[&str]) {
    for path in PRISMA_PATHS {
        if !rng.chance(50) {
            continue;
        }
        r.file(path, service_of(path));
        for _ in 0..1 + rng.below(3) {
            let certain = rng.chance(85);
            r.table_class(path, rng.pick(MODELS), rng.pick(CREATED), certain);
            r.input.schema.last_mut().expect("just added").source = SchemaSource::Snapshot;
        }
    }
    for _ in 0..rng.below(8) {
        let module = r.id_of_module(scripts[rng.below(scripts.len())]);
        r.fact(&module, fact::MODEL_CLIENT, rng.pick(CLIENTS), "", 1, true);
        r.target(rng.pick(&["", "", "util", "helper()", "lib", "ns.util"]));
    }
    for line in 1..=rng.below(12) as i64 {
        let path = scripts[rng.below(scripts.len())];
        let of_file = r.input.symbols.iter().filter(|s| s.file_path == path);
        let owners: Vec<String> = of_file.map(|s| s.id.clone()).collect();
        let owner = owners[rng.below(owners.len())].clone();
        let detail = rng.pick(&[fact::BY_CLIENT, described::BY_CLIENT, described::IF_CLIENT]);
        let is_shown = rng.chance(30);
        let kind = rng.pick(&[fact::DB_READ, fact::DB_WRITE]);
        r.fact(&owner, kind, rng.pick(OF_CLIENTS), detail, line, is_shown);
        if !is_shown {
            r.target(rng.pick(IMPORTED_CLIENTS));
        }
        if rng.chance(30) {
            r.fact(&owner, fact::QUEUE_PUBLISH, "", "queue", line, true);
            r.target(rng.pick(IMPORTED_CLIENTS));
            let module = r.id_of_module(scripts[rng.below(scripts.len())]);
            let queue = rng.pick(&["q1", "q2"]);
            r.fact(&module, fact::QUEUE_OBJECT, rng.pick(CLIENTS), queue, 1, rng.chance(80));
        }
    }
}

/// Requests that need another file, and what files say for those of others.
fn add_requests(r: &mut Repo, rng: &mut Rng, scripts: &[&str]) {
    let symbols = |r: &Repo, path: &str, rng: &mut Rng| {
        let of_file: Vec<&SymbolRec> = r.input.symbols.iter().filter(|s| s.file_path == path).collect();
        of_file[rng.below(of_file.len())].id.clone()
    };
    for line in 1..=rng.below(24) as i64 {
        let path = scripts[rng.below(scripts.len())];
        let module = r.id_of_module(path);
        let literal = rng.chance(60);
        match rng.below(6) {
            0 => {
                r.fact(
                    &module,
                    fact::HTTP_CLIENT,
                    rng.pick(CLIENTS),
                    rng.pick(ADDRESSES),
                    line,
                    literal,
                );
                r.target(rng.pick(&["", "", "util", "helper()", "lib", "ns.util"]));
            }
            1 => {
                r.fact(&module, fact::ADDRESS, rng.pick(CLIENTS), "", line, literal);
                r.target(rng.pick(ADDRESSES));
            }
            2 => {
                let function = symbols(r, path, rng);
                r.fact(&function, fact::ADDRESS, "()", "", line, literal);
                r.target(rng.pick(ADDRESSES));
            }
            3 => {
                let function = symbols(r, path, rng);
                r.fact(&function, fact::SENDS, "", rng.pick(SENT_BY), line, literal);
                r.target(rng.pick(SENT));
            }
            _ => {
                let function = symbols(r, path, rng);
                let key = if rng.chance(50) { rng.pick(ROUTES) } else { "" };
                r.fact(&function, fact::API_CALL, key, rng.pick(METHODS), line, literal);
                r.target(rng.pick(REQUESTS));
            }
        }
    }
}

fn random_repo(seed: u64) -> Repo {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut r = Repo::new();
    let mut files: Vec<&str> = Vec::new();
    let mut owners: Vec<String> = Vec::new();
    for path in PATHS {
        if !rng.chance(60) {
            continue;
        }
        files.push(path);
        let is_test = path.contains("test");
        let module = if is_test {
            r.test_file(path, service_of(path))
        } else {
            r.file(path, service_of(path))
        };
        owners.push(module);
        let script = !path.ends_with(".py");
        let mut defined: HashSet<(String, &str)> = HashSet::new();
        for _ in 0..rng.below(5) {
            let name = rng.pick(NAMES);
            let symbol_kind = match rng.below(if script { 10 } else { 6 }) {
                0..=2 => kind::FUNCTION,
                3..=5 => kind::CLASS,
                6 | 7 => kind::INTERFACE,
                8 => kind::TYPE,
                _ => kind::ENUM,
            };
            if !defined.insert((name.to_string(), symbol_kind)) {
                continue;
            }
            owners.push(r.def(path, name, symbol_kind));
            if symbol_kind == kind::FUNCTION || symbol_kind == kind::ENUM {
                continue;
            }
            for _ in 0..rng.below(3) {
                let member = format!("{name}.{}", rng.pick(MEMBERS));
                if defined.insert((member.clone(), kind::METHOD)) {
                    owners.push(r.def(path, &member, kind::METHOD));
                }
            }
        }
    }
    if files.is_empty() {
        return r;
    }
    // What owns facts: a file of SQL calls nothing.
    let mut holders = owners.clone();
    // Numbers of its own, so that the code stays as it is when this changes.
    let mut of_schema = Rng(rng.0 ^ 0x5851_F42D_4C95_7F2D);
    for (path, source) in SCHEMA_PATHS {
        if !of_schema.chance(30) {
            continue;
        }
        holders.push(r.file(path, service_of(path)));
        for _ in 0..1 + of_schema.below(4) {
            let certain = of_schema.chance(80);
            let op = random_table(&mut of_schema);
            r.says(path, *source, certain, op);
        }
    }
    for line in 1..=rng.below(24) as i64 {
        let caller = if rng.chance(5) {
            "no-such-caller".to_string()
        } else {
            owners[rng.below(owners.len())].clone()
        };
        let name = if rng.chance(50) {
            rng.pick(NAMES)
        } else {
            rng.pick(MEMBERS)
        };
        r.call(&caller, rng.pick(RECEIVERS), name, line);
    }
    for _ in 0..rng.below(18) {
        let path = files[rng.below(files.len())];
        let module = if path.ends_with(".py") {
            rng.pick(PY_MODULES)
        } else {
            rng.pick(TS_MODULES)
        };
        let name = rng.pick(IMPORT_NAMES);
        let alias = if rng.chance(50) && !name.is_empty() {
            name
        } else {
            rng.pick(ALIASES)
        };
        r.import(path, module, name, alias);
    }
    let mut of_modules = Rng(rng.0 ^ 0x2545_F491_4F6C_DD1D);
    let scripts: Vec<&str> = files.iter().filter(|f| !f.ends_with(".py")).copied().collect();
    if of_modules.chance(60) && !scripts.is_empty() {
        for (path, key, detail, places) in SETTINGS {
            if of_modules.chance(40) {
                r.setting(path, key, detail, &[of_modules.pick(places)]);
            }
        }
        for _ in 0..1 + of_modules.below(8) {
            let path = scripts[of_modules.below(scripts.len())];
            let name = of_modules.pick(IMPORT_NAMES);
            let alias = of_modules.pick(ALIASES);
            r.import(path, of_modules.pick(NAMED_MODULES), name, alias);
        }
    }
    let mut of_names = Rng(rng.0 ^ 0x1405_7B7E_F767_814F);
    let scripts: Vec<&str> = files.iter().filter(|f| f.ends_with(".py")).copied().collect();
    if of_names.chance(50) && !scripts.is_empty() {
        for _ in 0..1 + of_names.below(8) {
            let path = scripts[of_names.below(scripts.len())];
            let name = of_names.pick(ALIASES);
            match of_names.pick(&[
                at_top::ALSO,
                at_top::ALSO,
                at_top::VALUE,
                at_top::INSIDE,
                at_top::SEVERAL,
            ]) {
                at_top::ALSO => r.other_name(path, name, of_names.pick(TARGETS)),
                what => r.at_top(path, name, what),
            }
        }
    }
    let mut of_exports = Rng(rng.0 ^ 0x3C6E_F372_FE94_F82B);
    let scripts: Vec<&str> = files.iter().filter(|f| !f.ends_with(".py")).copied().collect();
    if of_exports.chance(50) && !scripts.is_empty() {
        for _ in 0..1 + of_exports.below(8) {
            let path = scripts[of_exports.below(scripts.len())];
            r.handed_out(path, of_exports.pick(ALIASES), of_exports.pick(IMPORT_NAMES));
        }
    }
    for line in 1..=rng.below(24) as i64 {
        let fact_kind = rng.pick(FACT_KINDS);
        let (key, detail) = match fact_kind {
            fact::API_EXPOSE | fact::API_DOCUMENTED | fact::API_CALL => (rng.pick(ROUTES), rng.pick(METHODS)),
            fact::API_MOUNT => (rng.pick(PREFIXES), rng.pick(MOUNTED)),
            fact::API_ROUTER => (rng.pick(ROUTERS), rng.pick(PREFIXES)),
            fact::DB_READ | fact::DB_WRITE if rng.chance(50) => ("", ""),
            fact::DB_READ | fact::DB_WRITE => (rng.pick(TABLES), ""),
            fact::TABLE_MODEL => (rng.pick(TABLES), of_schema.pick(PROPERTIES)),
            fact::QUEUE_PUBLISH | fact::QUEUE_CONSUME => (rng.pick(QUEUES), rng.pick(&["queue", "topic", ""])),
            fact::REFERENCE => {
                let details = &["", "", fact::AS_TYPE, fact::AS_VALUE];
                (rng.pick(WRITTEN), of_names.pick(details))
            }
            _ => (rng.pick(WRITTEN), ""),
        };
        let literal = rng.chance(60);
        // An object that is used like a table of Drizzle.
        let is_like_one = [fact::DB_READ, fact::DB_WRITE].contains(&fact_kind) && key.is_empty() && !literal;
        let detail = if is_like_one { fact::BY_SHAPE } else { detail };
        if rng.chance(8) {
            let path = files[rng.below(files.len())];
            r.fact_in(path, "no-such-symbol", fact_kind, key, detail, line, literal);
        } else {
            let owner = if [fact::DB_READ, fact::DB_WRITE].contains(&fact_kind) {
                holders[rng.below(holders.len())].clone()
            } else {
                owners[rng.below(owners.len())].clone()
            };
            // Now and then on the first line of its symbol, as a decorator is.
            let first = r.symbol(&owner).start_line;
            let line = if rng.chance(30) { first } else { line };
            r.fact(&owner, fact_kind, key, detail, line, literal);
        }
        let names_another = match fact_kind {
            fact::API_MOUNT => true,
            fact::DB_READ | fact::DB_WRITE => key.is_empty(),
            fact::API_EXPOSE | fact::API_DOCUMENTED | fact::TABLE_MODEL => rng.chance(40),
            fact::API_ROUTER => rng.chance(50),
            _ => false,
        };
        if names_another {
            r.target(rng.pick(if fact_kind == fact::API_ROUTER {
                ROUTERS
            } else {
                TARGETS
            }));
        }
    }
    let mut of_views = Rng(rng.0 ^ 0x6A09_E667_F3BC_C909);
    for line in 30..30 + of_views.below(9) as i64 {
        let owner = owners[of_views.below(owners.len())].clone();
        let is_written = of_views.chance(80);
        let list = of_views.pick(&[fact::URL_PATTERNS, "router"]);
        match of_views.below(4) {
            0 => {
                let detail = of_views.pick(&["", fact::URL_PATTERNS]);
                r.fact(
                    &owner,
                    fact::API_MOUNT,
                    of_views.pick(PREFIXES),
                    detail,
                    line,
                    is_written,
                );
                r.target(of_views.pick(&["a.util:urlpatterns", "b.a.util:urlpatterns", "util", "util.router"]));
                r.fact(&owner, fact::API_ROUTER, list, "", line, false);
            }
            1 => {
                let route = of_views.pick(&["/", "/{pk}/close", "/late"]);
                r.fact(
                    &owner,
                    fact::API_ANSWERS,
                    route,
                    of_views.pick(METHODS),
                    line,
                    is_written,
                );
            }
            _ => {
                let action = format!("{}POST save_all", fact::OF_ACTION);
                let detail = of_views.pick(&[fact::OF_VIEW, fact::OF_VIEW, fact::OF_VIEW_SET, action.as_str()]);
                r.fact(
                    &owner,
                    fact::API_EXPOSE,
                    of_views.pick(ROUTES),
                    detail,
                    line,
                    is_written,
                );
                r.target(of_views.pick(TARGETS));
                r.fact(&owner, fact::API_ROUTER, list, "", line, false);
            }
        }
    }
    for _ in 0..rng.below(4) {
        let path = files[rng.below(files.len())];
        let class = rng.pick(&["Repo", "Thing", "ns.Base", "router", ""]);
        let certain = rng.chance(70);
        r.table_class(path, class, rng.pick(TABLES), certain);
    }
    let mut of_clients = Rng(rng.0 ^ 0x1656_67B1_9E37_79F9);
    if of_clients.chance(50) && !scripts.is_empty() {
        add_clients(&mut r, &mut of_clients, &scripts);
    }
    let mut of_requests = Rng(rng.0 ^ 0x5DEE_CE66_D1B5_4A32);
    if of_requests.chance(50) && !scripts.is_empty() {
        add_requests(&mut r, &mut of_requests, &scripts);
    }
    // Now and then the store hands the same sites over twice.
    if rng.chance(15) {
        let again = r.input.clone();
        r.input.calls.extend(again.calls);
        r.input.imports.extend(again.imports);
        r.input.facts.extend(again.facts);
    }
    r
}

fn of_type(res: &Resolved, edge_type: EdgeType) -> impl Iterator<Item = &EdgeRec> {
    res.edges.iter().filter(move |e| e.edge_type == edge_type)
}

/// `TESTED_BY` is exactly the resolved calls from test symbols to other symbols, reversed.
fn check_tested_by(input: &ResolveInput, res: &Resolved) {
    let is_test: HashMap<&str, bool> = input.symbols.iter().map(|s| (s.id.as_str(), s.is_test)).collect();
    let wanted: BTreeSet<(&str, &str, &str, u64)> = of_type(res, EdgeType::Calls)
        .filter(|e| e.method != "unresolved")
        .filter(|e| is_test.get(e.from.as_str()) == Some(&true) && is_test.get(e.to.as_str()) == Some(&false))
        .map(|e| {
            (
                e.to.as_str(),
                e.from.as_str(),
                e.method.as_str(),
                e.confidence.to_bits(),
            )
        })
        .collect();
    let found: BTreeSet<(&str, &str, &str, u64)> = of_type(res, EdgeType::TestedBy)
        .map(|e| {
            (
                e.from.as_str(),
                e.to.as_str(),
                e.method.as_str(),
                e.confidence.to_bits(),
            )
        })
        .collect();
    assert_eq!(found, wanted, "TESTED_BY");
}

/// Only the edge types that have a placeholder may be unresolved, and each
/// placeholder is one node of the right label.
fn check_unresolved(res: &Resolved) {
    let mut count: BTreeMap<(NodeLabel, &str), usize> = BTreeMap::new();
    for n in res.nodes.iter().filter(|n| n.kind == kind::UNRESOLVED) {
        *count.entry((n.label, n.id.as_str())).or_insert(0) += 1;
    }
    for e in res.edges.iter().filter(|e| e.method == "unresolved") {
        let label = match e.edge_type {
            EdgeType::Calls | EdgeType::Inherits | EdgeType::Implements => NodeLabel::Symbol,
            EdgeType::CallsApi => NodeLabel::ApiEndpoint,
            other => panic!("{other} cannot be unresolved: {e:?}"),
        };
        assert_eq!(count.get(&(label, e.to.as_str())), Some(&1), "placeholder of {e:?}");
    }
}

/// A call or a base never lands on a symbol of the wrong kind.
fn check_target_kinds(input: &ResolveInput, res: &Resolved) {
    let kind_of: HashMap<&str, &str> = input.symbols.iter().map(|s| (s.id.as_str(), s.kind.as_str())).collect();
    for e in res.edges.iter().filter(|e| e.method != "unresolved") {
        let Some(k) = kind_of.get(e.to.as_str()) else { continue };
        match e.edge_type {
            EdgeType::Calls => assert!(
                [kind::FUNCTION, kind::METHOD, kind::CLASS].contains(k),
                "call to a {k}: {e:?}"
            ),
            EdgeType::Inherits | EdgeType::Implements => {
                let is_script = e.evidence_file.ends_with(".ts") || e.evidence_file.ends_with(".js");
                let of_interface = kind_of.get(e.from.as_str()) == Some(&kind::INTERFACE);
                // What a class of TypeScript implements can be a `type`, and what an interface extends.
                let is_type = is_script && *k == kind::TYPE && (e.edge_type == EdgeType::Implements || of_interface);
                let is_base = [kind::CLASS, kind::INTERFACE].contains(k) || is_type;
                assert!(is_base, "base is a {k}: {e:?}")
            }
            _ => {}
        }
    }
}

/// `DEPENDS_ON` joins two different named services, is never unresolved, and is
/// static only when static edges alone carry it.
fn check_depends_on(input: &ResolveInput, res: &Resolved) {
    let symbol_service: HashMap<&str, &str> = input
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.service.as_str()))
        .collect();
    let file_service: HashMap<&str, &str> = input
        .files
        .iter()
        .map(|f| (f.id.as_str(), f.service.as_str()))
        .collect();
    let service_of = |e: &EdgeRec, id: &str| -> String {
        let map = if e.edge_type == EdgeType::Imports {
            &file_service
        } else {
            &symbol_service
        };
        map.get(id).copied().unwrap_or("").to_string()
    };
    // (from service, to service) -> is some justification static?
    let mut wanted: BTreeMap<(String, String), bool> = BTreeMap::new();
    let mut propose = |from: String, to: String, is_static: bool| {
        if !from.is_empty() && !to.is_empty() && from != to {
            *wanted.entry((service_id(&from), service_id(&to))).or_insert(false) |= is_static;
        }
    };
    let resolved: Vec<&EdgeRec> = res.edges.iter().filter(|e| e.method != "unresolved").collect();
    for e in &resolved {
        if matches!(
            e.edge_type,
            EdgeType::Calls | EdgeType::Imports | EdgeType::Inherits | EdgeType::Implements | EdgeType::References
        ) {
            propose(service_of(e, &e.from), service_of(e, &e.to), e.method == "static");
        }
    }
    let by_name = |n: &&argus_core::NodeRec| n.label == NodeLabel::DbTable && n.kind.is_empty();
    let named_only: HashSet<&str> = res.nodes.iter().filter(by_name).map(|n| n.id.as_str()).collect();
    for (uses, provides) in [
        (EdgeType::CallsApi, EdgeType::ExposesApi),
        (EdgeType::Consumes, EdgeType::Publishes),
        (EdgeType::ReadsFrom, EdgeType::WritesTo),
    ] {
        for u in resolved.iter().filter(|e| e.edge_type == uses) {
            for p in resolved.iter().filter(|e| e.edge_type == provides && e.to == u.to) {
                if !is_test(input, &u.from) && is_of_test(input, p) {
                    continue;
                }
                propose(
                    service_of(u, &u.from),
                    service_of(p, &p.from),
                    // Of a table that no database has only the name is known.
                    !named_only.contains(u.to.as_str()) && u.method == "static" && p.method == "static",
                );
            }
        }
    }
    let found: BTreeMap<(String, String), bool> = of_type(res, EdgeType::DependsOn)
        .map(|e| {
            assert_ne!(e.method, "unresolved", "{e:?}");
            ((e.from.clone(), e.to.clone()), e.method == "static")
        })
        .collect();
    assert_eq!(found, wanted, "DEPENDS_ON pairs and whether each is static");
}

fn is_test(input: &ResolveInput, symbol: &str) -> bool {
    input.symbols.iter().any(|s| s.id == symbol && s.is_test)
}

/// Whether a test says what the edge says.
fn is_of_test(input: &ResolveInput, e: &EdgeRec) -> bool {
    let is_in = |s: &argus_core::SymbolRec| s.kind == kind::MODULE && s.file_path == e.evidence_file;
    is_test(input, &e.from) || input.symbols.iter().any(|s| is_in(s) && s.is_test)
}

/// A stored `CALLS_API` edge is a guess at one endpoint of one service, and the
/// caller wrote at least one path segment of it. What tests expose counts for
/// tests only.
fn check_api_calls(input: &ResolveInput, res: &Resolved, reasons: &mut BTreeSet<&'static str>) {
    let symbol_service: HashMap<&str, &str> = input
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.service.as_str()))
        .collect();
    let symbols: HashSet<&str> = input.symbols.iter().map(|s| s.id.as_str()).collect();
    let file_of: HashMap<&str, &str> = input
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.file_path.as_str()))
        .collect();
    const SIGNS: [char; 9] = ['/', '$', '{', '}', '(', ')', ',', ':', '.'];
    let for_others = [fact::HTTP_CLIENT, fact::ADDRESS, fact::SENDS];
    let of_others = input.facts.iter().filter(|f| for_others.contains(&f.kind.as_str()));
    let of_others: Vec<&FactSite> = of_others.collect();
    for e in of_type(res, EdgeType::CallsApi).filter(|e| e.method != "unresolved") {
        assert_eq!(e.method, "inferred", "{e:?}");
        let exposing: BTreeSet<&str> = of_type(res, EdgeType::ExposesApi)
            .filter(|x| x.to == e.to && (is_test(input, &e.from) || !is_of_test(input, x)))
            .map(|x| symbol_service.get(x.from.as_str()).copied().unwrap_or(""))
            .collect();
        assert_eq!(exposing.len(), 1, "endpoint of several services: {e:?}");
        let route = res
            .nodes
            .iter()
            .find(|n| n.label == NodeLabel::ApiEndpoint && n.id == e.to)
            .map(|n| n.qualified_name.clone())
            .unwrap_or_default();
        let declared: HashSet<&str> = route.split('/').filter(|s| !s.is_empty() && *s != "{}").collect();
        let mut by_others = 0;
        let written = input
            .facts
            .iter()
            .filter(|f| f.kind == fact::API_CALL)
            .filter(|f| {
                f.symbol_id == e.from
                    || (!symbols.contains(f.symbol_id.as_str())
                        && file_of.get(e.from.as_str()) == Some(&f.file_path.as_str()))
            })
            .any(|f| {
                let is_named = |text: &str| normalize_route(text).split('/').any(|s| declared.contains(s));
                // What is asked for through another file stands in both.
                let is_in = |text: &str| text.split(&SIGNS[..]).any(|s| declared.contains(s));
                let of_others = || of_others.iter().any(|o| is_in(&o.target) || is_in(&o.detail));
                let is_by_others = !is_named(&f.key) && !f.target.is_empty() && (is_in(&f.target) || of_others());
                by_others += usize::from(is_by_others);
                is_named(&f.key) || is_by_others
            });
        if by_others > 0 {
            reasons.insert("a request over another file");
        }
        assert!(written, "no api_call of the caller names a segment of {route}: {e:?}");
    }
}

/// What two services answer under one path is an endpoint of each of them.
fn check_endpoints(input: &ResolveInput, res: &Resolved) {
    let service: HashMap<&str, &str> = input
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.service.as_str()))
        .collect();
    let mut of: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for e in of_type(res, EdgeType::ExposesApi).filter(|e| !is_of_test(input, e)) {
        of.entry(&e.to).or_default().insert(service[e.from.as_str()]);
    }
    for (id, services) in of {
        assert_eq!(services.len(), 1, "{:?}", node(res, NodeLabel::ApiEndpoint, id));
        assert!(services.contains(node(res, NodeLabel::ApiEndpoint, id).service.as_str()));
    }
}

/// Every route of an edge is one that a fact registers, behind the prefixes of
/// mounts and nothing else. A read or write is of a table that is named.
fn check_targets(input: &ResolveInput, res: &Resolved) {
    for e in of_type(res, EdgeType::ExposesApi) {
        let mut registered = input.facts.iter().filter(|f| f.line == e.start_line);
        assert!(
            registered.any(|f| f.file_path == e.evidence_file && exposes(input, res, f, &e.to, false)),
            "a route that nothing registers: {e:?}"
        );
    }
    let facts = input.facts.iter();
    let of_tables = facts.filter(|f| [fact::DB_READ, fact::DB_WRITE, fact::TABLE_MODEL].contains(&f.kind.as_str()));
    let named: BTreeSet<String> = of_tables
        .map(|f| (f.key.as_str(), f.file_path.as_str()))
        .chain(input.schema.iter().filter_map(|s| match &s.op {
            SchemaOp::CreateTable(def) => Some((def.name.as_str(), s.file_path.as_str())),
            _ => None,
        }))
        .filter(|(name, _)| !name.trim().is_empty())
        .flat_map(|(name, path)| tables_named(input, res, name, path).ids)
        .collect();
    for e in of_type(res, EdgeType::ReadsFrom).chain(of_type(res, EdgeType::WritesTo)) {
        assert!(named.contains(&e.to), "a table that nothing names: {e:?}");
    }
}

/// A literal read or write has an edge to each table its name means and to no
/// other, static exactly when nothing about it is a guess. Notes the reasons.
fn check_named_tables(input: &ResolveInput, res: &Resolved, reasons: &mut BTreeSet<&'static str>) {
    let module = |path: &str| {
        let mut all = input.symbols.iter();
        all.find(|s| s.file_path == path && s.kind == kind::MODULE)
    };
    let is_named = |f: &&FactSite| f.literal && !f.key.trim().is_empty() && !is_by_client(f);
    for f in input.facts.iter().filter(is_named) {
        let edge_type = match f.kind.as_str() {
            fact::DB_READ => EdgeType::ReadsFrom,
            fact::DB_WRITE => EdgeType::WritesTo,
            _ => continue,
        };
        let known = input.symbols.iter().find(|s| s.id == f.symbol_id);
        let owner = known.or_else(|| module(&f.file_path)).expect("an owner");
        let meaning = tables_named(input, res, &f.key, &f.file_path);
        reasons.insert(meaning.why);
        for id in &meaning.ids {
            let found = of_type(res, edge_type).find(|e| e.from == owner.id && e.to == *id);
            let e = found.unwrap_or_else(|| panic!("no {edge_type} for {f:?}: {meaning:?}"));
            // Another fact may say the same with more certainty.
            assert!(!meaning.is_sure || e.method == "static", "{f:?}: {meaning:?}: {e:?}");
        }
    }
}

/// What a call of `caller` by name alone may reach: functions and classes for a
/// bare call, methods and functions through a receiver. A method declared only
/// by an interface or a type has no body to call. Python and JavaScript do not
/// call each other, and only a test calls into the tests.
fn name_candidates<'i>(input: &'i ResolveInput, caller: &SymbolRec, name: &str, bare: bool) -> Vec<&'i SymbolRec> {
    let python = |s: &SymbolRec| s.file_path.ends_with(".py");
    let declared_only = |s: &SymbolRec| {
        let Some((scope, _)) = s.qualified_name.rsplit_once('.') else {
            return false;
        };
        let scopes: Vec<&SymbolRec> = input
            .symbols
            .iter()
            .filter(|o| o.file_path == s.file_path && o.qualified_name == scope && o.kind != kind::MODULE)
            .collect();
        !scopes.is_empty() && scopes.iter().all(|o| o.kind == kind::INTERFACE || o.kind == kind::TYPE)
    };
    input
        .symbols
        .iter()
        .filter(|s| s.name == name && python(s) == python(caller) && (caller.is_test || !s.is_test))
        .filter(|s| {
            if bare {
                s.kind == kind::FUNCTION || s.kind == kind::CLASS
            } else {
                (s.kind == kind::FUNCTION || s.kind == kind::METHOD) && !declared_only(s)
            }
        })
        .collect()
}

/// Every `CALLS` edge is traced back to a call site that justifies it:
/// * 0.95: `self.x()` inside the one class that has `x`, or a bare name with
///   exactly one callable of that name in the file;
/// * inferred: the name has exactly one candidate in the whole repository, or an
///   import binds it that most likely leads to the file of the callee;
/// * unresolved: the name has at least two.
fn check_calls(input: &ResolveInput, res: &Resolved) {
    let by_id: HashMap<&str, &SymbolRec> = input.symbols.iter().map(|s| (s.id.as_str(), s)).collect();
    let in_file = |file: &str, pred: &dyn Fn(&SymbolRec) -> bool| -> Vec<&SymbolRec> {
        input
            .symbols
            .iter()
            .filter(|s| s.file_path == file && pred(s))
            .collect()
    };
    let surely = Ways::of(res, |e| e.method == "static");
    let all = Ways::of(res, |_| true);
    for e in of_type(res, EdgeType::Calls) {
        let caller = by_id[e.from.as_str()];
        let sites: Vec<&CallSite> = input.calls.iter().filter(|c| c.caller_id == caller.id).collect();
        assert!(!sites.is_empty(), "no call site: {e:?}");
        if e.method == "unresolved" {
            let name = e.to.trim_start_matches("unresolved:");
            let several = sites
                .iter()
                .any(|c| c.name == name && name_candidates(input, caller, name, c.receiver.is_empty()).len() >= 2);
            // Or two types of the name that the receiver has, which both have it.
            let of_named_type = |c: &CallSite| {
                let has = |s: &&SymbolRec| {
                    let owner = s.qualified_name.rsplit('.').nth(1).unwrap_or("");
                    s.name == name && s.kind == kind::METHOD && c.receiver.contains(owner)
                };
                c.name == name && input.symbols.iter().filter(has).count() > 1
            };
            let several = several || sites.iter().any(|c| of_named_type(c));
            assert!(several, "unresolved without two candidates: {e:?}");
            continue;
        }
        let callee = by_id[e.to.as_str()];
        // An import of the name leads to the file of the callee, and one on the way is
        // a guess. A file that imports itself has no edge for it.
        let is_likely = |c: &CallSite| {
            let name = match c.receiver.trim_end_matches("()") {
                "" => c.name.as_str(),
                receiver => receiver.split('.').next().unwrap_or(receiver),
            };
            let mut imports = input.imports.iter().filter(|i| i.file_path == caller.file_path);
            if !imports.any(|i| i.alias == name) {
                return false;
            }
            let (from, to) = (file_id(&caller.file_path), file_id(&callee.file_path));
            let reached = all.from(&from);
            from == to
                || (reached.contains(to.as_str()) && !surely.from(&from).contains(to.as_str()))
                || of_type(res, EdgeType::Imports).any(|m| m.method == "inferred" && reached.contains(m.to.as_str()))
        };
        if e.method == "inferred" && e.confidence == 0.60 {
            // The receiver names the type that has it, or the type implements the
            // interface that is called.
            let scope = callee.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
            let owner = scope.rsplit('.').next().unwrap_or(scope);
            let is_named = sites.iter().any(|c| {
                let named = c.receiver.trim_end_matches("()");
                c.name == callee.name && (c.receiver.contains(owner) || bases_of(input, named).contains(owner))
            });
            let implements = input.facts.iter().any(|f| {
                let of_owner = by_id
                    .get(f.symbol_id.as_str())
                    .is_some_and(|s| s.qualified_name == scope);
                of_owner && [fact::IMPLEMENTS, fact::INHERITS].contains(&f.kind.as_str())
            });
            assert!(
                is_named || implements || sites.iter().any(|c| is_likely(c)),
                "a type that nothing names: {e:?}"
            );
            continue;
        }
        if e.method == "inferred" {
            let confidence = |c: &CallSite| if c.receiver.is_empty() { 0.50 } else { 0.40 };
            let only = sites.iter().any(|c| {
                let found = name_candidates(input, caller, &c.name, c.receiver.is_empty());
                let only = confidence(c) == e.confidence && found.len() == 1 && found[0].id == callee.id;
                only || (e.confidence == 0.50 && is_likely(c))
            });
            assert!(only, "inferred without a single candidate: {e:?}");
            continue;
        }
        if e.confidence < 0.95 {
            continue;
        }
        assert_eq!(caller.file_path, callee.file_path, "{e:?}");
        let file = caller.file_path.as_str();
        let justified = sites.iter().any(|c| {
            if c.receiver == "self" {
                let types = [kind::CLASS, kind::INTERFACE, kind::TYPE, kind::ENUM];
                let is_type = |s: &SymbolRec| types.contains(&s.kind.as_str());
                // The value of a field belongs to the class itself.
                let scope = match is_type(caller) {
                    true => Some(caller.qualified_name.as_str()),
                    false => caller.qualified_name.rsplit_once('.').map(|(scope, _)| scope),
                };
                let Some(scope) = scope else { return false };
                let member = format!("{scope}.{}", c.name);
                // Or an interface, whose methods can have a body in Java and C#.
                let classes = in_file(file, &|s| s.qualified_name == scope && is_type(s));
                let members = in_file(file, &|s| {
                    s.qualified_name == member && [kind::FUNCTION, kind::METHOD, kind::CLASS].contains(&s.kind.as_str())
                });
                // A class and an interface of one name are one type in TypeScript.
                let is_one = classes.iter().filter(|s| s.kind == kind::CLASS).count() < 2 && !classes.is_empty();
                is_one && members.len() == 1 && members[0].id == callee.id
            } else if c.receiver.is_empty() {
                let callables = in_file(file, &|s| {
                    s.name == c.name && (s.kind == kind::FUNCTION || s.kind == kind::CLASS)
                });
                callables.len() == 1 && callables[0].id == callee.id
            } else {
                // `Repo().save()`, with the class and its method in the file, or the
                // method of a class that it extends.
                let class = c.receiver.trim_end_matches("()");
                let owner = callee.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
                let owner = owner.rsplit('.').next().unwrap_or(owner);
                c.name == callee.name
                    && (callee.qualified_name.ends_with(&format!(".{class}.{}", c.name))
                        || bases_of(input, class).contains(owner))
            }
        });
        assert!(justified, "0.95 without a same-file justification: {e:?}");
    }
}

/// A static edge below the same-file band needs something in the caller's file
/// that binds the name: an import with that alias, a second name of something, or
/// (for `Repo().save()`) a class of that name in the file. A static base or reference needs a fact that
/// is written as a name, or in Python a call with the name in front of it.
fn check_static_bindings(input: &ResolveInput, res: &Resolved) {
    let by_id: HashMap<&str, &SymbolRec> = input.symbols.iter().map(|s| (s.id.as_str(), s)).collect();
    let imports = |file: &str, alias: &str| input.imports.iter().any(|i| i.file_path == file && i.alias == alias);
    let second = |f: &FactSite| f.kind == fact::AT_TOP && f.detail == at_top::ALSO;
    let mut second_names: HashSet<(&str, &str)> = HashSet::new();
    second_names.extend(
        input
            .facts
            .iter()
            .filter(|f| second(f))
            .map(|f| (f.file_path.as_str(), f.key.as_str())),
    );
    let binds = |file: &str, name: &str| imports(file, name) || second_names.contains(&(file, name));
    for e in res.edges.iter().filter(|e| e.method == "static") {
        let from_file = by_id.get(e.from.as_str()).map(|s| s.file_path.as_str()).unwrap_or("");
        match e.edge_type {
            EdgeType::Calls if e.confidence < 0.95 => {
                let callee = by_id[e.to.as_str()];
                let bound = input.calls.iter().filter(|c| c.caller_id == e.from).any(|c| {
                    let class = c.receiver.trim_end_matches("()");
                    if c.receiver.is_empty() {
                        binds(from_file, &c.name)
                    } else if c.receiver == "self" {
                        false
                    } else {
                        binds(from_file, &c.receiver)
                            || binds(from_file, class)
                            || input.symbols.iter().any(|s| {
                                s.file_path == from_file
                                    && s.kind == kind::CLASS
                                    && s.name == class
                                    && callee.qualified_name == format!("{}.{}", s.qualified_name, c.name)
                            })
                    }
                });
                assert!(bound, "static call through nothing the file binds: {e:?}");
            }
            EdgeType::Inherits | EdgeType::Implements | EdgeType::References => {
                let fact_kind = match e.edge_type {
                    EdgeType::Inherits => fact::INHERITS,
                    EdgeType::Implements => fact::IMPLEMENTS,
                    _ => fact::REFERENCE,
                };
                let written = input.facts.iter().any(|f| {
                    let owns = f.symbol_id == e.from
                        || (!by_id.contains_key(f.symbol_id.as_str()) && f.file_path == from_file);
                    f.kind == fact_kind && f.literal && owns
                });
                let named = by_id[e.to.as_str()];
                let in_front = input.calls.iter().filter(|c| c.caller_id == e.from).any(|c| {
                    let first = c.receiver.split('.').next().unwrap_or("");
                    let is_here = named.file_path == from_file && named.name == first;
                    is_here || binds(from_file, first)
                });
                let is_in_front = in_front
                    && from_file.ends_with(".py")
                    && fact_kind == fact::REFERENCE
                    && [kind::CLASS, kind::FUNCTION].contains(&named.kind.as_str());
                assert!(
                    written || is_in_front,
                    "static {} without a literal fact: {e:?}",
                    e.edge_type
                );
            }
            _ => {}
        }
    }
}

/// The names of the classes and interfaces that a type of this name extends or
/// implements, also through others: a member of one of them is a member of it.
fn bases_of<'a>(input: &'a ResolveInput, name: &str) -> BTreeSet<&'a str> {
    let mut found: BTreeSet<&str> = BTreeSet::new();
    let mut open: Vec<String> = vec![name.to_string()];
    while let Some(of) = open.pop() {
        for f in &input.facts {
            let is_base = [fact::IMPLEMENTS, fact::INHERITS].contains(&f.kind.as_str());
            let owner = input.symbols.iter().find(|s| s.id == f.symbol_id);
            if is_base && owner.is_some_and(|s| s.name == of) {
                let base = f.key.rsplit('.').next().unwrap_or(&f.key);
                if found.insert(base) {
                    open.push(base.to_string());
                }
            }
        }
    }
    found
}

/// How many threads share the random repositories.
const PARTS: u64 = 4;

#[test]
fn random_repositories_keep_every_invariant() {
    let part = |first: u64| {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut reasons: BTreeSet<&'static str> = BTreeSet::new();
        for seed in (first..1600).step_by(PARTS as usize) {
            let repo = random_repo(seed);
            let res = run(&repo);
            check_calls(&repo.input, &res);
            check_static_bindings(&repo.input, &res);
            check_tested_by(&repo.input, &res);
            check_unresolved(&res);
            check_target_kinds(&repo.input, &res);
            check_depends_on(&repo.input, &res);
            check_api_calls(&repo.input, &res, &mut reasons);
            check_endpoints(&repo.input, &res);
            check_targets(&repo.input, &res);
            check_named_tables(&repo.input, &res, &mut reasons);
            seen.extend(res.stats.counts.keys().cloned());
        }
        (seen, reasons)
    };
    let parts: Vec<_> = std::thread::scope(|s| {
        let running: Vec<_> = (0..PARTS).map(|first| s.spawn(move || part(first))).collect();
        running.into_iter().map(|p| p.join().expect("a part")).collect()
    });
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut reasons: BTreeSet<&str> = BTreeSet::new();
    for (of_part, reasons_of_part) in parts {
        seen.extend(of_part);
        reasons.extend(reasons_of_part);
    }
    // The generator must reach every kind of outcome, or the checks above prove little.
    for key in [
        "CALLS/static",
        "CALLS/inferred",
        "CALLS/unresolved",
        "IMPORTS/static",
        "INHERITS/static",
        "INHERITS/unresolved",
        "IMPLEMENTS/inferred",
        "REFERENCES/static",
        "EXPOSES_API/static",
        "EXPOSES_API/inferred",
        "EXPOSES_API/external",
        "EXPOSES_API/ambiguous",
        "READS_FROM/external",
        "READS_FROM/ambiguous",
        "WRITES_TO/static",
        "CALLS_API/inferred",
        "CALLS_API/unresolved",
        "CALLS_API/external",
        "READS_FROM/static",
        "WRITES_TO/inferred",
        "PUBLISHES/static",
        "CONSUMES/static",
        "TESTED_BY/static",
        "DEPENDS_ON/static",
        "DEPENDS_ON/inferred",
        "REFERS_TO/static",
        "REFERS_TO/inferred",
        "REFERS_TO/external",
    ] {
        assert!(seen.contains(key), "no random repository produced {key}: {seen:?}");
    }
    let all = [
        "a request over another file",
        "equally near",
        "in several schemas",
        "in the schema that is not written",
        "of what the file imports",
        "the nearest",
        "the only one",
        "the only one, not certain",
        "the only one, of another service",
        "the only one, shared",
        "unknown",
    ];
    assert_eq!(reasons, BTreeSet::from(all));
}

/// The calls of a repository again and again, each time a line further down, until
/// there are enough of them for several threads.
fn with_many_calls(input: &ResolveInput) -> ResolveInput {
    let mut many = input.clone();
    let further = (1..=20_000).flat_map(|n| {
        let calls = input.calls.iter().cloned();
        calls.map(move |c| CallSite { line: c.line + n, ..c })
    });
    many.calls.extend(further.take(20_000));
    many
}

#[test]
fn many_calls_give_the_same_graph_on_any_number_of_threads() {
    let on = |threads: usize, input: &ResolveInput| {
        let each_call = |take: &mut dyn FnMut(CallSite)| {
            input.calls.iter().cloned().for_each(take);
            Ok::<(), ()>(())
        };
        argus_resolve::resolve_with(input, threads, each_call).unwrap()
    };
    let mut calls = 0;
    for seed in 0..16 {
        let input = with_many_calls(&random_repo(seed).input);
        let one = on(1, &input);
        calls += one.stats.total(EdgeType::Calls);
        for threads in [2, 8] {
            let what = format!("{threads} threads, seed {seed}");
            assert_same(&one, &on(threads, &shuffled(&input, seed)), &what);
        }
    }
    assert!(calls > 50, "only {calls} calls were found");
}
