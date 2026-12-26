//! Facts that name another symbol: the model class of a table, and the handler
//! of a route that is registered somewhere else.

use crate::support::*;
use argus_core::{endpoint_id, fact, kind, table_id, EdgeType, NodeLabel, Resolved};

fn counted(res: &Resolved, key: &str) -> usize {
    res.stats.counts.get(key).copied().unwrap_or(0)
}

/// The tables a symbol reads, with the method of each edge.
fn read_by(res: &Resolved, symbol: &str) -> Vec<(String, &'static str, f64)> {
    edges_from(res, EdgeType::ReadsFrom, symbol)
        .iter()
        .map(|e| {
            let method = if e.method == "static" { "static" } else { "inferred" };
            (e.to.clone(), method, e.confidence)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Model classes
// ---------------------------------------------------------------------------

#[test]
fn a_model_class_of_the_same_file_names_its_table() {
    let mut r = Repo::new();
    r.file("app/orders.py", "app");
    let order = r.class("app/orders.py", "Order");
    r.fact(&order, fact::TABLE_MODEL, "shop_orders", "", 2, true);
    let reader = r.function("app/orders.py", "list_orders");
    r.reads(&reader, "Order", 30);
    let writer = r.function("app/orders.py", "add_order");
    r.fact(&writer, fact::DB_WRITE, "", "", 40, true);
    r.target("Order");
    let res = run(&r);
    let table = table_id("shop_orders");
    let e = expect(&res, EdgeType::ReadsFrom, &reader, &table, "static", 0.90);
    assert_eq!((e.evidence_file.as_str(), e.start_line), ("app/orders.py", 30));
    expect(&res, EdgeType::WritesTo, &writer, &table, "static", 0.90);
    assert_eq!(node(&res, NodeLabel::DbTable, &table).name, "shop_orders");
}

#[test]
fn a_model_class_is_found_through_an_import() {
    let mut r = Repo::new();
    r.file("app/models.py", "app");
    r.file("app/service.py", "app");
    let order = r.class("app/models.py", "Order");
    r.fact(&order, fact::TABLE_MODEL, "orders", "", 2, true);
    r.import("app/service.py", "app.models", "Order", "OrderModel");
    r.import("app/service.py", "app", "models", "models");
    let a = r.function("app/service.py", "a");
    let b = r.function("app/service.py", "b");
    let c = r.function("app/service.py", "c");
    r.reads(&a, "OrderModel", 30);
    r.reads(&b, "models.Order", 40);
    r.reads(&c, "models.Nothing", 50);
    let res = run(&r);
    expect(&res, EdgeType::ReadsFrom, &a, &table_id("orders"), "static", 0.90);
    expect(&res, EdgeType::ReadsFrom, &b, &table_id("orders"), "static", 0.90);
    assert!(read_by(&res, &c).is_empty());
    assert_eq!(counted(&res, "READS_FROM/external"), 1);
}

#[test]
fn a_table_that_is_a_value_and_no_symbol_is_found_through_its_exports() {
    let mut r = Repo::new();
    for path in ["web/db/schema.ts", "web/db/index.ts", "web/src/orders.ts"] {
        r.file(path, "web");
    }
    r.table_class("web/db/schema.ts", "orders", "shop_orders", true);
    r.import("web/db/index.ts", "./schema", "*", "*");
    r.import("web/src/orders.ts", "../db", "orders", "orders");
    r.import("web/src/orders.ts", "../db", "*", "tables");
    let a = r.function("web/src/orders.ts", "a");
    let b = r.function("web/src/orders.ts", "b");
    r.reads(&a, "orders", 30);
    r.reads(&b, "tables.orders", 40);
    let res = run(&r);
    expect(
        &res,
        EdgeType::ReadsFrom,
        &a,
        &table_called(&res, "shop_orders"),
        "static",
        0.90,
    );
    expect(
        &res,
        EdgeType::ReadsFrom,
        &b,
        &table_called(&res, "shop_orders"),
        "static",
        0.90,
    );
}

#[test]
fn a_class_found_by_its_name_alone_is_inferred() {
    let mut r = Repo::new();
    r.file("src/domain/Owner.java", "shop");
    r.file("src/web/OwnerRepository.java", "shop");
    r.file("src/web/Pets.java", "shop");
    let owner = r.class("src/domain/Owner.java", "Owner");
    r.fact(&owner, fact::TABLE_MODEL, "owners", "", 5, true);
    let repository = r.class("src/web/OwnerRepository.java", "OwnerRepository");
    r.reads(&repository, "Owner", 30);
    let pets = r.class("src/web/Pets.java", "Pets");
    r.reads(&pets, "Pet", 30);
    let res = run(&r);
    expect(
        &res,
        EdgeType::ReadsFrom,
        &repository,
        &table_id("owners"),
        "inferred",
        0.50,
    );
    assert!(read_by(&res, &pets).is_empty(), "no class of that name");
}

#[test]
fn several_classes_of_one_name_give_no_edge() {
    let mut r = Repo::new();
    for (folder, table) in [("a", "a_users"), ("b", "b_users")] {
        let path = format!("{folder}/User.java");
        r.file(&path, folder);
        let class = r.class(&path, "User");
        r.fact(&class, fact::TABLE_MODEL, table, "", 2, true);
    }
    r.file("a/Users.java", "a");
    r.file("c/Audit.java", "c");
    let near = r.class("a/Users.java", "Users");
    let far = r.class("c/Audit.java", "Audit");
    let package = r.class("c/Audit.java", "Named");
    r.reads(&near, "User", 10);
    r.reads(&far, "User", 10);
    r.reads(&package, "shop.b.User", 20);
    let res = run(&r);
    // A package of Java sees its own classes without an import.
    assert_eq!(read_by(&res, &near), [(table_id("a_users"), "inferred", 0.50)]);
    assert!(read_by(&res, &far).is_empty());
    assert_eq!(read_by(&res, &package), [(table_id("b_users"), "inferred", 0.50)]);
    assert_eq!(counted(&res, "READS_FROM/ambiguous"), 1);
}

#[test]
fn two_classes_of_one_table_are_no_choice() {
    let mut r = Repo::new();
    for path in ["a/user.go", "b/user.go", "c/audit.go"] {
        r.file(path, "x");
    }
    r.table_class("a/user.go", "User", "users", true);
    r.table_class("b/user.go", "User", "Users", true);
    let audit = r.function("c/audit.go", "Audit");
    r.reads(&audit, "User", 10);
    let res = run(&r);
    assert_eq!(read_by(&res, &audit), [(table_called(&res, "users"), "inferred", 0.50)]);
}

#[test]
fn a_class_that_is_no_model_hides_one_of_its_name() {
    let mut r = Repo::new();
    for path in ["app/models.py", "app/view.py", "app/forms.py", "app/form_view.py"] {
        r.file(path, "app");
    }
    r.table_class("app/models.py", "Order", "orders", true);
    r.class("app/view.py", "Order");
    r.class("app/forms.py", "Order");
    r.import("app/form_view.py", "app.forms", "Order", "Order");
    let a = r.function("app/view.py", "a");
    let b = r.function("app/form_view.py", "b");
    r.reads(&a, "Order", 30);
    r.reads(&b, "Order", 30);
    let res = run(&r);
    assert!(read_by(&res, &a).is_empty() && read_by(&res, &b).is_empty());
    assert_eq!(counted(&res, "READS_FROM/external"), 2);
}

#[test]
fn an_edge_is_not_surer_than_the_name_of_the_table() {
    let mut r = Repo::new();
    r.file("m/order.py", "m");
    let order = r.class("m/order.py", "Order");
    // `Order` -> `order`: the rule of a framework, not written anywhere.
    r.fact(&order, fact::TABLE_MODEL, "order", "", 2, false);
    let a = r.function("m/order.py", "a");
    r.reads(&a, "Order", 30);
    let res = run(&r);
    assert_eq!(read_by(&res, &a), [(table_id("order"), "inferred", 0.50)]);
    // Written somewhere else after all: that one counts.
    r.table_class("m/order.py", "Order", "shop_order", true);
    let res = run(&r);
    let table = table_called(&res, "shop_order");
    assert_eq!(read_by(&res, &a), [(table.clone(), "static", 0.90)]);
    // And then the class has no table that is called by the rule.
    assert_eq!(read_by(&res, &order), [(table.clone(), "static", 0.90)]);
    // A guess of the reader that this is a read at all.
    r.input.facts.last_mut().expect("the read").literal = false;
    assert_eq!(read_by(&run(&r), &a), [(table, "inferred", 0.50)]);
}

#[test]
fn a_class_of_the_tests_or_of_another_language_is_not_meant() {
    let mut r = Repo::new();
    r.test_file("tests/models.py", "app");
    r.file("app/models.go", "app");
    r.file("app/service.py", "app");
    r.test_file("tests/test_service.py", "app");
    r.table_class("tests/models.py", "Order", "fake_orders", true);
    r.table_class("app/models.go", "Order", "orders", true);
    let service = r.function("app/service.py", "service");
    let test = r.function("tests/test_service.py", "test_service");
    r.reads(&service, "Order", 30);
    r.reads(&test, "Order", 30);
    let res = run(&r);
    assert!(read_by(&res, &service).is_empty());
    assert_eq!(
        read_by(&res, &test),
        [(table_called(&res, "fake_orders"), "inferred", 0.50)]
    );
}

#[test]
fn a_call_like_one_on_a_table_is_certain_when_the_import_leads_to_one() {
    let mut r = Repo::new();
    r.file("web/schema.ts", "web");
    r.table_class("web/schema.ts", "orders", "shop_orders", true);
    r.table_class("web/schema.ts", "items", "shop_items", false);
    r.file("web/orders.ts", "web");
    r.import("web/orders.ts", "./schema", "orders", "orders");
    r.import("web/orders.ts", "./schema", "items", "items");
    r.file("web/other.ts", "web");
    let found = |r: &Repo, symbol: &str| {
        let res = run(r);
        let of = |(id, method, prov)| (node(&res, NodeLabel::DbTable, id).name.clone(), method, prov);
        read_by(&res, symbol)
            .iter()
            .map(|(id, m, p)| of((id, *m, *p)))
            .collect::<Vec<_>>()
    };
    for (path, object, table, expected) in [
        ("web/orders.ts", "orders", "shop_orders", ("static", 0.90)),
        // The name of this table is made by a rule.
        ("web/orders.ts", "items", "shop_items", ("inferred", 0.50)),
        // Nothing but the name leads to this one.
        ("web/other.ts", "orders", "shop_orders", ("inferred", 0.50)),
    ] {
        let load = r.function(path, &format!("load_{object}"));
        r.fact(&load, fact::DB_READ, "", fact::BY_SHAPE, 30, false);
        r.target(object);
        assert_eq!(
            found(&r, &load),
            [(table.to_string(), expected.0, expected.1)],
            "{path} {object}"
        );
    }
}

#[test]
fn a_class_of_a_snapshot_is_found_from_any_language() {
    let mut r = Repo::new();
    r.file("db/schema.prisma", "web");
    r.file("web/orders.ts", "web");
    r.table_class("db/schema.prisma", "OrderItem", "order_items", true);
    r.input.schema[0].source = argus_core::schema::SchemaSource::Snapshot;
    let a = r.function("web/orders.ts", "a");
    let b = r.function("web/orders.ts", "b");
    let c = r.function("web/orders.ts", "c");
    // The client that is made from it calls the class by another first letter.
    r.reads(&a, "prisma.orderItem", 30);
    r.reads(&b, "OrderItem", 30);
    r.reads(&c, "prisma.orderitem", 30);
    let res = run(&r);
    for symbol in [&a, &b] {
        assert_eq!(
            read_by(&res, symbol),
            [(table_called(&res, "order_items"), "inferred", 0.40)]
        );
    }
    assert!(read_by(&res, &c).is_empty());
    // A class of the code by that name comes first.
    r.file("web/models.ts", "web");
    r.table_class("web/models.ts", "OrderItem", "items", true);
    let res = run(&r);
    assert_eq!(read_by(&res, &b), [(table_called(&res, "items"), "inferred", 0.50)]);
}

#[test]
fn a_property_of_a_generated_client_is_the_table_of_its_class_or_one_of_its_own_name() {
    let mut r = Repo::new();
    r.file("db/schema.prisma", "web");
    r.file("web/orders.ts", "web");
    r.table_class("db/schema.prisma", "OrderItem", "order_items", true);
    r.input.schema[0].source = argus_core::schema::SchemaSource::Snapshot;
    let known = r.function("web/orders.ts", "known");
    let unknown = r.function("web/orders.ts", "unknown");
    r.fact(&known, fact::DB_READ, "orderItem", fact::BY_CLIENT, 30, false);
    r.target("prisma");
    r.fact(&unknown, fact::DB_READ, "payment", fact::BY_CLIENT, 31, false);
    r.target("prisma");
    let res = run(&r);
    assert_eq!(
        read_by(&res, &known),
        [(table_called(&res, "order_items"), "inferred", 0.40)]
    );
    let found = read_by(&res, &unknown);
    assert_eq!(
        (found.len(), found[0].0.as_str()),
        (1, argus_core::table_id("payment").as_str())
    );
    assert_eq!(found[0].1, "inferred");
}

#[test]
fn a_class_has_the_schema_that_only_its_description_writes() {
    let mut r = Repo::new();
    r.file("db/1.sql", "app");
    r.creates("db/1.sql", "sales.orders");
    r.creates("db/1.sql", "orders");
    r.file("app/models.py", "app");
    let order = r.class("app/models.py", "Order");
    // `__tablename__ = "orders"` is read before `__table_args__` is.
    r.fact(&order, fact::TABLE_MODEL, "orders", "", 3, true);
    r.table_class("app/models.py", "Order", "sales.orders", true);
    let load = r.function("app/models.py", "load");
    r.reads(&load, "Order", 30);
    let res = run(&r);
    let found = read_by(&res, &load);
    assert_eq!((found.len(), &found[0].0), (1, &table_called(&res, "sales.orders")));
    assert_eq!(found[0].1, "static");
    // Two descriptions of one class that do not agree say nothing.
    r.table_class("app/models.py", "Order", "audit.orders", true);
    assert!(read_by(&run(&r), &load).is_empty());
}

#[test]
fn a_table_model_fact_of_no_symbol_can_name_its_class() {
    let mut r = Repo::new();
    r.file("Data/Program.cs", "shop");
    let order = r.class("Data/Program.cs", "Order");
    r.fact_in("Data/Program.cs", "gone", fact::TABLE_MODEL, "Orders", "", 12, true);
    r.target("Order");
    let res = run(&r);
    expect(&res, EdgeType::ReadsFrom, &order, &table_id("Orders"), "static", 0.90);
}

#[test]
fn a_read_is_no_surer_than_the_link_from_the_class_to_its_table() {
    let mut r = Repo::new();
    r.file("Data/Context.cs", "shop");
    r.file("Models/Order.cs", "shop");
    let order = r.class("Models/Order.cs", "Order");
    let set_up = r.function("Data/Context.cs", "Configure");
    // The class is in another file and is found by its name alone.
    r.fact(&set_up, fact::TABLE_MODEL, "Orders", "", 12, true);
    r.target("Order");
    let reader = r.function("Models/Order.cs", "Load");
    r.reads(&reader, "Order", 30);
    let res = run(&r);
    let table = table_id("Orders");
    expect(&res, EdgeType::ReadsFrom, &order, &table, "inferred", 0.50);
    expect(&res, EdgeType::ReadsFrom, &reader, &table, "inferred", 0.50);
}

#[test]
fn a_class_of_the_tests_is_no_choice_for_other_code() {
    let mut r = Repo::new();
    r.file("db/schema.prisma", "web");
    r.file("test/fixtures/schema.prisma", "web");
    r.file("web/orders.ts", "web");
    r.table_class("db/schema.prisma", "Order", "orders", true);
    r.table_class("test/fixtures/schema.prisma", "Order", "old_orders", true);
    r.table_class("test/fixtures/schema.prisma", "Draft", "drafts", true);
    for site in &mut r.input.schema {
        site.source = argus_core::schema::SchemaSource::Snapshot;
    }
    let a = r.function("web/orders.ts", "a");
    let b = r.function("web/orders.ts", "b");
    r.reads(&a, "prisma.order", 30);
    r.reads(&b, "prisma.draft", 40);
    let res = run(&r);
    assert_eq!(read_by(&res, &a), [(table_called(&res, "orders"), "inferred", 0.40)]);
    assert!(read_by(&res, &b).is_empty());
    assert_eq!(counted(&res, "READS_FROM/external"), 1);
}

#[test]
fn many_facts_that_name_the_same_thing_are_quick() {
    let mut r = Repo::new();
    for n in 0..2_500 {
        let path = format!("svc{n}/routes.go");
        r.file(&path, "svc");
        let register = r.function(&path, "Register");
        let model = r.class(&path, "Order");
        r.fact(&model, fact::TABLE_MODEL, &format!("orders_{n}"), "", 12, true);
        r.route_to(&register, &format!("/r{n}"), "h.Create", 31);
        r.mount(&register, "/api", &format!("svc{}.Register", n + 1), 32);
        r.reads(&register, "models.Order", 33);
        r.method(&path, "Handler", "Create");
    }
    let start = std::time::Instant::now();
    let res = argus_resolve::resolve(&r.input);
    let took = start.elapsed();
    assert_eq!(
        res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi).count(),
        2_500
    );
    assert!(took.as_secs() < 20, "{took:?}");
}

#[test]
fn a_fact_with_a_table_and_a_class_reads_the_table() {
    let mut r = Repo::new();
    r.file("m/order.py", "m");
    let a = r.function("m/order.py", "a");
    r.fact(&a, fact::DB_READ, "orders", "", 30, true);
    r.target("Order");
    let res = run(&r);
    assert_eq!(read_by(&res, &a), [(table_id("orders"), "static", 0.90)]);
}

#[test]
fn a_table_model_fact_can_name_its_class() {
    let mut r = Repo::new();
    for path in ["Data/Context.cs", "Models/Order.cs", "Web/Orders.cs"] {
        r.file(path, "shop");
    }
    let order = r.class("Models/Order.cs", "Order");
    let context = r.class("Data/Context.cs", "Context");
    r.fact(&context, fact::TABLE_MODEL, "Orders", "", 12, true);
    r.target("Order");
    r.fact(&context, fact::TABLE_MODEL, "Lines", "", 13, true);
    r.target("Line");
    let web = r.class("Web/Orders.cs", "OrdersController");
    r.reads(&web, "Order", 30);
    let res = run(&r);
    // The class is found by its name only.
    expect(&res, EdgeType::ReadsFrom, &order, &table_id("Orders"), "inferred", 0.50);
    expect(&res, EdgeType::WritesTo, &order, &table_id("Orders"), "inferred", 0.50);
    expect(&res, EdgeType::ReadsFrom, &web, &table_id("Orders"), "inferred", 0.50);
    assert!(read_by(&res, &context).is_empty(), "the context is not the table");
    assert!(res.nodes.iter().all(|n| n.name != "Lines"));
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[test]
fn a_route_belongs_to_the_handler_it_names() {
    let mut r = Repo::new();
    for path in ["web/routes.ts", "web/orders.ts", "web/local.ts"] {
        r.file(path, "web");
    }
    let create = r.function("web/orders.ts", "create");
    let list = r.function("web/orders.ts", "list");
    let here = r.function("web/routes.ts", "health");
    let routes = r.function("web/routes.ts", "routes");
    r.import("web/routes.ts", "./orders", "create", "createOrder");
    r.import("web/routes.ts", "./orders", "*", "orders");
    r.route_to(&routes, "/orders/new", "createOrder", 41);
    r.route_to(&routes, "/orders", "orders.list", 42);
    r.route_to(&routes, "/health", "health", 43);
    let res = run(&r);
    let exposed = |symbol: &str, route: &str, confidence: f64| {
        let id = endpoint_id("GET", route);
        let e = expect(&res, EdgeType::ExposesApi, symbol, &id, "static", confidence);
        assert_eq!(e.evidence_file, "web/routes.ts");
        assert_eq!(node(&res, NodeLabel::ApiEndpoint, &id).file_path, "web/routes.ts");
    };
    exposed(&create, "/orders/new", 0.90);
    exposed(&list, "/orders", 0.90);
    exposed(&here, "/health", 0.90);
    assert!(edges_from(&res, EdgeType::ExposesApi, &routes).is_empty());
}

#[test]
fn a_handler_found_by_name_is_inferred() {
    let mut r = Repo::new();
    for path in [
        "cmd/main.go",
        "orders/handler.go",
        "users/handler.go",
        "web/routes.rb",
        "web/orders_controller.rb",
        "src/app.rs",
        "src/routes/items.rs",
        "src/routes/parts.rs",
    ] {
        r.file(path, "x");
    }
    let main = r.function("cmd/main.go", "main");
    let order = r.function("orders/handler.go", "Create");
    let user = r.function("users/handler.go", "Create");
    let only = r.method("users/handler.go", "Handler", "Archive");
    r.route_to(&main, "/orders", "orders.Create", 11);
    r.route_to(&main, "/users", "users.Create", 12);
    r.route_to(&main, "/archive", "h.Archive", 13);
    r.route_to(&main, "/either", "h.Create", 14);
    let controller = r.method("web/orders_controller.rb", "OrdersController", "index");
    r.method("web/orders_controller.rb", "UsersController", "index");
    let routes = r.file("web/more.rb", "x");
    r.route_to(&routes, "/list", "OrdersController#index", 3);
    let app = r.function("src/app.rs", "app");
    let item = r.function("src/routes/items.rs", "create");
    r.function("src/routes/parts.rs", "create");
    r.route_to(&app, "/items", "routes::items::create", 4);
    let res = run(&r);
    for (symbol, route, confidence) in [
        (&order, "/orders", 0.50),
        (&user, "/users", 0.50),
        (&only, "/archive", 0.40),
        (&controller, "/list", 0.50),
        (&item, "/items", 0.50),
    ] {
        let id = endpoint_id("GET", route);
        expect(&res, EdgeType::ExposesApi, symbol, &id, "inferred", confidence);
    }
    // Two can be meant: the route is there, and belongs to what registers it.
    expect(
        &res,
        EdgeType::ExposesApi,
        &main,
        &endpoint_id("GET", "/either"),
        "static",
        0.90,
    );
}

#[test]
fn a_handler_on_the_receiver_of_a_go_method_is_one_of_its_type() {
    let mut r = Repo::new();
    for path in ["orders/routes.go", "orders/create.go", "users/create.go"] {
        r.file(path, "x");
    }
    let register = r.method("orders/routes.go", "Handler", "Register");
    r.symbol(&register).signature = "func (h *Handler) Register(r chi.Router)".into();
    let list = r.method("orders/routes.go", "Handler", "List");
    let create = r.method("orders/create.go", "Handler", "Create");
    r.method("users/create.go", "Handler", "Create");
    r.route_to(&register, "/list", "h.List", 12);
    r.route_to(&register, "/create", "h.Create", 13);
    let res = run(&r);
    let id = |route| endpoint_id("GET", route);
    expect(&res, EdgeType::ExposesApi, &list, &id("/list"), "static", 0.90);
    expect(&res, EdgeType::ExposesApi, &create, &id("/create"), "inferred", 0.50);
}

#[test]
fn a_handler_on_this_is_a_member_of_the_class() {
    let mut r = Repo::new();
    r.file("web/orders.ts", "web");
    r.class("web/orders.ts", "Orders");
    let setup = r.method("web/orders.ts", "Orders", "setup");
    let list = r.method("web/orders.ts", "Orders", "list");
    r.route_to(&setup, "/orders", "this.list", 21);
    r.route_to(&setup, "/gone", "this.gone", 22);
    let res = run(&r);
    let id = |route| endpoint_id("GET", route);
    expect(&res, EdgeType::ExposesApi, &list, &id("/orders"), "static", 0.90);
    expect(&res, EdgeType::ExposesApi, &setup, &id("/gone"), "static", 0.90);
}

#[test]
fn a_handler_of_a_library_stays_with_what_registers_it() {
    let mut r = Repo::new();
    r.file("app/main.py", "app");
    r.file("lib/views.py", "app");
    r.function("lib/views.py", "serve");
    r.import("app/main.py", "django.views.static", "serve", "serve");
    let main = r.function("app/main.py", "main");
    r.route_to(&main, "/media", "serve", 21);
    r.route_to(&main, "/none", "nowhere", 22);
    let res = run(&r);
    for route in ["/media", "/none"] {
        expect(
            &res,
            EdgeType::ExposesApi,
            &main,
            &endpoint_id("GET", route),
            "static",
            0.90,
        );
    }
}

#[test]
fn a_route_that_is_put_together_is_never_static() {
    let mut r = Repo::new();
    r.file("web/a.ts", "web");
    let list = r.function("web/a.ts", "list");
    let all = r.function("web/a.ts", "all");
    r.fact(&all, fact::API_EXPOSE, "/${base}/list", "GET", 21, false);
    r.target("list");
    let res = run(&r);
    let id = endpoint_id("GET", "/{}/list");
    expect(&res, EdgeType::ExposesApi, &list, &id, "inferred", 0.50);
}

/// Adds a call on an object of `class` that reads or writes rows.
fn through(r: &mut Repo, by: &str, kind: &str, class: &str, line: i64, sure: bool) {
    r.fact(by, kind, "", fact::BY_OBJECT, line, sure);
    r.target(class);
}

#[test]
fn a_call_on_a_repository_is_about_the_table_of_its_class() {
    let mut r = Repo::new();
    for file in ["app/models.ts", "app/owners.ts", "app/desk.ts"] {
        r.file(file, "app");
    }
    let owner = r.class("app/models.ts", "Owner");
    r.fact(&owner, fact::TABLE_MODEL, "owners", "", 2, true);
    // The repository reads its class, and only a guess says that it writes it.
    let owners = r.def("app/owners.ts", "Owners", kind::INTERFACE);
    r.import("app/owners.ts", "./models", "Owner", "Owner");
    r.reads(&owners, "Owner", 3);
    r.fact(&owners, fact::DB_WRITE, "", "", 3, false);
    r.target("Owner");
    r.import("app/desk.ts", "./owners", "Owners", "Owners");
    let load = r.method("app/desk.ts", "Desk", "load");
    let store = r.method("app/desk.ts", "Desk", "store");
    let other = r.method("app/desk.ts", "Desk", "other");
    through(&mut r, &load, fact::DB_READ, "Owners", 20, true);
    through(&mut r, &store, fact::DB_WRITE, "Owners", 30, true);
    // A class that has nothing to do with a table.
    through(&mut r, &other, fact::DB_WRITE, "Desk", 40, true);
    let res = run(&r);
    let table = table_id("owners");
    let e = expect(&res, EdgeType::ReadsFrom, &load, &table, "static", 0.90);
    assert_eq!((e.evidence_file.as_str(), e.start_line), ("app/desk.ts", 20));
    expect(&res, EdgeType::WritesTo, &store, &table, "inferred", 0.50);
    for edge_type in [EdgeType::ReadsFrom, EdgeType::WritesTo] {
        assert_eq!(edges_from(&res, edge_type, &other).len(), 0);
        assert_eq!(counted(&res, &format!("{edge_type}/external")), 0);
    }
    assert_eq!(edges_from(&res, EdgeType::WritesTo, &load).len(), 0);
}

/// Java needs no import for a class of the same package.
#[test]
fn a_repository_is_found_by_its_name_as_a_guess() {
    let mut r = Repo::new();
    for file in ["app/Owner.java", "app/Owners.java", "app/Desk.java"] {
        r.file(file, "app");
    }
    let owner = r.class("app/Owner.java", "Owner");
    r.fact(&owner, fact::TABLE_MODEL, "owners", "", 2, true);
    let owners = r.def("app/Owners.java", "Owners", kind::INTERFACE);
    r.fact(&owners, fact::DB_WRITE, "", "", 3, true);
    r.target("Owner");
    let store = r.method("app/Desk.java", "Desk", "store");
    through(&mut r, &store, fact::DB_WRITE, "Owners", 30, true);
    let res = run(&r);
    expect(&res, EdgeType::WritesTo, &store, &table_id("owners"), "inferred", 0.50);
}

#[test]
fn a_guessed_call_on_a_class_counts_only_when_the_class_is_known() {
    let mut r = Repo::new();
    for file in ["app/models.py", "app/views.py", "app/cache.py"] {
        r.file(file, "app");
    }
    let order = r.class("app/models.py", "Order");
    r.fact(&order, fact::TABLE_MODEL, "orders", "", 2, true);
    r.import("app/views.py", "app.models", "Order", "Order");
    let close = r.function("app/views.py", "close");
    through(&mut r, &close, fact::DB_WRITE, "Order", 20, false);
    // Nothing says where this `Order` is from, and the reader is not sure either.
    let keep = r.function("app/cache.py", "keep");
    through(&mut r, &keep, fact::DB_WRITE, "Order", 30, false);
    let list = r.function("app/cache.py", "list");
    through(&mut r, &list, fact::DB_READ, "Order", 40, true);
    let res = run(&r);
    let table = table_id("orders");
    expect(&res, EdgeType::WritesTo, &close, &table, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::WritesTo, &keep).len(), 0);
    expect(&res, EdgeType::ReadsFrom, &list, &table, "inferred", 0.50);
}

// ---------------------------------------------------------------------------
// Paths of Rust
// ---------------------------------------------------------------------------

/// Adds `mod name;` to a file, which is one line.
fn declares(r: &mut Repo, path: &str, name: &str) {
    let module = r.def(path, name, "module");
    r.symbol(&module).end_line = r.symbol(&module).start_line;
}

#[test]
fn a_path_of_rust_goes_through_the_files_of_the_modules() {
    let mut r = Repo::new();
    for path in [
        "src/main.rs",
        "src/api/mod.rs",
        "src/api/books.rs",
        "src/api/books/loans.rs",
    ] {
        r.file(path, "library");
    }
    for path in ["src/tests.rs", "src/tests/store.rs", "tests/store.rs"] {
        r.file(path, "library");
    }
    r.function("tests/store.rs", "list");
    // `lib.rs` is another crate, which has none of these modules.
    r.file("src/lib.rs", "library");
    r.function("src/lib.rs", "list");
    declares(&mut r, "src/main.rs", "tests");
    declares(&mut r, "src/tests.rs", "store");
    declares(&mut r, "src/main.rs", "api");
    declares(&mut r, "src/api/mod.rs", "books");
    declares(&mut r, "src/api/books.rs", "loans");
    // `mod inner { ... }`
    r.def("src/api/books.rs", "inner", "module");
    // The same names everywhere: by the name alone nothing could be said.
    for path in [
        "src/main.rs",
        "src/api/mod.rs",
        "src/api/books.rs",
        "src/api/books/loans.rs",
    ] {
        r.function(path, "list");
    }
    r.function("src/api/books.rs", "inner.list");
    r.class("src/api/books.rs", "Store");
    r.method("src/api/books.rs", "Store", "list");
    for (n, (by, path, handler)) in [
        ("src/main.rs", "api::books::list", "src.api.books.list"),
        ("src/main.rs", "self::api::list", "src.api.mod.list"),
        ("src/api/books.rs", "super::list", "src.api.mod.list"),
        ("src/api/books.rs", "super::super::list", "src.main.list"),
        ("src/api/books.rs", "loans::list", "src.api.books.loans.list"),
        ("src/api/books.rs", "inner::list", "src.api.books.inner.list"),
        ("src/api/books/loans.rs", "crate::list", "src.main.list"),
        (
            "src/api/books/loans.rs",
            "crate::api::books::Store::list",
            "src.api.books.Store.list",
        ),
        (
            "src/api/books/loans.rs",
            "super::loans::list",
            "src.api.books.loans.list",
        ),
        // A module of the crate in one folder `tests`, a crate of its own in the other.
        ("src/tests/store.rs", "crate::list", "src.main.list"),
        ("tests/store.rs", "self::list", "tests.store.list"),
        ("tests/store.rs", "crate::list", "tests.store.list"),
    ]
    .into_iter()
    .enumerate()
    {
        let app = r.function(by, &format!("app{n}"));
        let line = r.symbol(&app).start_line + 1;
        r.route_to(&app, &format!("/r{n}"), path, line);
        let res = run(&r);
        let route = endpoint_id("GET", &format!("/r{n}"));
        expect(&res, EdgeType::ExposesApi, &r.id(handler), &route, "static", 0.90);
    }
}

#[test]
fn a_path_of_rust_that_no_module_declares_is_a_guess() {
    let mut r = Repo::new();
    for path in ["src/main.rs", "src/cars.rs"] {
        r.file(path, "garage");
    }
    let list = r.function("src/cars.rs", "list");
    let main = r.function("src/main.rs", "main");
    let line = r.symbol(&main).start_line + 1;
    // `cars` can be a crate as well: `main.rs` has no `mod cars;`.
    r.route_to(&main, "/cars", "cars::list", line);
    let route = endpoint_id("GET", "/cars");
    expect(&run(&r), EdgeType::ExposesApi, &list, &route, "inferred", 0.50);
}
