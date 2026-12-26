//! What the Go reader takes out of one file: routes, tables, reads and writes,
//! HTTP calls, queues. Every name here is invented.

mod used;

use argus_core::schema::{ColumnDef, Key, KeyKind, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{fact, FactSite, ParsedFile};
use used::used;

fn parse_as(path: &str, src: &str) -> ParsedFile {
    argus_index::parse_file(path, "shop", src.as_bytes(), "h")
        .unwrap()
        .unwrap()
}

fn parse(src: &str) -> ParsedFile {
    parse_as("shop/file.go", src)
}

/// The last part of the name of the symbol a fact belongs to.
fn owner(p: &ParsedFile, f: &FactSite) -> String {
    let s = p
        .symbols
        .iter()
        .find(|s| s.id == f.symbol_id)
        .expect("a symbol owns it");
    s.name.clone()
}

/// `METHOD key owner target`, with `?` in front of what is not certain.
fn routes(p: &ParsedFile) -> Vec<String> {
    let exposed = p.facts.iter().filter(|f| f.kind == fact::API_EXPOSE);
    exposed
        .map(|f| {
            let sure = if f.literal { "" } else { "?" };
            format!("{sure}{} {} {} {}", f.detail, f.key, owner(p, f), f.target)
                .trim_end()
                .to_string()
        })
        .collect()
}

/// `key target` of the mounts.
fn mounts(p: &ParsedFile) -> Vec<String> {
    let mounted = p.facts.iter().filter(|f| f.kind == fact::API_MOUNT);
    mounted
        .map(|f| format!("{}{} > {}", if f.literal { "" } else { "?" }, f.key, f.target))
        .collect()
}

/// `r key owner` or `w key owner`; a class instead of a table stands in `<>`.
fn tables(p: &ParsedFile) -> Vec<String> {
    let mut out: Vec<String> = p
        .facts
        .iter()
        .filter(|f| f.kind == fact::DB_READ || f.kind == fact::DB_WRITE)
        .map(|f| {
            assert!(f.key.is_empty() != f.target.is_empty(), "{f:?}");
            let sure = if f.literal { "" } else { "?" };
            let access = if f.kind == fact::DB_READ { "r" } else { "w" };
            let name = if let Some(fields) = f.detail.strip_prefix(fact::BY_FIELDS) {
                format!("<{}>.{fields}", f.target)
            } else if f.key.is_empty() {
                format!("<{}>", f.target)
            } else {
                f.key.clone()
            };
            format!("{sure}{access} {name} {}", owner(p, f))
        })
        .collect();
    out.sort();
    out
}

fn of_kind(p: &ParsedFile, kinds: &[&str]) -> Vec<String> {
    p.facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .map(|f| {
            let sure = if f.literal { "" } else { "?" };
            format!("{sure}{} {} {} {}", f.kind, f.detail, f.key, owner(p, f))
        })
        .collect()
}

fn calls(p: &ParsedFile) -> Vec<String> {
    of_kind(p, &[fact::API_CALL])
        .iter()
        .map(|f| f.replace("api_call ", ""))
        .collect()
}

fn queues(p: &ParsedFile) -> Vec<String> {
    of_kind(p, &[fact::QUEUE_PUBLISH, fact::QUEUE_CONSUME])
        .iter()
        .map(|f| f.replace("queue_", ""))
        .collect()
}

fn created(p: &ParsedFile) -> Vec<(&SchemaSite, &TableDef)> {
    p.schema
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::CreateTable(t) => Some((s, t)),
            _ => None,
        })
        .collect()
}

fn table<'p>(p: &'p ParsedFile, name: &str) -> (&'p SchemaSite, &'p TableDef) {
    let all = created(p);
    let names: Vec<&str> = all.iter().map(|(_, t)| t.name.as_str()).collect();
    *all.iter()
        .find(|(_, t)| t.name == name)
        .unwrap_or_else(|| panic!("no table {name} in {names:?}"))
}

fn column<'t>(t: &'t TableDef, name: &str) -> &'t ColumnDef {
    let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    t.columns
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name} in {names:?}"))
}

fn keys(t: &TableDef) -> Vec<String> {
    t.keys.iter().map(key_text).collect()
}

fn key_text(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let guessed = if k.guessed { "?" } else { "" };
    let mut text = format!("{kind}{guessed} {}({})", k.name, k.columns.join(","));
    if let Some(to) = &k.to {
        let table = if to.by_type {
            format!("<{}>", to.table)
        } else {
            to.table.clone()
        };
        text += &format!(" -> {table}({})", to.columns.join(","));
        if !to.on_delete.is_empty() {
            text += &format!(" on delete {}", to.on_delete);
        }
    }
    if !k.condition.is_empty() {
        text += &format!(" if {}", k.condition);
    }
    text
}

fn nothing(src: &str) {
    nothing_in(&parse(src), src);
}

/// The types that the file writes are no business of this reader.
fn nothing_in(p: &ParsedFile, what: &str) {
    let of_types = [fact::TYPED, fact::FIELD, fact::MEMBERS, fact::REFERENCE, fact::RETURNS];
    let facts = p.facts.iter().filter(|f| !of_types.contains(&f.kind.as_str()));
    assert_eq!(facts.collect::<Vec<_>>(), Vec::<&FactSite>::new(), "{what}");
    assert_eq!(p.schema, vec![], "{what}");
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

#[test]
fn net_http_patterns_with_and_without_a_method() {
    let p = parse(
        r#"package shop

import "net/http"

func list(w http.ResponseWriter, r *http.Request) {}

func main() {
	http.HandleFunc("/orders", list)
	http.Handle("/metrics", exporter.Handler())
	mux := http.NewServeMux()
	mux.HandleFunc("GET /orders/{id}", handlers.Show)
	mux.HandleFunc("POST example.com/orders/{$}", func(w http.ResponseWriter, r *http.Request) {})
	mux.Handle("/files/{path...}", http.StripPrefix("/files/", http.FileServer(http.Dir("./x"))))
	mux.Handle("DELETE /orders/{id}", http.HandlerFunc(list))
	http.ListenAndServe(":80", mux)
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "ANY /orders list",
            "ANY /metrics main exporter.Handler",
            "GET /orders/{id} main handlers.Show",
            "POST /orders/ main",
            "ANY /files/{path...} main",
            "DELETE /orders/{id} list",
        ]
    );
    assert_eq!(mounts(&p), [] as [&str; 0]);
}

#[test]
fn a_serve_mux_behind_strip_prefix_is_whole() {
    let p = parse(
        r#"package shop

import "net/http"

func Routes() http.Handler {
	api := http.NewServeMux()
	api.HandleFunc("GET /orders", list)
	root := http.NewServeMux()
	root.Handle("/api/", http.StripPrefix("/api", api))
	root.Handle("/admin/", http.StripPrefix("/admin", admin.Routes()))
	root.Handle("/", web())
	return root
}

func web() http.Handler {
	m := http.NewServeMux()
	m.HandleFunc("/home", home)
	return m
}

func other() http.Handler {
	m := http.NewServeMux()
	m.Handle("/shop/", http.StripPrefix("/shop", inner()))
	return m
}

func inner() http.Handler {
	m := http.NewServeMux()
	m.HandleFunc("/cart", cart)
	return m
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /api/orders Routes list",
            "ANY /admin/ Routes admin.Routes",
            "ANY / web",
            "ANY /home web home",
            "ANY /shop/ inner",
            // Only `other` says where it ends up.
            "?ANY /cart inner cart",
        ]
    );
    assert_eq!(mounts(&p), ["/admin > admin.Routes", "/shop > inner"]);
}

#[test]
fn gin_groups_inside_one_function() {
    let p = parse(
        r#"package shop

import "github.com/gin-gonic/gin"

const base = "/api"

type Handler struct{ service Service }

func (h *Handler) Create(c *gin.Context) {}

func main() {
	r := gin.Default()
	h := &Handler{}
	r.GET("/ping", func(c *gin.Context) { c.String(200, "pong") })
	v1 := r.Group(base + "/v1", auth())
	{
		orders := v1.Group("/orders")
		orders.POST("", auth(), h.Create)
		orders.GET("/:id", h.Show)
		orders.Any("/all", orderhandler.All)
	}
	r.Handle("PUT", "/raw", raw)
	r.Match([]string{"GET", "HEAD"}, "/both", raw)
	r.Group("/x").Use(auth()).DELETE("y", raw).PATCH("/z", raw)
	r.Run()
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /ping main",
            "POST /api/v1/orders Create",
            "GET /api/v1/orders/:id main h.Show",
            "ANY /api/v1/orders/all main orderhandler.All",
            "PUT /raw main raw",
            "GET /both main raw",
            "HEAD /both main raw",
            "DELETE /x/y main raw",
            "PATCH /x/z main raw",
        ]
    );
}

#[test]
fn a_router_parameter_hides_its_prefix_and_the_caller_tells_it() {
    let p = parse(
        r#"package shop

import (
	"example.com/shop/users"
	"github.com/gin-gonic/gin"
)

func Register(router *gin.RouterGroup) {
	router.POST("", Create)
	router.POST("/", Create)
	items := router.Group("/:id/items")
	items.GET("/all", List)
}

func Create(c *gin.Context) {}

func Everything(r *gin.Engine) {
	r.GET("/whole", Create)
}

func main() {
	r := gin.New()
	v1 := r.Group("/api")
	users.UsersRegister(v1.Group("/users"))
	Register(v1.Group("/orders"))
	Everything(r)
	h := NewHandler()
	h.Routes(v1)
	if err := r.Run(":80"); err != nil {
		panic(err)
	}
}

func nested(g *gin.RouterGroup) {
	users.UsersRegister(g.Group("/inner"))
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "?POST  Create",
            "?POST / Create",
            "?GET /:id/items/all Register List",
            // The type says that nothing stands in front.
            "GET /whole Create",
        ]
    );
    assert_eq!(
        mounts(&p),
        [
            "/api/users > users.UsersRegister",
            "/api/orders > Register",
            " > Everything",
            "/api > h.Routes",
            "?/inner > users.UsersRegister",
        ]
    );
}

#[test]
fn echo_takes_the_handler_first_and_middleware_after_it() {
    let p = parse(
        r#"package shop

import (
	"net/http"
	mw "github.com/labstack/echo/v4/middleware"
	e4 "github.com/labstack/echo/v4"
)

func list(c e4.Context) error { return nil }

func main() {
	e := e4.New()
	e.Use(mw.Logger())
	e.GET("/orders", list, mw.Gzip())
	admin := e.Group("/admin", mw.BasicAuth(check))
	admin.DELETE("/orders/:id", orders.Delete)
	e.Add(http.MethodPut, "/raw", list)
	e.Match([]string{http.MethodGet, "POST"}, "/both", list)
	e.Start(":80")
}

func Group(g *e4.Group) { g.GET("/inside", list) }
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /orders list",
            "DELETE /admin/orders/:id main orders.Delete",
            "PUT /raw list",
            "GET /both list",
            "POST /both list",
            "?GET /inside list",
        ]
    );
}

