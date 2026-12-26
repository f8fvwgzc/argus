//! What a pack and an impact say of who uses a thing and which tests there are: what is so,
//! and no more than was looked at.
use argus_retrieve::*;
use argus_store::Store;

/// A graph of these files.
fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

/// A pack with one starting point.
fn pack(store: &Store, task: &str) -> String {
    pack_with(store, task, 3000)
}

fn pack_with(store: &Store, task: &str, budget: usize) -> String {
    let opts = PackOptions {
        budget,
        max_seeds: 1,
        ..PackOptions::default()
    };
    evidence_pack(store, task, &opts).unwrap().text
}

/// The sentences of a pack under `In short`.
fn in_short(text: &str) -> Vec<&str> {
    let after = text.split("\n## In short\n").nth(1).unwrap_or("");
    after.lines().take_while(|line| line.starts_with("- ")).collect()
}

/// The lines of an impact behind its title, without the last ones, which every answer has.
fn impact_of(store: &Store, name: &str) -> Vec<String> {
    impact_with(store, name, 3000)
}

fn impact_with(store: &Store, name: &str, budget: usize) -> Vec<String> {
    let last = name.rsplit('.').next().unwrap();
    let mut found = resolve_targets(store, last).unwrap();
    found.retain(|n| format!(".{}", n.qualified_name).ends_with(&format!(".{name}")));
    assert_eq!(found.len(), 1, "{name}: {found:?}");
    let ids = [found[0].id.clone()];
    let found = impact(store, &ids, &WalkOptions::default()).unwrap();
    let text = render_impact(&found, "", budget);
    let is_closing = |l: &&str| l.is_empty() || l.starts_with("services: ") || l.starts_with("commit ");
    text.lines()
        .skip(1)
        .filter(|l| !is_closing(l))
        .map(str::to_string)
        .collect()
}

const STAMPS: &str = "def stamp_book(book):\n    return book + 1\n";

const DESK: &str = "from app.stamps import stamp_book


def hand_out(book):
    return stamp_book(book)


def take_in(book):
    return stamp_book(book)
";

/// `count` tests that call `stamp_book`.
fn tests_of_stamps(count: usize) -> String {
    let test = |n| format!("def test_stamp_{n}():\n    assert stamp_book({n}) == {n} + 1\n\n");
    let tests: String = (0..count).map(test).collect();
    format!("from app.stamps import stamp_book\n\n{tests}")
}

#[test]
fn tests_take_no_place_of_the_code_that_uses_a_thing() {
    let tests = tests_of_stamps(210);
    let (_dir, store) = indexed(&[
        ("app/stamps.py", STAMPS),
        ("tests/test_stamps.py", &tests),
        ("web/desk.py", DESK),
    ]);
    let text = pack(&store, "fix `stamp_book`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `stamp_book` affects 2 symbol(s) in 1 file, directly.",
            "- Covered by at least 80 test(s) in 1 file.",
        ],
        "{text}"
    );
    assert!(
        text.contains("\nhop 1 web/desk.py: hand_out 4-5 at 5, take_in 8-9 at 9\n"),
        "{text}"
    );
    let found = impact_of(&store, "stamp_book");
    assert_eq!(
        found[..3],
        [
            "2 symbol(s) affected in 2 file(s), 2 service(s); at least 200 test(s).",
            "The walk stopped at 200 tests; more may reach it.",
            "## Affected code (2)",
        ],
        "{found:?}"
    );
    assert_eq!(found[3], "hop 1 web/desk.py: hand_out 4-5 at 5, take_in 8-9 at 9");
}

#[test]
fn a_function_with_many_tests_and_few_users_is_followed() {
    let stamps = "def add_ink(page):\n    return page + 1\n\n\ndef stamp_book(book):\n    return add_ink(book)\n";
    let tests = tests_of_stamps(70);
    let (_dir, store) = indexed(&[
        ("app/stamps.py", stamps),
        ("tests/test_stamps.py", &tests),
        ("web/desk.py", DESK),
    ]);
    let text = pack(&store, "fix `add_ink`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `add_ink` affects 3 symbol(s) in 2 files: 1 directly, 2 in 2 steps.",
            "- Covered by 70 test(s) in 1 file.",
        ],
        "{text}"
    );
}

/// `count` functions that call `stamp_book`.
fn users_of_stamps(count: usize) -> String {
    let user = |n| format!("def page_{n}(book):\n    return stamp_book(book)\n\n");
    let users: String = (0..count).map(user).collect();
    format!("from app.stamps import stamp_book\n\n{users}")
}

