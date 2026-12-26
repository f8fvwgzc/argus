//! Constants in capitals at the top of a file: what they are, what their value uses, and who
//! reads them.

use super::tests::parse;
use crate::NOT_SHOWN;
use argus_core::{fact, kind, ParsedFile, SymbolRec};

fn constants(src: &str) -> Vec<SymbolRec> {
    let mut symbols = parse("shop/config.py", src).symbols;
    symbols.retain(|s| s.kind == kind::CONSTANT);
    symbols
}

fn signatures(src: &str) -> Vec<String> {
    constants(src).into_iter().map(|s| s.signature).collect()
}

/// What each symbol names or calls, as `symbol > name`, without the file in front.
fn uses(parsed: &ParsedFile) -> Vec<String> {
    let name = |id: &str| {
        let symbol = parsed.symbols.iter().find(|s| s.id == id).expect("a symbol");
        symbol.qualified_name.trim_start_matches("shop.config.").to_string()
    };
    let named = parsed.facts.iter().filter(|f| f.kind == fact::REFERENCE);
    let named = named.map(|f| format!("{} > {}", name(&f.symbol_id), f.key));
    let called = parsed.calls.iter();
    named
        .chain(called.map(|c| format!("{} > {}()", name(&c.caller_id), c.name)))
        .collect()
}

const NOTHING: [&str; 0] = [];

#[test]
fn a_value_in_capitals_is_a_symbol() {
    let src = r#"
from shop.csv import to_csv
import os

MAX_ORDERS = 50
API_V2: str = "/api/v2"
RATIO = 1 / 3
WRITERS = {
    "csv": to_csv,
}
API_URL = os.environ["API_URL"]
CLIENT = make_client(timeout=5)
FLAGS = re.IGNORECASE | re.MULTILINE

if os.name == "nt":
    SHELL = "cmd"
FIRST = SECOND = 1
"#;
    assert_eq!(
        signatures(src),
        [
            "MAX_ORDERS = 50",
            r#"API_V2: str = "/api/v2""#,
            "RATIO = 1 / 3",
            r#"WRITERS = { "csv": to_csv, }"#,
            r#"API_URL = os.environ["API_URL"]"#,
            "CLIENT = make_client(timeout=5)",
            "FLAGS = re.IGNORECASE | re.MULTILINE",
            r#"SHELL = "cmd""#,
            "FIRST = SECOND = 1",
            "SECOND = 1",
        ]
    );
    let writers = &constants(src)[3];
    assert_eq!(writers.qualified_name, "shop.config.WRITERS");
    assert_eq!((writers.start_line, writers.end_line), (8, 10));
    assert_eq!(writers.body, "WRITERS = {\n    \"csv\": to_csv,\n}");
}

#[test]
fn what_is_no_value_that_files_share_is_no_symbol() {
    let src = r#"
from shop.models import Order
from shop import tasks

page_size = 50
_LIMIT = 5
__VERSION__ = "1"
T = TypeVar("T")
KEY_T = TypeVar("KEY_T")
LOGGER = logging.getLogger(__name__)
JSON = dict[str, Any]
ROWS = typing.List[Order]
ID = int | str
MAYBE = Order | None

ORDER = Order
CLOSE = tasks.close

CACHE = None
SEEN = 0
SEEN += 1

try:
    import orjson
    HAS_ORJSON = True
except ImportError:
    HAS_ORJSON = False

def run():
    LOCAL = 1

class Order:
    OPEN = "open"
"#;
    assert_eq!(signatures(src), NOTHING);
}

#[test]
fn a_file_of_tests_has_no_constants() {
    let parsed = parse("tests/test_orders.py", "MAX_ORDERS = 50\n");
    assert!(parsed.symbols.iter().all(|s| s.kind == kind::MODULE));
}

#[test]
fn a_long_value_is_cut_on_one_line() {
    let names: Vec<String> = (0..60).map(|n| format!("\"name{n}\"")).collect();
    let src = format!("NAMES = [\n    {},\n]\n", names.join(",\n    "));
    let signature = &signatures(&src)[0];
    assert_eq!(
        signature,
        r#"NAMES = [ "name0", "name1", "name2", "name3", "name4", "name5", "name6", "name7", "name8", "name ..."#
    );
    assert_eq!(signature.chars().count(), 100);
}

