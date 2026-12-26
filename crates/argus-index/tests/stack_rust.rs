//! What the Rust reader takes out of a file: routes, tables, HTTP calls, queues.
//! Every project here is invented.

use argus_core::schema::{KeyKind, SchemaOp, SchemaSource, TableDef};
use argus_core::{described, fact, EdgeType, NodeLabel, ParsedFile, ResolveInput, Resolved};
use argus_index::parse_file;

fn parse(path: &str, src: &str) -> ParsedFile {
    parse_file(path, "shop", src.as_bytes(), "h").unwrap().unwrap()
}

/// The facts of some kinds as `kind detail key -> target @symbol`, with a `?`
/// in front when the key is not certain, in the order they are written.
fn facts_of(parsed: &ParsedFile, kinds: &[&str]) -> Vec<String> {
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .collect();
    found.sort_by_key(|f| f.line);
    found
        .iter()
        .map(|f| {
            let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
            let target = if f.target.is_empty() {
                String::new()
            } else {
                format!(" -> {}", f.target)
            };
            let detail = if f.detail.is_empty() {
                String::new()
            } else {
                format!("{} ", f.detail)
            };
            let guess = if f.literal { "" } else { "?" };
            format!("{guess}{detail}{}{target} @{}", f.key, owner.name)
        })
        .collect()
}

fn routes(src: &str) -> Vec<String> {
    facts_of(&parse("src/web.rs", src), &[fact::API_EXPOSE])
}

fn mounts(src: &str) -> Vec<String> {
    facts_of(&parse("src/web.rs", src), &[fact::API_MOUNT])
}

/// Routes that are written above their handlers, for a router to take.
fn documented(src: &str) -> Vec<String> {
    facts_of(&parse("src/web.rs", src), &[fact::API_DOCUMENTED])
}

/// Tables read and written: `r orders @list`, `w orders @create`, with what the
/// use depends on behind it.
fn tables(src: &str) -> Vec<String> {
    let parsed = parse("src/store.rs", src);
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| matches!(f.kind.as_str(), fact::DB_READ | fact::DB_WRITE))
        .collect();
    found.sort_by_key(|f| f.line);
    found
        .iter()
        .map(|f| {
            let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
            let guess = if f.literal { "" } else { "?" };
            let how = if f.kind == fact::DB_READ { "r" } else { "w" };
            let what = if f.key.is_empty() { &f.target } else { &f.key };
            let depends = match f.detail.as_str() {
                "" => "",
                described::COUNTS => ", counts if described",
                described::SURE => ", sure if described",
                other => panic!("{other}"),
            };
            format!("{guess}{how} {what} @{}{depends}", owner.name)
        })
        .collect()
}

fn calls(src: &str) -> Vec<String> {
    facts_of(&parse("src/client.rs", src), &[fact::API_CALL])
}

fn queues(src: &str) -> Vec<String> {
    let parsed = parse("src/events.rs", src);
    let mut all = facts_of(&parsed, &[fact::QUEUE_PUBLISH]);
    all.extend(
        facts_of(&parsed, &[fact::QUEUE_CONSUME])
            .iter()
            .map(|f| format!("< {f}")),
    );
    all
}

/// Reads and resolves files given as (path, source).
fn project(files: &[(&str, &str)]) -> (Resolved, Vec<(String, String)>) {
    let mut input = ResolveInput::default();
    let mut names = Vec::new();
    for (path, src) in files {
        let parsed = parse(path, src);
        names.extend(parsed.symbols.iter().map(|s| (s.id.clone(), s.qualified_name.clone())));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    (argus_resolve::resolve(&input), names)
}

/// The edges of some types as `node symbol`, sorted, with a `?` in front of a
/// guess.
fn edges_of(files: &[(&str, &str)], types: &[(EdgeType, &str)], label: NodeLabel) -> Vec<String> {
    let (res, names) = project(files);
    let mut found = Vec::new();
    for e in &res.edges {
        let Some((_, how)) = types.iter().find(|(t, _)| *t == e.edge_type) else {
            continue;
        };
        let node = res
            .nodes
            .iter()
            .find(|n| n.label == label && n.id == e.to)
            .expect("a node");
        let symbol = names.iter().find(|(id, _)| *id == e.from).expect("a symbol");
        let guess = if e.method == "static" { "" } else { "?" };
        found.push(format!("{guess}{how}{} {}", node.name, symbol.1));
    }
    found.sort();
    found
}

fn served(files: &[(&str, &str)]) -> Vec<String> {
    edges_of(files, &[(EdgeType::ExposesApi, "")], NodeLabel::ApiEndpoint)
}

fn used(files: &[(&str, &str)]) -> Vec<String> {
    let types = [(EdgeType::ReadsFrom, "r "), (EdgeType::WritesTo, "w ")];
    edges_of(files, &types, NodeLabel::DbTable)
}

fn table_of(op: &SchemaOp) -> &TableDef {
    match op {
        SchemaOp::CreateTable(table) => table,
        other => panic!("no table: {other:?}"),
    }
}

/// `name type null? default?` for each column.
fn columns(table: &TableDef) -> Vec<String> {
    table
        .columns
        .iter()
        .map(|c| {
            let null = match c.nullable {
                Some(true) => " null",
                Some(false) => "",
                None => " ?",
            };
            let default = c.default.as_ref().map_or(String::new(), |d| format!(" = {d}"));
            let generated = if c.generated { " auto" } else { "" };
            let guess = if c.certain { "" } else { "?" };
            format!("{guess}{} {}{null}{default}{generated}", c.name, c.data_type)
        })
        .collect()
}

/// `kind (columns) -> table (columns) on_delete`.
fn keys(table: &TableDef) -> Vec<String> {
    table.keys.iter().map(key).collect()
}

fn key(k: &argus_core::schema::Key) -> String {
    let to = k.to.as_ref().map_or(String::new(), |r| {
        let how = if r.on_delete.is_empty() {
            String::new()
        } else {
            format!(" {}", r.on_delete)
        };
        format!(" -> {} ({}){how}", r.table, r.columns.join(","))
    });
    format!("{:?} ({}){to}", k.kind, k.columns.join(","))
}

// ---------------------------------------------------------------------------
// axum
// ---------------------------------------------------------------------------

#[test]
fn axum_routes_with_their_methods_and_handlers() {
    let src = r#"
use axum::{routing::{any, delete, get, on, post, MethodFilter}, Router};
use crate::handlers::{self, orders as o, customers::show};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/orders", get(list).post(create::<AppState>))
        .route("/orders/:id", get(handlers::find).delete(o::remove))
        .route("/customers/{id}", axum::routing::get(show))
        .route("/health", get(|| async { "ok" }))
        .route("/any", any(echo))
        .route("/two", on(MethodFilter::PUT.or(MethodFilter::PATCH), change))
        .route("/slow", post(slow.layer(limit())))
        .with_state(state)
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /orders -> list @router",
            "POST /orders -> create @router",
            "GET /orders/:id -> crate::handlers::find @router",
            "DELETE /orders/:id -> crate::handlers::orders::remove @router",
            "GET /customers/{id} -> crate::handlers::customers::show @router",
            "GET /health @router",
            "ANY /any -> echo @router",
            "PUT /two -> change @router",
            "PATCH /two -> change @router",
            "POST /slow -> slow @router",
        ]
    );
}

#[test]
fn axum_prefixes_are_joined_when_the_router_is_written_here() {
    let src = r#"
use axum::routing::{get, post};
use axum::Router;

fn app() -> Router {
    let orders = Router::new().route("/", get(list)).route("/{id}", get(find));
    let admin = Router::new().route("/reset", post(reset));
    let mut api = Router::new().nest("/orders", orders);
    api = api.nest("/admin", admin);
    Router::new()
        .route("/health", get(health))
        .nest("/api", api.layer(trace()))
        .nest("/v2", Router::new().route("/ping", get(ping)))
}
"#;
    assert_eq!(
        routes(src),
        [
            // axum serves the "/" of a nested router at the prefix itself.
            "GET /api/orders -> list @app",
            "GET /api/orders/{id} -> find @app",
            "POST /api/admin/reset -> reset @app",
            "GET /health -> health @app",
            "GET /v2/ping -> ping @app",
        ]
    );
    assert_eq!(mounts(src), [] as [&str; 0]);
}

#[test]
fn a_router_of_another_function_is_mounted() {
    let src = r#"
use axum::Router;
use crate::routes::{customers, orders as o};

pub fn app(state: State) -> Router {
    let reports = crate::reports::router(state.clone());
    let api = Router::new()
        .nest("/orders", o::router())
        .merge(customers::router(state.clone()))
        .nest("/reports", reports);
    Router::new().nest("/api", api).merge(health())
}

fn health() -> Router {
    crate::health::routes().with_state(())
}
"#;
    assert_eq!(
        mounts(src),
        [
            // Where the function is named, which is the line of the variable.
            "/api/reports -> crate::reports::router @app",
            "/api/orders -> crate::routes::orders::router @app",
            "/api -> crate::routes::customers::router @app",
            " -> health @app",
            " -> crate::health::routes @health",
        ]
    );
}

#[test]
fn a_router_handed_through_a_function_of_the_file() {
    let src = r#"
use axum::{routing::get, Router};
use crate::{orders, reports};

pub fn app(state: State) -> Router {
    let mine = Router::new().route("/mine", get(mine));
    Router::new()
        .nest("/orders", with_auth(&state, orders::router().with_state(1), keep))
        .nest("/v1", with_auth(&state, mine, keep))
        .merge(with_auth(&state, reports::router(), keep))
        .merge(answering(get(mine)))
}

fn answering(read: axum::routing::MethodRouter) -> Router { Router::new().route("/read", read) }

fn with_auth(state: &State, routes: Router, last: impl FnOnce(Router) -> Router) -> Router {
    last(routes.route("/whoami", get(whoami)))
}
"#;
    // `last` is whatever the caller gives, so no function of that name is mounted.
    assert_eq!(
        mounts(src),
        [
            "/orders -> with_auth @app",
            "/orders -> crate::orders::router @app",
            "/v1 -> with_auth @app",
            " -> with_auth @app",
            " -> crate::reports::router @app",
            " -> answering @app",
        ]
    );
    assert_eq!(
        routes(src),
        [
            "GET /v1/mine -> mine @app",
            "?ANY /read @answering",
            "GET /whoami -> whoami @with_auth"
        ]
    );
}

#[test]
fn paths_written_for_the_documentation_of_an_api() {
    // `routes!` of utoipa-axum takes the path from the attribute.
    let src = r#"
use utoipa_axum::{router::OpenApiRouter, routes};
#[utoipa::path(get, path = "/orders/{id}", responses((status = 200, description = "path = no")))]
async fn find() {}
#[utoipa::path(method(post, put), path = "/orders", context_path = "/shop")]
async fn save() {}
fn router() -> OpenApiRouter {
    OpenApiRouter::new().nest("/api", OpenApiRouter::new().routes(routes!(find, save)).routes(routes!(crate::other::list)))
}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
    assert_eq!(
        documented(src),
        [
            "GET /orders/{id} @find",
            "POST /shop/orders @save",
            "PUT /shop/orders @save"
        ]
    );
    assert_eq!(
        mounts(src),
        [
            "/api -> find @router",
            "/api -> save @router",
            "/api -> crate::other::list @router"
        ]
    );
    // Alone it says what the author believes, not what the router does.
    let src = r#"
use axum::Json;
#[utoipa::path(get, path = "/orders", tag = "shop")]
async fn list() {}
#[utoipa::path(get, path = "/orders")]
#[actix_web::get("/real")]
async fn real() {}
#[my::path(get, path = "/no")]
async fn other() {}
"#;
    assert_eq!(routes(src), ["GET /real @real"]);
    assert_eq!(documented(src), ["GET /orders @list"]);
}

#[test]
fn axum_services_answer_every_method() {
    let src = r#"
use axum::Router;
const MCP: &str = "/mcp";
fn app(service: Service) -> Router {
    let inner = Router::new().route_service("/files", ServeDir::new("x"));
    Router::new().nest_service(MCP, service).nest_service("/static", inner)
}
"#;
    assert_eq!(routes(src), ["ANY /static/files @app", "ANY /mcp @app"]);
}

#[test]
fn a_path_or_method_that_is_not_written_here_is_marked() {
    let src = r#"
use axum::{routing::get, Router};
fn app(prefix: &str, name: &str) -> Router {
    Router::new()
        .route(&format!("{prefix}/orders"), get(list))
        .route(name, get(list))
        .route("/made", crate::methods::make())
        .nest(&format!("/{}", name), Router::new().route("/x", get(x)))
}
"#;
    assert_eq!(
        routes(src),
        [
            "?GET ${prefix}/orders -> list @app",
            "?ANY /made @app",
            "?GET /${name}/x -> x @app",
        ]
    );
}