#[test]
fn that_a_walk_was_cut_is_said_however_short_the_answer_is() {
    let users = users_of_stamps(210);
    let (_dir, store) = indexed(&[("app/stamps.py", STAMPS), ("web/pages.py", &users)]);
    let id = resolve_targets(&store, "stamp_book").unwrap()[0].id.clone();
    let found = impact_with(&store, "stamp_book", 60);
    assert_eq!(
        found[..2],
        [
            "at least 200 symbol(s) affected in 2 file(s), 2 service(s); 0 test(s).",
            "The walk stopped at the node limit; more may be affected.",
        ],
        "{found:?}"
    );
    let steps = trace(&store, &id, false, &WalkOptions::default()).unwrap().unwrap();
    let text = render_trace(&steps, "", 60);
    assert!(
        text.contains("\nThe walk stopped at the node limit; more is reached than is listed.\n"),
        "{text}"
    );
}

/// `main` calls `report`, that `load_orders`, that `read_order`, that `read_line` and that `read_price`.
const STEPS: &str = "def read_price(text):
    return float(text)


def read_line(text):
    return read_price(text)


def read_order(text):
    return read_line(text)


def load_orders(text):
    return read_order(text)


def report(text):
    return load_orders(text)


def main():
    report(\"1\")
";

const STEPS_TEST: &str = "from app.steps import load_orders


def test_load_orders():
    assert load_orders(\"1\") == 1.0
";

#[test]
fn a_test_behind_the_last_step_is_told() {
    let (_dir, store) = indexed(&[("app/steps.py", STEPS), ("tests/test_steps.py", STEPS_TEST)]);
    let text = pack(&store, "fix `read_price`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `read_price` affects at least 2 symbol(s) in 1 file: 1 directly, 1 in 2 steps.",
            "- Covered by 1 test(s) in 1 file, in 4 steps.",
        ],
        "{text}"
    );
    assert!(
        text.contains("\n## Tests to run\ntests/test_steps.py: test_load_orders 4-5\n"),
        "{text}"
    );
    let found = impact_of(&store, "read_price");
    assert_eq!(
        found,
        [
            "at least 3 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s), the nearest in 4 steps.",
            "More lies behind the last step.",
            "## Affected code (3)",
            "hop 1 app/steps.py: read_line 5-6 at 6",
            "hop 2 app/steps.py: read_order 9-10",
            "hop 3 app/steps.py: load_orders 13-14",
            "## Tests to run (1)",
            "hop 4 tests/test_steps.py: test_load_orders 4-5",
        ]
    );
    // From the last but one everything is seen.
    let found = impact_of(&store, "report");
    assert_eq!(found[0], "1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).");
    let text = pack(&store, "fix `report`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `report` affects 1 symbol(s) in 1 file, directly.",
            "- The graph knows no test that reaches `report`.",
        ],
        "{text}"
    );
}

#[test]
fn a_test_behind_a_function_with_very_many_users_is_told() {
    let jobs: String = (0..60)
        .map(|n| format!("def job_{n}(text):\n    return read_amount(text)\n\n"))
        .collect();
    let (_dir, store) = indexed(&[
        (
            "app/core.py",
            "def parse_amount(text):\n    return float(text)\n\n\ndef read_amount(text):\n    return parse_amount(text)\n",
        ),
        ("app/jobs.py", &format!("from app.core import read_amount\n\n{jobs}")),
        (
            "tests/test_jobs.py",
            "from app.jobs import job_7\n\n\ndef test_job():\n    assert job_7(\"1\") == 1.0\n",
        ),
    ]);
    let text = pack(&store, "fix `parse_amount`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `parse_amount` affects at least 1 symbol(s) in 1 file, directly.",
            "- Covered by 1 test(s) in 1 file, in 3 steps.",
        ],
        "{text}"
    );
    let found = impact_of(&store, "parse_amount");
    assert_eq!(
        found[..2],
        [
            "at least 1 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s), the nearest in 3 steps.",
            "Not followed, as very many use it: read_amount app/core.py:5",
        ],
        "{found:?}"
    );
}

const STORE: &str = "class Store:
    def __init__(self, path):
        self.path = path

    def open_shelf(self, name):
        return [self.path, name]


class Base:
    def fetch_row(self, key):
        raise NotImplementedError


