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

const LOANS: &str = "def send(channel, book):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=book)


def take_back(channel, book):
    send(channel, book)
";

const MAILER: &str = "export async function sendMail(to) {
  await relay.sendMail({ to });
}

export async function handleReturned(message) {
  await sendMail(message.content);
}

export async function start(channel) {
  await channel.consume(\"book.returned\", handleReturned);
}
";

/// A test that sends a message does not run what takes it, nor the other way round.
#[test]
fn a_test_behind_a_message_is_not_said_to_cover_what_is_there() {
    let sends = "from loans.desk import take_back\n\n\ndef test_take_back():\n    take_back(None, 1)\n";
    let takes =
        "def test_a_message_comes(channel):\n    channel.basic_consume(queue=\"book.returned\", auto_ack=True)\n";
    let files = [
        ("loans/desk.py", LOANS),
        ("loans/tests/test_desk.py", sends),
        ("mailer/src/mail.ts", MAILER),
    ];
    let (_dir, store) = indexed(&files);
    let text = pack(&store, "fix `sendMail`");
    let last = |text: &str| in_short(text).last().unwrap().to_string();
    assert_eq!(
        last(&text),
        "- No test is known to run `sendMail`. 1 test in 1 file is linked to it through a message, in 5 steps.",
        "{text}"
    );
    assert!(
        text.contains("\n## Tests to run\nloans/tests/test_desk.py: test_take_back 4-5\n"),
        "{text}"
    );

    let (_dir, store) = indexed(&[&files[..1], &[("tests/test_all.py", takes)]].concat());
    let text = pack(&store, "fix `send`");
    assert_eq!(
        last(&text),
        "- No test is known to run `send`. 1 test in 1 file is linked to it through a message, in 2 steps.",
        "{text}"
    );

    // A longer way by calls is a way without a message.
    let night = "import { sendMail } from \"./mail\";

export function closeDesk(channel) {
  channel.sendToQueue(\"book.returned\", \"1\");
  countBooks();
}
function countBooks() {
  writeReport();
}
function writeReport() {
  mailReport();
}
function mailReport() {
  sendMail(\"desk@example.com\");
}
";
    let closes =
        "import { closeDesk } from \"./night\";\n\ntest(\"closes the desk\", () => {\n  closeDesk(channel);\n});\n";
    let more = [("mailer/src/night.ts", night), ("mailer/src/night.test.ts", closes)];
    let (_dir, store) = indexed(&[&files[..], &more[..]].concat());
    let text = pack(&store, "fix `sendMail`");
    assert_eq!(
        last(&text),
        "- Covered by 1 test(s) in 1 file, in 5 steps. 1 more is linked to it through a message.",
        "{text}"
    );
    assert!(
        text.contains("\n## Tests to run\nmailer/src/night.test.ts: closes_the_desk 3-5\n"),
        "{text}"
    );
}

/// What a pack says of the tests: its last sentence under `In short`.
fn of_tests(store: &Store, task: &str) -> String {
    in_short(&pack(store, task)).last().unwrap().to_string()
}

/// The lines of a pack under `Tests to run`.
fn to_run(text: &str) -> Vec<&str> {
    let after = text.split("\n## Tests to run\n").nth(1).unwrap_or("");
    after.lines().take_while(|line| !line.is_empty()).collect()
}

/// Functions that call one another in this order. The last one is not made here.
fn in_a_row(names: &[&str]) -> String {
    let one = |two: &[&str]| format!("export function {}(channel) {{\n  {}(channel);\n}}\n", two[0], two[1]);
    names.windows(2).map(one).collect()
}

const TAKES: &str =
    "def test_a_message_comes(channel):\n    channel.basic_consume(queue=\"book.returned\", auto_ack=True)\n";

/// Whoever sends the message does not call the test that takes it.
#[test]
fn a_test_that_takes_a_message_and_then_runs_the_code_covers_it() {
    let code = "export function escapeText(text) {\n  return text.trim();\n}\n".to_string()
        + &in_a_row(&["writeMail", "writeBody", "writeLine", "escapeText"]);
    let tests = "import { writeMail } from \"./mail\";

test(\"puts a book into the queue\", async () => {
  await channel.sendToQueue(\"book.returned\", \"1\");
});

test(\"writes of the book in the queue\", async () => {
  await channel.consume(\"book.returned\", async (message) => {
    writeMail(message.content);
  });
});
";
    let (_dir, store) = indexed(&[("mailer/src/mail.ts", &code), ("mailer/src/mail.test.ts", tests)]);
    assert_eq!(
        of_tests(&store, "fix `escapeText`"),
        "- Covered by 1 test(s) in 1 file, in 4 steps. 1 more is linked to it through a message."
    );
    let told = impact_of(&store, "escapeText");
    assert!(told[0].ends_with("; 1 test(s), the nearest in 4 steps."), "{told:#?}");
    assert_eq!(
        told[1],
        "1 test(s) linked through a message: puts_a_book_into_the_queue mailer/src/mail.test.ts:3"
    );
}

/// Behind the last step of an impact it is said as in front of it.
#[test]
fn an_impact_counts_a_test_behind_a_message_apart_however_far_it_is() {
    let calls = in_a_row(&["sendMail", "writeMail", "writeBody", "writeLine", "escapeText"]);
    let handles = "export async function handleReturned(channel) {
  await sendMail(channel);
}

export async function start(channel) {
  await channel.consume(\"book.returned\", handleReturned);
}
";
    let sends = "def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")
";
    let code = calls + handles;
    let (_dir, store) = indexed(&[("mailer/src/mail.ts", &code), ("tests/test_desk.py", sends)]);
    let linked = "1 test(s) linked through a message: test_a_book_is_sent tests/test_desk.py:1";
    let near = impact_of(&store, "writeMail");
    assert_eq!(
        near[..2],
        ["3 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).", linked]
    );
    let far = impact_of(&store, "writeLine");
    assert_eq!(
        far[..3],
        [
            "at least 3 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            linked,
            "More lies behind the last step.",
        ]
    );
    assert_eq!(
        of_tests(&store, "fix `writeLine`"),
        "- No test is known to run `writeLine`. 1 test in 1 file is linked to it through a message, in 6 steps."
    );
}

/// What stands behind [`LOANS`]: `end_of_day` calls `close_desk`, and that `take_back`.
const DAY: &str = "

def close_desk(channel, book):
    take_back(channel, book)


def end_of_day(channel, book):
    close_desk(channel, book)
";

