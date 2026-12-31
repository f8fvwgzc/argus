//! Shared graph model for Argus.
//!
//! This crate is the contract between the other crates: records produced by the
//! indexer, the input and output of the resolver, the node and edge types the
//! store persists, and the usage-log types. It has no database access.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod codex_setup;
pub mod command_line;
pub mod family;
pub mod go;
pub mod inside;
pub mod names;
pub mod outbound;
pub mod process;
pub mod programs;
pub mod request;
pub mod schema;
pub mod secrets;
pub mod terminal;
pub mod words;

// ---------------------------------------------------------------------------
// Ids
// ---------------------------------------------------------------------------

/// Stable id: the same inputs always give the same id, so re-indexing an
/// unchanged file produces identical nodes.
pub fn stable_id(parts: &[&str]) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(&[0]);
    }
    h.finalize().to_hex()[..16].to_string()
}

pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..32].to_string()
}

pub fn file_id(path: &str) -> String {
    stable_id(&["file", path])
}

pub fn symbol_id(path: &str, qualified_name: &str, kind: &str) -> String {
    stable_id(&["symbol", path, qualified_name, kind])
}

pub fn service_id(name: &str) -> String {
    stable_id(&["service", name])
}

pub fn repository_id(path: &str) -> String {
    stable_id(&["repository", path])
}

/// `http_method` is upper-cased and `route` is normalized with [`normalize_route`].
pub fn endpoint_id(http_method: &str, route: &str) -> String {
    stable_id(&["endpoint", &http_method.to_uppercase(), &normalize_route(route)])
}

/// The endpoint of one project (its folder) or service, where several of the
/// repository answer the same method and route: those are several endpoints.
pub fn endpoint_id_in(project: &str, http_method: &str, route: &str) -> String {
    stable_id(&[
        "endpoint",
        project,
        &http_method.to_uppercase(),
        &normalize_route(route),
    ])
}

/// A table that only code names: no migration, snapshot or model class says what
/// it has, so nothing tells whose it is.
pub fn table_id(name: &str) -> String {
    stable_id(&["table", &id_name(name)])
}

/// A table of one database ([`schema::Database::id`]). Two databases of a
/// repository can each have an `orders`, and those are two tables.
pub fn table_id_in(database: &str, name: &str) -> String {
    stable_id(&["table", database, &id_name(name)])
}

/// A table name in an id: without case, but a label or relationship type of a
/// graph database keeps it ([`schema::compared`]).
fn id_name(name: &str) -> String {
    match schema::is_graph_name(name) {
        true => schema::compared(name),
        false => name.to_lowercase(),
    }
}

pub fn queue_id(name: &str) -> String {
    stable_id(&["queue", name])
}

/// Id of the placeholder node that stands for "a symbol called `name`, target unknown".
pub fn unresolved_id(name: &str) -> String {
    format!("unresolved:{name}")
}

/// What [`normalize_route`] makes of a part that stands for one segment or more.
pub const REST: &str = "{...}";

