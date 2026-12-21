//! What the frameworks of Java and Kotlin say: routes, HTTP calls, queues,
//! tables and who reads and writes them.

use argus_core::schema::{Key, KeyKind, SchemaOp};
use argus_core::{fact, ParsedFile};
use argus_index::parse_file;

fn parse(path: &str, src: &str) -> ParsedFile {
    parse_file(path, "shop", src.as_bytes(), "h").unwrap().unwrap()
}

const KINDS: &[&str] = &[
    fact::API_EXPOSE,
    fact::API_CALL,
    fact::API_MOUNT,
    fact::DB_READ,
    fact::DB_WRITE,
    fact::TABLE_MODEL,
    fact::QUEUE_PUBLISH,
    fact::QUEUE_CONSUME,
];

/// One line for each fact: `owner kind detail key -> target`, with a `?` behind
/// what is not certain.
fn facts_of(path: &str, src: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id);
        symbol.unwrap_or_else(|| panic!("no symbol for {id}")).name.clone()
    };
    parsed
        .facts
        .iter()
        .filter(|f| KINDS.contains(&f.kind.as_str()))
        .map(|f| {
            let mut line = vec![name(&f.symbol_id), f.kind.clone()];
            line.extend(Some(f.detail.clone()).filter(|d| !d.is_empty()));
            line.extend(Some(f.key.clone()).filter(|k| !k.is_empty()));
            if !f.target.is_empty() {
                line.push(format!("-> {}", f.target));
            }
            if !f.literal {
                line.push("?".to_string());
            }
            line.join(" ")
        })
        .collect()
}

fn java(src: &str) -> Vec<String> {
    facts_of("src/main/java/shop/Orders.java", src)
}

fn kotlin(src: &str) -> Vec<String> {
    facts_of("src/main/kotlin/shop/Orders.kt", src)
}

fn key_text(key: &Key) -> String {
    let kind = match key.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let guessed = if key.guessed { "?" } else { "" };
    let mut line = format!("{kind}{guessed} ({})", key.columns.join(", "));
    if !key.name.is_empty() {
        line = format!("{line} {}", key.name);
    }
    if let Some(to) = &key.to {
        let by = if to.by_type { "class " } else { "" };
        line = format!("{line} -> {by}{}({})", to.table, to.columns.join(", "));
        if !to.on_delete.is_empty() {
            line = format!("{line} on delete {}", to.on_delete);
        }
    }
    line
}

fn column_text(c: &argus_core::schema::ColumnDef) -> String {
    let mut line = format!("{}{} {}", c.name, if c.certain { "" } else { "?" }, c.data_type);
    match c.nullable {
        Some(true) => line.push_str(" null"),
        Some(false) => line.push_str(" not null"),
        None => {}
    }
    if let Some(d) = &c.default {
        line.push_str(&format!(" default {d}"));
    }
    if c.generated {
        line.push_str(" generated");
    }
    if !c.field.is_empty() {
        line.push_str(&format!(" .{}", c.field));
    }
    line
}

/// What a file says about the schema, in a short form.
fn schema_of(path: &str, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for site in parse(path, src).schema {
        let sure = if site.certain { "" } else { "?" };
        let (columns, keys) = match &site.op {
            SchemaOp::CreateTable(t) => {
                let mut line = format!("table {}{sure}", t.name);
                if !t.type_name.is_empty() {
                    line.push_str(&format!(" of {}", t.type_name));
                }
                if !t.includes.is_empty() {
                    line.push_str(&format!(" with {}", t.includes.join(", ")));
                }
                if !t.comment.is_empty() {
                    line.push_str(&format!(" -- {}", t.comment));
                }
                out.push(line);
                (t.columns.clone(), t.keys.clone())
            }
            SchemaOp::Mixin {
                type_name,
                columns,
                keys,
                includes,
                ..
            } => {
                let with = if includes.is_empty() {
                    String::new()
                } else {
                    format!(" with {}", includes.join(", "))
                };
                out.push(format!("mixin {type_name}{sure}{with}"));
                (columns.clone(), keys.clone())
            }
            SchemaOp::OfType {
                type_name,
                columns,
                keys,
            } => {
                out.push(format!("to the table of {type_name}{sure}"));
                (columns.clone(), keys.clone())
            }
            SchemaOp::Unread { why, .. } => {
                out.push(format!("unread: {why}"));
                continue;
            }
            other => panic!("not expected: {other:?}"),
        };
        out.extend(columns.iter().map(|c| format!("  {}", column_text(c))));
        out.extend(keys.iter().map(|k| format!("  {}", key_text(k))));
    }
    out
}

fn java_schema(src: &str) -> Vec<String> {
    schema_of("src/main/java/shop/Order.java", src)
}

fn kotlin_schema(src: &str) -> Vec<String> {
    schema_of("src/main/kotlin/shop/Order.kt", src)
}

/// The lines of a text block, without what is around it.
fn lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let indent = lines.iter().map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    lines.iter().map(|l| l[indent..].to_string()).collect()
}

macro_rules! same {
    ($found:expr, $want:expr) => {{
        let (found, want) = ($found, lines($want));
        assert!(
            found == want,
            "found:\n{}\n\nwanted:\n{}\n",
            found.join("\n"),
            want.join("\n")
        );
    }};
}

const NOTHING: &str = "";

// ---------------------------------------------------------------------------
// Routes as annotations
// ---------------------------------------------------------------------------

#[test]
fn spring_joins_the_paths_of_class_and_method() {
    let src = r#"
package shop;

import org.springframework.web.bind.annotation.*;

@RestController
@RequestMapping("/api/orders")
public class OrderController {
    private static final String ITEMS = "/{id}/items";
    static final String V2 = "/v2" + ITEMS;

    @GetMapping
    public List<Order> list() { return null; }

    @GetMapping("/{id}")
    public Order one(@PathVariable long id) { return null; }

    @PostMapping(path = "/new", consumes = "application/json")
    public Order create() { return null; }

    @PutMapping(value = {"/{id}", "/{id}/all"})
    public Order change() { return null; }

    @DeleteMapping(ITEMS)
    public void clear() { }

    @PatchMapping(OrderController.V2 + "/first")
    public void first() { }

    @RequestMapping(value = "/search", method = {RequestMethod.GET, RequestMethod.POST})
    public Order search() { return null; }

    @RequestMapping("/any")
    public Order any() { return null; }

    @GetMapping(Paths.REPORT)
    public Order report() { return null; }

    @GetMapping("${shop.admin-path}/report")
    public Order admin() { return null; }

    public Order helper() { return null; }
}
"#;
    same!(
        java(src),
        "
        list api_expose GET /api/orders
        one api_expose GET /api/orders/{id}
        create api_expose POST /api/orders/new
        change api_expose PUT /api/orders/{id}
        change api_expose PUT /api/orders/{id}/all
        clear api_expose DELETE /api/orders/{id}/items
        first api_expose PATCH /api/orders/v2/{id}/items/first
        search api_expose GET /api/orders/search
        search api_expose POST /api/orders/search
        any api_expose ANY /api/orders/any
        report api_expose GET /api/orders/${Paths.REPORT} ?
        admin api_expose GET /api/orders/${shop.admin-path}/report ?
        "
    );
}

#[test]
fn spring_in_its_other_forms() {
    // Several paths and a method on the class, constants of the file, no slash
    // in front, and full names instead of imports.
    let src = r#"
package shop;

import static org.springframework.web.bind.annotation.RequestMethod.*;

@org.springframework.stereotype.Controller
@org.springframework.web.bind.annotation.RequestMapping(path = {Base.A, "b/"}, method = GET)
class A {
    @org.springframework.web.bind.annotation.RequestMapping("x")
    String x() { return ""; }
}

class Base { static final String A = "/a"; }
"#;
    same!(
        java(src),
        "
        x api_expose GET /a/x
        x api_expose GET /b/x
        "
    );
}

#[test]
fn an_interface_with_mappings_is_not_certain_to_serve_them() {
    let src = r#"
import org.springframework.web.bind.annotation.GetMapping;

interface OrderApi {
    @GetMapping("/orders")
    List<Order> list();
}
"#;
    same!(java(src), "list api_expose GET /orders ?");
}

#[test]
fn annotations_of_somebody_else_are_no_routes() {
    // No import, an import from another package, an own annotation that hides
    // the one of the wildcard, comments and strings.
    for src in [
        r#"class A { @GetMapping("/x") void a() {} }"#,
        r#"
import com.acme.web.GetMapping;
import org.springframework.web.bind.annotation.RestController;
@RestController class A { @GetMapping("/x") void a() {} }"#,
        r#"
import org.springframework.web.bind.annotation.*;
@interface GetMapping { String value(); }
@RestController class A { @GetMapping("/x") void a() {} }"#,
        r#"
import org.springframework.web.bind.annotation.*;
@RestController class A {
    // @GetMapping("/x")
    /* @PostMapping("/y") */
    String a() { return "@GetMapping(\"/x\") void b() {}"; }
}"#,
    ] {
        same!(java(src), NOTHING);
    }
}

#[test]
fn routes_of_a_gateway() {
    // A client built in the method, a host in a field that can be changed, and
    // routes added to a router for files.
    let src = r#"
package shop.gateway;

import org.springframework.context.annotation.Bean;
import org.springframework.web.bind.annotation.*;
import org.springframework.web.reactive.function.client.WebClient;
import org.springframework.web.reactive.function.server.*;

@RestController
@RequestMapping("/api/gateway")
class Gateway {
    private final WebClient.Builder builder;
    private String hostname = "http://lines-service/";

    @GetMapping(value = "orders/{orderId}")
    Mono<Order> order(@PathVariable int orderId) {
        return builder.build().get()
            .uri("http://orders-service/orders/{orderId}", orderId)
            .retrieve()
            .bodyToMono(Order.class)
            .flatMap(o -> builder.build().get().uri(hostname + "lines?orderId={ids}", o.ids()).retrieve());
    }

    @Bean
    RouterFunction<?> files() {
        return RouterFunctions.resources("/**", new ClassPathResource("static/"))
            .andRoute(RequestPredicates.GET("/"), request -> ServerResponse.ok().bodyValue(index));
    }
}
"#;
    same!(
        java(src),
        "
        order api_expose GET /api/gateway/orders/{orderId}
        order api_call GET http://orders-service/orders/{orderId}
        order api_call GET http://lines-service/lines?orderId={ids} ?
        files api_expose GET /
        "
    );
}

#[test]
fn files_of_tests_give_nothing() {
    let src = r#"
package shop;
import org.junit.jupiter.api.Test;
import org.springframework.web.bind.annotation.*;
@RestController class FakeController { @GetMapping("/fake") void a() {} }
"#;
    for path in [
        "src/test/java/shop/Fake.java",
        "shop/src/integrationTest/java/shop/Fake.java",
        "src/main/java/shop/OrderControllerTest.java",
    ] {
        same!(facts_of(path, src), NOTHING);
    }
    // A package named `test`, and an entity named like one.
    for path in ["src/main/java/shop/test/Fake.java", "src/main/java/shop/Lab.java"] {
        same!(facts_of(path, src), "a api_expose GET /fake");
    }
}

