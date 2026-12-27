//! Claims against the files of real repositories.

use super::*;
use crate::process::Cancel;
use crate::tests::support::{commit, git, repository, write};

const PAY: &str = "pub struct Basket;\n\nimpl Basket {\n    pub fn old_total(&self) -> u64 {\n        0\n    }\n}\n";
const PAY_NEW: &str =
    "pub struct Basket;\n\nimpl Basket {\n    pub fn new_total(&self) -> u64 {\n        1\n    }\n}\n";

/// `main` with `files`, then a commit with `changes`; "" deletes a file.
fn version(files: &[(&str, &str)], changes: &[(&str, &str)]) -> (tempfile::TempDir, Repo, [String; 2]) {
    let dir = repository(files);
    let base = git(dir.path(), &["rev-parse", "HEAD"]);
    for (path, text) in changes {
        match text.is_empty() {
            true => std::fs::remove_file(dir.path().join(path)).unwrap(),
            false => write(dir.path(), path, text),
        }
    }
    let head = commit(dir.path(), "second");
    let repo = Repo::new(dir.path(), Cancel::default());
    (dir, repo, [base, head])
}

fn look(files: &[(&str, &str)], changes: &[(&str, &str)], texts: &[(&'static str, &str)]) -> Claims {
    let (_dir, repo, [base, head]) = version(files, changes);
    let changes = repo.changes(&base, &head).unwrap();
    let version = Version {
        repo: &repo,
        base: &base,
        head: &head,
        changes: &changes,
    };
    let texts = texts.iter().map(|(part, text)| Text { part, text }).collect();
    check(version, &[texts], &[]).remove(0)
}

/// One text about a small change of `src/pay.rs`.
fn body(text: &str) -> Claims {
    let files = [
        ("src/pay.rs", PAY),
        (
            "src/api/show.rs",
            "pub fn show_it(basket: &Basket) {\n    basket.old_total();\n}\n",
        ),
        ("src/gone.rs", "one\ntwo\nthree\n"),
        (
            "docs/api.json",
            "{ \"requestChanges\": true, \"see\": \"dist/main.js\" }\n",
        ),
    ];
    let changes = [("src/pay.rs", PAY_NEW), ("src/gone.rs", "")];
    look(&files, &changes, &[("body", text)])
}

fn numbers(claims: &Claims) -> (usize, usize, usize, usize) {
    (claims.checked, claims.confirmed, claims.not_found.len(), claims.unknown)
}

/// Nobody writes these by accident, but the version of a stranger can have them.
#[test]
fn odd_attributes_of_a_strangers_version_are_read_in_time() {
    let odd = "#[cfg_attr = \"a\", b]\n";
    let others: String = (0..60).map(|i| format!("{odd}pub fn f{i}() {{}}\n")).collect();
    let deep = format!("#[{}b{}]\n", "cfg_attr(a, ".repeat(20_000), ")".repeat(20_000));
    for (above, below) in [(deep, String::new()), (odd.to_string(), others)] {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let text = format!("{above}pub struct Basket {{\n    pub other: u64,\n}}\n{below}");
            let changes = [("src/pay.rs", text.as_str())];
            tell.send(look(
                &[("src/pay.rs", PAY)],
                &changes,
                &[("body", "`Basket::total_sum` is missing")],
            ))
        });
        let found = told
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("an answer in time");
        // What such an attribute adds to the type is not known.
        assert_eq!(numbers(&found), (0, 0, 0, 1), "{found:?}");
    }
}

#[test]
fn what_is_there_is_confirmed() {
    for text in [
        "`new_total` is there",
        "`Basket::new_total()` too",
        "and `show_it(&basket)` in src/api/show.rs:3",
        "The old name `old_total` is in the diff",
        "`src/pay.rs`, `pay.rs:7` and `api/show.rs`",
        "src/gone.rs was deleted, also src/gone.rs:3",
        "`basket.old_total()` in b/src/pay.rs",
    ] {
        let found = body(text);
        assert_eq!(found.checked, found.confirmed, "{text}: {found:?}");
        assert!(found.confirmed > 0 && found.unknown == 0, "{text}: {found:?}");
    }
}