/// Canonical form of an HTTP route or URL path, so that a route declaration and a
/// client call can be compared:
///
/// * scheme and host are dropped (`http://orders-api/orders/1` -> `/orders/{}` only
///   when the segment is a parameter, see below; the literal `1` is kept),
/// * the query string and fragment are dropped,
/// * parameter segments `{id}`, `:id`, `<int:id>`, `[id]` and template holes
///   (`${...}`, `{}` , `%s`) become `{}`,
/// * the rest of a path, one segment or more (`[...path]`, `*`, `*path`, `{*path}`,
///   `{path...}`), becomes [`REST`],
/// * a trailing slash is dropped and a leading slash is added.
pub fn normalize_route(route: &str) -> String {
    let mut r = route.trim();
    if let Some(i) = r.find("://") {
        let rest = &r[i + 3..];
        r = match rest.find('/') {
            Some(j) => &rest[j..],
            None => "/",
        };
    }
    // A template hole at the very start stands for a base URL: `${BASE}/orders/1`.
    for open in ["${", "{"] {
        if r.starts_with(open) {
            if let Some(end) = r.find('}') {
                if r[end + 1..].starts_with('/') || r.len() == end + 1 {
                    r = &r[end + 1..];
                }
            }
            break;
        }
    }
    let r = r.split(['?', '#']).next().unwrap_or("");
    let mut out = String::new();
    for seg in r.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        if is_rest(seg) {
            out.push_str(REST);
            continue;
        }
        let is_param = seg.starts_with(':')
            || (seg.starts_with('{') && seg.ends_with('}'))
            || (seg.starts_with('<') && seg.ends_with('>'))
            || (seg.starts_with('[') && seg.ends_with(']'))
            || seg.contains("${")
            || seg == "%s"
            || seg == "%d";
        if is_param {
            out.push_str("{}");
        } else {
            out.push_str(seg);
        }
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// Whether a part of a route stands for all that is left of a path: `[...path]` and
/// `[[...path]]` of Next.js, `*` and `*path` of Express and gin, `{*path}` of axum and
/// ASP.NET, `{path...}` of Go and Ktor.
fn is_rest(part: &str) -> bool {
    if let Some(name) = part.strip_prefix('{').and_then(|part| part.strip_suffix('}')) {
        return name.starts_with('*') || name.ends_with("...");
    }
    let is_name = |name: &str| name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let is_star = part.starts_with('*') && is_name(part.trim_start_matches('*'));
    is_star || (part.trim_start_matches('[').starts_with("...") && part.ends_with(']'))
}

// ---------------------------------------------------------------------------
// Vocabulary
// ---------------------------------------------------------------------------

/// How an edge was established. An inferred edge is never reported as verified,
/// and a guess is never stored as `static`.
pub mod method {
    /// Resolved through the same file, `self`/`this`, an import, or a literal name.
    pub const STATIC: &str = "static";
    /// A guess: a single plausible target found by name only, a request matched to an
    /// endpoint by its path, or a route whose whole path was not read from the source.
    pub const INFERRED: &str = "inferred";
    /// Several candidates or none that can be chosen; stored, never guessed.
    pub const UNRESOLVED: &str = "unresolved";
}

/// Confidence bands. static 0.90 to 0.95, inferred 0.40 to 0.60, unresolved 0.
pub mod confidence {
    pub const SAME_FILE: f64 = 0.95;
    pub const IMPORTED: f64 = 0.90;
    /// A name written as a string literal in the source (route, table, queue).
    pub const LITERAL: f64 = 0.90;
    pub const INFERRED_HIGH: f64 = 0.60;
    pub const INFERRED_BARE: f64 = 0.50;
    pub const INFERRED_RECEIVER: f64 = 0.40;
    pub const UNRESOLVED: f64 = 0.0;
}

/// Symbol kinds.
pub mod kind {
    pub const MODULE: &str = "module";
    pub const CLASS: &str = "class";
    pub const FUNCTION: &str = "function";
    pub const METHOD: &str = "method";
    pub const INTERFACE: &str = "interface";
    pub const TYPE: &str = "type";
    pub const ENUM: &str = "enum";
    /// A value that other files can import (`export const orderSchema = z.object({ ... })`):
    /// a schema, a context, a table of settings, a client.
    pub const CONSTANT: &str = "constant";
    /// A file that is not code (HTML, CSS, Markdown, SQL, configuration), as a whole.
    pub const DOCUMENT: &str = "document";
    /// A part of such a file: a heading, element id, selector, table or key.
    pub const SECTION: &str = "section";
    /// Placeholder target of an unresolved edge.
    pub const UNRESOLVED: &str = "unresolved";
}

pub mod lang {
    pub const PYTHON: &str = "python";
    pub const TYPESCRIPT: &str = "typescript";
    pub const JAVASCRIPT: &str = "javascript";
    // Files with one component each, whose scripts and markup are read as TypeScript.
    pub const VUE: &str = "vue";
    pub const SVELTE: &str = "svelte";
    pub const ASTRO: &str = "astro";
    // Read through a Tree-sitter grammar and a tags query (`argus-index` `generic`).
    pub const BASH: &str = "bash";
    pub const C: &str = "c";
    pub const CLOJURE: &str = "clojure";
    pub const CPP: &str = "cpp";
    pub const CSHARP: &str = "csharp";
    pub const CUDA: &str = "cuda";
    pub const DART: &str = "dart";
    pub const ELIXIR: &str = "elixir";
    pub const ELM: &str = "elm";
    pub const ERLANG: &str = "erlang";
    pub const FSHARP: &str = "fsharp";
    pub const GLEAM: &str = "gleam";
    pub const GO: &str = "go";
    pub const GROOVY: &str = "groovy";
    pub const HASKELL: &str = "haskell";
    pub const JAVA: &str = "java";
    pub const JULIA: &str = "julia";
    pub const KOTLIN: &str = "kotlin";
    pub const LUA: &str = "lua";
    pub const LUAU: &str = "luau";
    pub const NIX: &str = "nix";
    pub const OBJC: &str = "objc";
    pub const OCAML: &str = "ocaml";
    pub const PERL: &str = "perl";
    pub const PHP: &str = "php";
    pub const POWERSHELL: &str = "powershell";
    pub const R: &str = "r";
    pub const RUBY: &str = "ruby";
    pub const RUST: &str = "rust";
    pub const SCALA: &str = "scala";
    pub const SOLIDITY: &str = "solidity";
    pub const SWIFT: &str = "swift";
    pub const ZIG: &str = "zig";

    /// Whether a file has the module system of TypeScript in it.
    pub fn is_script(lang: &str) -> bool {
        matches!(lang, TYPESCRIPT | JAVASCRIPT) || is_component(lang)
    }

    /// Whether each file is one component, with a script and markup.
    pub fn is_component(lang: &str) -> bool {
        matches!(lang, VUE | SVELTE | ASTRO)
    }
}

/// Kinds of [`FactSite`](crate::FactSite).
pub mod fact {
    /// The symbol handles an HTTP route. key = route, detail = HTTP method (upper case, `ANY` if unknown).
    /// In `/v1//orders` of NestJS `v1` is a version, which stands in front of the path that a
    /// module gives to its controllers too.
    pub const API_EXPOSE: &str = "api_expose";
    /// The symbol calls an HTTP endpoint. key = URL or path as written, detail = HTTP method.
    /// With a target a part of the request stands in another file or in a function: target
    /// = the request as [`super::request`] writes it, `${API_BASE}/orders` or
    /// `api.get(/orders)`, and key = what the call alone says of the address, "" for
    /// nothing. detail is "" when nothing in the file says that `send(/orders)` is a
    /// request: it is one when `send` is seen to send what it is given.
    pub const API_CALL: &str = "api_call";
    /// Other files can import a client from this one that sends requests: `export const api
    /// = axios.create({ baseURL: "/api" })`. On the module symbol; key = its name, `useApi()`
    /// for a function that gives one, and after commas the other names that it is exported
    /// by. detail = the address that it puts in front of every other, as
    /// [`super::request`] writes it, "" for none. target = the client of another file that
    /// it is made of, as this one imports it, "" when it is made here. Produces no edge.
    pub const HTTP_CLIENT: &str = "http_client";
    /// Requests are sent to an address that other files take from this one. target = the
    /// address as [`super::request`] writes it. On the module symbol for a constant: key =
    /// its names, with commas between (`API_BASE`, `ROUTES`, whose target is then an
    /// object). On the symbol of a function that only gives an address: key = `()`, and
    /// one fact for each thing that it can give. Produces no edge.
    pub const ADDRESS: &str = "address";
    /// The function sends a request to an address that it is given: `send(path, init)` with
    /// `fetch("/api" + path, init)` in it. It has no [`API_CALL`] for that, because the
    /// request is one of its callers. target = the request as [`super::request`] writes it,
    /// `/api${0}`, or `send(/v1${0},${1})` when the function hands on what it is given.
    /// detail = the HTTP method in the same way, `${1.method=GET}`, "" when it is handed on.
    /// Produces no edge.
    pub const SENDS: &str = "sends";
    /// The symbol puts the routes another symbol registers or returns under a
    /// prefix (`orders.Register(v1.Group("/orders"))`, `.nest("/orders", orders::router())`).
    /// key = the whole prefix known here ("" for none), target = that symbol as written.
    /// detail = "", [`GIVEN`], [`REPLACES`], [`CONTROLLERS`], [`URL_PATTERNS`] or what
    /// begins with [`EXCEPT`].
    pub const API_MOUNT: &str = "api_mount";
    /// Detail of an [`API_MOUNT`]: the target is a function that is given a router
    /// (`add_routes(app)`). The prefix is for what it registers on that one, not for
    /// the routes of a router that it makes itself.
    pub const GIVEN: &str = "given";
    /// Detail of an [`API_MOUNT`]: the prefix takes the place of the one that the
    /// router has itself (`register_blueprint(books, url_prefix="/v2")`).
    pub const REPLACES: &str = "replaces";
    /// Detail of an [`API_MOUNT`]: the target is a module of NestJS, and the prefix is
    /// for its own controllers, wherever else the module is put, and not for the
    /// modules that it imports (`RouterModule.register([{ path: "admin", module: AdminModule }])`).
    pub const CONTROLLERS: &str = "controllers";
    /// The begin of the detail of an [`API_MOUNT`] whose prefix is not for all routes of the
    /// target. The whole routes that do not get it stand behind, each with its method or `*`
    /// in front: `except GET /ready * /health`.
    pub const EXCEPT: &str = "except ";
    /// The variable with the routes of a file in Django. Detail of an [`API_MOUNT`] whose
    /// target can be a file: then the prefix is for the routes in this variable of it. A
    /// file that is named by its path has it in the target: `orders.urls:urlpatterns`.
    pub const URL_PATTERNS: &str = "urlpatterns";
    /// Detail of an [`API_EXPOSE`] in Django. The view in target says itself which methods
    /// it answers: a function by its decorators ([`API_ANSWERS`]), a class by its methods.
    pub const OF_VIEW: &str = "of_view";
    /// The same for a view set of the REST framework (`router.register("books", BookViewSet)`),
    /// which answers behind this route too: `GET /books/{pk}`.
    pub const OF_VIEW_SET: &str = "of_view_set";
    /// The same for one method that a view set is told to answer: this, the HTTP method and
    /// the function of the class (`of_action:GET list` of `as_view({"get": "list"})`).
    pub const OF_ACTION: &str = "of_action:";
    /// The function or class is a view of Django and answers this HTTP method (detail) and
    /// others that are said the same way, but no more: `@require_POST`, `http_method_names =
    /// ["get"]`. key = the path behind the route that another file gives to it or to its
    /// class: `/`, and `/{pk}/close` for an `@action(detail=True)` of a view set.
    pub const API_ANSWERS: &str = "api_answers";
    /// The router on which the symbol registers what other facts of the same
    /// lines say, where the file leaves a doubt. key = the variable that holds it,
    /// with a comma before each other name that the file exports it under
    /// (`router,default`), `create()` for one that this function makes,
    /// `add_routes(app)` for one that it is given as a parameter, `Books().router` for
    /// one that a class holds, `BooksModule().controllers` for what a module of NestJS
    /// puts its own controllers into.
    /// `literal` is false when the router serves nothing until somebody puts it into
    /// an application: the route is a guess then as long as nobody is seen to.
    /// detail = the key of the fact that is meant, when the router is put into
    /// several others and the lines have a fact for each.
    /// With a target it says what the router is, for the routes that other files
    /// register on it: detail = the prefix that it has in its file
    /// (`Blueprint(url_prefix="/x")`), target = what other files can mount, written
    /// as a key is: itself, when nothing in its file puts it into another one, or
    /// the one it is put into, `()` when that has no name. An application that
    /// stands alone is not told.
    pub const API_ROUTER: &str = "api_router";
    /// The symbol has its route written above it, and a router that names the symbol
    /// takes it from there (`#[utoipa::path(get, path = "/orders")]` with `routes!(list)`).
    /// key and detail as for [`API_EXPOSE`]. It is a route only when an
    /// [`API_MOUNT`] names the symbol, under the prefix of that. With a target it is
    /// one on a router of the file which the file puts into another one: the same
    /// when an [`API_MOUNT`] of another file names the variable in target.
    pub const API_DOCUMENTED: &str = "api_documented";
    /// The symbol answers requests because of the folder its file is in, when that
    /// folder is in a project of a framework that goes by folders (`app/api/orders/route.ts`
    /// of Next.js exports `GET`). key = how the framework goes by them, one of
    /// [`super::folders`], detail = HTTP method, target = the function as the file
    /// names it when it is imported. Which path that is, and whether there is such a
    /// project, stands in other files ([`WEB_PROJECT`]).
    pub const API_BY_FOLDER: &str = "api_by_folder";
    /// The file says something about the project in its folder. key = the framework
    /// (`next`, `sveltekit`), detail = one of [`super::project`].
    pub const WEB_PROJECT: &str = "web_project";
    /// The symbol registers a pattern for the routes that are made from the names of
    /// a class and its method, and a client can leave out the last parts of it
    /// (`{controller=Home}/{action=Index}`). key = the pattern as a route with what
    /// can be left out (`/Home/Index`): the class and the method last, `{}` for a
    /// part that has no such value. Produces no edge; the resolver gives an endpoint
    /// the short route.
    pub const API_IMPLIED: &str = "api_implied";
    /// The symbol reads a database table. key = table name. When the code names the
    /// model class and not the table (`JpaRepository<Owner, Integer>`,
    /// `db.Find(&users)`), key is empty and target = the class as written.
    /// detail = "", or one of [`super::described`] when it depends on the tables
    /// that all files together describe whether the fact holds.
    pub const DB_READ: &str = "db_read";
    /// The symbol writes a database table. key, detail and target as for [`DB_READ`].
    pub const DB_WRITE: &str = "db_write";
    /// detail of a [`DB_READ`] or [`DB_WRITE`] that rests on a call on an object
    /// (`owners.save(owner)`, `Order.objects.filter(...)`): target = the class of
    /// the object as written, key is empty. Whether that class has a table, or is a
    /// repository of one, stands in its own file. When it has none the call is
    /// about something else, and nothing is counted.
    pub const BY_OBJECT: &str = "by_object";
    /// detail of a [`DB_READ`] or [`DB_WRITE`] of a query that names fields of a
    /// model (`Preload("Author.User")`) is this and the names, with dots between,
    /// where `*` at the end is every field that leads to another table. target =
    /// the class they start at as written, key is empty. When the file does not say
    /// the class, key = the property that holds its rows (`Orders` of
    /// `context.Orders`) and target is empty. A read is one of the table behind each
    /// field and of the table between. A write is one of the table that the last
    /// field is kept in: the one between, or the one that has the key.
    pub const BY_FIELDS: &str = "by_fields:";
    /// detail of a [`DB_READ`] or [`DB_WRITE`] through an imported object, target, where only
    /// the call is written like one of Drizzle (`db.insert(orders).values(...)`): the file
    /// does not import it. It is one when `orders` surely is a table of the file that it is
    /// imported from.
    pub const BY_SHAPE: &str = "by_shape";
    /// detail of a [`DB_READ`] or [`DB_WRITE`] through a client that has a property for
    /// each model of a schema (`db.orderItem.create(...)` for `model OrderItem` of Prisma):
    /// key = the property. `literal` is true when the file shows that it is such a client.
    /// Otherwise target = the name under which the file imports it or its class, when it
    /// does (`db`, `PrismaService`): what that file says of it is a [`MODEL_CLIENT`].
    pub const BY_CLIENT: &str = "by_client";
    /// Other files can import such a client from this one, its class or type, or a
    /// function that gives one: `export const db = new PrismaClient()`, `class PrismaService
    /// extends PrismaClient`. On the module symbol; key = its name, `connect()` for a
    /// function, and after commas the other names that it is exported by. target = the
    /// client of another file that it is made of, as this one imports it (`prisma` for
    /// `prisma.$extends(...)`), "" when it is made here. Produces no edge.
    pub const MODEL_CLIENT: &str = "model_client";
    /// The class is an ORM model of a table. key = table name. Used to turn
    /// `session.query(Task)` into a table edge.
    pub const TABLE_MODEL: &str = "table_model";
    /// The symbol publishes to a queue, exchange or topic. key = name, detail = kind (`queue`, `exchange`, `topic`).
    /// Through an object of another file (`mailQueue.add(...)`) key = "" and target = the
    /// object as this file imports it: it is a message when that file says which queue it
    /// is ([`QUEUE_OBJECT`]).
    pub const QUEUE_PUBLISH: &str = "queue_publish";
    /// Other files can import an object from this one that stands for a queue:
    /// `export const mailQueue = new Queue("mail")` of BullMQ. On the module symbol; key = its
    /// name, and after commas the other names that it is exported by. detail = the queue,
    /// `literal` as for any other name of one. Produces no edge.
    pub const QUEUE_OBJECT: &str = "queue_object";
    /// The symbol consumes from a queue or topic. key = name, detail = kind.
    pub const QUEUE_CONSUME: &str = "queue_consume";
    /// The function is a task that a worker runs, in Python. key = the decorator as
    /// written (`shared_task`, `app.task`), or the name that it is given.
    pub const TASK: &str = "task";
    /// Detail of a [`TASK`] that is sent by a name of its own (`name="orders.close"`) and
    /// not by its path (`shop.tasks.close`).
    pub const HAS_NAME: &str = "has_name";
    /// The function is a fixture of pytest: it makes something for each test that asks for it
    /// by name. key = that name, target = the function in it that it hands out (`make` of
    /// `def make_order(): def make(id): ...; return make`), or "", detail = [`AUTOUSE`] when
    /// it runs without being asked for. Produces no edge.
    pub const FIXTURE: &str = "fixture";
    /// Detail of a [`FIXTURE`] that runs for every test of the class, the file or the folder
    /// that it stands for.
    pub const AUTOUSE: &str = "autouse";
    /// A test asks for a fixture, or a fixture for another one: `def test_close(order)`,
    /// `@pytest.mark.usefixtures("order")`. key = the name. pytest calls the function for it,
    /// so the edge is a call. Nothing says here whether it is one of a library (`tmp_path`).
    pub const ASKS_FIXTURE: &str = "asks_fixture";
    /// The class extends a base. key = base name as written (`Base`, `models.Base`).
    pub const INHERITS: &str = "inherits";
    /// The class implements an interface. key = interface name as written. In TypeScript also a
    /// constant with an object that is written for one (`const stripe: Provider = { charge() {} }`).
    pub const IMPLEMENTS: &str = "implements";
    /// The symbol mentions another symbol without calling it (callback, decorator
    /// argument, type annotation). key = name as written, detail = "" or [`AS_TYPE`].
    pub const REFERENCE: &str = "reference";
    /// Detail of a [`REFERENCE`] to a name that stands where a type is written: that of
    /// a parameter, a result, a field, a variable, or one inside of another type. The
    /// resolver takes the type that the file says it is, and none that only has the
    /// name: `Node`, `Request` and `Event` are of libraries too.
    pub const AS_TYPE: &str = "type";
    /// The detail of a [`REFERENCE`] to a value that is read: `role === Role.Admin`,
    /// `{ ...defaults }`. The file says what it is: it defines the name or imports it.
    pub const AS_VALUE: &str = "value";
    /// The detail of a [`REFERENCE`] to the function that a variable holds which is handed
    /// on: `onClick={clear}` with `const { clear } = useCart()`. key = where the function
    /// stands, as [`TYPED`] says it for a variable that is called.
    pub const AS_HELD: &str = "held";
    /// The detail of a [`REFERENCE`] to what another file exports, where the code has no
    /// name of its own for it: the component of `import("./Checkout.vue")`. key = its name
    /// there (`default`, `actions.create`), target = the file as an import names it.
    pub const AS_EXPORT: &str = "export";
    /// The symbol is its file's default export (TypeScript and JavaScript).
    /// key = symbol name. Used to resolve `import x from "./file"`. detail = [`WHOLE`] or "".
    pub const DEFAULT_EXPORT: &str = "default_export";
    /// The detail of a [`DEFAULT_EXPORT`] that is all that the file hands out, so that the
    /// module itself is that symbol: `module.exports = open` for `const open = require("./open")`.
    pub const WHOLE: &str = "whole";
    /// A comment that says why (`NOTE:`, `WHY:`, `HACK:`, `IMPORTANT:`, `TODO:`,
    /// `FIXME:`) inside the symbol. key = the comment text, at most 200 chars.
    /// Produces no edge; it is indexed for search and shown in evidence packs.
    pub const RATIONALE: &str = "rationale";
    /// What the text of the file says about what the file is for, when its path does
    /// not say it. key = `generated` or `minified`. The fact belongs to the module.
    /// Produces no edge; it orders what is shown.
    pub const ROLE: &str = "role";
    /// The names inside a type that are no symbols: the fields of a class, a struct or an
    /// interface, the members of an enum. The fact belongs to the type. key = the names
    /// in the order of the file, detail = the line of each, both with a space between.
    /// target = in TypeScript those whose written type is a number, a text, a list or the
    /// like, so that nobody can call them.
    /// Produces no edge; a name that no symbol has leads to the type with it.
    pub const MEMBERS: &str = "members";
    /// What a bare name means on one line of the symbol, where that is not simply
    /// the one function or class of the file called like it. key = the name,
    /// detail = one of [`super::bound`], or the id of the symbol that is meant.
    /// Produces no edge; the resolver asks it before it takes a name for a symbol.
    pub const BOUND: &str = "bound";
    /// The type of the value a member is called on, where the source writes it:
    /// `repository` in `repository.save(x)` with a parameter, field or variable
    /// `OwnerRepository repository`. The fact belongs to the calling symbol, on the
    /// line of the call. key = the first name of the receiver as the call has it
    /// (`self.store` and `this.store` are asked for as [`FIELD`] `store` of the
    /// class and need no fact). detail = the type as written, without type
    /// arguments, pointers, `?` and `&` (`OwnerRepository`, `common.Config`), or
    /// `name()` for what that function or method returns (`let s = Store::open(p)?`
    /// gives `Store::open()`), or `{api}` for the object literal that the constant
    /// `api` of the file holds, or `((Shop) _).store` for a field of a type that `target`
    /// says where to find. Noted only when every assignment in reach at that
    /// line says the same type; nothing at all when one does not.
    ///
    /// A hook is noted with the part that it is asked for, which only a store gives
    /// ([`STORE`]): `useCart(.items)` for `useCart((s) => s.items)`, and `useCart(_)` when
    /// that is not plain.
    ///
    /// For a variable that is called itself, key = `add()` and detail = where the
    /// function stands that it holds: `useCart().add` with `const { add } = useCart()`,
    /// `useCart(.add)` for the part of a store, or `=useCart.add` for a function of this
    /// file. In a store, `get()` has `useCart.getState`:
    /// `create((set, get) => ({ reset: () => get().clear() }))`.
    ///
    /// `@order()` is what the fixture `order` gives a test that asks for it ([`FIXTURE`]), and
    /// `@make_order().__call__()` what the function gives that a fixture hands out.
    /// Produces no edge; the resolver follows it to the member that is called.
    pub const TYPED: &str = "typed";
    /// The class, struct or interface has a field of this type. key = field name,
    /// detail = its type, written as for [`TYPED`]. Produces no edge.
    ///
    /// Of a module it is what other files can import and is no symbol: `client` of
    /// `export const client = new ApiClient()`, `default`, or `api.orders` for what
    /// stands in an object literal. detail is then a type, or `{api}Api` for the object
    /// literal at the place `api` and the type written for it, or `=load` for what the
    /// name `load` of that file means. The object that a function hands back has the
    /// place `useCart()`: key = `useCart().add`, detail = `=useCart.add`.
    pub const FIELD: &str = "field";
    /// The function or method returns this type, or what all its `return`s give in
    /// Python, TypeScript and JavaScript. key = the type, written as for
    /// [`TYPED`], without the wrapper the caller takes off at once (`Result`,
    /// `Option`, `Task`, `Promise`, an `error` beside it), which detail names.
    /// Not noted for types no symbol of a repository can have (numbers, text,
    /// lists). Produces no edge.
    pub const RETURNS: &str = "returns";
    /// The function or method is written more than once under its qualified name:
    /// overloads, the `from` of several `impl From<_>`, code for two systems. The
    /// graph keeps one symbol for them, with the lines of the first. key = how
    /// many times, detail = the lines of the others (`24-40 45-50`), in a file with
    /// many of them those of the first. Produces no edge; the resolver does not say
    /// that a call surely runs the lines of the symbol.
    pub const DEFINITIONS: &str = "definitions";
    /// What a name at the top of a Python, TypeScript or JavaScript file stands for, where
    /// no symbol and no import of the file says it, or not all of it. Another file can take
    /// the name from there (`from shop import checkout`). On the module symbol; key = the
    /// name, detail = one of [`super::at_top`]. Produces no edge; the resolver follows the
    /// names with it.
    pub const AT_TOP: &str = "at_top";
    /// The constant holds what a library keeps for a whole app: a store of zustand or
    /// Pinia, a slice or an api of Redux Toolkit, a router of tRPC. key = the library, one
    /// of [`super::store`]. The functions in it are symbols under the name of the constant
    /// (`useCart.addItem`). Produces no edge; the resolver finds none of them by its name
    /// alone, and knows what `useCart.getState()` and `useCart((s) => s.addItem)` give.
    /// Or the function is the component that its file is ([`super::store::COMPONENT`]):
    /// what stands in it is not found by its name alone either.
    pub const STORE: &str = "store";
    /// An app of Vue gives a component a name that all its templates know:
    /// `app.component("BaseButton", BaseButton)`. key = the name with capitals
    /// (`BaseButton` for `base-button`), target = the component as the file calls it, or
    /// with the detail [`AS_EXPORT`] the file that it is loaded from. Produces no edge; the
    /// resolver asks it for a tag that no import explains.
    pub const COMPONENT: &str = "component";
    /// The functions of a file that the code of no other file, or in Rust of no other module,
    /// can call by their names. On the module symbol; key = why, one of [`super::kept`],
    /// target = their qualified names without that of the file, one on a line. Produces no
    /// edge; the resolver takes none of them for a call of which it knows only the name.
    pub const KEPT: &str = "kept";
    /// The crates that a `Cargo.toml` names in its lists of dependencies, those of a
    /// workspace too. On its module symbol; target = their names, one on a line, and
    /// `core = shop-core` for a crate that has another name there. Produces no edge.
    pub const CRATES: &str = "crates";
    /// How code names the files of this repository in an import, as the settings in
    /// a folder say it (`tsconfig.json`, `jsconfig.json`, `package.json`,
    /// `pnpm-workspace.yaml`). key = one of [`super::modules`], detail = what is
    /// written in the import, target = the places it stands for, as they are written
    /// there, one on a line and in the order in which they are tried. Produces no
    /// edge; the resolver finds the file of an import with it.
    pub const MODULES: &str = "modules";
}

/// Why no other code can call a function by its name (see [`fact::KEPT`]).
pub mod kept {
    /// It stands in another function, or in a module of TypeScript or JavaScript that does not
    /// export it, and the file hands it out under its name to nobody (`on_save=on_save`,
    /// `{ onSave }`).
    pub const INSIDE: &str = "inside";
    /// The same, but the function around it returns it. Who calls that can call it like this,
    /// with nothing in front: `const load = makeLoad()`.
    pub const RETURNED: &str = "returned";
    /// A method of Rust without `pub` that is of no trait: for its module and those in it.
    pub const PRIVATE: &str = "private";
}

/// What a name at the top of a file is (see [`fact::AT_TOP`]): `HANDED_OUT` in TypeScript and
/// JavaScript, the others in Python.
pub mod at_top {
    /// The name is the one for other files: target = that of the file itself,
    /// `BaseButton` of `export { BaseButton as Button }` and of `export const Button =
    /// BaseButton`. In the file it can be the name of something else.
    pub const HANDED_OUT: &str = "handed_out";
    /// Another name of something that the file defines or imports: target = that one as
    /// it is written, `Provider` of `Config = Provider`, `tasks.run` of `run = tasks.run`.
    pub const ALSO: &str = "also";
    /// A variable. Told where it hides something else: in the `__init__.py` of a package
    /// a module of that name, elsewhere what a function of the file imports.
    pub const VALUE: &str = "value";
    /// Nothing yet: only a function of an `__init__.py` imports it, for itself.
    pub const INSIDE: &str = "inside";
    /// Bound in more than one way, one of them an import or a definition
    /// (`except ImportError: def load()`).
    pub const SEVERAL: &str = "several";
}

/// The libraries whose stores are read (see [`fact::STORE`]).
pub mod store {
    pub const ZUSTAND: &str = "zustand";
    pub const PINIA: &str = "pinia";
    /// Redux Toolkit: `createSlice` and `createApi`.
    pub const REDUX: &str = "redux";
    pub const TRPC: &str = "trpc";
    /// No library: a file of Vue, Svelte or Astro, whose functions are there for its markup.
    pub const COMPONENT: &str = "component";

    /// Whether a function is a hook, which React asks to be named so: `useCart`.
    pub fn is_hook(name: &str) -> bool {
        name.strip_prefix("use")
            .is_some_and(|rest| rest.starts_with(char::is_uppercase))
    }
}

/// A property of Python and a getter are methods in the graph, but they are read like a
/// field: `cart.total`. No link leads from who reads one, and the signature says that it is
/// one: `@property def total(self) -> int`, `get total(): number`.
pub mod property {
    const MARKS: [&str; 2] = ["@property ", "@cached_property "];

    /// What stands in front of the signature of what this decorator is on:
    /// `property`, `functools.cached_property`.
    pub fn mark(decorator: &str) -> Option<&'static str> {
        let name = decorator.rsplit('.').next().unwrap_or(decorator).trim();
        MARKS.into_iter().find(|mark| mark[1..].trim_end() == name)
    }

    pub fn without_mark(signature: &str) -> &str {
        MARKS
            .iter()
            .find_map(|mark| signature.strip_prefix(mark))
            .unwrap_or(signature)
    }

    /// Whether the signature of a method is that of a property.
    pub fn is_one(signature: &str) -> bool {
        // `get total()`, but not `async get(id)`
        let before = signature.split('(').next().unwrap_or(signature);
        let words: Vec<&str> = before.split_whitespace().collect();
        let is_getter = words.split_last().is_some_and(|(_, others)| others.contains(&"get"));
        is_getter || without_mark(signature) != signature
    }
}

