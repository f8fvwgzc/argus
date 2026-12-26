//! What a change of a class or of a whole file reaches: who calls a method of a
//! class uses the class, though no edge leads to the class itself.
use argus_retrieve::*;
use argus_store::Store;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

const ACCOUNTS: &str = r#"
class AccountStore:
    def remove(self, user_id):
        return user_id


class AccountService:
    """Accounts of the shop."""

    store = AccountStore()

    def deactivate(self, user_id):
        self.note(user_id)
        return self.store.remove(user_id)

    def note(self, user_id):
        return user_id

    def total(self):
        return 0


class Forgotten:
    def run(self):
        return 1
"#;

const API: &str = r#"
from shop.accounts import AccountService


def close_account(user_id):
    service = AccountService()
    return service.deactivate(user_id)


def count_accounts(service):
    return service.total()
"#;

const BASE: &str = r#"
class Report(AccountService):
    def render(self):
        return self.total()
"#;

const CHECKS: &str = r#"
from shop.accounts import AccountService


def test_deactivate():
    assert AccountService().deactivate(1) == 1
"#;

fn shop() -> (tempfile::TempDir, Store) {
    let report = format!("from shop.accounts import AccountService\n\n{BASE}");
    indexed(&[
        ("shop/__init__.py", ""),
        ("shop/accounts.py", ACCOUNTS),
        ("shop/api.py", API),
        ("shop/report.py", &report),
        (
            "shop/later.py",
            "import shop.accounts\n\n\ndef nothing():\n    return None\n",
        ),
        ("tests/test_accounts.py", CHECKS),
    ])
}

fn ids(store: &Store, name: &str) -> Vec<String> {
    let found = resolve_targets(store, name).unwrap();
    assert!(!found.is_empty(), "missing {name}");
    found.into_iter().map(|n| n.id).collect()
}

fn impact_of(store: &Store, name: &str) -> (Impact, String) {
    let found = impact(store, &ids(store, name), &WalkOptions::default()).unwrap();
    let text = render_impact(&found, "", 3000);
    (found, text)
}

fn names(list: &[Reached]) -> Vec<&str> {
    list.iter().map(|r| r.node.qualified_name.as_str()).collect()
}

fn deps_of(store: &Store, name: &str) -> String {
    let nodes = as_one_file(store, resolve_targets(store, name).unwrap()).unwrap();
    assert_eq!(nodes.len(), 1, "{name}: {nodes:?}");
    render_deps(&dependencies(store, &nodes[0].id).unwrap().unwrap(), "", 3000)
}

/// The lines of an answer without its last ones, which every answer has.
fn body(text: &str) -> Vec<&str> {
    let is_closing = |l: &str| l.is_empty() || l.starts_with("services: ") || l.starts_with("commit ");
    text.lines().filter(|l| !is_closing(l)).collect()
}

#[test]
fn a_change_of_a_class_reaches_who_calls_its_methods() {
    let (_dir, store) = shop();
    let (found, text) = impact_of(&store, "AccountService");
    assert_eq!(
        body(&text),
        [
            "# Impact of changing shop/accounts.py: AccountService",
            "4 symbol(s) affected in 3 file(s), 1 service(s); 1 test(s).",
            "Not verified: 0 unresolved edge(s) near the targets, 1 affected symbol(s) reached only by a guess.",
            "## Affected code (4), in brackets what it uses",
            "hop 1 shop/api.py: close_account 5-7 at 7 (deactivate)",
            "hop 1 shop/api.py [inferred 0.40]: count_accounts 10-11 at 11 (total)",
            "hop 1 shop/report.py: Report 4-6 at 4, Report.render 5-6 at 6 (total)",
            "## Tests to run (1)",
            "hop 1 tests/test_accounts.py: test_deactivate 5-6",
        ],
        "{text}"
    );
    // What the class calls of itself is no use of it.
    assert!(!names(&found.affected).contains(&"shop.accounts.AccountService.deactivate"));
    assert_eq!(found.targets.len(), 1);
    // The way from the change to the one asked about starts at the method.
    let chain = render_impact_chain(&found, "close_account", 500).unwrap();
    assert!(chain.contains("AccountService.deactivate"), "{chain}");

    // The class itself is used, and one method of it.
    let (_, text) = impact_of(&store, "AccountStore");
    assert!(
        text.contains(
            "hop 1 shop/accounts.py: AccountService 7-20 at 10, AccountService.deactivate 12-14 at 14 (remove)\n"
        ),
        "{text}"
    );
    let (found, text) = impact_of(&store, "Forgotten");
    assert_eq!((found.affected.len(), found.importers.len()), (0, 0), "{text}");
    assert!(text.contains("\n0 symbol(s) affected in 1 file(s)"), "{text}");
}

