//! Routes and mounts of TypeScript and JavaScript files. Every project here is invented.

use super::parse_typescript;
use argus_core::{fact, SymbolRec};

/// Routes, mounts and the routers they are on, in the order of the lines:
/// `GET /books @list`, `mount /v1 books @shop`, `on app @shop`. In front stands what
/// the routers are for other files: `books is /api/books on app @shop`. A `?` is a
/// key that is not written out, or a router that serves nothing yet.
fn facts_in(path: &str, source: &str) -> Vec<String> {
    let parsed = parse_typescript(path, "shop", source.as_bytes(), "h").unwrap();
    let kinds = [fact::API_EXPOSE, fact::API_MOUNT, fact::API_ROUTER];
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .collect();
    found.sort_by_key(|f| f.line);
    let shown = found.iter().map(|f| {
        let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let guess = if f.literal { "" } else { "?" };
        let what = match f.kind.as_str() {
            fact::API_EXPOSE if f.target.is_empty() => format!("{} {}", f.detail, f.key),
            fact::API_EXPOSE => format!("{} {} -> {}", f.detail, f.key, f.target),
            fact::API_MOUNT if f.detail.is_empty() => format!("mount {} {}", f.key, f.target),
            fact::API_MOUNT => format!("mount {} {} {}", f.key, f.target, f.detail),
            _ if f.target.is_empty() && f.detail.is_empty() => format!("on {}", f.key),
            _ if f.target.is_empty() => format!("{} on {}", f.detail, f.key),
            _ => format!("{} is {} on {}", f.key, f.detail, f.target),
        };
        format!("{guess}{what} @{}", owner.name)
    });
    shown.collect()
}

fn facts(source: &str) -> Vec<String> {
    facts_in("src/shop.ts", source)
}

/// The same without what every route says about its router.
fn routes(source: &str) -> Vec<String> {
    let is_on = |line: &str| line.contains(" on ") && !line.contains(" is ");
    let is_other = |line: &String| line.trim_start_matches('?').starts_with("on ") || is_on(line);
    facts(source).into_iter().filter(|line| !is_other(line)).collect()
}

// ---------------------------------------------------------------------------
// Express
// ---------------------------------------------------------------------------

