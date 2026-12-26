//! Python as projects write it, from the source to the edges: packages that hand names on.

use argus_core::{EdgeType, ParsedFile, ResolveInput, Resolved};
use std::collections::HashMap;

struct Graph {
    res: Resolved,
    names: HashMap<String, String>,
}

/// Parses and resolves files given as (path, source).
fn graph(files: &[(&str, &str)]) -> Graph {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let service = path.split('/').next().unwrap_or("");
        let parsed: ParsedFile = argus_index::parse_file(path, service, src.as_bytes(), "h")
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let symbols = input.symbols.iter();
    let names = symbols.map(|s| (s.id.clone(), s.qualified_name.clone())).collect();
    let res = argus_resolve::resolve(&input);
    Graph { res, names }
}

impl Graph {
    /// The targets of `from`'s edges of one type, as `method qualified_name`, sorted.
    fn edges(&self, edge_type: EdgeType, from: &str) -> Vec<String> {
        let name = |id: &String| self.names.get(id).cloned().unwrap_or_else(|| id.clone());
        let of_type = self.res.edges.iter().filter(|e| e.edge_type == edge_type);
        let of_one = of_type.filter(|e| name(&e.from) == from);
        let mut found: Vec<String> = of_one.map(|e| format!("{} {}", e.method, name(&e.to))).collect();
        found.sort();
        found
    }

    fn calls(&self, from: &str) -> Vec<String> {
        self.edges(EdgeType::Calls, from)
    }
}

const NONE: [&str; 0] = [];

/// What `from` names, whichever way.
fn named(g: &Graph, from: &str) -> Vec<String> {
    g.edges(EdgeType::References, from)
}

// ---------------------------------------------------------------------------
// Names that are handed on
// ---------------------------------------------------------------------------

#[test]
fn what_the_init_file_of_a_package_imports_can_be_taken_from_the_package() {
    let g = graph(&[
        ("app/__init__.py", ""),
        (
            "app/crud/__init__.py",
            "from .order import create_order, get_order as load_order\nfrom . import order\n",
        ),
        (
            "app/crud/order.py",
            "def create_order(db):\n    pass\n\n\ndef get_order(db):\n    pass\n",
        ),
        // Another one of this name, so that the name alone says nothing.
        ("app/old.py", "def create_order():\n    pass\n"),
        (
            "app/api.py",
            r#"
from app import crud
from app.crud import load_order, order

def create(db):
    return crud.create_order(db)

def read(db):
    load_order(db)
    return order.get_order(db)
"#,
        ),
    ]);
    assert_eq!(g.calls("app.api.create"), ["static app.crud.order.create_order"]);
    assert_eq!(g.calls("app.api.read"), ["static app.crud.order.get_order"]);
}

#[test]
fn a_function_of_a_package_comes_before_the_module_that_it_is_from() {
    let g = graph(&[
        ("shop/__init__.py", "from .compress import compress\nfrom ._core import make as engine\n"),
        ("shop/compress.py", "def compress(text):\n    pass\n\n\ndef run():\n    pass\n"),
        ("shop/_core.py", "def make():\n    pass\n"),
        ("shop/engine.py", "def start():\n    pass\n"),
        (
            "app.py",
            "from shop import compress, engine\nimport shop.engine as real\n\n\ndef main():\n    compress('a')\n    engine()\n    real.start()\n",
        ),
    ]);
    let wanted = [
        "static shop._core.make",
        "static shop.compress.compress",
        "static shop.engine.start",
    ];
    assert_eq!(g.calls("app.main"), wanted);
}

#[test]
fn a_package_can_import_a_name_when_it_is_asked_for() {
    let g = graph(&[
        (
            "shop/__init__.py",
            "def __getattr__(name):\n    if name == 'Engine':\n        from .engine import Engine\n        return Engine\n    raise AttributeError(name)\n",
        ),
        ("shop/engine.py", "class Engine:\n    def start(self):\n        pass\n"),
        ("app.py", "from shop import Engine\n\n\ndef main():\n    Engine().start()\n"),
    ]);
    let wanted = ["static shop.engine.Engine", "static shop.engine.Engine.start"];
    assert_eq!(g.calls("app.main"), wanted);
}