#[test]
fn a_router_changed_in_a_branch_keeps_both_parts() {
    let src = r#"
use axum::{routing::get, Router};
fn app(debug: bool) -> Router {
    let mut app = Router::new().route("/a", get(a));
    if debug {
        app = app.route("/debug", get(dump));
    }
    let router = app;
    let router = Router::new().nest("/base", router);
    router
}
"#;
    assert_eq!(routes(src), ["GET /base/a -> a @app", "GET /base/debug -> dump @app"]);
}

#[test]
fn a_method_of_a_type_is_named_with_its_type() {
    let src = r#"
use axum::{routing::get, Router};
pub struct OrderApi;
impl OrderApi {
    pub fn router(&self) -> Router {
        Router::new().route("/orders", get(Self::list)).merge(self.extra()).merge(Self::more())
    }
    fn extra(&self) -> Router { Router::new() }
    fn more() -> Router { Router::new() }
    async fn list() {}
}
"#;
    assert_eq!(routes(src), ["GET /orders -> OrderApi::list @router"]);
    assert_eq!(
        mounts(src),
        [" -> OrderApi::extra @router", " -> OrderApi::more @router"]
    );
}

#[test]
fn the_same_words_without_axum_are_no_routes() {
    let src = r#"
use crate::routing::{get, Router};
fn app() -> Router {
    // Router::new().route("/comment", get(list))
    let text = "Router::new().route(\"/string\", get(list))";
    Router::new().route("/orders", get(list)).nest("/api", other::router()).merge(more())
}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
    assert_eq!(mounts(src), [] as [&str; 0]);

    // In a file that uses axum, other things have these methods too.
    let src = r#"
use axum::extract::State;
fn f(registry: Registry, settings: Settings) {
    registry.route("snapshot", handlers::snapshot);
    settings.merge(defaults());
    cache.get("/key").nest("a", b);
    let route = first.route().to_owned();
}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
    assert_eq!(mounts(src), [] as [&str; 0]);
}

#[test]
fn routes_of_a_test_belong_to_a_test() {
    let src = r#"
use axum::{routing::get, Router};
pub fn router() -> Router { Router::new().route("/real", get(real)) }

#[cfg(test)]
mod tests {
    use super::*;
    fn fake() -> Router { Router::new().route("/fake", get(real)) }
    #[tokio::test]
    async fn answers() {
        let app = Router::new().route("/inner", get(|| async {}));
    }
}
"#;
    let parsed = parse("src/web.rs", src);
    let of_tests: Vec<(&str, bool)> = parsed
        .facts
        .iter()
        .filter(|f| f.kind == fact::API_EXPOSE)
        .map(|f| {
            let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).unwrap();
            (f.key.as_str(), owner.is_test)
        })
        .collect();
    assert_eq!(of_tests, [("/real", false), ("/fake", true), ("/inner", true)]);
}

// ---------------------------------------------------------------------------
// actix-web, rocket, poem, warp
// ---------------------------------------------------------------------------

#[test]
fn actix_attributes_belong_to_their_function() {
    let src = r#"
use actix_web::{get, post, route, web, HttpResponse};

#[get("/orders")]
async fn list() -> HttpResponse { todo!() }

/// Makes one.
#[post("/orders", name = "create")]
pub async fn create(body: web::Json<Order>) -> HttpResponse { todo!() }

#[route("/both", method = "GET", method = "HEAD")]
async fn both() -> HttpResponse { todo!() }

#[actix_web::scope("/v1")]
mod v1 {
    use actix_web::delete;
    #[delete("/orders/{id}")]
    async fn remove() {}
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /orders @list",
            "POST /orders @create",
            "GET /both @both",
            "HEAD /both @both",
            "DELETE /v1/orders/{id} @remove",
        ]
    );
}

#[test]
fn actix_scopes_resources_and_configuration() {
    let src = r#"
use actix_web::{guard, http::Method, web, App, HttpServer};
use crate::orders;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(orders::list);
    cfg.route("/plain", web::get().to(plain));
    cfg.service(
        web::scope("/customers")
            .service(web::resource("").route(web::get().to(all)).route(web::post().to(orders::create)))
            .service(web::resource("/{id}").to(one).name("customer"))
            .route("raw", web::method(Method::PUT).to(raw))
            .route("/guarded", web::route().guard(guard::Delete()).to(drop_it)),
    );
}

async fn main() {
    HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .service(web::scope("/api").configure(configure).service((orders::find, orders::count)))
            .service(Files::new("/static", "./static"))
            .configure(|cfg| { cfg.route("/inline", web::get().to(inline)); })
    })
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /plain -> plain @configure",
            "GET /customers -> all @configure",
            "POST /customers -> crate::orders::create @configure",
            "ANY /customers/{id} -> one @configure",
            "PUT /customers/raw -> raw @configure",
            "DELETE /customers/guarded -> drop_it @configure",
            "GET /inline -> inline @main",
        ]
    );
    let mut found = mounts(src);
    found.sort();
    assert_eq!(
        found,
        [
            " -> crate::orders::list @configure",
            "/api -> configure @main",
            "/api -> crate::orders::count @main",
            "/api -> crate::orders::find @main",
        ]
    );
}

#[test]
fn rocket_routes_and_mounts() {
    let src = r#"
#[macro_use] extern crate rocket;
mod orders;

#[get("/<id>?<page>", rank = 2)]
fn show(id: u32, page: Option<u32>) -> String { todo!() }

#[rocket::post("/", data = "<order>")]
fn create(order: Json<Order>) {}

#[route(PUT, uri = "/raw")]
fn raw() {}

pub fn routes() -> Vec<rocket::Route> {
    routes![show, create]
}

#[launch]
fn rocket() -> _ {
    let more = routes![raw];
    rocket::build()
        .mount("/orders", routes![orders::list, show])
        .mount("/more", more)
        .mount("/api", orders::routes())
        .register("/", catchers![missing])
}
"#;
    assert_eq!(
        routes(src),
        ["GET /<id>?<page> @show", "POST / @create", "PUT /raw @raw"]
    );
    let mut found = mounts(src);
    found.sort();
    assert_eq!(
        found,
        [
            " -> create @routes",
            " -> show @routes",
            "/api -> orders::routes @rocket",
            "/more -> raw @rocket",
            "/orders -> orders::list @rocket",
            "/orders -> show @rocket",
        ]
    );
}

#[test]
fn attributes_of_nobody_are_no_routes() {
    let src = r#"
use my_macros::{get, post};
#[get("/orders")]
fn list() {}
#[doc = "/orders"]
#[cfg(feature = "get")]
fn other() {}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
    let src = r#"
use actix_web::web;
use my_macros::get;
#[get("/orders")]
fn list() {}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
}

#[test]
fn poem_routes() {
    let src = r#"
use poem::{get, handler, post, Route, Server};
fn app() -> Route {
    let orders = Route::new().at("/", get(list).post(create)).at("/:id", find);
    Route::new().nest("/orders", orders).at("/ping", get(ping.data(1)))
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /orders/ -> list @app",
            "POST /orders/ -> create @app",
            "ANY /orders/:id -> find @app",
            "GET /ping -> ping @app",
        ]
    );
}

#[test]
fn warp_filters_are_routes_that_may_have_a_prefix() {
    let src = r#"
use warp::Filter;
fn routes() {
    let show = warp::path!("orders" / u32 / "lines").and(warp::get()).and(with_db()).and_then(show);
    let create = warp::path("orders").and(warp::path::end()).and(warp::post()).map(|| "ok");
    let doubled = list.iter().map(|x| x * 2);
}
"#;
    assert_eq!(
        routes(src),
        ["?GET /orders/{u32}/lines -> show @routes", "?POST /orders @routes"]
    );
}

// ---------------------------------------------------------------------------
// SQL text
// ---------------------------------------------------------------------------

