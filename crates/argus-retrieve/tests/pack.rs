//! What an evidence pack says: whole functions, each thing once, and no more
//! than the graph knows.
use argus_core::{kind, FileRec, ParsedFile, SymbolRec};
use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::collections::BTreeSet;

/// A graph of these files.
fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

fn pack(store: &Store, task: &str, budget: usize) -> EvidencePack {
    let opts = PackOptions {
        budget,
        ..PackOptions::default()
    };
    let pack = evidence_pack(store, task, &opts).unwrap();
    assert_eq!(pack.tokens, budget::count(&pack.text));
    pack
}

const EDGES: &str =
    "Edges without a mark were resolved from the source and need no re-checking; only those marked inferred or unresolved do.\n";

const CART: &[(&str, &str)] = &[
    (
        "shop/cart.py",
        "def total(items, rate):\n    \"\"\"The sum of a cart.\"\"\"\n    return add(items) * rate\n\n\ndef add(items):\n    \"\"\"Adds the prices.\"\"\"\n    return sum(items)\n",
    ),
    (
        "shop/checkout.py",
        "from shop.cart import total\n\n\ndef checkout(items):\n    \"\"\"Pays for a cart.\"\"\"\n    return total(items, 2)\n",
    ),
    (
        "tests/test_cart.py",
        "from shop.cart import total\n\n\ndef test_a_cart_without_items():\n    assert total([], 1) == 0\n\n\ndef test_a_cart_with_items():\n    assert total([1], 1) == 1\n",
    ),
];

#[test]
fn a_pack_says_each_thing_once() {
    let (_dir, store) = indexed(CART);
    let found = pack(&store, "`total` rounds too early", 1500);
    let expected = format!(
        "# Context for: `total` rounds too early

## In short
- Changing `total` affects 1 symbol(s) in 1 file, directly.
- Covered by 2 test(s) in 1 file.
{EDGES}
## Start here
shop/cart.py:1-3  function total
```
def total(items, rate):
    \"\"\"The sum of a cart.\"\"\"
    return add(items) * rate
```

## Used by (affected if the starting points change)
hop 1 shop/checkout.py: checkout 4-6 at 6

## Tests to run
tests/test_cart.py: test_a_cart_with_items 8-9, test_a_cart_without_items 4-5

## Uses (what the starting points call or depend on)
shop/cart.py:6-8  def add(items)  -- Adds the prices.
commit (not a git repository)
"
    );
    assert_eq!(found.text, expected);
    assert_eq!((found.shown, found.omitted), (5, 0));
    assert_eq!(pack(&store, "`total` rounds too early", 1500).text, expected);
}

/// `settle_order` with 120 lines, of which line 92 is about the currency, and
/// after it a short function.
fn orders() -> String {
    let step = |n: usize| match n {
        92 => "    use_currency(card)\n".to_string(),
        n => format!("    step_{n} = next_step({n})\n"),
    };
    let steps: String = (2..120).map(step).collect();
    format!(
        "def settle_order(order, card):\n{steps}    return order\n\n\ndef refund_order(order):\n    order.paid = 0\n    return order\n"
    )
}

/// The numbers of the lines that a source block of `file` says it does not
/// show. Every other line of it has to be the line of the file at its place.
fn not_shown(block: &str, file: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = file.lines().collect();
    let (mut at, mut gaps) = (start, Vec::new());
    for line in block.lines() {
        let numbers = line.strip_prefix("... line").and_then(|l| l.strip_suffix(" not shown"));
        let Some(numbers) = numbers else {
            assert_eq!(line, lines[at - 1], "line {at}\n{block}");
            at += 1;
            continue;
        };
        let numbers = numbers.trim_start_matches('s').trim();
        let (from, to) = numbers.split_once('-').unwrap_or((numbers, numbers));
        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
        assert_eq!(from, at, "{block}");
        gaps.push((from, to));
        at = to + 1;
    }
    assert_eq!(at, end + 1, "{block}");
    gaps
}