#[test]
fn a_second_name_leads_to_the_same_function_or_class() {
    let g = graph(&[
        (
            "app/tasks.py",
            "def run():\n    pass\n\n\nclass Provider:\n    def load(self):\n        pass\n",
        ),
        ("app/other.py", "def run():\n    pass\n\n\ndef start():\n    pass\n"),
        (
            "app/names.py",
            r#"
from app import tasks
from app.tasks import Provider

Config = Provider
start = tasks.run

def own(config: Config):
    start()
    config.load()
    made = Config()
    made.load()

def hidden(start, Config):
    start()
    Config.load()
"#,
        ),
        (
            "app/main.py",
            "from app.names import Config, start\n\n\ndef main():\n    start()\n    Config().load()\n",
        ),
    ]);
    let wanted = [
        "static app.tasks.Provider",
        "static app.tasks.Provider.load",
        "static app.tasks.run",
    ];
    assert_eq!(g.calls("app.names.own"), wanted);
    assert_eq!(g.calls("app.main.main"), wanted);
    let hidden = g.calls("app.names.hidden");
    assert!(hidden.iter().all(|c| !c.starts_with("static")), "{hidden:?}");
}

#[test]
fn a_second_name_that_can_be_something_else_is_not_certain() {
    let tasks = ("app/tasks.py", "def run():\n    pass\n\n\ndef walk():\n    pass\n");
    let of = |names: &str| {
        let main = "from app.names import start\n\n\ndef main():\n    start()\n";
        graph(&[tasks, ("app/names.py", names), ("app/main.py", main)]).calls("app.main.main")
    };
    assert_eq!(
        of("from app import tasks\nstart = tasks.run\n"),
        ["static app.tasks.run"]
    );
    let either = "from app import tasks\nif tasks:\n    start = tasks.run\nelse:\n    start = tasks.walk\n";
    assert_eq!(of(either), NONE);
    let replaced =
        "from app import tasks\nstart = tasks.run\n\n\ndef change():\n    global start\n    start = tasks.walk\n";
    assert_eq!(of(replaced), NONE);
    let picked = "from app import tasks\nstart = tasks.pick()\n";
    assert_eq!(of(picked), NONE);
}

#[test]
fn a_name_with_a_fallback_is_a_guess_in_another_file_too() {
    let of = |fallback: &str| {
        let compat = format!("try:\n    from outside import parse\nexcept ImportError:\n    {fallback}\n");
        let run = "from app.compat import parse\n\n\ndef run():\n    parse()\n";
        graph(&[("app/compat.py", &compat), ("app/run.py", run)]).calls("app.run.run")
    };
    assert_eq!(of("def parse():\n        pass"), ["inferred app.compat.parse"]);
    assert_eq!(of("parse = None"), NONE);
}

// ---------------------------------------------------------------------------
// Types that are written
// ---------------------------------------------------------------------------

#[test]
fn who_writes_a_class_as_a_type_uses_it() {
    let g = graph(&[
        (
            "app/models.py",
            r#"
class Line:
    pass

class Order:
    lines: list[Line]

    def copy(self) -> "Order":
        pass
"#,
        ),
        ("app/schemas/__init__.py", "from app.schemas.order import OrderIn\n"),
        ("app/schemas/order.py", "class OrderIn:\n    pass\n"),
        // Another class of the name, so that the name alone says nothing.
        ("app/old.py", "class OrderIn:\n    pass\n"),
        (
            "app/api.py",
            r#"
from typing import TYPE_CHECKING, Optional
from datetime import date
from app import schemas

if TYPE_CHECKING:
    from app.models import Order

def create(order: schemas.OrderIn, day: date) -> Optional["Order"]:
    pass

def wait(event: Event):
    pass
"#,
        ),
        // `Event` of `app.api` is not imported, so nothing says that it is this one.
        ("app/events.py", "class Event:\n    pass\n"),
    ]);
    assert_eq!(named(&g, "app.models.Order"), ["static app.models.Line"]);
    assert_eq!(named(&g, "app.models.Order.copy"), NONE);
    assert_eq!(
        named(&g, "app.api.create"),
        ["static app.models.Order", "static app.schemas.order.OrderIn"]
    );
    assert_eq!(named(&g, "app.api.wait"), NONE);
}