#[test]
fn a_value_that_can_be_a_secret_is_not_shown() {
    let src = r#"
DB_PASSWORD = "hunter2 and more"
API_KEY: str = 'hunter2'
SECRET_KEY = os.environ.get("SECRET_KEY", "hunter2")
APP_SECRET = os.getenv("APP_SECRET") or f"hunter2"
ACCESS_TOKENS = ("hunter2", "hunter3")
DATABASE = {'user': 'demo', 'password': 'hunter2'}
SHOP = {"secrets": {"mail": "hunter2"}, "name": "books"}
ENGINE = connect(user="demo", password="hunter2")
DATABASE_URL = "postgresql://demo:hunter2@localhost/shop"
POOL = make_pool("postgresql://demo:hunter2@localhost/shop", size=5)
"#;
    let expected = [
        r#"DB_PASSWORD = "…""#,
        r#"API_KEY: str = '…'"#,
        r#"SECRET_KEY = os.environ.get("SECRET_KEY", "…")"#,
        r#"APP_SECRET = os.getenv("APP_SECRET") or f"…""#,
        r#"ACCESS_TOKENS = ("…", "…")"#,
        r#"DATABASE = {'user': 'demo', 'password': '…'}"#,
        r#"SHOP = {"secrets": {"mail": "…"}, "name": "books"}"#,
        r#"ENGINE = connect(user="demo", password="…")"#,
        r#"DATABASE_URL = "postgresql://demo:…@localhost/shop""#,
        r#"POOL = make_pool("postgresql://demo:…@localhost/shop", size=5)"#,
    ];
    let bodies: Vec<String> = constants(src).into_iter().map(|s| s.body).collect();
    let shown = |texts: Vec<String>| texts.join("\n").replace(NOT_SHOWN, "…");
    assert_eq!(shown(signatures(src)), expected.join("\n"));
    assert_eq!(shown(bodies), expected.join("\n"));
}

#[test]
fn what_only_tells_of_a_secret_is_shown() {
    let src = [
        r#"SECRET_KEY = os.environ["SECRET_KEY"]"#,
        r#"DB_PASSWORD = settings["db_password"]"#,
        "MAX_TOKENS = 4096",
        r#"TOKEN_URL = "https://login.example.com/token""#,
        "PASSWORD_MIN_LENGTH = 8",
        r#"HIDDEN_FIELDS = ("password", "token")"#,
        r#"GREETING = "Forgot your password?""#,
        // The name of one, a rule, a message, a comparison.
        r#"ACCESS_TOKEN = "access_token""#,
        r#"PERMISSIONS = {"secrets": ["secrets:read"], "token": "X-Shop-Token"}"#,
        r#"KEY_LINE = re.compile(r"^\s*(key|token)\s*[:=]")"#,
        r#"SHOW_TOKEN = "yes" if MODE == "hunter2" else None"#,
        r#"PASSWORD_HASHERS = ["django.contrib.auth.hashers.PBKDF2PasswordHasher"]"#,
        r#"API_KEYS = {"s3Key": ("SHOP_S3_SECRET_KEY", str)}"#,
        r#"LABELS = {"password": "At least 8 letters"}"#,
    ];
    assert_eq!(signatures(&src.join("\n")), src);
}

#[test]
fn what_makes_the_value_belongs_to_the_constant() {
    let src = r#"
from shop.csv import to_csv
from shop.models import Limit

MAX_ORDERS = 50
WRITERS = {"csv": to_csv, "max": MAX_ORDERS}
CLIENT = make_client(retry=to_csv)
LIMITS: dict[str, Limit] = {}
app = make_app(to_csv, MAX_ORDERS)
"#;
    assert_eq!(
        uses(&parse("shop/config.py", src)),
        [
            "WRITERS > to_csv",
            "WRITERS > MAX_ORDERS",
            "CLIENT > to_csv",
            "shop.config > to_csv",
            "shop.config > MAX_ORDERS",
            "LIMITS > Limit",
            "CLIENT > make_client()",
            "shop.config > make_app()",
        ]
    );
}

#[test]
fn who_reads_a_constant_names_it_once() {
    let src = r#"
from shop import limits
from shop.limits import MAX_LINES

MAX_ORDERS = 50
GREETING = "hello"

def page(size=MAX_ORDERS):
    if size > MAX_ORDERS or size > MAX_LINES:
        return limits.MAX_SIZE
    return f"{GREETING}, {MAX_ORDERS}"

def greet(send):
    send(GREETING)

def other(MAX_ORDERS):
    GREETING = "hi"
    return MAX_ORDERS, GREETING

class Page:
    size = MAX_ORDERS
"#;
    assert_eq!(
        uses(&parse("shop/config.py", src)),
        [
            "page > MAX_ORDERS",
            "page > MAX_LINES",
            "page > limits.MAX_SIZE",
            "page > GREETING",
            "greet > GREETING",
            "Page > MAX_ORDERS",
            "greet > send()",
        ]
    );
}
