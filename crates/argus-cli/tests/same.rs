//! `argus same` as it is called, with the repository's own graph and through a
//! daemon.

use argus_proxy::server::{bind, run, Config, Daemon};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A port nothing listens on: the tests never ask a daemon of this computer.
const NOBODY: &str = "http://127.0.0.1:9";

const LABEL: &str = "def shelf_label(book, width):
    parts = [book.author.upper(), book.title.strip()]
    line = \" / \".join(parts)
    if len(line) > width:
        line = line[: width - 3] + \"...\"
    return \"[\" + line.ljust(width) + \"]\"
";

struct Folder {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

fn git(f: &Folder, args: &[&str]) {
    let who = [
        "-c",
        "user.name=Ada",
        "-c",
        "user.email=ada@example.com",
        "-c",
        "commit.gpgsign=false",
    ];
    let out = Command::new("git")
        .args(who)
        .args(args)
        .current_dir(&f.repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A repository with one commit, and a file written after it that repeats a
/// function of the commit.
fn folder() -> Folder {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("shop")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::write(repo.join("shop/labels.py"), LABEL).unwrap();
    let f = Folder { _dir: dir, root, repo };
    git(&f, &["init", "-q", "-b", "main"]);
    git(&f, &["add", "-A"]);
    git(&f, &["commit", "-q", "-m", "first"]);
    let copy = LABEL.replace("shelf_label", "ticket_text").replace("line", "text");
    std::fs::write(f.repo.join("shop/tickets.py"), copy).unwrap();
    f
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

fn refused(out: &Output) -> String {
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8(out.stderr.clone()).unwrap()
}

const PAIR: &str = "ticket_text (shop/tickets.py:1-6) has the same code as shelf_label (shop/labels.py:1-6), \
                    no other file is known to use it\n";

/// Without git nothing says where a project starts but the folder the command
/// runs in.
#[test]
fn a_folder_of_a_project_without_git_is_compared_too() {
    let f = folder();
    std::fs::remove_dir_all(f.repo.join(".git")).unwrap();
    text(&f.argus(NOBODY, &["index"]));
    let found = text(&f.argus(NOBODY, &["same", "shop"]));
    assert_eq!(found.matches("has the same code as").count(), 1, "{found}");
}

#[test]
fn the_repeated_code_of_the_changed_files_is_listed() {
    let f = folder();
    let none = refused(&f.argus(NOBODY, &["same"]));
    assert!(
        none.contains("has no code graph of its own, and no Argus daemon answers at http://127.0.0.1:9. Open the Argus app or run `argus daemon start --port 9`. Or run `argus index` in the folder."),
        "{none}"
    );
    text(&f.argus(NOBODY, &["index"]));

    let changed = text(&f.argus(NOBODY, &["same"]));
    assert!(changed.starts_with(PAIR), "{changed}");
    assert!(
        changed.contains("1 pair found. Compared: 1 function in 1 file changed since the last commit, with 1 function"),
        "{changed}"
    );
    // A file, the folder, and all: the pair is there once.
    for args in [
        vec!["same", "shop/tickets.py"],
        vec!["same", "shop"],
        vec!["same", "--all"],
    ] {
        let all = text(&f.argus(NOBODY, &args));
        assert_eq!(all.matches("has the same code as").count(), 1, "{args:?}: {all}");
    }
    let value: Value = serde_json::from_str(&text(&f.argus(NOBODY, &["same", "--json"]))).unwrap();
    assert_eq!(
        (&value["ok"], &value["asked"]),
        (&Value::Bool(true), &Value::from("changed"))
    );
    let pair = &value["pairs"][0];
    assert_eq!(
        (&pair["level"], &pair["likeness"]),
        (&Value::from("same"), &Value::from(1.0))
    );
    assert_eq!(pair["old"]["file_path"], "shop/labels.py");

    git(&f, &["add", "-A"]);
    git(&f, &["commit", "-q", "-m", "second"]);
    let nothing = text(&f.argus(NOBODY, &["same"]));
    assert_eq!(nothing, "No file with code is changed since the last commit.\n");
    let nowhere = refused(&f.argus(NOBODY, &["same", "nowhere.py"]));
    assert!(nowhere.contains("cannot open nowhere.py"), "{nowhere}");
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
    daemon.add_repo(&f.repo).unwrap();

    let until = Instant::now() + Duration::from_secs(60);
    let answer = loop {
        let out = f.argus(&url, &["same"]);
        if out.status.success() {
            break text(&out);
        }
        let why = refused(&out);
        assert!(why.contains("is being indexed") && Instant::now() < until, "{why}");
    };
    assert!(answer.starts_with(PAIR), "{answer}");
    assert!(!f.repo.join(".argus").exists(), "the folder has no graph of its own");
}