#[test]
fn a_type_that_another_file_says_more_about_is_that_type() {
    let g = graph(&[
        (
            "app/deps.py",
            r#"
from typing import Annotated
from fastapi import Depends
from app.repo import OrderRepo

def get_repo():
    pass

Repo = Annotated[OrderRepo, Depends(get_repo)]
"#,
        ),
        ("app/repo.py", "class OrderRepo:\n    def load(self):\n        pass\n"),
        // Another class with a method of the name.
        ("app/old.py", "class OldRepo:\n    def load(self):\n        pass\n"),
        (
            "app/api.py",
            "from app.deps import Repo\n\ndef show(repo: Repo):\n    return repo.load()\n",
        ),
    ]);
    assert_eq!(named(&g, "app.api.show"), ["static app.repo.OrderRepo"]);
    assert_eq!(g.calls("app.api.show"), ["static app.repo.OrderRepo.load"]);
}

#[test]
fn a_model_that_is_only_a_type_is_no_read_of_its_table() {
    let g = graph(&[
        (
            "app/models.py",
            "class Order(Base):\n    __tablename__ = \"orders\"\n\n    id: Mapped[int]\n",
        ),
        (
            "app/price.py",
            r#"
from app.models import Order

def price(order: Order) -> int:
    return 1

def load(session) -> Order:
    return session.get(Order, 1)
"#,
        ),
    ]);
    assert_eq!(named(&g, "app.price.price"), ["static app.models.Order"]);
    assert_eq!(g.edges(EdgeType::ReadsFrom, "app.price.price"), NONE);
    assert_eq!(g.edges(EdgeType::ReadsFrom, "app.price.load").len(), 1);
}

#[test]
fn who_is_given_a_function_or_a_class_uses_it() {
    let g = graph(&[
        (
            "shop/models.py",
            r#"
class Order(Model):
    class Status(TextChoices):
        PAID = "paid"

class Refused(Exception):
    pass
"#,
        ),
        (
            "shop/access.py",
            "class IsOwner:\n    pass\n\ndef get_user():\n    pass\n",
        ),
        (
            "shop/views.py",
            r#"
from shop import access
from shop.models import Order, Refused
from shop.out import OrderOut, to_csv

WRITERS = {"csv": to_csv}

class OrderView(View):
    permission_classes = [access.IsOwner]

    def get_serializer_class(self):
        return OrderOut

    def is_paid(self, order):
        return order.status == Order.Status.PAID

@router.get("/orders", response_model=list[OrderOut], dependencies=[Depends(access.get_user)])
def show(row):
    try:
        return OrderOut.model_validate(row)
    except Refused:
        return None
"#,
        ),
        (
            "shop/out.py",
            "class OrderOut(BaseModel):\n    pass\n\ndef to_csv(rows):\n    pass\n",
        ),
        // The same names elsewhere, so that a name alone says nothing.
        (
            "old/out.py",
            "class OrderOut:\n    pass\n\nclass Refused:\n    pass\n\ndef to_csv():\n    pass\n",
        ),
    ]);
    assert_eq!(named(&g, "shop.views.WRITERS"), ["static shop.out.to_csv"]);
    assert_eq!(named(&g, "shop.views.OrderView"), ["static shop.access.IsOwner"]);
    assert_eq!(
        named(&g, "shop.views.OrderView.get_serializer_class"),
        ["static shop.out.OrderOut"]
    );
    assert_eq!(
        named(&g, "shop.views.OrderView.is_paid"),
        ["static shop.models.Order.Status"]
    );
    assert_eq!(
        named(&g, "shop.views.show"),
        [
            "static shop.access.get_user",
            "static shop.models.Refused",
            "static shop.out.OrderOut",
        ]
    );
}

#[test]
fn a_value_that_nothing_in_the_file_says_is_no_link() {
    let g = graph(&[
        ("shop/out.py", "def to_csv(rows):\n    pass\n"),
        (
            "shop/tables.py",
            r#"
from rich import table

WRITERS = [to_csv, table.to_csv]

def pick(to_csv):
    return to_csv

def wrap(write):
    def inside(rows):
        return write(rows)
    return inside
"#,
        ),
    ]);
    for name in ["shop.tables", "shop.tables.pick", "shop.tables.wrap"] {
        assert_eq!(named(&g, name), NONE, "{name}");
    }
}

