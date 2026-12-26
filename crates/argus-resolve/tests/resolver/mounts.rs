//! Routes of a router that another symbol puts under a prefix.

use crate::support::*;
use argus_core::{endpoint_id, fact, kind, EdgeType, FactSite, NodeLabel, Resolved};

/// `symbol METHOD route`, and whether the edge is static, for every route.
fn routes(res: &Resolved) -> Vec<(String, &str)> {
    let mut found: Vec<(String, &str)> = res
        .edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::ExposesApi)
        .map(|e| (node(res, NodeLabel::ApiEndpoint, &e.to).name.clone(), e.method.as_str()))
        .collect();
    found.sort();
    found
}

fn routes_only(res: &Resolved) -> Vec<String> {
    routes(res).into_iter().map(|(route, _)| route).collect()
}

fn expect_routes(r: &Repo, expected: &[(&str, &str)]) -> Resolved {
    let res = run(r);
    let expected: Vec<(String, &str)> = expected
        .iter()
        .map(|(route, method)| (format!("GET {route}"), *method))
        .collect();
    assert_eq!(routes(&res), expected);
    res
}

/// `main` in Go, and a package with a function that registers two routes.
fn go() -> (Repo, String, String) {
    let mut r = Repo::new();
    r.file("cmd/main.go", "shop");
    r.file("orders/routes.go", "shop");
    let main = r.function("cmd/main.go", "main");
    let register = r.function("orders/routes.go", "Register");
    let line = r.symbol(&register).start_line;
    r.fact(&register, fact::API_EXPOSE, "/", "GET", line + 1, true);
    r.fact(&register, fact::API_EXPOSE, "/{id}", "GET", line + 2, true);
    (r, main, register)
}

#[test]
fn a_route_of_a_router_that_is_mounted_nowhere_stays_as_it_is() {
    let (r, ..) = go();
    expect_routes(&r, &[("/", "static"), ("/{}", "static")]);
}

#[test]
fn the_prefix_of_a_mount_is_put_in_front() {
    let (mut r, main, register) = go();
    r.mount(&main, "/orders/", "orders.Register", 12);
    // The function is found by its package and name.
    let res = expect_routes(&r, &[("/orders", "inferred"), ("/orders/{}", "inferred")]);
    let id = endpoint_id("GET", "/orders/{}");
    let e = expect(&res, EdgeType::ExposesApi, &register, &id, "inferred", 0.50);
    assert_eq!((e.evidence_file.as_str(), e.start_line), ("orders/routes.go", 22));
    assert_eq!(node(&res, NodeLabel::ApiEndpoint, &id).name, "GET /orders/{}");
}

#[test]
fn a_router_that_is_imported_is_mounted_for_sure() {
    let mut r = Repo::new();
    for path in ["web/app.ts", "web/orders.ts", "web/users.ts"] {
        r.file(path, "web");
    }
    let app = r.id_of_module("web/app.ts");
    let orders = r.id_of_module("web/orders.ts");
    let users = r.function("web/users.ts", "usersRouter");
    let line = r.symbol(&users).start_line + 1;
    r.fact(&orders, fact::API_EXPOSE, "/:id", "GET", 5, true);
    r.fact(&users, fact::API_EXPOSE, "/me", "GET", line, true);
    // `export default router`, a variable and no symbol.
    r.import("web/app.ts", "./orders", "default", "ordersRouter");
    r.import("web/app.ts", "./users", "usersRouter", "usersRouter");
    r.mount(&app, "/orders", "ordersRouter", 8);
    r.mount(&app, "/users", "usersRouter()", 9);
    r.mount(&app, "/gone", "somethingElse", 10);
    let res = expect_routes(&r, &[("/orders/{}", "static"), ("/users/me", "static")]);
    assert_eq!(res.stats.counts.get("EXPOSES_API/external"), Some(&1));
}

#[test]
fn a_router_is_followed_through_files_that_hand_it_on() {
    let mut r = Repo::new();
    for path in ["api/__init__.py", "api/orders.py", "main.py"] {
        r.file(path, "api");
    }
    let main = r.id_of_module("main.py");
    let handler = r.function("api/orders.py", "list_orders");
    let line = r.symbol(&handler).start_line;
    r.fact(&handler, fact::API_EXPOSE, "/list", "GET", line, true);
    r.import("api/__init__.py", "api.orders", "router", "orders_router");
    r.import("main.py", "api", "orders_router", "orders_router");
    r.import("main.py", "api", "orders", "orders");
    r.mount(&main, "/a", "orders_router", 8);
    r.mount(&main, "/b", "orders.router", 9);
    // One router under two prefixes: one endpoint each.
    expect_routes(&r, &[("/a/list", "static"), ("/b/list", "static")]);
}

#[test]
fn a_module_that_is_named_in_a_string_is_mounted() {
    let mut r = Repo::new();
    for path in ["site/urls.py", "orders/urls.py", "orders/views.py"] {
        r.file(path, "site");
    }
    let site = r.id_of_module("site/urls.py");
    let orders = r.id_of_module("orders/urls.py");
    let view = r.function("orders/views.py", "detail");
    r.import("orders/urls.py", "orders", "views", "views");
    r.route_to(&orders, "<int:id>/", "views.detail", 6);
    r.mount(&site, "orders/", "orders.urls", 4);
    let res = expect_routes(&r, &[("/orders/{}", "static")]);
    let id = endpoint_id("GET", "/orders/{}");
    expect(&res, EdgeType::ExposesApi, &view, &id, "static", 0.90);
}

#[test]
fn mounts_are_followed_to_the_outermost() {
    let (mut r, main, _) = go();
    r.file("api/api.go", "shop");
    let api = r.function("api/api.go", "Routes");
    let line = r.symbol(&api).start_line;
    r.mount(&api, "/orders", "orders.Register", line + 1);
    r.mount(&main, "/v1", "api.Routes", 11);
    r.mount(&main, "/v2/{tenant}", "api.Routes", 12);
    expect_routes(
        &r,
        &[
            ("/v1/orders", "inferred"),
            ("/v1/orders/{}", "inferred"),
            ("/v2/{}/orders", "inferred"),
            ("/v2/{}/orders/{}", "inferred"),
        ],
    );
}

