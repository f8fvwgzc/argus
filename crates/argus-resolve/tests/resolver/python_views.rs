//! What a view of Django answers, and where the path to it begins.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{endpoint_id, fact, EdgeType};

/// `config/settings.py` begins in `config/urls.py`, which includes `shop/urls.py` under
/// `/shop`. That one has the views of `shop/views.py`.
fn django() -> Repo {
    let mut r = Repo::new();
    for path in ["config/settings.py", "config/urls.py", "shop/urls.py", "shop/views.py"] {
        r.file(path, "");
    }
    let settings = r.id_of_module("config/settings.py");
    r.mount(&settings, "", "config.urls:urlpatterns", 1);
    let urls = r.id_of_module("config/urls.py");
    r.mount(&urls, "/shop", "shop.urls:urlpatterns", 5);
    r.fact(&urls, fact::API_ROUTER, fact::URL_PATTERNS, "", 5, false);
    r.import("shop/urls.py", "shop", "views", "views");
    r
}

/// `path(route, view)` in a list of `shop/urls.py`.
fn path(r: &mut Repo, (list, line): (&str, i64), route: &str, detail: &str, view: &str) {
    let urls = r.id_of_module("shop/urls.py");
    r.fact(&urls, fact::API_EXPOSE, route, detail, line, true);
    r.target(view);
    r.fact(&urls, fact::API_ROUTER, list, "", line, false);
}

#[test]
fn a_view_is_served_where_its_file_is_included() {
    let mut r = django();
    let orders = r.function("shop/views.py", "orders");
    let save = r.function("shop/views.py", "save");
    r.fact(&save, fact::API_ANSWERS, "/", "POST", 3, true);
    path(
        &mut r,
        (fact::URL_PATTERNS, 4),
        "/orders/",
        fact::OF_VIEW,
        "views.orders",
    );
    path(&mut r, (fact::URL_PATTERNS, 5), "/save/", fact::OF_VIEW, "views.save");
    let res = run(&r);
    let any = endpoint_id("ANY", "/shop/orders");
    expect(&res, EdgeType::ExposesApi, &orders, &any, "static", 0.90);
    let post = endpoint_id("POST", "/shop/save");
    expect(&res, EdgeType::ExposesApi, &save, &post, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::ExposesApi, &save).len(), 1);
}

#[test]
fn a_file_is_included_with_its_list_and_no_other() {
    let mut r = django();
    let orders = r.function("shop/views.py", "orders");
    path(&mut r, ("old_patterns", 9), "/orders/", fact::OF_VIEW, "views.orders");
    let res = run(&r);
    let guess = endpoint_id("ANY", "/orders");
    expect(&res, EdgeType::ExposesApi, &orders, &guess, "inferred", 0.50);
    assert_eq!(edges_from(&res, EdgeType::ExposesApi, &orders).len(), 1);

    // `path("old/", include(urls.old_patterns))`, and `include(shop_urls)` of the whole file
    r.import("config/urls.py", "shop", "urls", "shop_urls");
    let urls = r.id_of_module("config/urls.py");
    for (line, prefix, target) in [(6, "/old", "shop_urls.old_patterns"), (7, "/new", "shop_urls")] {
        r.fact(&urls, fact::API_MOUNT, prefix, fact::URL_PATTERNS, line, true);
        r.target(target);
        r.fact(&urls, fact::API_ROUTER, fact::URL_PATTERNS, "", line, false);
    }
    let res = run(&r);
    let old = endpoint_id("ANY", "/old/orders");
    expect(&res, EdgeType::ExposesApi, &orders, &old, "static", 0.90);
    assert_eq!(edges_from(&res, EdgeType::ExposesApi, &orders).len(), 1);
}

#[test]
fn a_file_that_takes_its_list_from_another_one_is_followed() {
    let mut r = django();
    r.file("shop/routes.py", "");
    r.import("shop/urls.py", "shop.routes", "urlpatterns", "urlpatterns");
    r.import("shop/routes.py", "shop", "views", "views");
    let orders = r.function("shop/views.py", "orders");
    let routes = r.id_of_module("shop/routes.py");
    r.fact(&routes, fact::API_EXPOSE, "/orders/", fact::OF_VIEW, 4, true);
    r.target("views.orders");
    r.fact(&routes, fact::API_ROUTER, fact::URL_PATTERNS, "", 4, false);
    let whole = endpoint_id("ANY", "/shop/orders");
    expect(&run(&r), EdgeType::ExposesApi, &orders, &whole, "static", 0.90);
}

