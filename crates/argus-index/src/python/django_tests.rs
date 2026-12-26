//! The routes of Django and what a view answers. Every project here is invented.

use super::tests::parse;
use argus_core::{fact, FactSite, ParsedFile};

/// The router that is told for the lines of a fact.
fn router_of<'p>(parsed: &'p ParsedFile, f: &FactSite) -> Vec<&'p str> {
    let routers = parsed.facts.iter().filter(|r| r.kind == fact::API_ROUTER);
    let of_line = routers.filter(|r| (r.line, r.end_line) == (f.line, f.end_line));
    let told = of_line.inspect(|r| assert!(!r.literal, "it serves nothing by itself"));
    told.map(|r| r.key.as_str()).collect()
}

/// The routes and mounts of a file in the order of its lines: `/orders views.orders`,
/// `/books set BookViewSet`, `/users GET list of UserViewSet`, `mount /api shop.urls`.
/// `on router` is said of those that are not in `urlpatterns`, and `?` stands in front of
/// a path that is a guess.
fn routes(source: &str) -> Vec<String> {
    let parsed = parse("shop/urls.py", source);
    let kinds = [fact::API_EXPOSE, fact::API_MOUNT];
    let mut found: Vec<&FactSite> = parsed
        .facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .collect();
    found.sort_by_key(|f| f.line);
    let shown = found.iter().map(|f| {
        assert_eq!(f.symbol_id, parsed.symbols[0].id, "the file says it");
        let what = match f.kind.as_str() {
            fact::API_MOUNT if f.detail == fact::URL_PATTERNS => format!("mount {} name {}", f.key, f.target),
            fact::API_MOUNT => format!("mount {} {}", f.key, f.target),
            _ if f.detail == fact::OF_VIEW => format!("{} {}", f.key, f.target),
            _ if f.detail == fact::OF_VIEW_SET => format!("{} set {}", f.key, f.target),
            _ => {
                let way = f.detail.strip_prefix(fact::OF_ACTION).expect("an action");
                format!("{} {way} of {}", f.key, f.target)
            }
        };
        let on = match router_of(&parsed, f)[..] {
            [fact::URL_PATTERNS] => String::new(),
            [other] => format!(" on {other}"),
            _ => " on nothing".to_string(),
        };
        let guess = if f.literal { "" } else { "?" };
        format!("{guess}{}{on}", what.trim())
    });
    shown.collect()
}

/// What the functions and classes of a file answer: `orders GET /`.
fn answers(source: &str) -> Vec<String> {
    let parsed = parse("shop/views.py", source);
    let said = parsed.facts.iter().filter(|f| f.kind == fact::API_ANSWERS);
    let shown = said.map(|f| {
        let symbol = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let guess = if f.literal { "" } else { "?" };
        format!("{guess}{} {} {}", symbol.name, f.detail, f.key)
    });
    shown.collect()
}