#[test]
fn what_is_nowhere_is_not_found_and_says_why() {
    let found = body(
        "`grand_total` panics, as `Basket::sub_total()` does, and `Wallet::show_it()`. \
         See src/pay.rs:8 and src/wallet.rs, also `self.count_all()`.",
    );
    let said: Vec<(&str, &str)> = found
        .not_found
        .iter()
        .map(|n| (n.text.as_str(), n.why.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (
                "grand_total",
                "the name is in no file of this version and not in the diff"
            ),
            (
                "Basket::sub_total()",
                "`Basket` is defined in this version and has no `sub_total`"
            ),
            (
                "Wallet::show_it()",
                "`Wallet` is in no file of this version and not in the diff"
            ),
            ("src/pay.rs:8", "the file has 7 lines"),
            ("src/wallet.rs", "no file of this version or of the diff has this path"),
            (
                "self.count_all()",
                "`count_all` is in no file of this version and not in the diff"
            ),
        ],
        "{found:?}"
    );
    assert!(found.not_found.iter().all(|n| n.part == "body"));
    assert_eq!(numbers(&found), (6, 0, 6, 0));
}

#[test]
fn what_the_files_cannot_tell_is_neither() {
    for text in [
        "`total.checked_add(1)`, `checked_add` and `unwrap_or_default()` are of the language",
        "`response.raise_it()`: nobody knows what `response` is",
        "`HashMap::entry_of()` is not of this project",
        "Add `guard_total` first",
        "There is no `guard_total` here",
        "`a_b` and `new()` say too little",
        "`request_changes` is `requestChanges` in the JSON",
        "`new_tot` is a part of a name",
        "dist/main.js is made by a tool, and so is `target/debug/log.txt`",
        "`src/show.rs` leaves out a folder",
    ] {
        let found = body(text);
        assert!(found.not_found.is_empty() && found.unknown > 0, "{text}: {found:?}");
    }
}

#[test]
fn a_name_the_code_puts_together_cannot_be_told() {
    let code = "def is_on(name):\n    return os.environ.get(f\"SHOP_FEATURE_{name}\") != \"0\"\n\nsub_total = 1\n";
    let text = "`SHOP_FEATURE_RESTORE` turns it off, `SHOP_OPTION_RESTORE` does not, and `sub_totals_of` fails.";
    let found = look(&[("a.py", "x\n")], &[("a.py", code)], &[("body", text)]);
    let said: Vec<&str> = found.not_found.iter().map(|n| n.text.as_str()).collect();
    assert_eq!(
        (said, found.unknown),
        (vec!["SHOP_OPTION_RESTORE", "sub_totals_of"], 1),
        "{found:?}"
    );
}

#[test]
fn one_word_in_common_excuses_no_name() {
    // Nearly every code puts some `user_…` together.
    let code = "def key(id):\n    return f\"user_{id}\"\n";
    let found = look(
        &[("a.py", "x\n")],
        &[("a.py", code)],
        &[("body", "`user_total_sum` is wrong.")],
    );
    assert_eq!((found.not_found.len(), found.unknown), (1, 0), "{found:?}");
}

#[test]
fn a_fix_and_its_names_are_a_proposal() {
    let files = [("src/pay.rs", PAY)];
    let changes = [("src/pay.rs", PAY_NEW)];
    let texts = [
        ("title", "`guard_total` is missing a check"),
        (
            "body",
            "`new_total` is wrong, `sum_total` too. See:\n```\nlet x = sum_total();\n```",
        ),
        ("fix", "Put `guard_total` into src/guard.rs, before src/pay.rs:99."),
        ("challenge", "Read `all_totals`, the only caller."),
    ];
    let found = look(&files, &changes, &texts);
    let said: Vec<(&str, &str)> = found
        .not_found
        .iter()
        .map(|n| (n.text.as_str(), n.part.as_str()))
        .collect();
    // A line that is not there is no proposal.
    assert_eq!(
        said,
        [("src/pay.rs:99", "fix"), ("all_totals", "challenge")],
        "{found:?}"
    );
    assert_eq!((found.confirmed, found.unknown), (1, 3));
}

#[test]
fn a_line_may_be_one_of_the_old_version() {
    let long = "x\n".repeat(50);
    let files = [
        ("a.py", long.as_str()),
        ("old/b.py", long.as_str()),
        ("c/d.py", "x\n"),
        ("e/d.py", "x\nx"),
    ];
    // `b.py` is renamed and cut a little.
    let cut = "x\n".repeat(40);
    let changes = [("a.py", "x\n"), ("old/b.py", ""), ("new/b.py", cut.as_str())];
    let found = look(
        &files,
        &changes,
        &[("summary", "a.py:50, a.py:51, new/b.py:45, b.py:40, d.py:2, d.py:3")],
    );
    let said: Vec<(&str, &str)> = found
        .not_found
        .iter()
        .map(|n| (n.text.as_str(), n.why.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("a.py:51", "the file has 50 lines"),
            ("d.py:3", "no file of this name has more than 2 lines")
        ],
        "{found:?}"
    );
    assert_eq!(found.confirmed, 4);
}