class Sqlite(Base):
    def fetch_row(self, key):
        return {\"key\": key}
";

const USES_STORE: &str = "from app.store import Base, Store


def make_store():
    return Store(\"shelf.db\")


def look_up(base: Base, key):
    return base.fetch_row(key)
";

#[test]
fn who_makes_an_object_uses_its_constructor() {
    let (_dir, store) = indexed(&[("app/store.py", STORE), ("app/desk.py", USES_STORE)]);
    let text = pack(&store, "fix `Store.__init__`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `Store.__init__` affects 1 symbol(s) in 1 file, directly.",
            "- The graph knows no test that reaches `Store.__init__`.",
        ],
        "{text}"
    );
    assert!(text.contains("\nhop 1 app/desk.py: make_store 4-5 at 5\n"), "{text}");
    // Another method of the class is not run by that.
    let text = pack(&store, "fix `Store.open_shelf`");
    let nobody = "- The graph knows no user of Store.open_shelf, and no other code of its language names it.";
    assert!(in_short(&text).contains(&nobody), "{text}");
}

#[test]
fn a_call_through_the_base_type_is_told_of_a_method() {
    let (_dir, store) = indexed(&[("app/store.py", STORE), ("app/desk.py", USES_STORE)]);
    let text = pack(&store, "fix `Sqlite.fetch_row`");
    assert_eq!(
        in_short(&text),
        [
            "- The graph knows no direct user of Sqlite.fetch_row, but 1 caller of `Base.fetch_row` may run it: \
             app/desk.py:9",
            "- No test was found that reaches `Sqlite.fetch_row`, but not all that may lead there is known.",
        ],
        "{text}"
    );
    // With a user of its own its number is no longer all.
    let own = "from app.store import Sqlite\n\n\ndef show_row(key):\n    return Sqlite().fetch_row(key)\n";
    let (_dir, store) = indexed(&[
        ("app/store.py", STORE),
        ("app/desk.py", USES_STORE),
        ("web/rows.py", own),
    ]);
    let text = pack(&store, "fix `Sqlite.fetch_row`");
    assert_eq!(
        in_short(&text)[..2],
        [
            "- Changing `Sqlite.fetch_row` affects at least 1 symbol(s) in 1 file, directly.",
            "- 1 caller of `Base.fetch_row` may run Sqlite.fetch_row too: app/desk.py:9",
        ],
        "{text}"
    );
    let found = impact_of(&store, "Sqlite.fetch_row");
    assert_eq!(
        found[..2],
        [
            "at least 1 symbol(s) affected in 2 file(s), 2 service(s); 0 test(s).",
            "1 caller(s) of `Base.fetch_row` may run this one: look_up app/desk.py:9",
        ],
        "{found:?}"
    );
}

#[test]
fn a_call_whose_target_is_not_known_can_be_one_more_user() {
    let pages = "from app.store import Sqlite


def show_row(key):
    return Sqlite().fetch_row(key)


def show_any(source, key):
    return source.fetch_row(key)
";
    let (_dir, store) = indexed(&[("app/store.py", STORE), ("web/pages.py", pages)]);
    let text = pack(&store, "fix `Sqlite.fetch_row`");
    let says = "- Changing `Sqlite.fetch_row` affects at least 1 symbol(s) in 1 file, directly.";
    assert_eq!(in_short(&text)[0], says, "{text}");
}

#[test]
fn what_names_a_thing_and_means_another_is_told_so() {
    let shelves = "class Shelf:
    def count_books(self):
        return 1


class Cellar:
    def count_books(self):
        return 2


def books_in_cellar(cellar: Cellar):
    return cellar.count_books()
";
    let (_dir, store) = indexed(&[("app/shelves.py", shelves)]);
    let text = pack(&store, "fix `Shelf.count_books`");
    assert_eq!(
        in_short(&text)[0],
        "- The graph knows no user of Shelf.count_books, and what names `count_books` is linked to something else of \
         that name.",
        "{text}"
    );
}

#[test]
fn several_things_of_one_name_share_a_sentence() {
    let clients = "class Client:
    def open_bank(self):
        return 1


class Embedded:
    def open_bank(self):
        return 2
";
    let pages = "def show_bank(client):\n    client.open_bank()\n\n\ndef hide_bank(client):\n    client.open_bank()\n";
    let (_dir, store) = indexed(&[("app/clients.py", clients), ("web/pages.py", pages)]);
    let text = evidence_pack(&store, "`open_bank` is slow", &PackOptions::default())
        .unwrap()
        .text;
    let says = "- The graph knows no user of Client.open_bank or Embedded.open_bank, but the name `open_bank` is also \
                in 1 file: web/pages.py:2";
    assert_eq!(in_short(&text)[0], says, "{text}");
}

#[test]
fn what_only_a_test_fills_is_not_affected() {
    let names = "def clean_name(name):\n    return name.strip()\n\n\ndef greet(name):\n    return clean_name(name)\n";
    let report = "def list_customers(db):\n    return db.execute(\"SELECT name FROM customers\")\n";
    let test = "from app.names import clean_name


def test_clean_name(db):
    db.execute(\"INSERT INTO customers (name) VALUES ('a')\")
    assert clean_name(' a') == 'a'
";
    let (_dir, store) = indexed(&[
        ("app/names.py", names),
        ("app/report.py", report),
        ("tests/test_names.py", test),
    ]);
    let text = pack(&store, "fix `clean_name`");
    assert!(!text.contains("customers"), "{text}");
    let found = impact_of(&store, "clean_name");
    assert_eq!(
        found,
        [
            "1 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s).",
            "## Affected code (1)",
            "hop 1 app/names.py: greet 5-6 at 6",
            "## Tests to run (1)",
            "hop 1 tests/test_names.py: test_clean_name 4-6",
        ]
    );
}

#[test]
fn how_many_users_are_a_guess_is_told() {
    let rates = "def rate_of(country):\n    return 1\n";
    // Nothing says where `rate_of` comes from: that there is one of that name is all.
    let guess = "def show_rate(country):\n    return rate_of(country)\n";
    let sure = "from app.rates import rate_of\n\n\ndef print_rate(country):\n    return rate_of(country)\n";
    let test = "def test_rate():\n    assert rate_of(\"de\") == 1\n";
    let (_dir, store) = indexed(&[
        ("app/rates.py", rates),
        ("app/guess.py", guess),
        ("app/sure.py", sure),
        ("tests/test_rates.py", test),
    ]);
    let text = pack(&store, "fix `rate_of`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `rate_of` affects 2 symbol(s) in 2 files, directly; 1 of them matched by name only.",
            "- Covered by 1 test(s) in 1 file, matched by name only.",
        ],
        "{text}"
    );
}

#[test]
fn a_function_that_only_tests_use_is_told_so() {
    let rust = "pub fn run_filtered(args: &[String]) {
    let _ = args.len();
}

pub fn keep_errors(line: &str) -> bool {
    line.contains(\"error\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_kept() {
        assert!(keep_errors(\"error: no\"));
    }
}
";
    let main = "mod filters;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    filters::run_filtered(&args);
    let checks: Vec<fn(&str) -> bool> = make(filters::keep_errors);
}
";
    let (_dir, store) = indexed(&[("src/filters.rs", rust), ("src/main.rs", main)]);
    let text = pack(&store, "fix `keep_errors`");
    assert_eq!(
        in_short(&text),
        [
            "- Only tests are known to use keep_errors, but the name `keep_errors` is also in 1 file: src/main.rs:6",
            "- Covered by 1 test(s) in 1 file.",
        ],
        "{text}"
    );
    let lone = "def only_tested(text):\n    return text[::-1]\n";
    let test = "from app.lone import only_tested\n\n\ndef test_turns():\n    assert only_tested(\"ab\") == \"ba\"\n";
    let (_dir, store) = indexed(&[("app/lone.py", lone), ("tests/test_lone.py", test)]);
    let text = pack(&store, "fix `only_tested`");
    assert_eq!(
        in_short(&text),
        [
            "- Only tests are known to use only_tested, and no other code of its language names it.",
            "- Covered by 1 test(s) in 1 file.",
        ],
        "{text}"
    );
}

#[test]
fn a_user_of_two_shared_parts_is_counted_for_both() {
    let shared = "def fetch_page(url):\n    return url\n\n\ndef store_page(url, text):\n    return (url, text)\n";
    let jobs: String = (10..35)
        .map(|n| format!("def job_{n}(url):\n    return store_page(url, fetch_page(url))\n\n"))
        .collect();
    let jobs = format!("from app.shared import fetch_page, store_page\n\n{jobs}");
    let (_dir, store) = indexed(&[("app/shared.py", shared), ("jobs/all.py", &jobs)]);
    let opts = PackOptions {
        max_seeds: 2,
        ..PackOptions::default()
    };
    let text = evidence_pack(&store, "`fetch_page` and `store_page` are slow", &opts)
        .unwrap()
        .text;
    let users = text.split("\n## Used by").nth(1).unwrap().split("\n\n").next().unwrap();
    assert!(
        users.contains("\nand 20 more that use fetch_page directly\n"),
        "{users}"
    );
    assert!(
        users.contains("\nand 20 more that use store_page directly\n"),
        "{users}"
    );
}

const STAMP_FIXTURES: &str = "import pytest

from app.stamps import stamp_book


@pytest.fixture
def stamped():
    return stamp_book(1)


def stamped_twice():
    return stamp_book(stamp_book(1))


class Stamper:
    def stamp(self, book):
        return stamp_book(book)
";

const STAMP_TESTS: &str = "from app.stamps import stamp_book
from tests.conftest import Stamper, stamped_twice


def test_a_book():
    assert stamp_book(1) == 2


def test_a_fixture(stamped):
    assert stamped == 2


def test_a_helper():
    assert stamped_twice() == 3


def test_a_fake(open_desk):
    assert open_desk(Stamper()) == 2


def main():
    test_a_book()
";

#[test]
fn what_only_serves_tests_is_no_test_to_run() {
    let (_dir, store) = indexed(&[
        ("app/stamps.py", STAMPS),
        ("tests/conftest.py", STAMP_FIXTURES),
        ("tests/test_stamps.py", STAMP_TESTS),
    ]);
    let text = pack(&store, "fix `stamp_book`");
    assert_eq!(
        in_short(&text),
        [
            "- Only tests are known to use stamp_book, and no other code of its language names it.",
            "- Covered by 5 test(s) in 1 file.",
        ],
        "{text}"
    );
    // A function called `test_…` is a test, also when a `main` calls it besides.
    let tests =
        "\n## Tests to run\ntests/test_stamps.py: test_a_book 5-6, main 21-22, test_a_fixture 9-10 and 2 more\n";
    assert!(text.contains(tests), "{text}");
    assert!(!text.contains("conftest.py"), "{text}");
    // Who changes the function has to change what uses it in the tests as well.
    let found = impact_of(&store, "stamp_book");
    assert_eq!(
        found,
        [
            "0 symbol(s) affected in 1 file(s), 1 service(s); 5 test(s).",
            "## Tests to run (5)",
            "hop 1 tests/test_stamps.py: test_a_book 5-6",
            "hop 2 tests/test_stamps.py: main 21-22, test_a_fake 17-18, test_a_fixture 9-10, test_a_helper 13-14",
            "## Test code that uses it and is no test (3)",
            "hop 1 tests/conftest.py: Stamper.stamp 16-17 at 17, stamped 6-8 at 8, stamped_twice 11-12 at 12",
        ]
    );
}

#[test]
fn tests_behind_a_fixture_of_the_last_step_are_told() {
    let fixtures = "import pytest

from app.steps import read_order


@pytest.fixture
def order():
    return read_order(\"1\")


@pytest.fixture
def paid_order(order):
    return order + 1
";
    let tests = "def test_a_paid_order(paid_order):\n    assert paid_order == 2\n";
    let (_dir, store) = indexed(&[
        ("app/steps.py", STEPS),
        ("tests/conftest.py", fixtures),
        ("tests/test_orders.py", tests),
    ]);
    let found = impact_of(&store, "read_price");
    assert_eq!(
        found[5..],
        [
            "hop 3 app/steps.py: load_orders 13-14",
            "## Tests to run (1)",
            "hop 5 tests/test_orders.py: test_a_paid_order 1-2",
            "## Test code that uses it and is no test (2)",
            "hop 3 tests/conftest.py: order 6-8",
            "hop 4 tests/conftest.py: paid_order 11-13",
        ],
        "{found:?}"
    );
}

#[test]
fn what_a_guess_rests_on_is_told_in_a_pack_too() {
    let export = "from abc import ABC, abstractmethod


class Exporter(ABC):
    @abstractmethod
    def write_rows(self, rows): ...


class CsvExporter(Exporter):
    def write_rows(self, rows):
        return str(rows)

    @property
    def suffix(self):
        return '.csv'
";
    let report = "from shop.export import Exporter


def report(exporter: Exporter, rows):
    return exporter.write_rows(rows)


def name(exporter):
    return 'report' + exporter.suffix
";
    let test = "from shop.report import report


def test_report():
    assert report(None, [])
";
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/export.py", export),
        ("shop/report.py", report),
        ("tests/test_report.py", test),
    ]);
    let text = pack(&store, "Fix `CsvExporter.write_rows`");
    assert_eq!(
        in_short(&text),
        [
            "- Changing `CsvExporter.write_rows` affects 1 symbol(s) in 1 file, directly; through a base type.",
            "- Covered by 1 test(s) in 1 file, through a base type.",
        ]
    );
    // Nobody is known to read a property where the type of the object is not written.
    let text = pack(&store, "Fix `CsvExporter.suffix`");
    assert_eq!(
        in_short(&text)[0],
        "- CsvExporter.suffix is a property, and the graph knows no reader of it, but the name `suffix` is also in 1 \
         file: shop/report.py:9"
    );
}
