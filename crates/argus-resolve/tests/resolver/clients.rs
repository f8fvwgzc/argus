//! Tables that code reads and writes through a client of Prisma: `db.orderItem.create(...)`.

use crate::support::*;
use argus_core::{described, fact, schema::SchemaSource, EdgeType, NodeLabel, Resolved};

/// `table method confidence` of everything that a symbol writes.
fn written_by(res: &Resolved, symbol: &str) -> Vec<String> {
    let edges = edges_from(res, EdgeType::WritesTo, symbol).into_iter();
    let mut found: Vec<String> = edges
        .map(|e| {
            let table = node(res, NodeLabel::DbTable, &e.to);
            format!("{} {} {:.2} of {}", table.name, e.method, e.confidence, table.file_path)
        })
        .collect();
    found.sort();
    found
}

/// Adds a model to a schema of Prisma, `OrderItem` with the table `order_items`.
fn model(r: &mut Repo, path: &str, service: &str, class: &str, table: &str) {
    if !r.input.files.iter().any(|f| f.path == path) {
        r.file(path, service);
    }
    r.table_class(path, class, table, true);
    r.input.schema.last_mut().expect("just added").source = SchemaSource::Snapshot;
}

/// A file of one service with a schema of Prisma, and a function `add` in it.
fn shop() -> (Repo, String) {
    let mut r = Repo::new();
    model(&mut r, "web/prisma/schema.prisma", "web", "OrderItem", "order_items");
    r.file("web/orders.ts", "web");
    let add = r.function("web/orders.ts", "add");
    (r, add)
}

/// `by` writes `property` of the client that its file imports as `client`, or that it shows
/// when `client` is "".
fn writes(r: &mut Repo, by: &str, client: &str, property: &str, detail: &str, line: i64) {
    r.fact(by, fact::DB_WRITE, property, detail, line, client.is_empty());
    r.target(client);
}

/// Says that `name` of a file is a client, made of another one unless `of` is "".
fn client(r: &mut Repo, path: &str, name: &str, of: &str) {
    let module = r.id_of_module(path);
    r.fact(&module, fact::MODEL_CLIENT, name, "", 1, true);
    r.target(of);
}

#[test]
fn a_client_that_the_file_shows_has_the_tables_of_the_schema() {
    let (mut r, add) = shop();
    writes(&mut r, &add, "", "orderItem", fact::BY_CLIENT, 30);
    // No other way to write it is a property of the client.
    writes(&mut r, &add, "", "OrderItem", fact::BY_CLIENT, 31);
    assert_eq!(
        written_by(&run(&r), &add),
        [
            "OrderItem inferred 0.50 of ",
            "order_items static 0.90 of web/prisma/schema.prisma"
        ]
    );
}

#[test]
fn a_client_of_another_file_is_one_when_that_file_says_so() {
    for name in ["db", "db,default", "main,db"] {
        let (mut r, add) = shop();
        r.file("web/db.ts", "web");
        client(&mut r, "web/db.ts", name, "");
        r.import("web/orders.ts", "./db", "db", "store");
        // Only the import says what the name of the variable means.
        writes(&mut r, &add, "store", "orderItem", described::BY_CLIENT, 30);
        assert_eq!(
            written_by(&run(&r), &add),
            ["order_items static 0.90 of web/prisma/schema.prisma"],
            "{name}"
        );
    }
}

/// `shop.order.create(...)` with `import { shop } from "./shop"`
#[test]
fn what_is_not_called_like_a_client_is_one_only_when_its_file_says_so() {
    let (mut r, add) = shop();
    r.file("web/shop.ts", "web");
    r.import("web/orders.ts", "./shop", "shop", "shop");
    writes(&mut r, &add, "shop", "orderItem", described::IF_CLIENT, 30);
    writes(&mut r, &add, "shop", "friend", described::IF_CLIENT, 31);
    assert!(written_by(&run(&r), &add).is_empty());
    client(&mut r, "web/shop.ts", "shop", "");
    assert_eq!(
        written_by(&run(&r), &add),
        [
            "friend inferred 0.50 of ",
            "order_items static 0.90 of web/prisma/schema.prisma"
        ]
    );
}

