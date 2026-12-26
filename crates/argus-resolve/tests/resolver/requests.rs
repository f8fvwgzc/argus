//! Requests whose address another file or a function has a part in: `api.get("/orders")`,
//! `fetch(ORDERS)`, `send("/orders")`.

use crate::support::*;
use argus_core::{fact, EdgeType, NodeLabel, Resolved};

/// A server with these endpoints, `GET /api/orders`, and a web app with a function `load`
/// that imports `api` from `web/api.ts`.
fn shop(endpoints: &[&str]) -> (Repo, String) {
    let mut r = Repo::new();
    r.file("server/app.ts", "server");
    for (i, endpoint) in endpoints.iter().enumerate() {
        let handler = r.function("server/app.ts", &format!("handler{i}"));
        let (method, route) = endpoint.split_once(' ').expect("a method and a route");
        r.fact(&handler, fact::API_EXPOSE, route, method, 1 + i as i64, true);
    }
    r.file("web/api.ts", "web");
    r.file("web/orders.ts", "web");
    r.import("web/orders.ts", "./api", "api", "api");
    let load = r.function("web/orders.ts", "load");
    (r, load)
}

/// Says that `by` sends a request, as the reader writes it. `alone` is what the call alone
/// says of it: `GET /orders`, only `GET` when it says nothing of the address, and "" when
/// nothing there says that it is a request.
fn asks(r: &mut Repo, by: &str, request: &str, alone: &str) {
    let (method, key) = alone.split_once(' ').unwrap_or((alone, ""));
    r.fact(by, fact::API_CALL, key, method, 30, true);
    r.target(request);
}

/// Says what the names at the top of a file are: `client` at an address, or the address.
fn client(r: &mut Repo, path: &str, names: &str, base: &str, of: &str) {
    let module = r.id_of_module(path);
    r.fact(&module, fact::HTTP_CLIENT, names, base, 1, true);
    r.target(of);
}

fn address(r: &mut Repo, path: &str, names: &str, address: &str) {
    let module = r.id_of_module(path);
    r.fact(&module, fact::ADDRESS, names, "", 1, false);
    r.target(address);
}

/// A function of a file that gives an address, or sends to one that it is given.
fn gives(r: &mut Repo, path: &str, name: &str, addresses: &[&str]) {
    let function = r.function(path, name);
    for (i, address) in addresses.iter().enumerate() {
        r.fact(&function, fact::ADDRESS, "()", "", 1 + i as i64, false);
        r.target(address);
    }
}

fn sends(r: &mut Repo, function: &str, requests: &[(&str, &str)]) {
    for (i, (method, request)) in requests.iter().enumerate() {
        r.fact(function, fact::SENDS, "", method, 10 + i as i64, true);
        r.target(request);
    }
}

/// `GET /api/orders inferred 0.60` for each request of a function.
fn asked_by(res: &Resolved, by: &str) -> Vec<String> {
    let edges = edges_from(res, EdgeType::CallsApi, by).into_iter();
    let shown = edges.map(|e| {
        let name = &node(res, NodeLabel::ApiEndpoint, &e.to).name;
        format!("{name} {} {:.2}", e.method, e.confidence)
    });
    let mut shown: Vec<String> = shown.collect();
    shown.sort();
    shown
}

#[test]
fn a_client_of_another_file_has_its_base_in_front() {
    // Its name at the top, or the ones that it is exported by.
    for names in ["api", "http,api", "inner,default,api"] {
        let (mut r, load) = shop(&["GET /api/orders", "GET /orders", "PUT /api/orders"]);
        client(&mut r, "web/api.ts", names, "/api", "");
        asks(&mut r, &load, "api.get(/orders)", "GET /orders");
        assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"], "{names}");
    }
    // The verbs of `openapi-fetch` are capitals.
    let (mut r, load) = shop(&["GET /api/orders", "POST /api/orders"]);
    client(&mut r, "web/api.ts", "api", "/api", "");
    asks(&mut r, &load, "api.POST(/orders,{body:${}})", "");
    assert_eq!(asked_by(&run(&r), &load), ["POST /api/orders inferred 0.60"]);
    let (mut r, load) = shop(&["GET /api/orders", "POST /api/orders", "PUT /api/orders"]);
    client(&mut r, "web/api.ts", "api", "/api/", "");
    asks(&mut r, &load, "api({url:/orders,method:post})", "");
    asks(&mut r, &load, "api.request({url:/orders,method:PUT})", "PUT /orders");
    let found = ["POST /api/orders inferred 0.60", "PUT /api/orders inferred 0.60"];
    assert_eq!(asked_by(&run(&r), &load), found);
}

