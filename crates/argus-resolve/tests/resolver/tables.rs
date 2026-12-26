//! Tables as nodes: which table a name means, which class stands for which
//! table, and which tables refer to each other.

use crate::support::*;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{described, fact, service_id, table_id, table_id_in, EdgeType, NodeLabel, Resolved};

/// The tables a symbol has edges to, with the method of each edge.
fn touched(res: &Resolved, edge_type: EdgeType, symbol: &str) -> Vec<(String, &'static str)> {
    let mut found: Vec<(String, &str)> = edges_from(res, edge_type, symbol)
        .iter()
        .map(|e| {
            let is_static = e.method == "static";
            (e.to.clone(), if is_static { "static" } else { "inferred" })
        })
        .collect();
    found.sort();
    found
}

fn read_by(res: &Resolved, symbol: &str) -> Vec<(String, &'static str)> {
    touched(res, EdgeType::ReadsFrom, symbol)
}

fn sorted(mut ids: Vec<(String, &'static str)>) -> Vec<(String, &'static str)> {
    ids.sort();
    ids
}

/// One function in `path` that reads the table `name`.
fn reader(r: &mut Repo, path: &str, service: &str, name: &str) -> String {
    r.file(path, service);
    let symbol = r.function(path, "load");
    r.fact(&symbol, fact::DB_READ, name, "", 7, true);
    symbol
}

fn foreign(columns: &[&str], table: &str) -> Key {
    Key {
        kind: KeyKind::Foreign,
        columns: columns.iter().map(|c| c.to_string()).collect(),
        to: Some(Reference {
            table: table.to_string(),
            ..Reference::default()
        }),
        ..Key::default()
    }
}

/// The table a site creates, to say more about it.
fn def(site: &mut SchemaSite) -> &mut TableDef {
    match &mut site.op {
        SchemaOp::CreateTable(def) => def,
        other => panic!("creates no table: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------

#[test]
fn every_table_of_a_database_is_a_node_also_when_nothing_uses_it() {
    let mut r = Repo::new();
    r.file("shop/migrations/0001_init.sql", "shop");
    r.creates("shop/migrations/0001_init.sql", "Orders").line = 12;
    r.creates("shop/migrations/0001_init.sql", "audit.Events").line = 30;
    let load = reader(&mut r, "shop/app.py", "shop", "Orders");
    r.fact(&load, fact::DB_WRITE, "Drafts", "", 9, true);
    let res = run(&r);
    let database = "migrations:shop/migrations";
    let orders = node(&res, NodeLabel::DbTable, &table_id_in(database, "Orders"));
    assert_eq!(
        (orders.name.as_str(), orders.qualified_name.as_str()),
        ("Orders", "Orders")
    );
    assert_eq!((orders.kind.as_str(), orders.service.as_str()), (database, "shop"));
    assert_eq!(orders.file_path, "shop/migrations/0001_init.sql");
    assert_eq!((orders.start_line, orders.end_line), (12, 12));
    let events = node(&res, NodeLabel::DbTable, &table_id_in(database, "audit.Events"));
    assert_eq!((events.name.as_str(), events.start_line), ("audit.Events", 30));
    // What only code names has no database and no place.
    let drafts = node(&res, NodeLabel::DbTable, &table_id("Drafts"));
    assert_eq!((drafts.name.as_str(), drafts.kind.as_str()), ("Drafts", ""));
    assert_eq!((drafts.file_path.as_str(), drafts.start_line), ("", 0));
    assert_eq!(res.nodes.iter().filter(|n| n.label == NodeLabel::DbTable).count(), 3);
}

// ---------------------------------------------------------------------------
// Which table a name means
// ---------------------------------------------------------------------------

#[test]
fn names_are_compared_without_case_quotes_and_the_default_schemas() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    r.creates("db/1.sql", "public.Orders");
    r.creates("db/1.sql", "items");
    let orders = table_id_in("migrations:db", "public.Orders");
    let items = table_id_in("migrations:db", "items");
    let mut same = Vec::new();
    for (n, (name, table)) in [
        ("ORDERS", &orders),
        ("\"orders\"", &orders),
        ("[dbo].[Orders]", &orders),
        ("main.`orders`", &orders),
        ("shop.public.orders", &orders),
        ("public.items", &items),
    ]
    .into_iter()
    .enumerate()
    {
        same.push((reader(&mut r, &format!("src/a{n}.go"), "shop", name), name, table));
    }
    let res = run(&r);
    for (symbol, name, table) in same {
        assert_eq!(read_by(&res, &symbol), [(table.clone(), "static")], "{name}");
    }
}

#[test]
fn a_schema_in_front_must_be_that_of_the_table() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    for table in ["auth.users", "orders", "auth.keys", "shop.keys", "archive.logs", "logs"] {
        r.creates("db/1.sql", table);
    }
    let id = |name: &str| table_id_in("migrations:db", name);
    let written = reader(&mut r, "src/a.go", "shop", "Auth.Users");
    let other = reader(&mut r, "src/b.go", "shop", "archive.orders");
    let without = reader(&mut r, "src/c.go", "shop", "users");
    let two = reader(&mut r, "src/d.go", "shop", "keys");
    let namesake = reader(&mut r, "src/e.go", "shop", "logs");
    let far = reader(&mut r, "src/f.go", "shop", "archive.logs");
    let free = reader(&mut r, "src/g.go", "shop", "sales.orders");
    let product = reader(&mut r, "src/h.go", "shop", "sys.orders");
    let res = run(&r);
    assert_eq!(read_by(&res, &written), [(id("auth.users"), "static")]);
    assert_eq!(read_by(&res, &other), [(table_id("archive.orders"), "static")]);
    // The only table of that name, in a schema that is not written.
    assert_eq!(read_by(&res, &without), [(id("auth.users"), "inferred")]);
    // Two have it, so the database does not say which, and it is no table apart.
    assert_eq!(read_by(&res, &two), [(table_id("keys"), "inferred")]);
    // The readers keep a schema that is written, so here none was.
    assert_eq!(read_by(&res, &namesake), [(id("logs"), "static")]);
    assert_eq!(read_by(&res, &far), [(id("archive.logs"), "static")]);
    // No file says where the tables without a schema are: it can be `sales`.
    assert_eq!(read_by(&res, &free), [(id("orders"), "inferred")]);
    assert_eq!(read_by(&res, &product), [(table_id("sys.orders"), "static")]);
}

#[test]
fn a_table_that_only_code_names_is_one_with_and_without_the_usual_schema() {
    let mut r = Repo::new();
    let all: Vec<String> = ["orders", "public.Orders", "Shop.dbo.orders"]
        .iter()
        .enumerate()
        .map(|(n, name)| reader(&mut r, &format!("src/a{n}.go"), "shop", name))
        .collect();
    let other = reader(&mut r, "src/b.go", "shop", "sales.orders");
    let res = run(&r);
    for symbol in &all {
        assert_eq!(read_by(&res, symbol), [(table_id("orders"), "static")]);
    }
    assert_eq!(read_by(&res, &other), [(table_id("sales.orders"), "static")]);
    let names: Vec<&str> = res.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn the_only_database_of_the_service_is_meant_and_that_of_another_one_is_a_guess() {
    let mut r = Repo::new();
    for service in ["orders", "billing"] {
        let path = format!("{service}/db/1.sql");
        r.file(&path, service);
        r.creates(&path, "customers");
    }
    r.file("billing/db/2.sql", "billing");
    r.creates("billing/db/2.sql", "invoices");
    let own = reader(&mut r, "orders/app.go", "orders", "customers");
    // The folder is nearer to the other database, the service is not.
    let moved = reader(&mut r, "billing/shared/app.go", "orders", "customers");
    let only = reader(&mut r, "reports/app.go", "reports", "invoices");
    r.file("billing/app.go", "billing");
    r.function("billing/app.go", "main");
    let res = run(&r);
    let of_orders = table_id_in("migrations:orders/db", "customers");
    assert_eq!(read_by(&res, &own), [(of_orders.clone(), "static")]);
    assert_eq!(read_by(&res, &moved), [(of_orders, "static")]);
    assert_eq!(
        read_by(&res, &only),
        [(table_id_in("migrations:billing/db", "invoices"), "inferred")]
    );
}

#[test]
fn a_folder_with_nothing_but_the_database_is_that_of_all_services() {
    let read = |change: &dyn Fn(&mut Repo)| {
        let mut r = Repo::new();
        for path in ["migrations/0001_init.sql", "migrations/seed.py"] {
            r.file(path, "migrations");
        }
        let seed = r.function("migrations/seed.py", "fill");
        r.fact(&seed, fact::DB_WRITE, "orders", "", 3, true);
        r.creates("migrations/0001_init.sql", "orders");
        let load = reader(&mut r, "src/app.py", "src", "orders");
        change(&mut r);
        let res = run(&r);
        let orders = table_id_in("migrations:migrations", "orders");
        let (id, method) = read_by(&res, &load).remove(0);
        assert_eq!(id, orders);
        method
    };
    assert_eq!(read(&|_| {}), "static");
    // A folder beside the migrations that holds code is a part of the program.
    let with_code = |r: &mut Repo| {
        r.file("migrations/run.py", "migrations");
        r.function("migrations/run.py", "main");
    };
    assert_eq!(read(&with_code), "inferred");
    // That of a tool for migrations is none.
    let with_tool = |r: &mut Repo| {
        r.file("migrations/env.py", "migrations");
        r.function("migrations/env.py", "run_migrations");
    };
    assert_eq!(read(&with_tool), "static");
    let with_reads = |r: &mut Repo| {
        r.file("migrations/env.py", "migrations");
        let check = r.function("migrations/env.py", "check");
        r.fact(&check, fact::DB_READ, "orders", "", 5, true);
    };
    assert_eq!(read(&with_reads), "inferred");
    // Migrations that are code, with what runs them.
    let in_rust = |r: &mut Repo| {
        for (path, name) in [("migrations/m0002_add.rs", "up"), ("migrations/lib.rs", "migrations")] {
            r.file(path, "migrations");
            r.function(path, name);
        }
        r.creates("migrations/m0002_add.rs", "payments");
    };
    assert_eq!(read(&in_rust), "static");
    let with_a_test = |r: &mut Repo| {
        r.test_file("migrations/tests/test_run.py", "migrations");
        r.function("migrations/tests/test_run.py", "test_run");
    };
    assert_eq!(read(&with_a_test), "static");
    // What a service has itself comes first.
    let with_own = |r: &mut Repo| {
        r.file("src/db/0001.sql", "src");
        r.creates("src/db/0001.sql", "payments");
    };
    assert_eq!(read(&with_own), "static");
}

/// A folder with a schema that a program puts into its database is one of several, as soon
/// as something else in the repository describes a table of that name.
#[test]
fn the_table_of_all_services_is_a_guess_when_another_place_has_one_of_that_name() {
    let mut r = Repo::new();
    r.file("infra/schemas/orders.sql", "infra");
    r.creates("infra/schemas/orders.sql", "orders");
    let test = reader(&mut r, "tests/orders.test.ts", "tests", "orders");
    let of_all = table_id_in("migrations:infra/schemas", "orders");
    assert_eq!(read_by(&run(&r), &test), [(of_all.clone(), "static")]);
    r.file("src/db/index.ts", "src");
    r.function("src/db/index.ts", "open");
    r.file("src/db/schema.sql", "src");
    r.creates("src/db/schema.sql", "orders");
    assert_eq!(read_by(&run(&r), &test), [(of_all.clone(), "inferred")]);
    // The test opens the database of the service that it imports.
    r.import("tests/orders.test.ts", "../src/db", "open", "open");
    let of_service = table_id_in("migrations:src/db", "orders");
    assert_eq!(read_by(&run(&r), &test), [(of_service.clone(), "inferred")]);
    // Of two services that it imports nothing says which one is meant.
    r.file("billing/index.ts", "billing");
    r.function("billing/index.ts", "pay");
    r.file("billing/db/1.sql", "billing");
    r.creates("billing/db/1.sql", "orders");
    r.import("tests/orders.test.ts", "../billing", "pay", "pay");
    assert_eq!(read_by(&run(&r), &test), [(of_all, "inferred")]);
}

/// What a file imports chooses among guesses. It takes nothing from what is certain.
#[test]
fn an_import_changes_no_table_that_is_certain() {
    let mut r = Repo::new();
    r.file("migrations/0001_init.sql", "migrations");
    r.creates("migrations/0001_init.sql", "orders");
    r.file("src/models.py", "src");
    r.table_class("src/models.py", "Order", "orders", true);
    let load = reader(&mut r, "worker/run.py", "worker", "orders");
    r.import("worker/run.py", "src.models", "Order", "Order");
    let orders = table_id_in("migrations:migrations", "orders");
    assert_eq!(read_by(&run(&r), &load), [(orders, "static")]);
    // The own service has one: that is meant, whatever is imported.
    r.file("worker/db/schema.sql", "worker");
    r.creates("worker/db/schema.sql", "orders");
    let own = table_id_in("migrations:worker/db", "orders");
    assert_eq!(read_by(&run(&r), &load), [(own, "static")]);
}

#[test]
fn a_class_is_joined_to_the_table_of_the_database_that_the_services_share() {
    let mut r = Repo::new();
    r.file("migrations/0001_init.sql", "migrations");
    r.creates("migrations/0001_init.sql", "orders");
    r.file("src/models.py", "src");
    r.table_class("src/models.py", "Order", "orders", true);
    let res = run(&r);
    assert_eq!(res.schema.databases.len(), 1);
    let orders = &res.schema.databases[0].tables[0];
    assert_eq!(orders.models.len(), 1, "{orders:#?}");
    // The table of a service that does more is not taken for the one of the class.
    r.file("migrations/tool/run.py", "migrations");
    r.function("migrations/tool/run.py", "main");
    assert_eq!(run(&r).schema.databases.len(), 2);
}

#[test]
fn of_several_databases_the_nearest_is_a_guess() {
    let mut r = Repo::new();
    for path in ["apps/web/db/1.sql", "apps/admin/db/1.sql", "tools/db/1.sql"] {
        r.file(path, "shop");
        r.creates(path, "users");
    }
    let web = reader(&mut r, "apps/web/src/users.ts", "shop", "users");
    let tools = reader(&mut r, "tools/run.ts", "shop", "users");
    // Another service: the folders decide there too.
    let admin = reader(&mut r, "apps/admin/jobs/clean.ts", "jobs", "users");
    let res = run(&r);
    for (symbol, database) in [(&web, "apps/web/db"), (&tools, "tools/db"), (&admin, "apps/admin/db")] {
        let table = table_id_in(&format!("migrations:{database}"), "users");
        assert_eq!(read_by(&res, symbol), [(table, "inferred")], "{database}");
    }
}

#[test]
fn what_counts_only_of_a_described_table() {
    let mut r = Repo::new();
    for path in ["db/1.sql", "src/store.rs"] {
        r.file(path, "shop");
    }
    for table in ["items", "audit.events"] {
        r.creates("db/1.sql", table);
    }
    let mut uses = |name: &str, literal: bool| {
        let symbol = r.function("src/store.rs", &format!("f{}", r.input.symbols.len()));
        r.fact(&symbol, fact::DB_READ, name, described::COUNTS, 7, literal);
        symbol
    };
    let id = |name: &str| table_id_in("migrations:db", name);
    let cases = [
        ("items", false, Some((id("items"), "inferred"))),
        // Whatever else the fact says, it is a guess.
        ("items", true, Some((id("items"), "inferred"))),
        // The only one of the name, in a schema that nobody wrote.
        ("events", false, Some((id("audit.events"), "inferred"))),
        ("drafts", false, None),
    ];
    let symbols: Vec<String> = cases.iter().map(|(name, literal, _)| uses(name, *literal)).collect();
    let res = run(&r);
    for ((name, _, expected), symbol) in cases.iter().zip(&symbols) {
        let expected: Vec<_> = expected.clone().into_iter().collect();
        assert_eq!(read_by(&res, symbol), expected, "{name}");
    }
    assert_eq!(res.stats.counts.get("READS_FROM/external"), Some(&1));
}

#[test]
fn a_word_that_no_database_but_several_have_is_a_guess_too() {
    let mut r = Repo::new();
    for n in 0..17 {
        let path = format!("tenants/t{n}/1.sql");
        r.file(&path, "shop");
        r.creates(&path, "orders");
    }
    r.file("src/store.rs", "shop");
    let load = r.function("src/store.rs", "load");
    r.fact(&load, fact::DB_READ, "orders", described::COUNTS, 7, false);
    // It is a table, though nothing says of which of the many.
    assert_eq!(read_by(&run(&r), &load), [(table_id("orders"), "inferred")]);
}

#[test]
fn a_folder_for_each_dialect_gives_an_edge_to_each() {
    let mut r = Repo::new();
    for dialect in ["sqlite", "postgres"] {
        let path = format!("migrations/{dialect}/1.sql");
        r.file(&path, "shop");
        r.creates(&path, "orders");
    }
    let load = reader(&mut r, "src/orders.rs", "shop", "orders");
    let fill = r.id_of_module("migrations/sqlite/1.sql");
    r.fact(&fill, fact::DB_WRITE, "orders", "", 40, true);
    let res = run(&r);
    let id = |dialect: &str| table_id_in(&format!("migrations:migrations/{dialect}"), "orders");
    let each = sorted(vec![(id("sqlite"), "inferred"), (id("postgres"), "inferred")]);
    assert_eq!(read_by(&res, &load), each);
    // A statement among the migrations of one of them is about that one.
    assert_eq!(touched(&res, EdgeType::WritesTo, &fill), [(id("sqlite"), "inferred")]);
}

#[test]
fn more_than_sixteen_equally_near_say_nothing() {
    for (count, is_known) in [(16, true), (17, false)] {
        let mut r = Repo::new();
        for n in 0..count {
            let path = format!("tenants/t{n}/1.sql");
            r.file(&path, "shop");
            r.creates(&path, "orders");
        }
        let load = reader(&mut r, "src/orders.rs", "shop", "orders");
        let found = read_by(&run(&r), &load);
        if is_known {
            assert_eq!(found.len(), 16);
            assert!(found.iter().all(|(_, method)| *method == "inferred"));
        } else {
            // One of them is meant, so nothing is certain of one that is in none.
            assert_eq!(found, [(table_id("orders"), "inferred")], "known by its name only");
        }
    }
}

#[test]
fn a_table_that_is_not_certain_is_never_read_for_certain() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    r.creates("db/1.sql", "orders").certain = false;
    let load = reader(&mut r, "src/a.go", "shop", "orders");
    let res = run(&r);
    let table = table_id_in("migrations:db", "orders");
    expect(&res, EdgeType::ReadsFrom, &load, &table, "inferred", 0.50);
}

// ---------------------------------------------------------------------------
// Properties of a context class
// ---------------------------------------------------------------------------

/// `DbSet<class> property` in `path`: the reader knows no name for the table but
/// that of the property.
fn property(r: &mut Repo, path: &str, property: &str, class: &str, line: i64) {
    let context = r.id_of_module(path);
    r.fact(&context, fact::TABLE_MODEL, property, property, line, false);
    r.target(class);
}

/// `context.property`, read in `path`.
fn reads_property(r: &mut Repo, path: &str, service: &str, name: &str) -> String {
    let symbol = reader(r, path, service, name);
    r.input.facts.last_mut().expect("the read").literal = false;
    symbol
}

#[test]
fn a_property_of_a_context_is_the_table_of_its_class() {
    let mut r = Repo::new();
    for path in [
        "Shop/Data/ShopContext.cs",
        "Shop/Data/OrderMap.cs",
        "Shop/Model/Order.cs",
    ] {
        r.file(path, "Shop");
    }
    r.file("Shop/Migrations/20240101_Init.cs", "Shop");
    r.creates("Shop/Migrations/20240101_Init.cs", "shop_orders");
    r.creates("Shop/Migrations/20240101_Init.cs", "Notes");
    let order = r.class("Shop/Model/Order.cs", "Order");
    property(&mut r, "Shop/Data/ShopContext.cs", "Orders", "Order", 12);
    property(&mut r, "Shop/Data/ShopContext.cs", "Notes", "Note", 13);
    // Another file says how the table is called.
    let map = r.class("Shop/Data/OrderMap.cs", "OrderMap");
    r.fact(&map, fact::TABLE_MODEL, "shop_orders", "", 8, true);
    r.target("Order");
    let load = reads_property(&mut r, "Shop/Api/Orders.cs", "Shop", "Orders");
    let notes = reads_property(&mut r, "Shop/Api/Notes.cs", "Shop", "Notes");
    let unknown = reads_property(&mut r, "Shop/Api/Drafts.cs", "Shop", "Drafts");
    // SQL text names a table and no property.
    let sql = reader(&mut r, "Shop/Api/Sql.cs", "Shop", "Orders");
    let res = run(&r);
    let table = |name: &str| table_id_in("migrations:Shop/Migrations", name);
    assert_eq!(read_by(&res, &load), [(table("shop_orders"), "inferred")]);
    // Without another name the table is called like the property.
    assert_eq!(read_by(&res, &notes), [(table("Notes"), "inferred")]);
    assert_eq!(read_by(&res, &unknown), [(table_id("Drafts"), "inferred")]);
    assert_eq!(read_by(&res, &sql), [(table_id("Orders"), "static")]);
    // The class stands for the one table, and not for one called like the property.
    assert_eq!(read_by(&res, &order), [(table("shop_orders"), "inferred")]);
}

#[test]
fn a_property_of_another_language_is_not_meant() {
    let mut r = Repo::new();
    r.file("Data/ShopContext.cs", "shop");
    property(&mut r, "Data/ShopContext.cs", "orders", "Order", 12);
    r.input.facts[0].key = "shop_orders".into();
    let load = reads_property(&mut r, "src/orders.ts", "shop", "orders");
    let res = run(&r);
    assert_eq!(read_by(&res, &load), [(table_id("orders"), "inferred")]);
}

#[test]
fn of_several_contexts_the_nearest_is_meant_and_none_among_those_of_other_projects() {
    let mut r = Repo::new();
    for (path, service, table) in [
        ("Shop/Data/ShopContext.cs", "Shop", "shop_orders"),
        ("Shop/Data/OldContext.cs", "Shop", "old_orders"),
        ("Billing/Data/BillingContext.cs", "Billing", "billing_orders"),
        ("Stock/Data/StockContext.cs", "Stock", "stock_orders"),
    ] {
        r.file(path, service);
        property(&mut r, path, "Orders", "Order", 12);
        let said = r.input.facts.last_mut().expect("the property");
        (said.key, said.literal) = (table.into(), true);
    }
    let billing = reads_property(&mut r, "Billing/Api/Orders.cs", "Billing", "Orders");
    let shop = reads_property(&mut r, "Shop/Api/Orders.cs", "Shop", "Orders");
    let web = reads_property(&mut r, "Web/Orders.cs", "Web", "Orders");
    let res = run(&r);
    assert_eq!(read_by(&res, &billing), [(table_id("billing_orders"), "inferred")]);
    // Two contexts of one project: nothing in the file says which.
    let both = vec![
        (table_id("shop_orders"), "inferred"),
        (table_id("old_orders"), "inferred"),
    ];
    assert_eq!(read_by(&res, &shop), sorted(both));
    assert!(read_by(&res, &web).is_empty(), "three projects have one");
    assert_eq!(res.stats.counts.get("READS_FROM/ambiguous"), Some(&1));
    assert!(res.nodes.iter().all(|n| n.name != "Orders"), "no table is called so");
}

#[test]
fn contexts_of_one_table_are_no_choice() {
    let mut r = Repo::new();
    for path in ["Shop/ShopContext.cs", "Billing/BillingContext.cs"] {
        r.file(path, "src");
        property(&mut r, path, "Orders", "Order", 12);
    }
    let load = reads_property(&mut r, "Web/Orders.cs", "web", "Orders");
    assert_eq!(read_by(&run(&r), &load), [(table_id("Orders"), "inferred")]);
}

// ---------------------------------------------------------------------------
// Model classes
// ---------------------------------------------------------------------------

#[test]
fn two_classes_of_two_databases_are_two_tables_of_one_name() {
    let mut r = Repo::new();
    for service in ["orders", "billing"] {
        let (model, migration) = (format!("{service}/models.py"), format!("{service}/db/1.sql"));
        r.file(&model, service);
        r.file(&migration, service);
        r.creates(&migration, "customers");
        let class = r.class(&model, "Customer");
        r.fact(&class, fact::TABLE_MODEL, "customers", "", 5, true);
        r.file(&format!("{service}/jobs.py"), service);
        r.import(&format!("{service}/jobs.py"), ".models", "Customer", "Customer");
        let job = r.function(&format!("{service}/jobs.py"), "run_all");
        r.reads(&job, "Customer", 9);
        let user = r.function(&format!("{service}/jobs.py"), "make");
        r.call(&user, "", "Customer", 14);
    }
    let shared = r.file("tools/export.go", "tools");
    r.reads(&shared, "Customer", 3);
    let res = run(&r);
    for service in ["orders", "billing"] {
        let table = table_id_in(&format!("migrations:{service}/db"), "customers");
        for (symbol, method) in [
            ("models.Customer", "static"),
            ("jobs.run_all", "static"),
            ("jobs.make", "inferred"),
        ] {
            let id = r.id(&format!("{service}.{symbol}"));
            assert_eq!(read_by(&res, &id), [(table.clone(), method)], "{service} {symbol}");
        }
    }
    assert!(read_by(&res, &shared).is_empty(), "no class of Go is called so");
    assert_eq!(res.stats.total(EdgeType::DependsOn), 0, "each has its own table");
}

#[test]
fn a_class_found_by_name_can_stand_for_two_tables_of_one_name() {
    let mut r = Repo::new();
    for service in ["orders", "billing"] {
        r.file(&format!("{service}/user.go"), service);
        r.table_class(&format!("{service}/user.go"), "User", "users", true);
    }
    r.file("tools/audit.go", "tools");
    let audit = r.function("tools/audit.go", "Audit");
    r.reads(&audit, "User", 10);
    let res = run(&r);
    // By the name of the table alone the two would be one, and no choice.
    assert!(read_by(&res, &audit).is_empty());
    assert_eq!(res.stats.counts.get("READS_FROM/ambiguous"), Some(&1));
}

#[test]
fn a_class_has_the_schema_that_its_table_is_written_with() {
    let mut r = Repo::new();
    r.file("shop/item.go", "shop");
    let item = r.class("shop/item.go", "Item");
    // The fact has the name without its schema, the site has all of it.
    r.fact(&item, fact::TABLE_MODEL, "items", "", 5, true);
    r.table_class("shop/item.go", "Item", "stock.items", true);
    let load = r.function("shop/item.go", "Load");
    r.reads(&load, "Item", 20);
    let res = run(&r);
    let table = table_called(&res, "stock.items");
    assert_eq!(read_by(&res, &item), [(table.clone(), "static")]);
    assert_eq!(read_by(&res, &load), [(table, "static")]);
}

#[test]
fn a_configuration_in_another_file_names_the_table_of_a_class() {
    let mut r = Repo::new();
    for path in [
        "Data/ShopContext.cs",
        "Data/OrderMap.cs",
        "Model/Order.cs",
        "Api/Orders.cs",
    ] {
        r.file(path, "shop");
    }
    r.class("Model/Order.cs", "Order");
    // The table of the property, by the rule, and the one that is written.
    for (path, table, certain) in [
        ("Data/ShopContext.cs", "Orders", false),
        ("Data/OrderMap.cs", "shop_orders", true),
    ] {
        r.table_class(path, "Order", table, certain);
        def(r.input.schema.last_mut().expect("the class")).includes = vec!["Order".into()];
    }
    let api = r.class("Api/Orders.cs", "OrdersController");
    r.reads(&api, "Order", 30);
    let res = run(&r);
    assert_eq!(read_by(&res, &api), [(table_called(&res, "shop_orders"), "inferred")]);
}

// ---------------------------------------------------------------------------
// Foreign keys
// ---------------------------------------------------------------------------

fn refers(res: &Resolved, from: &str, to: &str) -> Option<(String, String, i64)> {
    let e = edge(res, EdgeType::RefersTo, from, to)?;
    let confidence = if e.method == "static" { 0.90 } else { 0.50 };
    assert_eq!(e.confidence, confidence);
    Some((e.method.clone(), e.evidence_file.clone(), e.start_line))
}

#[test]
fn a_foreign_key_is_an_edge_between_tables() {
    let mut r = Repo::new();
    let path = "db/1.sql";
    r.file(path, "shop");
    r.creates(path, "customers");
    r.creates(path, "auth.staff");
    r.creates(path, "drafts").certain = false;
    let orders = r.creates(path, "orders");
    orders.line = 20;
    let mut guessed = foreign(&["seller_id"], "public.Customers");
    guessed.guessed = true;
    let mut written = foreign(&["customer_id"], "\"customers\"");
    written.line = 23;
    let mut later = foreign(&["payer_id"], "customers");
    later.line = 24;
    def(orders).keys = vec![
        guessed,
        written,
        later,
        foreign(&["staff_id"], "staff"),
        foreign(&["draft_id"], "drafts"),
        foreign(&["gone_id"], "gone"),
        Key {
            kind: KeyKind::Unique,
            ..foreign(&["id"], "nothing")
        },
    ];
    let categories = r.creates(path, "categories");
    categories.line = 40;
    def(categories).keys = vec![foreign(&["parent_id"], "categories")];
    let res = run(&r);
    let id = |name: &str| table_id_in("migrations:db", name);
    let at = |method: &str, line: i64| Some((method.to_string(), path.to_string(), line));
    // One edge for three keys: the first of the sure ones is its evidence.
    assert_eq!(refers(&res, &id("orders"), &id("customers")), at("static", 23));
    // A schema that is not written, and a table that may not be there.
    assert_eq!(refers(&res, &id("orders"), &id("auth.staff")), at("inferred", 20));
    assert_eq!(refers(&res, &id("orders"), &id("drafts")), at("inferred", 20));
    // A table can refer to itself.
    assert_eq!(refers(&res, &id("categories"), &id("categories")), at("static", 40));
    assert_eq!(
        res.stats.total(EdgeType::RefersTo),
        5,
        "four edges and one without a target"
    );
    assert_eq!(res.stats.counts.get("REFERS_TO/external"), Some(&1));
}

#[test]
fn a_key_that_names_a_class_of_no_table_is_no_edge() {
    let mut r = Repo::new();
    r.file("db/models.py", "shop");
    r.table_class("db/models.py", "Order", "orders", true);
    let mut key = foreign(&["customer_id"], "Customer");
    key.to.as_mut().expect("a reference").by_type = true;
    def(&mut r.input.schema[0]).keys = vec![key];
    // A table called like the class is not what the key says.
    r.table_class("db/models.py", "Other", "customer", true);
    let res = run(&r);
    assert_eq!(res.stats.counts.get("REFERS_TO/external"), Some(&1));
    assert_eq!(res.edges.len(), 0);
}

#[test]
fn a_key_finds_a_table_in_another_database_of_its_service_only() {
    let mut r = Repo::new();
    for (path, service, table) in [
        ("shop/core/1.sql", "shop", "customers"),
        ("billing/db/1.sql", "billing", "customers"),
        ("billing/db/1.sql", "billing", "invoices"),
    ] {
        if r.input.files.iter().all(|f| f.path != path) {
            r.file(path, service);
        }
        r.creates(path, table);
    }
    r.file("shop/orders/1.sql", "shop");
    def(r.creates("shop/orders/1.sql", "orders")).keys = vec![
        foreign(&["customer_id"], "customers"),
        foreign(&["invoice_id"], "invoices"),
    ];
    let res = run(&r);
    let orders = table_id_in("migrations:shop/orders", "orders");
    let customers = table_id_in("migrations:shop/core", "customers");
    expect(&res, EdgeType::RefersTo, &orders, &customers, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::RefersTo, &orders).len(), 1);
}

#[test]
fn a_key_of_a_class_may_lead_to_the_database_the_services_share() {
    let mut r = Repo::new();
    r.file("migrations/1.sql", "migrations");
    r.creates("migrations/1.sql", "customers");
    for service in ["billing", "orders"] {
        let path = format!("{service}/models.py");
        r.file(&path, service);
        let class = r.class(&path, "Bill");
        let mut def = TableDef {
            name: format!("{service}_bills"),
            type_name: "Bill".into(),
            ..TableDef::default()
        };
        def.keys = vec![foreign(&["customer_id"], "customers")];
        r.says(&path, SchemaSource::Model, true, SchemaOp::CreateTable(def))
            .symbol_id = class;
    }
    let res = run(&r);
    let customers = table_id_in("migrations:migrations", "customers");
    for service in ["billing", "orders"] {
        let bills = table_id_in(&format!("models:{service}"), &format!("{service}_bills"));
        expect(&res, EdgeType::RefersTo, &bills, &customers, "inferred", 0.50);
    }
}

#[test]
fn what_a_view_reads_is_read_where_the_view_is_written() {
    let mut r = Repo::new();
    for path in ["db/1.sql", "db/2.sql", "tests/views.sql"] {
        r.file(path, "shop");
    }
    r.creates("db/1.sql", "people");
    let (real, tested) = (r.function("db/2.sql", "views"), r.function("tests/views.sql", "more"));
    for (path, owner) in [("db/2.sql", &real), ("tests/views.sql", &tested)] {
        let op = SchemaOp::View {
            name: "active_people".into(),
            reads: vec!["people".into(), "gone".into()],
        };
        r.says(path, SchemaSource::Migration, true, op).symbol_id = owner.clone();
    }
    let res = run(&r);
    let people = table_id_in("migrations:db", "people");
    expect(&res, EdgeType::ReadsFrom, &real, &people, "static", 0.90);
    expect(&res, EdgeType::ReadsFrom, &real, &table_id("gone"), "static", 0.90);
    assert_eq!(res.stats.total(EdgeType::ReadsFrom), 2, "a view of a test is none");
    assert_eq!(res.schema.databases.len(), 1);
    assert_eq!(res.schema.databases[0].tables.len(), 1, "a view is no table");
}

#[test]
fn a_key_is_shown_where_it_is_written() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    r.file("db/2.sql", "shop");
    r.creates("db/1.sql", "customers");
    r.creates("db/1.sql", "products");
    let orders = r.creates("db/1.sql", "orders");
    orders.line = 30;
    def(orders).columns = vec![
        ColumnDef {
            name: "Customer_Id".into(),
            line: 33,
            certain: true,
            ..ColumnDef::default()
        },
        ColumnDef {
            name: "product_id".into(),
            certain: true,
            ..ColumnDef::default()
        },
    ];
    // No line of its own: that of its first column, and else of the table.
    def(orders).keys = vec![
        foreign(&["customer_id"], "customers"),
        foreign(&["product_id"], "products"),
    ];
    // A key that a later file adds.
    r.creates("db/1.sql", "payments").line = 50;
    let mut key = foreign(&["order_id"], "orders");
    key.line = 4;
    let op = SchemaOp::AddKey {
        table: "payments".into(),
        key,
    };
    r.says("db/2.sql", SchemaSource::Migration, true, op);
    let res = run(&r);
    let id = |name: &str| table_id_in("migrations:db", name);
    let line = |from: &str, to: &str| refers(&res, &id(from), &id(to)).expect("a key").2;
    assert_eq!(line("orders", "customers"), 33);
    assert_eq!(line("orders", "products"), 30);
    assert_eq!(line("payments", "orders"), 4);
}