#[test]
fn fiber_groups_routes_and_mounts() {
    let p = parse(
        r#"package shop

import "github.com/gofiber/fiber/v2"

func list(c *fiber.Ctx) error { return nil }

func main() {
	app := fiber.New()
	api := app.Group("/api", logger)
	api.Get("/orders", auth, list)
	api.All("/any", list)
	api.Add("GET", "/added", list)
	app.Route("/shop", func(r fiber.Router) {
		r.Post("/cart", cart.Add)
	})
	sub := fiber.New()
	sub.Get("/doe", list)
	app.Mount("/john", sub)
	app.Get("/one", list).Get("/two", list)
	app.Listen(":80")
}

func list2(c *fiber.Ctx) error { return c.SendString(c.Get("Accept")) }

func Setup(app fiber.Router) { app.Get("/p", list) }
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /api/orders list",
            "ANY /api/any list",
            "GET /api/added list",
            "POST /shop/cart main cart.Add",
            "GET /john/doe list",
            "GET /one list",
            "GET /two list",
            "?GET /p list",
        ]
    );
}

#[test]
fn chi_routes_groups_and_mounts() {
    let p = parse(
        r#"package shop

import (
	"net/http"

	"github.com/go-chi/chi/v5"
	"github.com/go-chi/chi/v5/middleware"
)

func list(w http.ResponseWriter, r *http.Request) {}

func main() {
	r := chi.NewRouter()
	r.Use(middleware.Logger)
	r.Get("/", list)
	r.Route("/orders", func(r chi.Router) {
		r.With(paginate).Get("/", list)
		r.Route("/{id}", func(r chi.Router) {
			r.Use(ctx)
			r.Delete("/", orders.Delete)
		})
		r.Group(func(r chi.Router) {
			r.Method("PATCH", "/x", http.HandlerFunc(list))
			r.MethodFunc(http.MethodPost, "/y", list)
		})
	})
	r.Mount("/admin", adminRouter())
	r.Mount("/users", users.Resource{}.Routes())
	r.Route("/carts", carts.Routes)
	inner := chi.NewRouter()
	inner.Get("/deep", list)
	r.Mount("/inner", inner)
	http.ListenAndServe(":80", r)
}

func adminRouter() http.Handler {
	r := chi.NewRouter()
	r.Get("/accounts", list)
	return r
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET / list",
            "GET /orders/ list",
            "DELETE /orders/{id}/ main orders.Delete",
            "PATCH /orders/x list",
            "POST /orders/y list",
            "GET /inner/deep list",
            "?GET /accounts list",
        ]
    );
    assert_eq!(
        mounts(&p),
        [
            "/admin > adminRouter",
            "/users > users.Resource.Routes",
            "/carts > carts.Routes"
        ]
    );
}

#[test]
fn a_router_made_by_a_function_of_the_file_is_mounted_by_its_name() {
    let p = parse(
        r#"package shop

import (
	"net/http"

	"github.com/go-chi/chi/v5"
)

type todos struct{}

func main() {
	r := chi.NewRouter()
	r.Mount("/admin", adminRouter())
	r.Mount("/todos", todos{}.Routes())
	extra := adminRouter()
	extra.Get("/more", list)
	r.Mount("/extra", extra)
	mux := http.NewServeMux()
	mux.Handle("/api/", http.StripPrefix("/api", apiMux()))
	mux.Handle("/", apiMux())
	serve(logging(mux))
}

func adminRouter() chi.Router {
	r := chi.NewRouter()
	r.Get("/accounts", list)
	return r
}

func (t todos) Routes() *chi.Mux {
	r := chi.NewRouter()
	r.Get("/", t.List)
	return r
}

func (t todos) List(w http.ResponseWriter, r *http.Request) {}

func apiMux() *http.ServeMux {
	mux := http.NewServeMux()
	mux.HandleFunc("/ping", ping)
	return mux
}

func handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/pong", pong)
	return logging(mux)
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /extra/more main list",
            "?GET /accounts adminRouter list",
            "?GET / List",
            "?ANY /ping apiMux ping",
            "ANY /pong handler pong",
        ]
    );
    assert_eq!(
        mounts(&p),
        [
            "/admin > adminRouter",
            "/todos > todos.Routes",
            "/extra > adminRouter",
            "/api > apiMux",
        ]
    );
}

#[test]
fn a_method_is_the_handler_however_it_is_named() {
    let p = parse(
        r#"package shop

import "github.com/gin-gonic/gin"

type Orders struct{}

func (o *Orders) List(c *gin.Context) {}

func NewOrders(db any) *Orders { return nil }

func main() {
	r := gin.New()
	r.GET("/a", (*Orders).List)
	r.GET("/b", (&Orders{}).List)
	r.GET("/c", NewOrders(db).List)
	r.GET("/d", audit.Wrap(Orders{}.List))
	r.GET("/e", NewOrders(db).Elsewhere)
	r.GET("/f", carts.New(db).List)
	NewOrders(db).Register(r.Group("/g"))
}
"#,
    );
    assert_eq!(mounts(&p), ["/g > Orders.Register"]);
    let owners: Vec<String> = routes(&p);
    assert_eq!(
        owners,
        [
            "GET /a List",
            "GET /b List",
            "GET /c List",
            "GET /d List",
            "GET /e main Orders.Elsewhere",
            "GET /f main",
        ]
    );
}

