//! `argus profile` as it is called, through a daemon.

use argus_proxy::server::{bind, run, Config, Daemon};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A port nothing listens on: the tests never ask a daemon of this computer.
const NOBODY: &str = "http://127.0.0.1:9";

const CODE: &str = "\
def price(row):
    tax = row[\"tax\"]
    return row[\"price\"] + tax


def total(rows):
    result = 0
    for row in rows:
        result += price(row)
    return result
";

struct Folder {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

fn folder() -> Folder {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    for folder in [&repo, &root.join("home"), &root.join("codex")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(repo.join("shop.py"), CODE).unwrap();
    Folder { _dir: dir, root, repo }
}

impl Folder {
    fn argus(&self, daemon: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_argus"))
            .args(args)
            .current_dir(&self.repo)
            .env("HOME", self.root.join("home"))
            .env("ARGUS_DAEMON", daemon)
            .output()
            .unwrap()
    }

    /// A daemon with the graph of the folder. It ends with the test's process.
    fn serve(&self) -> (Arc<Daemon>, String) {
        let mut cfg = Config::new(self.root.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(self.root.join("codex"));
        let daemon = Daemon::open(cfg).unwrap();
        let (server, addr) = bind(&daemon).unwrap();
        let served = daemon.clone();
        std::thread::spawn(move || run(served, server));
        daemon.add_repo(&self.repo).unwrap();
        let url = format!("http://{addr}");
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let out = text(&self.argus(&url, &["ask", "who calls price"]));
            if out.starts_with("`price` has 1 caller") {
                return (daemon, url);
            }
            assert!(Instant::now() < until, "{out}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[track_caller]
fn text(out: &Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[track_caller]
fn refused(out: &Output) -> String {
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8(out.stderr.clone()).unwrap()
}

#[test]
fn a_profile_is_imported_shown_listed_and_deleted() {
    let f = folder();
    let (_daemon, url) = f.serve();
    let argus = |args: &[&str]| f.argus(&url, args);
    assert!(text(&argus(&["profile", "list"])).starts_with("There is no profile of "));
    assert_eq!(
        text(&argus(&["profile", "show"])),
        "There is no profile of this folder.\n"
    );

    let file = f.repo.join("shop.py").to_string_lossy().into_owned();
    let stacks = format!("total ({file}:9);price ({file}:2) 240\ntotal ({file}:9) 60\n");
    std::fs::write(f.root.join("repo/run.folded"), stacks).unwrap();
    // The file is named as it is seen from here.
    let imported = text(&argus(&[
        "profile",
        "import",
        "run.folded",
        "--title",
        "totals of 1000 rows",
    ]));
    let first = imported.lines().next().unwrap();
    assert!(
        first.starts_with("Imported \"totals of 1000 rows\" as ")
            && first.contains(": folded stacks, 300 samples, recorded "),
        "{imported}"
    );
    assert!(
        imported.contains("\n100% of it is in the code of this folder; 100% of that is tied to a function.\n"),
        "{imported}"
    );
    assert!(
        imported.contains("Note: The profile does not say when it was recorded"),
        "{imported}"
    );

    // What is shown is the text and nothing else, so it can be piped.
    let shown = argus(&["profile", "show"]);
    let hot = text(&shown);
    assert!(
        hot.starts_with("## Measured: where the time goes\nFrom the profile \"totals of 1000 rows\""),
        "{hot}"
    );
    assert!(
        hot.contains("\n1. shop.py:1-3 price: 80%; hottest line 2: `tax = row[\"tax\"]`; reached from total\n"),
        "{hot}"
    );
    assert!(imported.contains(&hot), "{imported}\n---\n{hot}");
    let remark = String::from_utf8(shown.stderr).unwrap();
    assert!(
        remark.contains("the setting profile_notes is \"shadow\", so it is only counted"),
        "{remark}"
    );

    let list: Value = serde_json::from_str(&text(&argus(&["profile", "list", "--json"]))).unwrap();
    let id = list["profiles"][0]["id"].as_str().unwrap().to_string();
    let listed = text(&argus(&["profile", "list"]));
    let row = listed.lines().nth(1).unwrap();
    assert!(
        row.starts_with(&id) && row.contains(" 300 ") && row.ends_with("100%  totals of 1000 rows"),
        "{listed}"
    );
    // By the start of its id, from anywhere.
    assert_eq!(text(&argus(&["profile", "show", &id[..6]])), hot);
    let json: Value = serde_json::from_str(&text(&argus(&["profile", "show", &id, "--json"]))).unwrap();
    assert_eq!(
        (json["text"].as_str(), &json["reason"]),
        (Some(hot.trim_end()), &json!(null))
    );

    let gone = refused(&argus(&["profile", "show", "nothing-like-it"]));
    assert!(gone.contains("there is no profile nothing-like-it"), "{gone}");
    let not = refused(&argus(&["profile", "import", "shop.py"]));
    assert!(
        !not.contains("tax"),
        "nothing of a file that is no profile is shown: {not}"
    );

    assert_eq!(
        text(&argus(&["profile", "delete", &id[..6]])),
        format!("Deleted the profile {id}.\n")
    );
    assert!(text(&argus(&["profile", "list"])).starts_with("There is no profile of "));
}

#[test]
fn without_a_daemon_it_says_what_to_start() {
    let f = folder();
    std::fs::write(f.repo.join("run.folded"), "a;b 1\n").unwrap();
    for args in [
        &["profile", "list"][..],
        &["profile", "import", "run.folded"],
        &["profile", "show"],
    ] {
        let error = refused(&f.argus(NOBODY, args));
        assert_eq!(
            error,
            "Error: no Argus daemon answers at http://127.0.0.1:9. Open the Argus app or run `argus daemon start \
             --port 9`.\n"
        );
    }
}
