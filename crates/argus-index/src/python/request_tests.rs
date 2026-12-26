//! Requests that need more than the call in Python files. Every project here is invented.

use super::parse_python;
use argus_core::fact;

/// `load asks GET client.get(/orders), else /orders`: the request of `load`, and what the
/// call alone says of its address. `BASE is http://orders/api` and `client is a client at
/// http://orders/api` are for other files.
fn facts_in(path: &str, source: &str) -> Vec<String> {
    let parsed = parse_python(path, "shop", source.as_bytes(), "h").unwrap();
    let kinds = [fact::API_CALL, fact::ADDRESS, fact::HTTP_CLIENT];
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .collect();
    found.sort_by_key(|f| (f.kind != fact::API_CALL, f.line));
    let shown = found.iter().map(|f| match f.kind.as_str() {
        fact::ADDRESS => format!("{} is {}", f.key, f.target),
        fact::HTTP_CLIENT => format!("{} is a client at {}", f.key, f.detail),
        _ => {
            let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
            let asked = match (f.target.as_str(), f.key.as_str()) {
                ("", key) => key.to_string(),
                (target, "") => target.to_string(),
                (target, key) => format!("{target}, else {key}"),
            };
            format!("{} asks {} {asked}", owner.name, f.detail)
        }
    });
    shown.collect()
}

fn facts(source: &str) -> Vec<String> {
    facts_in("shop/orders.py", source)
}

#[test]
fn a_request_says_by_which_names_of_other_files_it_goes() {
    let found = facts(
        r#"
import httpx
import requests
from . import settings
from .http import client, orders_api
from .settings import BASE, ORDERS

def by_client(): return client.get("/orders")
def by_name(order_id): return orders_api.delete(f"/orders/{order_id}")
def by_request(): return client.request("PUT", "/orders")
def by_base(): return requests.get(f"{BASE}/orders?page=1")
def by_sum(): return requests.post(BASE + "/orders", json={})
def by_module(): return httpx.get(f"{settings.BASE}/orders")
def by_constant(): return requests.get(ORDERS)
def by_member(): return requests.get(settings.ORDERS)
"#,
    );
    assert_eq!(
        found,
        [
            "by_client asks GET client.get(/orders), else /orders",
            "by_name asks  orders_api.delete(/orders/${})",
            "by_request asks PUT client.request(/orders,{method:PUT}), else /orders",
            "by_base asks GET ${BASE}/orders, else ${BASE}/orders?page=1",
            "by_sum asks POST ${BASE}/orders, else ${BASE}/orders",
            "by_module asks GET ${settings.BASE}/orders, else ${settings.BASE}/orders",
            "by_constant asks GET ${ORDERS}",
            "by_member asks GET ${settings.ORDERS}",
        ]
    );
}

#[test]
fn what_the_file_says_itself_needs_no_other_one() {
    let found = facts(
        r#"
import requests
from shop.cache import cache
BASE = "http://orders/api"
session = requests.Session()
def by_constant(): return requests.get(f"{BASE}/orders")
def by_text(): return requests.get("http://orders/api/orders")
def by_session(): return session.get("/orders")
def by_library(): return requests.get("/orders")
def of_a_table(rows): return rows.get("/orders") or cache.get("orders") or {}.get("/orders")
def of_an_argument(cache): return cache.get("/orders")
def unknown(url): return requests.get(url)
"#,
    );
    let asked: Vec<&String> = found.iter().filter(|found| found.contains(" asks ")).collect();
    assert_eq!(
        asked,
        [
            "by_constant asks GET http://orders/api/orders",
            "by_text asks GET http://orders/api/orders",
            "by_session asks GET /orders",
            "by_library asks GET /orders",
        ]
    );
}

