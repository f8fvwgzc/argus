//! Questions answered from the graph: on the mixed fixture, and on a small
//! repository whose files hold the things a graph does not see.
use argus_retrieve::ask::{ask, render_answer, Answer, AskOptions, Form, Found, Guess, Refused};
use argus_retrieve::ontology::Certainty;
use argus_retrieve::{evidence_pack, index_repo, is_current, render_trace, trace};
use argus_retrieve::{IndexOptions, PackOptions, WalkOptions};
use argus_store::{GraphStore, Store};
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
         path only: `createOrder`. 1 of them is in tests."
    );
    let guess = a.groups.iter().find(|g| g.certainty == MAYBE).unwrap();
    assert_eq!(guess.title, "Through an endpoint or a queue, matched by path only");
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
fn a_guess_says_what_it_rests_on() {
    let r = polyglot();
    let about_routes = |a: &Found| a.notes.iter().any(|n| n.starts_with("A route is not certain when "));
    let guesses = |a: &Found| -> Vec<(String, Option<Guess>)> {
        let maybe = a.groups.iter().filter(|g| g.certainty == MAYBE).flat_map(|g| &g.rows);
        let steps = maybe.flat_map(|row| &row.chain).filter(|s| s.certainty == MAYBE);
        steps.map(|s| (s.text.clone(), s.guess)).collect()
    };
    // Nothing puts the router of this service into an application.
    let a = r.ask("who calls GET /api/orders/:id");
    assert!(
        a.headline
            .starts_with("`GET /api/orders/{}` may be handled by `getOrderHandler`. "),
        "{}",
        a.headline
    );
    assert_eq!(a.groups[0].title, "Handled by, route not certain");
    assert!(about_routes(&a), "{:?}", a.notes);
    let text = render_answer(&Answer::Given(Box::new(a)));
    let handled = "\nHandled by, route not certain (maybe)\n  \
                   getOrderHandler handles GET /api/orders/{}  web_gateway/src/routes.ts:21\n";
    assert!(text.contains(handled), "{text}");

    let a = r.ask("who calls POST /orders");
    assert_eq!(a.groups[1].title, "Sends requests to it, matched by path only");
    assert!(!about_routes(&a), "{:?}", a.notes);

    // Two reasons in one list: each step says its own.
    let a = r.ask("which endpoints write orders");
    let two = a.groups.iter().find(|g| g.certainty == MAYBE).unwrap();
    assert_eq!(two.title, "Endpoints, not certain");
    assert!(about_routes(&a), "{:?}", a.notes);
    let wanted = [
        ("createOrderHandler handles POST /api/orders", Guess::Route),
        ("createOrder sends a request to POST /orders", Guess::Path),
    ];
    assert_eq!(guesses(&a), wanted.map(|(text, guess)| (text.to_string(), Some(guess))));
    // A step that is certain has no reason, also in the bytes for other programs.
    let json = serde_json::to_string(&a).unwrap();
    assert_eq!(json.matches("\"guess\":").count(), 2, "{json}");
}

#[test]
fn direct_uses_that_are_guesses_for_two_reasons_each_say_their_own() {
    let r = repo(&[
        (
            "app/api.py",
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/books\")\ndef books():\n    return []\n",
        ),
        (
            "app/client.py",
            "import requests\n\n\ndef load(shelf):\n    shelf.count_all_books()\n    \
             return requests.get(\"http://localhost/books\")\n",
        ),
        (
            "app/shelf.py",
            "class Shelf:\n    def count_all_books(self):\n        return 1\n",
        ),
    ]);
    let a = r.ask("what does load call");
    let titles: Vec<&str> = a.groups.iter().map(|g| g.title.as_str()).collect();
    let text = render_answer(&Answer::Given(Box::new(a.clone())));
    assert!(
        text.contains("matched by name only") && text.contains("matched by path only"),
        "{titles:?}\n{text}"
    );
    assert!(!text.contains("over a link that was matched by name only"), "{text}");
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
        "At least 2 endpoints use `orders`: `POST /orders` and `GET /orders/{}`. 2 more may, over a link that is \
         not certain: `GET /api/orders/{}` and `POST /api/orders`."
    );
    assert_eq!(a.groups[0].rows[0].chain.len(), 3);
    assert_eq!(
        r.ask("which endpoints write orders").headline,
        "At least 1 endpoint writes `orders`: `POST /orders`. 1 more may, over a link that is not certain: \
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
fn a_test_that_only_sends_a_message_is_not_told_to_cover_what_takes_it() {
    let sent = |a: &Found| {
        let title =
            "Tests that lead to it through a message; whether the code behind the message runs then is not known";
        let group = a.groups.iter().find(|g| g.title == title).unwrap();
        assert_eq!(group.certainty, MAYBE);
        group.rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>()
    };
    // The test of the orders service ends at the queue. The one of the consumer calls it.
    let a = polyglot().ask("which tests cover sendEmail");
    assert_eq!(
        a.headline,
        "`sendEmail` is covered by at least 1 test: `handleOrderCreated.records_the_delivery_of_the_email`. 1 more \
         leads to it through a message; whether the code behind the message runs then is not known."
    );
    assert_eq!(sent(&a), ["orders_api.tests.test_routes.test_create_order"]);

    let r = repo(&[
        (
            "shop/api.py",
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.post(\"/orders\")\ndef create(channel):\n    \
             channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"{}\")\n",
        ),
        (
            "worker/src/take.ts",
            "export async function take(message, db) {\n  await db.query(\"INSERT INTO mails VALUES (1)\");\n}\n\n\
             export async function start(channel) {\n  await channel.consume(\"order.created\", take);\n}\n",
        ),
        (
            "tests/test_api.py",
            "from fastapi.testclient import TestClient\nfrom shop.api import app, create\n\n\ndef test_direct():\n    \
             create(None)\n\n\ndef test_request():\n    TestClient(app).post(\"/orders\")\n",
        ),
    ]);
    // Through a request it is run, and that is no message.
    let a = r.ask("which tests cover create");
    assert_eq!(
        a.headline,
        "`create` is covered by at least 1 test: `test_direct`. 1 more may reach it, over a link that was matched by \
         path only."
    );
    for (question, name) in [
        ("which tests cover take", "take"),
        ("which tests cover table mails", "mails"),
    ] {
        let a = r.ask(question);
        assert_eq!(
            a.headline,
            format!(
                "The graph knows no test that reaches `{name}` through calls, but 2 tests lead to it through a \
                 message: `test_direct` and `test_request`. Whether the code behind the message runs then is not known."
            )
        );
        assert_eq!(rows(&a, CERTAIN), [""; 0]);
        assert_eq!(sent(&a).len(), 2);
    }
}

/// Code that takes the message `order.created`.
const TAKES: (&str, &str) = (
    "worker/src/take.ts",
    "export async function take(message) {
  await relay.deliver(message);
}

export async function start(channel) {
  await channel.consume(\"order.created\", take);
}
",
);

/// The line of a Python test that sends it.
const SENDS: &str = "    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"{}\")\n";

/// Whoever sends the message does not call the test that takes it.
#[test]
fn a_test_that_takes_a_message_and_then_calls_the_code_covers_it() {
    let code = "export async function sendMail(to) {\n  await relay.deliver({ to });\n}\n";
    let tests = "import { sendMail } from \"./mail\";

test(\"puts an order into the queue\", async () => {
  await channel.sendToQueue(\"order.created\", \"1\");
});

test(\"mails what is in the queue\", async () => {
  await channel.consume(\"order.created\", async (message) => {
    await sendMail(message.content);
  });
});
";
    let r = repo(&[("mailer/src/mail.ts", code), ("mailer/src/mail.test.ts", tests)]);
    let a = r.ask("which tests cover sendMail");
    assert_eq!(
        a.headline,
        "`sendMail` is covered by at least 1 test: `mails_what_is_in_the_queue`. 1 more leads to it through a message; \
         whether the code behind the message runs then is not known."
    );
    assert!(!a.notes.iter().any(|n| n.contains("helper")), "{:?}", a.notes);
}