#[test]
fn a_class_answers_with_its_methods_and_those_of_its_bases() {
    let mut r = django();
    r.file("shop/base.py", "");
    let base = r.class("shop/base.py", "Base");
    let base_get = r.method("shop/base.py", "Base", "get");
    let mixin = r.class("shop/base.py", "Mixin");
    r.method("shop/base.py", "Mixin", "delete");
    r.fact(&base, fact::INHERITS, "View", "", 1, true);
    r.import("shop/base.py", "django.views", "View", "View");
    let orders = r.class("shop/views.py", "Orders");
    let post = r.method("shop/views.py", "Orders", "post");
    r.method("shop/views.py", "Orders", "helper");
    r.import("shop/views.py", "shop.base", "Base", "Base");
    r.import("shop/views.py", "shop.base", "Mixin", "Mixin");
    r.import("shop/views.py", "rest_framework", "generics", "generics");
    for (line, written) in [(2, "Mixin"), (3, "Base"), (4, "generics.DestroyAPIView")] {
        r.fact(&orders, fact::INHERITS, written, "", line, true);
    }
    path(
        &mut r,
        (fact::URL_PATTERNS, 4),
        "/orders/",
        fact::OF_VIEW,
        "views.Orders",
    );
    let res = run(&r);
    let at = |method: &str| endpoint_id(method, "/shop/orders");
    expect(&res, EdgeType::ExposesApi, &post, &at("POST"), "static", 0.90);
    expect(&res, EdgeType::ExposesApi, &base_get, &at("GET"), "static", 0.90);
    // Two of its bases have it, and which one runs is for the language to say.
    expect(&res, EdgeType::ExposesApi, &orders, &at("DELETE"), "static", 0.90);
    let all = res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi);
    assert_eq!(all.count(), 3);
    assert!(edges_from(&res, EdgeType::ExposesApi, &mixin).is_empty());
}

#[test]
fn a_base_that_is_only_called_like_one_of_the_framework_is_a_guess() {
    let mut r = django();
    let orders = r.class("shop/views.py", "Orders");
    r.fact(&orders, fact::INHERITS, "ListAPIView", "", 2, true);
    path(
        &mut r,
        (fact::URL_PATTERNS, 4),
        "/orders/",
        fact::OF_VIEW,
        "views.Orders",
    );
    let get = endpoint_id("GET", "/shop/orders");
    expect(&run(&r), EdgeType::ExposesApi, &orders, &get, "inferred", 0.50);
    r.import("shop/views.py", "rest_framework.generics", "ListAPIView", "ListAPIView");
    expect(&run(&r), EdgeType::ExposesApi, &orders, &get, "static", 0.90);
}

#[test]
fn a_view_set_answers_behind_its_route_too() {
    let mut r = django();
    let books = r.class("shop/views.py", "Books");
    let list = r.method("shop/views.py", "Books", "list");
    let close = r.method("shop/views.py", "Books", "close");
    r.fact(&close, fact::API_ANSWERS, "/{pk}/close", "POST", 9, true);
    r.import("shop/views.py", "rest_framework", "viewsets", "viewsets");
    r.fact(&books, fact::INHERITS, "viewsets.ReadOnlyModelViewSet", "", 2, true);
    path(
        &mut r,
        (fact::URL_PATTERNS, 4),
        "/books",
        fact::OF_VIEW_SET,
        "views.Books",
    );
    let res = run(&r);
    for (by, method, route) in [
        (&list, "GET", "/shop/books"),
        (&books, "GET", "/shop/books/{pk}"),
        (&close, "POST", "/shop/books/{pk}/close"),
    ] {
        expect(
            &res,
            EdgeType::ExposesApi,
            by,
            &endpoint_id(method, route),
            "static",
            0.90,
        );
    }
    let all = res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi);
    assert_eq!(all.count(), 3);

    // `http_method_names = ["get"]`
    r.fact(&books, fact::API_ANSWERS, "/", "GET", 3, true);
    let closed = endpoint_id("POST", "/shop/books/{pk}/close");
    assert!(edge(&run(&r), EdgeType::ExposesApi, &close, &closed).is_none());
}

#[test]
fn a_route_can_say_which_function_of_a_view_set_answers() {
    let mut r = django();
    let books = r.class("shop/views.py", "Books");
    let restock = r.method("shop/views.py", "Books", "restock");
    let post = format!("{}POST restock", fact::OF_ACTION);
    let get = format!("{}GET list", fact::OF_ACTION);
    path(&mut r, (fact::URL_PATTERNS, 4), "/books/", &post, "views.Books");
    path(&mut r, (fact::URL_PATTERNS, 4), "/books/", &get, "views.Books");
    let res = run(&r);
    let at = |method: &str| endpoint_id(method, "/shop/books");
    expect(&res, EdgeType::ExposesApi, &restock, &at("POST"), "static", 0.90);
    // The library has it.
    expect(&res, EdgeType::ExposesApi, &books, &at("GET"), "static", 0.90);
}

#[test]
fn a_view_that_is_not_found_leaves_its_route() {
    let mut r = django();
    r.import("shop/urls.py", "django.views.generic", "TemplateView", "TemplateView");
    path(
        &mut r,
        (fact::URL_PATTERNS, 4),
        "/about/",
        fact::OF_VIEW,
        "TemplateView",
    );
    path(&mut r, (fact::URL_PATTERNS, 5), "/lost/", fact::OF_VIEW, "views.lost");
    let res = run(&r);
    let urls = r.id_of_module("shop/urls.py");
    let about = endpoint_id("GET", "/shop/about");
    expect(&res, EdgeType::ExposesApi, &urls, &about, "static", 0.90);
    let lost = endpoint_id("ANY", "/shop/lost");
    expect(&res, EdgeType::ExposesApi, &urls, &lost, "static", 0.90);
}