#[test]
fn files_git_calls_binary_and_folders_of_others_count() {
    let files = [
        (".gitattributes", "*.lock -diff\n"),
        ("a.lock", "locked_name\n"),
        ("a.rs", "x\n"),
    ];
    let found = look(&files, &[("a.rs", "y\n")], &[("body", "`locked_name` is there")]);
    assert_eq!(numbers(&found), (1, 1, 0, 0), "{found:?}");

    // Nobody can see into a submodule from here.
    let other = repository(&[("s.rs", "one\n")]);
    let dir = repository(&[("a.rs", "x\n")]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]);
    let from = other.path().to_str().unwrap();
    git(dir.path(), &["submodule", "--quiet", "add", from, "sub"]);
    let head = commit(dir.path(), "sub");
    // A setting of the project that would start git in the submodule.
    git(dir.path(), &["config", "submodule.recurse", "true"]);
    let repo = Repo::new(dir.path(), Cancel::default());
    let version = Version {
        repo: &repo,
        base: &base,
        head: &head,
        changes: &[],
    };
    let texts = vec![Text {
        part: "body",
        text: "`sub/src/t.rs` and `other/t.rs`, `other_name`",
    }];
    let found = check(version, &[texts], &[]).remove(0);
    let said: Vec<&str> = found.not_found.iter().map(|n| n.text.as_str()).collect();
    assert_eq!(
        (said, found.unknown),
        (vec!["other/t.rs", "other_name"], 1),
        "{found:?}"
    );
}

#[test]
fn without_the_files_nothing_is_not_found() {
    let (_dir, repo, [base, head]) = version(&[("a.rs", "x\n")], &[("a.rs", "fn new_name() {}\n")]);
    let texts = || {
        vec![Text {
            part: "body",
            text: "`new_name`, `no_such_thing`, `c/d.rs` and a.rs:9",
        }]
    };
    let changes = repo.changes(&base, &head).unwrap();
    let here = |repo: &Repo, head: &str| {
        let version = Version {
            repo,
            base: &base,
            head,
            changes: &changes,
        };
        check(version, &[texts(), Vec::new()], &[])
    };
    let found = here(&repo, &head);
    assert_eq!(numbers(&found[0]), (4, 1, 3, 0), "{found:?}");
    assert_eq!(found[1], Claims::default(), "each group has its own numbers");
    // A version that is gone, and a review that was stopped.
    let gone = here(&repo, "0000000000000000000000000000000000000000");
    assert_eq!((gone[0].not_found.len(), gone[0].unknown), (0, 4), "{gone:?}");
    repo.cancel.cancel();
    let stopped = here(&repo, &head);
    assert_eq!((stopped[0].checked, stopped[0].unknown), (0, 4), "{stopped:?}");
}

#[test]
fn a_text_is_looked_up_to_a_bound() {
    let many: String = (0..90).map(|n| format!("`name_{n:04}` ")).collect();
    let found = body(&many);
    assert_eq!(found.checked + found.unknown, MAX_CLAIMS);
    assert_eq!(found.not_looked_at, 50, "and it says how many were left");
    // Each name counts once, and not at all when another text has it among its first.
    let again = format!("{many} and {many}");
    let found = look(&[], &[], &[("body", &again), ("fix", "`name_0080` and `name_0081`")]);
    assert_eq!(found.not_looked_at, 48);
    let few = body("All is well.");
    assert_eq!((numbers(&few), few.not_looked_at), ((0, 0, 0, 0), 0));
}

#[test]
fn names_of_the_user_and_of_other_fixes_are_no_claims() {
    let (_dir, repo, [base, head]) = version(&[("a.rs", "x\n")], &[("a.rs", "y\n")]);
    let version = Version {
        repo: &repo,
        base: &base,
        head: &head,
        changes: &[],
    };
    let texts = vec![Text {
        part: "answer",
        text: "`asked_for` runs after `made_up`.",
    }];
    let found = check(version, &[texts], &["What does asked_for() do?"]).remove(0);
    assert_eq!(numbers(&found), (1, 0, 1, 1), "{found:?}");
    assert_eq!(found.not_found[0].text, "made_up");
}

