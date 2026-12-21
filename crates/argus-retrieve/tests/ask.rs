//! Questions answered from the graph: on the mixed fixture, and on a small
//! repository whose files hold the things a graph does not see.
use argus_retrieve::ask::{ask, render_answer, Answer, AskOptions, Form, Found, Refused, EXAMPLES};
use argus_retrieve::ontology::Certainty;
use argus_retrieve::{index_repo, is_current, IndexOptions};
use argus_store::Store;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
}

fn polyglot() -> Repo {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot");
    indexed(tempfile::tempdir().unwrap(), root)
}

/// A repository of these files.
fn repo(files: &[(&str, &str)]) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    indexed(dir, root)
}

fn indexed(dir: tempfile::TempDir, root: PathBuf) -> Repo {
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    Repo { _dir: dir, root, store }
}

impl Repo {
    fn options(&self) -> AskOptions {
        AskOptions {
            root: Some(self.root.clone()),
            // Not the two seconds of a person: a busy machine must not change a test.
            time: Duration::from_secs(60),
            ..AskOptions::default()
        }
    }

    fn ask_with(&self, question: &str, opts: &AskOptions) -> Answer {
        ask(&self.store, question, opts).unwrap()
    }

    fn ask(&self, question: &str) -> Found {
        match self.ask_with(question, &self.options()) {
            Answer::Given(found) => *found,
            Answer::Refused(no) => panic!("{question}: {}", no.reason),
        }
    }

    fn refused(&self, question: &str) -> Refused {
        match self.ask_with(question, &self.options()) {
            Answer::Refused(no) => no,
            Answer::Given(found) => panic!("{question}: {}", found.headline),
        }
    }
}

/// The rows of one certainty as `text path:line`, over all groups.
fn rows(a: &Found, certainty: Certainty) -> Vec<String> {
    a.groups
        .iter()
        .filter(|g| g.certainty == certainty)
        .flat_map(|g| &g.rows)
        .map(|r| format!("{} {}:{}", r.text, r.path, r.line))
        .collect()
}

const CERTAIN: Certainty = Certainty::Certain;
const MAYBE: Certainty = Certainty::Maybe;
const UNKNOWN: Certainty = Certainty::Unknown;

#[test]
fn who_calls_is_answered_with_the_line_of_each_call() {
    let r = polyglot();
    let a = r.ask("who calls insert_order?");
    assert_eq!(a.form, Form::Callers);
    assert_eq!(
        a.understood,
        "Who calls or uses `insert_order` (function, orders_api/repo.py:13)"
    );
    assert_eq!(a.headline, "`insert_order` has 1 caller: `create_order`.");
    assert_eq!(
        rows(&a, CERTAIN),
        ["create_order calls insert_order orders_api/routes.py:13"]
    );
    assert_eq!(a.groups.len(), 1, "no group is empty: {:?}", a.groups);
    let row = &a.groups[0].rows[0];
    assert_eq!(
        (row.name.as_str(), row.via.as_str(), row.chain.len()),
        ("orders_api.routes.create_order", "calls", 0)
    );
    // The id of a row is a target.
    let next = AskOptions {
        target: Some(row.id.clone()),
        ..r.options()
    };
    let Answer::Given(next) = r.ask_with("who calls `that`", &next) else {
        panic!("the row can be asked about")
    };
    assert!(next.understood.contains("`create_order`"), "{}", next.understood);
    assert!(a.index.files == 17 && a.index.at > 0 && a.index.fresh);
}

#[test]
fn a_guess_is_a_group_of_its_own_and_its_chain_shows_where_it_is() {
    let a = polyglot().ask("who calls create_order");
    assert_eq!(
        a.headline,
        "`create_order` has at least 2 callers: `test_create_order` and `POST /orders`. 1 more may be one, matched by \
         its name only: `createOrder`. 1 of them is in tests."
    );
    let guess = a.groups.iter().find(|g| g.certainty == MAYBE).unwrap();
    assert_eq!(guess.title, "Through an endpoint or a queue, matched by name only");
    let chain: Vec<(&str, Certainty)> = guess.rows[0]
        .chain
        .iter()
        .map(|s| (s.text.as_str(), s.certainty))
        .collect();
    assert_eq!(
        chain,
        [
            ("createOrder sends a request to POST /orders", MAYBE),
            ("create_order handles POST /orders", CERTAIN)
        ]
    );
}

#[test]
fn a_change_is_followed_over_services_and_data_is_kept_apart() {
    let r = polyglot();
    let a = r.ask("what breaks if insert_order changes");
    assert_eq!(a.form, Form::Impact);
    let title = |t: &str| a.groups.iter().find(|g| g.title == t).map(|g| g.rows.len());
    assert_eq!(title("Depends on it directly"), Some(1));
    assert_eq!(title("Tests to run"), Some(1));
    assert_eq!(title("Endpoints"), Some(1));
    assert_eq!(title("Tables and queues"), Some(1));
    assert_eq!(
        title("Reads a table, or takes a message, that is written on the way"),
        Some(3)
    );
    assert!(
        a.headline
            .starts_with("A change of `insert_order` affects at least 1 place in the code, 1 test, 1 endpoint and"),
        "{}",
        a.headline
    );
    // A table: who reads it and who writes it.
    let t = r.ask("what is affected if table orders changes");
    let direct = t.groups.iter().find(|g| g.title == "Depends on it directly").unwrap();
    let texts: Vec<&str> = direct.rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts.len(), 2);
    assert!(texts.contains(&"find_order reads orders") && texts.contains(&"insert_order writes orders"));
}

#[test]
fn endpoints_tables_tests_and_services_have_their_forms() {
    let r = polyglot();
    let a = r.ask("which endpoints use table orders");
    assert_eq!(
        a.headline,
        "At least 2 endpoints use `orders`: `POST /orders` and `GET /orders/{}`. 2 more may, over a link that was \
         matched by name only: `GET /api/orders/{}` and `POST /api/orders`."
    );
    assert_eq!(a.groups[0].rows[0].chain.len(), 3);
    assert_eq!(
        r.ask("which endpoints write orders").headline,
        "At least 1 endpoint writes `orders`: `POST /orders`. 1 more may, over a link that was matched by name only: \
         `POST /api/orders`."
    );
    let a = r.ask("which tables does POST /orders use");
    assert_eq!(a.headline, "`POST /orders` uses 1 table: `orders`.");
    assert_eq!(
        rows(&a, CERTAIN),
        ["writes orders, nearest in insert_order orders_api/repo.py:17"]
    );
    let a = r.ask("which tests cover insert_order");
    assert_eq!(a.headline, "`insert_order` is covered by 1 test: `test_create_order`.");
    let a = r.ask("what depends on service orders_api");
    assert_eq!(
        a.headline,
        "At least 1 service depends on `orders_api`: `notifier`. `web_gateway` may too, matched by a name, an \
         address or a table only."
    );
    let a = r.ask("who writes table orders");
    assert_eq!(a.headline, "`orders` has 1 writer: `insert_order`.");
    let a = r.ask("who reads or writes orders");
    assert_eq!(a.headline, "`orders` has 2 users: `find_order` and `insert_order`.");
}