#[test]
fn a_router_of_the_package_can_be_mounted_by_another_file() {
    let p = parse(
        r#"package shop

import (
	"github.com/gin-gonic/gin"
	"github.com/go-chi/chi/v5"
	"gorm.io/gorm"
)

var router = chi.NewRouter()

var engine = gin.Default()

func init() {
	router.Get("/a", list)
	engine.GET("/b", list)
}

func (s *Server) routes() {
	g := s.engine.Group("/api")
	g.GET("/c", s.c)
	s.client.Get("/d", s.options)
}
"#,
    );
    assert_eq!(
        routes(&p),
        ["?GET /a init list", "GET /b init list", "?GET /api/c routes s.c"]
    );
}

#[test]
fn gorilla_names_the_method_behind_the_route() {
    let p = parse(
        r#"package shop

import (
	"net/http"
	"github.com/gorilla/mux"
)

func list(w http.ResponseWriter, r *http.Request) {}

func main() {
	r := mux.NewRouter().StrictSlash(true)
	r.HandleFunc("/orders", list).Methods("GET", http.MethodHead).Name("orders")
	r.HandleFunc("/any", list)
	api := r.PathPrefix("/api").Subrouter()
	api.Handle("/users/{id:[0-9]+}", users.Show()).Methods("PUT")
	api.Path("/late").Methods("POST").HandlerFunc(list)
	gets := api.Methods(http.MethodGet).Subrouter()
	gets.HandleFunc("/only", list)
	r.PathPrefix("/static/").Handler(http.FileServer(http.Dir(".")))
	http.Handle("/", r)
}

func Setup(r *mux.Router) {
	r.HandleFunc("/p", list).Methods("GET")
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /orders list",
            "HEAD /orders list",
            "ANY /any list",
            "PUT /api/users/{id:[0-9]+} main users.Show",
            "POST /api/late list",
            "GET /api/only list",
            "ANY /static/ main",
            "?GET /p list",
        ]
    );
}

#[test]
fn a_router_in_a_field_or_behind_a_function() {
    let p = parse(
        r#"package shop

import "github.com/gin-gonic/gin"

type Server struct {
	engine *gin.Engine
	group  gin.IRouter
}

func (s *Server) routes() {
	s.engine.GET("/a", s.list)
	s.group.GET("/b", s.list)
	s.engine.POST("/c", s.save)
	api := s.engine.Group("/api")
	api.GET("/d", guard(s.list))
	api.GET("/e", guard(away.List))
	api.GET("/f", make_list(s.group))
}

func (s *Server) list(c *gin.Context) {}

func other() {
	global.Router.GET("/g", list)
	setup().GET("/h", list)
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /a list",
            "?GET /b list",
            "POST /c routes s.save",
            "GET /api/d list",
            // Either of the two may be the handler.
            "GET /api/e routes",
            "GET /api/f routes make_list",
            "?GET /g other list",
            "?GET /h other list",
        ]
    );
}

#[test]
fn an_unknown_part_of_a_route_is_a_hole() {
    let p = parse(
        r#"package shop

import (
	"fmt"
	"github.com/gin-gonic/gin"
)

const version = "v2"

func main(cfg Config) {
	r := gin.New()
	r.GET(cfg.Base+"/orders", list)
	r.GET(fmt.Sprintf("/%s/%s", version, cfg.Name), list)
	r.GET(paths.Orders, list)
	api := r.Group("/api")
	if cfg.New {
		api = api.Group("/new")
	}
	api.GET("/x", list)
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "?GET ${cfg.Base}/orders main list",
            "?GET /v2/${cfg.Name} main list",
            "?GET ${paths.Orders} main list",
            "?GET ${api}/x main list",
        ]
    );
}

#[test]
fn the_same_names_without_the_framework_are_no_routes() {
    nothing(
        r#"package shop

type Router struct{}

func (Router) GET(path string, h func())        {}
func (Router) HandleFunc(path string, h func()) {}
func (r Router) Group(path string) Router       { return r }

func list() {}

func main() {
	r := Router{}
	r.GET("/orders", list)
	r.Group("/api").GET("/orders", list)
	r.HandleFunc("/orders", list)
	cache.Get("/orders", list)
}
"#,
    );
    // The framework is there; these are not its routers.
    nothing(
        r#"package shop

import (
	"net/http"
	"github.com/go-chi/chi/v5"
)

func show(w http.ResponseWriter, r *http.Request) {
	id := chi.URLParam(r, "id")
	accept := r.Header.Get("/Accept")
	store.Get("/orders")
	store.Get("/orders", id)
	tasks.HandleFunc("mail:welcome", send)
	c := cache{}
	c.Get("/orders", send)
}

type cache struct{}

func (cache) Get(key string, load func()) {}

// r.Get("/comment", show)
var text = `r.Get("/text", show)`
"#,
    );
}

#[test]
fn a_test_file_gives_nothing() {
    let src = r#"package shop

import (
	"database/sql"
	"github.com/gin-gonic/gin"
)

func TestX(t *testing.T) {
	r := gin.New()
	r.GET("/x", list)
	db.Query("SELECT * FROM orders")
}

type T struct {
	ID uint `gorm:"primaryKey"`
}
"#;
    for path in ["shop/orders_test.go", "test/orders.go"] {
        nothing_in(&parse_as(path, src), path);
    }
}

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

#[test]
fn sql_text_in_the_usual_calls() {
    let p = parse(
        r#"package shop

import (
	"context"
	"database/sql"
	"fmt"
)

const byID = `
	SELECT o.id, c.name
	FROM orders o
	JOIN customers c ON c.id = o.customer_id
	WHERE o.id = $1`

var remove = "DELETE FROM orders WHERE id = $1"

type Store struct{ db *sql.DB }

func (s *Store) Get(ctx context.Context, id int) {
	s.db.QueryRowContext(ctx, byID, id)
}

func (s *Store) Remove(id int) error {
	_, err := s.db.Exec(remove, id)
	return err
}

func (s *Store) Insert() {
	tx, _ := s.db.Begin()
	tx.Exec("INSERT INTO items (id) " +
		"SELECT id FROM drafts")
	query := "UPDATE carts SET open = false"
	tx.Exec(query)
	stmt, err := tx.Prepare(`SELECT 1 FROM stock`)
}

func (s *Store) Find(open bool) {
	q := "SELECT * FROM invoices"
	if open {
		q += " JOIN payments ON payments.invoice_id = invoices.id"
	}
	s.db.Query(q)
}

func (s *Store) Sorted(column, table string) {
	s.db.Query(fmt.Sprintf("SELECT * FROM refunds ORDER BY %s", column))
	s.db.Query("SELECT * FROM " + table)
	s.db.Query(fmt.Sprintf("SELECT * FROM %s", table))
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            // A `var` of the package may be set elsewhere.
            "?r payments Find",
            "?w orders Remove",
            "r customers Get",
            "r drafts Insert",
            "r invoices Find",
            "r orders Get",
            "r refunds Sorted",
            "r stock Insert",
            "w carts Insert",
            "w items Insert",
        ]
    );
}

#[test]
fn sqlx_and_pgx_calls() {
    let p = parse(
        r#"package shop

import (
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/jmoiron/sqlx"
)

func a(db *sqlx.DB) {
	db.Get(&o, "SELECT * FROM orders WHERE id = ?", 1)
	db.SelectContext(ctx, &os, "SELECT * FROM customers")
	db.NamedExec(`INSERT INTO items (id) VALUES (:id)`, item)
	query, args, err := sqlx.In("SELECT * FROM stock WHERE id IN (?)", ids)
	query = db.Rebind(query)
	db.Select(&rows, query, args...)
}

func b(pool *pgxpool.Pool) {
	pool.QueryRow(ctx, "SELECT id FROM users")
	batch := &pgx.Batch{}
	batch.Queue("UPDATE accounts SET open = true")
	pool.CopyFrom(ctx, pgx.Identifier{"events"}, columns, rows)
	pool.CopyFrom(ctx, pgx.Identifier{"audit", "logs"}, columns, rows)
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            "r customers a",
            "r orders a",
            "r stock a",
            "r users b",
            "w accounts b",
            "w events b",
            "w items a",
            "w logs b",
        ]
    );
}