#[test]
fn a_name_that_its_file_says_nothing_of_is_a_guess() {
    let (mut r, add) = shop();
    r.file("web/db.ts", "web");
    client(&mut r, "web/db.ts", "main", "");
    r.import("web/orders.ts", "./db", "db", "db");
    writes(&mut r, &add, "db", "orderItem", described::BY_CLIENT, 30);
    // No schema has it, so `db` can be a client of another library.
    writes(&mut r, &add, "db", "friend", described::BY_CLIENT, 31);
    // `prisma` can not.
    writes(&mut r, &add, "ctx.prisma", "friend", fact::BY_CLIENT, 32);
    assert_eq!(
        written_by(&run(&r), &add),
        [
            "friend inferred 0.50 of ",
            "order_items inferred 0.40 of web/prisma/schema.prisma"
        ]
    );
}

#[test]
fn a_client_of_a_library_without_a_schema_has_no_table() {
    let mut r = Repo::new();
    r.file("web/friends.ts", "web");
    let add = r.function("web/friends.ts", "add");
    writes(&mut r, &add, "db", "friends", described::BY_CLIENT, 30);
    let res = run(&r);
    assert!(written_by(&res, &add).is_empty());
    assert!(res.nodes.iter().all(|n| n.label != NodeLabel::DbTable));
}

#[test]
fn a_database_of_a_library_has_no_model_of_the_schema() {
    let (mut r, add) = shop();
    r.import("web/orders.ts", "reflect-metadata", "", "");
    r.import("web/orders.ts", "dexie", "default", "Dexie");
    r.import("web/orders.ts", "nestjs-prisma", "PrismaService", "PrismaService");
    // `const db = new Dexie("shop")`
    writes(&mut r, &add, "Dexie", "orderItem", described::BY_CLIENT, 30);
    assert!(written_by(&run(&r), &add).is_empty());
    let guess = ["order_items inferred 0.40 of web/prisma/schema.prisma"];
    // Nothing says what this `db` is.
    let all = r.function("web/orders.ts", "all");
    r.fact(&all, fact::DB_WRITE, "orderItem", described::BY_CLIENT, 31, false);
    assert_eq!(written_by(&run(&r), &all), guess);
    // A library can hand out clients of the schema that are called like it.
    writes(&mut r, &add, "PrismaService", "orderItem", fact::BY_CLIENT, 32);
    assert_eq!(written_by(&run(&r), &add), guess);
}

#[test]
fn clients_that_are_made_of_each_other_are_followed() {
    let (mut r, add) = shop();
    for path in ["web/base.ts", "web/wide.ts", "web/data.service.ts"] {
        r.file(path, "web");
    }
    client(&mut r, "web/base.ts", "connect()", "");
    client(&mut r, "web/wide.ts", "db,default", "connect()");
    r.import("web/wide.ts", "./base", "connect", "connect");
    let class = r.class("web/data.service.ts", "DataService");
    client(&mut r, "web/data.service.ts", "DataService", "db");
    r.import("web/data.service.ts", "./wide", "db", "db");
    r.import("web/orders.ts", "./data.service", "DataService", "DataService");
    writes(&mut r, &add, "DataService", "orderItem", described::BY_CLIENT, 30);
    let found = ["order_items static 0.90 of web/prisma/schema.prisma"];
    assert_eq!(written_by(&run(&r), &add), found);
    // The class of a file is also what it exports as its default.
    r.fact(&class, fact::DEFAULT_EXPORT, "DataService", "", 1, true);
    r.file("web/more.ts", "web");
    let more = r.function("web/more.ts", "more");
    r.import("web/more.ts", "./data.service", "default", "Data");
    writes(&mut r, &more, "Data", "orderItem", described::BY_CLIENT, 30);
    assert_eq!(written_by(&run(&r), &more), found);
}