#[test]
fn a_client_puts_its_base_in_front() {
    let found = facts(
        r#"
import httpx
from .settings import BASE
client = httpx.Client(base_url="http://orders/api", timeout=3)
based = httpx.AsyncClient(base_url=BASE)
plain = httpx.Client(base_url="http://orders:8000/")
given = httpx.Client(base_url=os.environ["ORDERS_URL"])
def by_client(): return client.get("/orders")
def whole(): return client.get("http://users/api/users")
def by_based(): return based.get("/orders")
def by_plain(): return plain.get("/orders")
def by_given(): return given.get("/orders")
class Orders:
    def __init__(self, url): self.http = httpx.Client(base_url=f"{url}/v1")
    def list(self): return self.http.get("/orders")
def twice():
    with httpx.Client(base_url="http://a/api") as c: c.get("/orders")
    with httpx.Client(base_url="http://b/api") as c: c.get("/orders")
"#,
    );
    assert_eq!(
        found,
        [
            "by_client asks GET http://orders/api/orders, else /orders",
            "whole asks GET http://users/api/users",
            "by_based asks GET ${BASE}/orders, else /orders",
            "by_plain asks GET /orders",
            "by_given asks GET ${}/orders, else /orders",
            "list asks GET ${}/v1/orders, else /orders",
            // Which of the two is asked is not said.
            "twice asks GET /orders",
            "twice asks GET /orders",
            "client is a client at http://orders/api",
            "based is a client at ${BASE}",
            "plain is a client at ",
            "given is a client at ${}",
        ]
    );
}

#[test]
fn a_file_says_which_addresses_it_has_for_others() {
    let source = r#"
from .hosts import HOST
HOST_URL = "http://orders:8000"
BASE = f"{HOST_URL}/api"
ORDERS = BASE + "/orders"
USERS = f"{HOST}/users"
NAME = "orders"
LIMIT = 50
paths = ["/orders"]
twice = "/a"
twice = "/b"
"#;
    let found = facts(source);
    assert_eq!(
        found,
        [
            "HOST_URL is http://orders:8000",
            "BASE is http://orders:8000/api",
            "ORDERS is http://orders:8000/api/orders",
            "USERS is ${HOST}/users",
        ]
    );
    // `from tests.test_orders import ORDERS`: tests share what they have.
    assert_eq!(facts_in("tests/test_orders.py", source), found);
}

/// `PICTURE = "/9j/4AAQ..."` begins like a path, and `A2 = f"{A1}{A1}"` can go on for long.
#[test]
fn a_text_that_no_address_is_as_long_as_is_none() {
    let picture = "/9j4".repeat(500);
    let twice: String = (1..40)
        .map(|n| format!("A{n} = f\"{{A{}}}{{A{0}}}\"\n", n - 1))
        .collect();
    let found = facts(&format!(
        "from .shop import client\nPICTURE = \"{picture}\"\nA0 = \"/a\"\n{twice}\n\
         def send(): return client.post(\"{picture}\")\ndef load(): return client.get(A2)\n"
    ));
    let of = |start: &str| {
        found
            .iter()
            .filter(|f| f.starts_with(start))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(of("load"), ["load asks GET client.get(/a/a/a/a)"]);
    assert_eq!(of("A0"), ["A0 is /a"]);
    assert_eq!((of("PICTURE").len(), of("send").len()), (0, 1));
    assert!(
        found.iter().filter(|f| f.starts_with('A')).all(|f| f.len() < 200),
        "{found:?}"
    );
}

#[test]
fn names_that_stand_for_each_other_come_to_an_end() {
    let found = facts(
        r#"
import httpx
A = f"{B}/a"
B = f"{A}/b"
C = C
client = httpx.Client(base_url=A)
def load(): return client.get("/orders")
def more(url): url = f"{url}/x"; return httpx.get(url)
def same(): return httpx.get(C)
"#,
    );
    let asked: Vec<&str> = found.iter().filter_map(|f| Some(f.split_once(" asks ")?.0)).collect();
    assert_eq!(asked, ["load"], "{found:?}");
}
