//! Fixtures of pytest: a test asks for one by the name of a parameter, and pytest calls it.

use super::{calls, facts};
use argus_core::fact;

/// Two classes with the same methods, so that a name alone says nothing.
const SHOP: (&str, &str) = (
    "shop/store.py",
    r#"class Order:
    def close(self): ...
    def pay(self): ...


class Store:
    def __init__(self):
        self.last = Order()

    def save(self): ...
    def close(self): ...
    def open(self) -> "Store": ...


class Cache:
    def save(self): ...
    def close(self): ...
    def pay(self): ...
"#,
);

const CONFTEST: (&str, &str) = (
    "tests/conftest.py",
    r#"import pytest
import pytest_asyncio
from shop.store import Cache, Order, Store


@pytest.fixture
def store():
    return Store()


@pytest.fixture(scope="session")
def cache(store):
    found = Cache()
    yield found
    found.close()


@pytest_asyncio.fixture
async def later() -> Store:
    return await open_one()


@pytest.fixture
def make_order(store):
    def make(name):
        order = Order()
        store.save()
        return order
    return make


@pytest.fixture(name="clock")
def fixture_of_a_clock():
    return Cache()


@pytest.fixture
def order(make_order):
    return make_order("a")
"#,
);

/// What a test calls that has these lines in `tests/test_shop.py`.
fn test_with(parameters: &str, body: &str) -> Vec<String> {
    let body = body.replace('\n', "\n    ");
    let text = format!("from shop.store import Cache\n\n\ndef test_it({parameters}):\n    {body}\n");
    in_file(&text, "test_shop.test_it")
}

fn in_file(text: &str, caller: &str) -> Vec<String> {
    calls(&[SHOP, CONFTEST, ("tests/test_shop.py", text)], caller)
}

#[test]
fn a_test_calls_what_it_asks_for() {
    assert_eq!(test_with("store", "assert store"), ["static conftest.store"]);
    assert_eq!(
        test_with("tmp_path, store, cache", "pass"),
        ["static conftest.cache", "static conftest.store"]
    );
    // Under the name that the decorator gives it.
    assert_eq!(test_with("clock", "pass"), ["static conftest.fixture_of_a_clock"]);
    assert_eq!(test_with("fixture_of_a_clock", "pass"), Vec::<String>::new());
    // A fixture asks for others too.
    let asked = calls(&[SHOP, CONFTEST], "conftest.order");
    assert_eq!(asked, ["static conftest.make_order", "static make_order.make"]);
}

#[test]
fn a_parameter_holds_what_the_fixture_gives() {
    for (parameters, body, found) in [
        ("store", "store.save()", "static Store.save"),
        ("cache", "cache.save()", "static Cache.save"),
        ("clock", "clock.save()", "static Cache.save"),
        ("store", "store.last.close()", "static Order.close"),
        ("store", "found = store.open()\nfound.save()", "static Store.save"),
        ("store", "kept = store\nkept.save()", "static Store.save"),
        ("store", "for _ in range(3):\n    store.save()", "static Store.save"),
        ("order", "order.pay()", "static Order.pay"),
        ("make_order", "make_order('a')", "static make_order.make"),
        (
            "make_order",
            "make_order('a').pay()",
            "static Order.pay, static make_order.make",
        ),
        (
            "make_order",
            "order = make_order('a')\norder.pay()",
            "static Order.pay, static make_order.make",
        ),
        (
            "request",
            "store = request.getfixturevalue('store')\nstore.save()",
            "static Store.save",
        ),
        // The type that is written says it better.
        ("store: Cache", "store.save()", "static Cache.save"),
    ] {
        let mut calls = test_with(parameters, body);
        calls.retain(|call| {
            ![" conftest.", "inside", "Store.open"]
                .iter()
                .any(|other| call.contains(other))
        });
        assert_eq!(calls.join(", "), found, "{parameters}: {body}");
    }
}

#[test]
fn the_nearest_fixture_is_meant() {
    let file = r#"import pytest
from shop.store import Cache


@pytest.fixture
def store(store):
    store.open()
    return Cache()


def test_it(store):
    store.save()


class TestShop:
    @pytest.fixture
    def store(self, store):
        return store.last

    def test_it(self, store):
        store.close()


class TestMore(TestShop):
    def test_more(self, store):
        store.pay()
"#;
    assert_eq!(
        in_file(file, "test_shop.test_it"),
        ["static Cache.save", "static test_shop.store"]
    );
    // Each of them is given what the next one further out makes.
    assert_eq!(
        in_file(file, "test_shop.store"),
        ["static Store.open", "static conftest.store", "static store.Cache"]
    );
    assert_eq!(in_file(file, "TestShop.store"), ["static test_shop.store"]);
    assert_eq!(in_file(file, "TestShop.test_it"), ["static TestShop.store"]);
    assert_eq!(in_file(file, "TestMore.test_more"), ["static TestShop.store"]);
}

#[test]
fn a_fixture_is_looked_for_in_the_folders_above() {
    let near = "import pytest\nfrom shop.store import Cache\n\n@pytest.fixture\ndef store():\n    return Cache()\n";
    let test = "def test_it(store):\n    store.save()\n";
    let of = |path: &str| {
        let files = [SHOP, CONFTEST, ("tests/api/conftest.py", near), (path, test)];
        let module = path.trim_end_matches(".py").rsplit('/').next().unwrap();
        calls(&files, &format!("{module}.test_it"))
    };
    let (first, second) = ("static Store.save", "static Cache.save");
    assert_eq!(of("tests/test_a.py"), [first, "static conftest.store"]);
    assert_eq!(of("tests/api/test_b.py"), [second, "static conftest.store"]);
    assert_eq!(of("tests/api/v1/deep/test_c.py"), [second, "static conftest.store"]);
    assert_eq!(of("tests/web/test_d.py"), [first, "static conftest.store"]);
    // None there: it can be one of a plugin, so the call stays open.
    assert_eq!(of("other/test_e.py"), ["unresolved unresolved:save"]);
    assert_eq!(of("test_f.py"), ["unresolved unresolved:save"]);
}