/// What a settings file says about the names of modules (see [`fact::MODULES`]).
pub mod modules {
    /// One of the `paths` of a `tsconfig.json`: detail = `@/*`, target = `./src/*`.
    pub const PATH: &str = "path";
    /// Its `baseUrl`: target = the folder that names without a dot start from.
    pub const BASE: &str = "base";
    /// Its `extends`: target = the files whose settings hold where it has none.
    pub const EXTENDS: &str = "extends";
    /// Its `references`: target = the projects that it is made of.
    pub const PARTS: &str = "parts";
    /// Its `rootDir` (detail, "" when it is not written) and `outDir` (target): what
    /// stands in the first is compiled into the second.
    pub const BUILT: &str = "built";
    /// The `name` of a `package.json`: target = the name.
    pub const PACKAGE: &str = "package";
    /// What its `exports` offer: detail = `.`, `./button` or `./*`, target = the
    /// files. Nothing else of the package can be imported then.
    pub const EXPORT: &str = "export";
    /// What `main`, `module`, `types` and `source` name, where it has no `exports`.
    pub const MAIN: &str = "main";
    /// One of its `imports`, for its own files: detail = `#lib/*`, target = the files.
    pub const OWN: &str = "own";
    /// The packages it depends on: target = their names.
    pub const USES: &str = "uses";
    /// One of them that stands in this repository: detail = its name, target = its
    /// folder (`file:../ui`), "" when the workspace knows it (`workspace:*`).
    pub const LINKED: &str = "linked";
    /// The folders of the packages of the workspace: target = `packages/*`.
    pub const WORKSPACE: &str = "workspace";
}