#[test]
fn sql_that_goes_through_a_function_of_the_project_is_not_certain() {
    let p = parse(
        r#"package shop

import (
	"database/sql"
	"errors"
	"fmt"
	"log"
)

const unused = "SELECT * FROM archive"

func (s *Store) all(db *sql.DB) {
	s.run(ctx, "DELETE FROM sessions")
	for _, q := range []string{"DELETE FROM carts", "DELETE FROM items"} {
		db.Exec(q)
	}
	for _, step := range []struct{ name, sql string }{{"a", "UPDATE orders SET x = 1"}} {
		db.Exec(step.sql)
	}
	log.Printf("SELECT * FROM logged")
	s.logger.Info("DELETE FROM logged")
	fmt.Println("DELETE FROM printed")
	msg := "UPDATE printed SET x = 1"
	fmt.Println(msg)
	errors.New("SELECT id FROM failed")
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            "?r archive file",
            "?w orders all",
            "?w sessions all",
            "w carts all",
            "w items all",
        ]
    );
}

#[test]
fn sql_without_a_database_is_nothing() {
    nothing(
        r#"package shop

type Engine struct{}

func (Engine) Query(q string) {}

func f(e Engine) {
	e.Query("SELECT * FROM orders")
	fmt.Println("SELECT * FROM orders")
	s := "SELECT * FROM orders"
	// db.Query("SELECT * FROM orders")
}
"#,
    );
    nothing(
        r#"package shop

import "database/sql"

func f(db *sql.DB) {
	db.Query("the value comes from the orders table")
	db.Exec(query)
	db.Ping()
}
"#,
    );
}

/// `r key owner` or `w key owner` of the labels and relationship types, with
/// `?` in front of what is not certain and `!` behind a fact that is sure where
/// a file describes the label.
fn graph_tables(p: &ParsedFile) -> Vec<String> {
    let mut out: Vec<String> = p
        .facts
        .iter()
        .filter(|f| f.kind == fact::DB_READ || f.kind == fact::DB_WRITE)
        .filter(|f| argus_core::schema::is_graph_name(&f.key))
        .map(|f| {
            let sure = if f.literal { "" } else { "?" };
            let access = if f.kind == fact::DB_READ { "r" } else { "w" };
            let described = if f.detail == argus_core::described::SURE {
                "!"
            } else {
                ""
            };
            format!("{sure}{access} {}{described} {}", f.key, owner(p, f))
        })
        .collect();
    out.sort();
    out
}

#[test]
fn cypher_given_to_the_neo4j_driver() {
    let p = parse(
        r#"package shop

import (
	"context"
	"database/sql"
	"testing"

	"github.com/neo4j/neo4j-go-driver/v5/neo4j"
)

const friends = `MATCH (p:Person)-[:KNOWS]->(f:Person) RETURN f.name`

func Friends(ctx context.Context, driver neo4j.DriverWithContext) {
	neo4j.ExecuteQuery(ctx, driver, friends, nil, neo4j.EagerResultTransformer)
	session := driver.NewSession(ctx, neo4j.SessionConfig{})
	session.Run(ctx, "MERGE (a:Account {id: $id})", map[string]any{"id": 1})
	session.ExecuteRead(ctx, func(tx neo4j.ManagedTransaction) (any, error) {
		return tx.Run(ctx, "MATCH (m:Movie) WHERE m.title = $title RETURN m", nil)
	})
}

func Label(ctx context.Context, tx neo4j.ManagedTransaction, label string, open bool) {
	tx.Run(ctx, "MATCH (n:"+label+")-[:OWNS]->(d:Document) RETURN d", nil)
	q := "MATCH (u:User) RETURN u"
	if open {
		q = "MATCH (i:Item) RETURN i"
	}
	tx.Run(ctx, q, nil)
}

func Others(ctx context.Context, db *sql.DB, t *testing.T, tx neo4j.ManagedTransaction) {
	db.Query("SELECT id FROM items")
	tx.Run(ctx, "Match the users to their accounts", nil)
	t.Run("MATCH (u:User) gives the users", nil)
	unused := "MATCH (x:Unused) RETURN x"
}
"#,
    );
    assert_eq!(
        graph_tables(&p),
        [
            // One of two strings.
            "?r :Item! Label",
            "?r :User! Label",
            "r :Document! Label",
            "r :Movie! Friends",
            "r :Person! Friends",
            "r [:KNOWS]! Friends",
            "r [:OWNS]! Label",
            "w :Account! Friends",
        ]
    );
    // SQL stays SQL.
    assert_eq!(tables(&p).iter().filter(|t| t.contains("items")).count(), 1);
}

#[test]
fn cypher_without_a_graph_driver_is_nothing() {
    nothing(
        r#"package shop

type Store struct{}

func (Store) Run(q string) {}

func f(s Store, session any) {
	s.Run("MATCH (u:User) RETURN u")
	session.Run(ctx, "MATCH (u:User) RETURN u")
}
"#,
    );
    let p = parse(
        r#"package shop

import "github.com/kuzudb/go-kuzu"

func load(conn *kuzu.Connection) {
	conn.Query("MATCH (u:User)-[:LIKES]->(m:Movie) RETURN m.title")
	conn.Run("MATCH (n:Note) RETURN n")
}
"#,
    );
    assert_eq!(
        graph_tables(&p),
        ["r :Movie! load", "r :User! load", "r [:LIKES]! load"]
    );
}

#[test]
fn cypher_of_driver_6_and_ladybug_and_labels_put_in_between_backticks() {
    // A label the program puts in between backticks, or glued to a name, is none
    // that is known; a suite of the project that runs a case is no driver.
    let p = parse(
        r#"package shop

import (
	"context"
	"fmt"

	"github.com/neo4j/neo4j-go-driver/v6/neo4j"
)

type Suite struct{}

func (Suite) Run(name string, f func()) {}

func Tagged(ctx context.Context, session neo4j.SessionWithContext, label string, s Suite) {
	session.Run(ctx, "MATCH (n:`"+label+"`)-[:TAGS]->(i:Item) RETURN i", nil)
	session.Run(ctx, fmt.Sprintf("MATCH (n:`Tag %s`) RETURN n", label), nil)
	session.Run(ctx, "MATCH (n:Tag_"+label+") RETURN n", nil)
	s.Run("MATCH (u:User) finds the user", func() {})
}
"#,
    );
    assert_eq!(graph_tables(&p), ["r :Item! Tagged", "r [:TAGS]! Tagged"]);
    let p = parse(
        r#"package shop

import lbug "github.com/LadybugDB/go-ladybug"

func load(conn *lbug.Connection) {
	conn.Query("MATCH (d:Document)-[:CITES]->(e:Document) RETURN e")
}
"#,
    );
    assert_eq!(graph_tables(&p), ["r :Document! load", "r [:CITES]! load"]);
}

#[test]
fn each_text_of_a_list_is_run() {
    let p = parse(
        r#"package shop

import (
	"database/sql"
	"fmt"
)

var later = []string{"DELETE FROM stock"}

const oldest = `SELECT id FROM orders ORDER BY id`

func clear(db *sql.DB, names []string) {
	for _, table := range []string{"carts", "orders"} {
		db.Exec("DELETE FROM " + table + " WHERE id = 1")
	}
	for _, s := range []string{"DELETE FROM notes WHERE id < %d", "DELETE FROM tags WHERE id < %d"} {
		db.Exec(fmt.Sprintf(s, 7))
	}
	for _, s := range later {
		db.Exec(s)
	}
	for _, name := range names {
		db.Exec("DELETE FROM " + name)
	}
}

func list(db *sql.DB) {
	ids(db, oldest)
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            "?r orders list",
            "?w stock clear",
            "w carts clear",
            "w notes clear",
            "w orders clear",
            "w tags clear",
        ]
    );
    let p = parse(
        r#"package shop

import "github.com/gin-gonic/gin"

func main() {
	r := gin.New()
	for _, path := range []string{"/a", "/b"} {
		r.GET(path, list)
	}
	for _, method := range []string{"GET", "POST"} {
		r.Handle(method, "/c", list)
	}
	for _, x := range routes {
		r.Handle(x.method, "/d", list)
		r.GET(x.path, list)
	}
}
"#,
    );
    assert_eq!(
        routes(&p),
        [
            "GET /a main list",
            "GET /b main list",
            "GET /c main list",
            "POST /c main list",
            "?ANY /d main list",
            "?GET ${x.path} main list",
        ]
    );
}