#[test]
fn a_change_of_one_method_reaches_its_own_callers_only() {
    let (_dir, store) = shop();
    let (_, text) = impact_of(&store, "deactivate");
    assert_eq!(
        body(&text),
        [
            "# Impact of changing shop/accounts.py: AccountService.deactivate",
            "1 symbol(s) affected in 2 file(s), 1 service(s); 1 test(s).",
            "## Affected code (1)",
            "hop 1 shop/api.py: close_account 5-7 at 7",
            "## Tests to run (1)",
            "hop 1 tests/test_accounts.py: test_deactivate 5-6",
        ],
        "{text}"
    );
}

#[test]
fn a_change_of_a_file_reaches_its_users_and_who_only_imports_it() {
    let (_dir, store) = shop();
    // A path is all that is written in it, a module is its file.
    let affected = [
        "## Affected code (4), in brackets what it uses",
        "hop 1 shop/api.py: close_account 5-7 at 7 (deactivate)",
        "hop 1 shop/api.py [inferred 0.40]: count_accounts 10-11 at 11 (total)",
        "hop 1 shop/report.py: Report 4-6 at 4 (AccountService), Report.render 5-6 at 6 (total)",
        "## Tests to run (1)",
        "hop 1 tests/test_accounts.py: test_deactivate 5-6",
        "## Files that import it, without a use found in them (1)",
        "hop 1: shop/later.py",
    ];
    for name in ["shop/accounts.py", "shop.accounts"] {
        let (found, text) = impact_of(&store, name);
        assert_eq!(body(&text)[3..], affected, "{name}\n{text}");
        assert!(found.files.contains(&"shop/later.py".to_string()), "{:?}", found.files);
    }
    // Part of a file is not the file: who imports it may want something else.
    let two = ["AccountStore", "Forgotten"].map(|name| ids(&store, name).remove(0));
    let found = impact(&store, &two, &WalkOptions::default()).unwrap();
    assert!(found.importers.is_empty(), "{:?}", found.importers);
}

#[test]
fn the_neighbours_of_a_class_and_of_a_file_are_those_of_all_its_parts() {
    let (_dir, store) = shop();
    assert_eq!(
        body(&deps_of(&store, "AccountService")),
        [
            "# Dependencies of shop/accounts.py:7-20  class AccountService  class AccountService  -- Accounts of the shop.",
            "## Used by (7), in brackets what of it",
            "CALLS shop/api.py: close_account 5-7 at 7 (deactivate), close_account 5-7 at 6",
            "CALLS shop/report.py: Report.render 5-6 at 6 (total)",
            "INHERITS shop/report.py: Report 4-6 at 4",
            "TESTED_BY tests/test_accounts.py: test_deactivate 5-6 at 6 (deactivate), test_deactivate 5-6 at 6",
            "CALLS shop/api.py [inferred 0.40]: count_accounts 10-11 at 11 (total)",
            "## Uses (2), at lines of shop/accounts.py",
            "CALLS shop/accounts.py: AccountStore 2-4 at 10, AccountStore.remove 3-4 at 14",
        ]
    );
    assert_eq!(
        body(&deps_of(&store, "shop/accounts.py")),
        [
            "# Dependencies of shop/accounts.py",
            "## Used by (11), in brackets what of it",
            "IMPORTS: shop/api.py, shop/later.py, shop/report.py, tests/test_accounts.py",
            "CALLS shop/api.py: close_account 5-7 at 7 (deactivate), close_account 5-7 at 6 (AccountService)",
            "CALLS shop/report.py: Report.render 5-6 at 6 (total)",
            "INHERITS shop/report.py: Report 4-6 at 4 (AccountService)",
            "TESTED_BY tests/test_accounts.py: test_deactivate 5-6 at 6 (deactivate), test_deactivate 5-6 at 6 (AccountService)",
            "CALLS shop/api.py [inferred 0.40]: count_accounts 10-11 at 11 (total)",
        ]
    );
    assert_eq!(
        body(&deps_of(&store, "Forgotten")),
        [
            "# Dependencies of shop/accounts.py:23-25  class Forgotten  class Forgotten",
            "No edges in the graph."
        ]
    );
}