#[test]
fn sqlx_functions_and_macros() {
    let src = r##"
use sqlx::{PgPool, QueryBuilder};

const FIND: &str = "SELECT id, total FROM orders WHERE id = $1";

async fn find(pool: &PgPool) { sqlx::query_as::<_, Order>(FIND).bind(1).fetch_one(pool).await; }
async fn list(pool: &PgPool) {
    sqlx::query_as!(Order, r#"SELECT o.id FROM orders o JOIN customers c ON c.id = o.customer_id"#).fetch_all(pool).await;
}
async fn create(pool: &PgPool) {
    sqlx::query!("INSERT INTO orders (id) " + "VALUES ($1)", id).execute(pool).await;
}
async fn count() { let n: i64 = query_scalar!("SELECT count(*) FROM order_items"); }
async fn search(pool: &PgPool) {
    let mut q = QueryBuilder::<Postgres>::new("SELECT * FROM orders o");
    if with_customer { q.push(" JOIN customers c ON c.id = o.customer_id WHERE c.id = ").push_bind(id); }
    q.build().fetch_all(pool).await;
}
async fn built() {
    let mut sql = String::from("SELECT * FROM orders");
    sql.push_str(" JOIN refunds r ON r.order_id = orders.id");
    sqlx::query(&sql).fetch_all(pool).await;
}
async fn from_file() { sqlx::query_file!("queries/orders.sql", 1).fetch_all(pool).await; }
"##;
    assert_eq!(
        tables(src),
        [
            "r orders @find",
            "r orders @list",
            "r customers @list",
            "w orders @create",
            "r order_items @count",
            "r orders @search",
            "r customers @search",
            "r orders @built",
            "r refunds @built",
        ]
    );
}

#[test]
fn cypher_given_to_neo4rs_and_kuzu() {
    let src = r##"
use neo4rs::{query, Graph};
use sqlx::PgPool;

const FRIENDS: &str = "MATCH (p:Person)-[:KNOWS]->(f:Person) RETURN f.name";

async fn friends(graph: &Graph) {
    graph.execute(query(FRIENDS).param("name", "x")).await;
}
async fn add(graph: &Graph, label: &str) {
    graph.run(neo4rs::query("MERGE (a:Account {id: $id})")).await;
    let txn = graph.start_txn().await?;
    txn.run_queries(["CREATE (d:Document)", "MATCH (a:Account), (d:Document) CREATE (a)-[:OWNS]->(d)"]).await;
    graph.run(query(&format!("MATCH (n:{label}) RETURN n"))).await;
}
async fn others(graph: &Graph, pool: &PgPool) {
    graph.run(query("Match the users to their accounts")).await;
    sqlx::query("SELECT id FROM items").fetch_all(pool).await;
    println!("MATCH (x:Logged) RETURN x");
    let unused = "MATCH (y:Unused) RETURN y";
}
"##;
    assert_eq!(
        tables(src),
        [
            "r :Person @friends, sure if described",
            "r [:KNOWS] @friends, sure if described",
            "w :Account @add, sure if described",
            "w :Document @add, sure if described",
            "r :Account @add, sure if described",
            "r :Document @add, sure if described",
            "w [:OWNS] @add, sure if described",
            "r items @others",
        ]
    );
    let src = r#"
use kuzu::{Connection, Database};

const SCHEMA: &str = "CREATE NODE TABLE User(name STRING, age INT64, PRIMARY KEY (name));
CREATE REL TABLE Follows(FROM User TO User, since INT64);";

fn setup(conn: &Connection) {
    conn.query(SCHEMA).unwrap();
    conn.query("MATCH (a:User)-[:Follows]->(b:User) RETURN b.name").unwrap();
}
fn plain(conn: &Other) {
    conn.run("MATCH (n:Note) RETURN n");
}
"#;
    assert_eq!(
        tables(src),
        [
            "r :User @setup, sure if described",
            "r [:Follows] @setup, sure if described",
        ]
    );
    let parsed = parse("src/store.rs", src);
    let made: Vec<String> = parsed
        .schema
        .iter()
        .map(|site| format!("{} {}", site.certain, table_of(&site.op).name))
        .collect();
    assert_eq!(made, ["true :User", "true [:Follows]"]);
    // The label that a file describes is the one the query reads.
    assert_eq!(
        used(&[("src/store.rs", src)]),
        ["r :User src.store.setup", "r [:Follows] src.store.setup"]
    );
}

#[test]
fn cypher_without_a_graph_crate_is_nothing() {
    let src = r#"
fn find(graph: &Graph) {
    graph.run(query("MATCH (u:User) RETURN u"));
    conn.query("MATCH (u:User) RETURN u");
}
"#;
    assert_eq!(tables(src), Vec::<String>::new());
}

#[test]
fn cypher_about_the_schema_is_certain_only_where_the_crate_is_given_it() {
    let src = r#"
use neo4rs::{query, Graph};

fn run_query(q: &str) {}

async fn setup(graph: &Graph, label: &str) {
    run_query("CREATE CONSTRAINT FOR (h:Helper) REQUIRE h.id IS UNIQUE");
    graph.run(query("CREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE")).await;
    let mut txn = graph.start_txn().await?;
    txn.run_queries(["CREATE CONSTRAINT FOR (d:Document) REQUIRE d.id IS UNIQUE"]).await;
    graph.run_on("movies", "MATCH (m:Movie) RETURN m").await;
    graph.run(query(&format!("MATCH (n:`{}`)-[:TAGS]->(i:Item) RETURN i", label))).await;
}
"#;
    // The query comes after the database; a label put in between backticks is
    // none that is known.
    assert_eq!(
        tables(src),
        [
            "r :Movie @setup, sure if described",
            "r [:TAGS] @setup, sure if described",
            "r :Item @setup, sure if described",
        ]
    );
    // A function of the project that is given a statement may run it anywhere.
    let parsed = parse("src/store.rs", src);
    let certain = |label: &str| -> Vec<bool> {
        let about = |s: &&argus_core::schema::SchemaSite| format!("{:?}", s.op).contains(label);
        parsed.schema.iter().filter(about).map(|s| s.certain).collect()
    };
    assert!(!certain(":Helper").is_empty());
    assert!(certain(":Helper").iter().all(|c| !c));
    assert!(!certain(":User").is_empty());
    assert!(certain(":User").iter().all(|c| *c));
    assert!(!certain(":Document").is_empty());
    assert!(certain(":Document").iter().all(|c| *c));
}

#[test]
fn rusqlite_and_tokio_postgres() {
    let src = r#"
use rusqlite::{params, Connection};
const TABLE: &str = "settings";
struct Store { conn: Connection }
impl Store {
    const REMOVE: &'static str = "DELETE FROM orders WHERE id = ?1";
    fn get(&self) { self.conn.query_row("SELECT value FROM settings WHERE key = ?1", params![1], |r| r.get(0)); }
    fn set(&self) {
        let sql = "INSERT OR REPLACE INTO settings (key, value) \
                   VALUES (?1, ?2)";
        self.conn.execute(sql, params![1, 2]);
    }
    fn remove(&self) { self.conn.prepare(Self::REMOVE)?.execute([1])?; }
    fn known(&self) { self.conn.execute(&format!("UPDATE {TABLE} SET value = {}", 1), []); }
    fn unknown(&self, table: &str) {
        self.conn.execute(&format!("DELETE FROM {table}"), []);
        self.conn.execute(&format!("DELETE FROM {}_old", TABLE), []);
        self.conn.execute_batch(concat!("DELETE FROM carts;", "DELETE FROM lines;"));
    }
}
"#;
    assert_eq!(
        tables(src),
        [
            "r settings @get",
            "w settings @set",
            "w orders @remove",
            "?w settings @known",
            "w carts @unknown",
            "w lines @unknown",
        ]
    );
}

#[test]
fn sql_that_no_call_is_seen_to_run_is_marked() {
    // Constants are there to be run, here or in another file; a function of the
    // project that is given SQL most likely runs it.
    let src = r#"
use sqlx::PgPool;
pub const ALL: &str = "SELECT * FROM orders";
fn f(db: &Db) { db.run_it("DELETE FROM sessions WHERE old"); }
"#;
    assert_eq!(tables(src), ["r orders @store", "?w sessions @f"]);
    let src = "pub const ALL: &str = \"SELECT * FROM orders\";\n";
    assert_eq!(tables(src), ["?r orders @store"]);
}

#[test]
fn what_a_function_pushes_to_a_builder_it_is_given() {
    let src = r#"
use sqlx::{QueryBuilder, Sqlite};
fn only_open(q: &mut QueryBuilder<Sqlite>) {
    q.push(" AND id IN (SELECT order_id FROM open_orders)");
    q.push(" JOIN customers c ON true");
    q.push(", c.id DESC").push(", total");
}
"#;
    assert_eq!(tables(src), ["?r open_orders @only_open", "?r customers @only_open"]);
}

#[test]
fn what_another_function_adds_to_a_statement_is_not_known() {
    let src = r#"
use sqlx::{QueryBuilder, Sqlite};
fn page() {
    let mut q = QueryBuilder::<Sqlite>::new("SELECT * FROM orders o JOIN customers c ON c.id = o.customer_id");
    push_order(&mut q);
    q.push(", position ASC");
}
async fn built() {
    let mut sql = String::from("SELECT * FROM orders");
    add_filter(&mut sql);
    sql.push_str(", position ASC");
    sqlx::query(&sql).fetch_all(pool).await;
}
"#;
    assert_eq!(tables(src), ["r orders @page", "r customers @page", "r orders @built"]);
}

#[test]
fn a_builder_whose_start_is_made_elsewhere() {
    let src = r#"
use sqlx::{QueryBuilder, Sqlite};
fn list() {
    let mut q = QueryBuilder::<Sqlite>::new("");
    push_columns(&mut q);
    q.push(" FROM orders WHERE id = ").push_bind(1);
}
fn page(view: Option<View>) {
    let mut q = QueryBuilder::new("WITH ");
    if let Some(view) = view { q.push("seen AS NOT MATERIALIZED (SELECT * FROM orders WHERE id <= ").push_bind(view.id).push("), "); }
    q.push("page AS (SELECT * FROM ").push(name).push(" JOIN customers)) SELECT * FROM page JOIN seen");
}
"#;
    assert_eq!(
        tables(src),
        ["?r orders @list", "?r orders @page", "?r customers @page"]
    );
}

#[test]
fn calls_inside_the_macros_that_take_expressions() {
    let src = r#"
use rusqlite_migration::{Migrations, M};
use sqlx::{PgPool, query_scalar};
async fn both(pool: &PgPool) {
    tokio::try_join!(sqlx::query("SELECT * FROM orders").fetch_all(pool), other(vec![query_scalar("SELECT id FROM customers").fetch_one(pool)]))?;
    let all = vec![sqlx::query("DELETE FROM carts"), sqlx::query("DELETE FROM visits")];
    anyhow::ensure!(sqlx::query("SELECT 1 FROM refunds").execute(pool).await.is_ok(), "SELECT * FROM message");
    println!("SELECT * FROM printed {}", vec![1].len());
    let settings = sqlx::query("SELECT page_size FROM pragma_page_size");
}
#[test]
fn counts() { assert_eq!(query_scalar("SELECT count(*) FROM checked").fetch_one(&pool), "DELETE FROM expected"); }
"#;
    assert_eq!(
        tables(src),
        [
            "r orders @both",
            "r customers @both",
            "w carts @both",
            "w visits @both",
            "r refunds @both",
            "r checked @counts",
        ]
    );
}

#[test]
fn the_same_words_without_a_database_are_no_tables() {
    let src = r#"
fn explain(text: &str) {}
/// SELECT * FROM documented
fn f() {
    // sqlx::query("SELECT * FROM commented")
    explain("SELECT * FROM orders");
    db.remember("DELETE FROM orders");
    println!("INSERT INTO orders VALUES (1)");
}
"#;
    assert_eq!(tables(src), [] as [&str; 0]);

    let src = r#"
use sqlx::PgPool;
#[error("SELECT * FROM attribute")]
fn f() {
    println!("DELETE FROM printed WHERE id = 1");
    tracing::info!("UPDATE logged SET x = 1");
    run().expect("SELECT * FROM expected");
    assert_eq!(text, "SELECT * FROM compared");
    let label = "Select a plan from the list";
}
"#;
    assert_eq!(tables(src), [] as [&str; 0]);
}

#[test]
fn a_name_bound_again_hides_the_constant() {
    let src = r#"
use rusqlite::Connection;
const SQL: &str = "SELECT * FROM orders";
const TABLE: &str = "orders";
fn loops(conn: &Connection) {
    for TABLE in names { conn.execute(&format!("DELETE FROM {TABLE}"), []); }
}
fn shadowed(conn: &Connection, TABLE: &str) { conn.execute(&format!("DELETE FROM {TABLE}"), []); }
fn closure(conn: &Connection) { rows.iter().map(|SQL| conn.execute(SQL, [])); }
"#;
    assert_eq!(tables(src), ["r orders @store"]);
}

// ---------------------------------------------------------------------------
// SQL in a project with a layer of its own in front of the database
// ---------------------------------------------------------------------------

#[test]
fn sql_given_to_a_function_of_the_project() {
    let src = r#"
use crate::db::{run, Db};

const OVERDUE: &str = "SELECT b.id FROM books b JOIN loans l ON l.book = b.id";

fn add(db: &Db) { db.execute("INSERT INTO books (id) VALUES (?1)", &values![1]); }
fn find(conn: &Conn) { conn.query_one("SELECT id FROM books WHERE id = $1", &[&1]); }
fn clean(db: &Db) { run(db, "DELETE FROM loans WHERE closed"); }
fn overdue(db: &Db) { db.fetch_all(OVERDUE); }
fn both(db: &Db) { db.run_sql(concat!("DELETE FROM loans;", "DELETE FROM books;")); }
fn move_to(db: &Db, shelf: i64) {
    let sql = format!("UPDATE books SET shelf = {}", shelf);
    db.execute_raw(&sql);
}
"#;
    assert_eq!(
        tables(src),
        [
            // Nobody sees what the function does with it, so it is never certain.
            "?w books @add",
            "?r books @find",
            "?w loans @clean",
            // The function that hands the constant on, not the file that has it.
            "?r books @overdue",
            "?r loans @overdue",
            "?w loans @both",
            "?w books @both",
            "?w books @move_to",
        ]
    );
}

#[test]
fn sql_given_to_what_does_not_run_it() {
    let src = r#"
use crate::db::Db;

fn f(db: &Db) -> Result<(), DbError> {
    log("DELETE FROM books");
    text.push_str("DELETE FROM books");
    let error = DbError::query("SELECT * FROM books");
    mock.expect_query("SELECT * FROM books");
    mock.on_query("SELECT * FROM books");
    mock.with_query("SELECT * FROM books");
    let key = query_hash("SELECT * FROM books");
    let parsed = parse_sql("SELECT * FROM books");
    runner.run_parser("SELECT * FROM books");
    menu.run("Select a book from the shelf");
    menu.run("books");
    db.execute(what, limit, offset, "DELETE FROM books");
}
"#;
    assert_eq!(tables(src), [] as [&str; 0]);
}

#[test]
fn the_name_of_a_table_that_goes_through_a_call() {
    let src = r##"
use crate::db::Db;

const EVERY: &[&str] = &["books", LOANS];
const LOANS: &str = "loans";
static SHELVES: &str = "shelves";

struct Store { db: Db, members: String }

fn open(db: Db) -> Store { Store { db, members: "members".to_string() } }

impl Store {
    fn on_shelf(&self) { self.db.query(&format!("SELECT id FROM {} WHERE shelf = $1", self.table("books"))); }
    fn named(&self) { self.db.query(&format!("SELECT id FROM {of}", of = quote(&self.table("books"))?)); }
    fn lent(&self) {
        let (b, l) = (self.t("books"), self.t("loans"));
        self.db.query(&format!("SELECT * FROM {b} JOIN {l} ON {l}.book = {b}.id"));
    }
    fn remove(&self) { let books = self.t("books").to_string(); self.db.execute(&format!("DELETE FROM {books}")); }
    fn joined(&self) { self.db.query(&format!("SELECT * FROM {} JOIN {SHELVES} ON true", self.members)); }
    fn of_list(&self) {
        for table in ["books", "loans"] { self.db.execute(&format!("DELETE FROM {table}")); }
        for (table, key) in [("members", "id"), ("shelves", "nr")].iter() {
            self.db.query(&format!("SELECT {key} FROM {table}"));
        }
    }
    fn every(&self) { for table in EVERY { self.db.execute(&format!("DELETE FROM {}", table)); } }
}
"##;
    assert_eq!(
        tables(src),
        [
            "?r books @on_shelf, counts if described",
            "?r books @named, counts if described",
            "?r books @lent, counts if described",
            "?r loans @lent, counts if described",
            "?w books @remove, counts if described",
            "?r members @joined, counts if described",
            "?r shelves @joined, counts if described",
            "?w books @of_list, counts if described",
            "?w loans @of_list, counts if described",
            "?r members @of_list, counts if described",
            "?r shelves @of_list, counts if described",
            "?w books @every, counts if described",
            "?w loans @every, counts if described",
        ]
    );
}

#[test]
fn a_name_that_nothing_in_the_file_says() {
    let src = r#"
use crate::db::Db;

struct Store { db: Db, name: String }

fn books(db: Db) -> Store { Store { db, name: "books".into() } }
fn loans(db: Db) -> Store { Store { db, name: "loans".into() } }

impl Store {
    // Two strings, none, a name that is put together, and one of several values.
    fn two(&self) { self.db.query(&format!("SELECT id FROM {}", self.table("shop", "books"))); }
    fn none(&self) { self.db.query(&format!("SELECT id FROM {}", self.table(kind))); }
    fn part(&self) { self.db.query(&format!("SELECT id FROM {}_old", self.table("books"))); }
    fn field(&self) { self.db.query(&format!("SELECT id FROM {}", self.name)); }
    fn list(&self, names: &[String]) { for name in names { self.db.execute(&format!("DELETE FROM {name}")); } }
    fn column(&self) { self.db.query(&format!("SELECT {} FROM books", self.column("loans"))); }
}
"#;
    assert_eq!(tables(src), ["?r books @column"]);
}

#[test]
fn a_schema_that_is_put_in_when_the_program_runs() {
    let src = r#"
use tokio_postgres::Client;

fn clean(client: &Client, schema: &str) { client.execute(&format!("DELETE FROM {}.loans", quote(schema)), &[]); }
fn list(client: &Client, schema: &str) { client.query(&format!("SELECT l.id FROM \"{schema}\".\"loans\" l"), &[]); }
fn written(client: &Client) { client.query("SELECT id FROM archive.loans", &[]); }
fn value(client: &Client, n: f64) { client.query(&format!("SELECT id, {n}.5 FROM books"), &[]); }
fn both(client: &Client) { client.query(&format!("SELECT id FROM {schema}.{}", table("books")), &[]); }
"#;
    assert_eq!(
        tables(src),
        [
            // It can be a table of any schema, also of one that nobody described.
            "?w loans @clean",
            "?r loans @list",
            "r archive.loans @written",
            "r books @value",
            "?r books @both, counts if described",
        ]
    );
}

#[test]
fn a_statement_made_by_a_function_of_the_file() {
    let src = r#"
use crate::db::Db;

fn full_select(table: &str) -> String { format!("SELECT * FROM {table} WHERE id = $1") }
fn all_of(table: &str, order: &str) -> String {
    let columns = "id, name";
    format!("SELECT {columns} FROM {} ORDER BY {order}", table)
}
fn early(table: &str) -> String {
    if table.is_empty() { return String::new(); }
    format!("SELECT * FROM {table}")
}

struct Store;
impl Store {
    fn counted(&self, table: &str) -> String { format!("SELECT count(*) FROM {table}") }
    fn one(&self, db: &Db) { db.query_one(&full_select("books")); }
    fn many(&self, db: &Db) { db.query(&all_of("loans", "books")); }
    fn count(&self, db: &Db) { let sql = self.counted("books"); db.query(&sql); }
    fn unknown(&self, db: &Db, table: &str) { db.query(&full_select(table)); }
    fn hidden(&self, db: &Db, full_select: fn(&str) -> String) { db.query(&full_select("books")); }
    fn twice(&self, db: &Db) { db.query(&early("books")); }
}
"#;
    assert_eq!(
        tables(src),
        [
            "?r books @one, counts if described",
            "?r loans @many, counts if described",
            "?r books @count, counts if described",
        ]
    );
}

#[test]
fn sql_for_another_database() {
    let migration = ("migrations/1.sql", "CREATE TABLE loans (id INTEGER PRIMARY KEY);\n");
    let only = r#"pub fn lent(client: &clickhouse::Client) { client.query("SELECT id FROM loans"); }"#;
    assert_eq!(used(&[migration, ("src/lib.rs", only)]), ["?r loans src.lib.lent"]);

    // One file with both: the type of the value says which of them is asked.
    let both = r#"
use clickhouse::Client;
use rusqlite::Connection;
use std::sync::{Arc, Mutex};

struct Report { warehouse: Client, store: Connection }

fn lent(client: &Client) { client.query("SELECT id FROM loans"); }
fn made() { let client = Client::default().with_url("x"); client.query("SELECT id FROM loans"); }
fn own(conn: &Connection) { conn.execute("DELETE FROM loans", []); }
fn shared(conn: Arc<Mutex<Connection>>) { conn.execute("DELETE FROM loans", []); }
fn opened() { let conn = Connection::open("x"); conn.execute("DELETE FROM loans", []); }
fn pooled(conn: r2d2::Connection) { conn.execute("DELETE FROM loans", []); }
fn wrapped(conn: Connection) { let conn = Arc::new(conn); conn.execute("DELETE FROM loans", []); }
impl Report {
    fn count(&self) { self.warehouse.query("SELECT count(*) FROM loans"); }
    fn clean(&self) { self.store.execute("DELETE FROM loans", []); }
}
"#;
    assert_eq!(
        tables(both),
        [
            "?r loans @lent",
            "?r loans @made",
            "w loans @own",
            "w loans @shared",
            "w loans @opened",
            "w loans @pooled",
            "w loans @wrapped",
            "?r loans @count",
            "w loans @clean",
        ]
    );
}

#[test]
fn a_function_of_the_file_that_is_given_sql() {
    let src = r#"
use rusqlite::Connection;

struct Store { conn: Connection, cache: Cache }
impl Store {
    // It hands the statement to the crate, under a name that no crate has.
    fn run_sql(&self, sql: &str) { self.conn.execute_batch(sql); }
    // Something is run, and it is not seen to be this.
    fn run_all(&self, sql: &str) { for one in cut(sql) { self.conn.execute(one, []); } }
    fn clean(&self) { self.run_sql("DELETE FROM books"); }
    fn empty(&self) { self.run_all("DELETE FROM loans"); }
    // What `execute` is called on is another thing than the store.
    fn sweep(&self) { self.conn.execute("DELETE FROM members", []); }
    fn fetch(&self, key: &str) -> usize { self.cache.get(key) }
    fn cached(&self) { self.fetch("SELECT id FROM shelves"); }
}

pub fn run(sql: &str) -> usize { sql.split(' ').count() }
pub fn check() { let n = run("SELECT id FROM books"); }
"#;
    assert_eq!(
        tables(src),
        [
            "w books @clean",
            "?w loans @empty",
            "w members @sweep",
            // Seen by the file that works with a database, run by nobody.
            "?r shelves @cached",
            "?r books @check",
        ]
    );
    // The same without a database in the file: there is nothing to say.
    let src = r#"
pub fn run(sql: &str) -> usize { sql.split(' ').count() }
pub fn check() { let n = run("SELECT id FROM books"); println!("{n}"); }
"#;
    assert_eq!(tables(src), [] as [&str; 0]);
}

#[test]
fn small_letters_can_be_english() {
    let src = r#"
pub struct Index;
pub fn find(index: &Index) { index.query("select title from books"); }
pub fn ask(agent: &Agent) { agent.run("delete from orders whatever is old"); }
pub fn speak(agent: &Agent) { agent.run("Select title from books"); }
pub fn shouted(index: &Index) { index.query("SELECT title FROM books"); }
"#;
    assert_eq!(
        tables(src),
        [
            "?r books @find, counts if described",
            "?w orders @ask, counts if described",
            "?r books @shouted",
        ]
    );
    // Where a crate runs it, it is SQL.
    let src = "use rusqlite::Connection;\nfn all(c: &Connection) { c.execute(\"delete from books\", []); }\n";
    assert_eq!(tables(src), ["w books @all"]);
}

#[test]
fn a_schema_that_the_file_spells_out() {
    let src = r#"
use sqlx::PgPool;

const AUTH: &str = "auth";
const USERS: &str = "users";

struct Names;
impl Names { const SCHEMA: &'static str = "auth"; }

fn select(schema: &str) -> String { format!("SELECT id FROM {schema}.users") }

async fn held(p: &PgPool) { let schema = "auth"; sqlx::query(&format!("SELECT id FROM {schema}.users")).execute(p).await; }
async fn constant(p: &PgPool) { sqlx::query(&format!("SELECT id FROM {AUTH}.users u")).execute(p).await; }
async fn member(p: &PgPool) { sqlx::query(&format!("SELECT id FROM \"{}\".\"users\"", Names::SCHEMA)).execute(p).await; }
async fn summed(p: &PgPool) { sqlx::query(&("SELECT id FROM ".to_string() + "auth" + ".users")).execute(p).await; }
async fn handed(p: &PgPool) { sqlx::query(&select("auth")).execute(p).await; }
async fn both(p: &PgPool) { sqlx::query(&format!("SELECT id FROM {AUTH}.{USERS}")).execute(p).await; }
async fn half(p: &PgPool) { sqlx::query(&format!("SELECT id FROM auth.{USERS}")).execute(p).await; }
async fn given(p: &PgPool, schema: &str) { sqlx::query(&format!("SELECT id FROM {schema}.users")).execute(p).await; }
async fn helped(p: &PgPool) { sqlx::query(&format!("SELECT id FROM {}.users", quote("auth"))).execute(p).await; }
async fn changed(p: &PgPool) {
    let mut schema = "auth";
    if old() { schema = "public"; }
    sqlx::query(&format!("SELECT id FROM {schema}.users")).execute(p).await;
}
"#;
    assert_eq!(
        tables(src),
        [
            "r auth.users @held",
            "r auth.users @constant",
            "r auth.users @member",
            "r auth.users @summed",
            "r auth.users @handed",
            "?r auth.users @both",
            "?r auth.users @half",
            // Which schema it is nobody says here.
            "?r users @given",
            "?r users @helped",
            "?r users @changed",
        ]
    );
    let migration = (
        "migrations/1.sql",
        "CREATE TABLE public.users (id INTEGER PRIMARY KEY);\n",
    );
    let store = r#"
pub async fn names(pool: &sqlx::PgPool) { let schema = "auth"; sqlx::query(&format!("SELECT id FROM {schema}.users")).execute(pool).await; }
pub async fn tenants(pool: &sqlx::PgPool, tenant: &str) { sqlx::query(&format!("SELECT id FROM {tenant}.users")).execute(pool).await; }
"#;
    assert_eq!(
        used(&[migration, ("src/lib.rs", store)]),
        ["?r public.users src.lib.tenants", "r auth.users src.lib.names"]
    );
    // An attached database has the tables of another file.
    let migration = ("migrations/1.sql", "CREATE TABLE books (id INTEGER PRIMARY KEY);\n");
    let store = r#"
pub fn copy(conn: &rusqlite::Connection, old: &str) { conn.execute(&format!("INSERT INTO books SELECT * FROM {old}.books"), []); }
"#;
    assert_eq!(
        used(&[migration, ("src/lib.rs", store)]),
        ["?r books src.lib.copy", "w books src.lib.copy"]
    );
}

#[test]
fn the_function_that_makes_a_query_is_the_one_that_is_called() {
    // The free function is imported, and the method is another one.
    let src = r#"
mod sql;
use crate::sql::select;
pub struct Shelf;
impl Shelf { pub fn select(&self) -> &str { "SELECT id FROM books" } }
pub fn a(db: &Db) { db.query_all(select()); }
pub fn b(db: &Db, shelf: &Shelf) { db.query_all(shelf.select()); }
pub struct Db;
"#;
    assert_eq!(tables(src), ["?r books @b"]);
    // A function of the tests, which the program does not see.
    let src = r#"
use crate::sql::*;
pub fn a(db: &Db) { db.query_all(select()); }
#[cfg(test)]
mod tests { fn select() -> &'static str { "SELECT id FROM books" } }
"#;
    assert_eq!(tables(src), [] as [&str; 0]);
    // The method is in another file, the free function in this one.
    let src = r#"
use crate::store::Store;
fn all() -> &'static str { "SELECT id FROM books" }
impl Store {
    fn a(&self, db: &Db) { db.query_all(self.all()); }
    fn b(&self, db: &Db) { db.query_all(all()); }
}
mod inner {
    fn c(db: &Db) { db.query_all(all()); }
    fn d(db: &Db) { use super::all; db.query_all(all()); }
}
mod tests {
    use super::*;
    fn e(db: &Db) { db.query_all(all()); }
}
"#;
    assert_eq!(tables(src), ["?r books @b", "?r books @d", "?r books @e"]);
    // Two of one name, of which one is compiled.
    let src = r#"
#[cfg(unix)]
fn all() -> &'static str { "SELECT id FROM books" }
#[cfg(windows)]
fn all() -> &'static str { "SELECT id FROM loans" }
fn a(db: &Db) { db.query_all(all()); }
"#;
    assert_eq!(tables(src), [] as [&str; 0]);
}

#[test]
fn a_helper_that_makes_another_name() {
    let src = r#"
fn history(name: &str) -> String { format!("{name}_history") }
fn old(name: &str) -> String { format!("old_{}", name) }
fn table(name: &str) -> String { format!("shop.{name}") }
fn tenant(schema: &str, name: &str) -> String { format!("\"{schema}\".\"{name}\"") }
fn prefixed(prefix: &str, name: &str) -> String { format!("{prefix}_{name}") }
fn members() -> &'static str { "members" }

struct Store { schema: String }
impl Store {
    fn archive(&self, name: &str) -> String { format!("{name}_archive") }
    fn full(&self, name: &str) -> String { format!("{}.{name}", self.schema) }
    fn a(&self, db: &Db) { db.execute(&format!("DELETE FROM {}", self.archive("books"))); }
    fn b(&self, db: &Db) { db.execute(&format!("DELETE FROM {}", self.full("books"))); }
}

fn wipe(db: &Db) { db.execute(&format!("DELETE FROM {}", history("books"))); }
fn drop_old(db: &Db) { db.execute(&format!("DELETE FROM {}", old("books"))); }
fn of_shop(db: &Db) { db.execute(&format!("DELETE FROM {}", table("books"))); }
fn of_tenant(db: &Db, shop: &str) { db.execute(&format!("DELETE FROM {}", tenant(shop, "books"))); }
fn no_name(db: &Db, shop: &str) { db.execute(&format!("DELETE FROM {}", prefixed(shop, "books"))); }
fn no_word(db: &Db) { db.execute(&format!("DELETE FROM {}", members())); }
"#;
    assert_eq!(
        tables(src),
        [
            "?w books_archive @a, counts if described",
            "?w books @b, counts if described",
            "?w books_history @wipe, counts if described",
            "?w old_books @drop_old, counts if described",
            "?w shop.books @of_shop, counts if described",
            "?w books @of_tenant, counts if described",
            "?w members @no_word, counts if described",
        ]
    );
    // Of a helper in another file only the name is known.
    let src = r#"
use crate::names::{history, quote_ident, table_name};
const BOOKS: &str = "books";
fn a(db: &Db) { db.execute(&format!("DELETE FROM {}", history("books"))); }
fn b(db: &Db) { db.execute(&format!("DELETE FROM {}", quote_ident(&table_name("books"))?)); }
fn c(db: &Db) { db.execute(&format!("DELETE FROM {}", crate::names::table("books".into()).await?.to_string())); }
fn d(db: &Db) { db.execute(&format!("DELETE FROM {}", quote_ident(BOOKS))); }
fn e(db: &Db) { db.execute(&format!("DELETE FROM {}", table_name("shop", "books"))); }
"#;
    assert_eq!(
        tables(src),
        [
            "?w books @b, counts if described",
            "?w books @c, counts if described",
            "?w books @d, counts if described",
        ]
    );
}

#[test]
fn a_word_that_is_cut_off_or_looked_up() {
    let src = r#"
fn a(db: &Db, name: &str) { let rest = name.trim_start_matches("books"); db.query_one(&format!("SELECT count(*) FROM {rest}")); }
fn b(db: &Db, name: &str) { db.query_one(&format!("SELECT count(*) FROM {}", name.split("books").last().unwrap())); }
fn c(db: &Db, map: &Map) { db.query_one(&format!("SELECT count(*) FROM {}", map.get("books").unwrap())); }
fn d(db: &Db, map: &Map) { db.query_one(&format!("SELECT count(*) FROM {}", map.get("books").unwrap_or("loans"))); }
fn e(db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", "books".to_uppercase())); }
fn f(db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", "books".to_string())); }
"#;
    assert_eq!(tables(src), ["?r books @f, counts if described"]);
}

#[test]
fn a_field_of_another_struct_or_of_a_test() {
    let src = r#"
pub struct Store { table: String }
pub struct Menu { table: &'static str, kind: &'static str }
const MENU: Menu = Menu { table: "books", kind: "loans" };
impl Store {
    pub fn size(&self, db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", self.table)); }
}
impl Menu {
    pub fn rows(&self, db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", self.table)); }
}
pub fn given(store: &Store, db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", store.table)); }
pub fn menu(menu: &Menu, db: &Db) { db.query_one(&format!("SELECT count(*) FROM {}", menu.table)); }
pub fn changed(menu: &mut Menu, db: &Db) {
    menu.kind = "members";
    db.query_one(&format!("SELECT count(*) FROM {}", menu.kind));
}
#[cfg(test)]
mod tests { #[test] fn t() { super::Store { table: "books".into() }.size(&super::Db); } }
"#;
    assert_eq!(
        tables(src),
        [
            "?r books @rows, counts if described",
            "?r books @menu, counts if described",
        ]
    );
}

/// One struct holds the names of all tables, each with the schema in front.
#[test]
fn table_names_that_a_struct_holds() {
    let src = r#"
use sqlx::PgPool;

pub struct Store { pool: PgPool, schema: String }
struct Tables { books: String, loans: String, old: String, now: String }

impl Tables {
    fn of(s: &Store) -> Self {
        Self { books: s.t("books"), loans: s.t("loans"), old: format!("{}_old", s.t("books")), now: s.t("now_ms()") }
    }
    fn open(s: &Store) -> Result<Tables, Error> { Ok(Self::of(s)) }
    fn names(s: &Store) -> Vec<String> { vec![s.t("books")] }
}

impl Store {
    fn t(&self, table: &str) -> String { format!("\"{}\".{table}", self.schema) }
    async fn list(&self) {
        let t = Tables::of(self);
        sqlx::query(&format!("SELECT id FROM {} WHERE until > {}", t.books, t.now)).fetch_all(&self.pool).await;
    }
    async fn add(&self) {
        let t = Tables::open(self)?;
        sqlx::query(&format!("INSERT INTO {l} (id) VALUES ($1)", l = t.loans)).execute(&self.pool).await;
    }
    // Another name, what is no struct of tables, and a struct of another file.
    async fn old(&self) {
        let t = Tables::of(self);
        sqlx::query(&format!("SELECT id FROM {}", t.old)).fetch_all(&self.pool).await;
    }
    async fn other(&self) {
        let t = Tables::names(self);
        sqlx::query(&format!("SELECT id FROM {}", t.books)).fetch_all(&self.pool).await;
        let t = crate::db::names(self);
        sqlx::query(&format!("SELECT id FROM {}", t.books)).fetch_all(&self.pool).await;
    }
}

async fn clean(pool: &PgPool, t: &Tables) {
    sqlx::query(&format!("DELETE FROM {}", t.loans)).execute(pool).await;
}
"#;
    assert_eq!(
        tables(src),
        [
            "?r books @list, counts if described",
            "?w loans @add, counts if described",
            "?w loans @clean, counts if described",
        ]
    );
}

#[test]
fn sql_that_a_macro_of_the_file_writes() {
    let src = r#"
use rusqlite::Connection;

macro_rules! unpaid {
    () => { "EXISTS (SELECT 1 FROM fines f WHERE f.book_id = books.id)" };
}
macro_rules! held_by {
    ($who:literal, $now:literal) => {
        concat!("EXISTS (SELECT 1 FROM loans WHERE loans.who = ", $who, " AND loans.until > ", $now, ")")
    };
}
macro_rules! one_of {
    (a) => { "SELECT id FROM authors" };
    (b) => { "SELECT id FROM members" };
}
macro_rules! round { () => { concat!("SELECT id FROM authors", round!()) }; }
macro_rules! code { ($c:expr) => { $c.execute("DELETE FROM carts", []) }; }

const STATE: &str = concat!("(CASE WHEN ", unpaid!(), " THEN 'waiting' ELSE books.state END)");

fn list(c: &Connection) { c.execute(&format!("SELECT id, {STATE} FROM books"), []); }
fn lend(c: &Connection) {
    c.execute(concat!("UPDATE books SET state = 'out' WHERE id = ?1 AND NOT ", unpaid!()), []);
}
fn back(c: &Connection) { c.execute(concat!("DELETE FROM books WHERE ", held_by!("?1", "?2"), " AND id = 1"), []); }
fn either(c: &Connection) { c.execute(one_of!(a), []); }
"#;
    let found = tables(src);
    for (function, expected) in [
        ("list", vec!["r books @list", "r fines @list"]),
        ("lend", vec!["r fines @lend", "w books @lend"]),
        ("back", vec!["r loans @back", "w books @back"]),
        ("either", vec![]),
    ] {
        let of = |f: &&String| f.ends_with(&format!("@{function}"));
        let mut found: Vec<&str> = found.iter().filter(of).map(String::as_str).collect();
        found.sort();
        assert_eq!(found, expected, "{function}");
    }
}

#[test]
fn a_query_that_is_put_together_in_steps() {
    let src = r#"
use sqlx::{PgPool, QueryBuilder};
pub async fn a(p: &PgPool) {
    let mut q = QueryBuilder::new("SELECT id FROM ");
    q.push(table("orders"));
    q.build().execute(p).await;
}
pub async fn b(p: &PgPool) {
    let mut q = String::from("SELECT id FROM ");
    q.push_str(&quote_ident("items"));
    q += " WHERE id = 1";
    sqlx::query(&q).execute(p).await;
}
pub async fn c(p: &PgPool) {
    let mut q = QueryBuilder::new("SELECT id FROM ");
    q.push(name());
    q.push(" WHERE id = ").push_bind(table("orders"));
}
pub async fn d(p: &PgPool) { let q = "SELECT id FROM ".to_string() + &table("orders"); sqlx::query(&q).execute(p).await; }
fn table(name: &str) -> String { format!("acme.{name}") }
"#;
    assert_eq!(
        tables(src),
        [
            "?r acme.orders @a, counts if described",
            "?r items @b, counts if described",
            "?r acme.orders @d, counts if described",
        ]
    );
    let migration = ("migrations/1.sql", "CREATE TABLE orders (id INTEGER PRIMARY KEY);\n");
    assert_eq!(
        used(&[migration, ("src/lib.rs", src)]),
        ["?r orders src.lib.a", "?r orders src.lib.d"]
    );
}

#[test]
fn a_part_of_a_query_that_is_replaced() {
    let src = r#"
const AUTH: &str = "auth";
pub fn a(db: &Db, schema: &str) { let sql = "SELECT id FROM {schema}.books".replace("{schema}", schema); db.query_all(&sql); }
pub fn b(db: &Db) { db.query_all(&"SELECT id FROM :schema.books".replace(":schema", AUTH)); }
pub fn c(db: &Db) { db.query_all(&"SELECT id FROM books".replace("books", "loans")); }
pub fn d(db: &Db) { db.query_all(&"SELECT id FROM books_{year}".replace("{year}", year)); }
pub fn e(db: &Db) { db.query_all(&"SELECT id FROM {t} WHERE a = '{a}'".replace("{t}", &table("books")).replace("{a}", a)); }
"#;
    assert_eq!(
        tables(src),
        [
            "?r books @a",
            "?r auth.books @b",
            "?r loans @c",
            "?r books @e, counts if described",
        ]
    );
}

#[test]
fn a_function_that_makes_a_query_inside_another_string() {
    let src = r#"
fn select(table: &str) -> String { format!("SELECT id FROM {table}") }
fn columns(what: &str) -> String { format!("SELECT {what} FROM products") }
struct Store;
impl Store {
    fn of(&self, table: &str) -> String { format!("SELECT id FROM {table}") }
    fn a(&self, db: &Db) { db.query_all(&format!("{} WHERE id = 1", self.of("loans"))); }
}
pub fn b(db: &Db) { db.query_all(&format!("{} WHERE id = 1", select("members"))); }
pub fn c(db: &Db) { db.query_all(&format!("{} WHERE id = 1", columns("id, name"))); }
pub fn d(db: &Db) { db.query_all(&format!("{} WHERE id = 1", selected("members"))); }
"#;
    assert_eq!(
        tables(src),
        [
            "?r loans @a, counts if described",
            "?r members @b, counts if described",
            "?r products @c",
        ]
    );
}

#[test]
fn a_query_inside_the_arguments_of_a_macro() {
    let src = r#"
use rusqlite::Connection;
const COUNT: &str = "SELECT count(*) FROM shelves";
fn a(c: &Connection) { println!("{}", c.query_one("SELECT count(*) FROM books", [], first)); }
fn b(c: &Connection) { let s = format!("{} loans", c.query_one(&format!("SELECT count(*) FROM {}", "loans"), [], first)); }
fn c(c: &Connection) { info!(count = c.query_one(COUNT, [], first), "counted"); }
fn d(store: &clickhouse::Client) { write!(f, "{}", store.query("SELECT count(*) FROM members")); }
fn e(c: &Connection) { println!("DELETE FROM orders {}", explain("DELETE FROM orders")); }
fn f() { quote! { conn.execute("DELETE FROM orders", []) }; }
"#;
    assert_eq!(
        tables(src),
        ["r books @a", "r loans @b", "r shelves @c", "?r members @d",]
    );
}

#[test]
fn tables_of_a_project_with_its_own_layer() {
    let migration = "CREATE TABLE books (id INT);\nCREATE TABLE loans (id INT);\n";
    let store = r#"
use crate::db::Db;

fn add(db: &Db) { db.execute("INSERT INTO books (id) VALUES (?1)"); }
fn draft(db: &Db) { db.execute("INSERT INTO drafts (id) VALUES (?1)"); }
fn clean(db: &Db, schema: &str) { db.execute(&format!("DELETE FROM {schema}.loans")); }
fn empty(db: &Db) { for name in ["books", "drafts"] { db.execute(&format!("DELETE FROM {name}")); } }
fn find(db: &Db) { db.query(&format!("SELECT id FROM {}", table("loans"))); }
fn gone(db: &Db) { db.query(&format!("SELECT id FROM {}", table("visits"))); }
"#;
    let files = [("migrations/001_books.sql", migration), ("src/store.rs", store)];
    assert_eq!(
        used(&files),
        [
            "?r loans src.store.find",
            "?w books src.store.add",
            "?w books src.store.empty",
            // No file describes this one.
            "?w drafts src.store.draft",
            "?w loans src.store.clean",
        ]
    );
    // Two tables of the name: the variable says which, and nobody can tell.
    let archive = ("migrations/002_archive.sql", "CREATE TABLE archive.loans (id INT);\n");
    let clean = "use crate::db::Db;\nfn clean(db: &Db) { db.execute(&format!(\"DELETE FROM {schema}.loans\")); }\n";
    assert_eq!(
        used(&[files[0], archive, ("src/store.rs", clean)]),
        ["?w loans src.store.clean"]
    );
}

#[test]
fn tables_that_a_function_of_the_project_creates() {
    let src = r#"
use crate::db::Db;

fn open(db: &Db) {
    db.execute("CREATE TABLE IF NOT EXISTS books (id INTEGER PRIMARY KEY, title TEXT)");
    explain("CREATE TABLE loans (id INTEGER)");
}
fn find(db: &Db) { db.query_one(&format!("SELECT title FROM {}", table("books"))); }
fn lent(db: &Db) { db.query_one(&format!("SELECT id FROM {}", table("loans"))); }
"#;
    let parsed = parse("src/store.rs", src);
    let made: Vec<(&str, bool)> = parsed
        .schema
        .iter()
        .map(|s| (table_of(&s.op).name.as_str(), s.certain))
        .collect();
    // Nothing says that the function runs it, so the table is never certain.
    assert_eq!(made, [("books", false)]);
    assert_eq!(used(&[("src/store.rs", src)]), ["?r books src.store.find"]);
}

// ---------------------------------------------------------------------------
// Routes of several files together
// ---------------------------------------------------------------------------

const LIBRARY_BOOKS: &str = r#"
use utoipa_axum::{router::OpenApiRouter, routes};

#[utoipa::path(get, path = "", responses((status = 200)))]
pub async fn list() {}

/// With a comment between the attribute and the function.
#[utoipa::path(
    path = "/{id}",
    params(("id" = i64, Path)),
    method(get, delete),
)]
#[tracing::instrument]
pub async fn one() {}

#[utoipa::path(post, path = "/forgotten")]
pub async fn forgotten() {}

pub fn router() -> OpenApiRouter {
    OpenApiRouter::new().routes(routes!(list)).routes(routes!(one).layer(limit()))
}
"#;

#[test]
fn routes_of_handlers_in_other_files_than_the_router() {
    let main = r#"
mod api;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

fn app() -> axum::Router {
    let (router, docs) = OpenApiRouter::with_openapi(Docs::openapi())
        .nest("/api", api::router())
        .split_for_parts();
    axum::Router::new().nest("/library", router)
}
"#;
    let api = r#"
mod books;
mod members;
use utoipa_axum::router::OpenApiRouter;

pub fn router() -> OpenApiRouter {
    OpenApiRouter::new().nest("/books", books::router()).merge(members::router())
}
"#;
    // The handlers are in a module of their own, and the path is cut in two.
    let members = r#"
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn router() -> OpenApiRouter {
    OpenApiRouter::new().routes(routes!(handlers::show, handlers::remove))
}

mod handlers {
    #[utoipa::path(get, context_path = "/members", path = "/{id}")]
    pub async fn show() {}
    #[utoipa::path(path = "/{id}", context_path = "/members", delete)]
    pub async fn remove() {}
}
"#;
    assert_eq!(
        served(&[
            ("src/main.rs", main),
            ("src/api/mod.rs", api),
            ("src/api/books.rs", LIBRARY_BOOKS),
            ("src/api/members.rs", members),
        ]),
        [
            "DELETE /library/api/books/{} src.api.books.one",
            "DELETE /library/api/members/{} src.api.members.handlers.remove",
            "GET /library/api/books src.api.books.list",
            "GET /library/api/books/{} src.api.books.one",
            "GET /library/api/members/{} src.api.members.handlers.show",
        ]
    );
}

#[test]
fn a_documented_handler_that_no_router_names() {
    // axum alone: the route is the one of the router, whatever the documentation says.
    let axum = r#"
use axum::{routing::get, Router};
#[utoipa::path(get, path = "/cars")]
async fn cars() {}
#[utoipa::path(get, path = "/old")]
async fn old() {}
fn app() -> Router { Router::new().route("/api/cars", get(cars)) }
"#;
    assert_eq!(served(&[("src/main.rs", axum)]), ["GET /api/cars src.main.cars"]);

    // A route that says nothing about the documented handlers, whose router is
    // made in a way that cannot be read.
    let hidden = r#"
use axum::{routing::get, Router};
async fn health() {}
#[utoipa::path(get, path = "/cars")]
async fn cars() {}
fn app() -> Router { register!(Router::new().route("/health", get(health)), cars) }
"#;
    let only = "use axum::{routing::get, Router};\nasync fn health() {}\nfn app() -> Router { Router::new().route(\"/health\", get(health)) }\n";
    assert_eq!(
        served(&[("src/main.rs", only), ("src/cars.rs", hidden)]),
        ["?GET /cars src.cars.cars", "GET /health src.main.health"]
    );

    // Two functions of the name, so the router cannot be followed to one.
    let handler = "#[utoipa::path(get, path = \"/cars\")]\npub async fn cars() {}\n";
    let router = r#"
use utoipa_axum::{router::OpenApiRouter, routes};
use garage::prelude::*;
fn app() -> OpenApiRouter { OpenApiRouter::new().nest("/api", OpenApiRouter::new().routes(routes!(cars))) }
"#;
    let files = [
        ("src/a.rs", handler),
        ("src/b/c.rs", handler),
        ("src/web/app.rs", router),
    ];
    assert_eq!(served(&files), ["?GET /cars src.a.cars", "?GET /cars src.b.c.cars"]);

    // No router at all is seen.
    assert_eq!(served(&files[..1]), ["?GET /cars src.a.cars"]);
}

#[test]
fn a_router_that_is_handed_on() {
    let version = |handler: &str| {
        format!(
            "use utoipa_axum::{{router::OpenApiRouter, routes}};\n\
             #[utoipa::path(get, path = \"/{handler}\")]\nasync fn {handler}() {{}}\n\
             pub fn router() -> OpenApiRouter {{ OpenApiRouter::new().routes(routes!({handler})) }}\n"
        )
    };
    let main = "mod api;\nfn main() { let _ = utoipa_axum::router::OpenApiRouter::<()>::new().nest(\"/api\", api::router()); }\n";
    let api = "mod v1;\nmod v2;\npub use v2::router;\n";
    let (v1, v2) = (version("old"), version("new"));
    let of_api = |api: &str| {
        served(&[
            ("src/main.rs", main),
            ("src/api/mod.rs", api),
            ("src/api/v1.rs", &v1),
            ("src/api/v2.rs", &v2),
        ])
    };
    assert_eq!(of_api(api), ["GET /api/new src.api.v2.new", "GET /old src.api.v1.old"]);
    // Which of the two it is, is not said. So neither is certain.
    let either = format!("{api}#[cfg(feature = \"old\")]\npub use v1::router;\n");
    assert_eq!(
        of_api(&either),
        ["?GET /new src.api.v2.new", "?GET /old src.api.v1.old"]
    );

    // Routers of two other crates of the workspace.
    let server = "fn main() { let _ = utoipa_axum::router::OpenApiRouter::<()>::new()\n\
                  .nest(\"/cars\", cars::router()).nest(\"/parts\", parts::router()); }\n";
    let list = version("list");
    assert_eq!(
        served(&[
            ("server/src/main.rs", server),
            ("cars/Cargo.toml", "[package]\nname = \"cars\"\n"),
            ("cars/src/lib.rs", &list),
            ("parts/Cargo.toml", "[package]\nname = \"parts\"\n"),
            ("parts/src/lib.rs", &list),
        ]),
        ["GET /cars/list cars.src.lib.list", "GET /parts/list parts.src.lib.list"]
    );
}

#[test]
fn a_router_that_nobody_asks_for() {
    let main = r#"
use utoipa_axum::{router::OpenApiRouter, routes};

#[utoipa::path(get, path = "/old")]
async fn old() {}
#[utoipa::path(get, path = "/new")]
async fn new() {}

#[allow(dead_code)]
fn routes_before() -> OpenApiRouter { OpenApiRouter::new().routes(routes!(old)) }
fn routes_now() -> OpenApiRouter { OpenApiRouter::new().routes(routes!(new)) }
fn main() { let app = OpenApiRouter::<()>::new().nest("/api", routes_now()); }
"#;
    assert_eq!(
        served(&[("src/main.rs", main)]),
        ["?GET /old src.main.old", "GET /api/new src.main.new"]
    );
    let axum = r#"
use axum::{routing::get, Router};
async fn old() {}
async fn cars() {}
pub fn before() -> Router { Router::new().route("/old", get(old)) }
fn app() -> Router { Router::new().route("/cars", get(cars)) }
fn main() { serve(app()); }
"#;
    assert_eq!(
        served(&[("src/main.rs", axum)]),
        ["?GET /old src.main.old", "GET /cars src.main.cars"]
    );
    // A library has no `main` to follow a router to, and neither has a program of
    // rocket that begins where an attribute says.
    let library = axum.replace("fn main()", "fn start()");
    assert_eq!(
        served(&[("src/lib.rs", &library)]),
        ["GET /cars src.lib.cars", "GET /old src.lib.old"]
    );
    let rocket = r#"
use rocket::{get, routes};
#[get("/cars")]
fn cars() {}
fn parts() -> Vec<rocket::Route> { routes![cars] }
#[launch]
fn rocket() -> _ { rocket::build().mount("/garage", parts()) }
"#;
    assert_eq!(served(&[("src/main.rs", rocket)]), ["GET /garage/cars src.main.cars"]);
}

#[test]
fn handlers_of_rocket_in_another_file_than_the_mount() {
    let main = r#"
mod cars;
#[launch]
fn rocket() -> _ { rocket::build().mount("/garage", routes![cars::list]) }
"#;
    let cars = "use rocket::get;\n#[get(\"/cars\")]\npub fn list() {}\n";
    assert_eq!(
        served(&[("src/main.rs", main), ("src/cars.rs", cars)]),
        ["GET /garage/cars src.cars.list"]
    );
}

// ---------------------------------------------------------------------------
// diesel
// ---------------------------------------------------------------------------

const DIESEL_SCHEMA: &str = r#"
// @generated automatically by Diesel CLI.

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Mood;

    /// Everybody who buys.
    shop.users (id) {
        id -> Int4,
        #[max_length = 255]
        name -> Varchar,
        #[sql_name = "type"]
        type_ -> Nullable<Mood>,
        tags -> Array<Nullable<Text>>,
        total -> Numeric,
    }
}

diesel::table! {
    memberships (user_id, group_id) {
        user_id -> Int4,
        group_id -> Int4,
    }
}

diesel::table! {
    #[sql_name = "order-lines"]
    order_lines {
        id -> Int8,
    }
}

diesel::joinable!(memberships -> users (user_id));
diesel::allow_tables_to_appear_in_same_query!(memberships, users);
"#;

#[test]
fn diesel_tables_with_their_columns() {
    let parsed = parse("src/schema.rs", DIESEL_SCHEMA);
    let sites = &parsed.schema;
    assert_eq!(sites.len(), 4);
    assert!(sites.iter().all(|s| s.source == SchemaSource::Model && s.certain));
    let users = table_of(&sites[0].op);
    assert_eq!(users.name, "shop.users");
    assert_eq!(
        columns(users),
        [
            "id Int4",
            "name Varchar(255)",
            "type Mood null",
            "tags Array<Nullable<Text>>",
            "total Numeric",
        ]
    );
    assert_eq!(users.columns[2].field, "type_");
    assert_eq!(users.columns[2].line, 14);
    assert_eq!(keys(users), ["Primary (id)"]);
    assert_eq!(keys(table_of(&sites[1].op)), ["Primary (user_id,group_id)"]);
    assert_eq!(table_of(&sites[2].op).name, "order-lines");
    let SchemaOp::AddKey { table, key: added } = &sites[3].op else {
        panic!()
    };
    assert_eq!(
        (table.as_str(), key(added).as_str()),
        ("memberships", "Foreign (user_id) -> shop.users ()")
    );
    assert_eq!(sites.iter().map(|s| s.seq).collect::<Vec<_>>(), [0, 1, 2, 3]);
}

#[test]
fn a_table_macro_of_somebody_else_is_no_table() {
    let src = r#"
fn f() {
    table!(["a", "b"], ["c", "d"]);
    table! { a => b }
    joinable!(a -> b (c));
}
"#;
    assert_eq!(parse("src/schema.rs", src).schema, vec![]);
    // The shape of diesel's, in a file that does not say so.
    let src = "table! {\n    users (id) {\n        id -> Integer,\n    }\n}\n";
    let parsed = parse("src/schema.rs", src);
    assert_eq!(parsed.schema.len(), 1);
    assert!(!parsed.schema[0].certain);
}

/// The statements about the schema as `create shelves`, with a `?` in front when
/// nobody can say whether they run.
fn statements(path: &str, src: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let rows = parsed.schema.iter().map(|site| {
        let guess = if site.certain { "" } else { "?" };
        match &site.op {
            SchemaOp::CreateTable(table) => format!("{guess}create {}", table.name),
            SchemaOp::DropTable { table } => format!("{guess}drop {table}"),
            SchemaOp::DropColumn { table, column } => format!("{guess}drop {table}.{column}"),
            other => format!("{guess}{other:?}"),
        }
    });
    rows.collect()
}

#[test]
fn a_function_that_drops_a_table_need_not_run() {
    let src = r#"
use rusqlite::Connection;
pub fn setup(conn: &Connection) {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS shelves (id INTEGER PRIMARY KEY, label TEXT);").unwrap();
}
pub fn reset(conn: &Connection) {
    conn.execute_batch("DROP TABLE shelves;").unwrap();
    conn.execute_batch("ALTER TABLE boxes DROP COLUMN label").unwrap();
}
"#;
    let found = statements("src/store.rs", src);
    assert_eq!(found, ["create shelves", "?drop shelves", "?drop boxes.label"]);
    // Of a migration it is known that all of it runs.
    let step = src.replace("fn reset", "fn migrate_to_2");
    assert_eq!(
        statements("src/store.rs", &step)[1..],
        ["drop shelves", "drop boxes.label"]
    );
    assert_eq!(statements("src/migrations/m2.rs", src)[1], "drop shelves");
    let list = r#"
use rusqlite::Connection;
const MIGRATIONS: &[&str] = &["CREATE TABLE shelves (id INTEGER)", "DROP TABLE shelves"];
"#;
    assert_eq!(statements("src/store.rs", list), ["create shelves", "drop shelves"]);
}

#[test]
fn diesel_models_and_queries() {
    let src = r#"
use diesel::prelude::*;
use crate::schema::{self, posts, type_};
use crate::schema::users::dsl::*;

#[derive(Queryable, Selectable)]
#[diesel(table_name = posts)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct Post { id: i32 }

#[derive(Insertable)]
#[diesel(table_name = crate::schema::users)]
struct NewUser<'a> { name: &'a str }

#[derive(Identifiable)]
struct OrderLine { id: i32 }

#[derive(Queryable)]
struct Row { id: i32 }

fn list(c: &mut PgConnection) { users.filter(name.eq("x")).load::<User>(c); }
fn add(c: &mut PgConnection) { diesel::insert_into(posts::table).values(&new).execute(c); }
fn change(c: &mut PgConnection) {
    diesel::update(posts::table.filter(posts::user_id.eq_any(users.select(id)))).set(x).execute(c);
}
fn remove(c: &mut PgConnection) { diesel::delete(users.find(1)).execute(c); }
fn both(c: &mut PgConnection) { schema::users::table.inner_join(posts::table).load(c); }
fn keyword(c: &mut PgConnection) { type_::table.load(c); }
fn text(c: &mut PgConnection) { diesel::sql_query("SELECT * FROM audits").load(c); }
fn shadow(users: Vec<u8>) { users.filter(1); }
"#;
    assert_eq!(
        tables(src),
        [
            "r users @list",
            "w posts @add",
            "w posts @change",
            "r users @change",
            "w users @remove",
            "r users @both",
            "r posts @both",
            "?r type_ @keyword",
            "r audits @text",
        ]
    );
    let models = facts_of(&parse("src/store.rs", src), &[fact::TABLE_MODEL]);
    assert_eq!(models, ["posts @Post", "users @NewUser", "?order_lines @OrderLine"]);
}

// ---------------------------------------------------------------------------
// sea-orm
// ---------------------------------------------------------------------------

const CAKE: &str = r#"
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "cakes")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    #[sea_orm(column_name = "label", unique)]
    pub name: String,
    #[sea_orm(column_type = "Text", nullable)]
    pub note: Option<String>,
    pub bakery_id: Option<i32>,
    #[sea_orm(ignore)]
    pub cached: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::fruit::Entity")]
    Fruit,
    #[sea_orm(
        belongs_to = "super::bakery::Entity",
        from = "Column::BakeryId",
        to = "super::bakery::Column::Id",
        on_delete = "SetNull"
    )]
    Bakery,
}

impl Entity {
    pub async fn all(db: &DbConn) { Entity::find().all(db).await; }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn clear(db: &DbConn) { Entity::delete_many().exec(db).await; }
}
"#;

#[test]
fn a_sea_orm_entity_with_columns_and_relations() {
    let parsed = parse("src/entity/cake.rs", CAKE);
    assert_eq!(parsed.schema.len(), 2);
    let table = table_of(&parsed.schema[0].op);
    assert_eq!(
        (table.name.as_str(), table.type_name.as_str()),
        ("cakes", "cake::Model")
    );
    // A name made from the field is not written anywhere, so it is marked.
    assert_eq!(
        columns(table),
        ["?id i32 auto", "label String", "?note Text null", "?bakery_id i32 null"]
    );
    assert_eq!(keys(table), ["Primary (id)", "Unique (label)"]);
    let SchemaOp::AddKey { table, key: added } = &parsed.schema[1].op else {
        panic!()
    };
    assert_eq!(table, "cakes");
    assert_eq!(key(added), "Foreign (bakery_id) -> bakery::Model (id) set null");
    assert!(added.to.as_ref().unwrap().by_type);

    assert_eq!(facts_of(&parsed, &[fact::TABLE_MODEL]), ["cakes @Model"]);
    assert_eq!(facts_of(&parsed, &[fact::DB_READ]), ["cakes @all"]);
    let clear = parsed.facts.iter().find(|f| f.kind == fact::DB_WRITE).unwrap();
    assert_eq!(clear.key, "cakes");
    assert!(parsed.symbols.iter().any(|s| s.id == clear.symbol_id && s.is_test));
}

#[test]
fn sea_orm_queries_name_the_model_of_another_file() {
    let src = r#"
use sea_orm::{ActiveModelTrait, EntityTrait, Set};
use entity::{bakery, cake, fruit::Entity as Fruit, prelude::CakeFilling};

async fn list(db: &DbConn) { cake::Entity::find().find_also_related(Fruit).all(db).await; }
async fn add(db: &DbConn) {
    let cake = cake::ActiveModel { name: Set("x".into()), ..Default::default() };
    cake.insert(db).await;
    bakery::ActiveModel { ..Default::default() }.save(db).await;
}
async fn change(db: &DbConn, found: bakery::Model) {
    let mut bakery: bakery::ActiveModel = found.into();
    bakery.update(db).await;
}
async fn remove(db: &DbConn) { Fruit::delete_by_id(1).exec(db).await; }
async fn guess(db: &DbConn) { CakeFilling::find().all(db).await; }
async fn none(list: &mut Vec<u8>) { list.insert(0, 1); Set::insert(1); map.delete(1); }
"#;
    assert_eq!(
        tables(src),
        [
            "r cake::Model @list",
            "r fruit::Model @list",
            "w cake::Model @add",
            "w bakery::Model @add",
            "w bakery::Model @change",
            "w fruit::Model @remove",
            "?r cake_filling::Model @guess",
        ]
    );
}

#[test]
fn sea_orm_migrations_go_up() {
    let src = r#"
use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(CakeFilling::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(CakeFilling::Id).integer().not_null().auto_increment().primary_key())
                    .col(ColumnDef::new(CakeFilling::DisplayName).string_len(64).not_null().unique_key())
                    .col(ColumnDef::new(CakeFilling::MadeAt).timestamp().default(Expr::current_timestamp()))
                    .col(string_null(CakeFilling::Note))
                    .col(ColumnDef::new(Alias::new("cake_id")).integer().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_cake")
                            .from(CakeFilling::Table, Alias::new("cake_id"))
                            .to(Cake::Table, Cake::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(Index::create().name("by_name").table(CakeFilling::Table).col(CakeFilling::DisplayName).to_owned())
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(Cake::Table)
                    .add_column(ColumnDef::new(Alias::new("price")).decimal().null())
                    .drop_column(Cake::Old)
                    .rename_column(Alias::new("a"), Alias::new("b"))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.drop_table(Table::drop().table(CakeFilling::Table).to_owned()).await
    }
}

#[derive(DeriveIden)]
enum CakeFilling {
    Table,
    Id,
    #[sea_orm(iden = "label")]
    DisplayName,
    MadeAt,
    Note,
}

#[derive(Iden)]
#[iden = "cakes"]
enum Cake { Table, Id, Old }
"#;
    let parsed = parse("migration/src/m1.rs", src);
    let sites = &parsed.schema;
    assert!(sites.iter().all(|s| s.source == SchemaSource::Migration && s.certain));
    let table = table_of(&sites[0].op);
    assert_eq!((table.name.as_str(), table.if_missing), ("cake_filling", true));
    assert_eq!(
        columns(table),
        [
            "id integer auto",
            "label string_len(64)",
            "made_at timestamp null = Expr::current_timestamp()",
            "note string null",
            "cake_id integer",
        ]
    );
    assert_eq!(
        keys(table),
        [
            "Primary (id)",
            "Unique (label)",
            "Foreign (cake_id) -> cakes (id) cascade"
        ]
    );
    let rest: Vec<&SchemaOp> = sites[1..].iter().map(|s| &s.op).collect();
    assert!(
        matches!(rest[0], SchemaOp::AddKey { table, key } if table == "cake_filling" && key.name == "by_name" && key.columns == ["label"] && key.kind == KeyKind::Index)
    );
    assert!(
        matches!(rest[1], SchemaOp::AddColumn { table, column } if table == "cakes" && column.name == "price" && column.nullable == Some(true))
    );
    assert!(matches!(rest[2], SchemaOp::DropColumn { table, column } if table == "cakes" && column == "old"));
    assert!(matches!(rest[3], SchemaOp::RenameColumn { column, to, .. } if column == "a" && to == "b"));
    assert_eq!(rest.len(), 4);
    let owner = parsed.symbols.iter().find(|s| s.id == sites[0].symbol_id).unwrap();
    assert_eq!(owner.name, "up");
}

#[test]
fn sea_orm_custom_types_and_index_types() {
    let src = r#"
use sea_orm_migration::{prelude::*, schema::*};

pub struct Migration;

impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Items::Table)
                    .col(ColumnDef::new(Items::Id).integer().not_null().primary_key())
                    .col(ColumnDef::new(Items::Embedding).custom(Alias::new("vector(3)")).not_null())
                    .col(custom(Items::Half, Alias::new("halfvec(8)")))
                    .col(ColumnDef::new(Items::Other).custom(Items::Table))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ix_embedding")
                    .table(Items::Table)
                    .col(Items::Embedding)
                    .index_type(IndexType::Custom(SeaRc::new(Alias::new("hnsw"))))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(Index::create().name("ix_id").table(Items::Table).col(Items::Id).index_type(IndexType::Hash).to_owned())
            .await?;
        manager
            .create_index(Index::create().name("ix_text").table(Items::Table).col(Items::Other).full_text().to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum Items { Table, Id, Embedding, Half, Other }
"#;
    let parsed = parse("migration/src/m2.rs", src);
    let sites = &parsed.schema;
    let table = table_of(&sites[0].op);
    assert_eq!(
        columns(table),
        [
            "id integer",
            "embedding vector(3)",
            "half halfvec(8)",
            "other custom(Items::Table) null",
        ]
    );
    let methods: Vec<(String, String)> = sites[1..]
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::AddKey { key, .. } => Some((key.name.clone(), key.method.clone())),
            _ => None,
        })
        .collect();
    let expected = [("ix_embedding", "hnsw"), ("ix_id", "hash"), ("ix_text", "")];
    assert_eq!(methods, expected.map(|(n, m)| (n.to_string(), m.to_string())));
}