/// The folders that make routes (see [`fact::API_BY_FOLDER`]).
pub mod folders {
    /// Next.js, `app/**/route.ts`.
    pub const NEXT_APP: &str = "next_app";
    /// Next.js, `pages/api/**`.
    pub const NEXT_PAGES: &str = "next_pages";
    /// SvelteKit, `src/routes/**/+server.ts`.
    pub const SVELTEKIT: &str = "sveltekit";
}

/// What a file says about a project (see [`fact::WEB_PROJECT`]).
pub mod project {
    pub const NEXT: &str = "next";
    pub const SVELTEKIT: &str = "sveltekit";

    /// `package.json` has the framework among its dependencies.
    pub const DEPENDS: &str = "depends";
    /// The settings of the framework stand in this folder. target = the path in
    /// front of every route, "" for none. Not `literal` when it is worked out when
    /// the program runs, or is not found.
    pub const SETTINGS: &str = "settings";
    /// target = the endings that make a file a page or a route, with spaces
    /// between. Not `literal` when they are not written out.
    pub const ENDINGS: &str = "endings";
}

/// What a reader that sees one file leaves to the resolver, which knows the
/// tables that the files describe (see [`fact::DB_READ`]).
pub mod described {
    /// The statement is given to a call that has the name of one of a database
    /// library (`cur.execute`), in a file that uses none. When the table is
    /// described, `literal` says how sure the use is; otherwise it is a guess.
    pub const SURE: &str = "sure_if_described";
    /// Nothing in the file says that this is the name of a table: `"orders"` in
    /// `FROM {}` with `self.table("orders")`, or `index.query("select one from
    /// orders")`, which can be English. A guess when the table is described, and
    /// nothing otherwise.
    pub const COUNTS: &str = "counts_if_described";
    /// The same as [`super::fact::BY_CLIENT`], but the client is only called like a database
    /// (`db.friends.count()`, which can be Dexie's). A guess when a schema has the model,
    /// and nothing otherwise, unless the file that it is imported from says more.
    pub const BY_CLIENT: &str = "by_client_if_described";
    /// The same as [`super::fact::BY_CLIENT`], but nothing in the file says that it is a client
    /// of a database (`shop.order.create(...)`, which can be anything): it is one when the
    /// file that it is imported from says so ([`super::fact::MODEL_CLIENT`]).
    pub const IF_CLIENT: &str = "by_client_if_made";
}