#[test]
fn a_handler_inside_the_function_that_makes_the_router_is_registered_in_it() {
    let mut r = Repo::new();
    r.file("app/orders.py", "app");
    r.file("app/main.py", "app");
    let factory = r.function("app/orders.py", "make_router");
    let handler = r.function("app/orders.py", "make_router.list_orders");
    let after = r.function("app/orders.py", "outside");
    r.symbol(&factory).end_line = 29;
    let inside = r.symbol(&handler);
    (inside.start_line, inside.end_line) = (22, 26);
    inside.body = "    @router.get(\"/a\")\n    @router.get(\"/b\")\n    def list_orders():\n        pass".into();
    r.fact(&handler, fact::API_EXPOSE, "/a", "GET", 22, true);
    r.fact(&handler, fact::API_EXPOSE, "/b", "GET", 23, true);
    r.fact(&after, fact::API_EXPOSE, "/c", "GET", 30, true);
    let main = r.id_of_module("app/main.py");
    r.import("app/main.py", "app.orders", "make_router", "make_router");
    r.mount(&main, "/orders", "make_router()", 5);
    expect_routes(
        &r,
        &[("/c", "static"), ("/orders/a", "static"), ("/orders/b", "static")],
    );
}

#[test]
fn routes_of_a_class_get_the_prefix_of_the_class() {
    let mut r = Repo::new();
    r.file("web/orders.ts", "web");
    r.file("web/app.ts", "web");
    let class = r.class("web/orders.ts", "Orders");
    r.symbol(&class).end_line = 60;
    let list = r.method("web/orders.ts", "Orders", "list");
    let line = r.symbol(&list).start_line;
    r.fact(&list, fact::API_EXPOSE, "/list", "GET", line, true);
    let app = r.id_of_module("web/app.ts");
    r.import("web/app.ts", "./orders", "Orders", "Orders");
    r.mount(&app, "/orders", "Orders", 5);
    expect_routes(&r, &[("/orders/list", "static")]);
}

#[test]
fn a_prefix_that_is_not_written_out_makes_the_route_a_guess() {
    for (prefix, literal, whole) in [
        ("/${version}", true, "/{}/list"),
        ("/%s", true, "/{}/list"),
        ("/orders", false, "/orders/list"),
    ] {
        let mut r = Repo::new();
        r.file("web/app.ts", "web");
        r.file("web/orders.ts", "web");
        let app = r.id_of_module("web/app.ts");
        let orders = r.id_of_module("web/orders.ts");
        r.fact(&orders, fact::API_EXPOSE, "list", "GET", 5, true);
        r.import("web/app.ts", "./orders", "router", "router");
        r.fact(&app, fact::API_MOUNT, prefix, "", 8, literal);
        r.target("router");
        expect_routes(&r, &[(whole, "inferred")]);
    }
}

#[test]
fn a_mount_without_a_prefix_changes_nothing() {
    let mut r = Repo::new();
    r.file("web/app.ts", "web");
    r.file("web/orders.ts", "web");
    let app = r.id_of_module("web/app.ts");
    let orders = r.id_of_module("web/orders.ts");
    r.fact(&orders, fact::API_EXPOSE, "/list", "GET", 5, true);
    r.import("web/app.ts", "./orders", "router", "router");
    r.mount(&app, "", "router", 8);
    expect_routes(&r, &[("/list", "static")]);
}

#[test]
fn two_routers_of_one_file_cannot_be_told_apart() {
    let mut r = Repo::new();
    r.file("web/app.ts", "web");
    r.file("web/orders.ts", "web");
    let app = r.id_of_module("web/app.ts");
    let orders = r.id_of_module("web/orders.ts");
    r.fact(&orders, fact::API_EXPOSE, "/list", "GET", 5, true);
    r.import("web/app.ts", "./orders", "publicRoutes", "publicRoutes");
    r.import("web/app.ts", "./orders", "adminRoutes", "adminRoutes");
    r.mount(&app, "/public", "publicRoutes", 8);
    r.mount(&app, "/admin", "adminRoutes", 9);
    expect_routes(&r, &[("/admin/list", "inferred"), ("/public/list", "inferred")]);
}

#[test]
fn two_routers_of_one_file_are_told_apart_by_their_names() {
    let mut r = Repo::new();
    r.file("app/main.py", "app");
    r.file("app/books.py", "app");
    let main = r.id_of_module("app/main.py");
    let books = r.id_of_module("app/books.py");
    let register = |r: &mut Repo, name: &str, route: &str, variable: &str| {
        let handler = r.function("app/books.py", name);
        let line = r.symbol(&handler).start_line;
        r.fact(&handler, fact::API_EXPOSE, route, "GET", line, true);
        r.fact(&handler, fact::API_ROUTER, variable, "", line, true);
    };
    register(&mut r, "every", "/books", "router");
    register(&mut r, "fees", "/fees", "admin");
    register(&mut r, "health", "/health", "app");
    r.import("app/main.py", "app.books", "router", "router");
    r.import("app/main.py", "app.books", "admin", "admin_router");
    r.mount(&main, "/v1", "router", 8);
    r.mount(&main, "/staff", "admin_router", 9);
    expect_routes(
        &r,
        &[
            ("/health", "static"),
            ("/staff/fees", "static"),
            ("/v1/books", "static"),
        ],
    );
    // Something that a function puts into a router of its file is under the
    // prefix of that router too.
    let setup = r.function("app/books.py", "setup");
    let line = r.symbol(&setup).start_line + 1;
    r.fact(&setup, fact::API_EXPOSE, "/late", "GET", line, true);
    r.fact(&setup, fact::API_ROUTER, "admin", "", line, true);
    r.fact(&books, fact::API_EXPOSE, "/unsaid", "GET", 2, true);
    expect_routes(
        &r,
        &[
            ("/health", "static"),
            ("/staff/fees", "static"),
            ("/staff/late", "static"),
            ("/staff/unsaid", "inferred"),
            ("/v1/books", "static"),
            ("/v1/unsaid", "inferred"),
        ],
    );
}

#[test]
fn a_route_on_an_imported_router_may_have_its_prefix() {
    let mut r = Repo::new();
    for path in ["shop/__init__.py", "shop/routes.py", "shop/forms.py", "app.py"] {
        r.file(path, "shop");
    }
    let app = r.id_of_module("app.py");
    let index = r.function("shop/routes.py", "index");
    let line = r.symbol(&index).start_line;
    r.fact(&index, fact::API_EXPOSE, "/index", "GET", line, true);
    let health = r.function("app.py", "health");
    let line = r.symbol(&health).start_line;
    r.fact(&health, fact::API_EXPOSE, "/health", "GET", line, true);
    r.import("shop/routes.py", "shop", "blueprint", "blueprint");
    r.import("shop/forms.py", "shop", "blueprint", "blueprint");
    r.import("app.py", "shop", "blueprint", "blueprint");
    r.mount(&app, "/shop", "blueprint", 5);
    // Nothing says that `index` is on the blueprint and not on something else.
    expect_routes(&r, &[("/health", "static"), ("/shop/index", "inferred")]);
    // With two of them, nothing says which.
    r.file("admin.py", "shop");
    r.import("shop/routes.py", "admin", "admin", "admin");
    r.import("app.py", "admin", "admin", "admin");
    r.mount(&app, "/admin", "admin", 6);
    expect_routes(&r, &[("/health", "static"), ("/index", "inferred")]);
}