#[test]
fn a_database_from_another_file_of_the_package_is_not_certain() {
    let p = parse(
        r#"package shop

import "context"

func (s *Store) Drop(ctx context.Context) {
	s.db.ExecContext(ctx, "DELETE FROM carts WHERE id = ?", 1)
	tx := s.begin()
	database.DB.QueryRow(`SELECT id FROM orders`).Scan(&id)
	s.search.Query("SELECT id FROM documents")
	s.db.Query("not a statement")
	s.db.Run("DELETE FROM nope")
	s.db.Find(&users)
}
"#,
    );
    assert_eq!(tables(&p), ["?r orders Drop", "?w carts Drop"]);
}

#[test]
fn squirrel_builders() {
    let p = parse(
        r#"package shop

import sq "github.com/Masterminds/squirrel"

const orders = "orders"

func f() {
	sq.Select("id", "name").From("users u").LeftJoin("emails e ON e.user_id = u.id").Where(sq.Eq{"id": 1}).ToSql()
	psql := sq.StatementBuilder.PlaceholderFormat(sq.Dollar)
	psql.Insert(orders).Columns("id").Values(1)
	psql.Update("stock").Set("n", 1)
	sq.Delete("").From("carts")
	sq.Delete(table)
}
"#,
    );
    assert_eq!(
        tables(&p),
        ["r emails f", "r users f", "w carts f", "w orders f", "w stock f"]
    );
}

// ---------------------------------------------------------------------------
// GORM and its relatives
// ---------------------------------------------------------------------------

#[test]
fn gorm_calls_name_the_class() {
    let p = parse(
        r#"package shop

import "gorm.io/gorm"

type Repo struct{ db *gorm.DB }

func (r *Repo) read(id uint) ([]Order, error) {
	var orders []Order
	var user models.User
	item := &Item{}
	r.db.Find(&orders)
	r.db.WithContext(ctx).Where("id = ?", id).Preload("Items").First(&user)
	r.db.Last(item)
	var n int64
	r.db.Model(&Cart{}).Where("open").Count(&n)
	r.db.Table("stock").Where("n > 0").Find(&orders)
	r.db.Model(&Cart{}).Select("id").Find(&ids)
	return orders, nil
}

func (r *Repo) write(o *Order, anything interface{}) {
	r.db.Create(o)
	r.db.Save(&User{Name: "x"})
	r.db.Model(&Cart{}).Where("id = ?", 1).Updates(map[string]interface{}{"a": 1})
	r.db.Delete(&Item{}, 1)
	r.db.Save(anything)
	r.db.FirstOrCreate(&Tag{}, 1)
	r.db.Transaction(func(tx *gorm.DB) error {
		return tx.CreateInBatches(&[]Log{}, 10).Error
	})
}

func raw(db *gorm.DB) {
	db.Raw("SELECT * FROM refunds").Scan(&rows)
	db.Exec("UPDATE invoices SET x = 1")
	db.Model(&Order{}).Joins("LEFT JOIN emails ON emails.id = orders.id").Joins("Company").Scan(&out)
	db.AutoMigrate(&User{}, &Order{})
	db.Model(&user).Association("Roles").Find(&roles)
	query := db.Model(&Visit{})
	if x {
		query = query.Where("a")
	}
	query.Find(&result)
	var parts []Part
	var labels []Label
	db.Model(&user).Association("Parts").Find(&parts)
	db.Model(&user).Association("Labels").Append(&labels)
	db.Model(&Visit{}).Related(&labels, "Labels")
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            "r <Cart> read",
            "r <Cart> read",
            "r <Item> read",
            "r <Label> raw",
            "r <Order> raw",
            "r <Order> read",
            "r <Order>.Company raw",
            "r <Part> raw",
            "r <Tag> write",
            "r <Visit> raw",
            "r <models.User> read",
            "r <models.User>.Items read",
            "r emails raw",
            "r refunds raw",
            "r stock read",
            "w <Cart> write",
            "w <Item> write",
            "w <Log> write",
            "w <Order> write",
            "w <Tag> write",
            "w <User> write",
            "w invoices raw",
        ]
    );
}

#[test]
fn gorm_behind_a_function_of_another_package() {
    let p = parse(
        r#"package shop

import (
	"errors"
	"gorm.io/gorm"
)

func f(service *OrderService, store database.Store) error {
	db := common.GetDB()
	var model Order
	db.Where(condition).First(&model)
	db.Create(&model)
	database.DB.Delete(&model)
	service.Create(&model)
	service.repo.Save(&model)
	if err := store.Find(&model); errors.Is(err, gorm.ErrRecordNotFound) {
		return err
	}
	return nil
}

func generic[T any](db *gorm.DB) {
	var t T
	db.First(&t)
	var count int
	db.Find(&count)
}
"#,
    );
    assert_eq!(tables(&p), ["r <Order> f", "w <Order> f", "w <Order> f"]);
}

#[test]
fn the_names_of_gorm_without_gorm_are_nothing() {
    nothing(
        r#"package shop

func f(db Store) {
	var users []User
	db.Find(&users)
	db.Where("id = 1").First(&users)
	db.Create(&User{})
	db.Table("users").Find(&users)
}
"#,
    );
}

#[test]
fn bun_and_xorm_queries() {
    let p = parse(
        r#"package shop

import (
	"github.com/uptrace/bun"
	"xorm.io/xorm"
)

func a(db *bun.DB) {
	var users []User
	db.NewSelect().Model(&users).Where("id = 1").Scan(ctx)
	db.NewInsert().Model(&Order{}).Exec(ctx)
	db.NewDelete().Model((*Cart)(nil)).Exec(ctx)
	db.NewUpdate().Table("stock").Exec(ctx)
	db.NewCreateTable().Model((*Nope)(nil)).Exec(ctx)
}

func b(engine *xorm.Engine) {
	user := new(User)
	engine.ID(1).Get(user)
	engine.Where("x").Find(&orders)
	engine.Insert(&Order{})
	engine.Table("stock").Count()
	engine.Sync(new(Nope))
}
"#,
    );
    assert_eq!(
        tables(&p),
        [
            "r <User> a",
            "r <User> b",
            "r stock b",
            "w <Cart> a",
            "w <Order> a",
            "w <Order> b",
            "w stock a",
        ]
    );
}