/// What a name can mean besides one symbol of its file (see [`fact::BOUND`]).
pub mod bound {
    /// A parameter, a variable or a closure. What it holds is not written there.
    pub const VALUE: &str = "value";
    /// The target of the fact when the markup of a component gives the value its name:
    /// `order` of `v-for="order in orders"`, of a slot or of `{#each orders as order}`.
    /// No function that is called so is meant then.
    pub const IN_MARKUP: &str = "markup";
    /// The target of the fact for `resolve` and `reject` in `new Promise((resolve, reject) =>
    /// ...)`: both are functions of the language, whatever they are called there.
    pub const OF_PROMISE: &str = "promise";
    /// What an import binds, though the file has a symbol of that name too. In Rust, what
    /// a `use` in the function itself binds, of which a call names the first part: `store`
    /// of `store::open()` with target = `crate::store`. The target `crate::store::*` says
    /// that the name is from there, or from the module around the function when that has
    /// none, and none that it is not told: of two `use` that `#[cfg]` chooses between, or
    /// below a `use Shape::*` of an enum. In Python, where a file imports the name in more
    /// than one way, the target is the import that the scope has, as it is written (`from
    /// shop.things import load`), or each of them on a line.
    pub const IMPORT: &str = "import";
    /// Bound in more than one way (an import with a fallback in `except
    /// ImportError`): which one is in effect is not written.
    pub const SEVERAL: &str = "several";
    /// Nothing of the file: a symbol of that name is nested where this place
    /// does not reach, or is a member of an object.
    pub const NONE: &str = "none";
    /// The key of the one fact in which a module of TypeScript or JavaScript lists its
    /// globals: target = the names that it uses and neither declares nor imports, one on
    /// a line, and detail = [`NONE`]. A plain script has no such fact, because another
    /// script can declare what it uses.
    pub const GLOBALS: &str = "*";
}

// ---------------------------------------------------------------------------
// Records produced by the indexer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileRec {
    pub id: String,
    /// Path relative to the indexed root, with forward slashes.
    pub path: String,
    pub service: String,
    /// One of [`lang`].
    pub lang: String,
    pub content_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SymbolRec {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    /// One of [`kind`].
    pub kind: String,
    pub signature: String,
    pub doc: String,
    /// More words the symbol is searched by and that are never shown: what its
    /// comment says besides `doc`. Kept in no column of their own, so a symbol
    /// that was read from the graph has none.
    pub prose: String,
    /// Source text of the definition, capped by the indexer. Empty for modules.
    pub body: String,
    pub file_path: String,
    pub service: String,
    pub start_line: i64,
    pub end_line: i64,
    pub is_test: bool,
}

/// A call expression as written in the source, before resolution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CallSite {
    pub id: String,
    pub caller_id: String,
    pub file_path: String,
    /// Called name: `foo` in `foo()`, `bar` in `x.bar()`.
    pub name: String,
    /// "" for a bare call, "self" for `self`/`cls`/`this`, otherwise the receiver text.
    /// The module of Rust in front of a call keeps its sign when it is one name, `store::`
    /// of `store::open()`: a variable can be called so too. A path that starts with the
    /// sign (`::shop_core::total`) keeps that.
    pub receiver: String,
    pub line: i64,
}

impl CallSite {
    /// The call as the source has it, without what is in the brackets.
    pub fn written(&self) -> String {
        let sign = match self.receiver.as_str() {
            receiver if receiver.is_empty() || receiver.ends_with("::") => "",
            _ => ".",
        };
        format!("{}{sign}{}", self.receiver, self.name)
    }
}

