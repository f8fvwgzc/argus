//! Routes and mounts of Python files. Every project here is invented.

use super::tests::parse;
use argus_core::fact;

/// Routes, mounts and the routers they are on, in the order of the lines:
/// `GET /books @list`, `mount /v1 books.router @app`, `on router @app`. In front
/// stands what the routers are for other files: `books is /api/books on app @app`.
/// `also GET /books on books` is for those that take the router `books` itself.
/// A `?` is a key that is not written out, or a router that serves nothing yet.
fn facts(source: &str) -> Vec<String> {
    let parsed = parse("garage/app.py", source);
    let kinds = [
        fact::API_EXPOSE,
        fact::API_MOUNT,
        fact::API_ROUTER,
        fact::API_DOCUMENTED,
    ];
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
            fact::API_DOCUMENTED => format!("also {} {} on {}", f.detail, f.key, f.target),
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

const IMPORTS: &str = "from fastapi import APIRouter, FastAPI\nfrom starlette.routing import Mount, Route\n";

fn web(source: &str) -> Vec<String> {
    facts(&format!("{IMPORTS}{source}"))
}

#[test]
fn a_router_of_another_file_is_mounted() {
    let found = web(r#"
from garage import books, cars
from .v1 import create_v1, v1_app

app = FastAPI(root_path="/proxy")
app.include_router(books.router)
app.include_router(cars.router, prefix="/cars", tags=["cars"])
app.include_router(cars.router, prefix=settings.PREFIX)
app.mount("/v1", v1_app)
app.mount("/made", create_v1(settings))
app.mount("/old", WSGIMiddleware(old_app))
app.mount("/static", StaticFiles(directory="static"), name="static")
session.mount("https://", HTTPAdapter())
"#);
    assert_eq!(
        found,
        [
            "mount  books.router @app",
            "mount /cars cars.router @app",
            "?mount ${settings.PREFIX} cars.router @app",
            "mount /v1 v1_app @app",
            "mount /made create_v1() @app",
            "mount /old old_app @app",
        ]
    );
}

#[test]
fn mount_is_a_word_of_the_web_only_beside_its_library() {
    let found = facts("def setup(disk, volume):\n    disk.mount('/data', volume)\n    return Mount('/data', volume)\n");
    assert_eq!(found, [""; 0]);
}

#[test]
fn routes_of_a_router_in_the_same_file_have_its_prefix() {
    let found = web(r#"
app = FastAPI()
inner = FastAPI()
books = APIRouter(prefix="/books")
app.include_router(books, prefix="/api")
inner.include_router(books)
app.mount("/inner", inner)

@books.get("/{book}")
def one(book): ...

@books.get("")
def every(): ...

@inner.get("/health")
def health(): ...

@app.get("/")
def home(): ...
"#);
    assert_eq!(
        found,
        [
            "books is /api/books on app @app",
            "books is /inner/books on app @app",
            "inner is /inner on app @app",
            "GET /api/books/{book} @one",
            "GET /inner/books/{book} @one",
            "GET /api/books @every",
            "GET /inner/books @every",
            "GET /inner/health @health",
            "GET / @home",
        ]
    );
}

#[test]
fn the_router_is_told_when_a_file_has_several() {
    let found = web(r#"
router = APIRouter()
admin = APIRouter(prefix="/admin")

@router.get("")
def every(): ...

@admin.get("/fees")
def fees(): ...

admin.include_router(staff.router, prefix="/staff")

def later():
    admin.include_router(lifts.router)
"#);
    assert_eq!(
        found,
        [
            "admin is /admin on admin @app",
            "router is  on router @app",
            // Only the file that takes the router says where this is.
            "?GET / @every",
            "?on router @every",
            "GET /admin/fees @fees",
            "?on admin @fees",
            "mount /admin/staff staff.router @app",
            "?on admin @app",
            "mount /admin lifts.router @later",
            "?on admin @later",
        ]
    );
}

#[test]
fn routes_are_listed_in_a_mount() {
    let found = web(r#"
async def lifts(request): ...

yard = [Route("/tools", tools.every, methods=["GET", "POST"]), Route("/jobs", endpoint=Jobs)]

app = Starlette(
    routes=[
        Route("/lifts", lifts),
        Mount("/yard", routes=yard),
        Mount("/far", routes=[Mount("/away", routes=[Route("/", lifts)]), Mount("/cars", app=cars.app)]),
        Mount("/files", app=StaticFiles(directory="files")),
        Mount("/listed", routes=listed.routes),
    ]
)
app.router.routes.append(Route("/more", lambda request: None))
"#);
    assert_eq!(
        found,
        [
            "GET /yard/tools -> tools.every @app",
            "POST /yard/tools -> tools.every @app",
            "ANY /yard/jobs -> Jobs @app",
            "GET /lifts -> lifts @app",
            "GET /far/away/ -> lifts @app",
            "mount /far/cars cars.app @app",
            "mount /listed listed.routes @app",
            "GET /more @app",
        ]
    );
}

#[test]
fn what_a_function_makes_is_mounted_by_its_variable() {
    let found = web(r#"
def create(settings):
    app = FastAPI()
    app.include_router(books.router, prefix="/books")

    @app.get("/health")
    def health(): ...

    return app

def other():
    return dict()

v1 = create(None)
rest = other()
"#);
    assert_eq!(
        found,
        [
            "mount /books books.router @create",
            "on create() @create",
            "GET /health @health",
            "on create() @health",
            "mount  create() @app"
        ]
    );
}

#[test]
fn a_loop_puts_every_router_of_its_list() {
    let found = web(r#"
app = FastAPI()
for router in (books.router, cars.router):
    app.include_router(router, prefix="/api")

def add(app, router):
    app.include_router(router, prefix="/api")
"#);
    assert_eq!(found, ["?mount /api books.router @app", "?mount /api cars.router @app"]);
}

#[test]
fn the_prefix_of_a_blueprint_is_replaced() {
    let found = facts(
        r#"
from flask import Blueprint, Flask
from garage.cars import cars

books = Blueprint("books", __name__, url_prefix="/books")

@books.route("/new", methods=["GET", "POST"])
def new(): ...

def create():
    app = Flask(__name__)
    app.register_blueprint(books, url_prefix="/library")
    app.register_blueprint(cars, url_prefix="/cars")
    app.register_blueprint(cars)
    return app
"#,
    );
    assert_eq!(
        found,
        [
            // The application is a variable of the function.
            "books is /library on create() @app",
            "GET /library/new @new",
            "POST /library/new @new",
            "on create() @new",
            // When `cars` has a prefix of its own, this one takes its place.
            "mount /cars cars replaces @create",
            "on create() @create",
            "mount  cars @create",
            "on create() @create",
        ]
    );
}

#[test]
fn a_router_of_another_file_is_named_for_its_routes() {
    let found = facts(
        r#"
from shop.books import bp

@bp.route("/new")
def new(): ...

def later(app):
    @app.get("/late")
    def late(): ...
"#,
    );
    assert_eq!(
        found,
        [
            "GET /new @new",
            "?on bp @new",
            "GET /late @late",
            // Who calls `later` knows where this application is.
            "?on later(app) @late"
        ]
    );
}

#[test]
fn a_handler_is_given_to_the_application() {
    let found = web(r#"
def install(app):
    app.add_api_route("/books", books.every)
    app.add_api_route("/loans", loans.add, methods=["POST"])
    app.add_api_route(path, loans.add)
"#);
    assert_eq!(
        found,
        [
            "GET /books -> books.every @install",
            "?on install(app) @install",
            "POST /loans -> loans.add @install",
            "?on install(app) @install"
        ]
    );
}

#[test]
fn a_function_is_given_the_router_that_it_puts_things_into() {
    let found = web(r#"
from garage import books
from .wiring import add_jobs

app = FastAPI()
v1 = FastAPI()

def add_routes(app):
    app.include_router(books.router, prefix="/api")

add_routes(v1)
add_jobs(app=app, name="yard")
app.mount("/v1", v1)
client = TestClient(app)
add_jobs("yard", v1.state)
add_jobs(app, make_yard())
add_jobs(app, yard_router)
"#);
    assert_eq!(
        found,
        [
            "v1 is /v1 on app @app",
            "mount /api books.router @add_routes",
            "?on add_routes(app) @add_routes",
            "mount /v1 add_routes given @app",
            "mount  add_jobs given @app",
            // The other one can be a router as well.
            "?mount  add_jobs given @app",
            "?mount  add_jobs given @app",
        ]
    );
}

#[test]
fn a_router_can_be_held_by_a_class() {
    let found = web(r#"
class Books:
    def __init__(self, prefix):
        self.router = APIRouter()
        self.late = APIRouter(prefix=prefix)
        self.router.add_api_route("/books", self.every)
        self.late.add_api_route("/late", self.every)

    def every(self): ...

app = FastAPI()
books = Books("/x")
app.include_router(books.router, prefix="/api")
app.include_router(Books("/y").late)
app.include_router(books)
"#);
    assert_eq!(
        found,
        [
            "GET /books -> self.every @__init__",
            "?on Books().router @__init__",
            "?GET ${prefix}/late -> self.every @__init__",
            "?on Books().late @__init__",
            // Which of its routers is meant is not told.
            "?mount /api Books() @app",
            "?mount  Books() @app",
            // An object that is a router itself.
            "mount  Books() @app",
        ]
    );
}

#[test]
fn a_loop_goes_through_modules() {
    let found = web(r#"
from garage import books, cars, yards

app = FastAPI()
for module in (books, cars):
    app.include_router(module.router, prefix="/api")

for module in yards.all():
    app.include_router(module.router, prefix="/yards")
"#);
    assert_eq!(found, ["?mount /api books.router @app", "?mount /api cars.router @app"]);
}

#[test]
fn a_list_of_routers_is_for_other_files() {
    let found = facts(
        r#"
from garage import books, cars

routers = [books.router, cars.router]
tools = [books.name, cars.router]
settings = (books.prefix, cars.prefix)

def local():
    routers = [books.router]
"#,
    );
    assert_eq!(
        found,
        [
            "mount  books.router @app",
            "?on routers @app",
            "mount  cars.router @app",
        ]
    );
}

#[test]
fn a_mount_between_what_other_files_make_needs_no_library() {
    let found = facts(
        r#"
from garage.main import app
from garage.v1 import v1
from garage import volumes

app.mount("/v1", v1)

def setup(disk, volume):
    disk.mount("/data", volumes.books)
    volumes.disk.mount("/data", volume)
"#,
    );
    assert_eq!(found, ["mount /v1 v1 @app", "on app @app"]);
}

#[test]
fn a_router_of_the_file_is_put_in_by_a_function_that_makes_the_application() {
    let found = web(r#"
books = APIRouter()

@books.get("/books")
def every(): ...

def create():
    app = FastAPI()
    app.include_router(books)
    return app
"#);
    assert_eq!(
        found,
        ["books is  on create() @app", "GET /books @every", "on create() @every"]
    );
}

#[test]
fn a_router_that_is_put_into_another_one_is_told_for_itself_too() {
    let found = web(r#"
books = APIRouter(prefix="/books")
v1 = APIRouter(prefix="/v1")
v1.include_router(books)

@books.get("/all")
def every(): ...
"#);
    assert_eq!(
        found,
        [
            "books is /v1/books on v1 @app",
            "v1 is /v1 on v1 @app",
            "GET /v1/books/all @every",
            "?on v1 @every",
            // Another file can take `books` as well.
            "also GET /books/all on books @every",
        ]
    );
}

#[test]
fn each_route_of_a_router_in_two_others_tells_its_own() {
    let found = web(r#"
books = APIRouter()
new = APIRouter(prefix="/new")
old = APIRouter(prefix="/old")
new.include_router(books)
old.include_router(books)
new.include_router(loans.router)

@books.get("/all")
def every(): ...
"#);
    assert_eq!(
        found,
        [
            "books is /new on new @app",
            "books is /old on old @app",
            "new is /new on new @app",
            "old is /old on old @app",
            "mount /new loans.router @app",
            "?on new @app",
            "GET /new/all @every",
            "?/new/all on new @every",
            "also GET /all on books @every",
            "GET /old/all @every",
            "?/old/all on old @every",
        ]
    );
}

#[test]
fn a_router_has_a_second_name() {
    let found = web(r#"
router = APIRouter(prefix="/books")
books_router = router

@router.get("/all")
def every(): ...
"#);
    assert_eq!(
        found,
        [
            "books_router is  on books_router @app",
            "router is /books on books_router @app",
            "GET /books/all @every",
            "?on books_router @every",
            "also GET /books/all on router @every",
        ]
    );
}

#[test]
fn a_router_of_another_module_keeps_its_name_under_a_new_one() {
    let found = facts(
        r#"
from fastapi import Depends
from . import agents

router = agents.router

@router.get("/proposals")
async def proposals(): ...

@router.post("/proposals/{key}/accept")
async def accept(key: str): ...
"#,
    );
    assert_eq!(
        found,
        [
            "GET /proposals @proposals",
            "?on agents.router @proposals",
            "POST /proposals/{key}/accept @accept",
            "?on agents.router @accept",
        ]
    );
}