#[test]
fn a_function_is_whole_or_says_which_lines_are_missing() {
    let file = orders();
    let (_dir, store) = indexed(&[("shop/orders.py", &file)]);
    let task = "`settle_order` and `refund_order` forget the currency";
    let small = pack(&store, task, 600);
    let blocks: Vec<&str> = small.text.split("```\n").skip(1).step_by(2).collect();
    assert_eq!(blocks.len(), 2, "{}", small.text);
    // The long one is the better starting point, and still the other is whole.
    let gaps = not_shown(blocks[0], &file, 1, 120);
    assert!(
        gaps.len() == 2 && blocks[0].contains("    use_currency(card)\n"),
        "{gaps:?}"
    );
    assert_eq!(
        blocks[1],
        "def refund_order(order):\n    order.paid = 0\n    return order\n"
    );
    assert_eq!(small.full_sources.len(), 1);

    let large = pack(&store, task, 6000);
    let blocks: Vec<&str> = large.text.split("```\n").skip(1).step_by(2).collect();
    assert_eq!(not_shown(blocks[0], &file, 1, 120), []);
    assert_eq!(large.full_sources.len(), 2);

    for budget in [200, 250, 300, 400, 500, 800, 1000, 1500, 2500] {
        let found = pack(&store, task, budget);
        assert!(found.tokens <= budget, "{} of {budget}\n{}", found.tokens, found.text);
        assert_eq!(found.text, pack(&store, task, budget).text);
    }
}

#[test]
fn what_lies_in_a_source_that_is_shown_is_not_printed_again() {
    let cart = "class Cart:\n    def total(self):\n        return self.sum\n";
    let guide = "# Guide\n\n## Rollback\nRun the script.\n";
    let (_dir, store) = indexed(&[("shop/cart.py", cart), ("docs/guide.md", guide)]);
    let starts = |task: &str| {
        let text = pack(&store, task, 1500).text;
        text.split("## Start here\n").nth(1).unwrap().to_string()
    };
    let above = format!(
        "shop/cart.py:1-3  class Cart\n```\n{cart}```\nshop/cart.py:2-3  method Cart.total  (in the source above)\n"
    );
    let found = starts("`Cart` and `Cart.total` need a currency");
    assert!(found.starts_with(&above), "{found}");
    let below = format!(
        "docs/guide.md:3-4  section guide.md.Rollback  (in the source below)\ndocs/guide.md:1-4  document docs.guide.guide.md\n```\n{guide}```\n"
    );
    let found = starts("the rollback section of the guide needs a step");
    assert!(found.starts_with(&below), "{found}");
}

#[test]
fn a_document_gets_no_sentence_about_users_and_tests() {
    let (_dir, store) = indexed(&[("docs/guide.md", "# Guide\n\nRun the rollback script.\n")]);
    let text = pack(&store, "explain the rollback in the guide", 1500).text;
    let start = format!("# Context for: explain the rollback in the guide\n{EDGES}\n## Start here\n");
    assert!(text.starts_with(&start), "{text}");
}

#[test]
fn a_missing_link_is_no_proof_that_nothing_uses_a_function() {
    let (_dir, store) = indexed(&[
        (
            "shop/rules.py",
            "def apply_discount(order):\n    return order\n\n\ndef apply_voucher(order):\n    return order\n\n\ndef run(order):\n    return order\n",
        ),
        ("shop/table.py", "RULES = [\"apply_discount\"]\n"),
        ("shop/other.py", "NAME = \"apply_discount\"\nMORE = [\"apply_discount\"]\n"),
    ]);
    let text = pack(
        &store,
        "`apply_discount`, `apply_voucher` and `run()` lose the order",
        1500,
    )
    .text;
    let expected = "## In short
- The graph knows no user of apply_discount, but the name `apply_discount` is also in 2 files: shop/other.py:1, shop/table.py:1
- The graph knows no user of apply_voucher, and no other code of its language names it.
- The graph knows no user of run, but not every place with the name was looked at.
- The graph knows no test that reaches the starting points.
";
    assert!(text.contains(expected), "{text}");
}