#[test]
fn a_call_that_is_given_a_part_of_a_class_uses_the_class() {
    let g = graph(&[
        (
            "shop/models.py",
            "class Status(Enum):\n    PAID = 1\n\nclass Order(Model):\n    pass\n\ndef send():\n    pass\n",
        ),
        (
            "shop/pay.py",
            r#"
from shop.models import Order, Status, send

def pay(order):
    save(order.id, status=Status.PAID.value)
    run_later(send.delay, 7)

def load(Order):
    find(Order.id)
"#,
        ),
    ]);
    assert_eq!(
        named(&g, "shop.pay.pay"),
        ["static shop.models.Status", "static shop.models.send"]
    );
    assert_eq!(named(&g, "shop.pay.load"), NONE);
}

#[test]
fn a_file_uses_the_functions_that_it_puts_into_a_table_at_its_top() {
    let g = graph(&[(
        "shop/out.py",
        r#"
def to_csv(rows):
    pass

def to_json(rows):
    pass

writers = {"csv": to_csv}
"#,
    )]);
    assert_eq!(named(&g, "shop.out"), ["static shop.out.to_csv"]);
}

#[test]
fn who_gives_a_task_to_a_worker_calls_the_task() {
    let g = graph(&[
        (
            "shop/tasks.py",
            r#"
from celery import shared_task

@shared_task(bind=True, max_retries=3)
def send_mail(self, order_id):
    pass

@shared_task(name="orders.close")
def close_order(order_id):
    pass

def plain(order_id):
    pass
"#,
        ),
        (
            "shop/orders.py",
            r#"
from celery import chain
from shop import tasks
from shop.celery import app
from shop.tasks import plain, send_mail

def place(order):
    chain(send_mail.s(order.id), tasks.close_order.si(order.id)).delay()

def again(order):
    app.send_task("shop.tasks.send_mail", args=[order.id])
    app.send_task("orders.close", args=[order.id])

def later(order):
    plain.delay(order.id)
"#,
        ),
        // Names that say nothing about which one is meant.
        ("old/tasks.py", "@shared_task\ndef send_mail():\n    pass\n"),
    ]);
    let both = ["static shop.tasks.close_order", "static shop.tasks.send_mail"];
    assert_eq!(g.calls("shop.orders.place"), both);
    assert_eq!(g.calls("shop.orders.again"), both);
    assert_eq!(g.calls("shop.orders.later"), NONE);
}

#[test]
fn what_a_base_is_made_for_is_named_as_a_type() {
    let g = graph(&[
        ("shop/models.py", "class Order(Base):\n    __tablename__ = \"orders\"\n"),
        (
            "shop/repo.py",
            r#"
from shop.models import Order

class Repo[T]:
    pass

class Orders(Repo[Order]):
    pass
"#,
        ),
    ]);
    assert_eq!(
        g.edges(EdgeType::Inherits, "shop.repo.Orders"),
        ["static shop.repo.Repo"]
    );
    assert_eq!(named(&g, "shop.repo.Orders"), ["static shop.models.Order"]);
    assert_eq!(g.edges(EdgeType::ReadsFrom, "shop.repo.Orders"), NONE);
}

// ---------------------------------------------------------------------------
// The routes of Django
// ---------------------------------------------------------------------------

/// All endpoints with what answers them: `static GET /orders shop.views.OrderList.get`.
fn endpoints(g: &Graph) -> Vec<String> {
    let called = |id: &String| {
        let node = g.res.nodes.iter().find(|n| &n.id == id).expect("an endpoint");
        node.name.clone()
    };
    let exposed = g.res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi);
    let shown = exposed.map(|e| format!("{} {} {}", e.method, called(&e.to), g.names[&e.from]));
    let mut found: Vec<String> = shown.collect();
    found.sort();
    found
}

const SETTINGS: (&str, &str) = ("config/settings.py", "DEBUG = False\nROOT_URLCONF = \"config.urls\"\n");

