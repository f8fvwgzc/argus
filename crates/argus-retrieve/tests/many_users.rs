//! A class that more code uses than a pack looks at, and a function that uses much itself.
use argus_retrieve::*;
use argus_store::Store;

/// The pack for a change of the class `Order` in a repository of these files.
fn pack(files: &[(&str, &str)]) -> String {
    let model = ("shop/models.py", "class Order:\n    total = 0\n");
    let files: Vec<(&str, &str)> = files.iter().copied().chain([model]).collect();
    pack_for("add a currency to Order", &files, PackOptions::default())
}

fn pack_for(task: &str, files: &[(&str, &str)], options: PackOptions) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    evidence_pack(&store, task, &options).unwrap().text
}

/// `count` functions called `name` that take an order.
fn takes_an_order(name: &str, count: usize) -> String {
    let functions = (0..count).map(|n| format!("def {name}_{n}(order: Order):\n    pass\n\n"));
    format!("from shop.models import Order\n\n{}", functions.collect::<String>())
}

const TEST: &str = "from shop.models import Order

def test_a_new_order_is_empty():
    order: Order = Order()
    assert order.total == 0
";

#[test]
fn a_test_is_not_lost_among_the_many_that_only_name_a_class() {
    let text = pack(&[
        ("shop/prices.py", &takes_an_order("price", 200)),
        ("tests/test_order.py", TEST),
    ]);
    let says = "- Changing `Order` affects at least 200 symbol(s) in 1 file, directly.\n";
    assert!(text.contains(says), "{text}");
    assert!(text.contains("- Covered by at least 1 test(s) in 1 file.\n"), "{text}");
    let tests = "\n## Tests to run\ntests/test_order.py: test_a_new_order_is_empty 3-5\n";
    assert!(text.contains(tests), "{text}");
}

#[test]
fn a_number_is_exact_when_everything_was_looked_at() {
    let text = pack(&[
        ("shop/prices.py", &takes_an_order("price", 9)),
        ("tests/test_order.py", TEST),
    ]);
    let says = "- Changing `Order` affects 9 symbol(s) in 1 file, directly.\n";
    assert!(text.contains(says), "{text}");
    assert!(text.contains("- Covered by 1 test(s) in 1 file.\n"), "{text}");
    assert!(!text.to_lowercase().contains("at least"), "{text}");
}

#[test]
fn what_was_not_looked_at_is_not_said_to_be_missing() {
    let text = pack(&[
        ("tests/test_order.py", &takes_an_order("test_price", 200)),
        ("web/pages.py", &takes_an_order("page", 1)),
    ]);
    assert!(text.contains("- Covered by at least 80 test(s) in 1 file.\n"), "{text}");
    assert!(!text.contains("The graph knows no"), "{text}");
}

/// `LIMIT_0 = 0`, `LIMIT_1 = 1`: a line for each of `count` constants.
fn limits(count: usize) -> String {
    (0..count).map(|n| format!("LIMIT_{n} = {n}\n")).collect()
}

/// `place_order`, which calls `add_tax` and reads `count` constants.
fn reads_limits(count: usize) -> String {
    let read: String = (0..count).map(|n| format!("        limits.LIMIT_{n},\n")).collect();
    format!(
        "from shop import limits\nfrom shop.prices import add_tax\n\n\
         def place_order(total):\n    add_tax(total)\n    return [\n{read}    ]\n"
    )
}

const PRICES: &str = "def add_tax(total):\n    return total * 1.2\n";

const API: &str = "from shop.orders import place_order

def submit(total):
    return place_order(total)
";

#[test]
fn who_names_many_others_is_followed_to_its_users() {
    let orders = reads_limits(60);
    let files = [
        ("shop/limits.py", limits(60)),
        ("shop/prices.py", PRICES.into()),
        ("shop/orders.py", orders),
        ("shop/api.py", API.into()),
    ];
    let files = files.each_ref().map(|(path, text)| (*path, text.as_str()));
    let text = pack_for("fix add_tax", &files, one_start());
    let used_by = "\nhop 1 shop/orders.py: place_order 4-67 at 5\nhop 2 shop/api.py: submit 3-4\n";
    assert!(text.contains(used_by), "{text}");
}

#[test]
fn what_many_call_is_shown_and_not_followed() {
    let callers: String = (0..60)
        .map(|n| format!("def page_{n}():\n    place_order({n})\n\n"))
        .collect();
    let files = [
        ("shop/limits.py", limits(1)),
        ("shop/prices.py", PRICES.into()),
        ("shop/orders.py", reads_limits(1)),
        (
            "web/pages.py",
            format!("from shop.orders import place_order\n\n{callers}"),
        ),
    ];
    let files = files.each_ref().map(|(path, text)| (*path, text.as_str()));
    let text = pack_for("fix add_tax", &files, one_start());
    assert!(
        text.contains("\nhop 1 shop/orders.py: place_order 4-8 at 5\n"),
        "{text}"
    );
    assert!(!text.contains("web/pages.py"), "{text}");
}

fn one_start() -> PackOptions {
    PackOptions {
        max_seeds: 1,
        ..PackOptions::default()
    }
}

#[test]
fn what_a_function_calls_comes_before_the_constants_that_it_reads() {
    let files = [
        ("shop/limits.py", limits(40)),
        ("shop/prices.py", PRICES.into()),
        ("shop/orders.py", reads_limits(40)),
    ];
    let files = files.each_ref().map(|(path, text)| (*path, text.as_str()));
    let text = pack_for("fix place_order", &files, one_start());
    let uses = "\n## Uses (what the starting points call or depend on)\n\
                shop/prices.py:1-2  def add_tax(total)\n\
                shop/limits.py:1  LIMIT_0 = 0\n\
                shop/limits.py:2  LIMIT_1 = 1\n";
    assert!(text.contains(uses), "{text}");
}