#[test]
fn calls_that_carry_a_name_of_the_class_are_counted_by_name() {
    // Three classes have a `settle`, two a `post_ledger`: who calls them on a
    // value of unknown type may mean any of them.
    let kind = |name: &str, more: &str| format!("class {name}:\n    def settle(self):\n        return 1\n{more}\n");
    let post = "\n    def post_ledger(self):\n        return 2\n";
    let users = "def end(a, b, c):\n    a.settle()\n    c.post_ledger()\n\n\ndef end_again(b):\n    b.settle()\n";
    let (_dir, store) = indexed(&[
        ("money/bills.py", &kind("Bills", post)),
        ("money/loans.py", &kind("Loans", post)),
        ("money/rents.py", &kind("Rents", "")),
        ("app/users.py", users),
    ]);
    let (found, text) = impact_of(&store, "Bills");
    assert_eq!(
        found.same_name_counts,
        [("post_ledger".to_string(), 1), ("settle".to_string(), 2)],
        "{text}"
    );
    assert!(text.contains("`post_ledger` (1), `settle` (2)"), "{text}");
    let places: Vec<String> = found
        .same_name_places
        .iter()
        .map(|p| format!("{} {}:{}", p.name, p.path, p.line))
        .collect();
    assert_eq!(
        places,
        [
            "post_ledger app/users.py:3",
            "settle app/users.py:2",
            "settle app/users.py:7"
        ],
        "the rarest name first"
    );
}

#[test]
fn who_uses_a_large_class_and_what_it_uses_have_a_share_each_and_a_thing_used_stands_once() {
    let methods: String = (10..50)
        .map(|i| format!("    def step_{i}(self):\n        return shared(own_part_{i}())\n\n"))
        .collect();
    let parts: String = (10..50)
        .map(|i| format!("\n\ndef own_part_{i}():\n    return {i}\n"))
        .collect();
    let service = format!("class Service:\n{methods}\n\ndef shared(n):\n    return n\n{parts}");
    let calls = (10..90).map(|i| format!("\n\ndef run_{i}():\n    return Service().step_10()\n"));
    let users = format!("from shop.service import Service\n{}", calls.collect::<String>());
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/service.py", &service),
        ("shop/app.py", &users),
    ]);
    let found = dependencies(&store, &ids(&store, "Service")[0]).unwrap().unwrap();
    let whole = render_deps(&found, "", 9000);
    assert!(!whole.contains(" not shown"), "{whole}");
    // Forty methods use it, and it is one thing of forty-one.
    let shared = "shared 124-125 at 3 (40 times)";
    assert_eq!(whole.matches("shared ").count(), 1, "{whole}");
    assert!(
        whole.contains(shared) && whole.contains("\n## Uses (41), at lines of shop/service.py\n"),
        "{whole}"
    );

    let text = render_deps(&found, "", 600);
    let lines: Vec<&str> = text.lines().collect();
    let place = |start: &str| lines.iter().position(|l| l.starts_with(start)).unwrap();
    let (used_by, uses) = (place("## Used by ("), place("## Uses ("));
    assert!(text.contains(" not shown") && uses > used_by + 1, "{text}");
    assert!(lines[used_by + 1].starts_with("CALLS shop/app.py: run_10 "), "{text}");
    assert!(
        lines[uses + 1].starts_with("CALLS shop/service.py: own_part_10 "),
        "{text}"
    );
}
