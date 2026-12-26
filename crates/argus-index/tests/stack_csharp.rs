//! What the C# reader takes from ASP.NET Core, Entity Framework, Dapper,
//! HttpClient, Refit and the message libraries, and what it must leave alone.

use argus_core::schema::{ColumnDef, Key, KeyKind, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{fact, ParsedFile};

fn parse_at(path: &str, src: &str) -> ParsedFile {
    argus_index::parse_file(path, "svc", src.as_bytes(), "h")
        .unwrap()
        .unwrap()
}

fn parse(src: &str) -> ParsedFile {
    parse_at("App.cs", src)
}

/// The facts of some kinds, each as `METHOD key [owner] -> target`, with a `?`
/// at the end when it is not certain.
fn of_kinds(parsed: &ParsedFile, kinds: &[&str]) -> Vec<String> {
    let owner = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id);
        symbol.map_or("<unknown symbol>", |s| {
            s.qualified_name.strip_prefix("App.").unwrap_or(&s.qualified_name)
        })
    };
    let shown = parsed.facts.iter().filter(|f| kinds.contains(&f.kind.as_str()));
    shown
        .map(|f| {
            let about = if f.target.is_empty() {
                String::new()
            } else {
                format!(" -> {}", f.target)
            };
            let sure = if f.literal { "" } else { " ?" };
            format!("{} {} [{}]{about}{sure}", f.detail, f.key, owner(&f.symbol_id))
                .trim_start()
                .to_string()
        })
        .collect()
}

fn routes(src: &str) -> Vec<String> {
    of_kinds(&parse(src), &[fact::API_EXPOSE])
}

fn mounts(src: &str) -> Vec<String> {
    of_kinds(&parse(src), &[fact::API_MOUNT])
}

fn requests(src: &str) -> Vec<String> {
    of_kinds(&parse(src), &[fact::API_CALL])
}

fn models(src: &str) -> Vec<String> {
    of_kinds(&parse(src), &[fact::TABLE_MODEL])
}

/// Reads and writes, with `read` or `write` in front.
fn data(src: &str) -> Vec<String> {
    let parsed = parse(src);
    let mut all = Vec::new();
    for f in &parsed.facts {
        let what = match f.kind.as_str() {
            fact::DB_READ => "read",
            fact::DB_WRITE => "write",
            _ => continue,
        };
        let one = ParsedFile {
            symbols: parsed.symbols.clone(),
            facts: vec![f.clone()],
            ..ParsedFile::default()
        };
        all.push(format!("{what} {}", of_kinds(&one, &[f.kind.as_str()])[0]));
    }
    all
}

fn queues(src: &str) -> Vec<String> {
    let parsed = parse(src);
    let publish = of_kinds(&parsed, &[fact::QUEUE_PUBLISH]);
    let consume = of_kinds(&parsed, &[fact::QUEUE_CONSUME]);
    let publish = publish.iter().map(|f| format!("publish {f}"));
    publish.chain(consume.iter().map(|f| format!("consume {f}"))).collect()
}

/// Every fact and site of the reader. What a class extends, what it has and what a
/// name means are none of its.
fn anything(parsed: &ParsedFile) -> Vec<String> {
    let of_others = [
        fact::RATIONALE,
        fact::INHERITS,
        fact::BOUND,
        fact::TYPED,
        fact::FIELD,
        fact::MEMBERS,
        fact::REFERENCE,
        fact::RETURNS,
    ];
    let facts = parsed.facts.iter().filter(|f| !of_others.contains(&f.kind.as_str()));
    let facts = facts.map(|f| format!("{} {} {}", f.kind, f.detail, f.key));
    facts
        .chain(parsed.schema.iter().map(|s| format!("{:?}", s.op)))
        .collect()
}

fn table<'p>(parsed: &'p ParsedFile, name: &str) -> (&'p SchemaSite, &'p TableDef) {
    let mut found = parsed.schema.iter().filter_map(|s| match &s.op {
        SchemaOp::CreateTable(t) if t.name == name => Some((s, t)),
        _ => None,
    });
    let first = found
        .next()
        .unwrap_or_else(|| panic!("no table {name} in {:#?}", parsed.schema));
    assert!(found.next().is_none(), "two tables {name}");
    first
}

fn mixin<'p>(parsed: &'p ParsedFile, name: &str) -> (&'p [ColumnDef], &'p [Key], &'p [String]) {
    let found = parsed.schema.iter().find_map(|s| match &s.op {
        SchemaOp::Mixin {
            type_name,
            columns,
            keys,
            includes,
            ..
        } if type_name == name => Some((columns.as_slice(), keys.as_slice(), includes.as_slice())),
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no mixin {name} in {:#?}", parsed.schema))
}

/// `name type null|not null|- [field] [=default] [generated]`, with a `?` after
/// a name that is made from the field's.
fn column(c: &ColumnDef) -> String {
    let mut out = format!("{}{}", c.name, if c.certain { "" } else { "?" });
    out += &format!(" {}", if c.data_type.is_empty() { "-" } else { &c.data_type });
    out += match c.nullable {
        Some(true) => " null",
        Some(false) => " not null",
        None => " -",
    };
    if !c.field.is_empty() {
        out += &format!(" <{}>", c.field);
    }
    if let Some(d) = &c.default {
        out += &format!(" ={d}");
    }
    if c.generated {
        out += " generated";
    }
    out
}

fn columns(columns: &[ColumnDef]) -> Vec<String> {
    columns.iter().map(column).collect()
}

/// `primary name(a, b)`, `foreign name(a) -> table(b) on delete cascade`.
fn key(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let guessed = if k.guessed { "?" } else { "" };
    let mut out = format!("{kind}{guessed} {}({})", k.name, k.columns.join(", "));
    if let Some(to) = &k.to {
        let class = if to.by_type { "class " } else { "" };
        out += &format!(" -> {class}{}({})", to.table, to.columns.join(", "));
        if !to.on_delete.is_empty() {
            out += &format!(" on delete {}", to.on_delete);
        }
    }
    if !k.condition.is_empty() {
        out += &format!(" where {}", k.condition);
    }
    out
}

fn keys(keys: &[Key]) -> Vec<String> {
    keys.iter().map(key).collect()
}

// ---------------------------------------------------------------------------
// Controllers
// ---------------------------------------------------------------------------

#[test]
fn class_and_method_routes_are_joined_and_their_tokens_replaced() {
    let src = r#"
using Microsoft.AspNetCore.Mvc;
namespace Shop;

[ApiController]
[Route("api/[controller]")]
public class OrdersController : ControllerBase
{
    [HttpGet]
    public IActionResult List() => Ok();

    [HttpGet("{id:int}")]
    public IActionResult One(int id) => Ok();

    [HttpPost("{id:guid}/lines/{line?}", Name = "AddLine")]
    public IActionResult AddLine(Guid id, int? line) => Ok();

    [HttpDelete("[action]/{*path}")]
    public IActionResult Purge(string path) => Ok();
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /api/Orders [Shop.OrdersController.List]",
            "GET /api/Orders/{id} [Shop.OrdersController.One]",
            "POST /api/Orders/{id}/lines/{line} [Shop.OrdersController.AddLine]",
            "DELETE /api/Orders/Purge/{path} [Shop.OrdersController.Purge]",
        ]
    );
}

#[test]
fn a_method_route_that_starts_at_the_root_ignores_the_class_route() {
    let src = r#"
[ApiController, Route("api/[controller]")]
public class OrdersController : ControllerBase
{
    [HttpGet("/health")] public string Health() => "";
    [HttpGet("~/ping")] public string Ping() => "";
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /health [OrdersController.Health]",
            "GET /ping [OrdersController.Ping]"
        ]
    );
}

#[test]
fn several_attributes_give_the_routes_the_framework_makes_of_them() {
    let src = r#"
[Route("a"), Route("b")]
public class ThingsController : ControllerBase
{
    [HttpGet("x"), HttpPost("y")] public void Two() { }
    [AcceptVerbs("GET", "HEAD", Route = "z")] public void Verbs() { }
    [HttpPut, Route("w")] public void Apart() { }
    [Route("any")] public void Any() { }
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /a/x [ThingsController.Two]",
            "GET /b/x [ThingsController.Two]",
            "POST /a/y [ThingsController.Two]",
            "POST /b/y [ThingsController.Two]",
            "GET /a/z [ThingsController.Verbs]",
            "HEAD /a/z [ThingsController.Verbs]",
            "GET /b/z [ThingsController.Verbs]",
            "HEAD /b/z [ThingsController.Verbs]",
            "PUT /a/w [ThingsController.Apart]",
            "PUT /b/w [ThingsController.Apart]",
            "ANY /a/any [ThingsController.Any]",
            "ANY /b/any [ThingsController.Any]",
        ]
    );
}