#[test]
fn a_gorm_model_is_a_table() {
    let p = parse(
        r#"package shop

import (
	"database/sql"
	"time"

	"gorm.io/gorm"
)

type Customer struct {
	ID        uint           `gorm:"primaryKey"`
	Name      string         `json:"name" gorm:"column:full_name;type:varchar(100);not null;default:'x'"`
	Email     string         `gorm:"uniqueIndex"`
	Phone     *string        `gorm:"size:20;index:idx_contact,priority:2"`
	City      string         `gorm:"index:idx_contact,priority:1"`
	Born      sql.NullTime
	HomeURL   string         `gorm:"unique;comment:where they live"`
	Age       int            `gorm:"check:age > 13"`
	CreatedAt time.Time
	Secret    string         `gorm:"-"`
	hidden    string
}

func (Customer) TableName() string { return "people" }

type OrderLine struct {
	gorm.Model
	CustomerID uint
	Customer   Customer `gorm:"constraint:OnUpdate:CASCADE,OnDelete:SET NULL;"`
	ProductRef uint
	Product    shop.Product `gorm:"foreignKey:ProductRef;references:Code"`
	Status     Status
}

type Status string

type plain struct {
	Name string `json:"name"`
}
"#,
    );
    let (site, people) = table(&p, "people");
    assert!(site.certain);
    assert_eq!(site.source, SchemaSource::Model);
    assert_eq!(people.type_name, "Customer");
    assert_eq!(
        p.symbols.iter().find(|s| s.id == site.symbol_id).unwrap().name,
        "Customer"
    );
    let names: Vec<&str> = people.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "id",
            "full_name",
            "email",
            "phone",
            "city",
            "born",
            "home_url",
            "age",
            "created_at"
        ]
    );
    let id = column(people, "id");
    assert_eq!((id.nullable, id.generated, id.certain), (Some(false), true, false));
    assert_eq!((id.field.as_str(), id.data_type.as_str(), id.line), ("ID", "uint", 11));
    let name = column(people, "full_name");
    assert_eq!((name.nullable, name.certain), (Some(false), true));
    assert_eq!(
        (name.data_type.as_str(), name.default.as_deref()),
        ("varchar(100)", Some("'x'"))
    );
    assert_eq!(column(people, "phone").nullable, Some(true));
    assert_eq!(column(people, "phone").data_type, "string(20)");
    assert_eq!(column(people, "born").nullable, Some(true));
    assert_eq!(column(people, "created_at").data_type, "time.Time");
    assert_eq!(column(people, "created_at").nullable, None);
    assert_eq!(column(people, "home_url").comment, "where they live");
    assert_eq!(
        keys(people),
        [
            "primary (id)",
            "unique (email)",
            "index idx_contact(city,phone)",
            "unique (home_url)",
            "check () if age > 13",
        ]
    );

    let (site, lines) = table(&p, "order_lines");
    assert!(!site.certain, "the name is made from the name of the struct");
    assert_eq!(lines.includes, ["gorm.Model"]);
    let names: Vec<&str> = lines.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["customer_id", "product_ref", "status"]);
    assert_eq!(
        keys(lines),
        [
            "foreign? (customer_id) -> <Customer>() on delete set null",
            "foreign (product_ref) -> <shop.Product>(code)",
        ]
    );

    let mixins: Vec<(&str, Vec<&str>)> = p
        .schema
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::Mixin { type_name, columns, .. } => {
                Some((type_name.as_str(), columns.iter().map(|c| c.name.as_str()).collect()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        mixins,
        [("gorm.Model", vec!["id", "created_at", "updated_at", "deleted_at"])]
    );
    assert_eq!(created(&p).len(), 2);

    let models: Vec<(String, &str, bool)> = p
        .facts
        .iter()
        .filter(|f| f.kind == fact::TABLE_MODEL)
        .map(|f| (owner(&p, f), f.key.as_str(), f.literal))
        .collect();
    assert_eq!(
        models,
        [
            ("Customer".to_string(), "people", true),
            ("OrderLine".to_string(), "order_lines", false)
        ]
    );
}

#[test]
fn gorm_relations_embedding_and_join_tables() {
    let p = parse(
        r#"package shop

import "gorm.io/gorm"

const tags = "labels"

type Base struct {
	ID string `gorm:"type:uuid;primary_key"`
}

type Address struct {
	Street string
	City   string `gorm:"column:town"`
}

type Article struct {
	Base
	common.Audit
	Home     Address   `gorm:"embedded;embeddedPrefix:home_"`
	Work     Address   `gorm:"embedded"`
	Tags     []Tag     `gorm:"many2many:article_tags;"`
	Comments []Comment `gorm:"ForeignKey:ArticleID"`
	Friends  []*Article `gorm:"many2many:article_friends"`
	Extra    datatypes.JSON
	Raw      []byte
	Notes    []shop.Note
	Cover    Picture `gorm:"foreignKey:ArticleRef;references:ID;constraint:OnDelete:CASCADE"`
}

type Tag struct {
	gorm.Model
	Name string `gorm:"unique_index"`
}

func (t *Tag) TableName() string { return tags }

type Comment struct {
	gorm.Model
	ArticleID string
	Body      string `gorm:"size:2048"`
}
"#,
    );
    let (_, article) = table(&p, "articles");
    let names: Vec<&str> = article.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["home_street", "home_town", "extra", "raw"]);
    assert_eq!(article.includes, ["Base", "common.Audit", "Address"]);
    assert_eq!(column(article, "raw").data_type, "[]byte");

    let (site, labels) = table(&p, "labels");
    assert!(site.certain);
    assert_eq!(labels.type_name, "Tag");
    assert_eq!(keys(labels), ["unique (name)"]);

    let (site, join) = table(&p, "article_tags");
    assert!(site.certain, "the tag writes the name");
    assert_eq!(
        keys(join),
        [
            "primary? (article_id,tag_id)",
            "foreign? (article_id) -> <Article>()",
            "foreign? (tag_id) -> <Tag>()",
        ]
    );
    let (_, friends) = table(&p, "article_friends");
    assert_eq!(keys(friends)[0], "primary? (article_id,friend_id)");

    // The table of the other struct has the key, in whatever file that is.
    let (_, comments) = table(&p, "comments");
    assert!(keys(comments).is_empty());
    let given: Vec<(&str, String)> = p
        .schema
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::OfType {
                type_name,
                columns,
                keys,
            } => {
                assert!(s.certain && columns.is_empty() && keys.len() == 1 && keys[0].line > 0);
                Some((type_name.as_str(), key_text(&keys[0])))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        given,
        [
            ("Comment", "foreign (ArticleID) -> <Article>()".to_string()),
            ("shop.Note", "foreign? (ArticleID) -> <Article>()".to_string()),
            (
                "Picture",
                "foreign (ArticleRef) -> <Article>(id) on delete cascade".to_string()
            ),
        ]
    );

    let mut names: Vec<&str> = created(&p).iter().map(|(_, t)| t.name.as_str()).collect();
    names.sort();
    // `Base` and `Address` only give their columns away.
    assert_eq!(
        names,
        ["article_friends", "article_tags", "articles", "comments", "labels"]
    );
}

#[test]
fn names_follow_the_rules_of_gorm() {
    let p = parse(
        r#"package shop

type UserID struct { X int `gorm:"index"` }
type HTTPServer struct { X int `gorm:"index"` }
type Category struct { X int `gorm:"index"` }
type OrderStatus struct { X int `gorm:"index"` }
type Person struct { X int `gorm:"index"` }
type Box struct { X int `gorm:"index"` }
type News struct { X int `gorm:"index"` }
type Equipment struct { X int `gorm:"index"` }
type Day struct {
	HTMLBody  string `gorm:"index"`
	SKUCode   string
	Utf8Name  string
	APIKeyV2  string
}
"#,
    );
    let names: Vec<&str> = created(&p).iter().map(|(_, t)| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "user_ids",
            "http_servers",
            "categories",
            "order_statuses",
            "people",
            "boxes",
            "news",
            "equipment",
            "days"
        ]
    );
    let (_, day) = table(&p, "days");
    let columns: Vec<&str> = day.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["html_body", "sku_code", "utf8_name", "api_key_v2"]);
}

#[test]
fn what_a_model_relates_to_and_what_is_stored_has_a_table() {
    let p = parse(
        r#"package shop

import "gorm.io/gorm"

type Order struct {
	gorm.Model
	CompanyID int
	Company   Company
	Labels    []Label `gorm:"many2many:OrderLabel"`
	Extra     Extra   `gorm:"-"`
}

type Company struct {
	ID   int
	Name string
}

type Label struct{ ID int }

type Extra struct{ ID int }

type Note struct {
	ID   int
	Body string
}

type Row struct{ Body string }

func f(db *gorm.DB) {
	db.Create(&Note{})
	var rows []Row
	db.Model(&Note{}).Find(&rows)
	db.Table("notes").Find(&rows)
}
"#,
    );
    let names: Vec<(&str, bool)> = created(&p).iter().map(|(s, t)| (t.name.as_str(), s.certain)).collect();
    assert_eq!(
        names,
        [
            ("orders", false),
            ("order_labels", false),
            ("companies", false),
            ("labels", false),
            ("notes", false),
        ]
    );
}

#[test]
fn a_struct_for_the_rows_of_a_query_is_no_table() {
    let p = parse(
        r#"package shop

import "gorm.io/gorm"

type Total struct {
	Name  string `gorm:"column:name"`
	Total int    `gorm:"column:total"`
}

type Sum struct {
	Name string `gorm:"size:10"`
}

type Stock struct {
	Product string `gorm:"size:10"`
}

type Team struct {
	ID      int64 `bun:"id,pk"`
	Members []Member `bun:"rel:has-many,join:id=team_id"`
}

type MemberRow struct {
	Name string `bun:"name"`
}

func f(db *gorm.DB) {
	var totals []Total
	var sum Sum
	db.Table("orders").Select("name, sum(x) as total").Group("name").Scan(&totals)
	db.Raw("SELECT name FROM orders").Scan(&sum)
}
"#,
    );
    let names: Vec<&str> = created(&p).iter().map(|(_, t)| t.name.as_str()).collect();
    assert_eq!(names, ["stocks", "teams"]);
    assert_eq!(tables(&p), ["r orders f", "r orders f"]);
}