/// An import statement as written in the source, before resolution.
///
/// Python: `module` is the dotted module with leading dots kept for relative
/// imports; `name` is the imported name for `from m import name`, "" for `import m`.
///
/// TypeScript and JavaScript: `module` is the specifier as written (`./service`,
/// `../shared/util`, `express`); `name` is the exported name, `default` for a
/// default import and `*` for a namespace import or `require`.
///
/// Java, Kotlin and C# load no file with an import, it only says what a name of a
/// type or a function means. `module` is the package, the namespace or the class,
/// `name` what is taken from it (`Owner` of `import shop.model.Owner;`), and `*` for
/// all of it (`import shop.model.*;`, `using Shop.Models;`). The alias is `*` then,
/// `static` for what a class has (`import static shop.Money.*;`, `using static
/// Shop.Money;`), `namespace` for a `using` that stands in a namespace, and `global` or
/// `global static` for a `global using`. The alias of `global using Sold =
/// Shop.Models.Order;` is `global using Sold`. The package a file of Java or Kotlin is in
/// has neither name nor alias.
///
/// Go loads no file with an import either: it names a package, which is a folder of
/// the repository or something elsewhere. `module` is the path of the package and
/// `alias` the name it has in the file, `.` for a dot import and `_` for one that
/// binds no name. `name` is `*` when the import writes that name, and "" when it is
/// only what the path suggests. The sites called as in [`go`] are no imports: one
/// says what a file calls its own package, the others what a `go.mod` says about
/// where the paths of its folders start. The folder of an import is found with
/// them, and only where no `go.mod` covers the file is it guessed from the imports
/// alone. That folder is where a call through the package and a type named after
/// it (`store.Store`) are looked up.
///
/// Rust: a `use` that stands in no function loads no file either. It gives a module a
/// name for something. `module` is the path in front (`crate::store` of `use
/// crate::store::open;`), `name` the last name, or `*` for all of it, and `alias` the
/// name it has there, with the modules with braces in front that it stands in
/// (`tests::open`) and, before a space, who else can take it from there: `pub open` or
/// `pub(crate) open` of a `pub use`. A site without a name says which file a module
/// is: `module` = `store_tests.rs` and `alias` = `tests` of `#[path =
/// "store_tests.rs"] mod tests;`. Types that no other module can see and those of a
/// library are left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportSite {
    pub id: String,
    pub file_path: String,
    pub module: String,
    pub name: String,
    /// Local name bound by the import.
    pub alias: String,
}

/// Something a symbol does that becomes a non-call edge: exposing or calling an
/// HTTP route, reading or writing a table, publishing or consuming a queue,
/// inheriting, or referencing another symbol. Kinds are in [`fact`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactSite {
    pub id: String,
    /// The symbol the fact belongs to (the enclosing function, method or class;
    /// the module symbol for top-level code).
    pub symbol_id: String,
    pub file_path: String,
    /// One of [`fact`].
    pub kind: String,
    /// Route, URL, table name, queue name or symbol name. See [`fact`].
    pub key: String,
    /// HTTP method, queue kind, or "" when not applicable.
    pub detail: String,
    pub line: i64,
    pub end_line: i64,
    /// True when `key` is written as a plain string literal (or a bare identifier
    /// for `inherits`/`implements`/`reference`). False when it was assembled from
    /// a template, concatenation or variable; such a fact can be at most `inferred`.
    pub literal: bool,
    /// Another symbol the fact is about, as written (`orders.Create`), when it may
    /// be in another file: the handler of a route registered here (`symbol_id` is
    /// then the symbol that registers it), what [`fact::API_MOUNT`] mounts, the
    /// model class of a table. "" when there is none.
    pub target: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedFile {
    pub file: Option<FileRec>,
    pub symbols: Vec<SymbolRec>,
    pub calls: Vec<CallSite>,
    pub imports: Vec<ImportSite>,
    pub facts: Vec<FactSite>,
    /// What the file says about a database, in the order it is written.
    pub schema: Vec<schema::SchemaSite>,
}

// ---------------------------------------------------------------------------
// Graph nodes and edges
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EdgeType {
    Contains,
    Imports,
    Calls,
    Inherits,
    Implements,
    References,
    ExposesApi,
    CallsApi,
    ReadsFrom,
    WritesTo,
    Publishes,
    Consumes,
    TestedBy,
    DependsOn,
    RefersTo,
}

impl EdgeType {
    pub const ALL: [EdgeType; 15] = [
        EdgeType::Contains,
        EdgeType::Imports,
        EdgeType::Calls,
        EdgeType::Inherits,
        EdgeType::Implements,
        EdgeType::References,
        EdgeType::ExposesApi,
        EdgeType::CallsApi,
        EdgeType::ReadsFrom,
        EdgeType::WritesTo,
        EdgeType::Publishes,
        EdgeType::Consumes,
        EdgeType::TestedBy,
        EdgeType::DependsOn,
        EdgeType::RefersTo,
    ];

    /// Name of the relationship table.
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeType::Contains => "CONTAINS",
            EdgeType::Imports => "IMPORTS",
            EdgeType::Calls => "CALLS",
            EdgeType::Inherits => "INHERITS",
            EdgeType::Implements => "IMPLEMENTS",
            EdgeType::References => "REFERENCES",
            EdgeType::ExposesApi => "EXPOSES_API",
            EdgeType::CallsApi => "CALLS_API",
            EdgeType::ReadsFrom => "READS_FROM",
            EdgeType::WritesTo => "WRITES_TO",
            EdgeType::Publishes => "PUBLISHES",
            EdgeType::Consumes => "CONSUMES",
            EdgeType::TestedBy => "TESTED_BY",
            EdgeType::DependsOn => "DEPENDS_ON",
            EdgeType::RefersTo => "REFERS_TO",
        }
    }

    pub fn parse(s: &str) -> Option<EdgeType> {
        EdgeType::ALL.into_iter().find(|t| t.as_str().eq_ignore_ascii_case(s))
    }

    /// Dependency direction of the edge, used for change impact.
    ///
    /// `Some(true)`: the `from` node depends on the `to` node (a caller depends on
    /// its callee, a reader on its table, a consumer on its queue).
    /// `Some(false)`: the `to` node depends on the `from` node (an endpoint on its
    /// handler, a table's content on its writer, a queue's content on its
    /// publisher, a test on the symbol it tests).
    /// `None`: structure, not a dependency (CONTAINS). A foreign key (REFERS_TO) is
    /// one too: who changes what is in a table does not change the tables that refer
    /// to it. Only taking the table away does, and that is asked for by itself.
    pub fn from_depends_on_to(self) -> Option<bool> {
        match self {
            EdgeType::Contains | EdgeType::RefersTo => None,
            EdgeType::Imports
            | EdgeType::Calls
            | EdgeType::Inherits
            | EdgeType::Implements
            | EdgeType::References
            | EdgeType::CallsApi
            | EdgeType::ReadsFrom
            | EdgeType::Consumes
            | EdgeType::DependsOn => Some(true),
            EdgeType::ExposesApi | EdgeType::WritesTo | EdgeType::Publishes | EdgeType::TestedBy => Some(false),
        }
    }
}

impl std::fmt::Display for EdgeType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NodeLabel {
    Repository,
    Service,
    File,
    Symbol,
    ApiEndpoint,
    DbTable,
    Queue,
}

impl NodeLabel {
    pub const ALL: [NodeLabel; 7] = [
        NodeLabel::Repository,
        NodeLabel::Service,
        NodeLabel::File,
        NodeLabel::Symbol,
        NodeLabel::ApiEndpoint,
        NodeLabel::DbTable,
        NodeLabel::Queue,
    ];

    /// Name of the node table.
    pub fn as_str(self) -> &'static str {
        match self {
            NodeLabel::Repository => "Repository",
            NodeLabel::Service => "Service",
            NodeLabel::File => "File",
            NodeLabel::Symbol => "Symbol",
            NodeLabel::ApiEndpoint => "ApiEndpoint",
            NodeLabel::DbTable => "DbTable",
            NodeLabel::Queue => "Queue",
        }
    }

    pub fn parse(s: &str) -> Option<NodeLabel> {
        NodeLabel::ALL.into_iter().find(|t| t.as_str().eq_ignore_ascii_case(s))
    }
}

/// Direction of a one-hop expansion, relative to the given node ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    /// Edges that start at the given nodes.
    Out,
    /// Edges that end at the given nodes.
    In,
}

/// One node of any label, in a common shape.
///
/// | label | name | qualified_name | kind |
/// |---|---|---|---|
/// | Symbol | short name | dotted name | [`kind`] |
/// | File | path | path | language |
/// | Service | service name | root directory | "" |
/// | Repository | path | path | head commit |
/// | ApiEndpoint | `GET /orders/{}` | normalized route | HTTP method |
/// | DbTable | table name | table name | id of its database ([`schema::Database::id`]), "" when unknown |
/// | Queue | queue name | queue name | `queue`, `exchange` or `topic` |
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeRec {
    pub id: String,
    pub label: NodeLabel,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub signature: String,
    pub doc: String,
    pub file_path: String,
    pub service: String,
    pub start_line: i64,
    pub end_line: i64,
    pub is_test: bool,
}