#[test]
fn a_path_is_shown_step_by_step_and_a_missing_one_is_not_called_impossible() {
    let r = polyglot();
    let a = r.ask("how does createOrder reach sendEmail");
    assert_eq!(a.form, Form::Path);
    assert_eq!(
        a.headline,
        "`createOrder` may reach `sendEmail` in 6 steps, through `POST /orders`, `create_order`, \
         `publish_order_created`, `order.created` and `handleOrderCreated`. One of the steps was matched by name only."
    );
    assert_eq!(a.groups[0].rows.len(), 6);
    assert_eq!(a.groups[0].rows[5].chain.len(), 6);
    let a = r.ask("path from sendEmail to create_order");
    assert_eq!(
        a.headline,
        "The graph knows no way from `sendEmail` to `create_order`. The other way round there is one: `create_order` \
         reaches `sendEmail`."
    );
    assert!(a.groups.is_empty());
}

#[test]
fn things_are_counted_and_listed() {
    let r = polyglot();
    assert_eq!(
        r.ask("how many symbols").headline,
        "The graph holds 29 symbols: 18 functions, 4 methods, 4 classes and 3 interfaces. 2 of them are in test code."
    );
    let files = r.ask("how many files are there");
    assert_eq!(files.headline, "17 files are indexed: 8 typescript, 7 python, 2 json.");
    assert!(files.groups.is_empty(), "a count lists nothing");
    let a = r.ask("list tables");
    assert_eq!(a.headline, "The graph knows 2 tables: `customers` and `orders`.");
    assert!(rows(&a, CERTAIN)[1].starts_with("orders orders_api/repo.py:"));
    let opts = AskOptions { rows: 5, ..r.options() };
    let Answer::Given(a) = r.ask_with("list functions", &opts) else {
        panic!()
    };
    assert_eq!((a.groups[0].rows.len(), a.groups[0].more), (5, 17));
}

#[test]
fn a_name_alone_gets_its_card() {
    let a = polyglot().ask("create_order");
    assert_eq!(a.form, Form::Card);
    let titles: Vec<&str> = a.groups.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(titles[0], "What it is");
    assert!(titles.contains(&"Uses: Calls") && titles.contains(&"Tests: Tests that reach it through calls"));
    assert!(
        a.headline
            .starts_with("`create_order` is a function in orders_api/routes.py:10. Its comment says: Create an"),
        "{}",
        a.headline
    );
}

#[test]
fn what_fits_no_form_is_refused_with_the_forms() {
    let r = polyglot();
    for q in [
        "why is the order service slow",
        "fix create_order",
        "",
        "who calls create order",
    ] {
        let no = r.refused(q);
        assert_eq!(no.forms, EXAMPLES, "{q}");
        assert!(
            no.reason.starts_with("This question fits none of the fixed forms"),
            "{q}: {}",
            no.reason
        );
    }
    let no = r.refused("who calls create_ordr");
    assert!(
        no.reason.starts_with("Nothing in the graph is called `create_ordr`."),
        "{}",
        no.reason
    );
    assert!(
        r.refused("who calls create_orde")
            .candidates
            .iter()
            .any(|c| c.name.ends_with("create_order")),
        "names that are close are offered"
    );
    // A form about tables is not answered about something else.
    let no = r.refused("who writes create_order");
    assert_eq!(
        no.reason,
        "`create_order` is a function, and this form asks about tables and queues."
    );
    assert!(no.candidates.is_empty(), "a function is no choice here");
}

#[test]
fn the_same_question_gets_the_same_bytes() {
    let r = polyglot();
    for q in [
        "create_order",
        "what breaks if orders_api/repo.py changes",
        "who calls render",
    ] {
        let first = r.ask_with(q, &r.options());
        for _ in 0..3 {
            let again = r.ask_with(q, &r.options());
            assert_eq!(
                serde_json::to_string(&first).unwrap(),
                serde_json::to_string(&again).unwrap()
            );
            assert_eq!(render_answer(&first), render_answer(&again));
        }
    }
}

#[test]
fn a_table_of_the_same_name_makes_no_certain_dependency() {
    let r = repo(&[
        (
            "app/read.py",
            "def rows(cur):\n    cur.execute(\"SELECT id FROM threads\")\n",
        ),
        (
            "checks/fill.py",
            "def fill(cur):\n    cur.execute(\"INSERT INTO threads VALUES (1)\")\n",
        ),
        (
            "bench/run.py",
            "from app.read import rows\n\n\ndef main(cur):\n    rows(cur)\n",
        ),
    ]);
    let a = r.ask("what does service app depend on");
    assert!(
        a.headline
            .starts_with("The graph knows no service that `app` certainly depends on. It may depend on `checks`"),
        "{}",
        a.headline
    );
    // A chain is as sure as its weakest step.
    let a = r.ask("what does service bench depend on");
    assert!(
        a.headline
            .starts_with("`bench` depends on at least 1 service: `app`. It may also depend on `checks`"),
        "{}",
        a.headline
    );
}

/// What no edge says: an attribute read, a name in a string, an object of
/// unknown type, two things of one name, a name bound by an import from
/// elsewhere, a doc string.
fn blind_spots() -> Repo {
    repo(&[
        (
            "shop/cart.py",
            r#"class Cart:
    """Holds items. See total."""

    @property
    def weight(self):
        return 1

    def settle(self):
        return self.close_all()

    def close_all(self):
        return 2


def load(path):
    return path


class Basket(Cart):
    def settle(self):
        return 3
"#,
        ),
        (
            "shop/use.py",
            r#"from yaml import load
from shop import cart

HANDLERS = {"settle": "settle"}


def weigh(thing):
    # weight is in grams
    return thing.weight


def end(thing):
    return thing.settle()


def read():
    return load("x")


def base(cart_: cart.Cart):
    return cart_.settle()
"#,
        ),
        (
            "shop/tests/conftest.py",
            "import pytest\nfrom shop.cart import load\n\n\n@pytest.fixture\ndef ready():\n    return load(\"a\")\n",
        ),
        (
            "shop/tests/test_ready.py",
            "def test_it(ready):\n    assert ready\n\n\ndef test_other():\n    assert True\n",
        ),
        (
            "shop/sql.py",
            "import sqlite3\n\n\ndef names(fq_table):\n    return f\"SELECT 1 FROM {fq_table('carts')}\"\n\n\ndef direct(cur):\n    cur.execute(\"SELECT id FROM carts\")\n",
        ),
    ])
}