#[test]
fn a_route_of_django_goes_through_all_files_that_include_it() {
    let g = graph(&[
        SETTINGS,
        ("config/__init__.py", ""),
        (
            "config/urls.py",
            r#"
from django.contrib import admin
from django.urls import include, path
from shop import views
from shop.api import urls as api_urls

urlpatterns = [
    path("admin/", admin.site.urls),
    path("health/", views.health),
    path("shop/", include("shop.urls")),
    path("api/", include(api_urls)),
]
"#,
        ),
        ("shop/__init__.py", ""),
        (
            "shop/urls.py",
            r#"
from django.urls import path, re_path
from . import views
from .views import CartView

urlpatterns = [
    path("", views.index, name="index"),
    path("carts/<uuid:cart>/", CartView.as_view()),
    re_path(r"^orders/(?P<pk>\d+)/$", views.order),
]
# Nobody includes these.
later_patterns = [path("later/", views.later)]
"#,
        ),
        (
            "shop/views.py",
            r#"
from django.views import View
from django.views.decorators.http import require_POST

def health(request): ...

def index(request): ...

@require_POST
def order(request, pk): ...

def later(request): ...

class CartView(View):
    def get(self, request, cart): ...

    def delete(self, request, cart): ...

    def total(self): ...
"#,
        ),
        ("shop/api/__init__.py", ""),
        (
            "shop/api/urls.py",
            "from django.urls import path\nfrom shop import views\n\nurlpatterns = [path(\"later/\", views.later)]\n",
        ),
    ]);
    let wanted = [
        "inferred ANY /later shop.views.later",
        "static ANY /api/later shop.views.later",
        "static ANY /health shop.views.health",
        "static ANY /shop shop.views.index",
        "static DELETE /shop/carts/{} shop.views.CartView.delete",
        "static GET /shop/carts/{} shop.views.CartView.get",
        "static POST /shop/orders/{} shop.views.order",
    ];
    assert_eq!(endpoints(&g), wanted);
}

#[test]
fn routes_that_nobody_includes_are_guesses() {
    let g = graph(&[
        ("shop/__init__.py", ""),
        (
            "shop/urls.py",
            "from django.urls import path\nfrom shop import views\n\nurlpatterns = [path(\"orders/\", views.orders)]\n",
        ),
        ("shop/views.py", "def orders(request): ...\n"),
    ]);
    assert_eq!(endpoints(&g), ["inferred ANY /orders shop.views.orders"]);
}

#[test]
fn a_view_set_answers_with_what_it_has_and_what_it_extends() {
    let g = graph(&[
        SETTINGS,
        ("config/__init__.py", ""),
        (
            "config/urls.py",
            r#"
from django.urls import include, path
from rest_framework.routers import DefaultRouter
from shop.views import AuthorViewSet, BookViewSet, StatusViewSet, TagViewSet

router = DefaultRouter()
router.register(r"books", BookViewSet)
router.register(r"tags", TagViewSet)
router.register(r"authors", AuthorViewSet)
router.register(r"status", StatusViewSet, basename="status")
urlpatterns = [path("api/", include(router.urls))]
"#,
        ),
        ("shop/__init__.py", ""),
        (
            "shop/base.py",
            r#"
from rest_framework import viewsets
from rest_framework.decorators import action

class BaseViewSet(viewsets.ReadOnlyModelViewSet):
    def retrieve(self, request, pk=None): ...

    @action(detail=False, methods=["get"])
    def recent(self, request): ...
"#,
        ),
        (
            "shop/views.py",
            r#"
from rest_framework import mixins, viewsets
from rest_framework.decorators import action
from .base import BaseViewSet

class BookViewSet(viewsets.ModelViewSet):
    http_method_names = ["get", "post", "head"]

    def create(self, request): ...

    @action(detail=True, methods=["post"], url_path="put-back")
    def put_back(self, request, pk=None): ...

    @action(detail=True, methods=["delete"])
    def forget(self, request, pk=None): ...

class TagViewSet(BaseViewSet):
    pass

class AuthorViewSet(mixins.UpdateModelMixin, viewsets.GenericViewSet):
    pass

class StatusViewSet(viewsets.ViewSet):
    def list(self, request): ...
"#,
        ),
    ]);
    let wanted = [
        "static GET /api/books shop.views.BookViewSet",
        "static GET /api/books/{} shop.views.BookViewSet",
        "static GET /api/status shop.views.StatusViewSet.list",
        "static GET /api/tags shop.views.TagViewSet",
        "static GET /api/tags/recent shop.base.BaseViewSet.recent",
        // The library has one too, so it is said of the view set.
        "static GET /api/tags/{} shop.views.TagViewSet",
        "static PATCH /api/authors/{} shop.views.AuthorViewSet",
        "static POST /api/books shop.views.BookViewSet.create",
        "static POST /api/books/{}/put-back shop.views.BookViewSet.put_back",
        "static PUT /api/authors/{} shop.views.AuthorViewSet",
    ];
    assert_eq!(endpoints(&g), wanted);
}