#[test]
fn a_function_is_not_the_client_that_it_gives() {
    let (mut r, add) = shop();
    r.file("web/db.ts", "web");
    client(&mut r, "web/db.ts", "connectDb()", "");
    r.import("web/orders.ts", "./db", "connectDb", "connectDb");
    writes(&mut r, &add, "connectDb", "orderItem", described::BY_CLIENT, 30);
    assert_eq!(
        written_by(&run(&r), &add),
        ["order_items inferred 0.40 of web/prisma/schema.prisma"]
    );
}

#[test]
fn a_circle_of_clients_ends() {
    let (mut r, add) = shop();
    for (path, other) in [("web/a.ts", "./b"), ("web/b.ts", "./a")] {
        r.file(path, "web");
        client(&mut r, path, "db", "db");
        r.import(path, other, "db", "db");
    }
    r.import("web/orders.ts", "./a", "db", "db");
    writes(&mut r, &add, "db", "orderItem", described::BY_CLIENT, 30);
    assert_eq!(
        written_by(&run(&r), &add),
        ["order_items inferred 0.40 of web/prisma/schema.prisma"]
    );
}

#[test]
fn the_schema_that_is_nearest_to_the_client_counts() {
    let mut r = Repo::new();
    model(&mut r, "web/shop/schema.prisma", "web", "Order", "shop_orders");
    model(&mut r, "web/stock/schema.prisma", "web", "Order", "stock_orders");
    for path in ["web/shop/client.ts", "web/other/orders.ts"] {
        r.file(path, "web");
    }
    client(&mut r, "web/shop/client.ts", "shop", "");
    let add = r.function("web/other/orders.ts", "add");
    r.import("web/other/orders.ts", "../shop/client", "shop", "shop");
    writes(&mut r, &add, "shop", "order", described::BY_CLIENT, 30);
    // Which of the two the client is made of is not written, so it stays a guess.
    assert_eq!(
        written_by(&run(&r), &add),
        ["shop_orders inferred 0.50 of web/shop/schema.prisma"]
    );
    // Nothing says which one is meant here.
    let all = r.function("web/other/orders.ts", "all");
    writes(&mut r, &all, "", "order", fact::BY_CLIENT, 31);
    assert_eq!(
        written_by(&run(&r), &all),
        [
            "shop_orders inferred 0.50 of web/shop/schema.prisma",
            "stock_orders inferred 0.50 of web/stock/schema.prisma"
        ]
    );
}

#[test]
fn a_folder_with_only_the_schema_is_the_database_of_the_others() {
    let mut r = Repo::new();
    model(&mut r, "prisma/schema.prisma", "prisma", "Order", "orders");
    r.file("src/orders.ts", "src");
    let add = r.function("src/orders.ts", "add");
    writes(&mut r, &add, "", "order", fact::BY_CLIENT, 30);
    let found = ["orders static 0.90 of prisma/schema.prisma"];
    assert_eq!(written_by(&run(&r), &add), found);
    // The schema of a program beside it is perhaps another one.
    let mut r = Repo::new();
    model(&mut r, "admin/schema.prisma", "admin", "Order", "orders");
    r.file("admin/main.ts", "admin");
    r.function("admin/main.ts", "main");
    r.file("src/orders.ts", "src");
    let add = r.function("src/orders.ts", "add");
    writes(&mut r, &add, "", "order", fact::BY_CLIENT, 30);
    assert_eq!(
        written_by(&run(&r), &add),
        ["orders inferred 0.50 of admin/schema.prisma"]
    );
}

#[test]
fn a_class_of_the_code_with_the_name_of_a_model_changes_nothing() {
    let (mut r, add) = shop();
    r.file("web/models.ts", "web");
    r.table_class("web/models.ts", "OrderItem", "items", true);
    writes(&mut r, &add, "", "orderItem", fact::BY_CLIENT, 30);
    assert_eq!(
        written_by(&run(&r), &add),
        ["order_items static 0.90 of web/prisma/schema.prisma"]
    );
}