#[test]
fn a_go_call_of_another_repository_is_no_call_of_the_name_here() {
    let cart = "package cart\n\nimport (\n\t\"net/http/httptest\"\n\n\t\"example.com/shop/server\"\n\t\"example.org/clock\"\n)\n\n\
                func Real() { server.NewServer() }\n\nfunc Other() { httptest.NewServer(nil) }\n\nfunc Third() { clock.NewServer() }\n\n\
                func Open(c Maker) { c.NewServer() }\n";
    let server = "package server\n\nfunc NewServer() {}\n\ntype Maker struct{}\n\nfunc (m Maker) NewServer() {}\n";
    let with_module = [
        ("go.mod", "module example.com/shop\n"),
        ("cart/cart.go", cart),
        ("server/server.go", server),
    ];
    let a = repo(&with_module).ask("who calls `server.NewServer`");
    assert_eq!(rows(&a, CERTAIN), ["Real calls NewServer cart/cart.go:10"], "{a:#?}");
    let unknown = rows(&a, UNKNOWN).join("\n");
    assert!(unknown.contains("Open calls NewServer"), "{unknown}");
    assert!(
        !unknown.contains("Other calls") && !unknown.contains("Third calls"),
        "{unknown}"
    );

    // Without a `go.mod` nobody knows whose `example.org/clock` is.
    let a = repo(&with_module[1..]).ask("who calls `server.NewServer`");
    let unknown = rows(&a, UNKNOWN).join("\n");
    assert!(!unknown.contains("Other calls"), "{unknown}");
    assert!(unknown.contains("Third calls"), "{unknown}");
}

#[test]
fn a_use_without_a_link_is_shown_as_unknown_and_never_as_nothing() {
    let r = blind_spots();
    let a = r.ask("who calls Cart.weight");
    assert!(
        a.headline.starts_with("The graph knows no ") && a.headline.ends_with(" names it without a link."),
        "{}",
        a.headline
    );
    assert_eq!(
        rows(&a, UNKNOWN),
        ["return thing.weight shop/use.py:9"],
        "not the comment"
    );
    assert_eq!(rows(&a, CERTAIN).len() + rows(&a, MAYBE).len(), 0);

    // Two things are called `settle`: a call on a thing of unknown type is neither's.
    let a = r.ask("who calls `Cart.settle`");
    let unknown = rows(&a, UNKNOWN);
    assert!(unknown.iter().any(|u| u.contains("shop/use.py:13")), "{a:#?}");
    assert!(unknown.iter().any(|u| u.starts_with("HANDLERS")), "{unknown:?}");
    assert!(!a.headline.contains("nothing"), "{}", a.headline);
}

#[test]
fn a_name_from_a_library_is_not_the_one_of_this_repository() {
    let a = blind_spots().ask("who calls load");
    let all: Vec<String> = [CERTAIN, MAYBE, UNKNOWN].iter().flat_map(|c| rows(&a, *c)).collect();
    assert!(all.iter().all(|r| !r.contains("shop/use.py")), "yaml's load: {all:?}");
    assert!(all.iter().any(|r| r.contains("shop/tests/conftest.py:7")), "{all:?}");
}

#[test]
fn a_test_that_takes_a_fixture_is_named_beside_the_fixture() {
    let a = blind_spots().ask("which tests cover load");
    let group = a
        .groups
        .iter()
        .find(|g| g.title == "Tests that take a fixture which reaches it")
        .unwrap();
    assert_eq!(group.certainty, UNKNOWN);
    assert_eq!(group.rows.len(), 1);
    assert_eq!(group.rows[0].text, "test_it takes the fixture ready");
    assert!(
        a.headline.contains("1 test takes a fixture that reaches it."),
        "{}",
        a.headline
    );
}

#[test]
fn a_model_of_a_table_is_not_its_user() {
    let r = repo(&[(
        "app/models.py",
        r#"from sqlalchemy.orm import DeclarativeBase


class Base(DeclarativeBase):
    pass


class Order(Base):
    """One order."""

    __tablename__ = "orders"


def count(cur):
    cur.execute("SELECT count(*) FROM orders")
"#,
    )]);
    let a = r.ask("who uses table orders");
    assert!(
        a.headline.starts_with("`orders` has 1 user: `count`."),
        "{}",
        a.headline
    );
    let model = a.groups.iter().find(|g| g.title == "Its model").unwrap();
    assert_eq!(model.rows[0].text, "Order is a model of orders");
}

#[test]
fn a_function_that_is_handed_on_or_registered_is_not_called_unused() {
    let r = repo(&[
        (
            "jobs/work.py",
            r#"import click


def step():
    return 1


def start(pool):
    return pool.submit(step)


@click.command("run")
def run_all():
    return 2


def alone():
    return 3
"#,
        ),
        (
            "jobs/tests/test_work.py",
            "from jobs.work import start\n\n\ndef test_start(pool):\n    assert start(pool)\n",
        ),
    ]);
    let a = r.ask("which tests cover step");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `step`. 1 test reaches code that hands it on without calling it."
    );
    assert_eq!(
        rows(&a, MAYBE),
        ["test_start reaches start, which hands it on jobs/tests/test_work.py:4"]
    );
    let a = r.ask("what breaks if run_all changes");
    assert!(
        a.notes
            .iter()
            .any(|n| n.starts_with("`run_all` is registered by `@click.command(\"run\")`.")),
        "{:?}",
        a.notes
    );
    assert_eq!(
        a.headline,
        "The graph knows nothing that depends on `run_all`. Something outside the graph may call it: it is registered \
         by a decorator."
    );
    let a = r.ask("who calls alone");
    assert_eq!(a.headline, "The graph knows no caller of `alone`.");
    assert!(a.notes.iter().any(|n| n.contains("has no caller in the code")));
}

#[test]
fn a_test_behind_a_call_without_a_target_is_not_left_out() {
    // What `x` is stands nowhere, and two functions have the name.
    let local =
        |name: &str| format!("def {name}(x):\n    def pick(k):\n        return x[k]\n\n    return x.pick(1)\n\n\n");
    let r = repo(&[
        ("app/facts.py", &format!("{}{}", local("first"), local("second"))),
        (
            "app/tests/test_facts.py",
            "from app.facts import second\n\n\ndef test_second():\n    assert second([1, 2])\n",
        ),
    ]);
    let several = r.ask("which tests cover pick");
    let second = several.candidates.iter().find(|c| c.line > 5).expect("two meanings");
    let options = AskOptions {
        target: Some(second.id.clone()),
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("which tests cover pick", &options) else {
        panic!("not answered");
    };
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `second.pick`. 2 calls with this name outside the tests have no known \
         target; 1 test reaches such a call."
    );
    let group = a
        .groups
        .iter()
        .find(|g| g.title == "Tests that reach such a call")
        .unwrap();
    assert!(group.rows[0].text.starts_with("test_second reaches second"));
    assert_eq!(group.certainty, UNKNOWN);
}

#[test]
fn a_table_named_by_a_helper_is_said_to_have_no_link() {
    let r = blind_spots();
    let a = r.ask("who reads table carts");
    assert_eq!(
        a.headline,
        "`carts` has at least 1 reader: `direct`. 1 more line of the source names it without a link."
    );
    assert_eq!(
        rows(&a, UNKNOWN),
        ["return f\"SELECT 1 FROM {fq_table('carts')}\" shop/sql.py:5"]
    );
    let a = r.ask("which tables does names use");
    assert_eq!(
        a.headline,
        "The graph knows no table that `names` uses. Code on the way also names `carts`, without a link that says how."
    );
}