/// sea-query's own `.vector(Some(1536))` is pgvector's `vector(1536)`, and
/// `CREATE EXTENSION` run on the connection installs it.
#[test]
fn sea_orm_vector_columns_and_extensions() {
    let src = r#"
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("CREATE EXTENSION IF NOT EXISTS vector").await?;
        manager
            .create_table(
                Table::create()
                    .table(Items::Table)
                    .col(ColumnDef::new(Items::Id).integer().not_null().primary_key())
                    .col(ColumnDef::new(Items::Embedding).vector(Some(1536)).not_null())
                    .col(ColumnDef::new(Items::Loose).vector(None))
                    .col(ColumnDef::new(Items::Sized).vector(Some(SIZE)))
                    .to_owned(),
            )
            .await
    }
}

#[derive(DeriveIden)]
enum Items { Table, Id, Embedding, Loose, Sized }
"#;
    let parsed = parse("migration/src/m3.rs", src);
    let sites = &parsed.schema;
    let extension = SchemaOp::CreateExtension {
        name: "vector".to_string(),
        schema: String::new(),
    };
    assert_eq!(sites[0].op, extension);
    assert!(sites[0].certain);
    assert_eq!(
        columns(table_of(&sites[1].op)),
        [
            "id integer",
            "embedding vector(1536)",
            "loose vector null",
            "sized vector(Some(SIZE)) null"
        ]
    );
}