#[test]
fn a_list_of_routes_names_its_views() {
    let found = routes(
        r#"
from django.contrib import admin
from django.urls import include, path, re_path
from shop import views
from shop.views import OrderList, health

def about(request):
    return None

urlpatterns = [
    path("admin/", admin.site.urls),
    path("", views.home, name="home"),
    path("about/", about),
    path("orders/", OrderList.as_view(), name="orders"),
    path("orders/<int:pk>/", views.OrderDetail.as_view(template_name="order.html")),
    re_path(r"^export/(?P<year>[0-9]{4})/$", views.export),
    path(route="health/", view=health),
    path("files/<path:name>", views.file),
    path("api/", include("shop.api.urls")),
    path("old/", include(("shop.old_urls", "old"), namespace="old")),
]
"#,
    );
    let wanted = [
        "/ views.home",
        "/about/ about",
        "/orders/ OrderList",
        "/orders/{pk}/ views.OrderDetail",
        "/export/{year}/ views.export",
        "/health/ health",
        "/files/[...name] views.file",
        "mount /api shop.api.urls:urlpatterns",
        "mount /old shop.old_urls:urlpatterns",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_list_can_be_made_of_others() {
    let found = routes(
        r#"
from django.conf import settings
from django.conf.urls.static import static
from django.urls import include, path
from shop import orders, views
from shop.books.urls import book_patterns

item_patterns = [path("edit/", views.edit), path("delete/", views.delete)]
urlpatterns = [
    path("orders/<int:pk>/", include(item_patterns)),
    path("carts/<int:pk>/", include((item_patterns, "carts"))),
    path("books/", include(book_patterns)),
    path("sales/", include(orders.urls)),
    path("inline/", include([path("a/", views.a)])),
    *item_patterns,
] + static(settings.MEDIA_URL)
if settings.DEBUG:
    urlpatterns += [path("debug/", views.debug)]
urlpatterns.append(path("late/", views.late))
unused = [path("unused/", views.unused)]
"#,
    );
    let wanted = [
        "/orders/{pk}/edit/ views.edit",
        "/carts/{pk}/edit/ views.edit",
        "/edit/ views.edit",
        "/orders/{pk}/delete/ views.delete",
        "/carts/{pk}/delete/ views.delete",
        "/delete/ views.delete",
        "mount /books name book_patterns",
        "mount /sales name orders.urls",
        "/inline/a/ views.a",
        "/debug/ views.debug",
        "/late/ views.late",
        "/unused/ views.unused on unused",
    ];
    assert_eq!(sorted(found), sorted(wanted.map(str::to_string).to_vec()));
}

fn sorted(mut all: Vec<String>) -> Vec<String> {
    all.sort();
    all
}

#[test]
fn a_router_of_the_rest_framework_registers_view_sets() {
    let found = routes(
        r#"
from django.urls import include, path
from rest_framework import routers
from rest_framework.routers import DefaultRouter
from shop import views
from shop.api import router as shared_router
from shop.orders.api import orders_router

router = DefaultRouter()
router.register(r"books", views.BookViewSet)
router.register("authors/(?P<author>[^/.]+)/books", views.AuthorBookViewSet, basename="author-books")
own = routers.SimpleRouter(trailing_slash=False)
own.register(prefix="tags", viewset=views.TagViewSet)
router.registry.extend(own.registry)
shared_router.register("carts", views.CartViewSet)
urlpatterns = [
    path("api/", include(router.urls)),
    path("orders/", include(orders_router.urls)),
    path("users/", views.UserViewSet.as_view({"get": "list", "post": "create"})),
]
"#,
    );
    let wanted = [
        "/api/books set views.BookViewSet",
        "/api/authors/{author}/books set views.AuthorBookViewSet",
        "/api/tags set views.TagViewSet",
        "?/carts set views.CartViewSet on shared_router",
        "mount /orders name orders_router",
        "/users/ GET list of views.UserViewSet",
        "/users/ POST create of views.UserViewSet",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_router_inside_of_another_one_has_its_path_in_front() {
    let found = routes(
        r#"
from django.urls import include, path
from rest_framework.routers import DefaultRouter
from rest_framework_nested import routers
from shop import tools, views
from shop.api import router as shared_router

router = DefaultRouter()
router.register("books", views.BookViewSet)
pages = routers.NestedSimpleRouter(router, r"books", lookup="book")
pages.register(r"pages", views.PageViewSet)
notes = routers.NestedDefaultRouter(parent_router=pages, parent_prefix="pages", lookup="page")
notes.register("notes", views.NoteViewSet)
prices = routers.NestedSimpleRouter(router, tools.PREFIX, lookup="book")
prices.register("prices", views.PriceViewSet)
others = routers.NestedSimpleRouter(shared_router, "carts", lookup="cart")
others.register("items", views.ItemViewSet)
urlpatterns = [
    path("api/", include(router.urls)),
    path("api/", include(pages.urls)),
    path("api/", include(notes.urls + prices.urls + others.urls)),
]
"#,
    );
    let wanted = [
        "/api/books set views.BookViewSet",
        "/api/books/{pk}/pages set views.PageViewSet",
        "/api/books/{pk}/pages/{pk}/notes set views.NoteViewSet",
        "?/api/${}/{pk}/prices set views.PriceViewSet",
        // The router of another file can stand in one as well.
        "?/api/carts/{pk}/items set views.ItemViewSet",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_file_can_have_nothing_but_a_router() {
    let source = r#"
from django.conf import settings
from rest_framework.routers import DefaultRouter, SimpleRouter
from shop.views import BookViewSet

router = DefaultRouter() if settings.DEBUG else SimpleRouter()
router.register("books", BookViewSet)
"#;
    assert_eq!(routes(source), ["/books set BookViewSet on router"]);
    let of_file = format!("{source}urlpatterns = router.urls\n");
    assert_eq!(routes(&of_file), ["/books set BookViewSet"]);
    // Other things have a `register` too.
    let other = "from django.contrib import admin\nfrom shop.models import Book\nadmin.site.register(Book)\n";
    assert_eq!(routes(other), Vec::<String>::new());
}

#[test]
fn a_view_is_found_in_what_is_put_around_it() {
    let found = routes(
        r#"
from django.contrib.auth.decorators import login_required, permission_required
from django.urls import path
from django.views.decorators.cache import cache_page
from shop import views
from shop.tools import measured

order_list = login_required(views.OrderList.as_view())
urlpatterns = [
    path("orders/", order_list),
    path("cached/", cache_page(60 * 15)(views.cached)),
    path("allowed/", permission_required("shop.add")(views.Allowed.as_view())),
    path("measured/", measured(views.measured)),
    path("feed/", views.OrderFeed()),
    path("nothing/", lambda request: None),
    path("chat/", views.Chat.as_asgi()),
]
"#,
    );
    let wanted = [
        "/orders/ views.OrderList",
        "/cached/ views.cached",
        "/allowed/ views.Allowed",
        // What is not of Django can do what it likes.
        "?/measured/ views.measured",
        "/feed/ views.OrderFeed",
        "/nothing/",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_path_that_is_not_wholly_written_is_a_guess() {
    let found = routes(
        r#"
from django.conf.urls import url
from django.conf.urls.i18n import i18n_patterns
from django.urls import include, path
from django.utils.translation import gettext_lazy as _
from shop import settings, views

PREFIX = "v1/"
urlpatterns = [
    path(PREFIX + "orders/", views.orders),
    path(f"{settings.ROOT}/books/", views.books),
    path(settings.ADMIN, views.admin),
    path(settings.API, include("shop.api")),
    path(_("about/"), views.about),
    url(r"^(?:old|new)/$", views.either),
    url(r"^items/\d+/$", views.item),
] + i18n_patterns(path("terms/", views.terms))
urlpatterns += [path("a/", views.a)] if settings.A else [path("b/", views.b)]
"#,
    );
    let wanted = [
        "?/v1/orders/ views.orders",
        "?/${settings.ROOT}/books/ views.books",
        "?mount /${} shop.api:urlpatterns",
        "?/about/ views.about",
        "?/${}/ views.either",
        "?/items/${}/ views.item",
        "?/terms/ views.terms",
        "?/a/ views.a",
        "?/b/ views.b",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_view_is_named_by_its_route_and_not_by_the_file_too() {
    let source = r#"
from django.urls import path
from rest_framework.routers import DefaultRouter
from shop import tools, views

router = DefaultRouter()
router.register("books", views.BookViewSet)
urlpatterns = [
    path("a/", views.a),
    path(
        "b/",
        views.B.as_view(),
    ),
    # The route is a guess, the name of the view is none.
    path(tools.PREFIX, views.c),
    path("d/", tools.wrapped(views.d)),
]
again = views.B.as_view()
handler404 = views.lost
"#;
    let parsed = parse("shop/urls.py", source);
    let named = parsed.facts.iter().filter(|f| f.kind == fact::REFERENCE);
    let named: Vec<&str> = named.map(|f| f.key.as_str()).collect();
    assert_eq!(named, ["tools.PREFIX", "views.c", "views.d", "views.lost"]);
    let made = parsed.calls.iter().filter(|c| c.name == "as_view");
    let made: Vec<(&str, i64)> = made.map(|c| (c.receiver.as_str(), c.line)).collect();
    assert_eq!(made, [("views.B", 18)]);
}

#[test]
fn the_settings_say_where_the_routes_begin() {
    let source = "DEBUG = True\nROOT_URLCONF = \"config.urls\"\n";
    assert_eq!(routes(source), ["mount  config.urls:urlpatterns on nothing"]);
    // Only a setting is one, and only of Django are the lists.
    let other = "def f():\n    ROOT_URLCONF = \"config.urls\"\n\n\nurlpatterns = [path(\"a/\", f)]\n";
    assert_eq!(routes(other), Vec::<String>::new());
}

#[test]
fn lists_that_name_each_other_come_to_an_end() {
    let found = routes(
        r#"
from django.urls import include, path
from shop import views

a = [path("a/", views.a), path("b/", include("b"))]
b = [path("b/", views.b)]
b += a
a += b
urlpatterns = a
"#,
    );
    assert_eq!(found, ["/a/ views.a", "mount /b b:urlpatterns", "/b/ views.b"]);
    // Each list has the one before it ten times.
    let mut source = String::from("from django.urls import path\nl0 = [path(\"a/\", view)]\n");
    for i in 1..10 {
        let before = vec![format!("l{}", i - 1); 10];
        source.push_str(&format!("l{i} = {}\n", before.join(" + ")));
    }
    source.push_str("urlpatterns = l9\n");
    assert!((1..20_000).contains(&parse("shop/urls.py", &source).facts.len()));
}

#[test]
fn deep_lists_do_not_overflow_the_stack() {
    let deep = 3_000;
    let around = |before: &str, inside: &str, behind: &str| {
        let (before, behind) = (before.repeat(deep), behind.repeat(deep));
        format!("{before}{inside}{behind}")
    };
    let route = "path(\"a/\", views.a)";
    let below = (0..900).map(|level| format!("{}if DEBUG:\n", " ".repeat(level)));
    let sources = [
        format!("urlpatterns = []{}", format!(" + [{route}]").repeat(800)),
        format!("urlpatterns = {}", around("[*", "[]", "]")),
        format!("urlpatterns = {}", around("(", "[]", ")")),
        format!("urlpatterns = {}", around("[] if DEBUG else ", "[]", "")),
        format!("urlpatterns = {}", around("format_suffix_patterns(", "[]", ")")),
        format!(
            "urlpatterns = [path(\"a/\", include({}))]",
            around("(", "\"a.urls\"", ",)")
        ),
        format!(
            "urlpatterns = [path(\"a/\", {})]",
            around("login_required(", "views.a", ")")
        ),
        format!("router = {}", around("(", "DefaultRouter()", ")")),
        format!("{}{}urlpatterns = []", below.collect::<String>(), " ".repeat(900)),
    ];
    for source in sources {
        let front = "from django.urls import include, path\nfrom rest_framework.routers import DefaultRouter\n";
        parse("shop/urls.py", &format!("{front}{source}\n"));
    }
}

#[test]
fn a_view_says_what_it_answers() {
    let found = answers(
        r#"
from django.views import View
from django.views.decorators.http import require_GET, require_http_methods, require_POST
from rest_framework import viewsets
from rest_framework.decorators import action, api_view

@require_GET
def show(request): ...

@require_POST
def save(request): ...

@require_http_methods(["GET", "HEAD", "POST"])
def edit(request): ...

@api_view(["get", "post"])
def orders(request): ...

@api_view()
def health(request): ...

@api_view(METHODS)
def unknown(request): ...

def plain(request): ...

class Orders(View):
    http_method_names = ["get", "options"]

class OrderViewSet(viewsets.ModelViewSet):
    @action(detail=True, methods=["post", "delete"])
    def close(self, request, pk=None): ...

    @action(detail=False, url_path="by-year/(?P<year>[0-9]+)")
    def by_year(self, request, year): ...

    @action(detail=False, url_path=PATH)
    def late(self, request): ...
"#,
    );
    let wanted = [
        "show GET /",
        "save POST /",
        "edit GET /",
        "edit POST /",
        "orders GET /",
        "orders POST /",
        "health GET /",
        "?unknown ANY /",
        "Orders GET /",
        "close POST /{pk}/close",
        "close DELETE /{pk}/close",
        "by_year GET /by-year/{year}",
        "?late GET /late",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn only_a_decorator_of_django_says_it() {
    let source = r#"
from shop.tools import action, require_POST

@action(detail=True)
def close(request): ...

@require_POST
def save(request): ...
"#;
    assert_eq!(answers(source), Vec::<String>::new());
}