#[test]
fn a_name_with_several_meanings_is_asked_back_and_a_target_decides() {
    let r = blind_spots();
    let a = r.ask("who calls settle");
    assert_eq!(a.headline, "`settle` names 2 things. Choose the one you mean.");
    assert!(a.groups.is_empty());
    let names: Vec<&str> = a.candidates.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["shop.cart.Basket.settle", "shop.cart.Cart.settle"]);
    let opts = AskOptions {
        target: Some(a.candidates[0].id.clone()),
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("who calls settle", &opts) else {
        panic!()
    };
    assert!(a.understood.contains("`Basket.settle`"), "{}", a.understood);
    // Two names, both open: two ids.
    let a = r.ask("how does settle reach settle");
    assert!(a.groups.is_empty() && a.candidates.len() == 2);
    let gone = AskOptions {
        target: Some("0000000000000000".into()),
        ..r.options()
    };
    let Answer::Refused(no) = r.ask_with("who calls settle", &gone) else {
        panic!()
    };
    assert!(no.reason.contains("is not in the graph any more"), "{}", no.reason);
}

#[test]
fn without_the_files_the_answer_says_what_was_not_searched() {
    let r = blind_spots();
    let opts = AskOptions {
        root: None,
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("who calls Cart.weight", &opts) else {
        panic!()
    };
    assert!(
        a.notes
            .iter()
            .any(|n| n.starts_with("The text of the files was not searched")),
        "{:?}",
        a.notes
    );
}

#[test]
fn an_answer_that_runs_out_of_time_says_so() {
    let r = polyglot();
    let opts = AskOptions {
        time: Duration::ZERO,
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("what breaks if insert_order changes", &opts) else {
        panic!()
    };
    assert!(
        a.notes
            .iter()
            .any(|n| n == "The search stopped early, so this is not everything."),
        "{:?}",
        a.notes
    );
    assert!(
        a.headline
            .ends_with(" The search stopped early, so this is not everything."),
        "{}",
        a.headline
    );
}

#[test]
fn a_changed_file_is_seen_without_an_index_run() {
    let r = repo(&[("a.py", "def f():\n    return 1\n")]);
    assert!(is_current(&r.store, &r.root).unwrap());
    // Touched with the same bytes: still the same.
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    let touch = |path: &str| {
        let f = std::fs::File::options().write(true).open(r.root.join(path)).unwrap();
        f.set_modified(later).unwrap();
    };
    touch("a.py");
    assert!(is_current(&r.store, &r.root).unwrap());
    std::fs::write(r.root.join("a.py"), "def f():\n    return 2\n").unwrap();
    touch("a.py");
    assert!(!is_current(&r.store, &r.root).unwrap());
    std::fs::write(r.root.join("a.py"), "def f():\n    return 1\n").unwrap();
    std::fs::write(r.root.join("b.py"), "def g():\n    return 1\n").unwrap();
    touch("b.py");
    assert!(!is_current(&r.store, &r.root).unwrap(), "a new file");
    std::fs::remove_file(r.root.join("b.py")).unwrap();
    std::fs::remove_file(r.root.join("a.py")).unwrap();
    assert!(!is_current(&r.store, &r.root).unwrap(), "a file that is gone");
    let stale = AskOptions {
        fresh: false,
        ..r.options()
    };
    let Answer::Refused(no) = r.ask_with("where is f defined", &stale) else {
        panic!()
    };
    assert_eq!(
        no.reason,
        "Every file of this repository is gone since it was indexed. Index it again to ask about it."
    );
}

/// Right after an edit the graph is the one from before it for some seconds.
#[test]
fn a_name_that_is_not_found_may_be_a_new_one_when_files_have_changed() {
    let r = repo(&[("a.py", "def f():\n    return 1\n")]);
    let reason = |fresh: bool| {
        let opts = AskOptions { fresh, ..r.options() };
        match r.ask_with("who calls brand_new", &opts) {
            Answer::Refused(no) => no.reason,
            Answer::Given(a) => panic!("{a:#?}"),
        }
    };
    assert!(!reason(true).contains("changed"), "{}", reason(true));
    let said = reason(false);
    assert!(
        said.starts_with("Nothing in the graph is called `brand_new`."),
        "{said}"
    );
    assert!(
        said.contains(" Files have changed since it was indexed, so a new name can be missing."),
        "{said}"
    );
}

/// Every question of a fixture whose answer counts something.
fn questions(names: &[&str], tables: &[&str], services: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = [
        "list endpoints",
        "list tables",
        "list services",
        "list queues",
        "how many functions",
        "list files",
    ]
    .iter()
    .map(|q| q.to_string())
    .collect();
    for n in names {
        for form in [
            "who calls X",
            "what does X call",
            "what breaks if X changes",
            "which tests cover X",
            "which tables does X use",
            "which endpoints use X",
            "where is X defined",
            "X",
        ] {
            out.push(form.replace('X', &format!("`{n}`")));
        }
    }
    for t in tables {
        for form in [
            "who reads table X",
            "who writes table X",
            "who uses table X",
            "which endpoints use table X",
            "which endpoints write table X",
            "what breaks if table X changes",
            "which tests cover table X",
        ] {
            out.push(form.replace('X', t));
        }
    }
    for s in services {
        out.push(format!("what does service {s} depend on"));
        out.push(format!("what depends on service {s}"));
        out.push(format!("which tables does service {s} use"));
    }
    out
}

/// The first number in `text` after each of `words`, as it was written.
fn number_before(text: &str, word: &str) -> Option<usize> {
    let before = text.split(word).next().filter(|b| b.len() < text.len())?;
    before.split(' ').rev().find_map(|w| w.replace(',', "").parse().ok())
}

fn things_in<'a>(groups: impl Iterator<Item = &'a argus_retrieve::ask::Group>) -> BTreeSet<&'a str> {
    groups.flat_map(|g| &g.rows).map(|r| r.id.as_str()).collect()
}

/// What a headline counts as certain is what the certain rows list, and the
/// same for what may be. (The groups are not cut: they are asked for whole.)
fn adds_up(question: &str, a: &Found) {
    let titled = |certainty: Certainty, titles: &'static [&'static str]| {
        things_in(
            a.groups
                .iter()
                .filter(move |g| g.certainty == certainty && titles.iter().any(|t| g.title.starts_with(t))),
        )
    };
    let (titles, certain_words, maybe_words): (&'static [&'static str], &[&str], &[&str]) = match a.form {
        Form::Callers | Form::TableUsers if !a.understood.contains("(service)") => (
            &[
                "Callers",
                "Calls into it",
                "Names it",
                "Files that import it",
                "Through an endpoint",
                "In tests",
                "Sends requests",
                "Reads it",
                "Writes it",
                "Uses its model",
                "Takes messages",
                "Sends messages",
            ],
            &[" caller", " user", " reader", " writer", " consumer", " sender"],
            &[" more may be"],
        ),
        Form::EndpointsOfTable => (&["Endpoints"], &[" endpoint"], &[" more may, over"]),
        Form::Tables => (&["Tables"], &[" table"], &[" more, over"]),
        Form::Tests => (
            &["Tests that reach it through"],
            &[" test:", " tests:"],
            &[" more may reach"],
        ),
        Form::Calls => (&["Calls"], &[" thing of", " things of"], &[" more may be called"]),
        _ => return,
    };
    let certain = titled(CERTAIN, titles);
    let maybe: BTreeSet<&str> = titled(MAYBE, titles).difference(&certain).copied().collect();
    let no = ["The graph knows no", "may call"]
        .iter()
        .any(|t| a.headline.contains(t));
    if certain.is_empty() {
        assert!(no, "{question}: {}", a.headline);
        return;
    }
    let first = |words: &[&str]| {
        let found = words
            .iter()
            .filter_map(|w| Some((a.headline.find(w)?, number_before(&a.headline, w))));
        found.min().and_then(|(_, n)| n)
    };
    assert_eq!(first(certain_words), Some(certain.len()), "{question}: {}", a.headline);
    let said = first(maybe_words).unwrap_or(0);
    assert_eq!(said, maybe.len(), "{question}: {}", a.headline);
}