// ---------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------

#[test]
fn services_depend_on_each_other_through_a_table_they_really_share() {
    let mut r = Repo::new();
    for service in ["orders", "billing"] {
        let path = format!("{service}/db/1.sql");
        r.file(&path, service);
        // Each has one of its own.
        r.creates(&path, "customers");
    }
    r.creates("orders/db/1.sql", "orders");
    r.file("orders/app.go", "orders");
    r.file("billing/app.go", "billing");
    r.file("reports/app.go", "reports");
    let save = r.function("orders/app.go", "save");
    let bill = r.function("billing/app.go", "bill");
    let report = r.function("reports/app.go", "report");
    r.fact(&save, fact::DB_WRITE, "customers", "", 5, true);
    r.fact(&bill, fact::DB_READ, "customers", "", 6, true);
    r.fact(&save, fact::DB_WRITE, "orders", "", 7, true);
    r.fact(&report, fact::DB_READ, "orders", "", 8, true);
    // No database has this one: only the name is the same.
    r.fact(&save, fact::DB_WRITE, "events", "", 9, true);
    r.fact(&bill, fact::DB_READ, "events", "", 10, true);
    let res = run(&r);
    let on_orders = |service: &str| edge(&res, EdgeType::DependsOn, &service_id(service), &service_id("orders"));
    let shared = on_orders("reports").expect("one table");
    // `reports` can have a database of its own that nothing here describes.
    assert_eq!((shared.method.as_str(), shared.start_line), ("inferred", 8));
    let named = on_orders("billing").expect("one name");
    assert_eq!((named.method.as_str(), named.start_line), ("inferred", 10));
    assert_eq!(res.stats.total(EdgeType::DependsOn), 2);
}

