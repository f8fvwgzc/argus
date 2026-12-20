//! Routes that come from the folders of a file. How a file is read into these
//! facts, and all of it together, is tested in `argus-index`.

use crate::support::*;
use argus_core::{endpoint_id, endpoint_id_in, fact, folders, project, EdgeType, NodeLabel};

/// A project of Next.js with one route file. Returns the handler.
fn next_project(r: &mut Repo, folder: &str, route: &str, method: &str) -> String {
    let package = format!("{folder}/package.json");
    let module = r.file(&package, "shop");
    r.fact(&module, fact::WEB_PROJECT, project::NEXT, project::DEPENDS, 3, true);
    let path = format!("{folder}/app/{route}/route.ts");
    r.file(&path, "shop");
    let handler = r.function(&path, method);
    r.fact(&handler, fact::API_BY_FOLDER, folders::NEXT_APP, method, 4, true);
    handler
}

#[test]
fn the_endpoint_has_the_id_of_every_other_one_while_one_project_serves_it() {
    let mut r = Repo::new();
    let handler = next_project(&mut r, "web", "api/orders/[id]", "GET");
    let res = run(&r);
    let id = endpoint_id("GET", "/api/orders/{id}");
    expect(&res, EdgeType::ExposesApi, &handler, &id, "static", 0.90);
    assert_eq!(node(&res, NodeLabel::ApiEndpoint, &id).name, "GET /api/orders/{}");
}

#[test]
fn two_projects_with_one_route_have_an_endpoint_each() {
    let mut r = Repo::new();
    let web = next_project(&mut r, "web", "api/orders", "GET");
    let staff = next_project(&mut r, "staff", "api/orders", "GET");
    // Both are in the same service, and only here is their project known.
    r.file("web/lib/orders.ts", "shop");
    r.file("lib/orders.ts", "shop");
    let own = r.function("web/lib/orders.ts", "listOrders");
    let shared = r.function("lib/orders.ts", "listOrders");
    for client in [&own, &shared] {
        r.fact(client, fact::API_CALL, "/api/orders", "GET", 7, true);
    }
    let res = run(&r);
    let of = |folder: &str| endpoint_id_in(folder, "GET", "/api/orders");
    expect(&res, EdgeType::ExposesApi, &web, &of("web"), "static", 0.90);
    expect(&res, EdgeType::ExposesApi, &staff, &of("staff"), "static", 0.90);
    expect(&res, EdgeType::CallsApi, &own, &of("web"), "inferred", 0.60);
    // Nothing says which of the two it is.
    assert_eq!(res.stats.get(EdgeType::CallsApi, "unresolved"), 1);
}

#[test]
fn the_function_in_a_wrapper_is_only_a_guess() {
    let mut r = Repo::new();
    next_project(&mut r, "web", "api/orders", "GET");
    let path = "web/app/api/orders/route.ts";
    let add = r.function(path, "addOrder");
    r.fact(&add, fact::API_BY_FOLDER, folders::NEXT_APP, "POST", 9, false);
    let res = run(&r);
    let id = endpoint_id("POST", "/api/orders");
    expect(&res, EdgeType::ExposesApi, &add, &id, "inferred", 0.50);
}

#[test]
fn of_several_names_in_a_wrapper_the_only_function_is_the_guess() {
    let mut r = Repo::new();
    next_project(&mut r, "web", "api/orders", "GET");
    let path = "web/app/api/orders/route.ts";
    let module = r.id_of_module(path);
    r.file("web/lib/orders.ts", "shop");
    let add = r.function("web/lib/orders.ts", "addOrder");
    let drop = r.function("web/lib/orders.ts", "dropOrder");
    for name in ["addOrder", "dropOrder", "options"] {
        r.import(path, "../../../lib/orders", name, name);
    }
    for (method, line, names) in [
        ("POST", 9, ["addOrder", "options"]),
        // Nobody says which of the two answers.
        ("DELETE", 12, ["addOrder", "dropOrder"]),
    ] {
        for name in names {
            r.fact(&module, fact::API_BY_FOLDER, folders::NEXT_APP, method, line, false);
            r.target(name);
        }
    }
    let res = run(&r);
    let id = endpoint_id("POST", "/api/orders");
    expect(&res, EdgeType::ExposesApi, &add, &id, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::ExposesApi, &add).len(), 1);
    assert!(edges_from(&res, EdgeType::ExposesApi, &drop).is_empty());
}

#[test]
fn a_public_host_leaves_a_request_open_in_every_language() {
    let mut r = Repo::new();
    r.file("api/main.py", "api");
    let models = r.function("api/main.py", "models");
    r.fact(&models, fact::API_EXPOSE, "/v1/models", "GET", 3, true);
    r.file("cli/client.py", "cli");
    let (here, away) = (r.function("cli/client.py", "here"), r.function("cli/client.py", "away"));
    r.fact(&here, fact::API_CALL, "http://127.0.0.1:8000/v1/models", "GET", 2, true);
    r.fact(
        &away,
        fact::API_CALL,
        "https://api.example.com/v1/models",
        "GET",
        6,
        true,
    );
    let res = run(&r);
    let id = endpoint_id("GET", "/v1/models");
    expect(&res, EdgeType::CallsApi, &here, &id, "inferred", 0.60);
    let open = "unresolved:GET /v1/models";
    expect(&res, EdgeType::CallsApi, &away, open, "unresolved", 0.0);
}

#[test]
fn without_a_project_a_folder_makes_no_route() {
    let mut r = Repo::new();
    r.file("web/app/api/orders/route.ts", "shop");
    let handler = r.function("web/app/api/orders/route.ts", "GET");
    r.fact(&handler, fact::API_BY_FOLDER, folders::NEXT_APP, "GET", 4, true);
    let res = run(&r);
    assert_eq!(res.stats.get(EdgeType::ExposesApi, "static"), 0);
    assert!(edges_from(&res, EdgeType::ExposesApi, &handler).is_empty());
}