#[test]
fn an_action_that_overrides_needs_an_attribute_of_its_own() {
    let src = r#"
[Route("api/customers")]
public class CustomersController : BaseController<Customer>
{
    [HttpGet("all")] public override Task<IActionResult> All() => null;
    public override IActionResult Get() => null;
    public override void OnActionExecuting(ActionExecutingContext c) { }
}
public class CreateOrder : EndpointBaseAsync.WithRequest<OrderRequest>.WithActionResult<OrderResponse>
{
    [HttpPost("api/orders")]
    public override async Task<ActionResult<OrderResponse>> HandleAsync(OrderRequest r, CancellationToken ct = default) => Ok();
}
public class Robot : Base
{
    [HttpPost("api/robots")] public void Go() { }
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /api/customers/all [CustomersController.All]",
            "POST /api/orders [CreateOrder.HandleAsync]"
        ]
    );
}

#[test]
fn web_api_2_takes_the_http_method_from_the_name() {
    let src = r#"
using System.Web.Http;
[RoutePrefix("api/orders")]
public class OrdersController : ApiController
{
    [Route("")] public IQueryable<Order> GetOrders() { return db.Orders; }
    [Route("{id:int}")] public IHttpActionResult Delete(int id) { return Ok(); }
    [HttpPut, Route("")] public IHttpActionResult GetAndSet(Order order) { return Ok(); }
    [Route("~/api/other")] public void Other() { }
}
public class StockController : ApiController
{
    public IEnumerable<string> Get() { return null; }
    public void PostItem([FromBody] string v) { }
    public string Text;
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /api/orders [OrdersController.GetOrders]",
            "DELETE /api/orders/{id} [OrdersController.Delete]",
            "PUT /api/orders [OrdersController.GetAndSet]",
            "POST /api/other [OrdersController.Other]",
            // The route most apps register: `api/{controller}/{id}`.
            "GET /api/Stock [StockController.Get] ?",
            "POST /api/Stock [StockController.PostItem] ?",
        ]
    );
}

#[test]
fn areas_constants_and_versions() {
    let src = r#"
[Area("Admin")]
[Route("[area]/[controller]/[action]")]
public class ReportsController : Controller
{
    private const string Daily = "daily";
    [HttpGet(Daily + "/{day:regex(^\\d{{4}}$)}")] public IActionResult Day(string day) => View();
    [HttpGet, ActionName("list")] public IActionResult Index() => View();
}

[ApiVersion("1.0")]
[Route("api/v{version:apiVersion}/stock")]
public class StockController : ControllerBase
{
    [HttpGet("{id}")] public int Get(int id) => 1;
    [HttpGet(Routes.Level)] public int Level() => 1;
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /Admin/Reports/Day/daily/{day} [ReportsController.Day]",
            "GET /Admin/Reports/list [ReportsController.Index]",
            "GET /api/v${version}/stock/{id} [StockController.Get] ?",
            "GET /api/v${version}/stock/${Routes.Level} [StockController.Level] ?",
        ]
    );
}

#[test]
fn a_route_may_come_from_a_base_class() {
    let here = r#"
[Route("api/[controller]")]
public abstract class ApiBase : ControllerBase { }
public class CartsController : ApiBase
{
    [HttpGet("{id}")] public int Get(int id) => 1;
}
"#;
    assert_eq!(routes(here), ["GET /api/Carts/{id} [CartsController.Get]"]);
    let elsewhere = r#"
using Microsoft.AspNetCore.Mvc;
public class CartsController : ApiBaseController
{
    [HttpGet("{id}")] public int Get(int id) => 1;
    [HttpGet("/carts/count")] public int Count() => 1;
}
"#;
    assert_eq!(
        routes(elsewhere),
        [
            "GET /${ApiBaseController}/{id} [CartsController.Get] ?",
            "GET /carts/count [CartsController.Count]"
        ]
    );
}

#[test]
fn an_action_without_any_template_is_reached_by_the_usual_pattern() {
    let src = r#"
using Microsoft.AspNetCore.Mvc;
public class AccountController : Controller
{
    public IActionResult Index() => View();
    [HttpPost] public async Task<IActionResult> Login(LoginModel model) => View();
    [NonAction] public IActionResult Helper() => View();
    private IActionResult Hidden() => View();
    public static IActionResult Shared() => null;
    public string Name() => "";
    protected override void Dispose(bool disposing) { }
}
"#;
    assert_eq!(
        routes(src),
        [
            "ANY /Account/Index [AccountController.Index] ?",
            "POST /Account/Login [AccountController.Login] ?"
        ]
    );
}

#[test]
fn pages_below_an_unknown_base_class_keep_their_names() {
    let src = r#"
using Microsoft.AspNetCore.Mvc;
public partial class CatalogController : Controller
{
    public IActionResult Index() => View();
    [HttpGet("list")] public IActionResult List() => View();
}
public class OrderController : AdminBaseController
{
    [HttpPost] public IActionResult Save() => View();
}
public class StockController : ApiBaseController
{
    [HttpPost] public IActionResult Save() => Ok();
}
"#;
    assert_eq!(
        routes(src),
        [
            "ANY /Catalog/Index [CatalogController.Index] ?",
            "GET /${CatalogController}/list [CatalogController.List] ?",
            "POST /${AdminBaseController}/Order/Save [OrderController.Save] ?",
            "POST /${ApiBaseController} [StockController.Save] ?",
        ]
    );
}