#[test]
fn names_of_another_file_are_guesses_in_a_migration() {
    let src = r#"
use sea_orm_migration::prelude::*;
use super::m1::Order;
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.alter_table(Table::alter().table(Order::Table).drop_column(Order::OldTotal).to_owned()).await
    }
}
"#;
    let parsed = parse("migration/src/m2.rs", src);
    assert_eq!(parsed.schema.len(), 1);
    assert!(!parsed.schema[0].certain);
    assert!(
        matches!(&parsed.schema[0].op, SchemaOp::DropColumn { table, column } if table == "order" && column == "old_total")
    );
}

#[test]
fn rows_and_builders_of_others_are_no_schema() {
    let src = r#"
use sqlx::FromRow;
#[derive(Debug, sqlx::FromRow)]
struct Order { id: i64 }
fn f() {
    let t = Table::create().table("orders").col("x");
    let i = Index::create();
}
"#;
    let parsed = parse("src/rows.rs", src);
    assert_eq!(parsed.schema, vec![]);
    assert_eq!(facts_of(&parsed, &[fact::TABLE_MODEL]), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// HTTP calls and queues
// ---------------------------------------------------------------------------

#[test]
fn http_calls() {
    let src = r#"
use reqwest::{Client, Method};
const BASE: &str = "https://shop.example";
struct Api { inner: Client, base_url: String }
impl Api {
    async fn list(&self) { self.inner.get("https://shop.example/orders").send().await; }
    async fn find(&self, id: u32) { self.inner.get(format!("{}/orders/{id}", self.base_url)).send().await; }
    async fn create(&self) {
        let url = format!("{BASE}/orders");
        self.inner.post(&url).json(&order).send().await;
    }
    async fn change(&self) { self.inner.request(Method::PATCH, "/orders/1").send().await; }
    async fn joined(&self) { self.inner.delete(self.base_url.join("orders/1")?).send().await; }
    async fn helped(&self) { self.inner.put(self.url(&format!("/orders/{id}"))).send().await; }
    async fn parsed(&self) { self.inner.get(Url::parse("https://shop.example/parsed")?).send().await; }
    async fn unknown(&self, url: &str) { self.inner.get(url).send().await; self.inner.get(make(url)).send().await; }
}
async fn free() { reqwest::get("https://shop.example/health").await; }
fn blocking() { ureq::post("https://shop.example/a").send_json(1); ureq::request("PUT", "https://shop.example/b").call(); }
fn other(headers: &HeaderMap, map: &HashMap<String, u8>) { headers.get("/orders"); map.get("https://shop.example/key"); }
"#;
    assert_eq!(
        calls(src),
        [
            "GET https://shop.example/orders @list",
            "?GET ${self.base_url}/orders/${id} @find",
            "?POST https://shop.example/orders @create",
            "PATCH /orders/1 @change",
            "?DELETE ${self.base_url}/orders/1 @joined",
            "?PUT ${self.url}/orders/${id} @helped",
            "GET https://shop.example/parsed @parsed",
            "GET https://shop.example/health @free",
            "POST https://shop.example/a @blocking",
            "PUT https://shop.example/b @blocking",
        ]
    );
}

#[test]
fn requests_that_are_built() {
    let src = r#"
use hyper::{Body, Method, Request};
fn a() { Request::builder().method(Method::POST).uri("/orders").body(Body::empty()); }
fn b() { Request::builder().uri(format!("http://{addr}/orders")).method("PUT").body(()); }
fn c() { http::Request::get("https://shop.example/x").body(()); }
fn d(uri: Uri) { Request::builder().uri(uri).body(()); }
fn e() { use http::Request as Built; Built::builder().uri("/renamed").body(()); }
"#;
    assert_eq!(
        calls(src),
        [
            "POST /orders @a",
            "?PUT http://${addr}/orders @b",
            "GET https://shop.example/x @c",
            "GET /renamed @e",
        ]
    );
}

#[test]
fn the_same_words_without_a_client_are_no_calls() {
    let src = r#"
use crate::cache::Client;
fn f(client: &Client) {
    client.get("/orders").send();
    Request::builder().uri("/orders").body(());
}
"#;
    assert_eq!(calls(src), [] as [&str; 0]);
}

#[test]
fn queues_of_three_brokers() {
    let src = r#"
use rdkafka::{consumer::StreamConsumer, producer::FutureRecord};
const CREATED: &str = "order.created";
struct Topics;
impl Topics { const PAID: &'static str = "order.paid"; }
async fn send(p: &Producer) {
    p.send(FutureRecord::to(CREATED).key("1").payload("x"), 0).await;
    p.send(FutureRecord::<str, str>::to(Topics::PAID), 0).await;
    p.send(FutureRecord::to(&config.topic), 0).await;
}
fn listen(c: &StreamConsumer) { c.subscribe(&["order.created", "order.paid"]).unwrap(); c.subscribe(&topics); }
"#;
    assert_eq!(
        queues(src),
        [
            "topic order.created @send",
            "topic order.paid @send",
            "< topic order.created @listen",
            "< topic order.paid @listen",
        ]
    );
    let src = r#"
use lapin::{options::*, Connection};
async fn send(channel: &Channel) {
    channel.basic_publish("", "orders", BasicPublishOptions::default(), b"x", props).await;
    channel.basic_publish("events".into(), "order.paid".into(), opts, b"x", props).await;
}
async fn listen(channel: &Channel) { channel.basic_consume("orders", "me", opts, args).await; }
"#;
    assert_eq!(
        queues(src),
        ["queue orders @send", "exchange events @send", "< queue orders @listen"]
    );
    let src = r#"
async fn send(client: async_nats::Client) {
    client.publish("orders.new", "x".into()).await;
    client.publish(format!("orders.{id}.paid"), "x".into()).await;
    let mut s = client.subscribe("orders.*").await;
}
"#;
    assert_eq!(
        queues(src),
        [
            "topic orders.new @send",
            "?topic orders.${id}.paid @send",
            "< topic orders.* @send"
        ]
    );
}

#[test]
fn the_same_words_without_a_broker_are_no_queues() {
    let src = r#"
fn f(bus: &Bus) {
    bus.publish("orders.new", 1);
    bus.subscribe("orders.new");
    bus.subscribe(&["a", "b"]);
    channel.basic_consume("orders", "me", 1, 2);
    FutureRecord::to("orders");
}
"#;
    assert_eq!(queues(src), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// Files that are not well
// ---------------------------------------------------------------------------

#[test]
fn a_broken_file_gives_what_can_be_read() {
    let src = r#"
use axum::{routing::get, Router};
fn app() -> Router { Router::new().route("/a", get(a)).route("/b", get( }
fn other( { let x = ; }
"#;
    parse("src/web.rs", src);
    for text in [
        "use axum::",
        "use sqlx::{{{{",
        "diesel::table! {",
        "sqlx::query!(",
        "use sea_orm::*; #[sea_orm(",
    ] {
        parse("src/web.rs", text);
    }
}

#[test]
fn deep_and_long_files_are_read_without_recursion() {
    let routes_of = |src: &str| {
        parse("src/web.rs", src)
            .facts
            .iter()
            .filter(|f| f.kind == fact::API_EXPOSE)
            .count()
    };
    // One expression.
    let mut src = String::from("use axum::{routing::get, Router};\nfn app() -> Router {\n    Router::new()\n");
    for i in 0..1_000 {
        src.push_str(&format!("        .route(\"/r{i}\", get(h{i}))\n"));
    }
    src.push_str("}\n");
    assert_eq!(routes_of(&src), 1_000);
    // One variable.
    let mut src =
        String::from("use axum::{routing::get, Router};\nfn app() -> Router {\n    let app = Router::new();\n");
    for i in 0..5_000 {
        src.push_str(&format!("    let app = app.route(\"/r{i}\", get(h{i}));\n"));
    }
    src.push_str("    Router::new().nest(\"/api\", app)\n}\n");
    assert_eq!(routes_of(&src), 5_000);

    let deep = 5_000;
    for (open, close) in [
        ("(", ")"),
        ("&", ""),
        ("if x { ", " }"),
        ("\"a\" + (", ")"),
        ("f(", ")"),
        ("r.nest(\"/a\", ", ")"),
    ] {
        let src = format!(
            "use axum::Router;\nuse sqlx::PgPool;\nfn f() -> Router {{ let a = {}x{}; a }}\n",
            open.repeat(deep),
            close.repeat(deep)
        );
        parse("src/web.rs", &src);
    }
    let src = format!(
        "use sea_orm_migration::prelude::*;\nfn up() {{ Table::drop().table({}Order::Table{}); }}\n",
        "(".repeat(deep),
        ", Order::Table)".repeat(deep)
    );
    assert_eq!(parse("src/m1.rs", &src).schema, vec![]);
    // Names that double a text at every step.
    let mut src = String::from("use sqlx::PgPool;\nconst A0: &str = \"SELECT * FROM orders \";\n");
    for i in 1..60 {
        src.push_str(&format!("const A{i}: &str = concat!(A{0}, A{0}, A{0});\n", i - 1));
    }
    parse("src/store.rs", &src);
    // Routers that double the prefixes at every step.
    let mut src = String::from(
        "use axum::{routing::get, Router};\nfn f() -> Router {\nlet r = Router::new().route(\"/x\", get(x));\n",
    );
    for _ in 0..40 {
        src.push_str("let r = Router::new().nest(\"/a\", r.clone()).nest(\"/b\", r);\n");
    }
    src.push_str("r }\n");
    assert!(routes(&src).len() <= 16);
}