/// The way over the message is the shorter one, and the walk to the users keeps that.
#[test]
fn a_test_that_runs_the_code_and_then_reads_its_message_covers_it() {
    let tests = "from loans.desk import close_desk, end_of_day, send


def test_send(channel):
    send(channel, 1)


def test_every_book_is_sent(channel):
    close_desk(channel, 1)
    channel.basic_consume(queue=\"book.returned\", auto_ack=True)
";
    let far = "

def test_the_day_ends(channel):
    end_of_day(channel, 1)
";
    let main = "

if __name__ == \"__main__\":
    test_every_book_is_sent(None)
";
    let files = |tests: &str| indexed(&[("loans/desk.py", &[LOANS, DAY].concat()), ("tests/test_desk.py", tests)]);
    let near = "tests/test_desk.py: test_send 4-5, test_every_book_is_sent 8-10";
    let near_and_main = near.to_string() + ", top-level code";
    // Next to near ones no test further away is told, whether a message is on the way or not. Who calls the
    // test takes nothing from what is known of it.
    for (tests, count, listed) in [
        (tests, 2, near),
        (&[tests, far].concat(), 2, near),
        (&[tests, main].concat(), 3, &near_and_main),
    ] {
        let (_dir, store) = files(tests);
        let text = pack(&store, "fix `send`");
        let covered = format!("- Covered by at least {count} test(s) in 1 file.");
        assert_eq!(in_short(&text).last().unwrap(), &covered);
        assert_eq!(to_run(&text), [listed]);
        let impact = impact_of(&store, "send");
        assert!(!impact.iter().any(|l| l.contains("linked")), "{impact:#?}");
    }
}

#[test]
fn a_test_further_away_takes_nothing_from_what_is_known_of_another() {
    let sends = "export function closeDesk(channel) {
  channel.sendToQueue(\"book.returned\", \"1\");
  countBooks(channel);
}
";
    let calls = in_a_row(&["countBooks", "writeReport", "printReport", "mailReport", "sendMail"]);
    let month = in_a_row(&["endOfMonth", "endOfWeek", "endOfDay", "closeDesk"]);
    let code = [MAILER, sends, &calls, &month].concat();
    let test_of = |name: &str| {
        format!("import {{ {name} }} from \"./mail\";\n\ntest(\"runs {name}\", () => {{\n  {name}(channel);\n}});\n")
    };
    let (night, month) = (test_of("closeDesk"), test_of("endOfMonth"));
    let files = [
        ("mailer/src/mail.ts", code.as_str()),
        ("mailer/src/night.test.ts", &night),
        ("mailer/src/month.test.ts", &month),
    ];
    let (_dir, store) = indexed(&files[..2]);
    assert_eq!(
        of_tests(&store, "fix `sendMail`"),
        "- Covered by 1 test(s) in 1 file, in 6 steps."
    );
    // By calls the other one needs 9 steps, which is more than is looked at.
    let (_dir, store) = indexed(&files);
    assert_eq!(
        of_tests(&store, "fix `sendMail`"),
        "- Covered by at least 1 test(s) in 1 file, in 6 steps. 1 more is linked to it through a message."
    );
    let told = impact_of(&store, "sendMail");
    assert!(
        told[0].ends_with("; at least 1 test(s), the nearest in 6 steps."),
        "{told:#?}"
    );
    // The way of each is its own, also where both lead over `closeDesk`.
    let ids = [resolve_targets(&store, "sendMail").unwrap()[0].id.clone()];
    let found = impact(&store, &ids, &WalkOptions::default()).unwrap();
    let way_to = |test: &Reached| {
        let way = render_impact_chain(&found, &test.node.name, 3000).unwrap();
        let links = way.lines().skip(1).map(|l| l.split(" at ").next().unwrap().to_string());
        links.collect::<Vec<String>>()
    };
    assert_eq!(
        way_to(&found.tests[0]),
        [
            "mailReport calls sendMail",
            "printReport calls mailReport",
            "writeReport calls printReport",
            "countBooks calls writeReport",
            "closeDesk calls countBooks",
            "runs_closeDesk calls closeDesk",
        ]
    );
    assert_eq!(
        way_to(&found.tests_by_message[0])[..3],
        [
            "handleReturned calls sendMail",
            "handleReturned consumes queue book.returned",
            "closeDesk publishes to queue book.returned",
        ]
    );
}

#[test]
fn a_test_behind_a_message_is_listed_next_to_one_that_runs_the_code() {
    let code = [LOANS, DAY].concat();
    let runs = "from loans.desk import end_of_day\n\n\ndef test_end_of_day(channel):\n    end_of_day(channel, 1)\n";
    let files = [
        ("loans/desk.py", code.as_str()),
        ("tests/test_message.py", TAKES),
        ("tests/test_desk.py", runs),
    ];
    let (_dir, store) = indexed(&files);
    let text = pack(&store, "fix `send`");
    assert_eq!(
        in_short(&text).last().unwrap(),
        &"- Covered by 1 test(s) in 1 file, in 4 steps. At least 1 more is linked to it through a message."
    );
    assert_eq!(
        to_run(&text),
        [
            "tests/test_desk.py: test_end_of_day 4-5",
            "tests/test_message.py: test_a_message_comes 1-2"
        ]
    );
    let told = impact_of(&store, "send");
    assert!(told[0].ends_with("; 1 test(s), the nearest in 4 steps."), "{told:#?}");
    assert_eq!(
        told[1],
        "at least 1 test(s) linked through a message: test_a_message_comes tests/test_message.py:1"
    );
    let listed = told.iter().position(|l| l == "## Tests to run (1)").unwrap();
    assert_eq!(told[listed + 1], "hop 4 tests/test_desk.py: test_end_of_day 4-5");

    // As data they are two lists, and the second one is only there when it says something.
    let as_data = |store: &Store| {
        let pack = evidence_pack(store, "fix `send`", &PackOptions::default()).unwrap();
        let pack = serde_json::to_value(pack).unwrap();
        (pack["tests"].clone(), pack.get("tests_by_message").cloned())
    };
    let by_message = serde_json::json!(["tests.test_message.test_a_message_comes"]);
    let (_dir, store) = indexed(&files[..2]);
    assert_eq!(as_data(&store), (serde_json::json!([]), Some(by_message)));
    let (_dir, store) = indexed(&files[..1]);
    assert_eq!(as_data(&store), (serde_json::json!([]), None));
}

const PAY: &str = "export async function pay(message) {
  await channel.sendToQueue(\"order.paid\", message.content);
}

export async function start(channel) {
  await channel.consume(\"order.created\", pay);
}
";

/// Who takes a message is only looked for as far as users are followed.
#[test]
fn a_number_of_tests_behind_a_message_is_not_said_to_be_all() {
    let mails = "import { handleReturned } from \"./mail\";

test(\"mails that a book is back\", async () => {
  await handleReturned({ content: \"1\" });
});
";
    let sends = "from loans.desk import send\n\n\ndef test_send(channel):\n    send(channel, 1)\n";
    let files = [
        ("loans/desk.py", LOANS),
        ("mailer/src/mail.ts", MAILER),
        ("mailer/src/mail.test.ts", mails),
        ("tests/test_message.py", TAKES),
        ("tests/test_desk.py", sends),
    ];
    let (_dir, store) = indexed(&files[..4]);
    assert_eq!(
        of_tests(&store, "fix `send`"),
        "- No test is known to run `send`. At least 1 test in 1 file is linked to it through a message, in 2 steps."
    );
    let (_dir, store) = indexed(&files);
    assert_eq!(
        of_tests(&store, "fix `send`"),
        "- Covered by at least 1 test(s) in 1 file. At least 1 more is linked to it through a message."
    );

    // The test that is known sends to it. The other one is behind the message that it sends itself.
    let books = "export async function bookPaid(message) {
  await ledger.write(message);
}

export async function start(channel) {
  await channel.consume(\"order.paid\", bookPaid);
}
";
    let tests = "import { bookPaid } from \"./book\";

test(\"an order is sent off\", async () => {
  await channel.sendToQueue(\"order.created\", \"1\");
});

test(\"a paid order is booked\", async () => {
  await bookPaid(\"1\");
});
";
    let (_dir, store) = indexed(&[
        ("bill/src/pay.ts", PAY),
        ("bill/src/book.ts", books),
        ("bill/src/book.test.ts", tests),
    ]);
    assert_eq!(
        of_tests(&store, "fix `pay`"),
        "- No test is known to run `pay`. At least 1 test in 1 file is linked to it through a message, in 2 steps."
    );
}

#[test]
fn that_no_test_runs_it_is_not_said_of_a_test() {
    let sends = "def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")
";
    let (_dir, store) = indexed(&[("tests/test_desk.py", sends), ("tests/test_message.py", TAKES)]);
    assert_eq!(
        of_tests(&store, "fix the flaky test `test_a_book_is_sent`"),
        "- 1 test in 1 file is linked to `test_a_book_is_sent` through a message, in 2 steps."
    );
}

/// An impact counts the tests that a change reaches. This one is no such test, but it is not kept back.
#[test]
fn an_impact_names_a_test_that_only_sends_what_the_code_takes() {
    let sends = "def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")
";
    let files = [("mailer/src/mail.ts", MAILER), ("tests/test_desk.py", sends)];
    let told = |files: &[(&str, &str)]| {
        let (_dir, store) = indexed(files);
        impact_of(&store, "handleReturned")
    };
    let mut all = told(&files[..1]);
    assert_eq!(all[0], "1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).");
    let linked = "1 test(s) linked through a message: test_a_book_is_sent tests/test_desk.py:1";
    all.insert(1, linked.to_string());
    assert_eq!(told(&files), all);
}

/// It takes one message and sends the next.
const RESERVES: &str = "def work(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        channel.basic_publish(exchange=\"\", routing_key=\"order.reserved\", body=body)
";

/// One test is before the code and one behind it.
#[test]
fn an_impact_names_the_tests_on_both_sides_of_a_message() {
    let sends = "def test_an_order_is_put(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"1\")
";
    let wait = |n: usize| {
        format!("def test_{n}_is_reserved(channel):\n    channel.basic_consume(queue=\"order.reserved\")\n\n\n")
    };
    let waits = |count: usize| (1..=count).map(wait).collect::<String>();
    let told = |waits: &str| {
        let (_dir, store) = indexed(&[
            ("stock/worker.py", RESERVES),
            ("tests/test_put.py", sends),
            ("tests/test_wait.py", waits),
        ]);
        (of_tests(&store, "fix `work`"), impact_of(&store, "work"))
    };
    let (in_a_pack, impact) = told(&waits(1));
    assert_eq!(
        in_a_pack,
        "- No test is known to run `work`. 2 tests in 2 files are linked to it through a message, the nearest in 2 \
         steps."
    );
    assert_eq!(
        impact[..2],
        [
            "0 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            "2 test(s) linked through a message: test_1_is_reserved tests/test_wait.py:1, test_an_order_is_put \
             tests/test_put.py:1",
        ]
    );
    assert!(!impact.iter().any(|l| l.contains("## Tests to run")), "{impact:#?}");

    // The line names a few. Of the others the walk met one test, and a fixture.
    let fixture = "import pytest


@pytest.fixture(autouse=True)
def what_is_left(channel):
    channel.basic_consume(queue=\"order.reserved\")
";
    let (_, impact) = told(&(waits(9) + fixture));
    let counts = "10 test(s) and 1 fixture linked through a message: test_1_is_reserved ";
    assert!(impact[1].starts_with(counts), "{impact:#?}");
    assert!(impact[1].ends_with(" and 3 more"), "{impact:#?}");
    assert_eq!(
        impact[2..4],
        [
            "## More near tests linked through a message (1)",
            "hop 2 tests/test_wait.py: test_9_is_reserved 33-34",
        ]
    );
}

/// It takes the answer, which is near, and over a longer way it sends the order.
#[test]
fn the_way_to_a_test_has_as_many_steps_as_its_title_says() {
    let test = "def put_order(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"1\")


def test_an_order(channel):
    put_order(channel)
    channel.basic_consume(queue=\"order.reserved\")
";
    let (_dir, store) = indexed(&[("stock/worker.py", RESERVES), ("tests/test_stock.py", test)]);
    let ids = [resolve_targets(&store, "work").unwrap()[0].id.clone()];
    let found = impact(&store, &ids, &WalkOptions::default()).unwrap();
    let way = render_impact_chain(&found, "test_an_order", 3000).unwrap();
    assert_eq!(
        way.lines().collect::<Vec<_>>(),
        [
            "## How test_an_order is reached (3 steps)",
            "work consumes queue order.created at stock/worker.py:2",
            "put_order publishes to queue order.created at tests/test_stock.py:2",
            "test_an_order calls put_order at tests/test_stock.py:6",
        ]
    );
}

const WAITS: &str = "async function nextPaid(channel) {
  await channel.consume(\"order.paid\", print);
}

async function waitForPaid(channel) {
  await nextPaid(channel);
}
";

/// Who sends to it and who reads what it sends are found in two ways, and the first one found is
/// not always the nearest.
#[test]
fn the_nearest_test_behind_a_message_is_told_first() {
    let two = "
test(\"a paid order is told\", async () => {
  await waitForPaid(channel);
});

test(\"an order is sent off\", async () => {
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    let (_dir, store) = indexed(&[
        ("bill/src/pay.ts", PAY),
        ("bill/src/pay.test.ts", &[WAITS, two].concat()),
    ]);
    let text = pack(&store, "fix `pay`");
    assert_eq!(
        in_short(&text).last().unwrap(),
        &"- No test is known to run `pay`. 2 tests in 1 file are linked to it through a message, the nearest in 2 \
          steps."
    );
    assert_eq!(
        to_run(&text),
        ["bill/src/pay.test.ts: an_order_is_sent_off 13-15, a_paid_order_is_told 9-11"]
    );

    // One test that does both is told once, by its shorter way.
    let one = "
test(\"an order that is sent off is paid\", async () => {
  await channel.sendToQueue(\"order.created\", \"1\");
  await waitForPaid(channel);
});
";
    let (_dir, store) = indexed(&[
        ("bill/src/pay.ts", PAY),
        ("bill/src/pay.test.ts", &[WAITS, one].concat()),
    ]);
    assert_eq!(
        of_tests(&store, "fix `pay`"),
        "- No test is known to run `pay`. 1 test in 1 file is linked to it through a message, in 2 steps."
    );
}

#[test]
fn a_guess_on_the_way_over_a_message_is_told() {
    let api = "from fastapi import FastAPI

app = FastAPI()


@app.post(\"/mails\")
def add_mail(db):
    keep_mail(db)


def keep_mail(db):
    db.execute(\"INSERT INTO sent VALUES (1)\")
";
    let worker = "export async function take(message) {
  await fetch(\"http://shop/mails\", { method: \"POST\" });
}

export async function start(channel) {
  await channel.consume(\"order.created\", take);
}
";
    let sends = "def test_an_order(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"{}\")
";
    let asks = "from fastapi.testclient import TestClient
from shop.api import app


def test_add_mail():
    TestClient(app).post(\"/mails\")
";
    let files = [
        ("shop/api.py", api),
        ("worker/src/take.ts", worker),
        ("tests/test_order.py", sends),
        ("tests/test_mail.py", asks),
    ];
    let (_dir, store) = indexed(&files[..3]);
    assert_eq!(
        of_tests(&store, "fix `keep_mail`"),
        "- No test is known to run `keep_mail`. 1 test in 1 file is linked to it through a message, in 5 steps, \
         matched by path only."
    );
    assert_eq!(
        impact_of(&store, "keep_mail")[1],
        "1 test(s) linked through a message, matched by path only: test_an_order tests/test_order.py:1"
    );
    let (_dir, store) = indexed(&files);
    assert_eq!(
        of_tests(&store, "fix `keep_mail`"),
        "- Covered by 1 test(s) in 1 file, in 3 steps, matched by path only. 1 more is linked to it through a message, \
         matched by path only."
    );
}

/// A call whose target is not known is no message.
#[test]
fn that_a_call_may_run_it_is_told_next_to_a_test_behind_a_message() {
    let worker = "export class MailWorker {
  async handleOrder(message, db) {
    await db.query(\"INSERT INTO mails VALUES (1)\");
  }
}

export class PrintWorker {
  async handleOrder(message, db) {
    await db.query(\"INSERT INTO prints VALUES (1)\");
  }
}

export async function start(channel, db) {
  const mails = new MailWorker();
  await channel.consume(\"order.created\", async (message) => { await mails.handleOrder(message, db); });
}
";
    let calls = "import { makeWorker } from \"./setup\";

test(\"an order gives a mail\", async () => {
  const worker = makeWorker(\"mail\");
  await worker.handleOrder({ content: \"1\" }, db);
});
";
    let sends = "def test_an_order(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"{}\")
";
    let (_dir, store) = indexed(&[
        ("worker/src/take.ts", worker),
        ("worker/src/take.test.ts", calls),
        ("tests/test_order.py", sends),
    ]);
    assert_eq!(
        of_tests(&store, "fix `MailWorker.handleOrder`"),
        "- No test is known to run `MailWorker.handleOrder`, but not all that may lead there is known. 1 test in 1 \
         file is linked to it through a message, in 3 steps."
    );

    // The test that sends the message can be the one that calls it.
    let line = "  await worker.handleOrder(";
    let sends = format!("  await channel.sendToQueue(\"order.created\", \"1\");\n{line}");
    let (_dir, store) = indexed(&[
        ("worker/src/take.ts", worker),
        ("worker/src/take.test.ts", &calls.replace(line, &sends)),
    ]);
    assert_eq!(
        impact_of(&store, "MailWorker.handleOrder")[1..3],
        [
            "1 test(s) linked through a message: an_order_gives_a_mail worker/src/take.test.ts:3",
            "1 more call(s) name `handleOrder` and their target is not known: worker/src/take.test.ts:6",
        ]
    );
}

#[test]
fn what_sends_a_message_for_a_test_is_no_test() {
    let tests = "async function putOrder(channel) {
  await channel.sendToQueue(\"order.created\", \"1\");
}

async function putPayment(channel) {
  await channel.sendToQueue(\"order.paid\", \"1\");
}

test(\"both are taken\", async () => {
  await putOrder(channel);
  await putPayment(channel);
});
";
    let worker = "export async function take(message) {
  await ledger.write(message);
}

export async function start(channel) {
  await channel.consume(\"order.created\", take);
  await channel.consume(\"order.paid\", take);
}
";
    let (_dir, store) = indexed(&[("worker/src/take.ts", worker), ("worker/src/take.test.ts", tests)]);
    assert_eq!(
        of_tests(&store, "fix `take`"),
        "- No test is known to run `take`. 1 test in 1 file is linked to it through a message, in 3 steps."
    );
}

#[test]
fn what_takes_a_message_for_a_test_is_no_test() {
    let code = in_a_row(&["reserve", "keepOrder", "writeOrder", "writeLine", "escapeText"]);
    let tests = "import { reserve } from \"./stock\";

async function onOrder(message) {
  await reserve(message.content);
}

test(\"reserves an order\", async () => {
  await channel.consume(\"order.created\", onOrder);
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    let (_dir, store) = indexed(&[("stock/src/stock.ts", &code), ("stock/src/stock.test.ts", tests)]);
    // `reserve` is near enough to be met over the name that is handed on.
    for (name, steps) in [("writeLine", 6), ("reserve", 3)] {
        assert_eq!(
            of_tests(&store, &format!("fix `{name}`")),
            format!(
                "- No test is known to run `{name}`. 1 test in 1 file is linked to it through a message, in {steps} \
                 steps."
            )
        );
    }
    assert_eq!(
        impact_of(&store, "reserve")[..2],
        [
            "0 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            "1 test(s) linked through a message: reserves_an_order stock/src/stock.test.ts:7",
        ]
    );
    assert_eq!(
        impact_of(&store, "writeLine")[..2],
        [
            "3 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            "1 test(s) linked through a message: reserves_an_order stock/src/stock.test.ts:7",
        ]
    );
}

/// The hook runs before the tests: the queue calls what it hands over when one of them sends a message.
#[test]
fn a_hook_that_hands_a_callback_to_a_queue_does_not_run_the_code() {
    let takes = "async function takeBook(message) {\n  await sendMail(message.content);\n}\n\n";
    let hook = |queue: &str, callback: &str| {
        format!("beforeAll(async () => {{\n  await channel.consume(\"{queue}\", {callback});\n}});\n\n")
    };
    let sends = "test(\"a book is back\", async () => {\n  await channel.sendToQueue(\"book.returned\", \"1\");\n});\n";
    let told = |parts: [&str; 3]| {
        let tests = "import { handleReturned, sendMail, start } from \"./mail\";\n\n".to_string() + &parts.concat();
        let (_dir, store) = indexed(&[("mailer/src/mail.ts", MAILER), ("mailer/src/mail.test.ts", &tests)]);
        (of_tests(&store, "fix `sendMail`"), impact_of(&store, "sendMail"))
    };
    let of_its_own = hook("book.returned", "takeBook");
    for (parts, line) in [
        ([takes, &of_its_own, sends], 11),
        (["", &hook("book.returned", "handleReturned"), sends], 7),
    ] {
        let (in_a_pack, impact) = told(parts);
        assert_eq!(
            in_a_pack,
            "- No test is known to run `sendMail`. 2 tests in 1 file are linked to it through a message, the nearest \
             in 2 steps."
        );
        assert!(impact[0].ends_with("; 0 test(s)."), "{impact:#?}");
        let linked = format!(
            "2 test(s) linked through a message: mailer/src/mail.test.ts mailer/src/mail.test.ts:1, a_book_is_back \
             mailer/src/mail.test.ts:{line}"
        );
        assert_eq!(impact[1], linked);
    }

    // Nor does one that calls the code which hands it over. A pack does not walk that far.
    let (in_a_pack, impact) = told(["", "beforeAll(() => start(channel));\n\n", sends]);
    assert_eq!(
        in_a_pack,
        "- No test is known to run `sendMail`. 1 test in 1 file is linked to it through a message, in 3 steps."
    );
    assert_eq!(
        impact[..2],
        [
            "2 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            "2 test(s) linked through a message: mailer/src/mail.test.ts mailer/src/mail.test.ts:1, a_book_is_back \
             mailer/src/mail.test.ts:5",
        ]
    );

    // Who waits until the callback was called runs nothing either.
    let waits = "test(\"the shop has a book back\", async () => {
  await shop.giveBack(\"1\");
  await once(takeBook);
});

";
    assert_eq!(
        told([takes, &of_its_own, &[waits, sends].concat()]).0,
        "- No test is known to run `sendMail`. 3 tests in 1 file are linked to it through a message, the nearest in 2 \
         steps."
    );

    // Where nobody is known to send what the callback takes, the hook is all that is.
    let by_hand = "test(\"takes by hand\", async () => {\n  await takeBook(\"1\");\n});\n";
    for (parts, count) in [
        ([takes, &of_its_own, ""], 1),
        ([takes, &of_its_own, by_hand], 2),
        ([takes, &hook("book.lost", "takeBook"), sends], 1),
    ] {
        let (in_a_pack, impact) = told(parts);
        assert_eq!(in_a_pack, format!("- Covered by {count} test(s) in 1 file."));
        assert!(impact[0].ends_with(&format!("; {count} test(s).")), "{impact:#?}");
    }

    // A test that takes a message can run the code all the same, in a wrapper of its own.
    let wraps = "test(\"a book is mailed again\", async () => {
  await withRetry(handleReturned)({ content: \"1\" });
  await channel.consume(\"mail.sent\", print);
});

";
    assert_eq!(told(["", wraps, sends]).0, "- Covered by 1 test(s) in 1 file.");
}

/// The runner gets one of these tests by its name, so other test code uses it. It is no helper for that.
#[test]
fn a_test_that_the_runner_gets_by_name_is_told_once() {
    let by_name = "import { handleReturned } from \"./mail\";

async function givesABookBack() {
  bus.onReturn(handleReturned);
  await channel.sendToQueue(\"book.returned\", \"1\");
}

test(\"a book is back\", givesABookBack);
";
    let other = |n: usize| {
        format!(
            "\ntest(\"book {n} is back\", async () => {{
  await channel.sendToQueue(\"book.returned\", \"{n}\");
  await once(handleReturned);
}});
"
        )
    };
    let told = |others: usize| {
        let tests = by_name.to_string() + &(1..=others).map(other).collect::<String>();
        let (_dir, store) = indexed(&[("mailer/src/mail.ts", MAILER), ("mailer/src/mail.test.ts", &tests)]);
        impact_of(&store, "handleReturned")
    };
    let head = "1 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s).";
    let near = [
        "## Affected code (1)",
        "hop 1 mailer/src/mail.ts: start 9-11 at 10",
        "## Tests to run (1)",
        "hop 2 mailer/src/mail.test.ts: top-level code",
    ];
    let linked = "2 test(s) linked through a message: book_1_is_back mailer/src/mail.test.ts:10, givesABookBack \
                  mailer/src/mail.test.ts:3";
    assert_eq!(told(1), [&[head, linked][..], &near].concat());

    // The line names a few of them, and the others are listed.
    let told = told(8);
    assert!(told[1].ends_with(" and 1 more"), "{told:#?}");
    let listed = [
        "## More near tests linked through a message (1)",
        "hop 2 mailer/src/mail.test.ts: givesABookBack 3-6",
    ];
    assert_eq!(told[2..], [&near[..], &listed].concat());
}

/// The code calls the fake, and the fake runs nothing of the code: only the message says more.
#[test]
fn a_test_that_names_a_fake_is_told_by_its_message() {
    let code = "export interface Shelf {
  put(order: string): Promise<void>;
}

export async function takeOrder(message) {
  const shelf: Shelf = shelfOf(message);
  await shelf.put(message.content);
}

export async function start(channel) {
  await channel.consume(\"order.created\", takeOrder);
}
";
    let tests = "import { Shelf, takeOrder } from \"./stock\";

class FakeShelf implements Shelf {
  async put(order: string) {
    this.orders.push(order);
  }
}

test(\"takes an order\", async () => {
  await takeOrder({ content: \"1\" });
});

test(\"an order is put\", async () => {
  register(FakeShelf);
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    let (_dir, store) = indexed(&[("stock/src/stock.ts", code), ("stock/src/stock.test.ts", tests)]);
    assert_eq!(
        of_tests(&store, "fix `Shelf`"),
        "- Covered by 1 test(s) in 1 file. 1 more is linked to it through a message."
    );
    let told = impact_of(&store, "Shelf");
    assert_eq!(
        told[1],
        "1 test(s) linked through a message: an_order_is_put stock/src/stock.test.ts:13"
    );
}

/// Code that takes the message `order.created`.
const STOCK: &str = "def reserve(order):
    return order


def work(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)
";

/// The worker of both tests waits for a message. It is known of one of them that it sends it.
#[test]
fn a_test_that_starts_a_worker_is_linked_whoever_sends_the_message() {
    let its_own = "from stock.worker import reserve


def take_orders(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)
";
    let tests = "def test_an_order(worker, channel):
    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"1\")


def test_an_order_of_the_shop(worker, shop):
    shop.order(\"1\")
";
    for (worker, name) in [(its_own, "take_orders"), ("from stock.worker import work\n", "work")] {
        let fixture = format!(
            "import threading

import pytest

{worker}

@pytest.fixture
def worker(channel):
    threading.Thread(target={name}, args=(channel,)).start()
"
        );
        let (_dir, store) = indexed(&[
            ("stock/worker.py", STOCK),
            ("tests/conftest.py", &fixture),
            ("tests/test_stock.py", tests),
        ]);
        assert_eq!(
            of_tests(&store, "fix `reserve`"),
            "- No test is known to run `reserve`. 2 tests in 1 file are linked to it through a message, the nearest \
             in 3 steps."
        );
        assert_eq!(
            impact_of(&store, "reserve")[..2],
            [
                "1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
                "2 test(s) linked through a message: test_an_order_of_the_shop tests/test_stock.py:5, test_an_order \
                 tests/test_stock.py:1",
            ]
        );
    }
}

/// Somebody calls a handler with the message, and a constructor. A test can do so itself.
#[test]
fn a_test_that_calls_a_handler_in_its_own_way_covers_it() {
    let handler = "import { EventPattern } from \"@nestjs/microservices\";

export async function reserve(order) {
  return order;
}

export class Stock {
  @EventPattern(\"order.created\")
  async takeOrder(order) {
    await reserve(order);
  }
}
";
    let constructor = "export async function reserve(order) {
  return order;
}

export class Stock {
  constructor(channel) {
    channel.consume(\"order.created\", (order) => reserve(order));
  }
}
";
    let sends = "test(\"an order is sent\", async () => {
  await channel.sendToQueue(\"order.created\", \"1\");
});
";
    for (code, runs) in [
        (
            handler,
            "const stock = new Stock();\n  await withRetry(stock.takeOrder)(\"1\");",
        ),
        (constructor, "expect(new Stock(channel)).toBeTruthy();"),
    ] {
        let test =
            format!("import {{ Stock }} from \"./stock\";\n\ntest(\"runs\", async () => {{\n  {runs}\n}});\n\n{sends}");
        let (_dir, store) = indexed(&[("stock/src/stock.ts", code), ("stock/src/stock.test.ts", &test)]);
        assert_eq!(of_tests(&store, "fix `reserve`"), "- Covered by 1 test(s) in 1 file.");
        let head = &impact_of(&store, "reserve")[0];
        assert!(head.ends_with("; 1 test(s)."), "{head}");
    }
}

/// A thread calls what a test hands to it, and the message says no more of that test. What takes the
/// message itself waits for it.
#[test]
fn a_helper_that_a_test_hands_to_a_thread_runs_the_code() {
    let helper = "def run_worker(channel):\n    work(channel)\n\n\n";
    let told = |helper: &str, lines: &str| {
        let test = format!(
            "import threading

from stock.worker import reserve, work


{helper}def test_an_order(channel):
{lines}    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"1\")
"
        );
        let (_dir, store) = indexed(&[("stock/worker.py", STOCK), ("tests/test_stock.py", &test)]);
        let impact = impact_of(&store, "reserve");
        let of_tests_in_it = impact.into_iter().filter(|l| l.to_lowercase().contains("test"));
        (of_tests(&store, "fix `reserve`"), of_tests_in_it.collect::<Vec<_>>())
    };
    let hands = |name: &str| format!("    threading.Thread(target={name}, args=(channel,)).start()\n");
    let (in_a_pack, impact) = told(helper, &hands("run_worker"));
    assert_eq!(in_a_pack, "- Covered by 1 test(s) in 1 file.");
    assert_eq!(
        impact,
        [
            "1 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s).",
            "## Tests to run (1)",
            "hop 3 tests/test_stock.py: test_an_order 10-12",
            "## Test code that uses it and is no test (1)",
            "hop 2 tests/test_stock.py: run_worker 6-7",
        ]
    );

    let (in_a_pack, impact) = told("", &hands("work"));
    assert_eq!(
        in_a_pack,
        "- No test is known to run `reserve`. 1 test in 1 file is linked to it through a message, in 3 steps."
    );
    assert_eq!(
        impact,
        [
            "1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).",
            "1 test(s) linked through a message: test_an_order tests/test_stock.py:6",
        ]
    );

    // A test that names the code as well is met over that name. The helper is told all the same.
    let (in_a_pack, impact) = told(
        helper,
        &format!("    channel.on_order = reserve\n{}", hands("run_worker")),
    );
    assert_eq!(
        in_a_pack,
        "- Covered by 1 test(s) in 1 file, in 2 steps. 1 more is linked to it through a message."
    );
    assert_eq!(
        impact,
        [
            "1 symbol(s) affected in 1 file(s), 1 service(s); 1 test(s), the nearest in 2 steps.",
            "1 test(s) linked through a message: test_an_order tests/test_stock.py:10",
            "## Tests to run (1)",
            "hop 2 tests/test_stock.py: run_worker 6-7",
        ]
    );

    // Nobody is known to send what this helper waits for: it is told as a test, and the message of the other.
    let waits = "def run_worker(channel):
    for _, _, body in channel.basic_consume(queue=\"order.lost\"):
        reserve(body)


";
    let (in_a_pack, _) = told(waits, &hands("run_worker"));
    assert_eq!(
        in_a_pack,
        "- Covered by 1 test(s) in 1 file, in 1 steps. 1 more is linked to it through a message."
    );
}

/// A queue and the constant that holds it can have one name. Who adds to it uses the constant, and
/// sends to the worker in the same file.
#[test]
fn a_test_that_uses_a_constant_covers_it_whatever_it_sends() {
    let mails = "import { Queue, Worker } from \"bullmq\";

export const mails = new Queue(\"mails\", { connection });

export async function handleMail(job) {
  await relay.deliver(job.data);
}

export const mailWorker = new Worker(\"mails\", handleMail, { connection });
";
    let test = "import { mails } from \"../src/mails\";

test(\"a bill is mailed\", async () => {
  await mails.add(\"bill\", { to: \"dev@example.org\" });
});
";
    let (_dir, store) = indexed(&[("mail/src/mails.ts", mails), ("mail/test/mails.test.ts", test)]);
    let named = resolve_targets(&store, "mails").unwrap();
    assert!(named.len() > 1, "{named:?}");
    let ids: Vec<String> = named.into_iter().map(|n| n.id).collect();
    let found = impact(&store, &ids, &WalkOptions::default()).unwrap();
    let text = render_impact(&found, "", 3000);
    assert!(text.contains("; 1 test(s).\n## Tests to run (1)\n"), "{text}");
}

/// A row that both touch says less than the message: that is what a question says of the test too.
#[test]
fn a_test_that_sends_a_message_and_then_reads_the_row_is_told_by_the_message() {
    let worker = "import psycopg2


def reserve(order):
    psycopg2.connect(\"\").cursor().execute(\"INSERT INTO reservations (id) VALUES (%s)\", (order,))


def work(channel):
    for _, _, body in channel.basic_consume(queue=\"order.created\"):
        reserve(body)
";
    let reads = "    cursor = psycopg2.connect(\"\").cursor()\n    cursor.execute(\"SELECT id FROM reservations\")\n";
    let sends = "    channel.basic_publish(exchange=\"\", routing_key=\"order.created\", body=\"1\")\n";
    let told = |lines: &[&str]| {
        let test = "import psycopg2\n\n\ndef test_an_order(channel):\n".to_string() + &lines.concat();
        let (_dir, store) = indexed(&[("stock/worker.py", worker), ("tests/test_stock.py", &test)]);
        let impact = impact_of(&store, "reserve");
        (of_tests(&store, "fix `reserve`"), impact[..2].join("\n"))
    };
    assert_eq!(
        told(&[sends, reads]),
        (
            "- No test is known to run `reserve`. 1 test in 1 file is linked to it through a message, in 3 steps."
                .to_string(),
            "1 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).\n1 test(s) linked through a message: \
             test_an_order tests/test_stock.py:4"
                .to_string()
        )
    );
    // Without a message the row is all that is known.
    let (in_a_pack, impact) = told(&[reads]);
    assert!(in_a_pack.starts_with("- Covered by 1 test(s) in 1 file"), "{in_a_pack}");
    assert!(impact.contains("; 1 test(s)."), "{impact}");
}

/// pytest runs each of them by itself, and a `main` at the end of the file is no test beside them.
#[test]
fn a_test_that_another_one_calls_is_told_behind_a_message() {
    let tests = "def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")


def test_no_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"\")


def test_all(channel):
    test_a_book_is_sent(channel)
    test_no_book_is_sent(channel)


if __name__ == \"__main__\":
    test_a_book_is_sent(None)
    test_all(None)
";
    let (_dir, store) = indexed(&[("mailer/src/mail.ts", MAILER), ("tests/test_desk.py", tests)]);
    let text = pack(&store, "fix `handleReturned`");
    assert_eq!(
        in_short(&text).last().unwrap(),
        &"- No test is known to run `handleReturned`. 3 tests in 1 file are linked to it through a message, the \
          nearest in 2 steps."
    );
    assert_eq!(
        to_run(&text),
        ["tests/test_desk.py: test_a_book_is_sent 1-2, test_no_book_is_sent 5-6"]
    );
    assert_eq!(
        impact_of(&store, "handleReturned")[1],
        "3 test(s) linked through a message: test_a_book_is_sent tests/test_desk.py:1, test_no_book_is_sent \
         tests/test_desk.py:5, test_all tests/test_desk.py:9"
    );
}

/// A fixture serves the tests beside it.
#[test]
fn a_fixture_behind_a_message_is_not_counted_as_a_test() {
    let fixture = "import pytest


@pytest.fixture(autouse=True)
def first_book(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")
";
    let test = "


def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"2\")
";
    let told = |tests: &str| {
        let (_dir, store) = indexed(&[("mailer/src/mail.ts", MAILER), ("tests/test_desk.py", tests)]);
        let linked = impact_of(&store, "handleReturned").swap_remove(1);
        (of_tests(&store, "fix `handleReturned`"), linked)
    };
    assert_eq!(
        told(fixture),
        (
            "- No test is known to run `handleReturned`. 1 fixture in 1 file is linked to it through a message, in 2 \
             steps."
                .to_string(),
            "1 fixture linked through a message: first_book tests/test_desk.py:4".to_string(),
        )
    );
    assert_eq!(
        told(&[fixture, test].concat()),
        (
            "- No test is known to run `handleReturned`. 1 test and 1 fixture in 1 file are linked to it through a \
             message, the nearest in 2 steps."
                .to_string(),
            "1 test(s) and 1 fixture linked through a message: first_book tests/test_desk.py:4, test_a_book_is_sent \
             tests/test_desk.py:10"
                .to_string(),
        )
    );
}

/// The fixture is the nearest, and no test.
#[test]
fn the_tests_behind_a_message_are_listed_and_not_the_fixture_beside_them() {
    let fixture = "import pytest


@pytest.fixture(autouse=True)
def first_book(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")
";
    let helper = "def give_back(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"2\")
";
    let test = "from tests.helpers import give_back\n\n\ndef test_a_book_is_back(channel):\n    give_back(channel)\n";
    let files = [
        ("mailer/src/mail.ts", MAILER),
        ("tests/conftest.py", fixture),
        ("tests/helpers.py", helper),
        ("tests/test_desk.py", test),
    ];
    let listed = |files: &[(&str, &str)]| {
        let (_dir, store) = indexed(files);
        let text = pack(&store, "fix `handleReturned`");
        to_run(&text).join("\n")
    };
    assert_eq!(listed(&files), "tests/test_desk.py: test_a_book_is_back 4-5");
    assert_eq!(listed(&files[..2]), "tests/conftest.py: first_book 4-6");
}

/// The sentence has their number.
#[test]
fn tests_behind_a_message_are_listed_in_a_few_files() {
    let waits = "def test_a_message_comes(channel):\n    channel.basic_consume(queue=\"book.returned\")\n";
    let paths: Vec<String> = (1..=5).map(|n| format!("tests/test_{n}.py")).collect();
    let mut files = vec![("loans/desk.py", LOANS)];
    files.extend(paths.iter().map(|path| (path.as_str(), waits)));
    let (_dir, store) = indexed(&files);
    let text = pack(&store, "fix `send`");
    assert_eq!(
        in_short(&text).last().unwrap(),
        &"- No test is known to run `send`. 5 tests in 5 files are linked to it through a message, the nearest in 2 \
          steps."
    );
    assert_eq!(
        to_run(&text),
        [
            "tests/test_1.py: test_a_message_comes 1-2",
            "tests/test_2.py: test_a_message_comes 1-2",
            "tests/test_3.py: test_a_message_comes 1-2",
        ]
    );
}

/// The code that runs `take` sends a message of its own, some steps away. Who reads that one is not
/// looked for.
#[test]
fn that_more_tests_can_be_behind_a_message_is_said() {
    let takes = "def take(channel):
    channel.basic_consume(queue=\"book.returned\", auto_ack=True)


def take_twice(channel):
    take(channel)


def end_of_day(channel):
    take_twice(channel)
";
    let sends = "    channel.basic_publish(exchange=\"\", routing_key=\"desk.closed\", body=\"1\")\n";
    let later = "\n\ndef end_of_week(channel):\n    end_of_day(channel)\n";
    let tests = "def test_a_book_is_sent(channel):
    channel.basic_publish(exchange=\"\", routing_key=\"book.returned\", body=\"1\")


def test_the_desk_closes(channel):
    channel.basic_consume(queue=\"desk.closed\", auto_ack=True)
";
    let told = |code: &[&str]| {
        let (_dir, store) = indexed(&[("loans/desk.py", &code.concat()), ("tests/test_desk.py", tests)]);
        let linked = impact_of(&store, "take").swap_remove(1);
        (of_tests(&store, "fix `take`"), linked)
    };
    let is_linked = |more: &str| {
        (
            format!(
                "- No test is known to run `take`. {more}1 test in 1 file is linked to it through a message, in 2 \
                 steps."
            ),
            format!(
                "{}1 test(s) linked through a message: test_a_book_is_sent tests/test_desk.py:1",
                more.to_lowercase()
            ),
        )
    };
    assert_eq!(told(&[takes]), is_linked(""));
    assert_eq!(told(&[takes, sends]), is_linked("At least "));
    assert_eq!(
        told(&[takes, later, sends]),
        is_linked("At least "),
        "a step further away"
    );
}

/// What `make` gives, when it comes to an end. A way that leads round in a circle has none.
fn in_time(make: impl FnOnce() -> String + Send + 'static) -> String {
    let (told, made) = std::sync::mpsc::channel();
    std::thread::spawn(move || told.send(make()));
    let limit = std::time::Duration::from_secs(60);
    made.recv_timeout(limit).expect("it comes to an end")
}

const TESTS_OF_ONE_TABLE: &str = "def row_of(db):
    return db.execute(\"SELECT number FROM stock\").fetchone()


def number_of(db):
    return row_of(db)[0]


def test_one_book(db):
    db.execute(\"INSERT INTO stock VALUES (1)\")
    assert number_of(db) == 1


def test_two_books(db):
    db.execute(\"INSERT INTO stock VALUES (2)\")
    assert number_of(db) == 2
";

/// It writes a row, or sends a message, and uses the helper that reads it. Another test that does so can
/// break with it.
#[test]
fn a_test_is_not_one_of_the_tests_that_lead_to_it() {
    let told = in_time(|| {
        let (_dir, store) = indexed(&[("tests/test_stock.py", TESTS_OF_ONE_TABLE)]);
        let ids = [resolve_targets(&store, "test_one_book").unwrap()[0].id.clone()];
        let found = impact(&store, &ids, &WalkOptions::default()).unwrap();
        let tests: Vec<&str> = found.tests.iter().map(|r| r.node.name.as_str()).collect();
        let way = render_impact_chain(&found, "test_two_books", 3000).unwrap();
        [
            &of_tests(&store, "fix `test_one_book`"),
            &tests.join(", "),
            way.as_str(),
        ]
        .join("\n")
    });
    assert_eq!(
        told,
        "- Covered by 1 test(s) in 1 file, matched by name only.\n\
         test_two_books\n\
         ## How test_two_books is reached (4 steps)\n\
         test_one_book writes table stock at tests/test_stock.py:10 [inferred 0.50]\n\
         row_of reads table stock at tests/test_stock.py:2 [inferred 0.50]\n\
         number_of calls row_of at tests/test_stock.py:6\n\
         test_two_books calls number_of at tests/test_stock.py:16\n"
    );
    // The helper is one also where nobody else uses it.
    let alone = TESTS_OF_ONE_TABLE.split("\n\n\ndef test_two_books").next().unwrap();
    let (_dir, store) = indexed(&[("tests/test_stock.py", alone)]);
    assert_eq!(
        impact_of(&store, "test_one_book")[0],
        "0 symbol(s) affected in 0 file(s), 0 service(s); 0 test(s)."
    );

    let takes = "from threading import Thread


def fake_worker(channel):
    channel.basic_consume(queue=\"order.fake\", auto_ack=True)
";
    let test = |name: &str| {
        format!(
            "\n\ndef {name}(channel):\n    Thread(target=fake_worker, args=(channel,)).start()\n    \
             channel.basic_publish(exchange=\"\", routing_key=\"order.fake\", body=\"1\")\n"
        )
    };
    let tests = [takes, &test("test_an_order"), &test("test_two_orders")].concat();
    let told = in_time(move || {
        let (_dir, store) = indexed(&[("tests/test_stock.py", &tests)]);
        of_tests(&store, "fix `test_an_order`")
    });
    assert_eq!(
        told,
        "- 1 test in 1 file is linked to `test_an_order` through a message, in 3 steps."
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