#[test]
fn spring_in_kotlin() {
    let src = r#"
package shop

import org.springframework.web.bind.annotation.*

private const val BASE = "/orders"
private const val VIEW = "orders/list"

/** Orders. */
@RestController
@RequestMapping("/api")
class OrderController(private val orders: OrderRepository) {

    @GetMapping("$BASE/{id}")
    fun one(@PathVariable id: Long): Order = orders.one(id)

    @GetMapping("/a", "/b")
    fun two() = 1

    @RequestMapping(path = ["/c", PATH], method = [RequestMethod.PUT])
    fun three() {}

    @PostMapping(value = ["${BASE}/new"])
    suspend fun create() {}

    companion object {
        const val PATH = "/d"
    }
}
"#;
    same!(
        kotlin(src),
        "
        one api_expose GET /api/orders/{id}
        two api_expose GET /api/a
        two api_expose GET /api/b
        three api_expose PUT /api/c
        three api_expose PUT /api/d
        create api_expose POST /api/orders/new
        "
    );
}

#[test]
fn import_with_another_name() {
    let src = r#"
import org.springframework.web.bind.annotation.GetMapping as Fetch
import org.springframework.web.bind.annotation.RestController

@RestController
class A {
    @Fetch("/a") fun a() {}
    @GetMapping("/b") fun b() {}
}
"#;
    same!(kotlin(src), "a api_expose GET /a");
}

#[test]
fn jaxrs_resources_and_sub_resources() {
    let src = r#"
package shop;

import jakarta.ws.rs.GET;
import jakarta.ws.rs.POST;
import jakarta.ws.rs.Path;
import jakarta.ws.rs.Produces;

@Path("orders")
public class OrderResource {
    @GET
    public String list() { return ""; }

    @POST
    @Path("/{id: \\d+}/items")
    public void add() { }

    @Path("{id}/lines")
    public LineResource lines() { return null; }

    @Produces("text/plain")
    public String helper() { return ""; }
}

class LineResource {
    @GET @Path("{line}")
    public String one() { return ""; }
}
"#;
    same!(
        java(src),
        r"
        lines api_mount /orders/{id}/lines -> LineResource
        list api_expose GET /orders
        add api_expose POST /orders/{id: \d+}/items
        one api_expose GET ${prefix}/{line} ?
        "
    );
}

#[test]
fn micronaut_controllers_and_clients() {
    let src = r#"
import io.micronaut.http.annotation.*;
import io.micronaut.http.client.annotation.Client;

@Controller("/orders")
class OrderController {
    @Get("/{id}") String one() { return ""; }
    @Post String create() { return ""; }
    @Get("/{?page,size}") String page() { return ""; }
}

@Client("http://stock/api")
interface StockClient {
    @Get("/items/{id}") String item();
}

@Client("stock")
interface ById {
    @Delete(uri = "/items/{id}") String item();
}
"#;
    same!(
        java(src),
        "
        one api_expose GET /orders/{id}
        create api_expose POST /orders
        page api_expose GET /orders/
        item api_call GET http://stock/api/items/{id}
        item api_call DELETE http://stock/items/{id}
        "
    );
}

#[test]
fn interfaces_of_http_clients_call_routes() {
    let src = r#"
import org.springframework.cloud.openfeign.FeignClient;
import org.springframework.web.bind.annotation.*;
import org.springframework.web.service.annotation.*;

@FeignClient(name = "stock-service", path = "/api")
interface Stock {
    @GetMapping("/items/{id}") Item item(@PathVariable long id);
    @RequestMapping("/items") Item all();
}

@FeignClient(value = "pay", url = "${pay.url}")
interface Pay {
    @PostMapping("/charges") void charge();
}

@HttpExchange(url = "/ship")
interface Ship {
    @GetExchange("/{id}") String one();
    @HttpExchange(method = "PUT", url = "/{id}") String put();
}
"#;
    same!(
        java(src),
        "
        item api_call GET http://stock-service/api/items/{id}
        all api_call GET http://stock-service/api/items
        charge api_call POST ${pay.url}/charges ?
        one api_call GET /ship/{id}
        put api_call PUT /ship/{id}
        "
    );
}

#[test]
fn plain_feign_and_microprofile() {
    let src = r#"
import feign.RequestLine;
import jakarta.ws.rs.GET;
import jakarta.ws.rs.Path;
import org.eclipse.microprofile.rest.client.inject.RegisterRestClient;

interface GitHub {
    @RequestLine("GET /repos/{owner}?page={page}") List<Repo> repos();
}

@Path("/stock")
@RegisterRestClient(baseUri = "http://stock:8080")
interface Stock {
    @GET @Path("/{id}") Item one();
}
"#;
    same!(
        java(src),
        "
        repos api_call GET /repos/{owner}?page={page}
        one api_call GET http://stock:8080/stock/{id}
        "
    );
}

// ---------------------------------------------------------------------------
// Routes as code
// ---------------------------------------------------------------------------

#[test]
fn spring_functional_routes() {
    let src = r#"
import org.springframework.context.annotation.Bean;
import static org.springframework.web.reactive.function.server.RequestPredicates.*;
import static org.springframework.web.reactive.function.server.RouterFunctions.*;
import org.springframework.web.reactive.function.server.*;

class Routes {
    private final OrderHandler orders;

    @Bean
    RouterFunction<ServerResponse> all(ItemHandler items) {
        return route(GET("/orders").and(accept(JSON)), orders::list)
            .andRoute(POST("/orders"), orders::create)
            .andNest(path("/items"), route(GET("/{id}"), items::one));
    }

    @Bean
    RouterFunction<ServerResponse> built(ItemHandler items) {
        return route()
            .GET("/a", orders::list)
            .path("/b", b -> b
                .POST("/c", accept(JSON), items::create)
                .DELETE("/d", request -> ok().build()))
            .nest(path("/n"), b -> b.PATCH("/f", items::change))
            .nest(path("/m"), this::others)
            .add(others())
            .build();
    }

    RouterFunction<ServerResponse> others() {
        return route().PUT("/e", this::put).build();
    }

    ServerResponse put(ServerRequest r) { return null; }
}
"#;
    same!(
        java(src),
        "
        all api_expose GET /orders -> OrderHandler.list
        all api_expose POST /orders -> OrderHandler.create
        all api_expose GET /items/{id} -> ItemHandler.one
        built api_expose GET /a -> OrderHandler.list
        built api_mount /m -> others
        built api_mount -> others
        built api_expose POST /b/c -> ItemHandler.create
        built api_expose DELETE /b/d
        built api_expose PATCH /n/f -> ItemHandler.change
        put api_expose PUT ${prefix}/e ?
        "
    );
}

#[test]
fn spring_router_dsl_in_kotlin() {
    let src = r#"
import org.springframework.context.annotation.Bean
import org.springframework.web.reactive.function.server.coRouter
import org.springframework.web.reactive.function.server.router

class Routes(private val orders: OrderHandler) {
    @Bean
    fun routes() = router {
        GET("/orders", orders::list)
        "/api".nest {
            accept(JSON).nest {
                POST("/orders", orders::create)
            }
            GET("/health") { ok().build() }
            (DELETE("/orders/{id}") and accept(JSON)).invoke(orders::delete)
        }
    }

    fun inner() = coRouter {
        GET("/x", ::show)
    }
}

fun show() {}
"#;
    same!(
        kotlin(src),
        "
        routes api_expose GET /orders -> OrderHandler.list
        routes api_expose POST /api/orders -> OrderHandler.create
        routes api_expose GET /api/health
        routes api_expose DELETE /api/orders/{id} -> OrderHandler.delete
        show api_expose GET ${prefix}/x ?
        "
    );
}

#[test]
fn ktor_routes() {
    let src = r#"
package shop

import io.ktor.http.HttpMethod
import io.ktor.server.application.*
import io.ktor.server.routing.*

fun Application.module(orders: OrderService) {
    routing {
        get("/health") { call.respondText("ok") }
        route("/api") {
            get { call.respond(1) }
            route("/orders") {
                get("/{id}") {
                    val x = cache.get("key") { 1 }
                    call.respond(orders.get("/not/a/route"))
                }
                post { }
                route("/{id}/lines", HttpMethod.Put) { handle { } }
            }
            authenticate("jwt") {
                delete("/users/{id}") { }
                stockRoutes()
            }
            method(HttpMethod.Head) { handle { } }
        }
        itemRoutes(orders)
        get("/list", listOrders)
        static("/files") { files("x") }
    }
}

fun Route.itemRoutes(orders: OrderService) {
    route("/items") {
        put("/{id}") { }
    }
}

fun register(route: Route, router: Router) {
    route.get("/r/{id?}") { }
    router.get("/no") { }
}

fun load(map: Map<String, String>) {
    map.get("/x")
    get("/y") { }
}
"#;
    same!(
        kotlin(src),
        "
        module api_expose GET /health
        module api_expose GET /api
        module api_expose GET /api/orders/{id}
        module api_expose POST /api/orders
        module api_expose PUT /api/orders/{id}/lines
        module api_expose DELETE /api/users/{id}
        module api_mount /api -> stockRoutes
        module api_expose HEAD /api
        module api_mount -> itemRoutes
        module api_expose GET /list -> listOrders
        itemRoutes api_expose PUT ${prefix}/items/{id} ?
        register api_expose GET ${prefix}/r/{id} ?
        load api_expose GET ${prefix}/y ?
        "
    );
}

#[test]
fn ktor_resources_of_the_same_file() {
    let src = r#"
import io.ktor.resources.*
import io.ktor.server.resources.*
import io.ktor.server.routing.routing

@Resource("/orders")
class Orders(val page: Int = 0) {
    @Resource("{id}")
    class ById(val parent: Orders = Orders(), val id: Long)
}

fun Application.module() {
    routing {
        get<Orders> { }
        put<Orders.ById> { }
        get<Elsewhere> { }
    }
}
"#;
    same!(
        kotlin(src),
        "
        module api_expose GET /orders
        module api_expose PUT /orders/{id}
        "
    );
}

#[test]
fn calls_named_like_routes_are_none() {
    for src in [
        // No Ktor.
        r#"fun main() { routing { get("/x") { } } }"#,
        // Ktor's client and an own function.
        r#"
import io.ktor.server.routing.routing
fun get(path: String, f: () -> Unit) {}
fun main() { get("/x") { } }"#,
        // A comment and a string.
        r#"
import io.ktor.server.routing.*
fun main() { routing { /* get("/x") { } */ log("get(\"/x\") { }") } }"#,
    ] {
        let found = kotlin(src);
        assert!(found.iter().all(|f| !f.contains("api_expose")), "{found:?}");
    }
}

// ---------------------------------------------------------------------------
// HTTP calls
// ---------------------------------------------------------------------------