#[test]
fn a_class_of_the_framework_says_what_its_views_answer() {
    let g = graph(&[
        SETTINGS,
        ("config/__init__.py", ""),
        (
            "config/urls.py",
            r#"
from django.urls import path
from django.views.generic import TemplateView
from shop import views

urlpatterns = [
    path("", TemplateView.as_view(template_name="home.html")),
    path("orders/", views.OrderList.as_view()),
    path("orders/<int:pk>/", views.OrderDetail.as_view()),
    path("users/", views.UserViewSet.as_view({"get": "list", "post": "invite"})),
    path("odd/", views.Odd.as_view()),
    path("one/", views.One.as_view()),
]
"#,
        ),
        ("shop/__init__.py", ""),
        (
            "shop/views.py",
            r#"
from rest_framework import generics, viewsets
from other.views import Something
from .generics import DestroyAPIView

class OrderList(generics.ListCreateAPIView):
    def post(self, request): ...

class OrderDetail(generics.RetrieveUpdateDestroyAPIView):
    http_method_names = ["get", "patch"]

class UserViewSet(viewsets.ModelViewSet):
    def invite(self, request): ...

class Odd(Something):
    pass

class One(DestroyAPIView):
    pass
"#,
        ),
        // Only called like the one of the framework.
        (
            "shop/generics.py",
            "class DestroyAPIView:\n    def get(self, request): ...\n",
        ),
    ]);
    let wanted = [
        "static ANY /odd shop.views.Odd",
        "static GET / config.urls",
        "static GET /one shop.generics.DestroyAPIView.get",
        "static GET /orders shop.views.OrderList",
        "static GET /orders/{} shop.views.OrderDetail",
        "static GET /users shop.views.UserViewSet",
        "static PATCH /orders/{} shop.views.OrderDetail",
        "static POST /orders shop.views.OrderList.post",
        "static POST /users shop.views.UserViewSet.invite",
    ];
    assert_eq!(endpoints(&g), wanted);
}

