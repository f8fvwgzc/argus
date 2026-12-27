//! `argus ask` as it is called: with the repository's own graph, and through a
//! daemon.

use argus_proxy::server::{bind, run, Config, Daemon};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A port nothing listens on: the tests never ask a daemon of this computer.
const NOBODY: &str = "http://127.0.0.1:9";

struct Folder {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

fn folder() -> Folder {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::write(
        repo.join("a.py"),
        "def save():\n    return 1\n\n\ndef keep():\n    return save()\n",
    )
    .unwrap();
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
}

fn text(out: &Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn without_a_daemon_the_own_graph_answers() {
    let f = folder();
    let none = text(&f.argus(NOBODY, &["ask", "who calls save"]));
    assert!(
        none.contains("has no code graph of its own, and no Argus daemon answers at http://127.0.0.1:9. Open the Argus app or run `argus daemon start --port 9`. Or run `argus index` in the folder."),
        "{none}"
    );

    text(&f.argus(NOBODY, &["index"]));
    let answer = text(&f.argus(NOBODY, &["ask", "who calls save"]));
    assert!(
        answer.starts_with("`save` has 1 caller: `keep`.\n\nCallers (certain)\n  keep calls save  a.py:6\n"),
        "{answer}"
    );
    // Several words need no quotes.
    assert_eq!(text(&f.argus(NOBODY, &["ask", "who", "calls", "save"])), answer);

    let json: Value = serde_json::from_str(&text(&f.argus(NOBODY, &["ask", "--json", "who calls save"]))).unwrap();
    assert_eq!(
        (&json["ok"], &json["answered"]),
        (&Value::Bool(true), &Value::Bool(true))
    );
    assert_eq!(json["groups"][0]["rows"][0]["line"], 6);

    // A question nobody can answer is no failure, and the forms follow.
    let no = text(&f.argus(NOBODY, &["ask", "is this good code"]));
    assert!(no.contains("\n  who calls save\n  what does keep call\n"), "{no}");

    // The way to one result of an impact.
    let why = text(&f.argus(NOBODY, &["impact", "save", "--why", "keep"]));
    assert!(why.contains("keep calls save at a.py:6"), "{why}");
    let none = f.argus(NOBODY, &["impact", "save", "--why", "other"]);
    assert!(!none.status.success());
    // A target as a model writes it.
    assert!(text(&f.argus(NOBODY, &["impact", "a.py::save"])).contains("keep"));
}

#[test]
fn the_questions_are_printed_without_one() {
    let out = text(&folder().argus(NOBODY, &["ask"]));
    assert!(out.contains("who calls create_order"), "{out}");
}

#[test]
fn a_daemon_that_knows_the_folder_is_asked_first() {
    let f = folder();
    let mut cfg = Config::new(f.root.join("data"));
    cfg.port = 0;
    std::fs::create_dir_all(f.root.join("codex")).unwrap();
    cfg.codex_home = Some(f.root.join("codex"));
    let daemon = Daemon::open(cfg).unwrap();
    let (server, addr) = bind(&daemon).unwrap();
    let url = format!("http://{addr}");
    let served = daemon.clone();
    // Ends with the test's process.
    std::thread::spawn(move || run(served, server));

    // It does not list the folder: the own graph is tried, and there is none.
    let out = text(&f.argus(&url, &["ask", "who calls save"]));
    assert!(out.contains("has no code graph yet"), "{out}");

    daemon.add_repo(Path::new(&f.repo)).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    let answer = loop {
        let out = text(&f.argus(&url, &["ask", "who calls save"]));
        if !out.contains("is being indexed") {
            break out;
        }
        assert!(Instant::now() < until, "{out}");
    };
    assert!(answer.starts_with("`save` has 1 caller: `keep`."), "{answer}");
    assert!(!f.repo.join(".argus").exists(), "the folder has no graph of its own");
}