#[test]
fn rest_template() {
    let src = r#"
package shop;

import org.springframework.beans.factory.annotation.Value;
import org.springframework.http.HttpMethod;
import org.springframework.http.RequestEntity;
import org.springframework.web.client.RestTemplate;
import org.springframework.web.util.UriComponentsBuilder;

class StockClient {
    private static final String BASE = "http://stock/api";
    private final RestTemplate rest = new RestTemplate();
    private final Map<String, String> cache = new HashMap<>();
    @Value("${pay.url}") private String payUrl;

    Item one(long id) {
        return rest.getForObject(BASE + "/items/{id}", Item.class, id);
    }
    void change(long id) {
        rest.put("http://stock/api/items/" + id, null);
        rest.delete(String.format("%s/items/%d", BASE, id));
        cache.put("http://not/a/call", "x");
    }
    void exchange(String url) {
        rest.exchange(BASE + "/items", HttpMethod.PATCH, null, Item.class);
        rest.exchange(url, HttpMethod.GET, null, Item.class);
        rest.exchange(RequestEntity.post("http://stock/api/items").build(), Item.class);
    }
    void pay() {
        rest.postForEntity(payUrl + "/charges", null, Void.class);
        String uri = UriComponentsBuilder.fromHttpUrl("http://stock").path("/api/items").queryParam("a", 1).toUriString();
        rest.getForEntity(uri, Item.class);
    }
}
"#;
    same!(
        java(src),
        "
        one api_call GET http://stock/api/items/{id}
        change api_call PUT http://stock/api/items/${id} ?
        change api_call DELETE http://stock/api/items/${id} ?
        exchange api_call PATCH http://stock/api/items
        exchange api_call POST http://stock/api/items
        pay api_call POST ${pay.url}/charges ?
        pay api_call GET http://stock/api/items
        "
    );
}

#[test]
fn web_client_and_rest_client() {
    let src = r#"
package shop;

import org.springframework.http.HttpMethod;
import org.springframework.web.reactive.function.client.WebClient;
import org.springframework.web.client.RestClient;

class Clients {
    private final WebClient stock = WebClient.create("http://stock");
    private final RestClient pay;
    private final WebClient plain;

    Clients(RestClient.Builder builder, WebClient plain) {
        this.pay = builder.baseUrl("http://pay/v1").build();
        this.plain = plain;
    }

    void calls(long id) {
        stock.get().uri("/items/{id}", id).retrieve().bodyToMono(Item.class);
        pay.post().uri("/charges").body(x).retrieve();
        plain.method(HttpMethod.PUT).uri("http://ship/{id}", id).retrieve();
        stock.get().uri(b -> b.path("/search").queryParam("q", "x").build()).retrieve();
        plain.delete().uri("/anywhere").retrieve();
    }
}
"#;
    same!(
        java(src),
        "
        calls api_call GET http://stock/items/{id}
        calls api_call POST http://pay/v1/charges
        calls api_call PUT http://ship/{id}
        calls api_call GET http://stock/search
        calls api_call DELETE /anywhere
        "
    );
}

#[test]
fn java_http_client() {
    let src = r#"
import java.net.URI;
import java.net.http.*;

class A {
    void calls(String body, String id) {
        HttpRequest a = HttpRequest.newBuilder(URI.create("http://stock/items")).build();
        HttpRequest b = HttpRequest.newBuilder()
            .uri(new URI("http://stock/items"))
            .header("a", "b")
            .POST(HttpRequest.BodyPublishers.ofString(body))
            .build();
        var c = HttpRequest.newBuilder().uri(URI.create("http://stock/items/" + id)).method("PATCH", null);
    }
}
"#;
    same!(
        java(src),
        "
        calls api_call GET http://stock/items
        calls api_call POST http://stock/items
        calls api_call PATCH http://stock/items/${id} ?
        "
    );
}

#[test]
fn clients_in_kotlin() {
    let src = r#"
import io.ktor.client.HttpClient
import io.ktor.client.request.*
import org.springframework.web.client.RestTemplate
import org.springframework.web.reactive.function.client.WebClient

class Clients(private val rest: RestTemplate, private val http: HttpClient) {
    private val web = WebClient.builder().baseUrl("http://stock").build()

    suspend fun calls(id: Long) {
        rest.getForObject("http://stock/items/$id", Item::class.java)
        web.get().uri("/items/{id}", id).retrieve()
        http.post("http://stock/items/${id}/lines") { setBody(1) }
        web.get().uri { it.path("/search").build() }.retrieve()
    }
}
"#;
    same!(
        kotlin(src),
        "
        calls api_call GET http://stock/items/${id} ?
        calls api_call GET http://stock/items/{id}
        calls api_call POST http://stock/items/${id}/lines ?
        calls api_call GET http://stock/search
        "
    );
}

#[test]
fn methods_named_like_calls_are_none() {
    let src = r#"
import java.util.*;
import org.springframework.stereotype.Service;

@Service
class A {
    Map<String, String> m;
    void a() {
        m.put("http://x/y", "z");
        client.get().uri("/x").retrieve();
        other.getForObject("http://x/y", String.class);
        // rest.getForObject("http://x/z", String.class);
    }
}
"#;
    same!(java(src), NOTHING);
}

// ---------------------------------------------------------------------------
// Queues
// ---------------------------------------------------------------------------

#[test]
fn spring_listeners_and_templates() {
    let src = r#"
package shop;

import io.awspring.cloud.sqs.annotation.SqsListener;
import org.springframework.amqp.rabbit.annotation.*;
import org.springframework.amqp.rabbit.core.RabbitTemplate;
import org.springframework.jms.annotation.JmsListener;
import org.springframework.kafka.annotation.*;
import org.springframework.kafka.core.KafkaTemplate;

class Events {
    static final String ORDERS = "orders";
    private final KafkaTemplate<String, Order> kafka;
    private final RabbitTemplate rabbit;
    private final Mailer mailer;

    @KafkaListener(topics = {ORDERS, "returns"}, groupId = "shop")
    void orders(Order o) { }

    @KafkaListener(topicPattern = "audit-.*")
    void audit(String s) { }

    @KafkaListener(topics = "${shop.topic}")
    void setting(String s) { }

    @RabbitListener(queues = "mails")
    void mails(String s) { }

    @RabbitListener(bindings = @QueueBinding(value = @Queue("bound"), exchange = @Exchange("x"), key = "k"))
    void bound(String s) { }

    @JmsListener(destination = "legacy")
    void legacy(String s) { }

    @SqsListener("https://sqs.eu-west-1.amazonaws.com/1/parcels")
    void parcels(String s) { }

    void send(Order o, String topic) {
        kafka.send(ORDERS, o);
        kafka.send("orders", "key", o);
        kafka.send(topic, o);
        rabbit.convertAndSend("mails", o);
        rabbit.convertAndSend("events", "order.created", o);
        rabbit.convertAndSend("events", routingKey(o), o);
        mailer.send("somebody", o);
    }
}
"#;
    same!(
        java(src),
        "
        orders queue_consume topic orders
        orders queue_consume topic returns
        audit queue_consume topic audit-.* ?
        setting queue_consume topic ${shop.topic} ?
        mails queue_consume queue mails
        bound queue_consume queue bound
        legacy queue_consume queue legacy
        parcels queue_consume queue parcels
        send queue_publish topic orders
        send queue_publish topic orders
        send queue_publish topic ${topic} ?
        send queue_publish queue mails
        send queue_publish exchange events
        send queue_publish exchange events ?
        "
    );
}

#[test]
fn queues_in_kotlin_and_kafkas_own_client() {
    let src = r#"
import org.apache.kafka.clients.consumer.KafkaConsumer
import org.apache.kafka.clients.producer.ProducerRecord
import org.springframework.kafka.annotation.KafkaListener

class Events(private val consumer: KafkaConsumer<String, String>) {
    @KafkaListener(topics = ["orders", RETURNS])
    fun orders(s: String) {
        producer.send(ProducerRecord("audit", s))
        consumer.subscribe(listOf("stock", "prices"))
    }
    companion object { const val RETURNS = "returns" }
}
"#;
    same!(
        kotlin(src),
        "
        orders queue_consume topic orders
        orders queue_consume topic returns
        orders queue_publish topic audit
        orders queue_consume topic stock
        orders queue_consume topic prices
        "
    );
}