#[test]
fn a_test_that_sends_a_request_and_a_message_is_told_by_the_request() {
    let api = "from fastapi import FastAPI
from shop.stock import reserve

app = FastAPI()


@app.post(\"/orders\")
def create(book):
    return reserve(book)
";
    let worker = "from shop.stock import reserve


def work(channel):
    for method, properties, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)
";
    let test = "from fastapi.testclient import TestClient
from shop.api import app


def test_an_order(channel):
    TestClient(app).post(\"/orders\")
"
    .to_string()
        + SENDS;
    let r = repo(&[
        ("shop/api.py", api),
        ("shop/stock.py", "def reserve(book):\n    return book\n"),
        ("shop/worker.py", worker),
        ("tests/test_api.py", &test),
    ]);
    let a = r.ask("which tests cover reserve");
    assert_eq!(
        a.headline,
        "The graph knows no test that certainly reaches `reserve`. 1 test may, over a link that was matched by path \
         only: `test_an_order`."
    );
}

/// The calls of tests are followed for 6 steps. Next to a message that alone would say too little.
#[test]
fn a_long_way_by_calls_says_more_than_one_through_a_message() {
    let row = |names: &[&str]| -> String {
        let one = |two: &[&str]| format!("export function {}() {{\n  {}();\n}}\n", two[0], two[1]);
        names.windows(2).map(one).collect()
    };
    let calls = row(&["one", "two", "three", "four", "five", "six", "take"]);
    let test = "import { one } from \"./take\";

test(\"goes a long way\", () => {
  channel.sendToQueue(\"order.created\", \"1\");
  one();
});
";
    let r = repo(&[
        (TAKES.0, &(TAKES.1.to_string() + &calls)),
        ("worker/src/take.test.ts", test),
    ]);
    let a = r.ask("which tests cover take");
    assert_eq!(a.headline, "`take` is covered by 1 test: `goes_a_long_way`.");
    assert_eq!(
        rows(&a, CERTAIN),
        ["goes_a_long_way reaches it in 7 steps, through one worker/src/take.test.ts:3"]
    );
}

#[test]
fn a_fixture_for_every_test_that_sends_a_message_is_not_said_to_reach_what_takes_it() {
    let fixture = |name: &str| format!("\n\n@pytest.fixture(autouse=True)\ndef {name}(channel):\n{SENDS}");
    let head = "import pytest\n".to_string();
    let one = head.clone() + &fixture("first_order");
    let two = one.clone() + &fixture("next_order");
    let test = one.clone() + "\n\ndef test_one_more(channel):\n" + SENDS;
    let ask = |tests: &str| {
        repo(&[TAKES, ("tests/test_api.py", tests)])
            .ask("which tests cover take")
            .headline
    };
    assert_eq!(
        ask(&one),
        "The graph knows no test that reaches `take`. The fixture `first_order`, which pytest runs for every test in \
         `tests/test_api.py` by itself, leads to it through a message. Whether the code behind the message runs then \
         is not known."
    );
    assert_eq!(
        ask(&two),
        "The graph knows no test that reaches `take`. 2 fixtures that pytest runs by itself for the tests beside them \
         lead to it through a message: `first_order` and `next_order`. Whether the code behind the message runs then \
         is not known."
    );
    // What a message says of the code behind it is told once.
    assert_eq!(
        ask(&test),
        "The graph knows no test that reaches `take` through calls, but 1 test leads to it through a message: \
         `test_one_more`. Whether the code behind the message runs then is not known. The fixture `first_order`, \
         which pytest runs for every test in `tests/test_api.py` by itself, leads to it through a message."
    );
}

/// That it names the thing is a stronger sign than the message, and is told as well.
#[test]
fn a_test_that_sends_a_message_and_names_what_takes_it_is_told_for_both() {
    let test = "import { runWith } from \"./setup\";
import { take } from \"./take\";

test(\"an order is taken over\", async () => {
  await runWith(take);
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    let a = repo(&[TAKES, ("worker/src/take.test.ts", test)]).ask("which tests cover take");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `take` through calls, but 1 test leads to it through a message: \
         `an_order_is_taken_over`. Whether the code behind the message runs then is not known. Test code names it in \
         1 more place without calling it."
    );
}

#[test]
fn a_guess_on_the_way_through_a_message_is_in_the_headline() {
    let api = "from fastapi import FastAPI

app = FastAPI()


@app.post(\"/mails\")
def add_mail(db):
    db.execute(\"INSERT INTO sent VALUES (1)\")
";
    let worker = "export async function take(message) {
  await fetch(\"http://shop/mails\", { method: \"POST\" });
}

export async function start(channel) {
  await channel.consume(\"order.created\", take);
}
";
    let sends = "def test_an_order(channel):\n".to_string() + SENDS;
    let calls = "from shop.api import add_mail\n\n\ndef test_add_mail(db):\n    add_mail(db)\n";
    let files = [
        ("shop/api.py", api),
        ("worker/src/take.ts", worker),
        ("tests/test_order.py", &sends),
        ("tests/test_mail.py", calls),
    ];
    let a = repo(&files[..3]).ask("which tests cover add_mail");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `add_mail` through calls, but 1 test leads to it through a message, over \
         a link that was matched by path only: `test_an_order`. Whether the code behind the message runs then is not \
         known."
    );
    let a = repo(&files).ask("which tests cover add_mail");
    assert_eq!(
        a.headline,
        "`add_mail` is covered by at least 1 test: `test_add_mail`. 1 more leads to it through a message, over a link \
         that was matched by path only; whether the code behind the message runs then is not known."
    );
}

#[test]
fn what_sends_a_message_for_a_test_is_a_helper() {
    let worker = TAKES.1.to_string() + "\nexport async function runOnce() {\n  await take(\"1\");\n}\n";
    let test = "import { runOnce } from \"./take\";

async function putOrder(channel) {
  await channel.sendToQueue(\"order.created\", \"1\");
}

test(\"an order is taken\", async () => {
  await putOrder(channel);
  await runOnce();
});
";
    let a = repo(&[(TAKES.0, &worker), ("worker/src/take.test.ts", test)]).ask("which tests cover take");
    assert_eq!(a.headline, "`take` is covered by 1 test: `an_order_is_taken`.");
    let helper = "1 helper is not listed: test code that other test code calls, which is listed instead.";
    assert!(a.notes.iter().any(|n| n == helper), "{:?}", a.notes);
}

/// It calls the code, and nobody calls it: the test names it, or the class around it.
#[test]
fn what_takes_a_message_for_a_test_is_a_helper() {
    // `take` gets this message too: the way of the test need not lead over the helper.
    let by_name = "import { take } from \"./take\";

async function takeOrder(message) {
  await take(message);
}

test(\"an order is taken\", async () => {
  await channel.consume(\"order.created\", takeOrder);
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    let by_class = "import { ClientProxy, EventPattern } from \"@nestjs/microservices\";
import { take } from \"./take\";

class FakeWorker {
  @EventPattern(\"order.fake\")
  async takeOrder(order) {
    await take(order);
  }
}

test(\"an order is taken\", async () => {
  const client: ClientProxy = clientOf(FakeWorker);
  client.emit(\"order.fake\", \"1\");
});
";
    let told = |tests: &str| {
        let r = repo(&[TAKES, ("worker/src/take.test.ts", tests)]);
        let a = r.ask("which tests cover take");
        let helper = "1 helper is not listed: test code that other test code calls, which is listed instead.";
        assert!(a.notes.iter().any(|n| n == helper), "{:?}", a.notes);
        let pack = evidence_pack(&r.store, "fix `take`", &PackOptions::default());
        (a.headline, pack.unwrap().text)
    };
    // A pack says the same of the same test.
    for (tests, steps) in [(by_name, 2), (by_class, 3)] {
        let (headline, pack) = told(tests);
        assert_eq!(
            headline,
            "The graph knows no test that reaches `take` through calls, but 1 test leads to it through a message: \
             `an_order_is_taken`. Whether the code behind the message runs then is not known."
        );
        let linked = format!(
            "\n- No test is known to run `take`. 1 test in 1 file is linked to it through a message, in {steps} \
             steps.\n"
        );
        assert!(pack.contains(&linked), "{pack}");
    }

    // That another test calls it by hand says nothing of the one that sends the message.
    let by_hand = "\ntest(\"takes by hand\", async () => {\n  await takeOrder(\"1\");\n});\n";
    let (headline, pack) = told(&format!("{by_name}{by_hand}"));
    assert_eq!(
        headline,
        "`take` is covered by at least 1 test: `takes_by_hand`. 1 more leads to it through a message; whether the \
         code behind the message runs then is not known."
    );
    let linked = "\n- Covered by 1 test(s) in 1 file. 1 more is linked to it through a message.\n";
    assert!(pack.contains(linked), "{pack}");
}

/// Code that takes the message `order.created`, in Python.
const WORKS: (&str, &str) = (
    "stock/worker.py",
    "def reserve(order):
    return order


def work(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)
",
);

/// The runner gets it by its name, or another test has it among its cases: nobody else tells of it.
#[test]
fn a_test_that_takes_a_message_itself_is_none_of_the_helpers() {
    let handed = "import { test } from \"node:test\";

async function putsAnOrder() {
  await channel.sendToQueue(\"order.created\", \"1\");
  assert.ok(await new Promise((resolve) => channel.consume(\"order.created\", resolve)));
}

test(\"an order is put\", putsAnOrder);
";
    let a = repo(&[TAKES, ("worker/src/take.test.ts", handed)]).ask("which tests cover take");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `take` through calls, but 1 test leads to it through a message: \
         `putsAnOrder`. Whether the code behind the message runs then is not known."
    );

    let cases = "import pytest
from stock.worker import reserve


def puts_an_order(channel):
"
    .to_string()
        + SENDS
        + "

def reserves_what_is_there(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        assert reserve(body) == body


@pytest.mark.parametrize(\"check\", [puts_an_order, reserves_what_is_there])
def test_queue(channel, check):
    check(channel)
";
    let r = repo(&[WORKS, ("tests/test_stock.py", &cases)]);
    assert_eq!(
        r.ask("which tests cover reserve").headline,
        "`reserve` is covered by at least 1 test: `reserves_what_is_there`. 1 more leads to it through a message; \
         whether the code behind the message runs then is not known."
    );
    // It is run by the one that has it among its cases: only what lies behind it waits for the message.
    let pack = evidence_pack(&r.store, "fix `reserves_what_is_there`", &PackOptions::default());
    let pack = pack.unwrap().text;
    assert!(pack.contains("\n- Covered by 1 test(s) in 1 file.\n"), "{pack}");
}

/// What starts it leads to nothing: a fixture over a helper with a thread, or the set-up of a class.
#[test]
fn a_fake_worker_that_is_started_before_a_test_is_a_helper() {
    let by_fixture = "import threading

import pytest
from stock.worker import reserve


def take_orders(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)


def start_worker(channel):
    threading.Thread(target=take_orders, args=[channel]).start()


@pytest.fixture
def worker(channel):
    start_worker(channel)


def test_an_order(channel, worker):
"
    .to_string()
        + SENDS;
    let by_class = "import unittest

from stock.worker import reserve


class FakeWorker:
    def run(self):
        for _, _, body in channel.basic_consume(queue=\"order.created\"):
            reserve(body)


class StockTest(unittest.TestCase):
    def setUp(self):
        self.worker = FakeWorker()

    def test_an_order(self):
    "
    .to_string()
        + SENDS;
    for (tests, name) in [(by_fixture, "test_an_order"), (by_class, "StockTest.test_an_order")] {
        let a = repo(&[WORKS, ("tests/test_stock.py", &tests)]).ask("which tests cover reserve");
        assert_eq!(
            a.headline,
            format!(
                "The graph knows no test that reaches `reserve` through calls, but 1 test leads to it through a \
                 message: `{name}`. Whether the code behind the message runs then is not known."
            )
        );
    }
}

/// The runner calls `setup_module` and `setUp` by itself, so what they hand to a thread is started for
/// the tests, though no test and no fixture leads to it.
#[test]
fn a_fake_worker_that_a_set_up_function_starts_by_name_is_a_helper() {
    let worker = "import threading
import unittest

from stock.worker import reserve


def take_orders(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)

";
    let by_module = worker.to_string()
        + "
def setup_module(module):
    threading.Thread(target=take_orders, args=[channel]).start()


def test_an_order(channel):
" + SENDS;
    let by_class = worker.to_string()
        + "
class StockTest(unittest.TestCase):
    def setUp(self):
        self.thread = threading.Thread(target=take_orders, args=[channel])

    def test_an_order(self):
    " + SENDS;
    for (tests, name) in [(by_module, "test_an_order"), (by_class, "StockTest.test_an_order")] {
        let a = repo(&[WORKS, ("tests/test_stock.py", &tests)]).ask("which tests cover reserve");
        assert_eq!(
            a.headline,
            format!(
                "The graph knows no test that reaches `reserve` through calls, but 1 test leads to it through a \
                 message: `{name}`. Whether the code behind the message runs then is not known."
            )
        );
    }
}

/// pytest looks for tests in files of their names, and not in `helpers.py`.
#[test]
fn a_helper_that_is_called_like_a_test_is_no_test() {
    let helpers = "def test_order(channel):\n".to_string() + SENDS;
    let tests = "from tests.helpers import test_order


def test_one_order(channel):
    test_order(channel)


def test_two_orders(channel):
    test_order(channel)
    test_order(channel)
";
    let files = [WORKS, ("tests/helpers.py", &helpers), ("tests/test_stock.py", tests)];
    let a = repo(&files).ask("which tests cover reserve");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `reserve` through calls, but 2 tests lead to it through a message: \
         `test_one_order` and `test_two_orders`. Whether the code behind the message runs then is not known."
    );
    let helper = "1 helper is not listed: test code that other test code calls, which is listed instead.";
    assert!(a.notes.iter().any(|n| n == helper), "{:?}", a.notes);
}

/// pytest runs each of them by itself, and a `main` at the end of the file is no test beside them.
#[test]
fn a_test_that_another_one_calls_is_told_behind_a_message() {
    let tests = "def test_an_order(channel):\n".to_string()
        + SENDS
        + "\n\ndef test_two_orders(channel):\n"
        + SENDS
        + SENDS
        + "\n\ndef test_all(channel):\n    test_an_order(channel)\n    test_two_orders(channel)\n"
        + "\n\nif __name__ == \"__main__\":\n    test_an_order(None)\n    test_all(None)\n";
    let a = repo(&[TAKES, ("tests/test_order.py", &tests)]).ask("which tests cover take");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `take` through calls, but 3 tests lead to it through a message: \
         `test_an_order`, `test_two_orders` and `test_all`. Whether the code behind the message runs then is not known."
    );
    assert!(!a.notes.iter().any(|n| n.contains("helper")), "{:?}", a.notes);
}

/// It is more than a `main` that runs the tests of its file.
#[test]
fn top_level_code_that_calls_a_test_and_then_the_code_covers_it() {
    let tests = "from stock.worker import run


def test_an_order(channel):
"
    .to_string()
        + SENDS
        + "

if __name__ == \"__main__\":
    test_an_order(None)
    run(None)
";
    let runs = "\n\ndef run_once(channel):\n    work(channel)\n\n\ndef run(channel):\n    run_once(channel)\n";
    let worker = WORKS.1.to_string() + runs;
    let a = repo(&[(WORKS.0, &worker), ("tests/test_stock.py", &tests)]).ask("which tests cover work");
    assert_eq!(
        a.headline,
        "`work` is covered by at least 1 test: `tests/test_stock.py`. 1 more leads to it through a message; whether \
         the code behind the message runs then is not known."
    );
}

/// The shortest way of the test goes over the helper and a message. By calls each of the two has a
/// way of its own, which does not tell that one serves the other.
#[test]
fn a_helper_that_sends_a_message_and_calls_the_code_as_well_is_none_of_the_tests() {
    let row = |names: &[&str]| -> String {
        let one = |two: &[&str]| format!("export async function {}() {{\n  await {}();\n}}\n", two[0], two[1]);
        names.windows(2).map(one).collect()
    };
    let runs = row(&["runDay", "runShift", "runOnce", "take"]);
    let checks = row(&["checkDay", "checkShift", "checkOnce", "take"]);
    let test = "import { checkDay, runDay } from \"./take\";

async function putOrder(channel) {
  await channel.sendToQueue(\"order.created\", \"1\");
  await checkDay();
}

test(\"an order is taken\", async () => {
  await putOrder(channel);
  await runDay();
});
";
    let worker = [TAKES.1, &runs, &checks].concat();
    let a = repo(&[(TAKES.0, &worker), ("worker/src/take.test.ts", test)]).ask("which tests cover take");
    assert_eq!(a.headline, "`take` is covered by 1 test: `an_order_is_taken`.");
}

/// A constant does not run: its tests are those of the code that uses it.
#[test]
fn a_test_of_the_code_that_uses_a_constant_is_told_whatever_message_is_sent() {
    let told = |code: &str, tests: &str| {
        let r = repo(&[("loans/desk.py", code), ("tests/test_desk.py", tests)]);
        r.ask("which tests cover MOST_BOOKS").headline
    };
    // One test sends what another one takes.
    let code = "MOST_BOOKS = 5\n\n\ndef is_full(books):\n    return len(books) > MOST_BOOKS\n";
    let tests = "from loans.desk import is_full


def test_it_is_said_who_is_full(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"desk.closed\", body=str(is_full([1])))


def test_a_message_comes(channel):
    channel.basic_consume(queue=\"desk.closed\", auto_ack=True)
";
    assert_eq!(
        told(code, tests),
        "`MOST_BOOKS` has 1 test of code that uses it: `test_it_is_said_who_is_full`."
    );
    // One test runs the code and takes what it sends.
    let code = "MOST_BOOKS = 5


def send(channel, books):
    channel.basic_publish(exchange=\"\", routing_key=\"desk.closed\", body=str(books[:MOST_BOOKS]))


def close_desk(channel, books):
    send(channel, books)


def end_of_day(channel, books):
    close_desk(channel, books)
";
    let test = "from loans.desk import end_of_day


def test_the_day_ends(channel):
    end_of_day(channel, [1])
    channel.basic_consume(queue=\"desk.closed\", auto_ack=True)
";
    assert_eq!(
        told(code, test),
        "`MOST_BOOKS` has 1 test of code that uses it: `test_the_day_ends`."
    );
}

#[test]
fn a_path_is_shown_step_by_step_and_a_missing_one_is_not_called_impossible() {
    let r = polyglot();
    let a = r.ask("how does createOrder reach sendEmail");
    assert_eq!(a.form, Form::Path);
    assert_eq!(
        a.headline,
        "`createOrder` may reach `sendEmail` in 6 steps, through `POST /orders`, `create_order`, \
         `publish_order_created`, `order.created` and `handleOrderCreated`. One of the steps was matched by path only."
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
        "The graph holds 31 symbols: 18 functions, 4 methods, 4 classes, 3 interfaces and 2 constants. 2 of them are in \
         test code."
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
        assert!(
            no.reason.starts_with("This question fits none of the fixed forms"),
            "{q}: {}",
            no.reason
        );
    }
    // The questions have names of this repository, and each has an answer.
    let forms = r.refused("why?").forms;
    assert_eq!(forms.len(), 16, "{forms:?}");
    for q in &forms {
        let a = r.ask(q);
        assert!(a.candidates.is_empty(), "{q}: {}", a.headline);
    }
    // A name that is not there: the form was right, so no forms are named. What
    // a slip of the finger was meant to be comes first.
    for (typed, meant) in [
        ("create_ordr", "orders_api.routes.create_order"),
        ("Create_Odrer", "orders_api.routes.create_order"),
        ("recordDelivry", "notifier.src.audit.AuditLog.recordDelivery"),
    ] {
        let no = r.refused(&format!("who calls {typed}"));
        assert!(
            no.reason
                .starts_with(&format!("Nothing in the graph is called `{typed}`.")),
            "{}",
            no.reason
        );
        assert!(no.forms.is_empty(), "{:?}", no.forms);
        assert_eq!(no.candidates[0].name, meant, "{typed}: {:?}", no.candidates);
    }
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
    assert_eq!(no.forms, forms, "with names of this repository as well");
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
    assert_eq!(
        a.headline,
        "`Cart.weight` is a property, and the graph does not know who reads it. 1 line of the source names it \
         without a link."
    );
    // The same words where a change or a test is asked about.
    let a = r.ask("what breaks if I change Cart.weight");
    assert!(
        a.headline
            .starts_with("`Cart.weight` is a property, and the graph does not know who reads it. "),
        "{}",
        a.headline
    );
    let a = r.ask("which tests cover Cart.weight");
    assert!(
        a.headline
            .starts_with("The graph knows no test that reaches `Cart.weight`, a property: who reads it is not known."),
        "{}",
        a.headline
    );
    let a = r.ask("who calls Cart.weight");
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
fn a_line_that_has_a_link_is_not_told_again_as_one_without() {
    let r = repo(&[
        (
            "src/main.rs",
            "pub struct Tracker;\nimpl Tracker {\n    pub fn start_now() -> u8 {\n        1\n    }\n}\n\n\
             fn run() -> u8 {\n    Tracker::start_now()\n}\n",
        ),
        (
            "shop/router.py",
            "class Router:\n    def runtime_state(self):\n        return {}\n\n    @property\n    def policy(self):\n        \
             return self.runtime_state()[\"policy\"]\n\n    @policy.setter\n    def policy(self, value):\n        \
             self.runtime_state()[\"policy\"] = value\n",
        ),
    ]);
    // The type is used through its method, and that line names both.
    let a = r.ask("who uses Tracker");
    assert_eq!(a.headline, "`Tracker` has 1 caller: `run`.");
    assert_eq!(rows(&a, UNKNOWN), [""; 0]);
    // The setter is the second function called `policy`, outside of the lines of the first.
    let a = r.ask("who calls Router.runtime_state");
    assert_eq!(
        rows(&a, CERTAIN),
        ["Router.policy calls Router.runtime_state shop/router.py:7"]
    );
    assert_eq!(rows(&a, UNKNOWN), [""; 0], "{}", a.headline);
}

#[test]
fn an_import_under_a_second_name_is_told_only_where_the_file_has_no_known_user() {
    let class = "class Versions:\n    pass\n";
    let r = repo(&[
        ("shop/edges.py", class),
        ("shop/nodes.py", class),
        (
            "shop/library.py",
            "from shop.edges import Versions as EdgeVersions\nfrom shop.nodes import Versions as NodeVersions\n\n\n\
             class Library:\n    edges: EdgeVersions\n    nodes: NodeVersions\n",
        ),
        ("shop/kept.py", "from shop.nodes import Versions as KeptVersions\n"),
    ]);
    let a = r.ask("who uses shop.nodes.Versions");
    assert_eq!(rows(&a, CERTAIN), ["Library names Versions shop/library.py:7"]);
    // Not line 1 of shop/library.py, which brings in the other class.
    assert_eq!(
        rows(&a, UNKNOWN),
        ["from shop.nodes import Versions as KeptVersions shop/kept.py:1"]
    );
}

/// Which of many lines have a link is not looked at, so their number is not told as that of
/// lines without one.
#[test]
fn a_call_under_a_second_name_is_no_open_call_of_that_name() {
    let page = |name: &str, head: &str| {
        format!("{head}\nexport function {name}() {{\n  send('/orders');\n  return <Card>one</Card>;\n}}\n")
    };
    let orders = page("Orders", "import { Card, send } from '../ui';");
    let users = page(
        "Users",
        "import { BaseCard as Card } from '../ui/BaseCard';\nimport { postJson as send } from '../lib/http';",
    )
    .replace("one</Card>", "one<Card /></Card>");
    // What is linked there stands beside it under its own name.
    let open = "import { Card } from '../ui/cards';\nimport { BaseCard } from '../ui/BaseCard';\nexport function Open() {\n  return <Card><BaseCard /></Card>;\n}\n";
    let r = repo(&[
        ("web/ui/BaseCard.tsx", "export function BaseCard(p: any) { return <p>{p.children}</p>; }\n"),
        ("web/lib/http.ts", "export function postJson(url: string) { return url; }\nexport function send(mail: string) { return mail; }\n"),
        ("web/ui/index.ts", "export { BaseCard as Card } from './BaseCard';\nexport { postJson as send } from '../lib/http';\n"),
        ("web/legacy/Card.tsx", "export function Card(p: any) { return <p>{p.title}</p>; }\n"),
        ("web/pages/Old.tsx", "import { Card } from '../legacy/Card';\nexport function Old() { return <Card title='old' />; }\n"),
        ("web/pages/Orders.tsx", &orders),
        ("web/pages/Users.tsx", &users),
        ("web/pages/Open.tsx", open),
    ]);
    let a = r.ask("who calls Card");
    assert_eq!(rows(&a, CERTAIN), ["Old calls Card web/pages/Old.tsx:2"]);
    assert_eq!(rows(&a, MAYBE), ["Open calls Card web/pages/Open.tsx:4"]);
    assert_eq!(rows(&a, UNKNOWN), [""; 0], "{}", a.headline);
    let a = r.ask("who calls BaseCard");
    assert_eq!(rows(&a, CERTAIN).len(), 3, "{}", a.headline);
    let a = r.ask("who calls send");
    assert_eq!([rows(&a, CERTAIN), rows(&a, MAYBE)].concat(), [""; 0]);
    assert_eq!(rows(&a, UNKNOWN), [""; 0], "{}", a.headline);
}

#[test]
fn a_name_on_too_many_lines_is_told_as_that() {
    let many = |line: &str| line.repeat(650);
    let made = format!(
        "from shop.order import Order\n\n\ndef made():\n{}",
        many("    yield Order()\n")
    );
    let named = format!(
        "def named(fq_table):\n{}\n\ndef keep(cur):\n    cur.execute(\"INSERT INTO orders (id) VALUES (1)\")\n",
        many("    yield fq_table(\"orders\")\n")
    );
    let r = repo(&[
        ("shop/order.py", "class Order:\n    pass\n"),
        ("shop/made.py", &made),
        ("shop/named.py", &named),
        ("db/schema.sql", "CREATE TABLE orders (id INT);\n"),
    ]);
    let a = r.ask("who uses class Order");
    assert_eq!(
        a.headline,
        "`Order` has at least 1 caller: `made`. Its name stands on 652 lines of the source, too many to tell \
         apart which of them have a link."
    );
    assert_eq!(rows(&a, UNKNOWN), [""; 0]);
    let a = r.ask("who writes table orders");
    assert_eq!(
        a.headline,
        "`orders` has at least 1 writer: `keep`. Its name stands on 651 lines of the source, too many to tell \
         apart which of them have a link."
    );
    let a = r.ask("what breaks if I change table orders");
    assert!(
        a.headline.ends_with(
            " Its name stands on 651 lines of the source, too many to tell apart which of them have a link."
        ),
        "{}",
        a.headline
    );
}

#[test]
fn an_endpoint_whose_route_is_a_guess_and_a_handler_of_a_test_are_told_as_that() {
    let r = repo(&[
        (
            "shop/main.py",
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/health\")\ndef health():\n    return {}\n",
        ),
        // No application takes this router in.
        (
            "shop/later.py",
            "from fastapi import APIRouter\n\nrouter = APIRouter()\n\n\n@router.get(\"/later\")\ndef later():\n    return {}\n",
        ),
        (
            "shop/tests/test_health.py",
            "from fastapi import FastAPI\n\nfake = FastAPI()\n\n\n@fake.get(\"/health\")\ndef fake_health():\n    return {}\n\n\n\
             @fake.get(\"/only\")\ndef only():\n    return {}\n",
        ),
    ]);
    let a = r.ask("list endpoints");
    assert!(
        a.headline
            .contains(" 1 of them is not certain. 1 of them is declared in test code."),
        "{}",
        a.headline
    );
    let titles: Vec<&str> = a.groups.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(titles, ["Endpoints", "Endpoints, route not certain"]);
    let certain = ["GET /health shop/main.py:6", "GET /only shop/tests/test_health.py:11"];
    assert_eq!(rows(&a, CERTAIN), certain);
    assert_eq!(rows(&a, MAYBE), ["GET /later shop/later.py:6"]);
    assert!(
        a.notes.iter().any(|n| n.starts_with("A route is not certain when ")),
        "{:?}",
        a.notes
    );

    let a = r.ask("who handles GET /health");
    assert!(
        a.headline
            .starts_with("`GET /health` is handled by `health`. 1 more handler is in tests. "),
        "{}",
        a.headline
    );
    let titles: Vec<&str> = a.groups.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(titles, ["Handled by", "Handled by, in tests"]);
    let a = r.ask("who handles GET /only");
    assert!(
        a.headline
            .starts_with("`GET /only` is handled only in tests, by `only`. "),
        "{}",
        a.headline
    );
}

#[test]
fn a_guess_about_a_method_explains_only_its_own_line_and_a_definition_is_no_use() {
    let r = repo(&[
        (
            "shop/ledger.py",
            "class Ledger:\n    def settle_all(self):\n        return 1\n",
        ),
        (
            "shop/close.py",
            "def close(book):\n    names = {\"Ledger\": book}\n    return book.settle_all()\n",
        ),
        (
            "shop/setting.py",
            "from typing import overload\n\n\n@overload\ndef setting(name: str) -> str: ...\n@overload\n\
             def setting(name: str, other: str) -> str: ...\ndef setting(name, other=None):\n    return name\n",
        ),
    ]);
    let a = r.ask("who uses Ledger");
    assert_eq!(rows(&a, MAYBE), ["close calls Ledger.settle_all shop/close.py:3"]);
    assert_eq!(rows(&a, UNKNOWN), ["names = {\"Ledger\": book} shop/close.py:2"]);
    let a = r.ask("who calls setting");
    assert_eq!(rows(&a, UNKNOWN), [""; 0], "{}", a.headline);
}

#[test]
fn a_shared_component_names_who_shows_it_and_not_the_files_that_hand_it_on() {
    let r = repo(&[
        (
            "src/ui/Card.tsx",
            "import { memo } from \"react\";\nexport const Card = memo(() => <p>x</p>);\n",
        ),
        ("src/ui/index.ts", "export { Card } from \"./Card\";\n"),
        (
            "src/Home.tsx",
            "import { Card } from \"./ui\";\nexport function Home() {\n  return <Card />;\n}\n",
        ),
        (
            "src/App.tsx",
            "const Home = lazy(() => import(\"./Home\").then((m) => m.Home));\nexport const App = () => <Home />;\n",
        ),
        ("src/ui/Tag.tsx", "export function Tag() {\n  return null;\n}\n"),
        ("src/ui/all.ts", "export { Tag } from \"./Tag\";\n"),
    ]);
    for (question, headline, caller) in [
        (
            "who uses Card",
            "`Card` has 1 caller: `Home`.",
            "Home calls Card src/Home.tsx:3",
        ),
        (
            "who calls Home",
            "`Home` has 1 caller: `App`.",
            "App calls Home src/App.tsx:2",
        ),
    ] {
        let a = r.ask(question);
        assert_eq!(a.headline, headline);
        assert_eq!(rows(&a, CERTAIN), [caller]);
        assert_eq!(rows(&a, Certainty::Unknown), [""; 0]);
    }
    // Nobody shows it here. That the package hands it out is all there is to say.
    let a = r.ask("who uses Tag");
    assert_eq!(
        rows(&a, Certainty::Unknown),
        ["export { Tag } from \"./Tag\"; src/ui/all.ts:1"]
    );
}

#[test]
fn a_file_that_hands_out_its_own_names_does_not_use_them() {
    let r = repo(&[
        (
            "web/menu.tsx",
            "const Menu = () => <ul />;\nconst MenuGroup = () => <li />;\n\nexport {\n  Menu,\n  MenuGroup,\n};\n",
        ),
        ("web/Card.jsx", "function Card() {\n  return null;\n}\n\nexport default Card;\n"),
        (
            "lib/price.js",
            "function price(x) {\n  return x;\n}\nfunction tax(x) {\n  return x;\n}\n\nmodule.exports = { price, tax };\n",
        ),
    ]);
    for name in ["MenuGroup", "Card", "tax"] {
        let a = r.ask(&format!("who uses {name}"));
        assert_eq!(rows(&a, UNKNOWN), [""; 0], "{}", a.headline);
    }
}

/// Who uses `OldButton` uses `BaseButton`: nobody would look for that name when it is not told.
#[test]
fn a_second_name_that_a_thing_is_given_out_under_is_told() {
    let r = repo(&[
        (
            "web/button.tsx",
            "function BaseButton() {\n  return <button />;\n}\nexport { BaseButton as OldButton };\n",
        ),
        (
            "web/card.tsx",
            "function BaseCard() {\n  return <div />;\n}\nfunction Tag() {\n  return <b />;\n}\nexport {\n  Tag,\n  \
             BaseCard as Card,\n};\n",
        ),
        (
            "lib/price.js",
            "function addTax(x) {\n  return x;\n}\nmodule.exports = { price: addTax };\n",
        ),
    ]);
    for (name, others) in [
        (
            "BaseButton",
            vec!["`OldButton` is another name of `BaseButton` (web/button.tsx:4)."],
        ),
        (
            "BaseCard",
            vec!["`Card` is another name of `BaseCard` (web/card.tsx:9)."],
        ),
        ("addTax", vec!["`price` is another name of `addTax` (lib/price.js:4)."]),
        ("Tag", vec![]),
        // Asked for by it, it is said once.
        (
            "OldButton",
            vec!["`OldButton` is another name of `BaseButton` (web/button.tsx:4)."],
        ),
    ] {
        let a = r.ask(&format!("who uses {name}"));
        assert_eq!(rows(&a, UNKNOWN), [""; 0], "{name}");
        let said = a.notes.iter().filter(|note| note.contains(" is another name of "));
        assert_eq!(said.collect::<Vec<_>>(), others, "{name}");
    }
}

#[test]
fn a_word_of_a_sentence_is_no_use_of_a_function() {
    let r = repo(&[
        ("shop/till.py", "def settle(bill):\n    return bill\n"),
        (
            "shop/texts.py",
            "TITLE = \"they settle the bill, don't they\"\nCODE = \"from shop.till import settle\"\nNAMES = \
             [\"settle\", \"pay\"]\nTRY = \"await settle(1) twice\"\nSAID = f\"now {TITLE} settle it\"\nHOLE = f\"is {x \
             or settle or y}\"\nPLAIN = settle or 'the bill'\n",
        ),
    ]);
    let a = r.ask("who uses settle");
    let named = rows(&a, UNKNOWN);
    let lines: Vec<&str> = named.iter().filter_map(|r| r.rsplit(':').next()).collect();
    assert_eq!(lines, ["2", "3", "4", "6", "7"], "{named:?}");
}

/// `Promise.resolve()` is of the language, and so is the `resolve` that a `new Promise` hands over.
#[test]
fn a_function_of_javascript_itself_is_no_open_call_of_a_method() {
    let r = repo(&[
        (
            "web/router.ts",
            "export class Router {\n  resolve(path: string) {\n    return path;\n  }\n}\n",
        ),
        (
            "web/wait.ts",
            "export function wait(ms: number) {\n  return new Promise<void>((resolve) => {\n    setTimeout(() => \
             resolve(), ms);\n  });\n}\nexport function now() {\n  return Promise.resolve(1);\n}\nexport function \
             open(router: any) {\n  return router.resolve('/');\n}\n",
        ),
        (
            "web/http.ts",
            "import { Base } from 'base';\nexport class Response extends Base {\n  body = '';\n}\n",
        ),
        (
            "web/send.ts",
            "import { Response } from './http';\nexport function send(path: string) {\n  return \
             Response.resolve(path);\n}\n",
        ),
    ]);
    let a = r.ask("who calls Router.resolve");
    let open = rows(&a, UNKNOWN);
    assert_eq!(open.len(), 2, "{open:?}");
    assert!(open.iter().any(|r| r.contains("web/wait.ts:10")), "{open:?}");
    assert!(open.iter().any(|r| r.contains("web/send.ts:3")), "{open:?}");
}

#[test]
fn a_name_from_a_library_is_not_the_one_of_this_repository() {
    let a = blind_spots().ask("who calls load");
    let all: Vec<String> = [CERTAIN, MAYBE, UNKNOWN].iter().flat_map(|c| rows(&a, *c)).collect();
    assert!(all.iter().all(|r| !r.contains("shop/use.py")), "yaml's load: {all:?}");
    assert!(all.iter().any(|r| r.contains("shop/tests/conftest.py:7")), "{all:?}");
}

#[test]
fn a_test_that_asks_for_a_fixture_covers_what_the_fixture_calls() {
    let r = repo(&[
        (
            "shop/basket.py",
            "class Cart:\n    def load(self): ...\n    def clear(self): ...\n    def total(self): ...\n",
        ),
        (
            "tests/conftest.py",
            "import pytest\nfrom shop.basket import Cart\n\n\n@pytest.fixture\ndef cart():\n    cart = Cart()\n    \
             cart.load()\n    return cart\n\n\n@pytest.fixture(autouse=True)\ndef clean():\n    yield\n    \
             Cart().clear()\n",
        ),
        (
            "tests/test_cart.py",
            "def test_total(cart):\n    assert cart.total() == 0\n\n\ndef test_other():\n    assert True\n",
        ),
    ]);
    let a = r.ask("which tests cover Cart.load");
    assert_eq!(a.headline, "`Cart.load` is covered by 1 test: `test_total`.");
    assert_eq!(
        rows(&a, CERTAIN),
        ["test_total reaches it in 2 steps, through cart tests/test_cart.py:1"]
    );
    let a = r.ask("which tests cover Cart.total");
    assert_eq!(rows(&a, CERTAIN), ["test_total calls Cart.total tests/test_cart.py:2"]);

    // Nobody asks for `clean`, and every test runs it.
    let a = r.ask("which tests cover Cart.clear");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `Cart.clear`. The fixture `clean` reaches it, which pytest runs for \
         every test in `tests/` by itself."
    );
    assert!(rows(&a, CERTAIN).is_empty(), "{a:#?}");
    let a = r.ask("who calls clean");
    assert!(
        a.headline
            .ends_with(" pytest runs it for every test in `tests/` by itself."),
        "{}",
        a.headline
    );
    assert_eq!(
        a.notes[0],
        "`clean` runs for every test in `tests/`, also for those that do not ask for it (`autouse=True`). They are \
         not listed here."
    );
    let a = r.ask("who calls cart");
    assert_eq!(a.headline, "`cart` has 1 caller: `test_total`. It is in a test.");
    assert!(a.notes.iter().all(|n| !n.contains("registered")), "{:?}", a.notes);
}

#[test]
fn a_test_that_names_a_thing_without_calling_it_is_told() {
    let card =
        "export function OrderCard(p: { id: string }) {\n  return <b>{p.id}</b>\n}\n\nexport function Plain() {\n  \
                return <i />\n}\n";
    let shown = "import { it } from 'vitest'\nimport { mount } from './mount'\nimport { OrderCard, Plain } from \
                 '../web/card'\n\nit('shows the number', () => {\n  mount(OrderCard, { id: '1' })\n})\n\nfunction \
                 show() {\n  return mount(OrderCard, { id: '2' })\n}\n\nit('shows another', () => {\n  \
                 show()\n})\n\nit('shows a plain one', () => {\n  return <Plain />\n})\n";
    let r = repo(&[
        ("web/card.tsx", card),
        (
            "tests/mount.ts",
            "export function mount(what: unknown, props: unknown) {}\n",
        ),
        ("tests/card.test.tsx", shown),
        (
            "shop/commands.py",
            "import click\n\n\n@click.command()\ndef close():\n    click.echo(\"x\")\n",
        ),
        (
            "tests/test_commands.py",
            "from click.testing import CliRunner\nfrom shop.commands import close\n\n\ndef test_close():\n    \
             assert CliRunner().invoke(close).exit_code == 0\n",
        ),
    ]);
    let a = r.ask("which tests cover OrderCard");
    assert_eq!(
        a.headline,
        "The graph knows no test that reaches `OrderCard` through calls, but test code names it in 2 places: \
         `shows_the_number` and `show`."
    );
    assert_eq!(
        rows(&a, CERTAIN),
        [
            "shows_the_number names OrderCard tests/card.test.tsx:6",
            "show names OrderCard tests/card.test.tsx:10",
            "shows_another reaches show, which names it tests/card.test.tsx:13",
        ]
    );
    let a = r.ask("which tests cover Plain");
    assert_eq!(a.headline, "`Plain` is covered by 1 test: `shows_a_plain_one`.");
    let a = r.ask("which tests cover close");
    assert!(
        a.headline.starts_with(
            "The graph knows no test that reaches `close` through calls, but test code names it: `test_close`."
        ),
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

/// The line of a route is no line without a link.
#[test]
fn a_view_of_django_is_used_by_its_endpoints() {
    let r = repo(&[
        ("shop/settings.py", "ROOT_URLCONF = \"shop.urls\"\n"),
        (
            "shop/urls.py",
            r#"from django.urls import path
from shop import views

urlpatterns = [
    path("orders/", views.OrderList.as_view()),
    path(
        "orders/<int:pk>/close/",
        views.close,
    ),
    path("print/", views.order_print),
]
"#,
        ),
        (
            "shop/views.py",
            r#"from django.views import View
from django.views.decorators.http import require_POST


class OrderList(View):
    def get(self, request):
        return []

    def post(self, request):
        return close_all()


@require_POST
def close(request, pk):
    return close_all()


def close_all():
    return 1
"#,
        ),
    ]);
    let a = r.ask("who uses OrderList");
    assert_eq!(
        a.headline,
        "`OrderList` has 2 callers: `POST /orders` and `GET /orders`."
    );
    assert_eq!(
        rows(&a, CERTAIN),
        [
            "POST /orders runs OrderList.post shop/urls.py:5",
            "GET /orders runs OrderList.get shop/urls.py:5"
        ]
    );
    assert_eq!(rows(&a, UNKNOWN), [""; 0]);
    let a = r.ask("who calls close");
    assert_eq!(rows(&a, CERTAIN), ["POST /orders/{}/close runs close shop/urls.py:6"]);
    assert_eq!(rows(&a, UNKNOWN), [""; 0]);
    // The view of `print/` is nowhere, so the file stands for it, but not for the others.
    let a = r.ask("what breaks if close_all changes");
    assert_eq!(
        rows(&a, CERTAIN),
        [
            "OrderList.post calls close_all shop/views.py:10",
            "close calls close_all shop/views.py:15",
            "POST /orders is affected in 2 steps, through OrderList.post shop/urls.py:5",
            "POST /orders/{}/close is affected in 2 steps, through close shop/urls.py:6",
        ]
    );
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

/// The graph has the lines from before the edit.
#[test]
fn what_a_function_says_is_read_where_it_stands_now() {
    let r = repo(&[
        (
            "shop/work.py",
            r#"import click


@click.command("carts")
def carts(fq_table):
    return f"SELECT 1 FROM {fq_table('carts')}"


@click.command("bills")
def bills(fq_table):
    return f"SELECT 1 FROM {fq_table('bills')}"
"#,
        ),
        (
            "shop/sql.py",
            "def direct(cur):\n    cur.execute(\"SELECT id FROM carts\")\n    cur.execute(\"SELECT id FROM bills\")\n",
        ),
    ]);
    let stale = AskOptions {
        fresh: false,
        ..r.options()
    };
    let ask = |question: &str| match r.ask_with(question, &stale) {
        Answer::Given(a) => a,
        Answer::Refused(no) => panic!("{question}: {}", no.reason),
    };
    let check = || {
        let headline = ask("which tables does bills use").headline;
        assert!(headline.contains(" Code on the way also names `bills`,"), "{headline}");
        let notes = ask("who calls bills").notes;
        let by = "`bills` is registered by `@click.command(\"bills\")`.";
        assert!(notes.iter().any(|n| n.starts_with(by)), "{notes:?}");
    };
    check();
    // Five more lines at the top: now `carts` stands where `bills` was.
    let file = r.root.join("shop/work.py");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{}{text}", "# one more line\n".repeat(5))).unwrap();
    check();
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
fn an_action_and_the_reducer_behind_it_are_asked_about_together() {
    let slice = |name: &str, action: &str| {
        format!(
            "import {{ createSlice }} from '@reduxjs/toolkit';\n\
             const {name} = createSlice({{ name: '{name}', reducers: {{\n  addItem(state) {{ state.push(1); }},\n}} }});\n\
             export const {{ {action} }} = {name}.actions;\n\
             export function load(dispatch) {{ dispatch({name}.actions.addItem(2)); }}\n"
        )
    };
    let page = "import { addItem } from './cart';\nexport function buy(dispatch) { dispatch(addItem(1)); }\n";
    let cart = slice("cartSlice", "addItem");
    let r = repo(&[("src/cart.ts", cart.as_str()), ("src/page.ts", page)]);
    let a = r.ask("who calls addItem");
    let callers = [
        "load calls cartSlice.addItem src/cart.ts:6",
        "buy calls addItem src/page.ts:2",
    ];
    assert_eq!(rows(&a, CERTAIN), callers);
    assert!(a.candidates.is_empty());
    // The reducer of another slice, whose action has another name, can be meant.
    let list = slice("listSlice", "addItem: addToList");
    let files = [
        ("src/cart.ts", cart.as_str()),
        ("src/list.ts", list.as_str()),
        ("src/page.ts", page),
    ];
    let a = repo(&files).ask("who calls addItem");
    assert_eq!(a.headline, "`addItem` names 3 things. Choose the one you mean.");
    // Elsewhere a function that hands on another one of its name is a thing of its own.
    let menu = "import { create } from 'zustand';\n\
                const useMenu = create((set) => ({ close: () => set({}) }));\n\
                export function close() { const menu = useMenu(); return button(menu.close); }\n";
    let a = repo(&[("src/menu.ts", menu)]).ask("who calls close");
    assert_eq!(a.headline, "`close` names 2 things. Choose the one you mean.");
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
                "Uses it",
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
            &["Tests that reach it through", "Tests of code that uses it"],
            &[" test:", " tests:", " test of", " tests of"],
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
        (
            constants(),
            questions(&["orderSchema", "MAX_ITEMS", "MAX_ORDERS"], &[], &["web"]),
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

/// Constants that other files use, and two variables that the graph does not hold.
fn constants() -> Repo {
    repo(&[
        (
            "web/src/schema.ts",
            "export const orderSchema = z.object({ id: z.number() });\nexport const MAX_ITEMS = 50;\nconst LIMIT = 3;\n\n\
             export function limited() {\n  return LIMIT;\n}\n",
        ),
        (
            "web/src/orders.ts",
            "import { MAX_ITEMS, orderSchema } from \"./schema\";\n\nexport function createOrder(body) {\n  \
             return orderSchema.parse(body);\n}\n\nexport function first(rows) {\n  \
             return rows.slice(0, MAX_ITEMS);\n}\n",
        ),
        (
            "web/tests/orders.test.ts",
            "import { createOrder } from \"../src/orders\";\nimport { MAX_ITEMS } from \"../src/schema\";\n\n\
             test(\"creates\", () => {\n  createOrder({});\n});\n\ntest(\"most\", () => {\n  \
             expect(MAX_ITEMS).toBe(50);\n});\n",
        ),
        ("api/settings.py", "MAX_ORDERS = 50\nlimit = 3\n"),
        (
            "api/orders.py",
            "from api.settings import MAX_ORDERS\n\n\ndef newest(rows):\n    return rows[:MAX_ORDERS]\n",
        ),
    ])
}

#[test]
fn a_constant_is_asked_about_like_a_function_and_does_not_run() {
    let r = constants();
    let a = r.ask("who uses the constant orderSchema");
    assert_eq!(a.headline, "`orderSchema` has 1 user: `createOrder`.");
    assert_eq!(a.groups[0].title, "Uses it");
    assert_eq!(rows(&a, CERTAIN), ["createOrder names orderSchema web/src/orders.ts:4"]);
    assert_eq!(
        r.ask("where is MAX_ITEMS").headline,
        "`MAX_ITEMS` is defined in web/src/schema.ts:2 (constant)."
    );
    // No test calls it: its tests are those of the code that uses it.
    let a = r.ask("which tests cover orderSchema");
    assert_eq!(a.headline, "`orderSchema` has 1 test of code that uses it: `creates`.");
    let chain: Vec<&str> = a.groups[0].rows[0].chain.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(chain, ["createOrder names orderSchema", "creates calls createOrder"]);
    let a = r.ask("which tests cover MAX_ITEMS");
    assert_eq!(rows(&a, CERTAIN), ["most names MAX_ITEMS web/tests/orders.test.ts:9"]);
    assert_eq!(
        r.ask("which tests cover MAX_ORDERS").headline,
        "The graph knows no test of code that uses `MAX_ORDERS`."
    );
    let fixture = "import pytest\nfrom api.settings import MAX_ORDERS\n\n\n\
                   @pytest.fixture\ndef many():\n    return range(MAX_ORDERS)\n";
    let with_fixture = repo(&[
        ("api/settings.py", "MAX_ORDERS = 50\n"),
        ("tests/conftest.py", fixture),
        ("tests/test_many.py", "def test_all(many):\n    assert many\n"),
    ]);
    assert_eq!(
        with_fixture.ask("which tests cover MAX_ORDERS").headline,
        "`MAX_ORDERS` has 1 test of code that uses it: `test_all`."
    );
    // No step leads to it or from it.
    assert_eq!(
        r.refused("how does createOrder reach orderSchema").reason,
        "`orderSchema` is a constant: it does not run, so no way leads to it. Ask who uses it."
    );
    let schema = r.store.find("orderSchema").unwrap().remove(0);
    let flow = trace(&r.store, &schema.id, false, &WalkOptions::default()).unwrap();
    let flow = render_trace(&flow.unwrap(), "", 400);
    assert_eq!(
        flow.lines().nth(1),
        Some("No steps found in the graph: a constant does not run. Ask what uses it.")
    );
}

#[test]
fn constants_are_listed_where_they_are_asked_for_and_not_among_functions() {
    let r = constants();
    let listed = |q: &str| -> Vec<String> {
        let a = r.ask(q);
        let rows = a.groups.iter().flat_map(|g| &g.rows);
        rows.map(|r| r.name.rsplit('.').next().unwrap().to_string()).collect()
    };
    let constants = ["MAX_ORDERS", "orderSchema", "MAX_ITEMS"];
    assert_eq!(listed("list constants"), constants);
    let functions = ["newest", "createOrder", "first", "limited", "creates", "most"];
    assert_eq!(listed("list functions"), functions);
    assert!(listed("list classes").is_empty());
    let mut all = listed("list symbols");
    all.sort();
    let mut both = [&functions[..], &constants].concat();
    both.sort();
    assert_eq!(all, both);
    let a = r.ask("how many symbols");
    assert_eq!(
        a.headline,
        "The graph holds 9 symbols: 6 functions and 3 constants. 2 of them are in test code."
    );
    assert_eq!(
        a.notes[0],
        "Constants are only those that TypeScript or JavaScript gives out with `export` or that Python names in \
         capitals, without those of its test files and those that begin with `_`."
    );
    assert_eq!(r.ask("how many constants").headline, "The graph holds 3 constants.");
    let of_tests = repo(&[
        ("web/tests/rows.test.ts", "export const ROWS = [1, 2];\n"),
        ("api/tests/test_rows.py", "ROWS = [1, 2]\n"),
    ]);
    assert_eq!(
        of_tests.ask("how many constants").headline,
        "The graph holds 1 constant. 1 of them is in test code."
    );
    // `LIMIT` is a constant that only its own file can use.
    let reason = r.refused("who uses LIMIT").reason;
    assert!(
        reason.starts_with(
            "Nothing in the graph is called `LIMIT`. It holds functions, classes, methods, types with their fields, \
             files, services, endpoints, tables with their columns and queues of this repository, and the constants \
             that TypeScript or JavaScript gives out with `export` or that Python names in capitals, without those of \
             its test files and those that begin with `_`. Other variables and library code are not in it."
        ),
        "{reason}"
    );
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
        "The graph knows no table that `POST /api/orders` certainly uses. It may use 1 table, over a link that is \
         not certain: `orders`."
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
fn a_request_to_a_longer_address_is_none_to_the_endpoint_whose_word_it_has() {
    let app = |routes: &[&str]| {
        let mut text = "from fastapi import FastAPI\n\napp = FastAPI()\n".to_string();
        for (nth, route) in routes.iter().enumerate() {
            text.push_str(&format!("\n\n@app.get(\"{route}\")\ndef give_{nth}():\n    return 1\n"));
        }
        text
    };
    let r = repo(&[
        ("one/main.py", &app(&["/v1/default/banks/{id}"])),
        ("two/main.py", &app(&["/v1/default/banks/{id}"])),
        ("web/main.py", &app(&["/api/banks", "/api/shelves"])),
        (
            "client/load.py",
            "import requests\n\n\ndef one(id):\n    return requests.get(f\"/v1/default/banks/{id}\")\n\n\n\
             def any_of(what):\n    return requests.get(f\"/api/{what}\")\n",
        ),
    ]);
    let a = r.ask("who calls GET /api/banks");
    assert_eq!(
        a.headline,
        "`GET /api/banks` is handled by `give_0`. The graph knows no caller of `GET /api/banks`. 1 more request goes \
         to an address that could be this endpoint."
    );
    assert_eq!(
        rows(&a, UNKNOWN),
        ["any_of sends a request to GET /api/{} client/load.py:9"]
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
             matched by path only.",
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
         be, matched by path only: `add`. 1 more request goes to an address that could be this endpoint."
    );
    // A path with another method is not what was asked about.
    let no = r.refused("who calls POST /api/books");
    assert_eq!(
        no.reason,
        "The graph has no endpoint `POST /api/books`. Names that are close are listed."
    );
    let close: Vec<&str> = no.candidates.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(close, ["GET /api/books"]);
}

#[test]
fn a_table_or_an_endpoint_that_was_typed_wrong_gets_the_close_ones_of_its_kind() {
    let r = repo(&[
        (
            "db/001_shop.sql",
            "CREATE TABLE memory_units (id BIGINT PRIMARY KEY, email TEXT);\nCREATE TABLE webhooks (id BIGINT);\n",
        ),
        (
            "shop/models.py",
            "from dataclasses import dataclass\n\n\n@dataclass\nclass Link:\n    memory_unit: str\n    webhook: str\n",
        ),
        (
            "shop/api.py",
            "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.get(\"/v1/shops\")\ndef shops():\n    return []\n\n\n\
             @app.get(\"/v1/shops/{id}\")\ndef shop(id):\n    return id\n",
        ),
    ]);
    let refused = |question: &str| {
        let no = r.refused(question);
        let close: Vec<String> = no.candidates.iter().map(|c| format!("{} {}", c.kind, c.name)).collect();
        (no.reason, close.join(", "))
    };
    let close = "Names that are close are listed.";
    for (question, reason, offered) in [
        // The field `memory_unit` of a class is no answer to a question about tables.
        (
            "who reads table memory_unit",
            format!("The graph has no table `memory_unit`. {close}"),
            "table memory_units",
        ),
        (
            "who writes webhook",
            format!("The graph has no table or queue `webhook`. {close}"),
            "table webhooks",
        ),
        (
            "who calls GET /v1/shop",
            format!("The graph has no endpoint `GET /v1/shop`. {close}"),
            "endpoint GET /v1/shops, endpoint GET /v1/shops/{}",
        ),
        (
            "who reads table invoices",
            "The graph has no table `invoices`. No name is close to it.".to_string(),
            "",
        ),
    ] {
        assert_eq!(refused(question), (reason, offered.to_string()), "{question}");
    }
    // A column says of which table it is.
    let (reason, _) = refused("who writes email");
    assert!(
        reason.starts_with("`email` is a column of table `memory_units`"),
        "{reason}"
    );
}

#[test]
fn a_name_that_is_something_else_than_the_question_says_is_not_told_as_missing() {
    let r = repo(&[(
        "src/pay.ts",
        "export interface Payable { pay(): void }\nexport const wants = (p: Payable) => p.pay();\n",
    )]);
    let no = r.refused("who uses class Payable");
    assert_eq!(
        no.reason,
        "`Payable` is an interface, and not what the question calls it. Ask again without that word."
    );
    assert_eq!(no.candidates[0].name, "src.pay.Payable");
    assert!(r.ask("who uses Payable").headline.contains("`wants`"));
}

#[test]
fn of_several_things_with_a_close_name_the_most_used_is_offered_first() {
    let runs = |n: usize| {
        let calls: String = (0..n)
            .map(|i| format!("\n\ndef use_{i}():\n    return run_filtered({i})\n"))
            .collect();
        format!("def run_filtered(n):\n    return n\n{calls}")
    };
    let user = "from tools.many import run_filtered\n\n\ndef main():\n    return run_filtered(1)\n";
    let r = repo(&[
        ("tools/__init__.py", ""),
        ("tools/few.py", &runs(0)),
        ("tools/many.py", &runs(1)),
        ("tools/none.py", &runs(0)),
        ("tools/user.py", user),
        ("notes.md", "# filterd\n\nHow to run it.\n"),
    ]);
    let close = |typed: &str| -> Vec<String> {
        let no = r.refused(&format!("who calls {typed}"));
        assert_eq!(
            no.reason.contains("Names that are close"),
            !no.candidates.is_empty(),
            "{typed}"
        );
        no.candidates.into_iter().map(|c| c.name).collect()
    };
    let by_use = [
        "tools.many.run_filtered",
        "tools.few.run_filtered",
        "tools.none.run_filtered",
    ];
    assert_eq!(close("run_filterd"), by_use);
    // The same words in another order, and a name that shares one word of three.
    assert_eq!(close("filtered_run").len(), 3);
    assert_eq!(close("run_big_jobs"), [""; 0]);
}

#[test]
fn an_answer_about_the_callers_of_an_endpoint_says_which_requests_are_not_read() {
    let r = repo(&[
        ("package.json", r#"{ "devDependencies": { "@sveltejs/kit": "2" } }"#),
        ("src/routes/api/books/+server.ts", "export async function GET() {}\n"),
        (
            "src/routes/+page.svelte",
            "<script>\n  export let address;\n  const load = () => fetch(address);\n</script>\n",
        ),
    ]);
    let a = r.ask("who calls GET /api/books");
    assert_eq!(
        a.headline,
        "`GET /api/books` is handled by `GET`. The graph knows no caller of `GET /api/books`."
    );
    assert!(
        a.notes.iter().any(|n| n.starts_with("A request is read where")),
        "{:?}",
        a.notes
    );
}

#[test]
fn a_component_is_asked_about_like_every_other_code() {
    let r = repo(&[
        ("package.json", r#"{ "devDependencies": { "@sveltejs/kit": "2" } }"#),
        ("src/routes/api/books/+server.ts", "export async function GET() {}\n"),
        ("src/lib/money.ts", "export function formatPrice(cents: number) {\n  return cents / 100;\n}\n"),
        (
            "src/lib/Price.svelte",
            "<script>\n  import { formatPrice } from \"./money\";\n  export let cents;\n</script>\n\n<!-- formatPrice gives euros -->\n\
             <b>{formatPrice(cents)}</b>\n",
        ),
        (
            "src/routes/+page.svelte",
            "<script>\n  import Price from \"$lib/Price.svelte\";\n  const load = () => fetch(\"/api/books\");\n</script>\n\n\
             <Price cents={9} />\n<button on:click={load}>Books</button>\n",
        ),
    ]);
    let a = r.ask("who calls GET /api/books");
    assert_eq!(
        a.headline,
        "`GET /api/books` is handled by `GET`. The graph knows no certain caller of `GET /api/books`. 1 caller may be, \
         matched by path only: `+page.load`."
    );
    let a = r.ask("what depends on formatPrice");
    assert_eq!(
        rows(&a, Certainty::Certain),
        [
            "Price calls formatPrice src/lib/Price.svelte:7",
            "+page is affected in 2 steps, through Price src/routes/+page.svelte:1"
        ]
    );
    // Nothing is said of a language that is not read, or of the comment.
    assert_eq!(a.notes, [""; 0]);
}

#[test]
fn a_call_in_a_component_whose_target_is_not_known_is_told() {
    let r = repo(&[
        ("src/mailer.ts", "export class Mailer {\n  deliver() {}\n}\n"),
        ("src/courier.ts", "export class Courier {\n  deliver() {}\n}\n"),
        (
            "src/Pay.vue",
            "<script setup>\nconst mailer = inject(\"mailer\");\nconst go = () => mailer.deliver();\n</script>\n\
             <template><button @click=\"go\">Pay</button></template>\n",
        ),
    ]);
    let a = r.ask("who calls Mailer.deliver");
    assert_eq!(
        rows(&a, UNKNOWN),
        ["Pay.go calls deliver, which names several things src/Pay.vue:3"]
    );
}

#[test]
fn a_component_is_found_by_its_tag() {
    let component = "<template><slot /></template>\n";
    let r = repo(&[
        ("package.json", r#"{ "dependencies": { "nuxt": "3" } }"#),
        ("components/media/Card.vue", component),
        ("components/BaseButton.vue", component),
        (
            "pages/shop.vue",
            "<template>\n  <MediaCard />\n  <base-button />\n</template>\n",
        ),
    ]);
    for (tag, component, line) in [
        ("MediaCard", "Card", 2),
        ("LazyMediaCard", "Card", 2),
        ("media-card", "Card", 2),
        ("base-button", "BaseButton", 3),
        ("BaseButton", "BaseButton", 3),
    ] {
        let a = r.ask(&format!("who uses {tag}"));
        let row = format!("Shop calls {component} pages/shop.vue:{line}");
        assert_eq!(rows(&a, MAYBE), [row], "{tag}");
        assert_eq!(rows(&a, CERTAIN), [""; 0], "{tag}");
    }
    let refused = r.refused("who uses OtherCard");
    assert!(
        refused
            .reason
            .starts_with("Nothing in the graph is called `OtherCard`."),
        "{}",
        refused.reason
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

/// A graph that another version made is not current, also when no file has changed since.
#[test]
fn a_graph_of_another_version_is_told_as_that_and_not_as_changed_files() {
    let r = repo(&[
        ("app/base.py", "def f():\n    return 1\n"),
        (
            "app/here.py",
            "from app.base import f\n\n\ndef here():\n    return f()\n",
        ),
    ]);
    let made_with = |rules: &str| {
        let record = argus_core::AppRecord {
            kind: "graph".into(),
            id: "rules".into(),
            owner: String::new(),
            seq: 0,
            updated_at: 0,
            data: rules.into(),
        };
        r.store.put_records(&[record]).unwrap();
        argus_retrieve::is_current(&r.store, &r.root).unwrap()
    };
    let behind = AskOptions {
        fresh: false,
        ..r.options()
    };
    let said = |question: &str| r.ask_with(question, &behind);
    let of_changed_files = render_answer(&said("who calls f"));
    assert!(!made_with("{\"index\":1,\"resolve\":1}"));
    let text = render_answer(&said("who calls f"));
    assert!(text.starts_with("`f` has 1 caller: `here`."), "{text}");
    for (which, version, files) in [
        (
            "note",
            "Another version of Argus made this graph, so a link that this one finds can be missing until the \
             repository is indexed again.",
            "Files have changed since the repository was indexed, so a line can be off",
        ),
        (
            "end",
            "; made by another version of Argus\n",
            "; the files have changed since\n",
        ),
    ] {
        assert!(text.contains(version) && !text.contains(files), "{which}: {text}");
        assert!(
            of_changed_files.contains(files) && !of_changed_files.contains(version),
            "{which}"
        );
    }
    for question in ["who calls no_such_name", "who reads table no_such_name"] {
        let text = render_answer(&said(question));
        assert!(
            text.contains(" Another version of Argus made this graph, so a name that this one reads can be missing."),
            "{text}"
        );
    }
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
fn a_question_that_needs_a_fact_is_answered_also_when_a_file_is_gone() {
    let slice = "import { createSlice } from '@reduxjs/toolkit';\n\
                 const cart = createSlice({ name: 'cart', reducers: { addItem(state) { state.push(1); } } });\n\
                 export const { addItem } = cart.actions;\n\
                 export function load(dispatch) { dispatch(addItem(2)); }\n";
    let r = repo(&[
        ("db/schema.sql", "CREATE TABLE books (id INT);\n"),
        (
            "app/books.py",
            "def add(cur):\n    cur.execute(\"INSERT INTO books VALUES (1)\")\n",
        ),
        ("app/gone.py", "def gone():\n    return 1\n"),
        ("web/cart.ts", slice),
    ]);
    std::fs::remove_file(r.root.join("app/gone.py")).unwrap();
    let stale = AskOptions {
        fresh: false,
        ..r.options()
    };
    for (question, row) in [
        ("who writes books", "add writes books app/books.py:2"),
        ("who calls addItem", "load calls addItem web/cart.ts:4"),
    ] {
        let Answer::Given(a) = r.ask_with(question, &stale) else {
            panic!("{question}")
        };
        assert_eq!(rows(&a, CERTAIN), [row]);
    }
    // A mistyped name gets the names that are close then too.
    let mistyped = r.ask_with("who calls addItems", &stale);
    let Answer::Refused(refused) = mistyped else {
        panic!("{mistyped:?}")
    };
    assert!(
        refused.candidates.iter().any(|c| c.name.ends_with("addItem")),
        "{:?}",
        refused.candidates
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
    let told = a.notes.iter().find(|n| n.contains("2 schemas have a table `owners`"));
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
        only.notes.iter().all(|n| !n.contains("schemas have")),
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

#[test]
fn where_a_function_is_defined_names_every_place_it_is_written() {
    let r = repo(&[(
        "shop/price.py",
        "class Price:\n    @property\n    def amount(self):\n        return self._amount\n\n    @amount.setter\n    def amount(self, value):\n        self._amount = value\n",
    )]);
    let found = r.ask("where is amount");
    assert_eq!(
        rows(&found, CERTAIN),
        ["@property def amount(self)  (also defined at 6-8) shop/price.py:2"]
    );
}

#[test]
fn a_call_of_the_library_of_rust_is_none_of_the_function_here() {
    let r = repo(&[
        (
            "src/main.rs",
            "mod notes;\nuse std::fs;\nfn main() {\n    fs::write(\"a\", \"b\").unwrap();\n    std::fs::write(\"a\", \"b\").unwrap();\n    notes::write(\"b\");\n}\nfn later(files: Files) {\n    files.write(\"c\");\n}\n",
        ),
        ("src/notes.rs", "pub fn write(text: &str) {\n    println!(\"{text}\");\n}\n"),
        ("src/log.rs", "pub fn log() {\n    ::std::fs::write(\"log\", \"\").unwrap();\n}\n"),
    ]);
    let a = r.ask("who calls write");
    assert_eq!(rows(&a, Certainty::Certain), ["main calls write src/main.rs:6"]);
    let open: Vec<String> = rows(&a, Certainty::Unknown);
    assert_eq!(open, ["later calls write on an object of unknown type src/main.rs:9"]);
}