/// `cache.get("/orders")` is no request, whatever routes there are.
#[test]
fn a_name_that_its_file_does_not_call_a_client_sends_nothing() {
    let (mut r, load) = shop(&["GET /orders"]);
    asks(&mut r, &load, "api.get(/orders)", "");
    // A client has no such function.
    let other = r.function("web/orders.ts", "other");
    r.import("web/orders.ts", "./http", "http", "http");
    r.file("web/http.ts", "web");
    client(&mut r, "web/http.ts", "http", "", "");
    asks(&mut r, &other, "http.interceptors.use(/orders)", "");
    let res = run(&r);
    assert!(asked_by(&res, &load).is_empty());
    assert!(asked_by(&res, &other).is_empty());
    assert_eq!(res.stats.get(EdgeType::CallsApi, "external"), 0);
}

#[test]
fn a_client_that_is_not_found_is_asked_as_the_call_says_it() {
    let (mut r, load) = shop(&["GET /orders"]);
    asks(&mut r, &load, "api.get(/orders)", "GET /orders");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.60"]);
    // So is one whose base no route has: a proxy can take `/api` away.
    client(&mut r, "web/api.ts", "api", "/api", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.60"]);
}

#[test]
fn a_path_without_a_slash_is_one_only_behind_a_client() {
    let (mut r, load) = shop(&["GET /api/orders", "GET /orders"]);
    asks(&mut r, &load, "api.get(orders)", "GET");
    assert!(asked_by(&run(&r), &load).is_empty());
    client(&mut r, "web/api.ts", "api", "/api", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"]);
}

#[test]
fn a_client_is_followed_to_the_one_that_it_is_made_of() {
    let (mut r, load) = shop(&["GET /api/orders", "GET /v2/orders"]);
    r.file("web/http.ts", "web");
    r.import("web/api.ts", "./http", "createHttp", "createHttp");
    client(&mut r, "web/http.ts", "createHttp()", "/api", "");
    client(&mut r, "web/api.ts", "api", "", "createHttp()");
    asks(&mut r, &load, "api.get(/orders)", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"]);
    // Its own address comes first.
    r.input.facts.retain(|f| f.key != "api");
    client(&mut r, "web/api.ts", "api", "/v2", "createHttp()");
    assert_eq!(asked_by(&run(&r), &load), ["GET /v2/orders inferred 0.60"]);
    // What is made of something else is no client: `baseSchema.extend({ ... })`.
    r.input.facts.retain(|f| f.key != "createHttp()");
    assert!(asked_by(&run(&r), &load).is_empty());
}

#[test]
fn a_client_is_found_through_a_file_that_hands_it_on() {
    let (mut r, load) = shop(&["GET /api/orders"]);
    r.file("web/http.ts", "web");
    r.import("web/api.ts", "./http", "http", "api");
    client(&mut r, "web/http.ts", "http", "${API_URL}/api", "");
    asks(&mut r, &load, "api.get(/orders)", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.50"]);
    // `import * as lib from "./api"`
    let all = r.function("web/orders.ts", "all");
    r.import("web/orders.ts", "./api", "*", "lib");
    asks(&mut r, &all, "lib.api.get(/orders)", "");
    assert_eq!(asked_by(&run(&r), &all), ["GET /api/orders inferred 0.50"]);
    let each = r.function("web/orders.ts", "each");
    asks(&mut r, &each, "lib.api({url:/orders})", "");
    assert_eq!(asked_by(&run(&r), &each), ["GET /api/orders inferred 0.50"]);
}

/// `createApi = (url) => axios.create({ baseURL: url })` in one file, and
/// `api = createApi("/api")` in another one.
#[test]
fn a_client_is_made_of_what_a_function_is_given() {
    let (mut r, load) = shop(&["GET /api/orders", "GET /new/v2/api/orders", "GET /orders"]);
    r.file("web/http.ts", "web");
    r.import("web/api.ts", "./http", "createApi", "createApi");
    client(&mut r, "web/http.ts", "createApi()", "${0}", "");
    client(&mut r, "web/api.ts", "api", "", "createApi(/api,{})");
    asks(&mut r, &load, "api.get(/orders)", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"]);
    // It hands on what it is given to another one.
    r.input.facts.retain(|f| f.key != "createApi()");
    r.file("web/base.ts", "web");
    r.import("web/http.ts", "./base", "createHttp", "createHttp");
    client(&mut r, "web/http.ts", "createApi()", "", "createHttp(/new/v2${0})");
    client(&mut r, "web/base.ts", "createHttp()", "${0}", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /new/v2/api/orders inferred 0.60"]);
    // Without anything the base is not known, and the rest has to be the whole path.
    r.input.facts.retain(|f| f.key != "api");
    client(&mut r, "web/api.ts", "api", "", "createHttp()");
    r.import("web/api.ts", "./base", "createHttp", "createHttp");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.50"]);
}

/// Of a base that only the environment has, nothing is known but that it stands in front.
/// The address is not written out then, and the edge is weaker.
#[test]
fn a_client_without_a_written_base_asks_for_the_path() {
    for (base, confidence) in [("", "0.60"), ("${process.env.API_URL}", "0.50"), ("${}", "0.50")] {
        let (mut r, load) = shop(&["GET /orders", "GET /api/orders"]);
        client(&mut r, "web/api.ts", "api", base, "");
        asks(&mut r, &load, "api.get(/orders)", "");
        let asked = format!("GET /orders inferred {confidence}");
        assert_eq!(asked_by(&run(&r), &load), [asked], "{base}");
    }
}

#[test]
fn a_host_of_the_internet_leaves_the_request_open() {
    let (mut r, load) = shop(&["GET /orders"]);
    client(&mut r, "web/api.ts", "api", "https://api.example.com", "");
    asks(&mut r, &load, "api.get(/orders)", "GET /orders");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders unresolved 0.00"]);
}

#[test]
fn an_address_is_taken_from_the_file_that_has_it() {
    let (mut r, load) = shop(&["GET /api/orders", "DELETE /api/orders/{}", "GET /api/users"]);
    r.file("web/env.ts", "web");
    r.import("web/api.ts", "./env", "BASE", "BASE");
    r.import("web/orders.ts", "./api", "*", "urls");
    for (name, original) in [("ORDERS", "ORDERS"), ("PATHS", "ROUTES"), ("PREFIX", "PREFIX")] {
        r.import("web/orders.ts", "./api", original, name);
    }
    address(&mut r, "web/env.ts", "BASE", "${process.env.API_URL}/api");
    address(&mut r, "web/api.ts", "ORDERS", "${BASE}/orders");
    address(&mut r, "web/api.ts", "PREFIX", "/api");
    address(&mut r, "web/api.ts", "ROUTES", "{users:{list:/api/users}}");
    asks(&mut r, &load, "${ORDERS}", "GET");
    asks(&mut r, &load, "${ORDERS}/${}", "DELETE ${ORDERS}/${id}");
    asks(&mut r, &load, "${PATHS.users.list}", "GET");
    let all = r.function("web/orders.ts", "all");
    asks(&mut r, &all, "${urls.ORDERS}", "GET");
    asks(&mut r, &all, "${urls.ROUTES.users.list}", "GET");
    asks(&mut r, &all, "${PREFIX}/orders/${}", "DELETE ${PREFIX}/orders/${id}");
    let found = [
        "DELETE /api/orders/{} inferred 0.50",
        "GET /api/orders inferred 0.50",
        "GET /api/users inferred 0.50",
    ];
    let res = run(&r);
    assert_eq!(asked_by(&res, &load), found);
    assert_eq!(asked_by(&res, &all), found);
    assert_eq!(res.stats.get(EdgeType::CallsApi, "external"), 0);
}

#[test]
fn an_address_that_nobody_says_leads_nowhere() {
    let (mut r, load) = shop(&["GET /api/orders"]);
    address(&mut r, "web/api.ts", "ROUTES", "{users:/api/users}");
    r.import("web/orders.ts", "./api", "ROUTES", "ROUTES");
    r.import("web/orders.ts", "./api", "ORDERS", "ORDERS");
    asks(&mut r, &load, "${ROUTES.orders}", "GET");
    asks(&mut r, &load, "${ORDERS}", "GET");
    // A circle.
    address(&mut r, "web/api.ts", "LOOP", "${api}/orders");
    r.import("web/orders.ts", "./api", "LOOP", "LOOP");
    r.import("web/api.ts", "./orders", "LOOP", "api");
    asks(&mut r, &load, "${LOOP}", "GET");
    assert!(asked_by(&run(&r), &load).is_empty());
}

#[test]
fn a_function_gives_the_address_for_what_it_is_given() {
    let (mut r, load) = shop(&["GET /api/orders/{}", "GET /api/orders/{}/items", "GET /api/users"]);
    gives(&mut r, "web/api.ts", "orderUrl", &["/api/orders/${}${1=}"]);
    // `isWhole(path) ? path : BASE + path`
    gives(&mut r, "web/api.ts", "withBase", &["${0}", "${process.env.BASE}${0}"]);
    gives(&mut r, "web/api.ts", "openOrClosed", &["/api/open", "/api/closed"]);
    for name in ["orderUrl", "withBase", "openOrClosed"] {
        r.import("web/orders.ts", "./api", name, name);
    }
    asks(&mut r, &load, "${orderUrl(${})}", "GET");
    asks(&mut r, &load, "${orderUrl(${},/items)}", "GET");
    asks(&mut r, &load, "${withBase(/api/users)}", "GET");
    // It can be two things.
    asks(&mut r, &load, "${openOrClosed()}", "GET");
    asks(&mut r, &load, "${missing(/api/users)}", "GET");
    assert_eq!(
        asked_by(&run(&r), &load),
        [
            "GET /api/orders/{} inferred 0.50",
            "GET /api/orders/{}/items inferred 0.50",
            "GET /api/users inferred 0.50",
        ]
    );
}

/// `${basePath()}/orders`: with nothing in front it is the path, and with something that is
/// not known too.
#[test]
fn a_function_that_can_give_nothing_is_not_known() {
    let (mut r, load) = shop(&["GET /orders"]);
    gives(&mut r, "web/api.ts", "basePath", &["", "/${0}"]);
    r.import("web/orders.ts", "./api", "basePath", "basePath");
    asks(&mut r, &load, "${basePath()}/orders", "GET");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.50"]);
}

#[test]
fn what_a_function_sends_is_a_request_of_its_caller() {
    let (mut r, load) = shop(&["GET /api/orders", "POST /api/orders", "GET /orders"]);
    let send = r.function("web/api.ts", "send");
    r.import("web/orders.ts", "./api", "send", "send");
    sends(&mut r, &send, &[("${1.method=GET}", "/api${0}")]);
    asks(&mut r, &load, "send(/orders)", "");
    asks(&mut r, &load, "send(/orders,{method:POST})", "");
    let res = run(&r);
    let found = ["GET /api/orders inferred 0.60", "POST /api/orders inferred 0.60"];
    assert_eq!(asked_by(&res, &load), found);
    assert!(asked_by(&res, &send).is_empty());
    // Nobody can say what the options have.
    let any = r.function("web/orders.ts", "any");
    asks(&mut r, &any, "send(/orders,${})", "");
    assert_eq!(asked_by(&run(&r), &any), ["ANY /api/orders unresolved 0.00"]);
}

/// The functions that a generator writes put two objects together:
/// `client({ ...config, ...options })`.
#[test]
fn what_two_arguments_have_is_put_together() {
    let (mut r, load) = shop(&["GET /api/orders", "DELETE /api/orders", "PUT /api/orders"]);
    let send = r.function("web/api.ts", "send");
    r.import("web/orders.ts", "./api", "send", "send");
    sends(
        &mut r,
        &send,
        &[("${1.method=${0.method=GET}}", "/api${1.url=${0.url}}")],
    );
    asks(&mut r, &load, "send({url:/orders})", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"]);
    // The second one is an argument of the caller: `(options) => send({ ... }, options)`.
    asks(&mut r, &load, "send({url:/orders,method:DELETE},${})", "");
    asks(&mut r, &load, "send({url:/orders,method:GET},{method:PUT})", "");
    let found = [
        "DELETE /api/orders inferred 0.60",
        "GET /api/orders inferred 0.60",
        "PUT /api/orders inferred 0.60",
    ];
    assert_eq!(asked_by(&run(&r), &load), found);
}

/// `fetch(input)` can be given a request, and mostly is given a text.
#[test]
fn a_text_that_is_sent_has_no_method_of_its_own() {
    let (mut r, load) = shop(&["GET /orders", "POST /orders"]);
    let send = r.function("web/api.ts", "send");
    r.import("web/orders.ts", "./api", "send", "send");
    sends(&mut r, &send, &[("${0.method=GET}", "${0}")]);
    asks(&mut r, &load, "send(/orders)", "");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.60"]);
    // `send(new Request("/orders", { method: "POST" }))`
    let add = r.function("web/orders.ts", "add");
    asks(&mut r, &add, "send({...{method:POST},url:/orders})", "");
    assert_eq!(asked_by(&run(&r), &add), ["POST /orders inferred 0.60"]);
}

#[test]
fn a_function_that_sends_nothing_makes_no_request() {
    let (mut r, load) = shop(&["GET /orders"]);
    r.function("web/api.ts", "translate");
    r.import("web/orders.ts", "./api", "translate", "translate");
    r.import("web/orders.ts", "some-package", "fetcher", "fetcher");
    asks(&mut r, &load, "translate(/orders)", "");
    asks(&mut r, &load, "fetcher(/orders)", "");
    // One of the same name in a file that is not imported.
    r.file("web/other.ts", "web");
    let other = r.function("web/other.ts", "push");
    sends(&mut r, &other, &[("GET", "${0}")]);
    asks(&mut r, &load, "push(/orders)", "");
    let res = run(&r);
    assert!(asked_by(&res, &load).is_empty());
    assert_eq!(res.stats.get(EdgeType::CallsApi, "external"), 0);
}

#[test]
fn an_address_is_handed_on_from_function_to_function() {
    let (mut r, load) = shop(&["GET /api/v1/orders", "DELETE /api/v1/orders/{}"]);
    client(&mut r, "web/api.ts", "api", "/api", "");
    let read = r.function("web/api.ts", "read");
    let remove = r.function("web/api.ts", "remove");
    let send = r.function("web/api.ts", "send");
    sends(&mut r, &send, &[("${1.method=GET}", "/api${0}")]);
    sends(&mut r, &read, &[("", "send(/v1${0})")]);
    sends(&mut r, &remove, &[("", "send(/v1${0},{...${1},method:DELETE})")]);
    for name in ["read", "remove"] {
        r.import("web/orders.ts", "./api", name, name);
    }
    asks(&mut r, &load, "read(/orders)", "");
    asks(&mut r, &load, "remove(/orders/7,{method:GET})", "");
    let found = [
        "DELETE /api/v1/orders/{} inferred 0.60",
        "GET /api/v1/orders inferred 0.60",
    ];
    assert_eq!(asked_by(&run(&r), &load), found);
}

#[test]
fn functions_that_hand_on_to_each_other_come_to_an_end() {
    let (mut r, load) = shop(&["GET /orders"]);
    let (first, second) = (r.function("web/api.ts", "first"), r.function("web/api.ts", "second"));
    sends(&mut r, &first, &[("", "second(/a${0})")]);
    sends(&mut r, &second, &[("", "first(/b${0})")]);
    gives(&mut r, "web/api.ts", "url", &["${url(/orders)}"]);
    for name in ["first", "url"] {
        r.import("web/orders.ts", "./api", name, name);
    }
    asks(&mut r, &load, "first(/orders)", "");
    asks(&mut r, &load, "${url(/orders)}", "GET");
    assert!(asked_by(&run(&r), &load).is_empty());
}

#[test]
fn a_function_that_sends_to_two_addresses_says_nothing() {
    let (mut r, load) = shop(&["GET /a/orders", "GET /b/orders", "GET /api/orders", "POST /api/orders"]);
    let both = r.function("web/api.ts", "both");
    sends(&mut r, &both, &[("GET", "/a${0}"), ("GET", "/b${0}")]);
    // The same address again, with another method: one of them is meant.
    let either = r.function("web/api.ts", "either");
    sends(&mut r, &either, &[("GET", "/api${0}"), ("POST", "/api${0}")]);
    for name in ["both", "either"] {
        r.import("web/orders.ts", "./api", name, name);
    }
    asks(&mut r, &load, "both(/orders)", "");
    assert!(asked_by(&run(&r), &load).is_empty());
    asks(&mut r, &load, "either(/orders)", "");
    assert_eq!(asked_by(&run(&r), &load), ["ANY /api/orders unresolved 0.00"]);
}

/// A file that a program has made can have a function with thousands of them.
#[test]
fn a_function_that_sends_hundreds_of_requests_says_nothing() {
    let (mut r, load) = shop(&["GET /api/orders/0"]);
    let all = r.function("web/api.ts", "all");
    let addresses: Vec<String> = (0..3_000).map(|n| format!("/api${{0}}/{n}")).collect();
    let requests: Vec<(&str, &str)> = addresses.iter().map(|address| ("GET", address.as_str())).collect();
    sends(&mut r, &all, &requests);
    r.import("web/orders.ts", "./api", "all", "all");
    for _ in 0..1_000 {
        asks(&mut r, &load, "all(/orders)", "");
    }
    assert!(asked_by(&run(&r), &load).is_empty());
}

#[test]
fn a_method_sends_for_the_others_of_its_class() {
    let (mut r, _) = shop(&["GET /v1/orders", "POST /v1/orders"]);
    let class = r.class("web/api.ts", "Client");
    let send = r.method("web/api.ts", "Client", "send");
    let list = r.method("web/api.ts", "Client", "list");
    sends(&mut r, &send, &[("${0=GET}", "${this.baseUrl}${1}")]);
    asks(&mut r, &list, "this.send(POST,/v1/orders)", "");
    // A class that is made of it, in another file.
    let orders = r.class("web/orders.ts", "Orders");
    let all = r.method("web/orders.ts", "Orders", "all");
    r.import("web/orders.ts", "./api", "Client", "Client");
    r.fact(&orders, fact::INHERITS, "Client", "", 2, true);
    asks(&mut r, &all, "this.send(GET,/v1/orders)", "");
    let res = run(&r);
    assert_eq!(asked_by(&res, &list), ["POST /v1/orders inferred 0.50"]);
    assert_eq!(asked_by(&res, &all), ["GET /v1/orders inferred 0.50"]);
    assert!(asked_by(&res, &class).is_empty());
}

/// `export const read = (path) => client.get(path)`, where `client` is of a package: its
/// name says that it sends requests, and that is all that is known.
#[test]
fn a_function_can_hand_the_address_to_what_only_its_name_tells_about() {
    for (method, request, asked) in [
        ("GET", "client.get(${0})", vec!["GET /orders inferred 0.60"]),
        ("${1.method=GET}", "client(${0})", vec!["GET /orders inferred 0.60"]),
        ("", "store.get(${0})", vec![]),
    ] {
        let (mut r, load) = shop(&["GET /orders", "POST /orders"]);
        let read = r.function("web/api.ts", "read");
        r.import("web/orders.ts", "./api", "read", "read");
        sends(&mut r, &read, &[(method, request)]);
        asks(&mut r, &load, "read(/orders)", "");
        assert_eq!(asked_by(&run(&r), &load), asked, "{request}");
    }
}

/// An app can have all its addresses in one object, each behind the base of a third file.
#[test]
fn one_of_hundreds_of_addresses_is_found() {
    let (mut r, load) = shop(&["GET /api/order7", "GET /api/order250", "GET /api/users"]);
    r.file("web/base.ts", "web");
    r.file("web/more.ts", "web");
    r.import("web/api.ts", "./base", "BASE", "BASE");
    r.import("web/api.ts", "./more", "MORE", "MORE");
    r.import("web/orders.ts", "./api", "ROUTES", "ROUTES");
    address(&mut r, "web/base.ts", "BASE", "/api");
    address(&mut r, "web/more.ts", "MORE", "{users:/api/users}");
    let members: Vec<String> = (0..280).map(|n| format!("order{n}:${{BASE}}/order{n}")).collect();
    let all = format!("{{users:/none,...${{MORE}},{}}}", members.join(","));
    address(&mut r, "web/api.ts", "ROUTES", &all);
    asks(&mut r, &load, "${ROUTES.order7}", "GET");
    asks(&mut r, &load, "${ROUTES.order250}", "GET");
    asks(&mut r, &load, "${ROUTES.users}", "GET");
    asks(&mut r, &load, "${ROUTES.order280}", "GET");
    assert_eq!(
        asked_by(&run(&r), &load),
        [
            "GET /api/order250 inferred 0.50",
            "GET /api/order7 inferred 0.50",
            "GET /api/users inferred 0.50",
        ]
    );
}

/// `(path) => other(path + path + ...)`, from file to file.
#[test]
fn functions_that_repeat_what_they_are_given_come_to_an_end() {
    let (mut r, load) = shop(&["GET /a/b"]);
    let many = "${0}".repeat(100);
    for n in 0..7 {
        let path = format!("web/url{n}.ts");
        r.file(&path, "web");
        gives(&mut r, &path, "url", &[&format!("${{next({many})}}")]);
        r.import(&path, &format!("./url{}", n + 1), "url", "next");
    }
    r.file("web/url7.ts", "web");
    gives(&mut r, "web/url7.ts", "url", &["/a${0}"]);
    r.import("web/orders.ts", "./url0", "url", "long");
    r.import("web/orders.ts", "./url7", "url", "short");
    asks(&mut r, &load, "${long(/b)}", "GET");
    asks(&mut r, &load, "${short(/b)}", "GET");
    assert_eq!(asked_by(&run(&r), &load), ["GET /a/b inferred 0.50"]);
}

#[test]
fn files_of_python_are_joined_in_the_same_way() {
    let mut r = Repo::new();
    r.file("server/app.py", "server");
    let handler = r.function("server/app.py", "orders");
    r.fact(&handler, fact::API_EXPOSE, "/api/orders", "GET", 1, true);
    for path in ["shop/http.py", "shop/settings.py", "shop/orders.py", "shop/__init__.py"] {
        r.file(path, "shop");
    }
    r.import("shop/orders.py", ".http", "client", "client");
    r.import("shop/orders.py", ".settings", "BASE", "BASE");
    r.import("shop/orders.py", ".", "settings", "settings");
    r.import("shop/http.py", ".settings", "BASE", "BASE");
    client(&mut r, "shop/http.py", "client", "${BASE}", "");
    address(&mut r, "shop/settings.py", "BASE", "http://orders/api");
    for request in ["client.get(/orders)", "${BASE}/orders", "${settings.BASE}/orders"] {
        let load = r.function("shop/orders.py", "load");
        asks(&mut r, &load, request, "GET /orders");
        assert_eq!(
            asked_by(&run(&r), &load).first().map(|found| &found[..24]),
            Some("GET /api/orders inferred")
        );
        r.input.facts.retain(|f| f.kind != fact::API_CALL);
    }
}

/// `useSWR("/orders", fetcher)`: the key is asked for when the fetcher says nothing else.
#[test]
fn a_function_that_is_not_found_leaves_what_it_is_given() {
    let (mut r, load) = shop(&["GET /api/orders", "GET /orders"]);
    asks(&mut r, &load, "fetcher(/orders)", "GET /orders");
    r.import("web/orders.ts", "./api", "fetcher", "fetcher");
    assert_eq!(asked_by(&run(&r), &load), ["GET /orders inferred 0.60"]);
    let fetcher = r.function("web/api.ts", "fetcher");
    sends(&mut r, &fetcher, &[("GET", "/api${0}")]);
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders inferred 0.60"]);
}

#[test]
fn an_endpoint_that_two_services_have_is_not_chosen() {
    let (mut r, load) = shop(&["GET /api/orders", "GET /orders"]);
    r.file("other/app.ts", "other");
    let other = r.function("other/app.ts", "orders");
    r.fact(&other, fact::API_EXPOSE, "/api/orders", "GET", 3, true);
    client(&mut r, "web/api.ts", "api", "/api", "");
    // What the call alone says fits one endpoint, and is not what is asked for.
    asks(&mut r, &load, "api.get(/orders)", "GET /orders");
    assert_eq!(asked_by(&run(&r), &load), ["GET /api/orders unresolved 0.00"]);
}

#[test]
fn a_text_that_is_no_request_is_nothing() {
    let (mut r, load) = shop(&["GET /orders"]);
    client(&mut r, "web/api.ts", "api", "/api}", "");
    for request in ["api.get(", "{url:/orders}", "${", "${}", "api.get()", "send"] {
        asks(&mut r, &load, request, "");
    }
    assert!(asked_by(&run(&r), &load).is_empty());
}