#[test]
fn a_decorator_that_makes_a_route_calls_no_method_of_that_name() {
    let g = graph(&[
        (
            "books/app.py",
            "class BookList(MethodView):\n    def post(self):\n        pass\n",
        ),
        (
            "shop/items.py",
            r#"
from fastapi import APIRouter

router = APIRouter()

@router.post("/items")
def create_item(sender):
    sender.post("item")
"#,
        ),
    ]);
    assert_eq!(g.calls("shop.items"), NONE);
    assert_eq!(g.calls("shop.items.create_item"), ["inferred books.app.BookList.post"]);
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

#[test]
fn who_reads_a_constant_uses_it() {
    let g = graph(&[
        ("shop/__init__.py", "from .limits import MAX_ORDERS\n\nPAGE_SIZE = 20\n"),
        ("shop/limits.py", "MAX_ORDERS = 50\nMAX_LINES = 5\n"),
        // Another one of this name, so that the name alone says nothing.
        ("old/limits.py", "MAX_ORDERS = 10\n"),
        (
            "shop/api.py",
            r#"
import shop
from shop import MAX_ORDERS, limits
from .limits import MAX_LINES as LINES

def page(size):
    return min(size, MAX_ORDERS, shop.PAGE_SIZE)

def lines(rows):
    if len(rows) > LINES or len(rows) > limits.MAX_LINES:
        raise ValueError

def other(MAX_ORDERS):
    return MAX_ORDERS

def unknown():
    return MAX_LINES
"#,
        ),
    ]);
    assert_eq!(
        named(&g, "shop.api.page"),
        ["static shop.PAGE_SIZE", "static shop.limits.MAX_ORDERS"]
    );
    assert_eq!(named(&g, "shop.api.lines"), ["static shop.limits.MAX_LINES"]);
    assert_eq!(named(&g, "shop.api.other"), NONE);
    assert_eq!(named(&g, "shop.api.unknown"), NONE);
}

#[test]
fn what_a_constant_is_made_of_leads_to_who_reads_it() {
    let g = graph(&[
        (
            "shop/export.py",
            r#"
from shop.csv import to_csv
from shop.clients import make_client

WRITERS = {"csv": to_csv}
CLIENT = make_client()

def export(kind, rows):
    return WRITERS[kind](rows)

def write(kind, rows):
    return WRITERS.get(kind)(rows)

def send(rows):
    CLIENT.put(rows)
"#,
        ),
        ("shop/csv.py", "def to_csv(rows):\n    pass\n"),
        ("shop/clients.py", "def make_client():\n    pass\n"),
    ]);
    assert_eq!(named(&g, "shop.export.WRITERS"), ["static shop.csv.to_csv"]);
    assert_eq!(g.calls("shop.export.CLIENT"), ["static shop.clients.make_client"]);
    for (user, constant) in [("export", "WRITERS"), ("write", "WRITERS"), ("send", "CLIENT")] {
        let user = format!("shop.export.{user}");
        assert_eq!(named(&g, &user), [format!("static shop.export.{constant}")], "{user}");
    }
    assert_eq!(named(&g, "shop.export"), NONE);
    assert_eq!(g.calls("shop.export"), NONE);
}

#[test]
fn who_reads_a_query_of_another_file_leads_to_its_table() {
    let g = graph(&[
        ("shop/tables.sql", "CREATE TABLE orders (id INTEGER, state TEXT);\n"),
        (
            "shop/queries.py",
            "FIND_ORDER = \"SELECT id, state FROM orders WHERE id = %s\"\n",
        ),
        (
            "shop/repo.py",
            r#"
from shop import queries

def find(cursor, order_id):
    cursor.execute(queries.FIND_ORDER, (order_id,))
"#,
        ),
    ]);
    assert_eq!(named(&g, "shop.repo.find"), ["static shop.queries.FIND_ORDER"]);
    // Nobody runs it in its own file, so that it is a query is a guess.
    let reads = g.edges(EdgeType::ReadsFrom, "shop.queries.FIND_ORDER");
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert!(reads[0].starts_with("inferred "), "{reads:?}");
    assert_eq!(g.edges(EdgeType::ReadsFrom, "shop.queries"), NONE);
}

#[test]
fn an_object_in_a_constant_has_the_methods_of_its_class() {
    let g = graph(&[
        (
            "shop/mail.py",
            r#"
class Mailer:
    def send(self, to):
        pass

MAILER = Mailer()

def remind():
    MAILER.send("me")
"#,
        ),
        (
            "shop/api.py",
            r#"
from shop import mail
from shop.mail import MAILER

def confirm():
    MAILER.send("dev")

def cancel():
    mail.MAILER.send("dev")
"#,
        ),
        // So that the name of the method alone says nothing.
        ("shop/sms.py", "class Sms:\n    def send(self, to):\n        pass\n"),
    ]);
    for user in ["shop.mail.remind", "shop.api.confirm", "shop.api.cancel"] {
        assert_eq!(g.calls(user), ["static shop.mail.Mailer.send"], "{user}");
        assert_eq!(named(&g, user), ["static shop.mail.MAILER"], "{user}");
    }
}

#[test]
fn a_constant_that_is_called_is_no_function_of_that_name() {
    let g = graph(&[
        (
            "shop/api.py",
            "from shop.hooks import make_hook\n\nON_CLOSE = make_hook()\n\ndef close():\n    ON_CLOSE()\n",
        ),
        ("shop/hooks.py", "def make_hook():\n    pass\n"),
        ("old/api.py", "def ON_CLOSE():\n    pass\n"),
    ]);
    assert_eq!(g.calls("shop.api.close"), ["static shop.api.ON_CLOSE"]);
}

#[test]
fn a_router_in_a_constant_has_the_prefix_that_it_is_given() {
    let g = graph(&[
        (
            "shop/orders.py",
            r#"
from fastapi import APIRouter

ORDERS = APIRouter(prefix="/orders")

@ORDERS.get("/{order_id}")
def read_order(order_id: int):
    pass
"#,
        ),
        (
            "shop/main.py",
            r#"
from fastapi import FastAPI
from shop.orders import ORDERS

app = FastAPI()
app.include_router(ORDERS, prefix="/api")
"#,
        ),
    ]);
    assert_eq!(endpoints(&g), ["static GET /api/orders/{} shop.orders.read_order"]);
}