// ---------------------------------------------------------------------------
// Size
// ---------------------------------------------------------------------------

/// Every table has the name all the others have, so whoever went over the tables
/// for a fact, or over the facts for a class, would take minutes.
#[test]
fn two_thousand_tables_and_twenty_thousand_facts_are_quick() {
    let mut r = Repo::new();
    for n in 0..2_000 {
        let path = format!("svc{n}/db/1.sql");
        let module = r.file(&path, &format!("svc{n}"));
        let keys = vec![foreign(&["parent_id"], "orders"); 3];
        def(r.creates(&path, "orders")).keys = keys;
        let seq = n as i64;
        for line in 0..10 {
            let literal = line % 2 == 0;
            r.input.facts.push(argus_core::FactSite {
                id: format!("{n}:{line}"),
                symbol_id: module.clone(),
                file_path: path.clone(),
                kind: if line < 9 { fact::DB_READ } else { fact::TABLE_MODEL }.into(),
                key: if line < 8 { "orders" } else { "Orders" }.into(),
                detail: if line < 9 { "" } else { "orders" }.into(),
                target: if line < 9 { "" } else { "Order" }.into(),
                line: seq + line,
                end_line: seq + line,
                literal,
            });
        }
    }
    let start = std::time::Instant::now();
    let res = argus_resolve::resolve(&r.input);
    let took = start.elapsed();
    assert_eq!(res.stats.get(EdgeType::ReadsFrom, "static"), 2_000);
    assert_eq!(res.stats.get(EdgeType::RefersTo, "static"), 2_000);
    assert!(took.as_secs() < 20, "{took:?}");
}