#[test]
fn a_fixture_can_be_imported() {
    let made = r#"import pytest
from shop.store import Cache, Store


@pytest.fixture
def shelf():
    return Store()


@pytest.fixture(name="box")
def make_a_box():
    return Cache()


def helper():
    return Cache()
"#;
    for (import, parameter, found) in [
        ("from tests.made import shelf", "shelf", "static Store.save"),
        ("from .made import shelf", "shelf", "static Store.save"),
        ("from .made import shelf as rack", "rack", "static Store.save"),
        ("from .made import make_a_box", "box", "static Cache.save"),
    ] {
        for in_conftest in [false, true] {
            let test = format!("def test_it({parameter}):\n    {parameter}.save()\n");
            let (top, conftest) = match in_conftest {
                true => (test.clone(), format!("{import}\n")),
                false => (format!("{import}\n\n\n{test}"), String::new()),
            };
            let files = [
                SHOP,
                ("tests/__init__.py", ""),
                ("tests/made.py", made),
                ("tests/conftest.py", conftest.as_str()),
                ("tests/test_shop.py", top.as_str()),
            ];
            let mut calls = calls(&files, "test_shop.test_it");
            calls.retain(|call| !call.contains(" made."));
            assert_eq!(calls, [found], "{import} {in_conftest}");
        }
    }
    // What is no fixture is not given to a test.
    let files = [
        SHOP,
        ("tests/made.py", made),
        (
            "tests/test_shop.py",
            "from .made import helper\n\ndef test_it(helper):\n    helper.save()\n",
        ),
    ];
    assert_eq!(calls(&files, "test_shop.test_it"), ["unresolved unresolved:save"]);
}

#[test]
fn a_function_inside_a_test_uses_its_fixtures() {
    let file =
        "def test_it(store, make_order):\n    def inside(cache):\n        store.save()\n        cache.save()\n        \
                make_order('a').pay()\n    inside(1)\n";
    let found = ["static Order.pay", "static Store.save", "static make_order.make"];
    let mut calls = in_file(file, "test_it.inside");
    // What it is given itself is not asked for.
    assert_eq!(calls.pop().as_deref(), Some("unresolved unresolved:save"));
    assert_eq!(calls, found);
}

#[test]
fn what_another_decorator_gives_is_no_fixture() {
    for (decorator, parameters, asked) in [
        ("@pytest.mark.parametrize('store', [1, 2])", "store, cache", "cache"),
        ("@pytest.mark.parametrize('store, cache', [(1, 2)])", "store, cache", ""),
        (
            "@pytest.mark.parametrize(['store', 'cache'], [(1, 2)])",
            "store, cache, clock",
            "clock",
        ),
        ("@pytest.mark.parametrize(('store',), [(1,)])", "cache, store", "cache"),
        (
            "@pytest.mark.parametrize('store', [1], indirect=True)",
            "store",
            "store",
        ),
        (
            "@pytest.mark.parametrize('store,cache', [(1, 2)], indirect=['store'])",
            "store, cache",
            "store",
        ),
        ("@pytest.mark.parametrize(argnames='store', argvalues=[1])", "store", ""),
        ("@patch('shop.store.Store')", "store, cache", "cache"),
        ("@mock.patch.object(Store, 'save')", "store, cache", "cache"),
        ("@patch('a')\n@patch('b')", "store, cache, clock", "clock"),
        ("@patch('shop.store.Store', FakeStore)", "store", "store"),
        ("@patch('shop.store.Store', new=FakeStore)", "store", "store"),
        ("@patch.dict(os.environ, {'A': '1'})", "store", "store"),
        ("@given(store=st.integers())", "store, cache", "cache"),
        ("@pytest.mark.slow", "store", "store"),
        (
            "@pytest.mark.usefixtures('cache', \"clock\")",
            "store",
            "cache clock store",
        ),
    ] {
        let text = format!("{decorator}\ndef test_it({parameters}):\n    pass\n");
        let mut found: Vec<String> = facts("tests/test_shop.py", &text, fact::ASKS_FIXTURE)
            .iter()
            .map(|said| said.split(' ').nth(1).unwrap().to_string())
            .collect();
        found.sort();
        assert_eq!(found.join(" "), asked, "{decorator}");
    }
}

#[test]
fn who_asks_for_a_fixture() {
    let text = r#"import pytest

pytestmark = pytest.mark.usefixtures("everywhere")


def test_it(a, b=1, *args, c, d=2, **more): ...


def helper(not_asked): ...


@pytest.fixture
def made(e): ...


@pytest.mark.usefixtures("f")
class TestShop:
    def test_it(self, g): ...

    def helper(self, not_asked): ...

    async def test_later(self, h: int): ...

    @staticmethod
    def test_of_nobody(i): ...
"#;
    let of = |path: &str| {
        let found = facts(path, text, fact::ASKS_FIXTURE);
        let names = found.iter().map(|said| said.split(' ').nth(1).unwrap());
        let mut names: Vec<&str> = names.collect();
        names.sort();
        names.join(" ")
    };
    assert_eq!(of("tests/test_shop.py"), "a c e everywhere f g h i");
    // `test_connection(host)` of a program is no test.
    assert_eq!(of("shop/connections.py"), "e everywhere f");
}