#[test]
fn classes_that_only_look_like_controllers_give_no_route() {
    let src = r#"
// [Route("api/x")] public class Old : ControllerBase { [HttpGet] public void F() { } }
public class PlayerController : MonoBehaviour
{
    public void Jump() { }
    public int Get(int id) => id;
}
[NonController]
public class HelpController : ControllerBase { [HttpGet("x")] public int F() => 1; }
public class Template
{
    string code = @"[Route(""api/x"")] class C : ControllerBase { [HttpGet] public void F() { } }";
}
"#;
    assert_eq!(routes(src), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// Minimal APIs
// ---------------------------------------------------------------------------

#[test]
fn routes_of_an_app_built_in_the_same_file_are_certain() {
    let src = r#"
var builder = WebApplication.CreateBuilder(args);
var app = builder.Build();
app.MapGet("/", () => "ok");
app.MapPost("/orders", CreateOrder).WithName("create").RequireAuthorization();
var orders = app.MapGroup("/api/orders").WithTags("Orders");
orders.MapGet("/{id:int}", async (int id) => id);
orders.MapGroup("{id}/lines").MapDelete("{line:int}", Lines.Remove);
app.MapMethods("/both", new[] { "GET", "POST" }, () => 1);
app.Map("/any", () => 1);
app.MapHealthChecks("/health");
app.Run();

static int CreateOrder() => 1;
"#;
    assert_eq!(
        routes(src),
        [
            "GET / [App]",
            "POST /orders [CreateOrder]",
            "GET /api/orders/{id} [App]",
            "DELETE /api/orders/{id}/lines/{line} [App] -> Lines.Remove",
            "GET /both [App]",
            "POST /both [App]",
            "ANY /any [App]",
            "ANY /health [App]",
        ]
    );
}

/// Its routes stand behind a path that the caller knows, so none is certain.
#[test]
fn a_builder_that_comes_in_has_routes_behind_its_own_path() {
    let src = r#"
public static class OrdersApi
{
    public static IEndpointRouteBuilder MapOrders(this IEndpointRouteBuilder routes)
    {
        var versioned = routes.NewVersionedApi("Orders");
        var api = versioned.MapGroup("api/orders").HasApiVersion(1, 0);
        api.MapGet("/{id:int}", Get);
        routes.MapPut("/orders", Other.Put);
        routes.MapDelete("/", () => 1);
        return routes;
    }
    public static int Get(int id) => id;
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /api/orders/{id} [OrdersApi.Get] ?",
            "PUT /orders [OrdersApi.MapOrders] -> Other.Put ?",
            "DELETE / [OrdersApi.MapOrders] ?"
        ]
    );
}

#[test]
fn a_call_that_hands_the_builder_on_is_a_mount() {
    let src = r#"
var app = WebApplication.CreateBuilder(args).Build();
app.MapOrders();
app.MapGroup("/v1").MapCarts().RequireAuthorization();
StockEndpoints.Register(app.MapGroup("/stock"));
app.MapControllers();
app.UseHttpsRedirection();
app.MapOpenApi();

static class All
{
    static void MapAll(this IEndpointRouteBuilder routes)
    {
        routes.MapOrders();
        routes.MapGroup("/inner").MapCarts();
    }
}
"#;
    assert_eq!(
        mounts(src),
        [
            "[App] -> MapOrders",
            "/v1 [App] -> MapCarts",
            "/stock [App] -> StockEndpoints.Register",
            "[All.MapAll] -> MapOrders ?",
            "/inner [All.MapAll] -> MapCarts ?",
        ]
    );
}

#[test]
fn a_web_application_is_always_the_root() {
    let src = r#"
public static class Setup
{
    public static WebApplication MapThings(this WebApplication app)
    {
        app.MapGet("/things", () => 1);
        app.UseEndpoints(endpoints => { endpoints.MapPost("/more", () => 1); });
        return app;
    }
}
public class Startup
{
    public void Configure(IApplicationBuilder app)
    {
        app.UseRouting();
        app.UseEndpoints(e =>
        {
            e.MapGet("/old", async context => { });
            e.MapControllers();
        });
        app.Map("/branch", inner => inner.Run(async c => { }));
    }
}
"#;
    assert_eq!(
        routes(src),
        [
            "GET /things [Setup.MapThings]",
            "POST /more [Setup.MapThings]",
            "GET /old [Startup.Configure]"
        ]
    );
}

#[test]
fn map_get_on_something_else_is_no_route() {
    let src = r#"
public class Atlas
{
    private readonly TileMap map = new TileMap();
    public void Draw(TileMap other)
    {
        map.MapGet("/x", () => 1);
        other.MapGet("/y", Draw);
        // app.MapGet("/z", () => 1);
        var text = "app.MapGet(\"/w\", () => 1)";
    }
}
"#;
    assert_eq!(anything(&parse(src)), [] as [&str; 0]);
}

#[test]
fn fast_endpoints_in_their_simple_forms() {
    let src = r#"
using FastEndpoints;
public class CreateOrder : Endpoint<Request, Response>
{
    public override void Configure()
    {
        Post("/orders/{id:int}");
        AllowAnonymous();
    }
    public override async Task HandleAsync(Request r, CancellationToken c) { }
}
public class Ping : EndpointWithoutRequest
{
    public override void Configure() { Verbs(Http.GET, Http.HEAD); Routes("/ping"); }
}
public class Grouped : EndpointWithoutRequest
{
    public override void Configure() { Get("/in"); Group<Admin>(); }
}
"#;
    // A prefix for all of them can be set where the app starts.
    assert_eq!(
        routes(src),
        [
            "POST /orders/{id} [CreateOrder.HandleAsync] ?",
            "GET /ping [Ping] ?",
            "HEAD /ping [Ping] ?",
            "GET /${Admin}/in [Grouped] ?",
        ]
    );
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

#[test]
fn a_class_with_a_table_attribute_is_a_table() {
    let src = r#"
#nullable enable
using System.ComponentModel.DataAnnotations;
using System.ComponentModel.DataAnnotations.Schema;

[Table("orders", Schema = "sales")]
[Index(nameof(Number), IsUnique = true, Name = "ux_number")]
public class Order : AuditedEntity<int>, IHasOwner
{
    [Key, Column("order_id")]
    public int Id { get; set; }
    [Column(TypeName = "decimal(18, 2)")]
    public decimal Total { get; set; }
    [MaxLength(40)]
    public string Number { get; set; } = "";
    public string? Note { get; set; }
    [Required]
    public string? Place { get; set; }
    public DateTime? PaidAt { get; private set; }
    public Nullable<int> Count { get; set; }
    public Status Status { get; set; }
    public byte[] Stamp { get; set; }
    public int CustomerId { get; set; }
    public Customer Customer { get; set; }
    [ForeignKey("Shop")]
    [Column("shop")]
    public int ShopRef { get; set; }
    public virtual Shop Shop { get; set; }
    public List<Line> Lines { get; set; }
    [NotMapped]
    public int Temp { get; set; }
    public int Doubled => Id * 2;
    public int ReadOnly { get; }
    public static int Made { get; set; }
    private int Secret { get; set; }
}
public enum Status { New }
"#;
    let parsed = parse(src);
    let (site, order) = table(&parsed, "sales.orders");
    assert_eq!((site.source, site.certain), (SchemaSource::Model, true));
    assert_eq!(order.type_name, "Order");
    assert_eq!(order.includes, ["AuditedEntity"]);
    assert_eq!(
        columns(&order.columns),
        [
            "order_id int not null <Id>",
            "Total? decimal(18, 2) not null",
            "Number? string(40) not null",
            "Note? string null",
            "Place? string not null",
            "PaidAt? DateTime null",
            "Count? int null",
            "Status? Status not null",
            "Stamp? byte[] not null",
            "CustomerId? int not null",
            "shop int not null <ShopRef>",
        ]
    );
    assert_eq!(
        keys(&order.keys),
        [
            "primary (order_id)",
            "foreign? (CustomerId) -> class Customer()",
            "foreign (shop) -> class Shop()",
            "unique ux_number(Number)",
        ]
    );
    assert_eq!(models(src), ["sales.orders [Order]"]);
}

#[test]
fn reference_types_say_nothing_about_null_unless_the_file_does() {
    let src = r#"
[Table("a")]
public class A
{
    public int Id { get; set; }
    public string Name { get; set; }
    public string? Note { get; set; }
    public Kind Kind { get; set; }
}
"#;
    let parsed = parse(src);
    let (_, a) = table(&parsed, "a");
    assert_eq!(
        columns(&a.columns),
        [
            "Id? int not null",
            "Name? string -",
            "Note? string null",
            "Kind? Kind -"
        ]
    );
    assert_eq!(keys(&a.keys), ["primary? (Id)"]);
}

#[test]
fn a_class_without_a_table_name_only_gives_its_columns() {
    let src = r#"
public abstract class Entity
{
    public Guid Id { get; protected set; }
    public DateTime CreatedAt { get; set; }
}
public class Buyer : Entity
{
    public string Name { get; private set; }
    public int BuyerNumber { get; init; }
}
"#;
    let parsed = parse(src);
    assert!(
        parsed
            .schema
            .iter()
            .all(|s| matches!(s.op, SchemaOp::Mixin { .. }) && s.source == SchemaSource::Model && s.certain),
        "{:#?}",
        parsed.schema
    );
    let (entity, entity_keys, _) = mixin(&parsed, "Entity");
    assert_eq!(columns(entity), ["Id? Guid not null", "CreatedAt? DateTime not null"]);
    assert_eq!(keys(entity_keys), ["primary? (Id)"]);
    let (buyer, _, includes) = mixin(&parsed, "Buyer");
    assert_eq!(columns(buyer), ["Name? string -", "BuyerNumber? int not null"]);
    assert_eq!(includes, ["Entity"]);
}

#[test]
fn classes_that_hold_no_rows_give_nothing() {
    let src = r#"
public static class Names { public static string A { get; set; } }
public interface IThing { int Id { get; set; } }
public struct Point { public int X { get; set; } }
public class Failure : Exception { public int Code { get; set; } }
public class Service { private readonly int x; public int Size => x; public void Run() { } }
public record Asked(int Id) : IRequest<bool> { public int Z { get; set; } }
[NotMapped] public class Loose { public int Id { get; set; } }
// [Table("ghost")] public class Ghost { public int Id { get; set; } }
public class Texts { string a = "[Table(\"ghost\")] class Ghost { public int Id { get; set; } }"; }
"#;
    assert_eq!(anything(&parse(src)), [] as [&str; 0]);
}

#[test]
fn sets_of_a_context_are_named_after_the_property() {
    let src = r#"
public class ShopContext : DbContext
{
    public DbSet<Order> Orders { get; set; }
    public required DbSet<Domain.Customer> Customers { get; init; }
    public DbSet<Line> Lines => Set<Line>();
    public List<Thing> Things { get; set; }
}
[Table("order_lines")]
public class Line { public int Id { get; set; } }
public interface IShopContext { DbSet<Order> Orders { get; } }
"#;
    let parsed = parse(src);
    let (site, orders) = table(&parsed, "Orders");
    assert_eq!((site.source, site.certain), (SchemaSource::Model, false));
    assert_eq!((orders.type_name.as_str(), site.line), ("Order", 4));
    assert_eq!(orders.includes, ["Order"]);
    assert!(orders.columns.is_empty());
    assert_eq!(table(&parsed, "Customers").1.type_name, "Customer");
    assert_eq!(
        models(src),
        [
            "Orders Orders [ShopContext] -> Order ?",
            "Customers Customers [ShopContext] -> Customer ?",
            "Lines order_lines [ShopContext] -> Line",
            "order_lines [Line]",
        ]
    );
}

// ---------------------------------------------------------------------------
// The fluent API
// ---------------------------------------------------------------------------

/// What is done to the tables after they were created, in order.
fn steps(parsed: &ParsedFile) -> Vec<String> {
    let step = |s: &SchemaSite| {
        let said = match &s.op {
            SchemaOp::RenameColumn { table, column, to } => format!("{table}: {column} is {to}"),
            SchemaOp::ChangeColumn {
                table,
                column,
                data_type,
                nullable,
                default,
            } => {
                let null = nullable.map_or("", |n| if n { " null" } else { " not null" });
                let default = default.as_ref().map_or(String::new(), |d| format!(" ={d}"));
                let ty = data_type.as_ref().map_or(String::new(), |t| format!(" {t}"));
                format!("{table}: {column}{ty}{null}{default}")
            }
            SchemaOp::AddKey { table, key: k } => format!("{table}: {}", key(k)),
            SchemaOp::DropColumn { table, column } => format!("{table}: no {column}"),
            SchemaOp::Comment { table, column, text } => format!("{table}: {column} '{text}'"),
            _ => return None,
        };
        Some(format!("{said}{}", if s.certain { "" } else { " ?" }))
    };
    parsed.schema.iter().filter_map(step).collect()
}

#[test]
fn a_configuration_class_names_table_columns_and_keys() {
    let src = r#"
class OrderConfiguration : IEntityTypeConfiguration<Order>
{
    private const string Table = "orders";
    public void Configure(EntityTypeBuilder<Order> builder)
    {
        builder.ToTable(Table, "sales");
        builder.HasKey(o => o.Id).HasName("pk_orders");
        builder.Property(o => o.Id).HasColumnName("order_id").ValueGeneratedOnAdd();
        builder.Property(o => o.Number).HasColumnName("number").IsRequired().HasMaxLength(40);
        builder.Property(o => o.Total).HasColumnType("numeric(10,2)").HasDefaultValueSql("0");
        builder.Property(o => o.Note).IsRequired(false).HasDefaultValue("none");
        builder.Property<int>("CustomerId").HasColumnName("customer_id");
        builder.HasOne<Customer>().WithMany().HasForeignKey("CustomerId").OnDelete(DeleteBehavior.SetNull).HasConstraintName("fk_customer");
        builder.HasIndex(o => new { o.Number, o.CustomerId }).IsUnique().HasDatabaseName("ux").HasFilter("deleted = false");
        builder.HasIndex(o => o.Total);
        builder.HasAlternateKey(o => o.Number);
        builder.Ignore(o => o.Events);
        builder.HasQueryFilter(o => !o.Deleted);
    }
}
"#;
    let parsed = parse(src);
    let (site, orders) = table(&parsed, "sales.orders");
    assert_eq!((site.source, site.certain), (SchemaSource::Model, true));
    assert_eq!((orders.type_name.as_str(), orders.includes.len()), ("Order", 1));
    assert_eq!(columns(&orders.columns), ["customer_id int not null <CustomerId>"]);
    assert_eq!(
        keys(&orders.keys),
        [
            "foreign fk_customer(customer_id) -> class Customer() on delete set null",
            "index (Total)",
        ]
    );
    // The columns of the class, which is in another file, are only changed.
    assert_eq!(
        steps(&parsed),
        [
            "sales.orders: Id is order_id",
            "sales.orders: Number is number",
            "sales.orders: number not null",
            "sales.orders: number string(40) ?",
            "sales.orders: Total numeric(10,2) =0",
            "sales.orders: Note null ='none'",
            "sales.orders: primary pk_orders(order_id)",
            "sales.orders: unique ux(number, customer_id) where deleted = false",
            "sales.orders: unique (number)",
            "sales.orders: no Events",
        ]
    );
    assert_eq!(models(src), ["sales.orders [OrderConfiguration.Configure] -> Order"]);
}

#[test]
fn a_context_configures_its_entities_itself() {
    let src = r#"
public class ShopContext : DbContext
{
    public DbSet<Order> Orders { get; set; }
    public DbSet<Tag> Tags { get; set; }
    protected override void OnModelCreating(ModelBuilder modelBuilder)
    {
        modelBuilder.HasDefaultSchema("shop");
        modelBuilder.Entity<Order>(b =>
        {
            b.ToTable("orders", t => t.HasCheckConstraint("ck_total", "total > 0"));
            b.HasMany<Line>(o => o.Lines).WithOne().HasForeignKey(l => l.OrderId);
            b.HasOne(o => o.Buyer).WithMany(x => x.Orders).HasForeignKey(o => o.BuyerId);
            b.HasOne<Person>().WithOne()
                .HasForeignKey<Order>(o => o.SellerId);
            b.HasOne(o => o.Shop).WithMany();
            b.OwnsOne(o => o.Address, a => { a.Property(p => p.Street).HasColumnName("street"); a.Property(p => p.City); });
            b.HasMany(o => o.Tags).WithMany(t => t.Orders).UsingEntity(j => j.ToTable("order_tags"));
        });
        modelBuilder.Entity<Line>().HasKey(l => new { l.OrderId, l.Number });
        modelBuilder.Entity<Line>().Property(l => l.Number).HasColumnName("no");
        var seen = modelBuilder.Entity<Seen>();
        seen.ToView("v_seen");
        modelBuilder.Entity<Seen>().HasBaseType<Line>();
        if (Database.IsSqlite()) modelBuilder.Entity<Tag>().ToTable("tags");
    }
}
"#;
    let parsed = parse(src);
    let (site, orders) = table(&parsed, "shop.orders");
    assert!(site.certain);
    assert_eq!(orders.type_name, "Order");
    assert_eq!(
        columns(&orders.columns),
        ["street - - <Address.Street>", "Address_City? - - <Address.City>"]
    );
    assert_eq!(
        keys(&orders.keys),
        [
            "check ck_total() where total > 0",
            // The type of `o.Buyer` is in another file.
            "foreign? (BuyerId) -> class Buyer()",
            "foreign (SellerId) -> class Person()",
            "unique? (SellerId)",
            "foreign? (ShopId) -> class Shop()",
        ]
    );
    let lines: Vec<i64> = orders.keys.iter().map(|k| k.line).collect();
    assert_eq!(lines, [11, 13, 14, 14, 16]);
    assert_eq!(
        steps(&parsed),
        [
            // Only the name of the table is in doubt, and the class leads to it.
            "shop.Line: Number is no",
            "shop.Line: primary (OrderId, no)",
        ]
    );
    let (site, lines) = table(&parsed, "shop.Line");
    assert!(!site.certain);
    assert_eq!(keys(&lines.keys), ["foreign (OrderId) -> class Order()"]);
    assert!(table(&parsed, "shop.order_tags").0.certain);
    assert!(!table(&parsed, "shop.tags").0.certain);
    assert!(!format!("{:?}", parsed.schema).contains("seen"));
}

#[test]
fn a_size_goes_with_the_type_of_the_property() {
    let src = r#"
public class File { public int Id { get; set; } public byte[] Hash { get; set; } public decimal? Price { get; set; } public Kind Kind { get; set; } }
class FileMap : IEntityTypeConfiguration<File>
{
    public void Configure(EntityTypeBuilder<File> b)
    {
        b.ToTable("files");
        b.Property(f => f.Hash).HasMaxLength(32);
        b.Property(f => f.Price).HasPrecision(10, 2).HasComment("in euro");
        b.Property(f => f.Kind).HasConversion<string>().HasMaxLength(8);
        b.Property("_other");
        b.Property<string>("Code").HasMaxLength(5);
        b.HasDiscriminator<int>("Sort").HasValue<File>(1);
    }
}
"#;
    let parsed = parse(src);
    assert_eq!(
        steps(&parsed),
        [
            "files: Hash byte[](32)",
            "files: Price decimal(10, 2)",
            "files: Price 'in euro'",
            "files: Kind string(8)",
            "files: _other",
        ]
    );
    assert_eq!(
        columns(&table(&parsed, "files").1.columns),
        ["Code? string(5) -", "Sort? int not null"]
    );
}

#[test]
fn fluent_names_on_something_else_say_nothing() {
    let src = r#"
public class Painter
{
    public void Draw(Canvas builder, TableView view)
    {
        builder.ToTable("legs");
        builder.Entity<Order>(b => b.ToTable("x"));
        view.Property(v => v.Name).HasColumnName("y");
        // modelBuilder.Entity<Order>().ToTable("z");
        var s = "modelBuilder.Entity<Order>().ToTable(\"z\")";
    }
}
"#;
    assert_eq!(anything(&parse(src)), [] as [&str; 0]);
}

#[test]
fn the_parameters_of_a_record_are_columns() {
    let src = "public record Note(int Id, string Text, Todo Todo) { public int TodoId { get; set; } }\npublic class Svc(int Id) { }\n";
    let parsed = parse(src);
    let note = mixin(&parsed, "Note").0;
    assert_eq!(
        columns(note),
        ["Id? int not null", "Text? string -", "TodoId? int not null"]
    );
    assert_eq!(parsed.schema.len(), 1);
}

// ---------------------------------------------------------------------------
// Migrations
// ---------------------------------------------------------------------------

const MIGRATION: &str = r#"
using Microsoft.EntityFrameworkCore.Migrations;
#nullable disable
namespace Shop.Migrations
{
    public partial class Initial : Migration
    {
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.EnsureSchema(name: "sales");
            migrationBuilder.CreateTable(
                name: "orders",
                schema: "sales",
                columns: table => new
                {
                    Id = table.Column<int>(type: "integer", nullable: false)
                        .Annotation("Npgsql:ValueGenerationStrategy", NpgsqlValueGenerationStrategy.IdentityByDefaultColumn),
                    Number = table.Column<string>(type: "character varying(40)", maxLength: 40, nullable: true),
                    state = table.Column<string>(name: "order-state", maxLength: 8, nullable: false, defaultValue: "new"),
                    At = table.Column<DateTime>(type: "timestamp", defaultValueSql: "now()"),
                    CustomerId = table.Column<int>(type: "integer", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_orders", x => x.Id);
                    table.UniqueConstraint("AK_orders", x => new { x.Number, x.state });
                    table.CheckConstraint("CK_orders", "\"Id\" > 0");
                    table.ForeignKey(
                        name: "FK_orders_customers",
                        column: x => x.CustomerId,
                        principalSchema: "crm",
                        principalTable: "customers",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                });
            migrationBuilder.AddColumn<decimal>(name: "Total", schema: "sales", table: "orders", type: "numeric(18,2)", nullable: false, defaultValue: 0m);
            migrationBuilder.AlterColumn<string>(name: "Number", schema: "sales", table: "orders", type: "text", nullable: false, defaultValue: "", oldClrType: typeof(string), oldNullable: true);
            migrationBuilder.RenameColumn(name: "At", schema: "sales", table: "orders", newName: "CreatedAt");
            migrationBuilder.DropColumn(name: "Total", schema: "sales", table: "orders");
            migrationBuilder.RenameTable(name: "orders", schema: "sales", newName: "order", newSchema: "shop");
            migrationBuilder.CreateIndex(name: "IX_a", table: "order", schema: "shop", columns: new[] { "Number", "CustomerId" }, unique: true, filter: "x > 1");
            migrationBuilder.CreateIndex("IX_b", "order", "Number", "shop");
            migrationBuilder.AddForeignKey(name: "FK_b", table: "order", column: "CustomerId", principalTable: "people", onDelete: ReferentialAction.SetNull);
            migrationBuilder.DropForeignKey(name: "FK_b", table: "order");
            migrationBuilder.DropTable(name: "old");
            migrationBuilder.Sql("UPDATE people SET a = 1");
            migrationBuilder.InsertData(table: "states", column: "Id", value: 1);
        }

        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropTable(name: "order", schema: "shop");
            migrationBuilder.Sql("DELETE FROM people");
        }
    }
}
"#;

#[test]
fn a_migration_is_read_step_by_step_and_never_backwards() {
    let parsed = parse(MIGRATION);
    assert!(parsed
        .schema
        .iter()
        .all(|s| s.source == SchemaSource::Migration && s.certain));
    let seqs: Vec<i64> = parsed.schema.iter().map(|s| s.seq).collect();
    assert_eq!(seqs, (0..parsed.schema.len() as i64).collect::<Vec<_>>());
    let (site, orders) = table(&parsed, "sales.orders");
    assert_eq!((site.seq, site.line, site.end_line), (0, 11, 35));
    assert_eq!(
        columns(&orders.columns),
        [
            "Id integer not null generated",
            "Number character varying(40) null",
            "order-state string(8) not null <state> ='new'",
            "At timestamp not null =now()",
            "CustomerId integer not null",
        ]
    );
    assert_eq!(
        keys(&orders.keys),
        [
            "primary PK_orders(Id)",
            "unique AK_orders(Number, order-state)",
            "check CK_orders() where \"Id\" > 0",
            "foreign FK_orders_customers(CustomerId) -> crm.customers(Id) on delete cascade",
        ]
    );
    let steps: Vec<String> = parsed.schema[1..]
        .iter()
        .map(|s| match &s.op {
            SchemaOp::AddColumn { table, column: c } => format!("add {table} {}", column(c)),
            SchemaOp::ChangeColumn {
                table,
                column,
                data_type,
                nullable,
                default,
            } => format!("change {table} {column} {data_type:?} {nullable:?} {default:?}"),
            SchemaOp::RenameColumn { table, column, to } => format!("rename {table} {column} {to}"),
            SchemaOp::DropColumn { table, column } => format!("drop {table} {column}"),
            SchemaOp::RenameTable { table, to } => format!("rename {table} {to}"),
            SchemaOp::AddKey { table, key: k } => format!("key {table} {}", key(k)),
            SchemaOp::DropKey { table, name } => format!("drop key {table} {name}"),
            SchemaOp::DropTable { table } => format!("drop table {table}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        steps,
        [
            "add sales.orders Total numeric(18,2) not null =0m",
            "change sales.orders Number Some(\"text\") Some(false) Some(\"''\")",
            "rename sales.orders At CreatedAt",
            "drop sales.orders Total",
            "rename sales.orders shop.order",
            "key shop.order unique IX_a(Number, CustomerId) where x > 1",
            "key shop.order index IX_b(Number)",
            "key order foreign FK_b(CustomerId) -> people() on delete set null",
            "drop key order FK_b",
            "drop table old",
        ]
    );
    assert_eq!(
        data(MIGRATION),
        [
            "write people [Shop.Migrations.Initial.Up]",
            "write states [Shop.Migrations.Initial.Up]"
        ]
    );
}

#[test]
fn what_a_migration_does_not_say_plainly_is_marked() {
    let src = r#"
public partial class Odd : Migration
{
    protected override void Up(MigrationBuilder migrationBuilder)
    {
        if (migrationBuilder.ActiveProvider == "x") migrationBuilder.DropTable("a");
        migrationBuilder.DropTable(Names.Old);
        migrationBuilder.Sql(File.ReadAllText("x.sql"));
        migrationBuilder.CreateAuditTable("b");
        migrationBuilder.RenameIndex(name: "i", table: "t", newName: "j");
        Helper(migrationBuilder);
    }
    void Helper(MigrationBuilder builder) { builder.DropTable("c"); }
}
"#;
    let parsed = parse(src);
    let seen: Vec<String> = parsed
        .schema
        .iter()
        .map(|s| match &s.op {
            SchemaOp::DropTable { table } => format!("drop {table} {}", s.certain),
            SchemaOp::Unread { table, .. } => format!("unread {table} {}", s.certain),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        seen,
        [
            "drop a false",
            "drop ${Names.Old} false",
            "unread  false",
            "unread  false",
            "unread t false",
            "unread c false",
        ]
    );
}

#[test]
fn generated_parts_of_a_migration_are_left_out() {
    // The snapshot names no context here; what one that does says is in
    // `csharp_project.rs`.
    for path in ["M/1_Initial.Designer.cs", "M/ShopContextModelSnapshot.cs"] {
        let src = r#"
partial class ShopContextModelSnapshot : ModelSnapshot
{
    protected override void BuildModel(ModelBuilder modelBuilder)
    {
        modelBuilder.Entity("Shop.Order", b => { b.Property<int>("Id"); b.ToTable("orders"); });
        modelBuilder.Entity<Order>(b => { b.ToTable("orders"); });
    }
}
"#;
        assert_eq!(anything(&parse_at(path, src)), [] as [&str; 0], "{path}");
    }
}

#[test]
fn a_create_table_of_another_library_is_no_migration() {
    let src = r#"
public class Word
{
    public void Up(Document migrationBuilder, Report r)
    {
        migrationBuilder.CreateTable(name: "x", columns: t => new { A = t.Column<int>() });
        r.DropTable("y");
    }
}
"#;
    assert_eq!(anything(&parse(src)), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// Reads and writes
// ---------------------------------------------------------------------------

#[test]
fn queries_over_a_set_read_or_write_its_table() {
    let src = r#"
using Microsoft.EntityFrameworkCore;
public class Orders(ShopContext context, IAppDbContext db)
{
    private readonly ShopContext _context = context;
    public async Task Read(Services services)
    {
        var a = await _context.Orders.Where(o => o.Id == 1).ToListAsync();
        var b = this._context.Customers.AsNoTracking().FirstOrDefault();
        var c = await services.Context.Stock.SingleOrDefaultAsync(s => s.Id == 1);
        var d = from l in db.Lines join p in db.Parts on l.PartId equals p.Id select l;
        foreach (var e in _context.Events) { }
        var f = (IQueryable<Tag>)_context.Tags;
        var g = await _context.Set<Buyer>().ToListAsync();
    }
    public async Task Write(Order order, List<Order> many)
    {
        _context.Orders.Add(order);
        await context.Orders.AddRangeAsync(many);
        db.Customers.Remove(null);
        await _context.Orders.Where(o => o.Old).ExecuteDeleteAsync();
        _context.Set<Buyer>().Update(null);
        _context.Add(order);
        _context.Remove(new Line());
        _context.Entry(order).State = EntityState.Modified;
        await _context.SaveChangesAsync();
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "read Orders [Orders.Read] ?",
            "read Customers [Orders.Read] ?",
            "read Stock [Orders.Read] ?",
            "read Lines [Orders.Read] ?",
            "read Parts [Orders.Read] ?",
            "read Events [Orders.Read] ?",
            "read Tags [Orders.Read] ?",
            "read [Orders.Read] -> Buyer",
            "write Orders [Orders.Write] ?",
            "write Orders [Orders.Write] ?",
            "write Customers [Orders.Write] ?",
            "write Orders [Orders.Write] ?",
            "write [Orders.Write] -> Buyer",
            "write [Orders.Write] -> Order",
            "write [Orders.Write] -> Line",
            "write [Orders.Write] -> Order",
        ]
    );
}

#[test]
fn inside_the_context_the_name_of_the_table_is_known() {
    let src = r#"
public class ShopContext : DbContext
{
    public DbSet<Order> Orders { get; set; }
    public int Open() => Orders.Count(o => o.Open);
    public void Keep(Order o) { this.Orders.Add(o); Set<Order>().Find(1); }
}
[Table("t_orders")] public class Order { public int Id { get; set; } }
"#;
    assert_eq!(
        data(src),
        [
            "read t_orders [ShopContext.Open]",
            "write t_orders [ShopContext.Keep]",
            "read t_orders [ShopContext.Keep]"
        ]
    );
}

#[test]
fn sets_that_are_returned_or_kept_in_a_variable_are_read() {
    let src = r#"
using Microsoft.EntityFrameworkCore;
public class TodoDb : DbContext
{
    public DbSet<Todo> Todos => Set<Todo>();
    public DbSet<T> All<T>() where T : class => Set<T>();
}
public class Todos(ShopContext context, TodoDb db, OtherDb other, IDbContextFactory<ShopContext> factory)
{
    private readonly DbSet<Note> notes = context.Set<Note>();
    public IQueryable<Order> Orders => context.Orders;
    public IEnumerable<Line> Lines() { if (context.Lines == null) return null; return context.Lines; }
    public string Tenant() { return context.Tenant; }
    public async Task Go(Todo todo)
    {
        db.Todos.Add(todo);
        other.Tags.Count();
        IQueryable<Buyer> q = context.Buyers;
        var set = context.Set<Card>();
        set.Remove(null);
        notes.Find(1);
        await context.FindAsync<Request>(1);
        context.Update<Order>(null);
        context.Stock.RemoveRange(context.Stock);
        var parts = context.Parts;
        var made = factory.CreateDbContext();
        made.Boxes.ToList();
        var given = scope.ServiceProvider.GetRequiredService<ShopContext>();
        given.Bags.ToList();
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "read Orders [Todos.Orders] ?",
            "read Lines [Todos.Lines] ?",
            "write Todos [Todos.Go] ?",
            "read Tags [Todos.Go] ?",
            "read Buyers [Todos.Go] ?",
            "write [Todos.Go] -> Card",
            "read [Todos.Go] -> Note",
            "read [Todos.Go] -> Request",
            "write [Todos.Go] -> Order",
            "write Stock [Todos.Go] ?",
            "read Stock [Todos.Go] ?",
            "read Parts [Todos.Go] ?",
            "read Boxes [Todos.Go] ?",
            "read Bags [Todos.Go] ?",
        ]
    );
}

#[test]
fn a_row_that_is_found_changed_and_saved_is_written() {
    let src = r#"
using Microsoft.EntityFrameworkCore;
public class Orders(ShopContext context)
{
    public async Task Rename(int id, string name)
    {
        var order = await context.Orders.FirstOrDefaultAsync(o => o.Id == id) ?? throw new Missing();
        order.Name = name;
        order.Changed += 1;
        await context.SaveChangesAsync();
    }
    public void Fill(int id, OrderDto dto)
    {
        var line = context.Set<Line>().Find(id);
        context.Entry(line).CurrentValues.SetValues(dto);
        var tag = context.Find<Tag>(id);
        var entry = context.Entry(tag);
        entry.CurrentValues.SetValues(dto);
        foreach (var part in context.Parts.Where(p => p.Old).ToList()) part.Old = false;
        context.Remove(tag);
        context.SaveChanges();
    }
    public void Show(int id)
    {
        var order = context.Orders.AsNoTracking().First(o => o.Id == id);
        order.Name = "x";
        var shape = context.Orders.Select(o => new Shape(o)).First();
        shape.Name = "x";
        var other = service.First();
        other.Name = "x";
        var count = context.Orders.Count();
        count = 1;
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "read Orders [Orders.Rename] ?",
            "write Orders [Orders.Rename] ?",
            "read [Orders.Fill] -> Line",
            "write [Orders.Fill] -> Line ?",
            "read [Orders.Fill] -> Tag",
            "write [Orders.Fill] -> Tag ?",
            "read Parts [Orders.Fill] ?",
            "write Parts [Orders.Fill] ?",
            "write [Orders.Fill] -> Tag",
            "read Orders [Orders.Show] ?",
            "read Orders [Orders.Show] ?",
            "read Orders [Orders.Show] ?",
        ]
    );
    // Nothing is kept without this call.
    let unsaved = src.replace("SaveChanges", "Flush");
    assert!(!data(&unsaved).contains(&"write Orders [Orders.Rename] ?".to_string()));
}

#[test]
fn collections_and_other_contexts_are_no_tables() {
    let src = r#"
using Microsoft.EntityFrameworkCore;
public class Basket(HttpContext httpContext, Repository<Order> repository)
{
    public List<Item> Items { get; } = new();
    public void Fill(Customer customer, ConsumeContext<Placed> context, ShopContext shop)
    {
        Items.Add(new Item());
        customer.Orders.Where(o => o.Open).ToList();
        httpContext.Items.Add("a", 1);
        context.Message.Lines.Select(l => l.Id);
        shop.Database.Migrate();
        shop.ChangeTracker.Entries();
        cache.Set<Order>("key", order);
        repository.Set<TEntity>();
    }
    public void Generic<TEntity>(ShopContext shop) { shop.Set<TEntity>().Add(null); }
}
"#;
    assert_eq!(data(src), [] as [&str; 0]);
}

#[test]
fn sql_text_is_read_where_it_runs() {
    let src = r#"
public class Store(IDbConnection connection, ShopContext context)
{
    private const string Find = "SELECT id FROM orders WHERE id = @id";
    private const string Unused = "SELECT id FROM archive";
    private static readonly string Table = "carts";
    public async Task Go(int id)
    {
        await connection.QueryAsync<Order>(Find, new { id });
        connection.Execute(@"UPDATE ""stock"" SET n = 1
            WHERE id = 2");
        connection.ExecuteScalar<int>($"SELECT count(*) FROM {Table} WHERE id = {id}");
        connection.Query($"SELECT * FROM {other} WHERE id = 1");
        var sql = """
            INSERT INTO lines (a)
            SELECT a FROM parts
            """;
        using var command = new NpgsqlCommand(sql, connection);
        command.CommandText = "DELETE FROM " + "sessions";
        context.Orders.FromSqlInterpolated($"SELECT * FROM vips WHERE id = {id}").ToList();
        context.Database.ExecuteSqlRaw("DELETE FROM logs");
    }
    public string Somewhere() => "SELECT * FROM elsewhere";
}
"#;
    assert_eq!(
        data(src),
        [
            "read archive [Store] ?",
            "read orders [Store.Go]",
            "write stock [Store.Go]",
            "read carts [Store.Go]",
            "write lines [Store.Go]",
            "read parts [Store.Go]",
            "write sessions [Store.Go]",
            "read vips [Store.Go]",
            "write logs [Store.Go]",
            "read elsewhere [Store.Somewhere] ?",
        ]
    );
}

#[test]
fn cypher_is_read_where_the_driver_of_neo4j_runs_it() {
    let src = r#"
using Neo4j.Driver;

public class Graph(IDriver driver, IDbConnection connection)
{
    private const string Friends = "MATCH (p:Person)-[:KNOWS]->(f:Person) RETURN f.name";
    public async Task Go(string id, string label)
    {
        await using var session = driver.AsyncSession();
        await session.RunAsync(Friends);
        await session.ExecuteReadAsync(tx => tx.RunAsync("MATCH (m:Movie) RETURN m"));
        await driver.ExecutableQuery("MERGE (a:Account {id: $id})").WithParameters(new { id }).ExecuteAsync();
        await session.RunAsync($"MATCH (n:{label})-[:OWNS]->(d:Document) RETURN d");
        await session.RunAsync("Match the users to their accounts");
        await connection.QueryAsync<Item>("SELECT id FROM items");
        var unused = "MATCH (x:Unused) RETURN x";
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "read sure_if_described :Person [Graph.Go]",
            "read sure_if_described [:KNOWS] [Graph.Go]",
            "read sure_if_described :Movie [Graph.Go]",
            "write sure_if_described :Account [Graph.Go]",
            // The label the program puts in is none, and the text is not all known.
            "read sure_if_described [:OWNS] [Graph.Go] ?",
            "read sure_if_described :Document [Graph.Go] ?",
            "read items [Graph.Go]",
        ]
    );
    // Without the driver the same calls are someone else's.
    let without = src.replace("using Neo4j.Driver;", "");
    assert_eq!(data(&without), ["read items [Graph.Go]"]);
}

#[test]
fn the_query_object_of_the_driver_and_labels_put_in_between_backticks() {
    let src = r#"
using Neo4j.Driver;

public class Tags(IDriver driver)
{
    public async Task Go(IAsyncSession session, string label)
    {
        await session.RunAsync(new Query("MATCH (t:Tag)-[:ON]->(d:Document) RETURN d", new { label }));
        await session.ExecuteWriteAsync(async tx =>
        {
            await tx.RunAsync(new Query(text: "MERGE (t:Tag {name: $name})"));
            await tx.RunAsync($"MATCH (n:`{label}`)-[:`{label}`]->(i:Item) RETURN i");
        });
        await session.RunAsync(new Other("MATCH (x:Elsewhere) RETURN x"));
        await Task.Run(() => Console.WriteLine("MATCH (y:Printed) RETURN y"));
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "read sure_if_described :Tag [Tags.Go]",
            "read sure_if_described [:ON] [Tags.Go]",
            "read sure_if_described :Document [Tags.Go]",
            "write sure_if_described :Tag [Tags.Go]",
            "read sure_if_described :Item [Tags.Go] ?",
        ]
    );
}

#[test]
fn the_clauses_of_neo4jclient_are_one_query() {
    let src = r#"
using Neo4jClient;

public class People(IGraphClient client)
{
    public async Task Rename(string id, string name)
    {
        await client.Cypher
            .Match("(u:User)")
            .Where((User u) => u.Id == id)
            .Set("u.name = $name")
            .WithParam("name", name)
            .ExecuteWithoutResultsAsync();
        await client.Cypher
            .OptionalMatch("(u:User)-[:WROTE]->(p:Post)")
            .Return(p => p.As<Post>())
            .ResultsAsync;
        await client.Cypher.Merge("(t:Tag {name: $name})").ExecuteWithoutResultsAsync();
        await other.Match("(x:Elsewhere)").ResultsAsync;
    }
}
"#;
    assert_eq!(
        data(src),
        [
            "write sure_if_described :User [People.Rename]",
            "read sure_if_described :User [People.Rename]",
            "read sure_if_described [:WROTE] [People.Rename]",
            "read sure_if_described :Post [People.Rename]",
            "write sure_if_described :Tag [People.Rename]",
        ]
    );
}

#[test]
fn sentences_and_comments_are_no_sql() {
    let src = r#"
public class Help
{
    // SELECT * FROM comments
    /* connection.Execute("DELETE FROM comments") */
    [Description("SELECT * FROM attributes")]
    public string Text() => "Select a plan from the list";
    public void Log(ILogger logger) => logger.LogInformation("Update the settings, then delete from cart");
}
"#;
    assert_eq!(anything(&parse(src)), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// HTTP calls
// ---------------------------------------------------------------------------

#[test]
fn requests_of_an_http_client() {
    let src = r#"
public class Catalog(HttpClient http, IHttpClientFactory factory)
{
    private const string Base = "api/catalog";
    private readonly string remote = "/api/items/";
    private static readonly HttpClient s_mail = new() { BaseAddress = new Uri("http://mail/v1/") };
    public async Task Go(int id)
    {
        await http.GetAsync("/orders");
        await http.GetFromJsonAsync<Order>($"/orders/{id}?full=1");
        await http.PostAsJsonAsync(Base + "/items", new { id });
        await http.GetStringAsync($"{remote}{id}");
        var client = factory.CreateClient("x");
        client.BaseAddress = new Uri("http://stock/api/");
        await client.DeleteAsync("items/1");
        await client.PutAsync(new Uri("https://other/x"), null);
        var request = new HttpRequestMessage(HttpMethod.Patch, "/orders/1");
        await http.SendAsync(request);
        await http.SendAsync(new HttpRequestMessage { Method = HttpMethod.Post, RequestUri = new Uri("/y", UriKind.Relative) });
        await http.GetAsync(Build());
        await s_mail.PostAsync("send", null);
    }
}
"#;
    assert_eq!(
        requests(src),
        [
            "GET /orders [Catalog.Go]",
            "GET /orders/${id}?full=1 [Catalog.Go] ?",
            "POST api/catalog/items [Catalog.Go]",
            "GET /api/items/${id} [Catalog.Go] ?",
            "DELETE http://stock/api/items/1 [Catalog.Go]",
            "PUT https://other/x [Catalog.Go]",
            "PATCH /orders/1 [Catalog.Go]",
            "POST /y [Catalog.Go]",
            "POST http://mail/v1/send [Catalog.Go]",
        ]
    );
}

#[test]
fn a_refit_interface_calls_what_it_declares() {
    let src = r#"
using Refit;
public interface IOrdersApi
{
    [Get("/orders/{id}")] Task<Order> Find(int id);
    [Post("/orders")] Task Create([Body] Order order);
    Task Other();
}
public interface ICache { [Get("x")] string Read(); }
"#;
    assert_eq!(
        requests(src),
        ["GET /orders/{id} [IOrdersApi.Find]", "POST /orders [IOrdersApi.Create]"]
    );
}

#[test]
fn get_async_of_a_cache_or_a_repository_is_no_request() {
    let src = r#"
public class Reader(IDistributedCache cache, IRepository repository, Blob blobs)
{
    public async Task Go()
    {
        await cache.GetStringAsync("/orders");
        await repository.DeleteAsync("orders/1");
        await blobs.GetAsync("/a/b");
        // await http.GetAsync("/ghost");
    }
}
"#;
    assert_eq!(requests(src), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[test]
fn mass_transit_messages_go_by_their_type() {
    let src = r#"
using MassTransit;
public class PlacedConsumer(IPublishEndpoint endpoint) : IConsumer<Events.OrderPlaced>, IConsumer<OrderPaid>
{
    public async Task Consume(ConsumeContext<Events.OrderPlaced> context)
    {
        await context.Publish(new StockReserved(1));
        await endpoint.Publish<OrderReady>(new { Id = 1 });
    }
    public Task Consume(ConsumeContext<OrderPaid> context) { var m = new Shipped(); return endpoint.Publish(m); }
}
public class Setup
{
    void Bus(IBusFactoryConfigurator cfg, IMediator mediator)
    {
        cfg.ReceiveEndpoint("orders", e => { });
        mediator.Publish(new InProcess());
    }
}
"#;
    assert_eq!(
        queues(src),
        [
            "publish message StockReserved [PlacedConsumer.Consume]",
            "publish message OrderReady [PlacedConsumer.Consume]",
            "publish message Shipped [PlacedConsumer.Consume]",
            "consume message OrderPlaced [PlacedConsumer.Consume]",
            "consume message OrderPaid [PlacedConsumer.Consume]",
            "consume queue orders [Setup.Bus]",
        ]
    );
}

#[test]
fn rabbit_service_bus_and_kafka_by_their_written_names() {
    let src = r#"
using Confluent.Kafka;
using Azure.Messaging.ServiceBus;
using RabbitMQ.Client;
public class Pipes(IModel channel, ServiceBusClient bus, IProducer<string, string> producer, IConsumer<Ignore, string> consumer)
{
    const string Exchange = "shop";
    void Go(string name)
    {
        channel.QueueDeclare(queue: "mail", durable: true);
        channel.BasicPublish(exchange: "", routingKey: "mail", body: null);
        channel.BasicPublish(Exchange, "order.placed", null, null);
        channel.BasicConsume(queue: "mail", autoAck: false, consumer: null);
        channel.BasicConsume(name, false, null);
        var sender = bus.CreateSender("billing");
        bus.CreateProcessor("orders-topic", "sub");
        bus.CreateReceiver("inbox");
        producer.ProduceAsync("events", null);
        consumer.Subscribe(new[] { "a", "b" });
        consumer.Subscribe("c");
    }
}
"#;
    assert_eq!(
        queues(src),
        [
            "publish queue mail [Pipes.Go]",
            "publish exchange shop [Pipes.Go]",
            "publish queue billing [Pipes.Go]",
            "publish topic events [Pipes.Go]",
            "consume queue mail [Pipes.Go]",
            "consume topic orders-topic [Pipes.Go]",
            "consume queue inbox [Pipes.Go]",
            "consume topic a [Pipes.Go]",
            "consume topic b [Pipes.Go]",
            "consume topic c [Pipes.Go]",
        ]
    );
}

#[test]
fn other_publishers_and_subscribers_are_no_queues() {
    let src = r#"
public class Local(IObservable<int> stream, IMediator mediator, Magazine magazine)
{
    void Go()
    {
        stream.Subscribe("x");
        mediator.Publish(new Placed());
        magazine.Publish("may");
        magazine.CreateSender("x");
    }
}
"#;
    assert_eq!(queues(src), [] as [&str; 0]);
}

// ---------------------------------------------------------------------------
// All of it
// ---------------------------------------------------------------------------

#[test]
fn tests_give_nothing() {
    let code = r#"
[Table("orders")] public class Order { public int Id { get; set; } }
public class T { void F(IEndpointRouteBuilder r, IDbConnection c) { r.MapGet("/x", () => 1); c.Execute("DELETE FROM a"); } }
"#;
    for path in [
        "tests/Shop/Order.cs",
        "Shop.UnitTests/Order.cs",
        "Shop.Tests/Order.cs",
        "Shop/OrderTests.cs",
    ] {
        assert_eq!(anything(&parse_at(path, code)), [] as [&str; 0], "{path}");
    }
    let marked = format!("using Xunit;\n{code}");
    assert_eq!(anything(&parse(&marked)), [] as [&str; 0]);
    assert!(!anything(&parse(code)).is_empty());
}

#[test]
fn broken_and_odd_files_do_not_fail() {
    let cases = [
        "",
        "\u{feff}",
        "class",
        "[Route(",
        "[Table(\"a\")] class A { public int Id { get;",
        "class A : DbContext { public DbSet< Orders { get; set; } DbSet<> X { get; } }",
        "class C : ControllerBase { [HttpGet(\"{id:\")] public int F() => 1; [HttpGet(\"}{[[\")] public int G() => 1; }",
        "class M : Migration { void Up(MigrationBuilder m) { m.CreateTable(); m.AddColumn<int>(); m.Sql(); m.CreateTable(name: \"a\", columns: 1); } }",
        "class M { void F(EntityTypeBuilder<A> b) { b.Property().HasColumnName(); b.HasKey(); b.HasOne().WithMany().HasForeignKey(); b.HasIndex(x => x); b.OwnsOne(); } }",
        "const string A = B; const string B = A; class C { const string A = B + A; const string B = A; void F(HttpClient c) { c.GetAsync(A); } }",
        "class A : A { } class B : C { } class C : B { [HttpGet(\"x\")] public int F() => 1; }",
        "var app = WebApplication.CreateBuilder().Build(); app.MapGet(); app.MapGet(\"\u{1F600}/{\u{e9}:int}\", () => 1); app.MapGroup();",
        "class A { string s = $\"{$\"{$\"SELECT {1} FROM t\"}\"}\"; string r = \"\"\"\"\"\"; }",
    ];
    for src in cases {
        parse(src);
    }
}

#[test]
fn a_file_cut_anywhere_does_not_fail() {
    let file = concat!(
        "[ApiController, Route(\"api/[controller]\")] class OrdersController(ShopContext db) : ControllerBase {\n",
        " [HttpGet(\"{id:int}\")] public int Get(int id) => db.Orders.Count(o => o.Id == id);\n}\n",
        "class C : DbContext { public DbSet<Order> Orders { get; set; } void F(ModelBuilder m, WebApplication a) {\n",
        " m.Entity<Order>(b => { b.ToTable(\"x\", \"s\"); b.Property(o => o.A).HasColumnName(\"a\").HasMaxLength(4);\n",
        "  b.OwnsOne(o => o.B, n => n.Property(p => p.C)); b.HasOne(o => o.D).WithMany().HasForeignKey(o => o.E); });\n",
        " a.MapGroup($\"/é/{v}\").MapGet(\"/{x:regex(^a{{2}}$)}\", () => 1);\n",
        " c.Query($@\"SELECT * FROM \"\"t{n}\"\" WHERE a = {b}\"); s = \"\"\"\n  DELETE FROM u\n  \"\"\"; } }\n",
    );
    let migration = MIGRATION.trim();
    for text in [file, migration] {
        for (at, _) in text.char_indices().step_by(11) {
            parse(&text[..at]);
            parse(&text[at..]);
        }
    }
}

#[test]
fn deep_nesting_does_not_overflow() {
    let deep = 3_000;
    let files = [
        format!("class A {{ string s = {}\"z\"; }}", "\"a\" + ".repeat(deep)),
        format!(
            "class A {{ void F(ShopContext c) {{ c.Orders{}; }} }}",
            ".Where(1)".repeat(deep)
        ),
        format!("class A {{ int F() => {}1{}; }}", "f(".repeat(deep), ")".repeat(deep)),
        format!(
            "class A {{ void F() {{ {}1{}; }} }}",
            "g(x => ".repeat(1_000),
            ")".repeat(1_000)
        ),
        format!("{}{}", "class A { ".repeat(1_000), "}".repeat(1_000)),
        format!("class A {{ {} F; }}", "List<".repeat(deep) + "int" + &">".repeat(deep)),
        format!(
            "var app = WebApplication.Create(args); app.MapGet(\"/x\", {}Run);",
            "(Delegate)".repeat(deep)
        ),
        format!(
            "class A {{ void F(HttpClient h) {{ h.GetAsync({}\"b\"{}); }} }}",
            "new Uri(\"a\", ".repeat(deep),
            ")".repeat(deep)
        ),
        format!(
            "class A {{ void F(HttpClient h) {{ h.GetAsync({}\"b\"{}); }} }}",
            "QueryHelpers.AddQueryString(".repeat(deep),
            ", \"c\", \"d\")".repeat(deep)
        ),
    ];
    // Far less room than a thread usually has.
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    let read = small.spawn(move || files.iter().for_each(|f| drop(parse(f)))).unwrap();
    read.join().unwrap();
}

#[test]
fn a_file_with_only_a_record_is_read() {
    // Nothing else in it is a word of a framework.
    let parsed = parse("namespace Shop;\npublic record Line(int Id, string Name);\n");
    let columns: Vec<&str> = parsed
        .schema
        .iter()
        .flat_map(|s| match &s.op {
            SchemaOp::Mixin { columns, .. } => columns.as_slice(),
            _ => &[],
        })
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(columns, ["Id", "Name"]);
}

#[test]
fn what_a_file_repeats_does_not_multiply() {
    // Types owned by types owned by types, and routes below routes.
    let owned = format!(
        "class C : DbContext {{ void F(ModelBuilder m) {{ m.Entity<E>(b => b{}.Property(x => x.Z)); }} }}",
        ".OwnsOne(x => x.Part)".repeat(2_000)
    );
    let groups = format!(
        "var app = WebApplication.Create(args); app{}.MapGet(\"/x\", () => 1);",
        ".MapGroup(\"/group\")".repeat(2_000)
    );
    let classes = format!(
        "{} class AController : ControllerBase {{ {} }}",
        "[Route(\"a\")] ".repeat(500),
        "[HttpGet] public int G() => 1; ".repeat(500)
    );
    let size = |text: &str| {
        let parsed = parse(text);
        let facts = parsed.facts.iter().map(|f| f.key.len() + 1).sum::<usize>();
        facts + parsed.schema.iter().map(|s| format!("{:?}", s.op).len()).sum::<usize>()
    };
    for text in [owned, groups, classes] {
        assert!(size(&text) < 4 * text.len(), "{}", size(&text));
    }
}

#[test]
fn large_files_are_read_in_one_pass() {
    let mut src = String::from("using Microsoft.EntityFrameworkCore;\nclass Big(ShopContext context) {\n");
    for i in 0..6_000 {
        src += &format!("  const string S{i} = \"SELECT a FROM t{i}\";\n");
        src += &format!("  void M{i}(IDbConnection c) {{ c.Execute(S{i}); context.Set{i}.Add(1); }}\n");
    }
    src += "}\n";
    let started = std::time::Instant::now();
    let parsed = parse(&src);
    let count = parsed.facts.iter().filter(|f| f.kind == fact::DB_READ).count();
    assert_eq!(count, 6_000);
    // Far from what one pass takes, and far below what a scan per item would.
    assert!(started.elapsed().as_secs() < 60);
}