#[test]
fn the_name_a_model_gives_itself() {
    let p = parse(
        r#"package shop

import "gorm.io/gorm"

type Item struct{ gorm.Model }

func (Item) TableName() string { return `"shop"."items"` }

type Moving struct{ gorm.Model }

func (m Moving) TableName() string {
	if m.ID > 1 {
		return "moving_a"
	}
	return "moving_b"
}
"#,
    );
    let names: Vec<(&str, bool)> = created(&p).iter().map(|(s, t)| (t.name.as_str(), s.certain)).collect();
    assert_eq!(names, [("shop.items", true), ("${Moving.TableName()}", false)]);
    // A name that is not known is no name.
    let models = of_kind(&p, &[fact::TABLE_MODEL]);
    assert_eq!(models, ["table_model  shop.items Item"]);
}

#[test]
fn a_type_of_another_file_may_be_a_column_or_a_relation() {
    let p = parse(
        r#"package shop

type Order struct {
	ID     uint `gorm:"primaryKey"`
	Status Status
	Owner  User
	OwnerID uint
	Kind   kinds.Kind `gorm:"type:smallint"`
}
"#,
    );
    let (_, order) = table(&p, "orders");
    let names: Vec<&str> = order.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "status", "owner_id", "kind"]);
    let unread: Vec<(&str, &str)> = p
        .schema
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::Unread { table, why } => Some((table.as_str(), why.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].0, "orders");
    assert!(unread[0].1.contains("Status"), "{}", unread[0].1);
    assert!(!unread[0].1.contains("Kind"), "{}", unread[0].1);
}

#[test]
fn bun_and_xorm_models() {
    let p = parse(
        r#"package shop

type User struct {
	bun.BaseModel `bun:"table:users,alias:u"`

	ID    int64   `bun:"id,pk,autoincrement"`
	Name  string  `bun:"name,notnull,type:varchar(50)"`
	Email *string `bun:",unique"`
	Team  *Team   `bun:"rel:belongs-to,join:team_id=id"`
	Teams []Team  `bun:"rel:has-many,join:id=user_id"`
	Skip  string  `bun:"-"`
}

type Account struct {
	Id      int64  `xorm:"pk autoincr"`
	Name    string `xorm:"varchar(25) notnull unique 'user_name'"`
	Balance int    `xorm:"default 0 index"`
	Extra   string `xorm:"-"`
}
"#,
    );
    let (site, users) = table(&p, "users");
    assert!(site.certain);
    let names: Vec<&str> = users.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "email"]);
    assert!(column(users, "id").generated);
    assert_eq!(column(users, "name").data_type, "varchar(50)");
    assert_eq!(column(users, "name").nullable, Some(false));
    assert_eq!(column(users, "email").nullable, Some(true));
    assert_eq!(
        keys(users),
        ["primary (id)", "unique (email)", "foreign? (team_id) -> <Team>(id)"]
    );
    let (site, account) = table(&p, "account");
    assert!(!site.certain);
    let names: Vec<&str> = account.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "user_name", "balance"]);
    assert_eq!(column(account, "user_name").data_type, "varchar(25)");
    assert_eq!(column(account, "balance").default.as_deref(), Some("0"));
    assert_eq!(keys(account), ["primary (id)", "unique (user_name)", "index (balance)"]);
}

#[test]
fn a_struct_without_a_mapper_is_no_table() {
    nothing(
        r#"package shop

type Request struct {
	ID   uint   `json:"id" db:"id"`
	Name string `json:"name" validate:"required"`
}

func (Request) TableName() string { return "requests" }

// type Order struct { gorm.Model }
var text = "type Order struct { ID uint `gorm:\"primaryKey\"` }"
"#,
    );
}

// ---------------------------------------------------------------------------
// HTTP calls and queues
// ---------------------------------------------------------------------------

#[test]
fn http_calls() {
    let p = parse(
        r#"package shop

import (
	"fmt"
	"net/http"

	"github.com/go-resty/resty/v2"
)

const base = "https://billing.example.com"

type Client struct {
	http *http.Client
	url  string
}

func (c *Client) calls(id string) {
	http.Get("https://stock.example.com/items")
	http.Post(base+"/invoices", "application/json", nil)
	http.NewRequest("DELETE", fmt.Sprintf("%s/orders/%s", c.url, id), nil)
	http.NewRequestWithContext(ctx, http.MethodPut, c.url+"/orders/"+id, nil)
	http.NewRequest(method, "https://any.example.com/x", nil)
	c.http.Get(base + "/ping")
	http.Get(c.url)
	http.NewRequest("GET", endpoint.String(), nil)
}

func rest() {
	client := resty.New()
	client.SetBaseURL(base)
	client.R().SetBody(x).Post("/refunds")
	resty.New().R().Get("https://stock.example.com/all")
}

func rested(client *resty.Client) {
	client.R().Delete("/refunds/1")
}

func server(w http.ResponseWriter, r *http.Request) {
	r.Header.Get("https://nope.example.com")
	cache.Get("https://nope.example.com")
}
"#,
    );
    assert_eq!(
        calls(&p),
        [
            "GET https://stock.example.com/items calls",
            "POST https://billing.example.com/invoices calls",
            "?DELETE ${c.url}/orders/${id} calls",
            "?PUT ${c.url}/orders/${id} calls",
            "ANY https://any.example.com/x calls",
            "GET https://billing.example.com/ping calls",
            "POST https://billing.example.com/refunds rest",
            "GET https://stock.example.com/all rest",
            "?DELETE /refunds/1 rested",
        ]
    );
}

#[test]
fn queues_of_four_libraries() {
    let p = parse(
        r#"package shop

import (
	"github.com/IBM/sarama"
	"github.com/nats-io/nats.go"
	amqp "github.com/rabbitmq/amqp091-go"
	"github.com/segmentio/kafka-go"
)

const topic = "orders"

func onPaid(m *nats.Msg) {}

func kafkas() {
	w := &kafka.Writer{Addr: addr, Topic: topic}
	r := kafka.NewReader(kafka.ReaderConfig{Brokers: b, GroupID: "g", Topic: "payments"})
	w.WriteMessages(ctx, kafka.Message{Topic: "refunds", Value: v})
	kafka.NewWriter(kafka.WriterConfig{Topic: cfg.Topic})
	producer.SendMessage(&sarama.ProducerMessage{Topic: "stock", Value: v})
	consumer.ConsumePartition("stock", 0, sarama.OffsetNewest)
	group.Consume(ctx, []string{"a", "b"}, handler)
}

func natses() {
	nc, _ := nats.Connect(nats.DefaultURL)
	nc.Publish("order.created", data)
	nc.Subscribe("order.paid", onPaid)
	nc.QueueSubscribe("order.sent", "workers", func(m *nats.Msg) {})
	bus.Publish("order.lost", data)
}

func rabbits(conn *amqp.Connection) {
	ch, _ := conn.Channel()
	q, _ := ch.QueueDeclare("mails", false, false, false, false, nil)
	ch.Publish("", q.Name, false, false, amqp.Publishing{})
	ch.PublishWithContext(ctx, "events", "order.created", false, false, amqp.Publishing{})
	ch.Consume("jobs", "", true, false, false, false, nil)
	ch.Consume(q.Name, "", true, false, false, false, nil)
}
"#,
    );
    assert_eq!(
        queues(&p),
        [
            "publish topic orders kafkas",
            "consume topic payments kafkas",
            "publish topic refunds kafkas",
            "publish topic stock kafkas",
            "?consume topic stock kafkas",
            "?consume topic a kafkas",
            "?consume topic b kafkas",
            "publish topic order.created natses",
            "consume topic order.paid onPaid",
            "consume topic order.sent natses",
            "?publish topic order.lost natses",
            "publish queue mails rabbits",
            "publish exchange events rabbits",
            "consume queue jobs rabbits",
            "consume queue mails rabbits",
        ]
    );
}

#[test]
fn the_names_of_queues_without_a_library_are_nothing() {
    nothing(
        r#"package shop

func f() {
	bus.Publish("order.created", data)
	bus.Subscribe("order.created", handler)
	ch.Consume("jobs", "", true, false, false, false, nil)
	w := Writer{Topic: "orders"}
	http.Get("https://example.com/x")
}
"#,
    );
}

// ---------------------------------------------------------------------------
// Odd files
// ---------------------------------------------------------------------------