#[test]
fn a_route_on_an_imported_router_has_the_prefixes_of_that_one() {
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/routes.py", "app.py"] {
        r.file(path, "shop");
    }
    let books = r.id_of_module("shop/books.py");
    // `books = Blueprint(..., url_prefix="/books")`, and two with no prefix here.
    r.router(&books, "books", "/books", "books");
    for name in ["books", "fees", "app"] {
        r.import("shop/routes.py", "shop.books", name, name);
        let handler = r.function("shop/routes.py", &format!("{name}_index"));
        let line = r.symbol(&handler).start_line;
        r.fact(&handler, fact::API_EXPOSE, &format!("/{name}-index"), "GET", line, true);
        r.fact(&handler, fact::API_ROUTER, name, "", line, true);
    }
    // Only its own prefix is known as long as nothing is seen to mount it, and a
    // blueprint serves nothing by itself.
    let own = [
        ("/app-index", "static"),
        ("/books/books-index", "inferred"),
        ("/fees-index", "static"),
    ];
    expect_routes(&r, &own);
    let app = r.id_of_module("app.py");
    for name in ["books", "fees"] {
        r.import("app.py", "shop.books", name, name);
        r.mount(&app, "/v1", name, 5);
    }
    let mounted = [
        ("/app-index", "static"),
        ("/v1/books/books-index", "static"),
        ("/v1/fees-index", "static"),
    ];
    expect_routes(&r, &mounted);
}

#[test]
fn an_imported_router_goes_with_the_one_that_it_is_put_into() {
    let mut r = Repo::new();
    for path in ["shop/api.py", "shop/routes.py", "app.py"] {
        r.file(path, "shop");
    }
    let api = r.id_of_module("shop/api.py");
    // `api.include_router(books, prefix="/books")`, `api.include_router(fees)`,
    // and one that a function puts into an application of its own.
    r.router(&api, "books", "/books", "api");
    r.router(&api, "fees", "", "api");
    r.router(&api, "staff", "/staff", "()");
    for name in ["books", "fees", "staff"] {
        r.import("shop/routes.py", "shop.api", name, name);
        let handler = r.function("shop/routes.py", &format!("{name}_index"));
        let line = r.symbol(&handler).start_line;
        r.fact(&handler, fact::API_EXPOSE, &format!("/{name}-index"), "GET", line, true);
        r.fact(&handler, fact::API_ROUTER, name, "", line, true);
    }
    let app = r.id_of_module("app.py");
    r.import("app.py", "shop.api", "api", "api");
    r.mount(&app, "/v1", "api", 5);
    expect_routes(
        &r,
        &[
            ("/staff/staff-index", "static"),
            ("/v1/books/books-index", "static"),
            ("/v1/fees-index", "static"),
        ],
    );
}

/// A route in the function or the file `by`, on the router that is told.
fn on_router(r: &mut Repo, by: &str, route: &str, router: &str, is_served: bool) {
    let line = r.symbol(by).start_line + 1;
    r.fact(by, fact::API_EXPOSE, route, "GET", line, true);
    r.fact(by, fact::API_ROUTER, router, "", line, is_served);
}

#[test]
fn a_router_that_nobody_is_seen_to_mount_gives_a_guess() {
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let books = r.function("shop/books.py", "every");
    on_router(&mut r, &books, "/books", "router", false);
    let health = r.function("shop/main.py", "health");
    on_router(&mut r, &health, "/health", "app", true);
    expect_routes(&r, &[("/books", "inferred"), ("/health", "static")]);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop", "books", "books");
    r.mount(&main, "/api", "books.router", 5);
    expect_routes(&r, &[("/api/books", "static"), ("/health", "static")]);
}

#[test]
fn a_function_that_is_given_a_router_registers_on_that_one() {
    // `def add_routes(app): app.include_router(books.router, prefix="/api")`
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/wiring.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let books = r.function("shop/books.py", "every");
    on_router(&mut r, &books, "/books", "router", false);
    let add = r.function("shop/wiring.py", "add_routes");
    r.import("shop/wiring.py", "shop", "books", "books");
    let line = r.symbol(&add).start_line + 1;
    r.mount(&add, "/api", "books.router", line);
    r.fact(&add, fact::API_ROUTER, "add_routes(app)", "", line, false);
    // A router that the function makes itself is another one.
    r.fact(&add, fact::API_EXPOSE, "/own", "GET", line + 1, true);
    r.fact(&add, fact::API_ROUTER, "add_routes()", "", line + 1, true);
    expect_routes(&r, &[("/api/books", "inferred"), ("/own", "static")]);
    // `add_routes(v1)`, with `v1` under "/v1".
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.wiring", "add_routes", "add_routes");
    r.fact(&main, fact::API_MOUNT, "/v1", fact::GIVEN, 5, true);
    r.target("add_routes");
    let expected = [("/own", "static"), ("/v1/api/books", "static")];
    let res = expect_routes(&r, &expected);
    assert_eq!(res.stats.counts.get("EXPOSES_API/external"), None);
    // `print(app)` and `uvicorn.run(app)` are no routers that were not found.
    r.fact(&main, fact::API_MOUNT, "", fact::GIVEN, 6, true);
    r.target("uvicorn.run");
    let res = expect_routes(&r, &expected);
    assert_eq!(res.stats.counts.get("EXPOSES_API/external"), None);
    // `def add_routes(app, admin)`: which of the two `v1` is, is not told.
    r.fact(&add, fact::API_EXPOSE, "/fees", "GET", line + 2, true);
    r.fact(&add, fact::API_ROUTER, "add_routes(admin)", "", line + 2, false);
    let expected = [
        ("/own", "static"),
        ("/v1/api/books", "inferred"),
        ("/v1/fees", "inferred"),
    ];
    expect_routes(&r, &expected);
}