#[test]
fn listeners_of_somebody_else_are_none() {
    let src = r#"
import com.acme.KafkaListener;
import com.acme.KafkaTemplate;
class A {
    KafkaTemplate kafkaTemplate;
    @KafkaListener(topics = "x") void a() { kafkaTemplate.send("y", 1); }
}
"#;
    same!(java(src), NOTHING);
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

#[test]
fn an_entity_is_a_table() {
    let src = r#"
package shop;

import jakarta.persistence.*;
import java.math.BigDecimal;

@Entity
@Table(name = "orders", schema = "shop",
       uniqueConstraints = @UniqueConstraint(name = "uq_number", columnNames = {"shop_id", "number"}),
       indexes = {@Index(name = "ix_state", columnList = "state, created_at DESC"), @Index(columnList = "note", unique = true)})
public class Order extends Audited implements Serializable {
    private static final long serialVersionUID = 1L;
    public static final String NAME = "x";

    @Id
    @GeneratedValue(strategy = GenerationType.IDENTITY)
    @Column(name = "id")
    private Long id;

    @Column(name = "number", nullable = false, unique = true, length = 40)
    private String number;

    @Column(precision = 10, scale = 2, nullable = true)
    private BigDecimal totalPrice;

    @Enumerated(EnumType.STRING)
    @Column(name = "state", columnDefinition = "varchar(20) not null default 'new'")
    private State state;

    private int lineCount;
    private String note;

    @Transient
    private String shown;
    private transient String cached;

    @ManyToOne(optional = false, fetch = FetchType.LAZY)
    @JoinColumn(name = "shop_id", referencedColumnName = "id")
    private Shop shop;

    @ManyToOne
    private Customer customer;

    @OneToOne(mappedBy = "order")
    private Invoice invoice;

    @OneToMany(mappedBy = "order", cascade = CascadeType.ALL)
    private List<Line> lines = new ArrayList<>();

    public String getNumber() { return number; }
}
"#;
    same!(
        java_schema(src),
        "
        table shop.orders of Order with Audited
          id Long not null generated
          number String(40) not null
          total_price? BigDecimal(10, 2) null .totalPrice
          state varchar(20) not null default 'new'
          line_count? int not null .lineCount
          note? String
          shop_id Shop not null .shop
          customer_id? Customer .customer
          primary (id)
          unique (number)
          foreign (shop_id) -> class Shop(id)
          foreign? (customer_id) -> class Customer()
          unique (shop_id, number) uq_number
          index (state, created_at) ix_state
          unique (note)
        "
    );
    same!(java(src), "Order table_model shop.orders");
}

#[test]
fn names_of_tables_that_are_not_written() {
    let src = r#"
import javax.persistence.*;

@Entity
class OrderItem { @Id Long id; }

@Entity(name = "Parcel")
class ShippedParcel { @Id Long id; }

@Entity
@Table(name = "customerOrders")
class Mixed { @Id Long id; }
"#;
    same!(
        java_schema(src),
        "
        table order_item? of OrderItem
          id? Long not null
          primary (id)
        table parcel? of ShippedParcel
          id? Long not null
          primary (id)
        table customerOrders? of Mixed
          id? Long not null
          primary (id)
        "
    );
    same!(
        java(src),
        "
        OrderItem table_model order_item ?
        ShippedParcel table_model parcel ?
        Mixed table_model customerOrders ?
        "
    );
}

#[test]
fn classes_that_give_their_columns() {
    let src = r#"
import jakarta.persistence.*;

@MappedSuperclass
abstract class Base {
    @Id @GeneratedValue private Long id;
    @Version private int version;
}

@Embeddable
class Address {
    @Column(name = "street") private String street;
    private String zipCode;
}

@Entity @Table(name = "customers")
class Customer extends Base {
    @Embedded private Address home;

    @Embedded
    @AttributeOverrides({
        @AttributeOverride(name = "street", column = @Column(name = "work_street")),
        @AttributeOverride(name = "zipCode", column = @Column(name = "work_zip"))
    })
    private Address work;

    @Embedded
    @AttributeOverride(name = "city", column = @Column(name = "bank_city"))
    private Bank bank;
}
"#;
    same!(
        java_schema(src),
        "
        mixin Base
          id? Long not null generated
          version? int not null
          primary (id)
        mixin Address
          street String
          zip_code? String .zipCode
        table customers of Customer with Base, Address
          work_street String .street
          work_zip String .zipCode
          bank_city  .city
        unread: bank has more columns of Bank than the ones renamed here
        "
    );
}

#[test]
fn names_in_constants_and_in_quotes() {
    let src = r#"
import jakarta.persistence.*;
import org.hibernate.annotations.Subselect;

@Entity
@Table(name = Order.TABLE, schema = Schemas.SHOP)
class Order {
    static final String TABLE = "orders";
    @Id @Column(name = "\"id\"") UUID id;
    @Column(name = "`state`") String state;
    @ManyToOne @JoinColumns({
        @JoinColumn(name = "shop_id", referencedColumnName = "id"),
        @JoinColumn(name = "shop_region", referencedColumnName = "region")
    }) Shop shop;
    @ManyToOne(targetEntity = Person.class) @JoinColumn(foreignKey = @ForeignKey(name = "fk_owner")) Object owner;
}

@Entity @Subselect("select * from orders") class Totals { @Id Long id; }
"#;
    same!(
        java_schema(src),
        "
        table ${Schemas.SHOP}.orders? of Order
          id UUID not null
          state String
          shop_id Shop .shop
          shop_region Shop .shop
          owner_id? Person .owner
          primary (id)
          foreign (shop_id, shop_region) -> class Shop(id, region)
          foreign? (owner_id) fk_owner -> class Person()
        unread: Totals is read from a query, not from a table
        "
    );
}

#[test]
fn tables_between_classes() {
    let src = r#"
import jakarta.persistence.*;

@Entity @Table(name = "vets")
class Vet {
    @Id @Column(name = "id") Integer id;

    @ManyToMany(fetch = FetchType.EAGER)
    @JoinTable(name = "vet_skills", joinColumns = @JoinColumn(name = "vet_id", nullable = false),
               inverseJoinColumns = @JoinColumn(name = "skill_id"))
    Set<Skill> skills;

    @ManyToMany Set<Town> towns;
    @ManyToMany(mappedBy = "vets") Set<Club> clubs;

    @ElementCollection
    @CollectionTable(name = "vet_phones", joinColumns = @JoinColumn(name = "vet_id"))
    @Column(name = "phone")
    List<String> phones;

    @OneToMany
    @JoinColumn(name = "vet_id")
    List<Visit> visits;

    @OneToMany
    @JoinColumn(name = "vet_id")
    List<Room> rooms;
}

@Entity @Table(name = "rooms")
class Room { @Id @Column(name = "id") Long id; }
"#;
    same!(
        java_schema(src),
        "
        table vets of Vet
          id Integer not null
          primary (id)
        table vet_skills
          vet_id Vet not null
          skill_id Skill
          foreign (vet_id) -> class Vet()
          foreign (skill_id) -> class Skill()
        table vets_towns?
          vet_id? Vet
          towns_id? Town
          foreign? (vet_id) -> class Vet()
          foreign? (towns_id) -> class Town()
        table vet_phones
          vet_id Vet
          phone String .phones
          foreign (vet_id) -> class Vet()
        to the table of Visit
          vet_id Vet
          foreign (vet_id) -> class Vet()
        to the table of Room
          vet_id Vet
          foreign (vet_id) -> class Vet()
        table rooms of Room
          id Long not null
          primary (id)
        "
    );
}

#[test]
fn classes_below_an_entity() {
    let src = r#"
import jakarta.persistence.*;

@Entity @Table(name = "payments")
@Inheritance(strategy = InheritanceType.SINGLE_TABLE)
abstract class Payment { @Id @Column(name = "id") Long id; }

@Entity
class CardPayment extends Payment {
    @Column(name = "card", unique = true) String card;
    @ElementCollection @CollectionTable(name = "card_notes") @Column(name = "note") List<String> notes;
}

@Entity
class CashPayment extends Payment { }

@Entity @Table(name = "assets")
@Inheritance(strategy = InheritanceType.JOINED)
abstract class Asset { @Id @Column(name = "id") Long id; }

@Entity @Table(name = "cars") @PrimaryKeyJoinColumn(name = "asset_id")
class Car extends Asset { @Column(name = "doors") Integer doors; }

@Entity @DiscriminatorValue("GOLD")
class GoldCustomer extends Customer {
    @Column(name = "points") Integer points;
    @OneToOne Person adviser;
}
"#;
    same!(
        java_schema(src),
        "
        table payments of Payment
          id Long not null
          primary (id)
        to the table of Payment
          card String
          unique (card)
        table card_notes
          card_payment_id? CardPayment
          note String .notes
          foreign? (card_payment_id) -> class CardPayment()
        table assets of Asset
          id Long not null
          primary (id)
        table cars of Car
          asset_id Asset not null
          doors Integer
          primary (asset_id)
          foreign (asset_id) -> class Asset()
        to the table of Customer
          points Integer
          adviser_id? Person .adviser
          unique? (adviser_id)
          foreign? (adviser_id) -> class Person()
        "
    );
    same!(
        java(src),
        "
        Payment table_model payments
        CardPayment table_model payments
        CashPayment table_model payments
        Asset table_model assets
        Car table_model cars
        "
    );
}

#[test]
fn keys_of_several_columns() {
    let src = r#"
import jakarta.persistence.*;
import org.hibernate.annotations.*;

@Embeddable
class LineId {
    @Column(name = "order_id") Long orderId;
    @Column(name = "position") Integer position;
}

@Entity @jakarta.persistence.Table(name = "lines")
class Line {
    @EmbeddedId LineId id;

    @MapsId("orderId")
    @ManyToOne @JoinColumn(name = "order_id") @OnDelete(action = OnDeleteAction.CASCADE)
    Order order;

    @ColumnDefault("1") @Column(name = "amount") int amount;
    @Formula("amount * 2") int twice;
}

@Entity @jakarta.persistence.Table(name = "profiles")
class Profile {
    @Id Long id;
    @MapsId @OneToOne @JoinColumn(name = "user_id") User user;
    @Column(name = "shop_id", nullable = false) Long shopId;
    @ManyToOne @JoinColumn(name = "shop_id", insertable = false, updatable = false) Shop shop;
}
"#;
    same!(
        java_schema(src),
        "
        mixin LineId
          order_id Long .orderId
          position Integer
        table lines of Line
          position Integer not null
          order_id Order not null .order
          amount int not null default 1
          primary (order_id, position)
          foreign (order_id) -> class Order() on delete cascade
        table profiles of Profile
          user_id User not null .user
          shop_id Long not null .shopId
          primary (user_id)
          foreign (user_id) -> class User()
          foreign (shop_id) -> class Shop()
        "
    );
}

#[test]
fn entities_in_kotlin() {
    let src = r#"
package shop

import jakarta.persistence.*

private const val TABLE = "orders"

@Entity
@Table(name = TABLE, indexes = [Index(name = "ix_note", columnList = "note")])
data class Order(
    @Id
    @GeneratedValue(strategy = GenerationType.IDENTITY)
    @Column(name = "id")
    val id: Long? = null,

    @field:Column(name = "number", nullable = false, length = 40)
    var number: String,

    @ManyToOne
    @JoinColumn(name = "customer_id")
    val customer: Customer,

    var amount: Int = 0,
    note: String,
) : Base() {
    @Column(name = "note")
    var note: String? = note

    @ElementCollection
    @CollectionTable(name = "order_tags", joinColumns = [JoinColumn(name = "order_id")])
    @Column(name = "tag")
    val tags: MutableSet<String> = mutableSetOf()

    var city = ""

    @Transient
    var shown = ""

    val total: Int get() = amount * 2
    val later by lazy { 1 }

    companion object { const val MAX = 3 }
}
"#;
    same!(
        kotlin_schema(src),
        "
        table orders of Order with Base
          id Long not null generated
          number String(40) not null
          customer_id Customer .customer
          amount? Int not null
          note String
          city? String
          primary (id)
          foreign (customer_id) -> class Customer()
          index (note) ix_note
        table order_tags
          order_id Order
          tag String .tags
          foreign (order_id) -> class Order()
        "
    );
}

#[test]
fn spring_data_jdbc_and_r2dbc() {
    let src = r#"
package shop

import org.springframework.data.annotation.Id
import org.springframework.data.annotation.Transient
import org.springframework.data.relational.core.mapping.Column
import org.springframework.data.relational.core.mapping.Table

@Table("orders")
data class Order(
    @Id val id: Long?,
    @Column("order_number") val number: String,
    val createdAt: Instant,
    @Transient val shown: String,
)
"#;
    same!(
        kotlin_schema(src),
        "
        table orders of Order
          id? Long not null
          order_number String .number
          created_at? Instant .createdAt
          primary (id)
        "
    );
    let src = r#"
import org.springframework.data.annotation.Id;
import org.springframework.data.relational.core.mapping.*;

@Table(schema = "shop", name = "lines")
record Line(@Id Long id, int amount, @MappedCollection(idColumn = "line") Set<Part> parts) {}
"#;
    same!(
        java_schema(src),
        "
        table shop.lines of Line
          id? Long not null
          amount? int not null
          primary (id)
        "
    );
}

#[test]
fn getters_with_the_annotations() {
    let src = r#"
import javax.persistence.*;

@Entity @Table(name = "users")
public class User {
    private Long id;
    private String firstName;
    @Id @Column(name = "id") public Long getId() { return id; }
    @Column(name = "first") public String getFirstName() { return firstName; }
    @Transient public String getShown() { return ""; }
    public void setId(Long id) { this.id = id; }
}
"#;
    same!(
        java_schema(src),
        "
        table users of User
          id Long not null
          first String .firstName
          primary (id)
        "
    );
}

#[test]
fn exposed_tables() {
    let src = r#"
package shop

import org.jetbrains.exposed.dao.id.IntIdTable
import org.jetbrains.exposed.sql.*

object Cities : IntIdTable("cities") {
    val name = varchar("name", 50).uniqueIndex("uq_city")
}

object Users : Table("users") {
    val id = integer("id").autoIncrement()
    val name = varchar("name", length = 50)
    val cityId = reference("city_id", Cities, onDelete = ReferenceOption.CASCADE).nullable()
    val bossId = (integer("boss_id") references Users.id).nullable()
    val active = bool("active").default(true)
    private val other = 3
    override val primaryKey = PrimaryKey(id, name = "pk_users")

    init {
        index("ix_name", false, name, cityId)
    }
}

object AuditTable : Table() {
    val note = text("note")
}

abstract class Named(name: String) : Table(name) {
    val title = text("title")
}

object Books : Named("books") {
    val pages = integer("pages")
}
"#;
    same!(
        kotlin_schema(src),
        "
        table cities of Cities
          id integer not null generated
          name varchar(50) not null
          primary (id)
          unique (name) uq_city
        table users of Users
          id integer not null generated
          name varchar(50) not null
          city_id reference null .cityId
          boss_id integer null .bossId
          active bool not null default true
          primary (id) pk_users
          foreign (city_id) -> class Cities() on delete cascade
          foreign (boss_id) -> class Users()
          index (name, city_id) ix_name
        table Audit? of AuditTable
          note text not null
        mixin Named
          title text not null
        table books of Books with Named
          pages integer not null
        "
    );
    same!(
        kotlin(src),
        "
        Cities table_model cities
        Users table_model users
        AuditTable table_model Audit ?
        Books table_model books
        "
    );
}

#[test]
fn exposed_columns_in_other_forms() {
    let src = r#"
import org.jetbrains.exposed.dao.id.UUIDTable
import org.jetbrains.exposed.sql.*

object Orders : UUIDTable("shop.orders", "order_id") {
    val total: Column<BigDecimal> = decimal("total", 10, 2).check { it greater 0 }
    val customer = reference("customer", Customers).index()
    val parent = optReference("parent_id", Orders, onDelete = ReferenceOption.SET_NULL)
    val shop = long("shop_id").references(Shops.id)
    val number = varchar(NUMBER, 20)
    fun isOpen() = true
}
"#;
    same!(
        kotlin_schema(src),
        "
        table shop.orders of Orders
          order_id uuid not null generated
          total decimal(10, 2) not null
          customer reference not null
          parent_id reference null .parent
          shop_id long not null .shop
          primary (order_id)
          index (customer)
          foreign (customer) -> class Customers()
          foreign (parent_id) -> class Orders() on delete set null
          foreign (shop_id) -> class Shops()
        "
    );
    same!(kotlin(src), "Orders table_model shop.orders");
}

#[test]
fn the_name_of_an_entity_is_in_the_names_it_makes() {
    let src = r#"
import jakarta.persistence.*;

@Entity(name = "Parcel") @Table(name = "t_parcel")
class ShippedParcel {
    @Id @Column(name = "id") Long id;
    @ElementCollection Map<String, Integer> weights;
    @ElementCollection List<Place> places;
    @OneToMany List<Stop> stops;
}
"#;
    same!(
        java_schema(src),
        "
        table t_parcel of ShippedParcel
          id Long not null
          primary (id)
        table parcel_weights?
          parcel_id? ShippedParcel
          weights_key? String
          weights? Integer
          foreign? (parcel_id) -> class ShippedParcel()
        table parcel_places? with Place
          parcel_id? ShippedParcel
          foreign? (parcel_id) -> class ShippedParcel()
        table t_parcel_stops?
          parcel_id? ShippedParcel
          stops_id? Stop
          foreign? (parcel_id) -> class ShippedParcel()
          foreign? (stops_id) -> class Stop()
        "
    );
}

#[test]
fn classes_named_like_entities_are_none() {
    for src in [
        r#"@Entity @Table(name = "x") class A { @Id Long id; }"#,
        r#"import com.acme.Entity; import com.acme.Table; @Entity @Table(name = "x") class A { Long id; }"#,
        r#"
import jakarta.persistence.*;
class Plain { @Column(name = "x") Long id; String s = "@Entity class B {}"; }
// @Entity class C {}"#,
        // `@Table` alone is no entity.
        r#"import jakarta.persistence.*; @Table(name = "x") class A { @Id Long id; }"#,
    ] {
        same!(java_schema(src), NOTHING);
        same!(java(src), NOTHING);
    }
    let src = r#"
import com.acme.Table
object Users : Table("users") { val id = integer("id") }
"#;
    same!(kotlin_schema(src), NOTHING);
}

// ---------------------------------------------------------------------------
// Reads and writes
// ---------------------------------------------------------------------------

#[test]
fn a_repository_reads_and_writes_the_table_of_its_class() {
    let src = r#"
package shop;

import org.springframework.data.jpa.repository.*;
import org.springframework.data.repository.query.Param;

public interface OrderRepository extends JpaRepository<Order, Long>, JpaSpecificationExecutor<Order> {
    List<Order> findByState(String state);
    long countByState(String state);
    void deleteByState(String state);
    List<Order> ordersOfToday();

    @Query("SELECT o FROM Order o JOIN Customer c ON c.id = o.customerId WHERE o.id = :id")
    Order one(@Param("id") long id);

    @Modifying
    @Query("update #{#entityName} o set o.state = 'x'")
    void close();

    @Query(value = "SELECT * FROM shop.orders o JOIN order_lines l ON l.order_id = o.id", nativeQuery = true)
    List<Order> all();

    @Query(Queries.BIG)
    List<Order> big();

    default Order first() { return findByState("x").get(0); }
}
"#;
    same!(
        java(src),
        "
        OrderRepository db_read -> Order
        OrderRepository db_write -> Order
        findByState db_read -> Order
        countByState db_read -> Order
        deleteByState db_write -> Order
        ordersOfToday db_read -> Order ?
        one db_read -> Order
        one db_read -> Customer
        close db_write -> Order
        all db_read shop.orders
        all db_read order_lines
        big db_read -> Order ?
        "
    );
}

#[test]
fn a_call_on_a_repository_names_the_repository() {
    let src = r#"
package shop;

import java.util.List;

public class Desk {
    private final Orders orders;
    private final List<Order> open;

    Desk(Orders orders, List<Order> open) { this.orders = orders; this.open = open; }

    void store(Order o) { this.orders.save(o); open.remove(o); }
    Order load(Long id) { return orders.findById(id).orElseThrow(); }
    void forget(Long id) { orders.deleteById(id); }
    Order byName(String name) { return orders.findByName(name); }
}
"#;
    same!(
        java(src),
        "
        store db_write by_object -> Orders
        load db_read by_object -> Orders
        forget db_write by_object -> Orders
        "
    );
    let src = r#"
package shop

class Desk(private val orders: OrderRepository) {
    fun store(o: Order) = orders.save(o)
    fun all() = orders.findAll()
}
"#;
    same!(
        kotlin(src),
        "
        store db_write by_object -> OrderRepository
        all db_read by_object -> OrderRepository
        "
    );
}

#[test]
fn other_kinds_of_repositories() {
    let src = r#"
import org.springframework.data.repository.Repository
import org.springframework.data.repository.kotlin.CoroutineCrudRepository
import org.springframework.data.r2dbc.repository.Query

interface Marker : Repository<Order, Long> {
    fun save(order: Order)
    fun findById(id: Long): Order?
}

interface Orders : CoroutineCrudRepository<Order, Long> {
    @Query("SELECT * FROM orders WHERE id = :id")
    suspend fun one(id: Long): Order?
}

interface Base<T> : CoroutineCrudRepository<T, Long> { fun findAllByName(name: String): List<T> }
"#;
    same!(
        kotlin(src),
        "
        save db_write -> Order
        findById db_read -> Order
        Orders db_read -> Order
        Orders db_write -> Order
        one db_read orders
        "
    );
}

#[test]
fn the_query_of_another_framework_is_not_certain() {
    let src = r#"
import io.micronaut.data.annotation.Query;
import io.micronaut.data.repository.CrudRepository;

interface OrderRepository extends CrudRepository<Order, Long> {
    @Query("UPDATE orders SET state = 'x'") void findAndClose();
    Order findByState(String state);
}
"#;
    same!(
        java(src),
        "
        OrderRepository db_read -> Order
        OrderRepository db_write -> Order
        findAndClose db_read -> Order ?
        findByState db_read -> Order
        "
    );
}

#[test]
fn repositories_of_quarkus() {
    let src = r#"
import io.quarkus.hibernate.orm.panache.PanacheRepository;

class OrderRepository implements PanacheRepository<Order> {
    Order byName(String name) { return find("name", name).firstResult(); }
}
class Base<T> implements PanacheRepository<T> { }
"#;
    same!(
        java(src),
        "
        OrderRepository db_read -> Order
        OrderRepository db_write -> Order
        "
    );
}

#[test]
fn interfaces_named_like_repositories_are_none() {
    for src in [
        r#"interface A extends JpaRepository<Order, Long> { Order findById(long id); }"#,
        r#"
import org.springframework.data.mongodb.repository.MongoRepository;
interface A extends MongoRepository<Order, String> { Order findByName(String name); }"#,
        r#"
import org.springframework.stereotype.Service;
@Service class OrderService { Order findById(long id) { return null; } }"#,
    ] {
        same!(java(src), NOTHING);
    }
}

#[test]
fn sql_in_jdbc_calls() {
    let src = r#"
package shop;

import java.sql.Connection;
import org.springframework.jdbc.core.JdbcTemplate;
import org.springframework.jdbc.core.simple.*;

class OrderDao {
    private static final String ONE = "SELECT * FROM orders " + "WHERE id = ?";
    private final JdbcTemplate jdbc;
    private final NamedParameterJdbcTemplate named;

    Order one(long id) { return jdbc.queryForObject(ONE, mapper, id); }

    void write(Order o) {
        jdbc.update("INSERT INTO orders (id) VALUES (?)", o.id);
        named.batchUpdate("""
            UPDATE order_lines
            SET amount = :amount
            """, params);
        new SimpleJdbcInsert(jdbc).withTableName("audit").execute(params);
    }

    List<Order> find(boolean open, String table) {
        StringBuilder sql = new StringBuilder("SELECT * FROM orders o");
        if (open) {
            sql.append(" JOIN customers c ON c.id = o.customer_id");
        }
        return jdbc.query(sql.toString(), mapper);
    }

    void dynamic(String table) throws Exception {
        jdbc.execute("DELETE FROM " + table);
        jdbc.execute("DELETE FROM log_" + table);
        try (var st = connection.prepareStatement("select name from customers where id = ?")) {
            st.executeQuery();
        }
    }

    Long client(JdbcClient client) {
        return client.sql("SELECT count(*) FROM orders").query(Long.class).single();
    }

    void none() {
        log.info("SELECT * FROM nowhere");
        jdbc.update("Select the order from the list");
    }
}
"#;
    same!(
        java(src),
        "
        one db_read orders
        write db_write orders
        write db_write order_lines
        write db_write audit
        find db_read orders ?
        find db_read customers ?
        dynamic db_read customers
        client db_read orders
        "
    );
}

#[test]
fn texts_that_depend_on_something() {
    let src = r#"
import java.sql.*;

class OrderDao {
    void find(Statement st, boolean open, int kind) throws SQLException {
        String sql = open ? "SELECT * FROM orders" : "SELECT * FROM old_orders";
        st.executeQuery(sql);
        st.executeQuery(open ? "SELECT * FROM lines" : "SELECT * FROM old_lines");
        String update;
        switch (kind) {
            case 1: update = "UPDATE shops SET a = 1"; break;
            default: update = "UPDATE towns SET a = 1";
        }
        st.executeUpdate(update);
        String one = "SELECT * FROM first";
        one = "SELECT * FROM second";
        st.executeQuery(one);
    }
}
"#;
    same!(
        java(src),
        "
        find db_read orders ?
        find db_read old_orders ?
        find db_read lines ?
        find db_read old_lines ?
        find db_write shops ?
        find db_write towns ?
        find db_read second
        "
    );
}

#[test]
fn entity_manager_and_session() {
    let src = r#"
package shop;

import jakarta.persistence.*;
import org.hibernate.Session;

class OrderDao {
    @PersistenceContext private EntityManager em;
    private final List<Order> list = new ArrayList<>();

    void all(Order order) {
        em.createQuery("select o from Order o left join fetch o.lines where o.id = :id", Order.class);
        em.createQuery("delete from Order o where o.id = :id").executeUpdate();
        em.createNativeQuery("select * from orders", Order.class).getResultList();
        em.find(Order.class, 1L);
        em.persist(order);
        em.remove(new Line());
        list.remove(order);
        cb.createQuery(Order.class).from(Customer.class);
        mapper.from(Shop.class);
    }
}
"#;
    same!(
        java(src),
        "
        all db_read -> Order
        all db_write -> Order
        all db_read orders
        all db_read -> Order
        all db_write -> Order
        all db_write -> Line
        all db_read -> Customer
        "
    );
}

#[test]
fn mybatis_mappers() {
    let src = r##"
import org.apache.ibatis.annotations.*;

@Mapper
interface OrderMapper {
    @Select("SELECT * FROM orders WHERE id = #{id}")
    Order one(long id);

    @Insert({"INSERT INTO orders (id)", "VALUES (#{id})"})
    void add(Order o);

    @Select({"<script>", "SELECT * FROM orders o", "<if test='x != null'>JOIN shops s ON s.id = o.shop_id</if>", "</script>"})
    List<Order> some(String x);

    @Delete("DELETE FROM ${table} WHERE id = #{id}")
    void clear(String table);

    @Update("UPDATE orders SET a = 1") int all();
    @SelectProvider(type = X.class, method = "sql") Order provided();
}
"##;
    same!(
        java(src),
        "
        one db_read orders
        add db_write orders
        some db_read orders
        some db_read shops
        all db_write orders
        "
    );
}

#[test]
fn jooq_with_the_table_as_text() {
    let src = r#"
import static org.jooq.impl.DSL.*;
import org.jooq.DSLContext;

class A {
    void a(DSLContext dsl) {
        dsl.select().from(table("orders")).join(table("lines").as("l")).on("x").fetch();
        dsl.insertInto(table("orders"), field("id")).values(1).execute();
        dsl.selectFrom(ORDERS).fetch();
        dsl.fetch("select * from customers");
    }
}
"#;
    same!(
        java(src),
        "
        a db_read orders
        a db_read lines
        a db_write orders
        a db_read customers
        "
    );
}

#[test]
fn exposed_reads_and_writes() {
    let src = r#"
import org.jetbrains.exposed.sql.*

fun all(id: Int) {
    Users.selectAll().where { Users.id eq id }.map { it[Users.name] }
    (Users innerJoin Cities).selectAll()
    Users.leftJoin(Orders).select(Users.id)
    Users.insert { it[name] = "x" }
    Users.deleteWhere { Users.id eq id }
    Users.update({ Users.id eq id }) { it[name] = "y" }
    list.insert(1)
    exec("SELECT * FROM cities") { }
}
"#;
    same!(
        kotlin(src),
        "
        all db_read -> Users
        all db_read -> Users
        all db_read -> Cities
        all db_read -> Users
        all db_read -> Orders
        all db_write -> Users
        all db_write -> Users
        all db_write -> Users
        all db_read cities
        "
    );
}

#[test]
fn texts_that_are_put_together_in_kotlin() {
    let src = r#"
import org.springframework.jdbc.core.JdbcTemplate

private const val TABLE = "orders"

class OrderDao(private val jdbc: JdbcTemplate) {
    fun one(id: Long) = jdbc.queryForObject("SELECT * FROM $TABLE WHERE id = $id", mapper)

    fun some(open: Boolean, name: String) {
        var sql = """
            SELECT * FROM ${TABLE} o
            """.trimIndent()
        if (open) sql += " JOIN lines l ON l.order_id = o.id"
        jdbc.query(sql, mapper)
        jdbc.update("DELETE FROM $name")
        jdbc.query(if (open) "SELECT * FROM shops" else "SELECT * FROM towns", mapper)
        jdbc.update("DELETE FROM \$prices")
    }
}
"#;
    same!(
        kotlin(src),
        "
        one db_read orders
        some db_read orders ?
        some db_read lines ?
        some db_read shops ?
        some db_read towns ?
        "
    );
}

#[test]
fn sql_without_a_database_is_text() {
    for src in [
        r#"class A { void a() { x.execute("DELETE FROM orders"); } }"#,
        r#"
import java.sql.Connection;
class A {
    // c.execute("DELETE FROM orders");
    String a() { return "DELETE FROM orders"; }
}"#,
    ] {
        same!(java(src), NOTHING);
    }
}

// ---------------------------------------------------------------------------
// Neo4j
// ---------------------------------------------------------------------------

#[test]
fn nodes_of_spring_data_neo4j_are_labels() {
    let src = r#"
package shop;

import org.springframework.data.annotation.Version;
import org.springframework.data.neo4j.core.schema.*;
import org.springframework.data.neo4j.core.support.UUIDStringGenerator;
import java.util.*;

@Node
public class Person {
    @Id @GeneratedValue private Long id;
    @Property("full_name") private String name;
    private Integer born;
    private int rank;
    @Version private Long version;
    private static final String KIND = "x";
    private transient String cache;
    @Transient private String shown;
    private Genre genre;
    private Address address;
    private List<String> nicknames;
    private Map<String, Object> extra;
    @DynamicLabels private List<String> labels;
    @CompositeProperty private Map<String, String> settings;

    @Relationship(type = "ACTED_IN", direction = Relationship.Direction.OUTGOING)
    private List<Movie> movies = new ArrayList<>();

    @Relationship("FOLLOWS")
    private Set<Person> follows;

    @Relationship(type = "REVIEWED", direction = Relationship.Direction.INCOMING)
    private Critic critic;

    @Relationship(type = "LIVES_IN")
    private City city;

    @Relationship
    private Movie unnamed;

    private Movie favourite;
    private List<Movie> seen;
}

@Node("Film")
class Movie {
    @Id private String title;

    @Relationship(type = "ACTED_IN", direction = Relationship.Direction.INCOMING)
    private List<Roles> actors;
}

@RelationshipProperties
class Roles {
    @RelationshipId private Long id;
    private List<String> roles;
    @TargetNode private Person person;
}

@Node(labels = {"Critic", "Reviewer"})
class Critic {
    @Id @GeneratedValue(UUIDStringGenerator.class) private String id;
}

@Node(primaryLabel = "Studio", labels = {"Company"})
class Studio { @Id String name; }

enum Genre { DRAMA }
"#;
    same!(
        java_schema(src),
        "
        table :Person of Person -- id is the id Neo4j gives each node (elementId or id), not a property
          full_name String .name
          born Integer
          rank int not null
          version Long
          genre Genre
          address? Address
          nicknames List<String>
        table [:ACTED_IN]
          foreign () start :Person -> :Person()
          foreign () end :Film -> :Film()
        table [:FOLLOWS]
          foreign () start :Person -> :Person()
          foreign () end :Person -> :Person()
        table [:REVIEWED]
          foreign () start :Critic -> :Critic()
          foreign () end :Person -> :Person()
        table [:LIVES_IN] with City
          foreign () start :Person -> :Person()
          foreign? () end :City -> class City()
        unread: the properties settings keeps are named when the program runs
        table :Film of Movie
          title String not null
          primary (title)
        table [:ACTED_IN]
          roles List<String>
          foreign () start :Person -> :Person()
          foreign () end :Film -> :Film()
        mixin Roles
          roles List<String>
          foreign () end :Person -> :Person()
        table :Critic of Critic
          id String not null generated
          primary (id)
        table :Reviewer
          id String not null generated
        table :Studio of Studio
          name String not null
          primary (name)
        table :Company
          name String not null
        "
    );
    same!(
        java(src),
        "
        Person table_model :Person
        Movie table_model :Film
        Critic table_model :Critic
        Studio table_model :Studio
        "
    );
}

#[test]
fn nodes_of_spring_data_neo4j_in_kotlin() {
    let src = r#"
package shop

import org.springframework.data.neo4j.core.schema.GeneratedValue
import org.springframework.data.neo4j.core.schema.Id
import org.springframework.data.neo4j.core.schema.Node
import org.springframework.data.neo4j.core.schema.Property
import org.springframework.data.neo4j.core.schema.Relationship
import org.springframework.data.neo4j.core.schema.Relationship.Direction.INCOMING

@Node("Person")
data class PersonEntity(
    @Id @GeneratedValue val id: String? = null,
    @Property("name") val fullName: String,
    val born: Int,
    val nickname: String?,
    @Relationship(type = "DIRECTED", direction = INCOMING) val directed: List<Movie> = emptyList(),
) {
    @Transient var shown: String = ""
    var note = ""
}
"#;
    same!(
        kotlin_schema(src),
        "
        table :Person of PersonEntity -- id is the id Neo4j gives each node (elementId or id), not a property
          name String .fullName
          born Int not null
          nickname String
          note String
        table [:DIRECTED] with Movie
          foreign? () start :Movie -> class Movie()
          foreign () end :Person -> :Person()
        "
    );
    same!(kotlin(src), "PersonEntity table_model :Person");
}

#[test]
fn classes_of_neo4j_ogm() {
    let src = r#"
package shop;

import org.neo4j.ogm.annotation.*;
import org.neo4j.ogm.id.UuidStrategy;
import java.util.Set;

@NodeEntity(label = "Actor")
public class Actor {
    @Id @GeneratedValue private Long id;
    @Property(name = "full_name") @Index(unique = true) private String name;
    @Index @Required private String city;
    @Relationship(type = "ACTED_IN") private Set<Role> roles;
    @Relationship(type = "KNOWS", direction = Relationship.UNDIRECTED) private Set<Actor> friends;
    @Labels private Set<String> labels;
}

@NodeEntity
class Movie {
    @Id @GeneratedValue(strategy = UuidStrategy.class) private String uuid;
    private String title;
}

@RelationshipEntity(type = "ACTED_IN")
class Role {
    @Id @GeneratedValue private Long id;
    private String part;
    @StartNode private Actor actor;
    @EndNode private Movie movie;
}
"#;
    same!(
        java_schema(src),
        "
        table :Actor of Actor -- id is the id Neo4j gives each node (elementId or id), not a property
          full_name String .name
          city String not null
          unique (full_name)
          index (city)
        table [:KNOWS]
        table :Movie of Movie
          uuid String not null generated
          title String
          primary (uuid)
        table [:ACTED_IN] of Role -- id is the id Neo4j gives each relationship (elementId or id), not a property
          part String
          foreign () start :Actor -> :Actor()
          foreign () end :Movie -> :Movie()
        "
    );
    same!(
        java(src),
        "
        Actor table_model :Actor
        Movie table_model :Movie
        Role table_model [:ACTED_IN]
        "
    );
}

#[test]
fn a_repository_of_neo4j_reads_and_writes_the_label_of_its_class() {
    let src = r#"
package shop;

import org.springframework.data.neo4j.repository.Neo4jRepository;
import org.springframework.data.neo4j.repository.query.Query;
import org.springframework.data.repository.query.Param;

public interface PersonRepository extends Neo4jRepository<Person, Long> {
    List<Person> findByName(String name);
    void deleteByBorn(int born);

    @Query("MATCH (p:Person)-[:ACTED_IN]->(m:Movie {title: $title}) RETURN p")
    List<Person> actorsOf(@Param("title") String title);

    @Query("MATCH (p:Person {name: $name}) DETACH DELETE p")
    void forget(String name);

    @Query("MATCH (n:#{literal(#label)}) RETURN n")
    List<Person> byLabel(String label);

    @Query(Queries.BIG)
    List<Person> big();
}
"#;
    same!(
        java(src),
        "
        PersonRepository db_read -> Person
        PersonRepository db_write -> Person
        findByName db_read -> Person
        deleteByBorn db_write -> Person
        actorsOf db_read sure_if_described :Person
        actorsOf db_read sure_if_described [:ACTED_IN]
        actorsOf db_read sure_if_described :Movie
        forget db_write sure_if_described :Person
        byLabel db_read -> Person ?
        big db_read -> Person ?
        "
    );
    // Spring Data's own interfaces, in a file that names Neo4j's query.
    let src = r#"
import org.springframework.data.repository.reactive.ReactiveCrudRepository
import org.springframework.data.neo4j.repository.query.Query

interface Movies : ReactiveCrudRepository<Movie, String> {
    @Query("MATCH (m:Movie) WHERE m.title CONTAINS \$part RETURN m")
    fun search(part: String): Flux<Movie>
}
"#;
    same!(
        kotlin(src),
        "
        Movies db_read -> Movie
        Movies db_write -> Movie
        search db_read sure_if_described :Movie
        "
    );
}

#[test]
fn repositories_of_other_stores_and_jpa_stay_as_they_are() {
    // MongoDB and Redis keep no tables.
    for src in [
        r#"
import org.springframework.data.mongodb.repository.MongoRepository;
import org.springframework.data.mongodb.repository.Query;
interface A extends MongoRepository<Order, String> { @Query("{ 'name': ?0 }") Order findByName(String name); }"#,
        r#"
import org.springframework.data.repository.CrudRepository;
import org.springframework.data.redis.core.RedisHash;
interface A extends CrudRepository<Order, String> { Order findByName(String name); }"#,
    ] {
        same!(java(src), NOTHING);
    }
    // SQL of JPA is still SQL.
    let src = r#"
import org.springframework.data.jpa.repository.*;
interface Orders extends JpaRepository<Order, Long> {
    @Query(value = "SELECT * FROM orders WHERE state = 'x'", nativeQuery = true) List<Order> open();
    @Query("MATCH (o:Order) RETURN o") List<Order> odd();
}
"#;
    same!(
        java(src),
        "
        Orders db_read -> Order
        Orders db_write -> Order
        open db_read orders
        "
    );
}

#[test]
fn cypher_given_to_the_driver() {
    let src = r#"
package shop;

import org.neo4j.driver.*;
import java.util.Map;

public class People {
    private static final String FRIENDS = "MATCH (:Person {name: $name})-[:KNOWS]->(f:Person) RETURN f";
    private final Driver driver;

    People(Driver driver) { this.driver = driver; }

    void add(String name) {
        try (Session session = driver.session()) {
            session.run("CREATE (p:Person {name: $name})", Map.of("name", name));
        }
    }

    List<Record> friends(String name) {
        try (var session = driver.session()) {
            return session.executeRead(tx -> tx.run(FRIENDS, Map.of("name", name)).list());
        }
    }

    void follow(String a, String b) {
        try (var session = driver.session()) {
            session.executeWrite(tx -> {
                tx.run(new Query("MATCH (a:Person {name: $a}), (b:Person {name: $b}) MERGE (a)-[:FOLLOWS]->(b)"));
                return null;
            });
        }
    }

    long count() {
        return driver.executableQuery("MATCH (m:Movie) RETURN count(m) AS n").execute().records().size();
    }

    void byLabel(String label) {
        driver.session().run("MATCH (n:" + label + ") RETURN n");
        driver.session().run("MATCH (n:Person) WHERE n.name = '" + label + "' RETURN n");
    }

    void notCypher() {
        String text = "Match the people";
        new Thread(() -> {}).run();
        log.info("MATCH (n:Person) RETURN n");
    }
}
"#;
    same!(
        java(src),
        "
        add db_write sure_if_described :Person
        friends db_read sure_if_described :Person
        friends db_read sure_if_described [:KNOWS]
        follow db_read sure_if_described :Person
        follow db_write sure_if_described [:FOLLOWS]
        count db_read sure_if_described :Movie
        byLabel db_read sure_if_described :Person
        "
    );
    let src = r#"
package shop

import org.neo4j.driver.Driver
import org.neo4j.driver.Query

private const val ALL = "MATCH (m:Movie) RETURN m"

class Movies(private val driver: Driver) {
    fun all() = driver.session().use { it.run(ALL).list() }
    fun add(title: String) = driver.session().use { s ->
        s.executeWrite { tx -> tx.run(Query("CREATE (:Movie {title: \$title})")).consume() }
    }
}
"#;
    same!(
        kotlin(src),
        "
        all db_read sure_if_described :Movie
        add db_write sure_if_described :Movie
        "
    );
}

#[test]
fn neo4j_client_template_and_ogm_session() {
    let src = r#"
package shop;

import org.springframework.data.neo4j.core.Neo4jClient;
import org.springframework.data.neo4j.core.Neo4jTemplate;
import org.neo4j.ogm.session.Session;

class Store {
    private final Neo4jClient client;
    private final Neo4jTemplate template;
    private final Session session;

    Collection<String> names() {
        return client.query("MATCH (p:Person) RETURN p.name").fetchAs(String.class).all();
    }
    List<Person> all() { return template.findAll(Person.class); }
    Person one(Long id) { return template.findById(id, Person.class).orElseThrow(); }
    void keep(Person person) { template.save(person); }
    void drop(Long id) { template.deleteById(id, Movie.class); }
    List<Person> query() { return template.findAll("MATCH (p:Person)-[:ACTED_IN]->(:Movie) RETURN p", Person.class); }
    Actor load(Long id) { return session.load(Actor.class, id); }
    void store(Actor actor) { session.save(actor); }
    Iterable<Actor> cypher() { return session.query(Actor.class, "MATCH (a:Actor) RETURN a", Map.of()); }
}
"#;
    same!(
        java(src),
        "
        names db_read sure_if_described :Person
        all db_read -> Person
        one db_read -> Person
        keep db_write -> Person
        drop db_write -> Movie
        query db_read sure_if_described :Person
        query db_read sure_if_described [:ACTED_IN]
        query db_read sure_if_described :Movie
        load db_read -> Actor
        store db_write -> Actor
        cypher db_read sure_if_described :Actor
        "
    );
}

#[test]
fn sql_and_cypher_in_one_file_stay_apart() {
    let src = r#"
import org.springframework.jdbc.core.JdbcTemplate;
import org.neo4j.driver.Session;

class Both {
    void copy(JdbcTemplate jdbc, Session session) {
        jdbc.query("SELECT name FROM people", rows);
        session.run("MERGE (p:Person {name: $name})");
    }
}
"#;
    same!(
        java(src),
        "
        copy db_read people
        copy db_write sure_if_described :Person
        "
    );
    // Without a library of Neo4j a text is not given to a database.
    let src = r#"class A { void a() { x.run("MATCH (p:Person) RETURN p"); } }"#;
    same!(java(src), NOTHING);
}

#[test]
fn vectors_of_hibernate() {
    let src = r#"
package shop;

import jakarta.persistence.*;
import org.hibernate.annotations.Array;
import org.hibernate.annotations.JdbcTypeCode;
import org.hibernate.type.SqlTypes;

@Entity
@Table(name = "documents")
public class Document {
    @Id private Long id;

    @JdbcTypeCode(SqlTypes.VECTOR)
    @Array(length = 1536)
    private float[] embedding;

    @JdbcTypeCode(org.hibernate.type.SqlTypes.VECTOR_FLOAT32)
    private float[] other;

    @JdbcTypeCode(SqlTypes.VECTOR)
    @Array(length = 3_072)
    private float[] large;

    @Column(columnDefinition = "vector(3)")
    @JdbcTypeCode(SqlTypes.VECTOR)
    @Array(length = 1536)
    private float[] written;

    @JdbcTypeCode(SqlTypes.JSON)
    private Map<String, Object> data;

    @JdbcTypeCode(SqlTypes.VECTOR_FLOAT16)
    @Array(length = 8)
    private float[] half;
}
"#;
    same!(
        java_schema(src),
        "
        table documents of Document
          id? Long not null
          embedding? vector(1536)
          other? vector
          large? vector(3072)
          written? vector(3)
          data? Map<String, Object>
          half? float[]
          primary (id)
        "
    );
    let src = r#"
import jakarta.persistence.*
import org.hibernate.annotations.Array
import org.hibernate.annotations.JdbcTypeCode
import org.hibernate.type.SqlTypes.VECTOR

@Entity
class Item(
    @Id val id: Long,
    @JdbcTypeCode(VECTOR) @Array(length = 3) val embedding: FloatArray,
)
"#;
    same!(
        kotlin_schema(src),
        "
        table item? of Item
          id? Long not null
          embedding? vector(3)
          primary (id)
        "
    );
}

#[test]
fn ids_neo4j_gives_and_ids_the_program_gives() {
    // Neo4j gives a number or a text; a `UUID` comes from a generator of Spring
    // Data, so it is a property.
    let src = r#"
import org.springframework.data.neo4j.core.schema.*;
import java.util.UUID;

@Node class Person { @Id @GeneratedValue private UUID id; private String name; }
@Node class Movie { @Id @GeneratedValue(generatorClass = GeneratedValue.InternalIdGenerator.class) private Long id; }
@Node class Item { @Id @GeneratedValue private String id; }
"#;
    same!(
        java_schema(src),
        "
        table :Person of Person
          id UUID not null generated
          name String
          primary (id)
        table :Movie of Movie -- id is the id Neo4j gives each node (elementId or id), not a property
        table :Item of Item -- id is the id Neo4j gives each node (elementId or id), not a property
        "
    );
    // OGM takes a field `Long id` for it, and `@GraphId` of its version 2.
    let src = r#"
import org.neo4j.ogm.annotation.*;

@NodeEntity class Person { Long id; String name; }
@NodeEntity class Old { @GraphId Long graphId; String name; }
@NodeEntity class Coded { @Id String code; Long id; }
@NodeEntity class Own { @Id @GeneratedValue Long key; Long id; }
"#;
    same!(
        java_schema(src),
        "
        table :Person of Person -- id is the id Neo4j gives each node (elementId or id), not a property
          name String
        table :Old of Old -- graphId is the id Neo4j gives each node (elementId or id), not a property
          name String
        table :Coded of Coded -- id is the id Neo4j gives each node (elementId or id), not a property
          code String not null
          primary (code)
        table :Own of Own -- key is the id Neo4j gives each node (elementId or id), not a property
          id Long
        "
    );
}

#[test]
fn records_arrays_and_odd_classes_of_neo4j() {
    let src = r#"
import org.springframework.data.neo4j.core.schema.*;
import com.example.graph.Node;

@org.springframework.data.neo4j.core.schema.Node("Person")
public record Person(@Id String name, Integer born, @Relationship(type = "ACTED_IN") List<Movie> movies) {}

@org.springframework.data.neo4j.core.schema.Node
record Movie(@Id String title, @Relationship(type = "SEQUEL_OF") Movie[] sequels) {}

@Node class Plain { String x; @Relationship(type = "R") List<Movie> movies; }
class Dto { String name; }
"#;
    same!(
        java_schema(src),
        "
        table :Person of Person
          name String not null
          born Integer
          primary (name)
        table [:ACTED_IN]
          foreign () start :Person -> :Person()
          foreign () end :Movie -> :Movie()
        table :Movie of Movie
          title String not null
          primary (title)
        table [:SEQUEL_OF]
          foreign () start :Movie -> :Movie()
          foreign () end :Movie -> :Movie()
        "
    );
    // What is not written out gives nothing, and nothing breaks.
    let src = r#"
import org.springframework.data.neo4j.core.schema.*;

@Node("") class A { @Relationship(type = "") List<B> b; @Relationship(type = Types.Y) List<B> c; }
@Node() class B { @Id @GeneratedValue() Long id; @Relationship(type = "S") Map<String, List<B>> m; }
@Node(labels = {}) class C { }
"#;
    same!(
        java_schema(src),
        "
        unread: the label of A is not written out
        table :B of B -- id is the id Neo4j gives each node (elementId or id), not a property
        table :C of C
        "
    );
    let src = r#"
import org.springframework.data.neo4j.core.schema.*

@Node(labels = ["Person", "Actor"])
class Person(@Id val name: String)

@Node(primaryLabel = "Movie")
class Film(@Id val title: String)
"#;
    same!(
        kotlin_schema(src),
        "
        table :Person of Person
          name String not null
          primary (name)
        table :Actor
          name String not null
        table :Movie of Film
          title String not null
          primary (title)
        "
    );
}

#[test]
fn queries_of_neo4j_repositories_as_people_write_them() {
    let src = r#"
import org.springframework.data.neo4j.repository.*;
import org.springframework.data.neo4j.repository.query.*;

interface Movies extends Neo4jRepository<Movie, String> {
    @Query(value = "MATCH (m:Movie) RETURN m", countQuery = "MATCH (m:Movie) RETURN count(m)")
    Page<Movie> page(Pageable p);

    @Query("""
        MATCH (m:Movie)<-[:ACTED_IN]-(p:Person)
        RETURN m
        """)
    List<Movie> withActors();

    @Query("MATCH (m:Movie) " + "WHERE m.title = $title " + "SET m.seen = true")
    void see(String title);

    @Query("Find all movies")
    List<Movie> english();

    @Query(countQuery = "MATCH (m:Movie) RETURN count(m)")
    Page<Movie> findByTitle(String title, Pageable p);
}
"#;
    same!(
        java(src),
        "
        Movies db_read -> Movie
        Movies db_write -> Movie
        page db_read sure_if_described :Movie
        withActors db_read sure_if_described :Movie
        withActors db_read sure_if_described [:ACTED_IN]
        withActors db_read sure_if_described :Person
        see db_write sure_if_described :Movie
        english db_read -> Movie ?
        findByTitle db_read -> Movie
        "
    );
    // Kotlin writes the `$` of a parameter as `\$` or `${'$'}`.
    let src = r#"
import org.springframework.data.neo4j.repository.Neo4jRepository
import org.springframework.data.neo4j.repository.query.Query

interface Movies : Neo4jRepository<Movie, String> {
    @Query("MATCH (m:Movie) WHERE m.title = ${'$'}title RETURN m")
    fun byTitle(title: String): Movie?

    @Query("""MATCH (m:Movie {title: ${'$'}title})<-[:REVIEWED]-(u:User) RETURN u""")
    fun reviewers(title: String): List<User>
}
"#;
    same!(
        kotlin(src),
        "
        Movies db_read -> Movie
        Movies db_write -> Movie
        byTitle db_read sure_if_described :Movie
        reviewers db_read sure_if_described :Movie
        reviewers db_read sure_if_described [:REVIEWED]
        reviewers db_read sure_if_described :User
        "
    );
}

#[test]
fn cypher_of_the_driver_as_people_write_it() {
    let src = r#"
package shop;

import org.neo4j.driver.*;
import org.neo4j.driver.async.*;
import org.neo4j.driver.reactive.ReactiveSession;

class People {
    Driver driver;

    void block() {
        try (var s = driver.session()) {
            s.run("""
                MATCH (p:Person)-[:KNOWS]->(f:Person)
                RETURN f
                """);
        }
    }

    void async() {
        AsyncSession s = driver.session(AsyncSession.class);
        s.runAsync("CREATE (p:Person {name: $name})", Map.of("name", "x"));
        s.executeWriteAsync(tx -> tx.runAsync("MATCH (m:Movie) DETACH DELETE m"));
    }

    void old() {
        try (Session s = driver.session()) {
            s.writeTransaction(tx -> tx.run("MERGE (u:User {id: $id})"));
            s.readTransaction(tx -> tx.run("MATCH (u:Account) RETURN u").list());
        }
    }

    void reactive(ReactiveSession rs) { rs.run("MATCH (d:Document) RETURN d"); }

    void notCypher(String label) {
        driver.session().run("Match the people with their friends");
        driver.session().run("SELECT * FROM people");
        driver.session().run(String.format("MATCH (p:%s) RETURN p", label));
        driver.session().run("MATCH (p:%s) RETURN p".formatted(label));
        log.info("MATCH (p:Person) RETURN p");
        cache.put("MATCH (p:Person) RETURN p", 1);
        String kept = "MATCH (p:Item) RETURN p";
    }
}
"#;
    same!(
        java(src),
        "
        block db_read sure_if_described :Person
        block db_read sure_if_described [:KNOWS]
        async db_write sure_if_described :Person
        async db_write sure_if_described :Movie
        old db_write sure_if_described :User
        old db_read sure_if_described :Account
        reactive db_read sure_if_described :Document
        "
    );
}

#[test]
fn templates_of_neo4j_imported_with_a_wildcard() {
    // `session.save(actor)` is no call of a repository named `Session`.
    let src = r#"
package shop;

import org.neo4j.ogm.session.*;
import org.springframework.data.neo4j.core.*;

class Store {
    private Session session;
    private Neo4jTemplate template;

    void store(Actor actor) { session.save(actor); }
    Iterable<Actor> all() { return session.loadAll(Actor.class); }
    void keep(Person p) { template.save(p); }
    long n() { return template.count("MATCH (p:Person) RETURN count(p)"); }
    List<Person> fluent() {
        return template.find(Person.class).matching("MATCH (p:Person)-[:LIKES]->(:Movie) RETURN p").all();
    }
}
"#;
    same!(
        java(src),
        "
        store db_write -> Actor
        all db_read -> Actor
        keep db_write -> Person
        n db_read sure_if_described :Person
        fluent db_read -> Person
        fluent db_read sure_if_described :Person
        fluent db_read sure_if_described [:LIKES]
        fluent db_read sure_if_described :Movie
        "
    );
    let src = r#"
import org.springframework.data.neo4j.core.Neo4jTemplate
import org.springframework.data.neo4j.core.Neo4jClient

class Store(private val template: Neo4jTemplate, private val client: Neo4jClient) {
    fun all() = template.findAll(Person::class.java)
    fun keep(p: Person) = template.save(p)
    fun names() = client.query("MATCH (p:Person) RETURN p.name").fetchAs(String::class.java).all()
}
"#;
    same!(
        kotlin(src),
        "
        all db_read -> Person
        keep db_write -> Person
        names db_read sure_if_described :Person
        "
    );
}

// ---------------------------------------------------------------------------
// Files nobody writes
// ---------------------------------------------------------------------------

/// Runs with the small stack of a worker thread.
fn on_a_small_stack(run: fn()) {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

const JAVA_HEAD: &str = r#"
import java.sql.Connection;
import org.springframework.web.bind.annotation.*;
import org.springframework.web.client.RestTemplate;
import org.springframework.web.reactive.function.server.*;
"#;

#[test]
fn broken_files_do_not_fail() {
    let whole = r#"
import jakarta.persistence.*;
import org.springframework.web.bind.annotation.*;
@RestController @RequestMapping("/a") class A { @GetMapping(value = {"/x", "/y"}) String a() { return x.query("select 1 from t"); } }
@Entity @Table(name = "t", indexes = @Index(columnList = "a")) class T { @Id @Column(name = "é") Long id; @ManyToOne Ü u; }
"#;
    for (end, _) in whole.char_indices() {
        java(&whole[..end]);
        java(&whole[end..]);
        kotlin(&whole[..end]);
        kotlin(&whole[end..]);
    }
}

#[test]
fn deep_and_long_files_end() {
    on_a_small_stack(|| {
        let deep = 3_000;
        let nested = format!(
            "{JAVA_HEAD}class A {{ void a() {{ b.execute({}\"select * from t\"{}); }} }}",
            "(".repeat(deep),
            ")".repeat(deep)
        );
        java(&nested);
        let sum = format!(
            "{JAVA_HEAD}class A {{ void a() {{ b.execute(\"select * from t\"{}); }} }}",
            " + \"x\"".repeat(deep)
        );
        assert_eq!(java(&sum).len(), 1);
        let chain = format!(
            "{JAVA_HEAD}class A {{ void a() {{ b.x(){}; }} }}",
            "\n.execute(\"delete from t\")".repeat(deep)
        );
        assert_eq!(java(&chain).len(), deep);
        let classes = format!("{JAVA_HEAD}{}{}", "class A { ".repeat(500), "}".repeat(500));
        java(&classes);
    });
}

#[test]
fn deep_blocks_in_kotlin_end() {
    on_a_small_stack(|| {
        let head = "import io.ktor.server.routing.*\nfun main() { routing {\n";
        let deep = 300;
        let nested = format!(
            "{head}{}get(\"/x\") {{ }}{} }} }}",
            "route(\"/a\") { ".repeat(deep),
            "}".repeat(deep)
        );
        kotlin(&nested);
        let many = format!("{head}{} }} }}", "get(\"/x\") { }\n".repeat(deep));
        assert_eq!(kotlin(&many).len(), deep);
    });
}