// ---------------------------------------------------------------------------
// Graph databases
// ---------------------------------------------------------------------------

/// One function in `path` whose Cypher reads the label or type `name`.
fn cypher_reader(r: &mut Repo, path: &str, name: &str) -> String {
    r.file(path, "shop");
    let symbol = r.function(path, "find");
    r.fact(&symbol, fact::DB_READ, name, described::SURE, 4, true);
    symbol
}

#[test]
fn a_label_that_nothing_describes_is_a_table_of_its_own() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    r.creates("db/1.sql", "users");
    r.creates("db/1.sql", "user");
    let find = cypher_reader(&mut r, "src/graph.py", ":User");
    let res = run(&r);
    // Never a table of SQL, whatever its name.
    assert_eq!(read_by(&res, &find), [(table_id(":User"), "inferred")]);
    let node = node(&res, NodeLabel::DbTable, &table_id(":User"));
    assert_eq!((node.name.as_str(), node.kind.as_str()), (":User", ""));
    assert_ne!(table_id(":User"), table_id("user"));
}

#[test]
fn a_described_label_or_type_is_the_one_meant() {
    let mut r = Repo::new();
    r.file("db/1.sql", "shop");
    r.creates("db/1.sql", "users");
    r.file("graph/V1__init.cypher", "shop");
    r.creates("graph/V1__init.cypher", ":User");
    r.creates("graph/V1__init.cypher", "[:FOLLOWS]");
    let find = cypher_reader(&mut r, "src/graph.py", ":User");
    r.fact(&find, fact::DB_READ, "[:FOLLOWS]", described::SURE, 5, true);
    // Labels are told apart by case, as the database does.
    let other = cypher_reader(&mut r, "src/other.py", ":user");
    let res = run(&r);
    let graph = "migrations:graph";
    assert_eq!(
        read_by(&res, &find),
        sorted(vec![
            (table_id_in(graph, ":User"), "static"),
            (table_id_in(graph, "[:FOLLOWS]"), "static"),
        ])
    );
    assert_eq!(read_by(&res, &other), [(table_id(":user"), "inferred")]);
    assert_ne!(table_id_in(graph, ":User"), table_id_in(graph, ":user"));
}