#[test]
fn a_route_has_the_prefixes_of_the_routers_around_it() {
    let found = facts(
        r#"
import express, { Router } from "express";
const app = express();
const api = Router();
const orders = express.Router({ mergeParams: true });
api.use("/orders", orders);
app.use("/api", requireUser, api);
orders.get("/", list);
orders.route("/:id").get(one).delete(remove);
app.get("/health", (req, res) => res.json({}));
"#,
    );
    let expected = [
        "api is /api on app @shop",
        "orders is /api/orders on app @shop",
        "GET /api/orders @shop",
        "on app @shop",
        "DELETE /api/orders/:id @shop",
        "on app @shop",
        "GET /api/orders/:id @shop",
        "GET /health @GET_health",
        "on app @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_router_that_is_put_in_two_places_has_its_routes_in_both() {
    let found = facts(
        r#"
const orders = express.Router();
orders.get("/:id", one);
app.use(["/orders", `/v2/orders`], orders);
"#,
    );
    let expected = [
        "orders is /orders on app @shop",
        "orders is /v2/orders on app @shop",
        "GET /orders/:id @shop",
        "GET /v2/orders/:id @shop",
        // Which of the two has which router is told apart by the route.
        "/orders/:id on app @shop",
        "/v2/orders/:id on app @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_router_of_another_file_is_mounted() {
    let found = facts(
        r#"
import express from "express";
import orders from "./orders";
import { users as people, auth } from "./users";
const items = require("./items");

const app = express();
app.use(express.json());
app.use("/orders", auth, orders);
app.use(API_PREFIX, people);
app.use(items);
app.use("/cars", require("./cars"));
app.use("/bikes", require("./bikes").electric);
app.use("/boats", makeBoats(db));
app.use("/trains", require("./trains")(db));
"#,
    );
    let expected = [
        // What stands in front of a router can be one too: the resolver sees that
        // nothing is registered in it.
        "mount /orders auth @shop",
        "on app @shop",
        "mount /orders orders @shop",
        "?mount ${API_PREFIX} people @shop",
        "on app @shop",
        "mount  items @shop",
        "on app @shop",
        // What has no name in the file is given one that no program has.
        "mount /cars 1_cars @shop",
        "on app @shop",
        "mount /bikes 2_bikes @shop",
        "on app @shop",
        "mount /trains 3_trains() @shop",
        "on app @shop",
    ];
    assert_eq!(found, expected);
    let source = "app.use(\"/bikes\", require(\"./bikes\").electric);\nexport { app };\n";
    let parsed = parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap();
    let imports: Vec<[&str; 3]> = parsed
        .imports
        .iter()
        .map(|i| [i.module.as_str(), i.name.as_str(), i.alias.as_str()])
        .collect();
    assert!(imports.contains(&["./bikes", "electric", "1_bikes"]), "{imports:?}");
}

#[test]
fn what_is_no_router_is_not_mounted() {
    let found = facts(
        r#"
import express from "express";
import cors from "cors";
import { rateLimit } from "express-rate-limit";
const app = express();
app.use(cors());
app.use(rateLimit({ max: 100 }));
app.use(express.json());
app.use("/public", express.static("public"));
app.use((req, res, next) => next());
app.use("/docs", (req, res, next) => next(), swaggerUi.serve);
app.set("port", 3000);
app.get("env");
app.listen(3000);
"#,
    );
    assert_eq!(found, [""; 0]);
}

#[test]
fn a_router_that_is_put_nowhere_serves_nothing_yet() {
    let found = facts(
        r#"
import { Router } from "express";
const orders = Router();
const items = Router();
orders.use("/items", items);
items.get("/", list);
export const itemsRouter = items;
export { orders as ordersRouter };
export default orders;
"#,
    );
    let expected = [
        // The names that other files can have for a router stand with it.
        "items is /items on orders,default,ordersRouter @shop",
        "orders,default,ordersRouter is  on orders,default,ordersRouter @shop",
        "GET /items @shop",
        "?on orders,default,ordersRouter @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_file_of_commonjs_exports_its_routers() {
    let found = facts_in(
        "src/shop.js",
        r#"
const express = require("express");
const router = express.Router();
const admin = express.Router();
router.get("/", list);
admin.get("/", stats);
module.exports = { router, adminRouter: admin };
"#,
    );
    let expected = [
        "admin,adminRouter is  on admin,adminRouter @shop",
        "router is  on router @shop",
        "GET / @shop",
        "?on router @shop",
        "GET / @shop",
        "?on admin,adminRouter @shop",
    ];
    assert_eq!(found, expected);
    let whole = "const router = require(\"express\").Router();\nrouter.get(\"/\", list);\nmodule.exports = router;\n";
    let expected = [
        "router,default is  on router,default @shop",
        "GET / @shop",
        "?on router,default @shop",
    ];
    assert_eq!(facts_in("src/shop.js", whole), expected);
    // A router that has a name only for the others.
    let made_there =
        "const { Router } = require(\"express\");\nmodule.exports = { orders: Router().get(\"/\", list) };\n";
    let expected = ["orders is  on orders @shop", "GET / @shop", "?on orders @shop"];
    assert_eq!(facts_in("src/shop.js", made_there), expected);
}

#[test]
fn a_function_registers_on_the_application_that_it_is_given() {
    let found = facts_in(
        "src/shop.js",
        r#"
const express = require("express");
const app = module.exports = express();
require("./routes/orders")(app);
require("./routes/items").register(app, db);
addUsers(app);
load({ app, db });
print(db);
function addUsers(router) { router.get("/users", list); }
function load({ app, db }) { app.get("/loaded", list); }
"#,
    );
    let expected = [
        "mount  1_orders given @shop",
        "on app,default @shop",
        "mount  2_items given @shop",
        "on app,default @shop",
        "mount  addUsers given @shop",
        "on app,default @shop",
        "mount  load given @shop",
        "on app,default @shop",
        "GET /users @addUsers",
        "?on addUsers(router) @addUsers",
        "GET /loaded @load",
        "?on load(app) @load",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_file_can_be_one_function_that_registers_routes() {
    let found = facts_in(
        "src/shop.js",
        r#"
module.exports = (app, db) => {
  app.get("/orders", (req, res) => {});
  app.route("/orders/:id").put(update).delete(remove);
};
exports.items = function (router) { router.get("/items", list); };
"#,
    );
    let expected = [
        "GET /orders @GET_orders",
        "?on default(app) @default",
        "DELETE /orders/:id @default",
        "?on default(app) @default",
        "PUT /orders/:id @default",
        "GET /items @items",
        "?on items(router) @items",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_function_makes_a_router() {
    let found = facts(
        r#"
import { Router } from "express";
export function createOrders(db: Db): Router {
  const router = Router();
  router.get("/", list);
  router.use("/lines", lines(db));
  return router;
}
const lines = (db) => Router().get("/all", all);
export default () => { const router = Router(); router.get("/x", list); return router; };
"#,
    );
    let expected = [
        "GET / @createOrders",
        "?on createOrders() @createOrders",
        "mount /lines lines() @createOrders",
        "?on createOrders() @createOrders",
        "GET /all @lines",
        "?on lines() @lines",
        "GET /x @default",
        "?on default() @default",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_class_holds_a_router_or_an_application() {
    let found = facts(
        r#"
import express, { Router, Application } from "express";
import { ItemsController } from "./items";
export class OrdersController {
  public router = Router();
  private readonly path = "/orders";
  constructor(private service: Orders) { this.routes(); }
  private routes() {
    this.router.get("/", this.list);
    this.router.get(`${this.path}/:id`, this.one);
  }
}
export class Server {
  private app: Application;
  constructor() {
    this.app = express();
    this.app.use("/orders", new OrdersController(db).router);
    this.app.use("/items", new ItemsController().getRouter());
  }
}
class Health { constructor(private app: Application) { this.app.get("/health", ok); } }
new Health(server);
"#,
    );
    let expected = [
        "GET / @routes",
        "?on OrdersController().router @routes",
        "?GET /orders/:id @routes",
        "?on OrdersController().router @routes",
        // A class can hold more than one router, and which one it is is not told.
        "?mount /orders OrdersController() @constructor",
        "on Server().app @constructor",
        "mount /items ItemsController().getRouter() @constructor",
        "on Server().app @constructor",
        "GET /health @constructor",
        "?on Health(app) @constructor",
        "mount  Health given @shop",
        "on server @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_path_is_read_through_the_constants_of_the_file() {
    let found = routes(
        r#"
import { ROUTES } from "./routes";
const PATHS = { orders: "/orders", items: `/items` } as const;
const V1 = "/v1";
app.get(PATHS.orders, list);
app.get(`${V1}/items`, list);
app.get(["/a", "/b"], list);
app.get(`${prefix}/c`, list);
app.get(ROUTES.users, list);
app.get(/^\/x/, list);
app.use(V1, require("./users"));
app.use(ROUTES.cars, require("./cars"));
app.use(Routes.Bikes, require("./bikes"));
app.use(auth.required, require("./boats"));
"#,
    );
    let expected = [
        // What is not written at the place itself is a guess.
        "?GET /orders @shop",
        "?GET /v1/items @shop",
        "GET /a @shop",
        "GET /b @shop",
        "?GET ${prefix}/c @shop",
        "?mount /v1 1_users @shop",
        "?mount ${ROUTES.cars} 2_cars @shop",
        "?mount ${Routes.Bikes} 3_bikes @shop",
        // That is a function in front of the router.
        "mount  4_boats @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_constant_is_read_down_to_the_member_that_is_named() {
    let found = routes(
        r#"
const PATHS = { v1: { orders: { list: "/v1/orders" }, list: "/v1" }, list: "/" };
app.get(PATHS.v1.orders.list, list);
app.get(PATHS.orders.v1.list, list);
app.get(PATHS.v1.orders.list.all, list);
"#,
    );
    assert_eq!(found, ["?GET /v1/orders @shop"]);
}

#[test]
fn routers_are_put_in_by_a_loop_over_a_list() {
    let found = routes(
        r#"
import auth from "./auth";
import users from "./users";
const app = express();
const own = Router();
own.get("/own", list);
const last = { path: "/last", route: own };
const all = [{ path: "/auth", route: auth }, { path: "/users", route: users }, last];
all.forEach((item) => { app.use(item.path, item.route); });
for (const { path, route: router } of all) app.use(path, router);
[auth, users].forEach((route) => app.route("/v1", route));
[addOrders, addItems].forEach((add) => add(app));
others.forEach((item) => app.use(item.path, item.route));
function addOrders(app) {}
"#,
    );
    // What a list holds when the program runs is not told where it is written.
    let expected = [
        "?own is /last on app @shop",
        "?GET /last/own @shop",
        "?mount /auth auth @shop",
        "?mount /users users @shop",
        "?mount /auth auth @shop",
        "?mount /users users @shop",
        "?mount /v1 auth @shop",
        "?mount /v1 users @shop",
        "?mount  addOrders given @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_name_that_two_loops_have_is_not_followed() {
    let found = routes(
        r#"
import auth from "./auth";
for (const route of [auth]) app.use("/v1", route);
for (const route of others) app.use("/v2", route);
for (const name in [auth]) app.use("/v3", name);
"#,
    );
    assert_eq!(found, [""; 0]);
}

#[test]
fn a_name_is_the_one_of_the_function_around_it() {
    let found = facts(
        r#"
export function buildShop() { const app = express(); app.use("/a", orders); return app; }
export function buildAdmin() { const app = express(); app.use("/b", orders); return app; }
const orders = Router();
orders.get("/", list);
"#,
    );
    let expected = [
        "orders is /a on buildShop() @shop",
        "orders is /b on buildAdmin() @shop",
        "GET /a @shop",
        "GET /b @shop",
        "/a on buildShop() @shop",
        "/b on buildAdmin() @shop",
    ];
    assert_eq!(found, expected);
}

/// `/:page?` can be left out, and `{/:page}` of Express 5.
#[test]
fn a_part_that_can_be_left_out_makes_two_routes() {
    let found = routes(
        r#"
const app = express();
app.get("/orders{/:page}", list);
app.get("/old/:id/:page?", list);
app.get(["/a{/b}{/c}", "/d"], list);
app.get("/files{/:folder{/:name}}", list);
app.get(`/items/${kind}{/x}`, list);
"#,
    );
    let expected = [
        "GET /orders @shop",
        "GET /orders/:page @shop",
        "GET /old/:id @shop",
        "GET /old/:id/:page @shop",
        "GET /a @shop",
        "GET /a/b @shop",
        "GET /a/c @shop",
        "GET /a/b/c @shop",
        "GET /d @shop",
        // Nobody says more of what is not understood than that it can be so.
        "?GET /files{/:folder{/:name}} @shop",
        "?GET /items/${kind} @shop",
        "?GET /items/${kind}/x @shop",
    ];
    assert_eq!(found, expected);
}

/// A name of a block is not told apart from the same one in another block, so nobody can
/// say which router a route is on.
#[test]
fn two_routers_of_one_name_make_their_routes_a_guess() {
    let found = routes(
        r#"
const app = express();
if (process.env.OLD) {
  const router = Router();
  router.get("/orders", oldOrders);
  app.use("/v1", router);
} else {
  const router = Router();
  router.get("/orders", newOrders);
  app.use("/v2", router);
}
app.get("/health", ok);
"#,
    );
    let expected = [
        "?router is /v1 on app @shop",
        "?router is /v2 on app @shop",
        "?GET /v1/orders @shop",
        "?GET /v2/orders @shop",
        "?GET /v1/orders @shop",
        "?GET /v2/orders @shop",
        "GET /health @shop",
    ];
    assert_eq!(found, expected);
    // Each has a prefix of its own.
    let found = routes(
        r#"
import Router from "@koa/router";
let router = new Router({ prefix: "/old" });
router.get("/x", first);
router = new Router({ prefix: "/new" });
router.get("/y", second);
"#,
    );
    let expected = [
        "?router is /old on router @shop",
        "?router is /new on router @shop",
        "?GET /old/x @shop",
        "?GET /new/x @shop",
        "?GET /old/y @shop",
        "?GET /new/y @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn an_application_that_is_made_again_has_the_same_routes() {
    let found = facts(
        r#"
let app = express();
app.get("/x", list);
app = express();
app.get("/y", list);
"#,
    );
    assert_eq!(found, ["GET /x @shop", "on app @shop", "GET /y @shop", "on app @shop"]);
}

#[test]
fn routers_in_a_circle_come_to_an_end() {
    let found = routes(
        r#"
const a = Router();
const b = Router();
a.use("/b", b);
b.use("/a", a);
a.use("/self", a);
a.get("/x", list);
"#,
    );
    let expected = ["a is /a on b @shop", "b is /b on a @shop", "GET /a/x @shop"];
    assert_eq!(found, expected);
}

#[test]
fn a_page_registers_no_routes() {
    let source = r#"
import { router } from "@inertiajs/react";
import { useRouter } from "next/navigation";
import { createBrowserRouter, Router } from "react-router-dom";
import { api } from "./api";
import axios from "axios";
const client = axios.create({ baseURL: "/api" });
const appRouter = createBrowserRouter([{ path: "/" }]);
export function Page() {
  const router2 = useRouter();
  router.post("/orders", { name });
  router.get("/orders", form);
  router.delete("/orders/1", { onSuccess: () => {} });
  api.get("/books", { params });
  client.post("/books", body);
  cache.get("/books", fallback);
  $.get("/legacy", function (data) {});
  return <Router base="/x" />;
}
"#;
    assert_eq!(facts_in("src/page.tsx", source), [""; 0]);
}

// ---------------------------------------------------------------------------
// Handlers that are written in their route
// ---------------------------------------------------------------------------

/// The functions of a file with what each calls, in the order of the lines:
/// `GET_books 3-5: list, books.save`, and what the file calls itself. Without the calls
/// that are made on what another call gives.
fn callers(source: &str) -> Vec<String> {
    let parsed = parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap();
    let mut symbols: Vec<_> = parsed.symbols.iter().collect();
    symbols.sort_by_key(|s| s.start_line);
    let shown = symbols.into_iter().map(|s| {
        let is_plain = |receiver: &str| !receiver.contains('(');
        let calls = parsed.calls.iter();
        let of_symbol = calls.filter(|c| c.caller_id == s.id && is_plain(&c.receiver));
        let called: Vec<String> = of_symbol
            .map(|c| match c.receiver.as_str() {
                "" => c.name.clone(),
                receiver => format!("{receiver}.{}", c.name),
            })
            .collect();
        format!("{} {}-{}: {}", s.name, s.start_line, s.end_line, called.join(", "))
    });
    shown.collect()
}

#[test]
fn a_handler_that_is_written_in_its_route_is_a_symbol() {
    let source = r#"
import { Router } from "express";
import { auth, valid } from "./guards";
const users = Router();

// One user, by the id.
users.get("/users/:id", auth, async (req, res) => {
  const user = await findUser(req.params.id);
  res.json(user);
});
users.post("/users", auth, valid(User), wrap(async (req, res) => res.json(saveUser(req.body))));
users.get("/users", auth, listUsers);
start();
"#;
    let expected = [
        "shop 1-14: Router, users.get, users.post, users.get, start",
        "GET_users_id 7-10: findUser, res.json",
        // What else the route is given is for this route alone.
        "POST_users 11-11: res.json, saveUser, valid, wrap",
    ];
    assert_eq!(callers(source), expected);
    let parsed = parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap();
    let symbol = |name: &str| parsed.symbols.iter().find(|s| s.name == name).unwrap();
    let one = symbol("GET_users_id");
    assert_eq!(one.qualified_name, "src.shop.GET_users_id");
    assert_eq!(one.kind, argus_core::kind::FUNCTION);
    assert_eq!(one.doc, "One user, by the id.");
    assert_eq!(one.signature, r#"users.get("/users/:id", auth, async (req, res) =>"#);
    let mentioned = |id: &str| -> Vec<&str> {
        let facts = parsed.facts.iter();
        let of_symbol = facts.filter(|f| f.kind == fact::REFERENCE && f.symbol_id == id);
        of_symbol.map(|f| f.key.as_str()).collect()
    };
    assert_eq!(mentioned(&one.id), ["auth"]);
    assert_eq!(mentioned(&symbol("POST_users").id), ["auth", "User"]);
    assert_eq!(mentioned(&symbol("shop").id), ["auth", "listUsers"]);
}

#[test]
fn a_handler_in_a_chain_has_the_text_of_its_own_call() {
    let source = r#"
export const shop = new Hono()
  .use(log(options))
  // All books.
  .get("/books", async (c) => c.json(await list()))
  .post("/books", valid(Book), async (c) => {
    return c.json(await save());
  });
router.route("/cars").get((req, res) => all(res)).post((req, res) => add(req));
"#;
    let expected = [
        "shop 1-10: router.route",
        // The application is a symbol too, because the file exports it.
        "shop 2-8: Hono, log",
        "GET_books 5-5: c.json, list",
        "POST_books 6-8: c.json, save, valid",
        "POST_cars 9-9: add",
        "GET_cars 9-9: all",
    ];
    assert_eq!(callers(source), expected);
    let parsed = parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap();
    let is_handler = |s: &&SymbolRec| s.kind == argus_core::kind::FUNCTION;
    let mut handlers: Vec<_> = parsed.symbols.iter().filter(is_handler).collect();
    handlers.sort_by_key(|s| s.start_line);
    let shown = handlers.iter().map(|s| (s.signature.as_str(), s.doc.as_str()));
    let expected = [
        (r#"get("/books", async (c) =>"#, "All books."),
        (r#"post("/books", valid(Book), async (c) =>"#, ""),
        ("post((req, res) =>", ""),
        (r#"router.route("/cars").get((req, res) =>"#, ""),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), expected);
}

#[test]
fn handlers_of_one_file_have_names_of_their_own() {
    let found = routes(
        r#"
const app = express();
const books = Router();
const cars = Router();
app.get("/", (req, res) => {});
books.get("/", (req, res) => {});
books.get("/:id", (req, res) => {});
cars.get("/:id", (req, res) => {});
cars.get("/id", (req, res) => {});
app.get("/a-b", (req, res) => {});
app.get("/a/b", (req, res) => {});
app.get("/a_b", (req, res) => {});
serve(new Hono().get("/", (c) => c.text("")));
"#,
    );
    let expected = [
        "books is  on books @shop",
        "cars is  on cars @shop",
        "GET / @app_GET",
        "GET / @books_GET",
        "GET /:id @GET_id",
        "GET /:id @cars_GET_id",
        "GET /id @cars_GET_id_2",
        "GET /a-b @GET_a_b",
        "GET /a/b @app_GET_a_b",
        "GET /a_b @app_GET_a_b_2",
        "GET / @GET",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_handler_is_in_the_function_or_the_class_around_it() {
    let source = r#"
export function addBooks(app) {
  const load = () => 1;
  app.get("/books", (req, res) => res.json(load()));
}
class Server {
  start() {
    this.app.get("/cars", (req, res) => this.list(res));
  }
  list(res) {}
}
"#;
    let parsed = parse_typescript("src/shop.ts", "shop", source.as_bytes(), "h").unwrap();
    let names: Vec<&str> = parsed.symbols.iter().map(|s| s.qualified_name.as_str()).collect();
    let expected = [
        "src.shop",
        "src.shop.addBooks",
        "src.shop.addBooks.load",
        "src.shop.addBooks.GET_books",
        "src.shop.Server",
        "src.shop.Server.start",
        "src.shop.Server.start.GET_cars",
        "src.shop.Server.list",
    ];
    assert_eq!(names, expected);
}

#[test]
fn each_route_of_a_list_has_its_own_handler() {
    let source = r#"
server.route([
  { method: "GET", path: "/books", handler: listBooks },
  { method: "POST", path: "/books", options: { auth: guard() }, handler: (request, h) => save(request) },
  { method: "GET", path: "/cars", options: { handler: (request, h) => cars() } },
]);
"#;
    let expected = [
        "GET /books -> listBooks @shop",
        "POST /books @POST_books",
        "GET /cars @GET_cars",
    ];
    assert_eq!(
        routes(&format!("import {{ listBooks }} from './books';{source}")),
        expected
    );
    let expected = [
        "shop 1-7: server.route, guard",
        "POST_books 4-4: save",
        "GET_cars 5-5: cars",
    ];
    assert_eq!(callers(source), expected);
}

#[test]
fn what_registers_no_route_has_no_symbol_for_its_function() {
    let source = r#"
app.use((req, res, next) => next());
app.register(async (part) => part.get("/books", list));
axios.get("/cars", (error) => fail(error));
items.get("key", () => load());
"#;
    let expected = ["shop 1-6: app.use, next, app.register, part.get, axios.get, fail, items.get, load"];
    assert_eq!(callers(source), expected);
}

// ---------------------------------------------------------------------------
// Fastify, Hono, Koa, Elysia
// ---------------------------------------------------------------------------

#[test]
fn plugins_of_fastify_get_the_prefix_they_are_registered_with() {
    let found = routes(
        r#"
import Fastify, { FastifyInstance, FastifyPluginAsync } from "fastify";
import fp from "fastify-plugin";
import cors from "@fastify/cors";
import items from "./routes/items";
export async function build(opts = {}) {
  const app = Fastify({ logger: true });
  await app.register(cors);
  app.register(items, { prefix: "/items" });
  app.register(items, opts);
  app.register(items, { ...opts });
  app.register(items, { prefix: env.PREFIX });
  app.register(orders, { prefix: "/orders" });
  app.register(import("./routes/cars"), { prefix: "/cars" });
  app.register(fp(items), { prefix: "/ignored" });
  app.register(async (v1, options) => {
    v1.get("/health", async () => ({}));
    v1.register(items, { prefix: "/inner" });
    v1.register(async function (deep) { deep.get("/deep", h); }, { prefix: "deeper" });
  }, { prefix: "/v1" });
  return app;
}
const orders: FastifyPluginAsync = async (instance) => { instance.get("/", list); };
async function users(server: FastifyInstance) { server.get("/users", list); }
"#,
    );
    let expected = [
        "mount /items items given @build",
        // Options that are not written here can have a prefix.
        "?mount  items given @build",
        "?mount  items given @build",
        "?mount ${env.PREFIX} items given @build",
        "mount /orders orders given @build",
        "mount /cars 1_cars given @build",
        // A plugin that is wrapped like this is registered without its prefix.
        "mount  items given @build",
        "GET /v1/health @GET_v1_health",
        "mount /v1/inner items given @build",
        "GET /v1/deeper/deep @build",
        "GET / @orders",
        "GET /users @users",
    ];
    assert_eq!(found, expected);
}

#[test]
fn where_a_wrapped_plugin_of_fastify_is_registered_is_not_seen_in_its_own_file() {
    // It does not get the prefix that another file registers it with.
    let found = facts(
        r#"
import fp from "fastify-plugin";
const orders = async (app) => { app.get("/orders", list); };
async function items(app) { app.get("/items", list); }
async function cars(app) { app.get("/cars", list); }
export const plugin = fp(items, { name: "items" });
export default fp(orders);
app.register(fp(cars), { prefix: "/ignored" });
"#,
    );
    let expected = [
        "GET /orders @orders",
        "?on () @orders",
        "GET /items @items",
        "?on () @items",
        "GET /cars @cars",
        "?on cars(app) @cars",
        "mount  cars given @shop",
        "on app @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_route_of_fastify_can_be_described() {
    let found = routes(
        r#"
app.route({ method: "GET", url: "/one", handler: list });
app.route({ method: ["PUT", "PATCH"], url: "/two", schema: {}, handler: async (req) => {} });
app.route<{ Body: Item }>({ method: "POST", path: "/three", handler(req, reply) {} });
app.route({ method: "GET", url: ROUTES.four, handler: list });
app.get("/options", { schema: {}, handler: async () => {} });
app.get<{ Params: Id }>("/typed/:id", { schema }, async (req) => {});
"#,
    );
    let expected = [
        "GET /one @shop",
        "PUT /two @PUT_PATCH_two",
        "PATCH /two @PUT_PATCH_two",
        "POST /three @POST_three",
        "GET /options @GET_options",
        "GET /typed/:id @GET_typed_id",
    ];
    assert_eq!(found, expected);
}

#[test]
fn an_application_of_hono_is_one_chain() {
    let found = facts(
        r#"
import { Hono } from "hono";
import books from "./books";
import * as authors from "./authors";
const app = new Hono<{ Bindings: Env }>().basePath("/v1");
const inline = new Hono()
  .get("/", (c) => c.json([]))
  .post("/", add)
  .get("/:id", (c) => c.text("x"))
  .put(replace);
const routes = app.route("/inline", inline).route("/books", books).route("/authors", authors.app);
app.on(["PUT", "PATCH"], "/on", list);
app.use("/admin/*", auth);
routes.get("/late", list);
export default app;
"#,
    );
    let expected = [
        "app,default is /v1 on app,default @shop",
        "inline is /v1/inline on app,default @shop",
        "GET /v1/inline @GET_v1_inline",
        "on app,default @shop",
        "POST /v1/inline @shop",
        "on app,default @shop",
        "GET /v1/inline/:id @GET_v1_inline_id",
        "on app,default @shop",
        // The path of the call in front.
        "PUT /v1/inline/:id @shop",
        "on app,default @shop",
        "mount /v1/authors authors.app @shop",
        "on app,default @shop",
        "mount /v1/books books @shop",
        "PUT /v1/on @shop",
        "PATCH /v1/on @shop",
        "on app,default @shop",
        "GET /v1/late @shop",
        "on app,default @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn whether_hono_makes_an_application_is_seen_by_who_serves_it() {
    let found = facts(
        r#"
import { Hono } from "hono";
import { OpenAPIHono, createRoute } from "@hono/zod-openapi";
import { serve } from "@hono/node-server";
const web = new Hono();
web.get("/web", list);
const orders = new Hono();
orders.get("/", list);
const listItems = createRoute({ method: "get", path: "/items", responses: {} });
export const items = new OpenAPIHono().openapi(listItems, (c) => c.json({}));
serve({ fetch: web.fetch, port: 3000 });
"#,
    );
    let expected = [
        "items is  on items @shop",
        "orders is  on orders @shop",
        "GET /web @shop",
        "on web @shop",
        "GET / @shop",
        "?on orders @shop",
        "GET /items @GET_items",
        "?on items @items",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_base_path_of_hono_is_told_to_the_files_that_register_on_the_application() {
    let found = facts(
        r#"
import { Hono } from "hono";
export const app = new Hono().basePath("/v1");
app.get("/here", list);
const v2 = app.basePath("/v2");
v2.get("/there", list);
"#,
    );
    let expected = [
        "app is /v1 on app @shop",
        "GET /v1/here @shop",
        "on app @shop",
        "GET /v1/v2/there @shop",
        "on app @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn routers_of_koa_have_prefixes_of_their_own() {
    let found = routes(
        r#"
const Koa = require("koa");
const Router = require("@koa/router");
const mount = require("koa-mount");
const orders = require("./orders");
const app = new Koa();
const router = new Router({ prefix: "/tags" });
const late = new Router();
router.get("/", list);
router.get("tag", "/:id", one);
late.prefix("/late");
late.get("/x", list);
app.use(router.routes()).use(router.allowedMethods());
app.use(late.middleware());
app.use(orders.routes());
app.use(mount("/m", orders));
app.use(async (ctx, next) => { await next(); });
module.exports = router.routes();
"#,
    );
    let expected = [
        "late is /late on app @shop",
        "router,default is /tags on app @shop",
        "GET /tags @shop",
        // The first one is a name.
        "GET /tags/:id @shop",
        "GET /late/x @shop",
        "mount  orders @shop",
        "mount /m orders @shop",
    ];
    assert_eq!(found, expected);
}

#[test]
fn an_application_of_elysia_has_a_prefix_and_groups() {
    let found = routes(
        r#"
import { Elysia } from "elysia";
import { items } from "./items";
const carts = new Elysia({ prefix: "/carts" }).get("/", list);
export const app = new Elysia({ prefix: "/shop" })
  .use(carts)
  .use(items)
  .get("/me", me)
  .group("/admin", (app) => app.get("/stats", stats))
  .listen(3000);
"#,
    );
    let expected = [
        "app is /shop on app @shop",
        "carts is /shop/carts on app @shop",
        "GET /shop/carts @shop",
        // They stand in the text of `app`, as the calls of their functions do.
        "mount /shop items @app",
        "GET /shop/me @app",
        "GET /shop/admin/stats @app",
    ];
    assert_eq!(found, expected);
}

// ---------------------------------------------------------------------------
// NestJS
// ---------------------------------------------------------------------------

#[test]
fn a_module_of_nest_puts_its_controllers_into_the_application() {
    let found = facts(
        r#"
import { NestFactory } from "@nestjs/core";
import { Module, forwardRef } from "@nestjs/common";
import { ConfigModule } from "@nestjs/config";
import { OrdersModule } from "./orders.module";
import { UsersModule, controllers } from "./users.module";
const shared = [ItemsModule, ConfigModule];
@Module({
  imports: [ConfigModule.forRoot(), OrdersModule, forwardRef(() => UsersModule), ...shared],
  controllers: [ShopController, ...controllers],
  providers: [ShopService],
})
export class ShopModule {}
async function bootstrap() {
  const app = await NestFactory.create<NestExpressApplication>(ShopModule, { cors: true });
  app.setGlobalPrefix("api");
  SwaggerModule.setup("docs", app, document);
  app.get(ConfigService).get("PORT");
  await app.listen(3000);
}
"#,
    );
    let expected = [
        "mount  OrdersModule @ShopModule",
        "mount  UsersModule @ShopModule",
        "mount  ItemsModule @ShopModule",
        "?on ShopModule() @ShopModule",
        "mount / ShopController @ShopModule",
        "mount / controllers @ShopModule",
        "?/ on ShopModule().controllers @ShopModule",
        "mount api ShopModule @bootstrap",
        "on bootstrap() @bootstrap",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_router_module_gives_the_controllers_of_a_module_a_path() {
    let found = facts(
        r#"
@Module({
  imports: [
    AdminModule,
    RouterModule.register([
      { path: "admin", module: AdminModule, children: [{ path: "/orders", module: OrdersModule }, ItemsModule] },
    ]),
  ],
})
export class ShopModule {}
"#,
    );
    let expected = [
        "mount  AdminModule @ShopModule",
        "mount admin AdminModule controllers @ShopModule",
        "?admin on ShopModule() @ShopModule",
        "mount admin/orders OrdersModule controllers @ShopModule",
        "?admin/orders on ShopModule() @ShopModule",
        "mount admin ItemsModule controllers @ShopModule",
        "?on ShopModule() @ShopModule",
    ];
    assert_eq!(found, expected);
    // Paths that are written somewhere else can be for any module.
    let elsewhere = "@Module({ imports: [RouterModule.register(routes), OrdersModule] })\nclass ShopModule {}\n";
    let expected = ["?mount  OrdersModule @ShopModule", "?on ShopModule() @ShopModule"];
    assert_eq!(facts(elsewhere), expected);
}

#[test]
fn a_global_prefix_of_nest_is_certain_only_when_nothing_else_can_change_it() {
    let source = |more: &str| {
        let made = "import { configure } from \"./configure\";\nconst app = await NestFactory.create(ShopModule);\n";
        routes(&format!("{made}{more}"))
    };
    assert_eq!(source(""), ["mount  ShopModule @shop"]);
    assert_eq!(source("app.setGlobalPrefix(\"api\");"), ["mount api ShopModule @shop"]);
    assert_eq!(
        source("app.setGlobalPrefix(prefix);"),
        ["?mount ${prefix} ShopModule @shop"]
    );
    assert_eq!(
        source("if (old) app.setGlobalPrefix(\"v1\"); else app.setGlobalPrefix(\"v2\");"),
        ["?mount v1 ShopModule @shop", "?mount v2 ShopModule @shop"]
    );
    // A function of the program can set one too.
    assert_eq!(
        source("configure(app);"),
        ["?mount  ShopModule @shop", "mount  configure given @shop"]
    );
    assert_eq!(
        source("app.enableVersioning({ type: VersioningType.URI });"),
        ["mount  ShopModule @shop"]
    );
    assert_eq!(
        source("app.enableVersioning({ defaultVersion: \"1\" });"),
        ["?mount  ShopModule @shop"]
    );
}

#[test]
fn a_global_prefix_of_nest_says_which_routes_do_not_get_it() {
    let source = |list: &str| {
        let made = "const open = [\"health\"];\nconst app = await NestFactory.create(ShopModule);\n";
        routes(&format!("{made}app.setGlobalPrefix(\"api\", {{ exclude: {list} }});"))
    };
    let all = r#"["health", { path: "/ready/", method: RequestMethod.GET }, { path: "x", method: RequestMethod.ALL }]"#;
    assert_eq!(
        source(all),
        ["mount api ShopModule except * /health GET /ready * /x @shop"]
    );
    assert_eq!(source("open"), ["mount api ShopModule except * /health @shop"]);
    // What stands for more than one route, or cannot be read, can be about any of them.
    assert_eq!(
        source(r#"["docs/(.*)", "health"]"#),
        ["?mount api ShopModule except * /docs/(.*) * /health @shop"]
    );
    assert_eq!(
        source(r#"["health", ...more, `${name}`, { path: "ready" }]"#),
        ["?mount api ShopModule except * /health @shop"]
    );
    assert_eq!(source("routes"), ["?mount api ShopModule @shop"]);
}

#[test]
fn a_version_of_nest_is_a_guess() {
    let found = routes(
        r#"
@Controller({ path: "orders", version: ["1", "2"] })
class OrdersController {
  @Get() list() {}
  @Version("3") @Get(["a", "b"]) both() {}
  @Get(":id") @Version(VERSION_NEUTRAL) one() {}
}
@Controller(["x", "/y"]) class Two { @Get("z") z() {} }
"#,
    );
    let expected = [
        // What a module puts in front of its controllers goes in between.
        "?GET /v1//orders @list",
        "?GET /v2//orders @list",
        // The version of a method takes the place of that of its class.
        "?GET /v3//orders/a @both",
        "?GET /v3//orders/b @both",
        "GET /orders/:id @one",
        "GET /x/z @z",
        "GET /y/z @z",
    ];
    assert_eq!(found, expected);
}