#[test]
fn the_json_is_that_of_the_api() {
    let claims = Claims {
        checked: 2,
        confirmed: 1,
        not_found: vec![NotFound {
            text: "a_b".into(),
            why: "gone".into(),
            part: "body".into(),
        }],
        unknown: 3,
        not_looked_at: 5,
    };
    let text = r#"{"checked":2,"confirmed":1,"not_found":[{"text":"a_b","why":"gone","where":"body"}],"unknown":3,"not_looked_at":5}"#;
    assert_eq!(serde_json::to_string(&claims).unwrap(), text);
    let older = text.replace(r#","not_looked_at":5"#, "");
    assert_eq!(serde_json::from_str::<Claims>(&older).unwrap().not_looked_at, 0);
    let mut tally = Tally::default();
    tally.add(&claims);
    tally.add(&claims);
    assert_eq!(
        serde_json::to_string(&tally).unwrap(),
        r#"{"checked":4,"confirmed":2,"not_found":2,"unknown":6,"not_looked_at":10}"#
    );
}

/// A type with a method, and another one with another.
const SHOP: &str = "#[derive(Debug, Default)]\npub struct Basket {\n    pub lines: u64,\n}\n\nimpl Basket {\n    pub fn new_total(&self) -> \
                    u64 {\n        self.lines\n    }\n}\n\npub struct Wallet;\n\nimpl Wallet {\n    pub fn pay_all(&self) {}\n    pub fn sum(&self) \
                    {}\n}\n";

fn shop(text: &str) -> Claims {
    let test = "fn a_test() {\n    let text = \"grand_total\";\n    let w = Wallet;\n    w.pay_all();\n    Duration::of_days(1);\n}\n";
    let files = [
        ("src/pay.rs", PAY),
        ("src/test.rs", test),
        ("src/tools/mod.rs", "pub fn cut_it() {}\n"),
        ("Cargo.toml", "tokio = 1\n"),
    ];
    look(&files, &[("src/pay.rs", SHOP)], &[("body", text)])
}

#[test]
fn a_method_belongs_to_its_type() {
    // Confirmed: declared, derived, and taken away by the change.
    for text in [
        "`Basket::new_total`",
        "`Basket.lines`",
        "`Wallet.pay_all()`",
        "`Wallet::sum()`",
        "`pay::Wallet::pay_all`",
        "`Basket::default()`",
        "`Basket::old_total` is gone",
        "`w.pay_all()`",
        "`Duration::of_days`",
        "`tools::cut_it()`",
    ] {
        assert_eq!(numbers(&shop(text)), (1, 1, 0, 0), "{text}");
    }
    // Both words are somewhere, and they do not belong together.
    for (text, why) in [
        (
            "`Basket::pay_all()`",
            "`Basket` is defined in this version and has no `pay_all`",
        ),
        (
            "`Wallet.lines`",
            "`Wallet` is defined in this version and has no `lines`",
        ),
        (
            "`Basket::grand_total()`",
            "`Basket` is defined in this version and has no `grand_total`",
        ),
        // Also when the name is short.
        (
            "`Basket::sum()`",
            "`Basket` is defined in this version and has no `sum`",
        ),
        // Also when a library has the name.
        (
            "`Basket::is_empty()`",
            "`Basket` is defined in this version and has no `is_empty`",
        ),
        (
            "`Basket::add_all()`",
            "`Basket` is defined in this version and has no `add_all`",
        ),
    ] {
        let found = shop(text);
        assert_eq!(numbers(&found), (1, 0, 1, 0), "{text}");
        assert_eq!(found.not_found[0].why, why, "{text}");
    }
    for text in [
        // Nobody knows what these are, only that the name is somewhere.
        "`purse.pay_all()`",
        "`Basket::try_into`",
        "`.sum_it_all()`",
        "`Duration::pay_all`",
        "`tools::pay_all`",
        "`tokio::sync::Semaphore::pay_all`",
        // Proposed, denied, of the language.
        "Add `Basket::pay_all()`.",
        "`Basket` has no `Basket::pay_all`.",
        "`Basket::to_string()`",
        // In another spelling.
        "`Basket::newTotal`",
    ] {
        assert_eq!(numbers(&shop(text)), (0, 0, 0, 1), "{text}");
    }
}

#[test]
fn a_base_from_elsewhere_may_have_the_name() {
    let here = "from lib_x import Thing\nclass Basket(Thing):\n    pass\nclass Wallet:\n    def pay_all(self): pass\n";
    let found = look(
        &[("a.py", "x\n")],
        &[("a.py", here)],
        &[("body", "`Basket.sum_all()`, `Basket.pay_all()`, `Wallet.sum_all()`")],
    );
    let said: Vec<&str> = found.not_found.iter().map(|n| n.text.as_str()).collect();
    assert_eq!((said, found.unknown), (vec!["Wallet.sum_all()"], 2), "{found:?}");
}

#[test]
fn a_type_can_be_called_like_one_of_a_library() {
    let files = [(
        "a.ts",
        "export class Response { ok = 1 }\nexport class Basket { ok = 1 }\n",
    )];
    let found = look(&files, &[], &[("body", "`Response.json()`, `Basket.json()`")]);
    assert_eq!(numbers(&found), (1, 0, 1, 1), "{found:?}");
    assert_eq!(found.not_found[0].text, "Basket.json()");
}

#[test]
fn names_of_the_system_and_of_databases_cannot_be_told() {
    for text in [
        "It opens the file with `O_NOFOLLOW`",
        "`posix_spawn` fails",
        "takes `LOCK_EX` first",
        "`pg_advisory_lock` waits",
        "The `statement_timeout` is hit",
        "sends `WM_CLOSE` to it",
        "`select_nth_unstable` is faster",
        "`assert_matches!` fails",
        "`fs2::FileExt::lock_exclusive` blocks",
        "see tokio/src/time/interval.rs",
        "`tokio::sync::Semaphore::acquire_many`",
        "ships without a `LICENSE.txt`",
        "has no `LICENSE.txt` or `NOTICE.txt`",
        "pay/test.rs do it",
        // By what the sentence says, not by the name.
        "`RENAME_EXCHANGE` is a constant of the Linux kernel",
        "`PROC_PIDINFO` is a flag of the system",
        "the system call `memfd_secret` fails",
        "the Postgres setting `hot_standby_feedback` is off",
        "the SQLite pragma `mmap_size`",
    ] {
        let found = shop(text);
        assert!(found.not_found.is_empty() && found.unknown > 0, "{text}: {found:?}");
    }
    for text in [
        "`MAX_BASKETS` is too low",
        "the payment system has no test of `load_baskets`",
        "writes without calling `lock_basket`",
        "`lock_basket` lacks a check",
        "src/wallet/pay.rs is wrong",
        "wallet/src/pay/all.rs is wrong",
    ] {
        let found = shop(text);
        assert_eq!(found.not_found.len(), 1, "{text}: {found:?}");
    }
}

#[test]
fn a_line_that_no_file_can_have_is_wrong() {
    for (text, why) in [
        ("src/pay.rs:0", "the lines of a file are counted from 1"),
        ("`pay.rs:0-5`", "the lines of a file are counted from 1"),
        ("src/pay.rs#L0", "the lines of a file are counted from 1"),
        ("src/pay.rs:99999999999999999999999999", "the file has 17 lines"),
        ("src/pay.rs:3-99999999999999999999999999", "the file has 17 lines"),
        (
            "src/gone.rs:99999999999999999999999999",
            "no file of this version or of the diff has this path",
        ),
    ] {
        let found = shop(text);
        assert_eq!(numbers(&found), (1, 0, 1, 0), "{text}");
        assert_eq!(found.not_found[0].why, why, "{text}");
    }
}

#[test]
fn thousands_of_names_are_read_in_no_time() {
    // One sentence: what it says is worked out once, for all its names.
    let many: String = (0..8000).map(|n| format!("`name_{n:05}`, ")).collect();
    let text = |text| [Text { part: "body", text }];
    let began = Instant::now();
    let group = read(&text(&many), began + LIMIT);
    // Milliseconds in a release build; this one is not, and the machine is shared.
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    assert_eq!(group.claims.len(), MAX_CLAIMS);
    // What the rest says about the first ones still counts.
    let many = format!("{many}. Add `name_00007`.");
    let open = read(&text(&many), Instant::now() + LIMIT).claims;
    assert_eq!(open.iter().position(|c| c.open), Some(7));
    // The time for it all is over before a word is read.
    assert_eq!(read(&text(&many), Instant::now()).claims, []);
}