#[test]
fn every_number_of_a_headline_is_the_number_of_its_rows() {
    let fixtures = [
        (
            polyglot(),
            questions(
                &[
                    "create_order",
                    "insert_order",
                    "find_order",
                    "POST /orders",
                    "POST /api/orders",
                    "createOrder",
                    "orders_api/repo.py",
                    "SmtpMailer",
                    "sendEmail",
                ],
                &["orders", "customers"],
                &["orders_api", "notifier", "web_gateway"],
            ),
        ),
        (
            twins(),
            questions(
                &["insert_order", "test_save", "app.store.save", "twin/a.py"],
                &["orders"],
                &["app", "twin"],
            ),
        ),
        (
            blind_spots(),
            questions(&["load", "Cart", "weigh", "shop/cart.py"], &["carts"], &["shop"]),
        ),
    ];
    for (r, questions) in fixtures {
        let whole = AskOptions {
            rows: usize::MAX,
            ..r.options()
        };
        let mut given = 0;
        let mut asked: HashSet<String> = HashSet::new();
        for q in &questions {
            if let Answer::Given(a) = r.ask_with(q, &whole) {
                adds_up(q, &a);
                given += 1;
                // And every row can be asked about by what it says and its id.
                for row in a.groups.iter().flat_map(|g| &g.rows) {
                    if row.id.is_empty() || !asked.insert(row.id.clone()) {
                        continue;
                    }
                    let opts = AskOptions {
                        target: Some(row.id.clone()),
                        ..r.options()
                    };
                    let Answer::Given(it) = r.ask_with(&format!("where is `{}` defined", row.name), &opts) else {
                        panic!("{q}: {} cannot be asked about", row.name)
                    };
                    let it = &it.groups[0].rows[0];
                    // A module is asked about as its file.
                    assert!(it.id == row.id || it.via == "file", "{q}: {} is {}", row.name, it.name);
                }
            }
        }
        assert!(
            given * 2 > questions.len(),
            "{given} of {} were answered",
            questions.len()
        );
    }
}

/// Functions of one name in several files, in production code and in tests.
fn twins() -> Repo {
    let save = "from app.store import insert_order\n\n\ndef save(cur):\n    insert_order(cur)\n";
    repo(&[
        (
            "app/store.py",
            "import sqlite3\n\n\ndef insert_order(cur):\n    cur.execute(\"INSERT INTO orders VALUES (1)\")\n\n\ndef save(cur):\n    \
             cur.execute(\"INSERT INTO orders VALUES (2)\")\n",
        ),
        ("twin/a.py", save),
        ("twin/b.py", save),
        (
            "twin/tests/test_a.py",
            "from app.store import insert_order\n\n\ndef save(cur):\n    insert_order(cur)\n\n\ndef test_save(cur):\n    \
             insert_order(cur)\n",
        ),
    ])
}

#[test]
fn two_functions_of_one_name_are_two_callers() {
    let a = twins().ask("who calls insert_order");
    assert_eq!(
        a.headline,
        "`insert_order` has 4 callers: `save` (twin/a.py), `save` (twin/b.py), `save` (twin/tests/test_a.py) and 1 more. \
         2 of them are in tests."
    );
    assert_eq!(rows(&a, CERTAIN).len(), 4);
    let a = twins().ask("who writes table orders");
    assert_eq!(a.headline, "`orders` has 2 writers: `insert_order` and `save`.");
}

#[test]
fn all_of_them_are_in_tests_only_when_nothing_else_uses_it() {
    // Two tests have the name of the function that calls it in production.
    let track = "from app.track import Tracker\n\n\ndef new():\n    return Tracker()\n";
    let files = [
        ("app/track.py", "class Tracker:\n    pass\n"),
        ("app/tests/test_a.py", track),
        ("app/tests/test_b.py", track),
    ];
    let a = repo(&files).ask("who calls Tracker");
    assert_eq!(
        a.headline,
        "`Tracker` has 2 callers: `new` (app/tests/test_a.py) and `new` (app/tests/test_b.py). All of them are in \
         tests."
    );
    let mut more = files.to_vec();
    more.push(("app/make.py", track));
    let a = repo(&more).ask("who calls Tracker");
    assert!(a.headline.ends_with(" 2 of them are in tests."), "{}", a.headline);
    assert!(a.headline.starts_with("`Tracker` has 3 callers"), "{}", a.headline);
}

/// A table that one service writes and another reads.
fn two_services(reader: (&'static str, &'static str)) -> Repo {
    repo(&[
        (
            "app/write.py",
            "import sqlite3\n\n\ndef put(cur):\n    cur.execute(\"INSERT INTO orders VALUES (1)\")\n",
        ),
        (
            "app/read.py",
            "import sqlite3\n\n\ndef own(cur):\n    cur.execute(\"SELECT id FROM orders\")\n",
        ),
        (
            "app/tests/fill.py",
            "def fill(cur):\n    cur.execute(\"INSERT INTO orders VALUES (2)\")\n",
        ),
        reader,
    ])
}