#[test]
fn a_route_is_followed_into_the_function_that_makes_the_application() {
    // `def create(): app = FastAPI(); app.include_router(books); return app`
    let mut r = Repo::new();
    for path in ["shop/v1.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let books = r.function("shop/v1.py", "every");
    r.function("shop/v1.py", "create");
    on_router(&mut r, &books, "/books", "create()", true);
    expect_routes(&r, &[("/books", "static")]);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.v1", "create", "create");
    r.mount(&main, "/v1", "create()", 5);
    expect_routes(&r, &[("/v1/books", "static")]);
}

#[test]
fn a_mount_on_an_imported_router_goes_on_from_that_one() {
    // `api = APIRouter(prefix="/api")`, and `api.include_router(books.router)` in
    // another file than the one that includes `api`.
    let mut r = Repo::new();
    for path in ["shop/api.py", "shop/books.py", "shop/routes.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let api = r.id_of_module("shop/api.py");
    r.router(&api, "api", "/api", "api");
    let books = r.function("shop/books.py", "every");
    on_router(&mut r, &books, "/books", "router", false);
    let routes = r.id_of_module("shop/routes.py");
    r.import("shop/routes.py", "shop.api", "api", "api");
    r.import("shop/routes.py", "shop", "books", "books");
    r.mount(&routes, "", "books.router", 5);
    r.fact(&routes, fact::API_ROUTER, "api", "", 5, true);
    expect_routes(&r, &[("/api/books", "inferred")]);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.api", "api", "api");
    r.mount(&main, "/v1", "api", 5);
    expect_routes(&r, &[("/v1/api/books", "static")]);
}

#[test]
fn a_prefix_takes_the_place_of_the_one_of_a_blueprint() {
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/late.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let books = r.id_of_module("shop/books.py");
    r.router(&books, "bp", "/books", "bp");
    let every = r.function("shop/books.py", "every");
    on_router(&mut r, &every, "/books/all", "bp", false);
    // A route on it in another file does not have its prefix yet.
    let late = r.function("shop/late.py", "late");
    r.import("shop/late.py", "shop.books", "bp", "bp");
    on_router(&mut r, &late, "/late", "bp", false);
    expect_routes(&r, &[("/books/all", "inferred"), ("/books/late", "inferred")]);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.books", "bp", "bp");
    r.fact(&main, fact::API_MOUNT, "/v2", fact::REPLACES, 5, true);
    r.target("bp");
    expect_routes(&r, &[("/v2/all", "static"), ("/v2/late", "static")]);
    // Of one that is not known to be without a prefix nothing is certain.
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let make = r.function("shop/books.py", "make");
    on_router(&mut r, &make, "/books/all", "make()", false);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.books", "make", "make");
    r.fact(&main, fact::API_MOUNT, "/v2", fact::REPLACES, 5, true);
    r.target("make()");
    expect_routes(&r, &[("/v2/books/all", "inferred")]);
}

#[test]
fn a_router_that_is_put_in_here_and_elsewhere_has_both_routes() {
    // `v1.include_router(books)` in its file, and both of them in another one.
    let mut r = Repo::new();
    for path in ["shop/v1.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let every = r.function("shop/v1.py", "every");
    on_router(&mut r, &every, "/v1/books", "v1", false);
    let line = r.symbol(&every).start_line;
    r.fact(&every, fact::API_DOCUMENTED, "/books", "GET", line, true);
    r.target("books");
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop.v1", "v1", "v1");
    r.mount(&main, "", "v1", 5);
    expect_routes(&r, &[("/v1/books", "static")]);
    r.import("shop/main.py", "shop.v1", "books", "books");
    r.mount(&main, "", "books", 6);
    expect_routes(&r, &[("/books", "static"), ("/v1/books", "static")]);
}

#[test]
fn a_router_in_two_others_is_told_for_each_route() {
    let mut r = Repo::new();
    for path in ["shop/api.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let every = r.function("shop/api.py", "every");
    let line = r.symbol(&every).start_line;
    for (route, router) in [("/new/books", "new"), ("/old/books", "old")] {
        r.fact(&every, fact::API_EXPOSE, route, "GET", line, true);
        r.fact(&every, fact::API_ROUTER, router, route, line, false);
    }
    let main = r.id_of_module("shop/main.py");
    for (router, prefix) in [("new", "/a"), ("old", "/b")] {
        r.import("shop/main.py", "shop.api", router, router);
        r.mount(&main, prefix, router, 5);
    }
    expect_routes(&r, &[("/a/new/books", "static"), ("/b/old/books", "static")]);
}

#[test]
fn a_way_that_ends_nowhere_counts_only_when_there_is_no_other() {
    // `routers = [books.router]`, which `main` goes through with a prefix.
    let mut r = Repo::new();
    for path in ["shop/books.py", "shop/api.py", "shop/main.py"] {
        r.file(path, "shop");
    }
    let books = r.function("shop/books.py", "every");
    on_router(&mut r, &books, "/books", "router", false);
    let api = r.id_of_module("shop/api.py");
    r.import("shop/api.py", "shop", "books", "books");
    r.mount(&api, "", "books.router", 3);
    r.fact(&api, fact::API_ROUTER, "routers", "", 3, false);
    expect_routes(&r, &[("/books", "inferred")]);
    let main = r.id_of_module("shop/main.py");
    r.import("shop/main.py", "shop", "books", "books");
    r.mount(&main, "/api", "books.router", 5);
    expect_routes(&r, &[("/api/books", "static")]);
}

#[test]
fn a_route_that_only_a_test_serves_is_not_called_by_the_program() {
    let build = |url: &str, has_route: bool| {
        let mut r = Repo::new();
        for path in ["api/main.py", "client/use.py"] {
            r.file(path, path.split('/').next().unwrap_or(""));
        }
        r.test_file("client/tests/test_use.py", "client");
        if has_route {
            let add = r.function("api/main.py", "add");
            let line = r.symbol(&add).start_line;
            r.fact(&add, fact::API_EXPOSE, "/books", "POST", line, true);
        }
        let fake = r.function("client/tests/test_use.py", "fake");
        let line = r.symbol(&fake).start_line;
        r.fact(&fake, fact::API_EXPOSE, "/books", "POST", line, true);
        let mut found = Vec::new();
        for (path, name) in [("client/use.py", "load"), ("client/tests/test_use.py", "test_load")] {
            let caller = r.function(path, name);
            let line = r.symbol(&caller).start_line;
            r.fact(&caller, fact::API_CALL, url, "POST", line, true);
            found.push(caller);
        }
        let res = run(&r);
        let methods = |caller: &String| {
            edges_from(&res, EdgeType::CallsApi, caller)
                .first()
                .map(|e| e.method.clone())
        };
        let [program, test] = [&found[0], &found[1]].map(|c| methods(c).unwrap_or_else(|| "none".to_string()));
        format!("{program} {test}")
    };
    let here = "http://localhost:8000/books";
    // The test can mean both.
    assert_eq!(build(here, true), "inferred unresolved");
    assert_eq!(build(here, false), "none inferred");
    // The test stands in for a server on the internet, or for this one.
    assert_eq!(build("https://api.library.org/books", true), "unresolved unresolved");
}

#[test]
fn a_file_of_routes_is_mounted_by_its_path() {
    let mut r = Repo::new();
    for path in ["routes/web.php", "routes/admin.php", "config/routes.rb"] {
        r.file(path, "web");
    }
    let web = r.id_of_module("routes/web.php");
    let admin = r.id_of_module("routes/admin.php");
    r.fact(&admin, fact::API_EXPOSE, "/users", "GET", 5, true);
    r.mount(&web, "/admin", "routes/admin.php", 7);
    r.mount(&web, "/near", "./admin.php", 8);
    r.mount(&web, "/gone", "routes/gone.php", 9);
    let res = expect_routes(&r, &[("/admin/users", "static"), ("/near/users", "static")]);
    assert_eq!(res.stats.counts.get("EXPOSES_API/external"), Some(&1));
}

#[test]
fn routers_that_mount_each_other_end() {
    let mut r = Repo::new();
    for path in ["a/a.go", "b/b.go"] {
        r.file(path, "x");
    }
    let a = r.function("a/a.go", "RoutesA");
    let b = r.function("b/b.go", "RoutesB");
    r.fact(&a, fact::API_EXPOSE, "/x", "GET", 11, true);
    r.fact(&b, fact::API_EXPOSE, "/y", "GET", 21, true);
    r.mount(&a, "/b", "b.RoutesB", 12);
    r.mount(&b, "/a", "a.RoutesA", 22);
    r.mount(&a, "/self", "a.RoutesA", 13);
    expect_routes(&r, &[("/a/x", "inferred"), ("/b/y", "inferred")]);
}

#[test]
fn eight_levels_are_followed_and_no_more() {
    let chain = |levels: usize| {
        let mut r = Repo::new();
        let mut functions = Vec::new();
        for n in 0..=levels {
            let path = format!("p{n}/r.ts");
            r.file(&path, "x");
            functions.push(r.function(&path, &format!("routes{n}")));
        }
        let at = |r: &mut Repo, n: usize| r.symbol(&functions[n]).start_line + 1;
        let line = at(&mut r, 0);
        r.fact(&functions[0], fact::API_EXPOSE, "/x", "GET", line, true);
        for n in 0..levels {
            let line = at(&mut r, n + 1);
            let name = format!("routes{n}");
            r.import(&format!("p{}/r.ts", n + 1), &format!("../p{n}/r"), &name, &name);
            r.mount(&functions[n + 1], &format!("/l{n}"), &name, line);
        }
        r
    };
    expect_routes(&chain(8), &[("/l7/l6/l5/l4/l3/l2/l1/l0/x", "static")]);
    expect_routes(&chain(9), &[("/l7/l6/l5/l4/l3/l2/l1/l0/x", "inferred")]);
}

#[test]
fn a_router_with_more_prefixes_than_make_sense_stays_as_it_is() {
    // Three ways at each of eight levels are 6,561 prefixes.
    let mut r = Repo::new();
    r.file("x/r.go", "x");
    let mut functions = Vec::new();
    for n in 0..9 {
        functions.push(r.function("x/r.go", &format!("Routes{n}")));
    }
    r.fact(&functions[0], fact::API_EXPOSE, "/x", "GET", 11, true);
    for n in 0..8 {
        let line = r.symbol(&functions[n + 1]).start_line;
        for way in 0..3 {
            r.mount(
                &functions[n + 1],
                &format!("/{n}{way}"),
                &format!("Routes{n}"),
                line + way,
            );
        }
    }
    expect_routes(&r, &[("/x", "inferred")]);
}

#[test]
fn a_mount_in_a_test_says_nothing_about_the_program() {
    let mut r = Repo::new();
    r.file("web/orders.ts", "web");
    r.test_file("web/orders.test.ts", "web");
    let orders = r.id_of_module("web/orders.ts");
    let test = r.id_of_module("web/orders.test.ts");
    r.fact(&orders, fact::API_EXPOSE, "/list", "GET", 5, true);
    r.import("web/orders.test.ts", "./orders", "router", "router");
    r.mount(&test, "/under-test", "router", 8);
    expect_routes(&r, &[("/list", "static")]);
}

#[test]
fn two_functions_that_can_be_meant_are_not_mounted() {
    let (mut r, main, _) = go();
    r.file("legacy/routes.go", "shop");
    r.function("legacy/routes.go", "Register");
    r.mount(&main, "/orders", "r.Register", 12);
    // The prefix can be theirs, so the route is no longer sure.
    let res = expect_routes(&r, &[("/", "inferred"), ("/{}", "inferred")]);
    assert_eq!(res.stats.counts.get("EXPOSES_API/ambiguous"), Some(&1));
}

#[test]
fn a_client_call_finds_the_whole_route() {
    let mut r = Repo::new();
    for path in ["web/app.ts", "web/orders.ts"] {
        r.file(path, "web");
    }
    r.file("shop/client.ts", "shop");
    let app = r.id_of_module("web/app.ts");
    let orders = r.id_of_module("web/orders.ts");
    r.fact(&orders, fact::API_EXPOSE, "/:id", "GET", 5, true);
    r.import("web/app.ts", "./orders", "router", "router");
    r.mount(&app, "/orders", "router", 8);
    let client = r.function("shop/client.ts", "load");
    r.fact(&client, fact::API_CALL, "/orders/${id}", "GET", 12, true);
    let res = run(&r);
    let id = endpoint_id("GET", "/orders/{}");
    expect(&res, EdgeType::CallsApi, &client, &id, "inferred", 0.60);
}

#[test]
fn many_routes_and_mounts_are_quick() {
    let mut r = Repo::new();
    r.file("cmd/main.go", "x");
    let main = r.function("cmd/main.go", "main");
    r.symbol(&main).end_line = 1_000_000;
    let mut input = std::mem::take(&mut r.input);
    let (template, file) = (input.symbols[1].clone(), input.files[0].clone());
    let mut one = Repo::new();
    for n in 0..2500 {
        let path = format!("p{n}/routes.go");
        input.files.push(argus_core::FileRec {
            id: argus_core::file_id(&path),
            path: path.clone(),
            ..file.clone()
        });
        let id = argus_core::symbol_id(&path, "Register", "function");
        input.symbols.push(argus_core::SymbolRec {
            id: id.clone(),
            name: "Register".into(),
            qualified_name: format!("p{n}.routes.Register"),
            file_path: path.clone(),
            start_line: 10,
            end_line: 20,
            ..template.clone()
        });
        one.fact_in(&path, &id, fact::API_EXPOSE, "/x", "GET", 11, true);
        one.fact_in(
            "cmd/main.go",
            &main,
            fact::API_MOUNT,
            &format!("/{n}"),
            "",
            50 + n,
            true,
        );
        one.target(&format!("p{n}.Register"));
    }
    input.facts = one.input.facts;
    let start = std::time::Instant::now();
    let res = argus_resolve::resolve(&input);
    // Comparing every mount with every function would take minutes.
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    assert_eq!(routes(&res).len(), 2500);
    assert!(routes(&res).iter().any(|(route, _)| route == "GET /77/x"));
}

/// The readers of some languages give a route to its handler, and that can be
/// written below the function that registers the route.
#[test]
fn a_route_is_registered_in_its_line_and_not_where_its_handler_is() {
    for (main, routes, router) in [
        ("cmd/main.go", "orders/routes.go", "orders.Register"),
        ("src/main.rs", "src/orders.rs", "orders::Register"),
    ] {
        let mut r = Repo::new();
        r.file(main, "shop");
        r.file(routes, "shop");
        if main.ends_with(".rs") {
            let orders = r.def(main, "orders", "module");
            r.symbol(&orders).end_line = r.symbol(&orders).start_line;
        }
        let main = r.function(main, "main");
        let register = r.function(routes, "Register");
        let list = r.function(routes, "List");
        let line = r.symbol(&register).start_line + 1;
        assert!(r.symbol(&list).start_line > line);
        r.fact(&list, fact::API_EXPOSE, "/list", "GET", line, true);
        let line = r.symbol(&main).start_line + 1;
        r.mount(&main, "/orders", router, line);
        let found = run(&r);
        assert_eq!(routes_only(&found), ["GET /orders/list"], "{router}");
    }
}

/// A handler of Rust with its route in an attribute, which is above the symbol.
fn documents(r: &mut Repo, path: &str, name: &str, route: &str) -> String {
    let handler = r.function(path, name);
    let line = r.symbol(&handler).start_line;
    r.fact(&handler, fact::API_DOCUMENTED, route, "GET", line - 1, true);
    handler
}

#[test]
fn a_route_written_above_its_handler_is_served_where_a_router_names_it() {
    let mut r = Repo::new();
    for path in ["src/main.rs", "src/books.rs"] {
        r.file(path, "library");
    }
    let books = r.def("src/main.rs", "books", "module");
    r.symbol(&books).end_line = r.symbol(&books).start_line;
    let main = r.function("src/main.rs", "main");
    let router = r.function("src/books.rs", "router");
    documents(&mut r, "src/books.rs", "list", "/");
    documents(&mut r, "src/books.rs", "show", "/{id}");
    // Named by no router, while the others are: not served.
    documents(&mut r, "src/books.rs", "old", "/old");
    let line = r.symbol(&router).start_line + 1;
    r.mount(&router, "", "list", line);
    r.mount(&router, "", "show", line);
    // Without a mount of the router itself the routes are as they are.
    expect_routes(&r, &[("/", "static"), ("/{}", "static")]);
    let line = r.symbol(&main).start_line + 1;
    r.mount(&main, "/books", "books::router", line);
    expect_routes(&r, &[("/books", "static"), ("/books/{}", "static")]);
}

#[test]
fn a_route_written_above_its_handler_when_no_router_is_seen_to_name_it() {
    let mut r = Repo::new();
    for path in [
        "shop/src/a.rs",
        "shop/src/b.rs",
        "shop/src/web.rs",
        "garage/src/cars.rs",
    ] {
        r.file(path, path.split('/').next().unwrap_or(""));
    }
    documents(&mut r, "shop/src/a.rs", "list", "/a");
    // Nobody names anything in the garage, so how it is served is not known.
    documents(&mut r, "garage/src/cars.rs", "cars", "/cars");
    expect_routes(&r, &[("/a", "inferred"), ("/cars", "inferred")]);
    // In the shop a router names one of two functions, and it cannot be told which.
    documents(&mut r, "shop/src/b.rs", "list", "/b");
    documents(&mut r, "shop/src/b.rs", "old", "/old");
    let web = r.function("shop/src/web.rs", "app");
    let line = r.symbol(&web).start_line + 1;
    r.mount(&web, "/api", "list", line);
    expect_routes(&r, &[("/a", "inferred"), ("/b", "inferred"), ("/cars", "inferred")]);
}

#[test]
fn a_documented_handler_with_a_route_of_its_own_has_only_that_one() {
    let mut r = Repo::new();
    r.file("src/main.rs", "garage");
    documents(&mut r, "src/main.rs", "cars", "/cars");
    let main = r.function("src/main.rs", "main");
    let line = r.symbol(&main).start_line + 1;
    r.route_to(&main, "/api/cars", "cars", line);
    expect_routes(&r, &[("/api/cars", "static")]);
}

#[test]
fn a_router_of_rust_that_is_not_found_may_be_any_of_the_name() {
    let mut r = Repo::new();
    for path in ["src/lib.rs", "src/cars.rs", "src/vans.rs"] {
        r.file(path, "garage");
    }
    let app = r.function("src/lib.rs", "app");
    let cars = r.function("src/cars.rs", "router");
    let parts = r.function("src/cars.rs", "parts");
    let vans = r.function("src/vans.rs", "router");
    for (router, route) in [(&cars, "/cars"), (&parts, "/parts"), (&vans, "/vans")] {
        let line = r.symbol(router).start_line;
        r.fact(router, fact::API_EXPOSE, route, "GET", line, true);
    }
    expect_routes(&r, &[("/cars", "static"), ("/parts", "static"), ("/vans", "static")]);
    // `pub use cars::router` in a third file says which one it is. It is not read.
    let line = r.symbol(&app).start_line;
    r.mount(&app, "", "shop::router", line);
    expect_routes(
        &r,
        &[("/cars", "inferred"), ("/parts", "static"), ("/vans", "inferred")],
    );

    // The imports of TypeScript are read: this one is of a package.
    let mut r = Repo::new();
    r.file("web/app.ts", "web");
    r.file("web/cars.ts", "web");
    let app = r.id_of_module("web/app.ts");
    let cars = r.function("web/cars.ts", "router");
    let line = r.symbol(&cars).start_line;
    r.fact(&cars, fact::API_EXPOSE, "/cars", "GET", line, true);
    r.import("web/app.ts", "shop-pages", "router", "router");
    r.mount(&app, "/shop", "router", 8);
    expect_routes(&r, &[("/cars", "static")]);
}

#[test]
fn a_function_of_rust_that_nobody_asks_for_its_routes() {
    let mut r = Repo::new();
    for path in ["shop/src/main.rs", "garage/src/lib.rs"] {
        r.file(path, path.split('/').next().unwrap_or(""));
    }
    let main = r.function("shop/src/main.rs", "main");
    let now = r.function("shop/src/main.rs", "routes_now");
    let before = r.function("shop/src/main.rs", "routes_before");
    let garage = r.function("garage/src/lib.rs", "routes");
    for (router, route) in [(&now, "/new"), (&before, "/old"), (&garage, "/cars")] {
        let line = r.symbol(router).start_line;
        r.fact(router, fact::API_EXPOSE, route, "GET", line, true);
    }
    // No router is followed to its end, so nothing is known of who asks for them.
    expect_routes(&r, &[("/cars", "static"), ("/new", "static"), ("/old", "static")]);
    let line = r.symbol(&main).start_line;
    r.mount(&main, "/api", "routes_now", line);
    expect_routes(&r, &[("/api/new", "static"), ("/cars", "static"), ("/old", "inferred")]);
    // Somebody calls it, from wherever.
    r.call(&main, "", "routes_before", line + 1);
    expect_routes(&r, &[("/api/new", "static"), ("/cars", "static"), ("/old", "static")]);
}

/// An application of Node in `web/app`, and `web/orders` beside it.
fn express(extension: &str) -> (Repo, String, String) {
    let mut r = Repo::new();
    let [app, orders] = ["app", "orders"].map(|name| r.file(&format!("web/{name}.{extension}"), "web"));
    (r, app, orders)
}

#[test]
fn other_files_know_a_router_by_each_of_its_names() {
    // `export { router as orders }; export default router;`
    for (name, expected) in [
        ("default", ("/orders/{}", "static")),
        ("orders", ("/orders/{}", "static")),
        ("items", ("/{}", "inferred")),
    ] {
        let (mut r, app, orders) = express("ts");
        on_router(&mut r, &orders, "/:id", "router,default,orders", false);
        r.import("web/app.ts", "./orders", name, "ordersRouter");
        r.mount(&app, "/orders", "ordersRouter", 5);
        expect_routes(&r, &[expected]);
    }
}

#[test]
fn a_file_that_is_loaded_whole_stands_for_what_it_exports() {
    // `app.use("/orders", require("./orders"))`, and `module.exports = router` there.
    let (mut r, app, orders) = express("js");
    on_router(&mut r, &orders, "/:id", "router,default", false);
    r.import("web/app.js", "./orders", "*", "1_orders");
    r.mount(&app, "/orders", "1_orders", 5);
    expect_routes(&r, &[("/orders/{}", "static")]);
    // Another router of that file is not what it exports.
    let setup = r.function("web/orders.js", "setup");
    on_router(&mut r, &setup, "/staff", "staff", false);
    expect_routes(&r, &[("/orders/{}", "static"), ("/staff", "inferred")]);
}

#[test]
fn a_function_that_a_file_exports_is_called_through_the_file() {
    // `require("./orders")(app)` and `module.exports = (app) => { app.get("/orders", list); }`
    let (mut r, app, _) = express("js");
    let exported = r.function("web/orders.js", "default");
    r.fact(&exported, fact::DEFAULT_EXPORT, "default", "", 1, true);
    on_router(&mut r, &exported, "/orders", "default(app)", false);
    r.import("web/app.js", "./orders", "*", "1_orders");
    expect_routes(&r, &[("/orders", "inferred")]);
    r.fact(&app, fact::API_MOUNT, "/v1", fact::GIVEN, 5, true);
    r.target("1_orders");
    expect_routes(&r, &[("/v1/orders", "static")]);
    // `app.use("/shop", require("./orders")(db))`: the function makes the router.
    let (mut r, app, _) = express("js");
    let exported = r.function("web/orders.js", "default");
    r.fact(&exported, fact::DEFAULT_EXPORT, "default", "", 1, true);
    on_router(&mut r, &exported, "/orders", "default()", false);
    r.import("web/app.js", "./orders", "*", "1_orders");
    r.mount(&app, "/shop", "1_orders()", 5);
    expect_routes(&r, &[("/shop/orders", "static")]);
}

#[test]
fn a_constant_that_holds_a_router_is_the_variable_of_its_file() {
    let (mut r, app, orders) = express("ts");
    r.def("web/orders.ts", "orders", kind::CONSTANT);
    on_router(&mut r, &orders, "/:id", "orders,default", false);
    r.import("web/app.ts", "./orders", "orders", "orders");
    r.mount(&app, "/orders", "orders", 5);
    expect_routes(&r, &[("/orders/{}", "static")]);
}

#[test]
fn an_object_that_is_made_for_its_router_is_followed() {
    // `new Orders().router`: a class can hold more than one.
    let (mut r, app, _) = express("ts");
    let class = r.class("web/orders.ts", "Orders");
    r.symbol(&class).end_line = 60;
    let make = r.method("web/orders.ts", "Orders", "makeRouter");
    on_router(&mut r, &make, "/:id", "Orders().router", false);
    r.import("web/app.ts", "./orders", "Orders", "Orders");
    r.fact(&app, fact::API_MOUNT, "/orders", "", 5, false);
    r.target("Orders()");
    expect_routes(&r, &[("/orders/{}", "inferred")]);
    // `new Orders().makeRouter()`: a function gives one.
    let (mut r, app, _) = express("ts");
    r.class("web/orders.ts", "Orders");
    let make = r.method("web/orders.ts", "Orders", "makeRouter");
    on_router(&mut r, &make, "/:id", "makeRouter()", false);
    r.import("web/app.ts", "./orders", "Orders", "Orders");
    r.mount(&app, "/orders", "Orders().makeRouter()", 5);
    expect_routes(&r, &[("/orders/{}", "static")]);
}

/// A module of NestJS and what it says in its first line: the modules it imports, the
/// controllers it has, and the paths that it gives to those of other modules.
fn nest_module(r: &mut Repo, name: &str, imports: &[&str], controllers: &[&str], paths: &[(&str, &str)]) {
    let file = format!("api/{name}.ts");
    r.file(&file, "api");
    let module = r.class(&file, name);
    let line = r.symbol(&module).start_line;
    for class in imports
        .iter()
        .chain(controllers)
        .chain(paths.iter().map(|(_, class)| class))
    {
        r.import(&file, &format!("./{class}"), class, class);
    }
    for class in imports {
        r.mount(&module, "", class, line);
    }
    for (path, class) in paths {
        r.fact(&module, fact::API_MOUNT, path, fact::CONTROLLERS, line, true);
        r.target(class);
        r.fact(&module, fact::API_ROUTER, &format!("{name}()"), path, line, false);
    }
    r.fact(&module, fact::API_ROUTER, &format!("{name}()"), "", line, false);
    for class in controllers {
        r.mount(&module, "/", class, line);
    }
    r.fact(
        &module,
        fact::API_ROUTER,
        &format!("{name}().controllers"),
        "/",
        line,
        false,
    );
}

/// `@Controller("orders") class Orders { @Get() list() {} }`
fn nest_controller(r: &mut Repo, name: &str, route: &str) {
    let file = format!("api/{name}.ts");
    r.file(&file, "api");
    let class = r.class(&file, name);
    r.symbol(&class).end_line += 20;
    let list = r.method(&file, name, "list");
    let line = r.symbol(&list).start_line + 1;
    // Which versions there are in a path is a setting, so none is sure.
    r.fact(&list, fact::API_EXPOSE, route, "GET", line, !route.contains("//"));
    r.fact(&list, fact::API_ROUTER, &format!("{name}()"), "", line, false);
}

/// `const app = await NestFactory.create(ShopModule); app.setGlobalPrefix("api");`
fn nest_program(r: &mut Repo, file: &str, prefix: &str, module: &str) {
    r.file(file, "api");
    let start = r.function(file, "bootstrap");
    let line = r.symbol(&start).start_line + 1;
    r.import(file, &format!("./{module}"), module, module);
    r.mount(&start, prefix, module, line);
    r.fact(&start, fact::API_ROUTER, "bootstrap()", "", line, true);
}

/// `app.setGlobalPrefix("api", { exclude: ["health", { path: "admin/users", method: RequestMethod.GET }] })`
#[test]
fn a_route_that_an_application_leaves_out_does_not_get_its_prefix() {
    let shop = |left_out: &str| {
        let mut r = Repo::new();
        nest_controller(&mut r, "Health", "/health");
        nest_controller(&mut r, "Orders", "/orders");
        nest_controller(&mut r, "Checks", "v1//health");
        nest_controller(&mut r, "Users", "/users");
        nest_module(&mut r, "AdminModule", &[], &["Users"], &[]);
        let paths = [("admin", "AdminModule")];
        let controllers = ["Health", "Orders", "Checks"];
        nest_module(&mut r, "ShopModule", &["AdminModule"], &controllers, &paths);
        nest_program(&mut r, "api/main.ts", "api", "ShopModule");
        let of_program = |f: &&mut FactSite| f.kind == fact::API_MOUNT && f.file_path == "api/main.ts";
        let mount = r.input.facts.iter_mut().find(of_program);
        mount.expect("the mount of the program").detail = left_out.to_string();
        r
    };
    let expected = [
        ("/admin/users", "static"),
        ("/api/orders", "static"),
        ("/health", "static"),
        ("/v1/health", "inferred"),
    ];
    expect_routes(&shop("except * /health GET /admin/users"), &expected);
    // The path of the module is a part of the route, and so is its method.
    let expected = [
        ("/api/admin/users", "static"),
        ("/api/health", "static"),
        ("/api/orders", "static"),
        ("/api/v1/health", "inferred"),
    ];
    expect_routes(&shop("except * /users POST /health"), &expected);
}

#[test]
fn the_controllers_of_a_module_can_have_a_path_that_its_imports_do_not_have() {
    let mut r = Repo::new();
    nest_controller(&mut r, "Users", "/users");
    nest_controller(&mut r, "Items", "/items");
    nest_controller(&mut r, "Old", "/old");
    nest_module(&mut r, "ItemsModule", &[], &["Items"], &[]);
    nest_module(&mut r, "AdminModule", &["ItemsModule"], &["Users"], &[]);
    let paths = [("admin", "AdminModule")];
    nest_module(&mut r, "ShopModule", &["AdminModule"], &[], &paths);
    // A controller that is in no module is not served.
    let expected = [
        ("/admin/users", "inferred"),
        ("/items", "inferred"),
        ("/old", "inferred"),
    ];
    expect_routes(&r, &expected);
    nest_program(&mut r, "api/main.ts", "api", "ShopModule");
    let expected = [
        ("/api/admin/users", "static"),
        ("/api/items", "static"),
        ("/old", "inferred"),
    ];
    expect_routes(&r, &expected);
}

#[test]
fn a_version_stands_in_front_of_the_path_that_a_module_gives_its_controllers() {
    let mut r = Repo::new();
    nest_controller(&mut r, "Users", "/v2//users");
    nest_controller(&mut r, "Items", "/v1//items");
    nest_module(&mut r, "ItemsModule", &[], &["Items"], &[]);
    nest_module(&mut r, "AdminModule", &["ItemsModule"], &["Users"], &[]);
    let paths = [("admin", "AdminModule")];
    nest_module(&mut r, "ShopModule", &["AdminModule"], &[], &paths);
    nest_program(&mut r, "api/main.ts", "api", "ShopModule");
    let expected = [("/api/v1/items", "inferred"), ("/api/v2/admin/users", "inferred")];
    expect_routes(&r, &expected);
}

#[test]
fn a_module_that_two_programs_import_is_served_by_both() {
    let mut r = Repo::new();
    nest_controller(&mut r, "Health", "/health");
    nest_module(&mut r, "CommonModule", &[], &["Health"], &[]);
    nest_module(&mut r, "ShopModule", &["CommonModule"], &[], &[]);
    nest_module(&mut r, "WorkerModule", &["CommonModule"], &[], &[]);
    nest_program(&mut r, "api/main.ts", "api", "ShopModule");
    nest_program(&mut r, "api/worker.ts", "", "WorkerModule");
    expect_routes(&r, &[("/api/health", "static"), ("/health", "static")]);
}

#[test]
fn modules_that_import_each_other_in_very_many_ways_are_followed_to_the_end() {
    let mut r = Repo::new();
    nest_controller(&mut r, "Health", "/health");
    // Each imports all the ones behind it: from the first to the last there are more
    // than a million ways, and all say the same.
    let names: Vec<String> = (0..22).map(|n| format!("Module{n}")).collect();
    for (n, name) in names.iter().enumerate() {
        let behind: Vec<&str> = names[n + 1..].iter().map(String::as_str).collect();
        let controllers: &[&str] = if behind.is_empty() { &["Health"] } else { &[] };
        nest_module(&mut r, name, &behind, controllers, &[]);
    }
    nest_program(&mut r, "api/main.ts", "api", "Module0");
    expect_routes(&r, &[("/api/health", "static")]);
}