#[test]
fn a_call_without_a_known_target_is_named_before_a_test() {
    let store_file = "export class Store {\n  render(name: string): string {\n    return name;\n  }\n}\n";
    let other = "export function render(view: string): string {\n  return view;\n}\n";
    let user = "export function send(templates: any): string {\n  return templates.render(\"mail\");\n}\n";
    let test = "it(\"sends\", () => {\n  send({ render: () => \"\" });\n});\n";
    let (_dir, store) = indexed(&[
        ("src/store.ts", store_file),
        ("src/view.ts", other),
        ("src/send.ts", user),
        ("src/a.test.ts", test),
    ]);
    let text = pack(&store, "`Store.render` should escape the values", 1500).text;
    let user = "- The graph knows no user of Store.render, but the name `render` is also in 2 files: src/send.ts:2, src/a.test.ts:2\n";
    assert!(text.contains(user), "{text}");
}

#[test]
fn without_the_files_a_pack_says_only_what_the_graph_knows() {
    let (dir, store) = indexed(&[("shop/rules.py", "def apply_discount(order):\n    return order\n")]);
    std::fs::remove_dir_all(dir.path().join("shop")).unwrap();
    let text = pack(&store, "`apply_discount` loses the order", 1500).text;
    assert!(
        text.contains(
            "- The graph knows no user of apply_discount, but not every place with the name was looked at.\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("```\ndef apply_discount(order):\n    return order\n```\n"),
        "{text}"
    );
}

/// A button that 30 pages use, and a label that one of them needs too.
fn pages() -> Vec<(String, String)> {
    let page = |n: usize| {
        let text = format!("from shop.ui import button\n\n\ndef page_{n}():\n    return button(\"{n}\")\n");
        (format!("shop/page_{n}.py"), text)
    };
    let mut files: Vec<(String, String)> = (10..40).map(page).collect();
    files.push((
        "shop/ui.py".to_string(),
        "def button(text):\n    return text\n\n\ndef label_of(order):\n    return order\n".to_string(),
    ));
    files.push((
        "shop/invoice.py".to_string(),
        "from shop.ui import label_of\n\n\ndef invoice(order):\n    return label_of(order)\n".to_string(),
    ));
    files
}

#[test]
fn a_shared_part_shows_a_few_users_and_the_number_of_the_others() {
    let files = pages();
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let (_dir, store) = indexed(&files);
    let found = pack(&store, "`button` and `label_of` cut the text", 1500);
    let text = &found.text;
    assert!(
        text.contains("- Changing the starting points affects at least 31 symbol(s) in 31 files, directly.\n"),
        "{text}"
    );
    let users = text.split("\n## Used by").nth(1).unwrap().split("\n\n").next().unwrap();
    assert_eq!(users.matches("shop/page_").count(), 5, "{users}");
    assert!(users.contains("\nand 25 more that use button directly\n"), "{users}");
    assert!(
        users.contains("\nhop 1 shop/invoice.py: invoice 4-5 at 5 (uses label_of)\n"),
        "{users}"
    );
    assert!(
        text.contains("- The graph knows no test that reaches the starting points.\n"),
        "{text}"
    );
    assert_eq!(found.omitted, 0, "the others are counted there\n{text}");
}

#[test]
fn who_uses_a_method_uses_its_class() {
    let cart = "class Cart:
    def total(self):
        return self.add()

    def add(self):
        return 1


def open_cart() -> Cart:
    return Cart()
";
    let checkout = "from shop.cart import open_cart\n\n\ndef checkout():\n    return open_cart().total()\n";
    let test = "from shop.cart import open_cart\n\n\ndef test_add():\n    assert open_cart().add() == 1\n";
    let (_dir, store) = indexed(&[
        ("shop/cart.py", cart),
        ("shop/checkout.py", checkout),
        ("tests/test_cart.py", test),
    ]);
    let about_the_class = |store: &Store| {
        let opts = PackOptions {
            budget: 1500,
            max_seeds: 1,
            ..PackOptions::default()
        };
        evidence_pack(store, "`Cart` rounds too early", &opts).unwrap().text
    };
    let text = about_the_class(&store);
    let short = "## In short
- Changing `Cart` affects 2 symbol(s) in 2 files, directly.
- Covered by 1 test(s) in 1 file.
";
    assert!(text.contains(short), "{text}");
    let users = "## Used by (affected if the starting points change)
hop 1 shop/cart.py: open_cart 9-10 at 10
hop 1 shop/checkout.py: checkout 4-5 at 5 (total)

## Tests to run
tests/test_cart.py: test_add 4-5
";
    let found: BTreeSet<&str> = text.lines().collect();
    assert!(users.lines().all(|line| found.contains(line)), "{text}");

    // Its own methods are no users of it.
    let (_dir, store) = indexed(&[("shop/cart.py", &cart[..cart.find("def open_cart").unwrap()])]);
    let text = about_the_class(&store);
    assert!(
        text.contains("- The graph knows no user of Cart, and no other code"),
        "{text}"
    );
}

#[test]
fn a_type_of_the_signature_comes_first_among_what_is_used() {
    let (_dir, store) = indexed(&[(
        "src/cart.ts",
        "export class Zone {\n  rates: number[] = [];\n}\nexport function add(rates: number[]): number {\n  return rates.length;\n}\nexport function total(zone: Zone): number {\n  return add(new Zone(zone).rates);\n}\n",
    )]);
    let text = pack(&store, "`total` rounds too early", 1500).text;
    let uses = "## Uses (what the starting points call or depend on)\nsrc/cart.ts:1-3  class Zone\nsrc/cart.ts:4-6  function add(rates: number[]): number\n";
    assert!(text.contains(uses), "{text}");
}

#[test]
fn a_value_takes_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let symbol = |name: &str, kind: &str, line: i64, signature: &str| SymbolRec {
        id: name.to_string(),
        name: name.to_string(),
        qualified_name: format!("src.orders.{name}"),
        kind: kind.to_string(),
        signature: signature.to_string(),
        body: format!("{signature} // all of it"),
        file_path: "src/orders.ts".to_string(),
        start_line: line,
        end_line: line,
        ..SymbolRec::default()
    };
    let file = ParsedFile {
        file: Some(FileRec {
            path: "src/orders.ts".to_string(),
            ..FileRec::default()
        }),
        symbols: vec![
            symbol("taxRate", kind::CONSTANT, 1, "const taxRate = 0.2"),
            symbol("parseOrder", kind::FUNCTION, 2, "function parseOrder()"),
        ],
        ..ParsedFile::default()
    };
    store.insert_parsed(&file, "", 0).unwrap();
    let text = pack(&store, "`taxRate` is wrong in `parseOrder`", 1500).text;
    let starts = "## Start here\nsrc/orders.ts:2  function parseOrder\n```\nfunction parseOrder() // all of it\n```\nsrc/orders.ts:1  const taxRate = 0.2\n";
    assert!(text.contains(starts), "{text}");
}