#[test]
fn a_reader_of_another_service_is_a_guess_when_only_the_table_links_the_two() {
    const DATA: &str = "Reads a table, or takes a message, that is written on the way";
    let read_at = |a: &Found, certainty: Certainty| -> Vec<String> {
        a.groups
            .iter()
            .filter(|g| g.title.starts_with(DATA) && g.certainty == certainty)
            .flat_map(|g| g.rows.iter().map(|r| r.name.clone()))
            .collect()
    };
    let r = two_services((
        "other/read.py",
        "def far(cur):\n    cur.execute(\"SELECT id FROM orders\")\n",
    ));
    let a = r.ask("what breaks if put changes");
    assert_eq!(read_at(&a, CERTAIN), ["app.read.own"]);
    assert_eq!(read_at(&a, MAYBE), ["other.read.far"]);
    assert!(
        a.headline.ends_with(
            " 2 more places read a table or take a message that is written on the way, 1 of them matched by name only."
        ),
        "{}",
        a.headline
    );
    let guess = a.groups.iter().find(|g| g.certainty == MAYBE).unwrap();
    let chain: Vec<(&str, Certainty)> = guess.rows[0]
        .chain
        .iter()
        .map(|s| (s.text.as_str(), s.certainty))
        .collect();
    assert_eq!(
        chain,
        [("put writes orders", CERTAIN), ("far reads orders", MAYBE)],
        "the chain shows where the guess is"
    );
    // A test fills tables that production code does not see.
    let a = r.ask("what breaks if fill changes");
    assert_eq!(read_at(&a, CERTAIN), [""; 0]);
    assert_eq!(read_at(&a, MAYBE), ["app.read.own", "other.read.far"]);

    // Another language in the same service.
    let r = two_services((
        "app/read.ts",
        "export function far(db) {\n  return db.query(\"SELECT id FROM orders\");\n}\n",
    ));
    let a = r.ask("what breaks if put changes");
    assert_eq!(read_at(&a, MAYBE), ["app.read.far"]);

    // Code that imports the writer's service shares its data.
    let r = two_services((
        "other/read.py",
        "from app.read import own\n\n\ndef far(cur):\n    own(cur)\n    cur.execute(\"SELECT id FROM orders\")\n",
    ));
    let a = r.ask("what breaks if put changes");
    assert_eq!(read_at(&a, CERTAIN), ["app.read.own", "other.read.far"]);

    // Both import a third service: that says nothing about the two.
    let r = repo(&[
        ("lib/text.py", "def clean(x):\n    return x\n"),
        (
            "app/write.py",
            "from lib.text import clean\n\n\ndef put(cur):\n    cur.execute(\"INSERT INTO orders VALUES (1)\")\n",
        ),
        (
            "other/read.py",
            "from lib.text import clean\n\n\ndef far(cur):\n    cur.execute(\"SELECT id FROM orders\")\n",
        ),
    ]);
    let a = r.ask("what breaks if put changes");
    assert_eq!(read_at(&a, CERTAIN), [""; 0]);
    assert_eq!(read_at(&a, MAYBE), ["other.read.far"]);
}

#[test]
fn a_certain_way_over_a_table_is_found_beside_a_guessed_one() {
    // `far` reads what `put` writes by name only, and what `near` writes for sure.
    let r = repo(&[
        (
            "app/write.py",
            "from other.write import near\n\n\ndef start(cur):\n    put(cur)\n\n\ndef put(cur):\n    \
             cur.execute(\"INSERT INTO orders VALUES (1)\")\n",
        ),
        (
            "web/read.ts",
            "export function far(db) {\n  return db.query(\"SELECT id FROM orders\");\n}\n",
        ),
        (
            "web/write.ts",
            "export function near(db) {\n  return db.query(\"INSERT INTO orders VALUES (1)\");\n}\n",
        ),
    ]);
    for (name, how) in [("put", MAYBE), ("near", CERTAIN)] {
        let a = r.ask(&format!("what breaks if {name} changes"));
        let far = a
            .groups
            .iter()
            .find(|g| g.rows.iter().any(|r| r.name.ends_with("far")))
            .unwrap();
        assert_eq!(far.certainty, how, "{name}: {a:#?}");
    }
}

#[test]
fn a_request_to_another_endpoint_is_followed_as_a_guess() {
    let r = polyglot();
    let a = r.ask("which tables does POST /api/orders use");
    assert_eq!(
        a.headline,
        "The graph knows no table that `POST /api/orders` certainly uses. It may use 1 table, over a link that was \
         matched by name only: `orders`."
    );
    let group = a.groups.iter().find(|g| g.certainty == MAYBE).unwrap();
    assert!(
        group.rows[0]
            .chain
            .iter()
            .any(|s| s.text == "createOrder sends a request to POST /orders" && s.certainty == MAYBE),
        "{:?}",
        group.rows[0].chain
    );
    // What is not followed is said.
    let a = r.ask("which tables does POST /orders use");
    assert!(
        a.notes
            .iter()
            .any(|n| n.starts_with("Code on the way sends messages to 1 queue: `order.created`.")),
        "{:?}",
        a.notes
    );
    let a = r.ask("which endpoints use table customers");
    assert!(
        a.notes
            .iter()
            .any(|n| n.starts_with("Code on the way takes messages from 1 queue: `order.created`.")),
        "{:?}",
        a.notes
    );
}

#[test]
fn a_request_to_an_address_that_fits_several_endpoints_is_counted_as_not_followed() {
    let app = |name: &str| {
        format!(
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/orders/{{id}}\")\ndef {name}(cur):\n    \
             cur.execute(\"SELECT id FROM orders\")\n"
        )
    };
    let r = repo(&[
        ("one/main.py", &app("one")),
        ("two/main.py", &app("two")),
        (
            "web/client.py",
            "import requests\n\n\ndef load(id):\n    return requests.get(f\"/orders/{id}\")\n",
        ),
    ]);
    let a = r.ask("which endpoints use table orders");
    assert!(
        a.headline.contains(
            " 1 request goes to an address that could be one of these endpoints; what sends it is not counted."
        ),
        "{}",
        a.headline
    );
    let a = r.ask("which tables does load use");
    assert!(
        a.headline
            .contains(" 1 request on the way has no known target, so a table behind it would be missing."),
        "{}",
        a.headline
    );
}

#[test]
fn two_programs_with_the_same_route_are_two_endpoints_to_ask_about() {
    let package = r#"{ "dependencies": { "next": "16.0.0" } }"#;
    let route = "export async function GET() {}\n";
    let client = "export const show = (id) => fetch(`/api/books/${id}`);\n";
    let r = repo(&[
        ("web/package.json", package),
        ("web/app/api/books/[id]/route.ts", route),
        ("web/app/api/shelves/[id]/route.ts", route),
        ("web/lib/client.ts", client),
        ("staff/package.json", package),
        ("staff/app/api/books/[id]/route.ts", route),
    ]);
    // Asked as the folders have it, and not as the graph writes it.
    for (question, headline) in [
        (
            "who calls GET /api/books/[id]",
            "`GET /api/books/[id]` names 2 things. Choose the one you mean.",
        ),
        (
            "who calls GET /api/shelves/[id]",
            "`GET /api/shelves/{}` is handled by `GET`. The graph knows no caller of `GET /api/shelves/{}`.",
        ),
        (
            "what does show call",
            "The graph knows no call from `show` to code of this repository. It may also use `GET /api/books/{}`, \
             matched by name only.",
        ),
    ] {
        assert_eq!(r.ask(question).headline, headline, "{question}");
    }
}