impl NodeRec {
    /// A node with only id, label, name, qualified name and kind set.
    pub fn bare(id: &str, label: NodeLabel, name: &str, qualified_name: &str, kind: &str) -> NodeRec {
        NodeRec {
            id: id.to_string(),
            label,
            name: name.to_string(),
            qualified_name: qualified_name.to_string(),
            kind: kind.to_string(),
            signature: String::new(),
            doc: String::new(),
            file_path: String::new(),
            service: String::new(),
            start_line: 0,
            end_line: 0,
            is_test: false,
        }
    }
}

/// One edge with its provenance. Every edge carries all of these fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeRec {
    pub from: String,
    pub to: String,
    pub edge_type: EdgeType,
    pub confidence: f64,
    /// One of [`method`].
    pub method: String,
    /// File and lines of the source text that justifies the edge.
    pub evidence_file: String,
    pub start_line: i64,
    pub end_line: i64,
}

/// A search or lookup result for a symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file_path: String,
    pub service: String,
    pub start_line: i64,
    pub end_line: i64,
    pub is_test: bool,
    pub score: f64,
}

// ---------------------------------------------------------------------------
// Resolver input and output
// ---------------------------------------------------------------------------

/// Everything the resolver needs, loaded from the store. What it does not read may
/// be empty here: docs, nearly all bodies, the hashes of the files.
#[derive(Debug, Clone, Default)]
pub struct ResolveInput {
    pub files: Vec<FileRec>,
    pub symbols: Vec<SymbolRec>,
    /// Empty when they are read one by one (`argus_resolve::resolve_with`).
    pub calls: Vec<CallSite>,
    pub imports: Vec<ImportSite>,
    pub facts: Vec<FactSite>,
    pub schema: Vec<schema::SchemaSite>,
}

/// Everything the resolver derives. The store deletes all previously derived
/// nodes and edges and writes these.
///
/// `nodes` holds only derived nodes: ApiEndpoint, DbTable, Queue, and placeholder
/// Symbols of kind `unresolved`. File, Symbol, Service and Repository nodes and
/// the CONTAINS edges are written by the store when a file is inserted.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    pub nodes: Vec<NodeRec>,
    pub edges: Vec<EdgeRec>,
    pub stats: EdgeStats,
    /// The databases the files describe. Each of their tables is a DbTable node
    /// too, also when no code uses it ([`table_id_in`]).
    pub schema: schema::Schema,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EdgeStats {
    /// Edge count by `"<EDGE_TYPE>/<method>"`, for example `"CALLS/static"`.
    pub counts: BTreeMap<String, usize>,
    /// Calls to names that do not exist in the repository; counted, not stored.
    pub calls_external: usize,
    /// Calls left out of the graph although the repository defines something of
    /// that name, by name: `x.get()` on an `x` of unknown type could be anything
    /// (`argus_resolve::dropped_name` is the rule). Part of `calls_external`.
    #[serde(default)]
    pub calls_dropped: BTreeMap<String, usize>,
    /// Imports of modules that are not in the repository; counted, not stored.
    pub imports_external: usize,
}

impl EdgeStats {
    pub fn add(&mut self, edge_type: EdgeType, method: &str) {
        *self
            .counts
            .entry(format!("{}/{}", edge_type.as_str(), method))
            .or_insert(0) += 1;
    }

    /// Count a call that is left out because of its name.
    pub fn drop_call(&mut self, name: &str) {
        self.calls_external += 1;
        *self.calls_dropped.entry(name.to_string()).or_insert(0) += 1;
    }

    pub fn get(&self, edge_type: EdgeType, method: &str) -> usize {
        self.counts
            .get(&format!("{}/{}", edge_type.as_str(), method))
            .copied()
            .unwrap_or(0)
    }

    /// Total over all methods for one edge type.
    pub fn total(&self, edge_type: EdgeType) -> usize {
        let prefix = format!("{}/", edge_type.as_str());
        self.counts
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| *v)
            .sum()
    }
}

// ---------------------------------------------------------------------------
// Index metadata
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileInfo {
    pub id: String,
    pub path: String,
    pub service: String,
    pub lang: String,
    pub content_hash: String,
    /// Commit the repository was at when the file was indexed; "" outside git.
    pub indexed_commit: String,
    /// Unix seconds.
    pub indexed_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IndexRun {
    pub id: String,
    pub started_at: i64,
    pub finished_at: i64,
    /// `running`, `ok` or `failed`.
    pub status: String,
    pub files_changed: i64,
    pub schema_version: i64,
}

// ---------------------------------------------------------------------------
// Reasoning level, usage log, handoff notes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Low,
    Medium,
    Top,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Low => "low",
            Level::Medium => "medium",
            Level::Top => "top",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s.to_ascii_lowercase().as_str() {
            "low" => Some(Level::Low),
            "medium" => Some(Level::Medium),
            "top" | "high" => Some(Level::Top),
            _ => None,
        }
    }

    /// The next level up, or `None` at the top. Used when local checks fail.
    pub fn escalate(self) -> Option<Level> {
        match self {
            Level::Low => Some(Level::Medium),
            Level::Medium => Some(Level::Top),
            Level::Top => None,
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

pub mod outcome {
    pub const SUCCESS: &str = "success";
    pub const FAILURE: &str = "failure";
    pub const UNKNOWN: &str = "unknown";
}

/// One session attempt for one task. A task that is escalated has several
/// records with the same `task_id` and rising `attempt`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub id: String,
    /// Groups the attempts of one task.
    pub task_id: String,
    pub task: String,
    /// 1 for the first attempt; higher values are escalation retries.
    pub attempt: i64,
    /// `low`, `medium` or `top`.
    pub level: String,
    /// The router's reason for the level.
    pub reason: String,
    /// `codex`, `dry-run`, or the name of another runner.
    pub runner: String,
    pub model: String,
    pub session_id: String,
    /// Unix seconds.
    pub started_at: i64,
    pub finished_at: i64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub reasoning_tokens: i64,
    pub output_tokens: i64,
    /// Size of the evidence pack the session started from.
    pub pack_tokens: i64,
    /// One of [`outcome`].
    pub outcome: String,
    /// True when this attempt exists because the previous one failed local checks.
    pub escalated: bool,
    pub files: Vec<String>,
    pub services: Vec<String>,
    /// The level the router would have chosen. Equal to `level` in routed mode;
    /// in fixed mode it shows what routing would have done.
    pub recommended_level: String,
    /// Which levers were on, for comparison: `baseline`, `pack`, `pack+mcp`, ...
    pub mode: String,
    /// What each proxy rule did in the session, as JSON (`by_rule`, `cohorts`,
    /// `condensed_upstream`). Counts only. Empty for other runners.
    #[serde(default)]
    pub rule_stats: String,
    /// The proxy's cache monitor for the session, as JSON (cache breaks, cold
    /// restarts, raw retries, requests). Counts only. Empty for other runners.
    #[serde(default)]
    pub monitor: String,
    /// Tokens the proxy kept out of the requests it sent, summed over every
    /// request whose usage is known: each counts every replaced item present in it.
    #[serde(default)]
    pub removed_tokens_sent: i64,
    /// Tokens the proxy added to the requests it sent (its context packs),
    /// summed the same way.
    #[serde(default)]
    pub added_tokens_sent: i64,
}

/// Short note written at the end of a task, read at the start of the next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HandoffNote {
    pub id: String,
    pub task_id: String,
    pub task: String,
    /// Unix seconds.
    pub created_at: i64,
    pub text: String,
}

// ---------------------------------------------------------------------------
// Graph metrics, long-term memory, pages
// ---------------------------------------------------------------------------

/// Numbers computed over the whole symbol graph after each resolve.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SymbolMetrics {
    pub id: String,
    /// Global PageRank over calls, references and inheritance; sums to 1 over symbols.
    pub rank: f64,
    /// Community id, 0 = the largest; -1 = none.
    pub community: i64,
    /// Number of distinct neighbours over non-CONTAINS edges between symbols. What the
    /// symbol only names is none: a constant that it reads, the class of a parameter.
    pub degree: i64,
}

/// Kinds of [`MemoryRec`].
pub mod memory_kind {
    /// A fact about the system or the codebase.
    pub const WORLD: &str = "world";
    /// What was done in a task, and how it went.
    pub const EXPERIENCE: &str = "experience";
    /// A choice that was made, with its reason.
    pub const DECISION: &str = "decision";
    /// How things are done in this repository.
    pub const CONVENTION: &str = "convention";
    /// A consolidated statement derived from several facts.
    pub const OBSERVATION: &str = "observation";
    pub const ALL: [&str; 5] = [WORLD, EXPERIENCE, DECISION, CONVENTION, OBSERVATION];
}