#[test]
fn what_finds_no_room_is_named_with_its_place() {
    let users: String = (10..29)
        .map(|n| format!("\n\ndef user_number_{n}(items):\n    return total(items, {n})\n"))
        .collect();
    let users = format!("from shop.cart import total\n{users}");
    let mut files = CART.to_vec();
    files.push(("shop/users.py", &users));
    let (_dir, store) = indexed(&files);
    let found = pack(&store, "`total` rounds too early", 400);
    assert!(found.tokens <= 400 && found.omitted > 8, "{}", found.text);
    let last = found.text.lines().rev().nth(1).unwrap();
    let start = format!("{} more symbol(s) not shown: used by shop/users.py: ", found.omitted);
    assert!(last.starts_with(&start) && last.ends_with("; ..."), "{last}");
    let named: Vec<&str> = last
        .split([' ', ':'])
        .filter(|w| w.starts_with("user_number_"))
        .collect();
    assert!((1..=8).contains(&named.len()), "{last}");
    for name in named {
        assert_eq!(found.text.matches(name).count(), 1, "{}", found.text);
        let line = users
            .lines()
            .position(|l| l.starts_with(&format!("def {name}(")))
            .unwrap()
            + 1;
        assert!(last.contains(&format!("{name} {line}-{}", line + 1)), "{last}");
    }
}