#[test]
fn a_broken_or_deep_file_is_read_without_harm() {
    for src in [
        "package shop\nimport \"net/http\"\nfunc main() { http.HandleFunc(\"/x\", ",
        "package shop\nimport \"database/sql\"\nfunc f( { db.Query( }",
        "import \"gorm.io/gorm\"\ntype struct { gorm.Model }\ntype X struct { A `gorm:\"column:\"` }",
        "\u{feff}package shop\nimport \"net/http\"\nvar x = http.HandleFunc(\"\\u12\", \"\\\")",
        "import . \"github.com/gin-gonic/gin\"\nfunc f() { Default().GET() }",
    ] {
        parse(src);
    }
    let deep = 20_000;
    for body in [
        format!("{}1{}", "(".repeat(deep), ")".repeat(deep)),
        format!("{}1{}", "f(".repeat(deep), ")".repeat(deep)),
        format!("\"a\"{}", " + \"b\"".repeat(deep)),
        // The calls of a chain are read by the reader of all languages too, which
        // takes a chain apart once for each of its calls.
        format!("r{}", ".Group(\"/a\")".repeat(1_500)),
        format!("func() {{ x := {} }}", "a.".repeat(deep) + "b"),
        format!("{}h{}", "http.StripPrefix(\"/a\", ".repeat(5_000), ")".repeat(5_000)),
        format!("{}1{}", "[]int{".repeat(2_000), "}".repeat(2_000)),
    ] {
        parse(&format!(
            "package shop\nimport (\"github.com/gin-gonic/gin\"; \"net/http\")\nfunc f() {{ r := gin.New(); _ = {body} }}"
        ));
    }
    let blocks = format!(
        "package shop\nimport \"database/sql\"\nfunc f() {{ {} db.Exec(\"DELETE FROM carts\") {} }}",
        "if a { ".repeat(5_000),
        "}".repeat(5_000)
    );
    assert_eq!(tables(&parse(&blocks)), ["w carts f"]);
}

#[test]
fn a_router_that_mounts_itself_ends() {
    let p = parse(
        r#"package shop

import "github.com/go-chi/chi/v5"

func main() {
	a := chi.NewRouter()
	b := chi.NewRouter()
	a.Get("/x", list)
	a.Mount("/b", b)
	b.Mount("/a", a)
	a.Mount("/a", a)
}
"#,
    );
    assert!(!routes(&p).is_empty());
}

#[test]
fn a_function_that_drops_a_table_need_not_run() {
    let src = r#"package shop

import "database/sql"

func Setup(db *sql.DB) { db.Exec("CREATE TABLE IF NOT EXISTS shelves (id INTEGER PRIMARY KEY, label TEXT)") }

func Reset(db *sql.DB) {
	db.Exec("DROP TABLE shelves")
	db.Exec("ALTER TABLE boxes DROP COLUMN label")
}
"#;
    let certain = |p: ParsedFile| p.schema.iter().map(|site| site.certain).collect::<Vec<_>>();
    assert_eq!(certain(parse(src)), [true, false, false]);
    // Of a migration it is known that all of it runs.
    assert_eq!(certain(parse(&src.replace("Reset", "MigrateTo2"))), [true, true, true]);
    assert_eq!(certain(parse_as("shop/migrations/m2.go", src)), [true, true, true]);
}

const MODELS: &str = r#"package models

import (
	"example.com/shop/people"
	"gorm.io/gorm"
)

type Book struct {
	gorm.Model
	Title    string
	Author   Author
	AuthorID uint
	Tags     []Tag  `gorm:"many2many:book_tags;"`
	Copies   []Copy `gorm:"foreignKey:BookID"`
	Labels   []Label `gorm:"many2many:BookLabel"`
}

func (Book) TableName() string { return "books" }

type Author struct {
	gorm.Model
	Person   people.Person
	PersonID uint
}

func (Author) TableName() string { return "authors" }

type Tag struct {
	gorm.Model
	Name string
}

func (Tag) TableName() string { return "tags" }

type Copy struct {
	gorm.Model
	BookID uint
	Shelf  string
}

func (Copy) TableName() string { return "copies" }

type Label struct {
	gorm.Model
	Text string
}
"#;

const PEOPLE: &str = r#"package people

import "gorm.io/gorm"

type Person struct {
	gorm.Model
	Name string
}

func (Person) TableName() string { return "people" }
"#;

/// The fields that a query names lead to tables, also when the models are in
/// other packages.
#[test]
fn the_fields_a_query_loads_lead_to_their_tables() {
    let store = r#"package store

import (
	"example.com/shop/models"
	"gorm.io/gorm"
	"gorm.io/gorm/clause"
)

type Store struct{ db *gorm.DB }

func (s *Store) one(id uint) models.Book {
	var book models.Book
	s.db.Preload("Author.Person").Preload("Tags").Where("id = ?", id).First(&book)
	return book
}

func (s *Store) joined() []models.Book {
	var books []models.Book
	query := s.db.Model(&models.Book{})
	if open {
		query = query.Preload("Copies", "shelf = ?", "a")
	}
	query.Joins("Author").Find(&books)
	return books
}

func (s *Store) count() (n int64) {
	s.db.Model(&models.Book{}).Preload("Tags").Joins("Author").Count(&n)
	return
}

func (s *Store) all() (books []models.Book) {
	s.db.Preload(clause.Associations).Find(&books)
	return
}

func (s *Store) nested(books []models.Book) {
	s.db.Preload("Author." + clause.Associations).Find(&books)
}

func (s *Store) copies(book *models.Book) {
	s.db.Model(book).Association("Copies").Find(&book.Copies)
}

func (s *Store) retag(book *models.Book, tags []models.Tag) {
	s.db.Model(book).Association("Tags").Replace(tags)
}

func (s *Store) move(book *models.Book, author *models.Author) {
	s.db.Model(book).Association("Author").Append(author)
	s.db.Model(book).Association("Copies").Clear()
}

// No such field, a name that is not known, and a model nobody knows.
func (s *Store) nothing(name string, any interface{}) {
	var tags []models.Tag
	s.db.Preload("Owner").Preload(name).Find(&tags)
	s.db.Preload("Tags").Find(any)
}
"#;
    let files = [
        ("shop/models/book.go", MODELS),
        ("shop/people/person.go", PEOPLE),
        ("shop/store/store.go", store),
    ];
    let found = used(&files);
    let of = |name: &str| -> Vec<String> {
        let end = format!(" {name}");
        let lines = found.iter().filter_map(|f| f.strip_suffix(&end));
        lines.map(|f| f.trim_start_matches('?').to_string()).collect()
    };
    let sorted = |names: &[&str]| -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        names.sort();
        names
    };
    let check = |name: &str, expected: &[&str]| {
        let mut found = of(name);
        found.sort();
        assert_eq!(found, sorted(expected), "{name}");
    };
    check("one", &["r books", "r authors", "r people", "r tags", "r book_tags"]);
    check("joined", &["r books", "r authors", "r copies"]);
    check("count", &["r books", "r authors"]);
    check(
        "all",
        &[
            "r books",
            "r authors",
            "r tags",
            "r book_tags",
            "r copies",
            "r labels",
            "r book_labels",
        ],
    );
    check("nested", &["r books", "r authors", "r people"]);
    check("copies", &["r copies"]);
    check("retag", &["w book_tags"]);
    check("move", &["w books", "w copies"]);
    check("nothing", &["r tags"]);
    // The name of the last one is made by a rule.
    let guessed = |line: &str| found.contains(&format!("?{line}"));
    assert!(guessed("r book_labels all") && guessed("r labels all"), "{found:?}");
}

/// In one file everything is written, so nothing is a guess.
#[test]
fn the_fields_of_a_model_of_the_same_file_are_certain() {
    let src = format!(
        "{}{}",
        MODELS
            .replace("people.Person\n", "Tag\n")
            .replace("\"example.com/shop/people\"\n", "\n"),
        r#"
func load(db *gorm.DB) (book Book) {
	db.Preload("Author.Person").Preload("Tags").First(&book)
	return
}
"#
    );
    let found = used(&[("shop/models/book.go", &src)]);
    assert_eq!(
        found,
        ["r authors load", "r book_tags load", "r books load", "r tags load"]
    );
}