#[test]
fn an_endpoint_for_any_method_is_found_by_the_method_that_is_asked() {
    let r = repo(&[
        ("package.json", r#"{ "dependencies": { "next": "16.0.0" } }"#),
        (
            "pages/api/cart.js",
            "export default function handler(req, res) { res.end(); }\n",
        ),
        ("app/api/books/route.ts", "export async function GET() {}\n"),
        (
            "lib/client.js",
            "export const add = () => fetch(\"/api/cart\", { method: \"POST\" });\n\
             export const away = () => fetch(\"https://shop.example.com/api/cart\");\n",
        ),
    ]);
    let a = r.ask("who calls POST /api/cart");
    assert_eq!(
        a.headline,
        "`ANY /api/cart` is handled by `handler`. The graph knows no certain caller of `ANY /api/cart`. 1 caller may \
         be, matched by name only: `add`. 1 more request goes to an address that could be this endpoint."
    );
    // A path with another method is not what was asked about.
    let no = r.refused("who calls POST /api/books");
    assert!(
        no.reason
            .starts_with("Nothing in the graph is called `POST /api/books`."),
        "{}",
        no.reason
    );
}

#[test]
fn an_answer_about_the_callers_of_an_endpoint_says_which_requests_are_not_read() {
    let r = repo(&[
        ("package.json", r#"{ "devDependencies": { "@sveltejs/kit": "2" } }"#),
        ("src/routes/api/books/+server.ts", "export async function GET() {}\n"),
        (
            "src/routes/+page.svelte",
            "<script>\n  async function load() { return fetch(\"/api/books\"); }\n</script>\n",
        ),
    ]);
    let a = r.ask("who calls GET /api/books");
    assert_eq!(
        a.headline,
        "`GET /api/books` is handled by `GET`. The graph knows no caller of `GET /api/books`."
    );
    assert!(
        a.notes
            .iter()
            .any(|n| n.starts_with("A request is read where") && n.contains("`.svelte`")),
        "{:?}",
        a.notes
    );
}

#[test]
fn the_function_handles_the_endpoint_and_not_the_other_way_round() {
    let r = repo(&[(
        "main.py",
        "import requests\nfrom fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/api/books\")\ndef books():\n    \
         return find()\n\n\ndef find():\n    return []\n\n\n@app.get(\"/api/shelf\")\ndef shelf():\n    return \
         requests.get(\"http://localhost/api/books\")\n",
    )]);
    let a = r.ask("which endpoints use books");
    assert_eq!(rows(&a, CERTAIN), ["books handles GET /api/books main.py:7"]);
    assert_eq!(
        rows(&a, MAYBE),
        ["GET /api/shelf: books handles GET /api/books main.py:16"]
    );
    let a = r.ask("which endpoints use find");
    assert_eq!(rows(&a, CERTAIN), ["GET /api/books: books calls find main.py:7"]);
}

#[test]
fn a_use_in_a_file_that_is_gone_is_not_listed() {
    let caller = |name: &str| format!("from app.base import f\n\n\ndef {name}():\n    return f()\n");
    let r = repo(&[
        ("app/base.py", "def f():\n    return 1\n"),
        ("app/here.py", &caller("here")),
        ("app/gone.py", &caller("gone")),
        ("app/other.py", &caller("other")),
    ]);
    std::fs::remove_file(r.root.join("app/gone.py")).unwrap();
    std::fs::write(r.root.join("app/other.py"), "def other():\n    return 2\n").unwrap();
    let stale = AskOptions {
        fresh: false,
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("who calls f", &stale) else {
        panic!()
    };
    assert_eq!(a.headline, "`f` has 2 callers: `here` and `other`.");
    assert!(a.groups.iter().flat_map(|g| &g.rows).all(|r| r.path != "app/gone.py"));
    for said in [
        "Files have changed since the repository was indexed, so a line can be off, a new use missing and a listed one \
         gone.",
        "1 file is gone since then, and what was in it is left out: `app/gone.py`.",
        "Changed since it was indexed, so look there before you rely on it: `app/other.py`.",
    ] {
        assert!(a.notes.iter().any(|n| n == said), "{said}: {:?}", a.notes);
    }
    assert!(!a.index.fresh);
    let Answer::Refused(no) = r.ask_with("who calls gone", &stale) else {
        panic!()
    };
    assert_eq!(
        no.reason,
        "`gone` was in `app/gone.py`, which is gone since the repository was indexed."
    );
    let Answer::Given(a) = r.ask_with("how many functions", &stale) else {
        panic!()
    };
    assert!(
        a.headline.starts_with("The graph holds 3 functions and"),
        "{}",
        a.headline
    );
}

#[test]
fn a_service_is_no_place_where_a_class_of_its_name_is_defined() {
    let r = repo(&[
        ("engine/core.py", "class engine:\n    pass\n"),
        (
            "engine/data.py",
            "def rows(cur):\n    cur.execute(\"SELECT 1 FROM engine\")\n",
        ),
    ]);
    let a = r.ask("where is engine defined");
    assert_eq!(a.headline, "`engine` is defined in engine/core.py:1 (class).");
    assert!(a.groups[0].rows.iter().all(|r| !r.path.is_empty() && r.line > 0));
    assert!(
        a.notes
            .iter()
            .any(|n| n == "The name also fits a service and a table; they are listed as other meanings."),
        "{:?}",
        a.notes
    );
    let a = r.ask("where is table engine defined");
    assert_eq!(
        a.headline,
        "`engine` is a table the code uses. The first place that names it is engine/data.py:2."
    );
    assert_eq!(a.groups[0].title, "First named in");
}

#[test]
fn a_query_that_gets_its_table_at_run_time_leaves_the_count_open() {
    let r = repo(&[(
        "app/db.py",
        "import sqlite3\n\nTABLE = \"orders\"\n\n\ndef known(cur):\n    cur.execute(f\"SELECT id FROM {TABLE}\")\n\n\ndef any_table(cur, \
         name):\n    cur.execute(\"SELECT id FROM customers\")\n    cur.execute(f\"SELECT * FROM {name}\")\n\n\ndef \
         clear(cur, name):\n    cur.execute(f\"DELETE FROM {name}\")\n",
    )]);
    let a = r.ask("which tables does any_table use");
    assert_eq!(
        a.headline,
        "`any_table` uses at least 1 table: `customers`. 1 query gets the name of its table when the program runs, so a \
         table can be missing."
    );
    assert_eq!(
        rows(&a, UNKNOWN),
        ["any_table: cur.execute(f\"SELECT * FROM {name}\") app/db.py:12"]
    );
    let a = r.ask("who reads table customers");
    assert_eq!(
        a.headline,
        "`customers` has at least 1 reader: `any_table`. 1 query gets the name of its table when the program runs and \
         may mean this one."
    );
    let a = r.ask("who writes table customers");
    assert_eq!(
        rows(&a, UNKNOWN),
        ["cur.execute(f\"DELETE FROM {name}\") app/db.py:16"],
        "the query that deletes, not the one that reads"
    );
    let a = r.ask("which tables does known use");
    assert!(!a.headline.contains("when the program runs"), "{}", a.headline);
}

#[test]
fn a_list_of_endpoints_says_which_kinds_of_routes_are_read() {
    let r = repo(&[(
        "app/main.py",
        "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/a\")\ndef a():\n    return \
         1\n\n\n@mcp.custom_route(\"/health\", methods=[\"GET\"])\ndef health():\n    return 2\n",
    )]);
    for q in ["list endpoints", "how many endpoints"] {
        let a = r.ask(q);
        assert!(
            a.headline.starts_with("The graph knows 1 endpoint: `GET /a`."),
            "{}",
            a.headline
        );
        assert!(
            a.notes
                .iter()
                .any(|n| n.starts_with("A route is read where code declares it in the way of a framework")),
            "{:?}",
            a.notes
        );
    }
}

#[test]
fn a_target_that_does_not_fit_is_refused_and_not_dropped() {
    let r = polyglot();
    let id = |name: &str| r.ask(&format!("where is {name} defined")).groups[0].rows[0].id.clone();
    let (insert, create, email) = (id("insert_order"), id("create_order"), id("sendEmail"));
    let with = |question: &str, target: &str| {
        let opts = AskOptions {
            target: Some(target.to_string()),
            ..r.options()
        };
        match r.ask_with(question, &opts) {
            Answer::Given(a) => a.understood,
            Answer::Refused(no) => no.reason,
        }
    };
    assert_eq!(
        with("who calls insert_order", &insert),
        "Who calls or uses `insert_order` (function, orders_api/repo.py:13)"
    );
    assert_eq!(
        with("who calls insert_order", &create),
        "The chosen target is `create_order` (function, orders_api/routes.py:10), and `insert_order` is not a name of \
         that. Ask about one of the two."
    );
    assert_eq!(
        with("where is insert_order defined", &create),
        with("who calls insert_order", &create)
    );
    assert_eq!(
        with("who writes table orders", &create),
        "The chosen target for `orders` is a function, and this form asks about tables and queues."
    );
    assert_eq!(
        with("who calls insert_order", &format!("{insert},{create}")),
        "This question has one name, so its target is one id, and 2 were sent."
    );
    assert_eq!(
        with("list tables", &create),
        "This question names no thing, so it takes no target. Ask it again without one."
    );
    // Two names need two ids, in their order.
    let way = "how does create_order reach sendEmail";
    assert_eq!(
        with(way, &create),
        "This question has two names, so its target is two ids with a comma between them, first the one for the first \
         name; 1 id was sent."
    );
    assert_eq!(
        with(way, &format!("{create}, {email}")),
        "How `create_order` (function, orders_api/routes.py:10) reaches `sendEmail` (function, notifier/src/mailer.ts:26)"
    );
    assert!(with(way, &format!("{email},{create}")).starts_with("The chosen target is `sendEmail`"));
}

#[test]
fn a_choice_for_a_question_with_two_names_says_how_to_send_both() {
    let r = blind_spots();
    let a = r.ask("how does settle reach close_all");
    assert_eq!(a.headline, "`settle` names 2 things. Choose the one you mean.");
    let close = r.ask("where is close_all defined").groups[0].rows[0].id.clone();
    assert!(
        a.notes.iter().any(|n| n.ends_with(&format!(
            "first the one for `settle`, then the one for `close_all`. `close_all` has the id `{close}`."
        ))),
        "{:?}",
        a.notes
    );
    let cart = a.candidates.iter().find(|c| c.name.contains("Cart.")).unwrap();
    let opts = AskOptions {
        target: Some(format!("{},{close}", cart.id)),
        ..r.options()
    };
    let Answer::Given(a) = r.ask_with("how does settle reach close_all", &opts) else {
        panic!()
    };
    assert_eq!(a.headline, "`Cart.settle` reaches `Cart.close_all` in 1 step.");
}

#[test]
fn what_a_form_cannot_be_asked_about_is_not_offered() {
    let r = repo(&[(
        "orders/db.py",
        "def orders(cur):\n    cur.execute(\"SELECT id FROM orders\")\n",
    )]);
    let a = r.ask("who reads orders");
    assert!(a.candidates.is_empty(), "{:?}", a.candidates);
    assert!(
        a.notes
            .iter()
            .any(|n| n == "The name also fits a function and a service, which this question cannot be asked about."),
        "{:?}",
        a.notes
    );
    let no = r.refused("who reads order");
    assert!(no.candidates.iter().all(|c| c.kind == "table"), "{:?}", no.candidates);
}

/// The same two tables for two products, as many Java projects have them.
#[test]
fn a_table_with_a_schema_for_each_product_is_asked_about_once() {
    let tables = "CREATE TABLE owners (id INTEGER);\nCREATE TABLE pets (id INTEGER);\n";
    let r = repo(&[
        ("app/db/mysql/schema.sql", tables),
        ("app/db/postgres/schema.sql", tables),
        (
            "app/repo.py",
            "def owners(db):\n    return db.execute(\"SELECT id FROM owners\").fetchall()\n\n\n\
             def save(db, name):\n    db.execute(\"INSERT INTO owners (name) VALUES (?)\", (name,))\n",
        ),
    ]);
    let a = r.ask("who reads table owners");
    assert_eq!(
        rows(&a, Certainty::Maybe),
        ["owners reads owners app/repo.py:2"],
        "{a:#?}"
    );
    let told = a.notes.iter().find(|n| n.contains("2 databases have a table `owners`"));
    let told = told.unwrap_or_else(|| panic!("{:?}", a.notes));
    assert!(
        told.contains("(app/db/mysql)") && told.contains("(app/db/postgres)"),
        "{told}"
    );
    // One of them can still be asked about alone.
    let id = argus_core::table_id_in("snapshot:app/db/mysql", "owners");
    assert!(told.contains(&id), "{told}");
    let one = AskOptions {
        target: Some(id),
        ..r.options()
    };
    let Answer::Given(only) = r.ask_with("who writes table owners", &one) else {
        panic!("a target decides");
    };
    assert!(
        only.notes.iter().all(|n| !n.contains("databases have")),
        "{:?}",
        only.notes
    );
    // A list of tables names the database of each.
    let mut used = rows(&r.ask("which tables does save use"), MAYBE);
    used.sort();
    assert_eq!(
        used,
        ["mysql", "postgres"]
            .map(|product| format!("writes owners (app/db/{product}/schema.sql), nearest in save app/repo.py:6"))
    );
    // Which of the two tables is a guess, that the first one only reads is not.
    let writers = r.ask("who writes table owners");
    assert_eq!(
        rows(&writers, MAYBE),
        ["save writes owners app/repo.py:6"],
        "{writers:#?}"
    );
    let changed = r.ask("what is affected by changing table owners");
    assert_eq!(rows(&changed, Certainty::Maybe).len(), 2, "{changed:#?}");
    let all = r.ask("how many tables are there");
    let places: Vec<String> = rows(&all, Certainty::Certain);
    assert_eq!(
        places,
        [
            "owners app/db/mysql/schema.sql:1",
            "owners app/db/postgres/schema.sql:1",
            "pets app/db/mysql/schema.sql:2",
            "pets app/db/postgres/schema.sql:2",
        ]
    );
    assert!(
        all.headline
            .starts_with("The graph knows 4 tables with 2 different names: `owners` and `pets`."),
        "{}",
        all.headline
    );
}

#[test]
fn a_table_that_a_file_describes_is_where_that_file_creates_it() {
    let r = repo(&[
        ("app/migrations/1_init.sql", "CREATE TABLE owners (id INTEGER);\n"),
        (
            "app/repo.py",
            "def owners(db):\n    return db.execute(\"SELECT id FROM owners JOIN visits USING (id)\").fetchall()\n",
        ),
    ]);
    let described = r.ask("where is table owners defined");
    assert_eq!(
        described.headline,
        "`owners` is defined in app/migrations/1_init.sql:1 (table)."
    );
    let named = r.ask("where is table visits defined");
    assert_eq!(
        named.headline,
        "`visits` is a table the code uses. The first place that names it is app/repo.py:2."
    );
}