/// The sections of a pack about the way from one thing to another.
fn ways(store: &Store, task: &str) -> String {
    let text = pack(store, task, 1500).text;
    let sections = text.split("\n## ").filter(|section| section.starts_with("From "));
    sections.collect()
}

#[test]
fn the_way_between_two_names_that_are_written_as_code_is_told() {
    let mut files = CART.to_vec();
    files.push((
        "shop/till.py",
        "from shop.checkout import checkout\n\n\nclass Till:\n    def pay(self, items):\n        return checkout(items)\n\n\ndef clear():\n    return 0\n",
    ));
    let (_dir, store) = indexed(&files);
    let way = "From checkout to add\ncalls total at shop/checkout.py:6\ncalls add at shop/cart.py:3\n";
    assert_eq!(ways(&store, "how does `checkout` reach `add`"), way);
    // Whichever is named first, and once when a name on the way is there too.
    assert_eq!(ways(&store, "is add() behind checkout()?"), way);
    assert_eq!(ways(&store, "`add`, `total` and `checkout` round twice"), way);
    // The calls of a class are those of its methods.
    assert_eq!(
        ways(&store, "`Till` and `total` disagree"),
        "From Till.pay to total\ncalls checkout at shop/till.py:6\ncalls total at shop/checkout.py:6\n"
    );
    for task in [
        "how does `checkout` add the prices",
        "a Till of the shop should `add` the prices",
        "`Till.pay` in `Till` is slow",
        "`clear` and `total` disagree",
    ] {
        assert_eq!(ways(&store, task), "", "{task}");
    }
}

#[test]
fn every_definition_of_an_overloaded_function_is_told() {
    let orders = "package shop;

class Orders {
    void cancel(int id) {
        cancel(id, \"customer\", true);
    }

    /** Says why. */
    void cancel(int id, String reason, boolean refund) {
        audit(id, reason);
    }

    void audit(int id, String reason) {
    }
}
";
    let (_dir, store) = indexed(&[("shop/Orders.java", orders)]);
    let task = "`Orders.cancel` gives no reason";
    let text = pack(&store, task, 1500).text;
    let both = "## Start here
shop/Orders.java:4-6  method Orders.cancel  (also defined at 9-11)
```
    void cancel(int id) {
        cancel(id, \"customer\", true);
    }
```
shop/Orders.java:9-11  method Orders.cancel
```
    /** Says why. */
    void cancel(int id, String reason, boolean refund) {
        audit(id, reason);
    }
```
";
    assert!(text.contains(both), "{text}");
    // Its second definition is no place that uses it.
    assert!(
        text.contains("- The graph knows no user of Orders.cancel, and no other code of its language names it.\n"),
        "{text}"
    );
    // Without room for its source it is not a line of its own.
    let text = pack(&store, task, 250).text;
    let one = "shop/Orders.java:4-6  method Orders.cancel  (also defined at 9-11)\n";
    assert!(
        text.contains(one) && !text.contains("shop/Orders.java:9-11  method"),
        "{text}"
    );
}