/// One remembered fact. Facts are superseded, never deleted: a newer fact with
/// the same key sets `invalid_at` and `expired_at` on the older one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryRec {
    pub id: String,
    /// One of [`memory_kind`].
    pub kind: String,
    pub text: String,
    /// What the fact is about, as a stable key (`auth.token-expiry`). A newer fact
    /// with the same non-empty key supersedes this one. "" = never superseded.
    pub key: String,
    pub tags: Vec<String>,
    /// Where it came from: a task id, a session id, a file path or `user`.
    pub source: String,
    /// When it was stored. Unix seconds, like every time below.
    pub created_at: i64,
    /// When it became true.
    pub valid_at: i64,
    /// When it stopped being true; 0 while it holds.
    pub invalid_at: i64,
    /// When the store learned it was superseded; 0 while current.
    pub expired_at: i64,
    /// How often it was asserted. A repeat raises this instead of inserting.
    pub proof_count: i64,
    /// Ids of the Symbol, File and Service nodes the text mentions.
    pub links: Vec<String>,
}

/// A markdown page: a curated view over tagged facts, or a generated view of the graph.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PageRec {
    pub id: String,
    /// File-name-safe unique name: `decisions`, `graph-overview`.
    pub slug: String,
    pub title: String,
    /// Markdown.
    pub body: String,
    /// Facts carrying any of these tags belong to the page.
    pub tags: Vec<String>,
    /// `memory` (built from facts), `graph` (built from the code graph) or `manual`.
    pub kind: String,
    pub updated_at: i64,
    /// `created_at` of the newest fact the body includes. The page is stale when
    /// a newer in-scope fact exists.
    pub last_memory_seen_at: i64,
}

/// What the desktop app stores besides the code graph: an issue, a context, a
/// review, a step of one. The crate that owns the `kind` gives `data` its shape,
/// so a new field needs no new column.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRecord {
    pub kind: String,
    /// Unique within the kind.
    pub id: String,
    /// What it belongs to: a project for an issue, a review for a step.
    pub owner: String,
    /// Orders the records of one owner.
    pub seq: i64,
    /// Unix seconds.
    pub updated_at: i64,
    /// JSON.
    pub data: String,
}

/// Which table a vector belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VectorTable {
    Symbol,
    Memory,
}

// ---------------------------------------------------------------------------
// Search text
// ---------------------------------------------------------------------------

/// Lower-cased words of an identifier, path or sentence, in order.
///
/// Splits on every non-alphanumeric character, on a lower-to-upper case change
/// (`createOrder` -> `create order`), at the end of an acronym (`HTTPServer` ->
/// `http server`) and between letters and digits (`sha256sum` -> `sha 256 sum`).
/// One-character words are dropped. The index side and the query side both use
/// this function, so `getOrderHandler` is found by "order handler".
pub fn split_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            flush_word(&mut cur, &mut words);
            continue;
        }
        if let Some(&prev) = i.checked_sub(1).and_then(|j| chars.get(j)) {
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            let boundary = (prev.is_lowercase() && c.is_uppercase())
                || (prev.is_uppercase() && c.is_uppercase() && next_is_lower)
                || (prev.is_alphabetic() && c.is_numeric())
                || (prev.is_numeric() && c.is_alphabetic());
            if boundary {
                flush_word(&mut cur, &mut words);
            }
        }
        cur.extend(c.to_lowercase());
    }
    flush_word(&mut cur, &mut words);
    words
}

fn flush_word(cur: &mut String, words: &mut Vec<String>) {
    if cur.chars().count() > 1 {
        words.push(std::mem::take(cur));
    } else {
        cur.clear();
    }
}

/// The text the full-text index stores for a symbol besides its raw fields: the
/// distinct words of the name, the qualified name, the file path, the signature
/// and the doc line, in that order, at most 120 words.
pub fn search_text(name: &str, qualified_name: &str, file_path: &str, signature: &str, doc: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in [name, qualified_name, file_path, signature, doc] {
        for w in split_words(part) {
            if out.len() < 120 && !out.contains(&w) {
                out.push(w);
            }
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_property_is_known_by_its_signature() {
        assert_eq!(property::mark("functools.cached_property"), Some("@cached_property "));
        assert_eq!(property::mark("total.setter"), None);
        for one in [
            "@property def total(self) -> int",
            "get total(): number",
            "public static get total()",
            "int get total",
        ] {
            assert!(property::is_one(one), "{one}");
        }
        for other in [
            "def get(self, id)",
            "async get(id: string)",
            "public Order get(String id)",
            "",
        ] {
            assert!(!property::is_one(other), "{other}");
        }
        assert_eq!(property::without_mark("@property def total(self)"), "def total(self)");
    }

    #[test]
    fn a_call_is_told_as_it_is_written() {
        for (receiver, want) in [("", "open"), ("store", "store.open"), ("store::", "store::open")] {
            let site = CallSite {
                name: "open".to_string(),
                receiver: receiver.to_string(),
                ..CallSite::default()
            };
            assert_eq!(site.written(), want);
        }
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        assert_eq!(stable_id(&["a", "b"]), stable_id(&["a", "b"]));
        assert_ne!(stable_id(&["a", "b"]), stable_id(&["ab", ""]));
        assert_eq!(file_id("x/y.py"), stable_id(&["file", "x/y.py"]));
        assert_eq!(
            symbol_id("x.py", "x.f", "function"),
            stable_id(&["symbol", "x.py", "x.f", "function"])
        );
        assert_eq!(table_id("Orders"), table_id("orders"));
    }

    #[test]
    fn routes_normalize_to_one_form() {
        for r in [
            "/orders/{order_id}",
            "/orders/:id",
            "/orders/<int:order_id>",
            "/orders/[id]/",
            "http://orders-api/orders/${id}?verbose=1",
            "${ORDERS_URL}/orders/${id}",
            "orders/%s",
        ] {
            assert_eq!(normalize_route(r), "/orders/{}", "{r}");
        }
        for r in [
            "/files/[...path]",
            "/files/[[...path]]",
            "/files/{...}",
            "/files/*",
            "/files/*path",
            "/files/{*path}",
            "/files/{**path}",
            "/files/{path...}",
        ] {
            assert_eq!(normalize_route(r), "/files/{...}", "{r}");
        }
        assert_eq!(normalize_route("/files/*.txt"), "/files/*.txt");
        assert_eq!(normalize_route("http://orders-api/orders"), "/orders");
        assert_eq!(normalize_route("https://host"), "/");
        assert_eq!(normalize_route(""), "/");
        assert_eq!(endpoint_id("get", "/orders/:id"), endpoint_id("GET", "/orders/{x}"));
        assert_ne!(endpoint_id("GET", "/orders"), endpoint_id("POST", "/orders"));
        assert_eq!(
            endpoint_id_in("apps/web", "get", "/orders/[id]"),
            endpoint_id_in("apps/web", "GET", "/orders/{}")
        );
        assert_ne!(
            endpoint_id_in("apps/web", "GET", "/orders"),
            endpoint_id_in("apps/staff", "GET", "/orders")
        );
    }

    #[test]
    fn edge_types_round_trip() {
        for t in EdgeType::ALL {
            assert_eq!(EdgeType::parse(t.as_str()), Some(t));
        }
        assert_eq!(EdgeType::Calls.from_depends_on_to(), Some(true));
        assert_eq!(EdgeType::ExposesApi.from_depends_on_to(), Some(false));
        assert_eq!(EdgeType::Contains.from_depends_on_to(), None);
        assert_eq!(Level::Low.escalate(), Some(Level::Medium));
        assert_eq!(Level::Top.escalate(), None);
    }

    #[test]
    fn identifiers_split_into_words() {
        assert_eq!(split_words("createOrderHandler"), ["create", "order", "handler"]);
        assert_eq!(split_words("save_task"), ["save", "task"]);
        assert_eq!(split_words("HTTPServer"), ["http", "server"]);
        assert_eq!(split_words("sha256sum"), ["sha", "256", "sum"]);
        assert_eq!(
            split_words("web_gateway/src/ordersClient.ts"),
            ["web", "gateway", "src", "orders", "client", "ts"]
        );
        assert_eq!(split_words("a b  -- x"), Vec::<String>::new());
        assert_eq!(split_words("Ünïcode Straße"), ["ünïcode", "straße"]);
        assert_eq!(
            search_text(
                "getOrder",
                "web.routes.getOrder",
                "web/routes.ts",
                "function getOrder(id: string)",
                "Fetch one order."
            ),
            "get order web routes ts function id string fetch one"
        );
    }
}
