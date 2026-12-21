//! `argus schema` as it is called, with the repository's own graph.

use argus_proxy::server::{bind, run, Config, Daemon};
use serde_json::Value;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A port nothing listens on: the tests never ask a daemon of this computer.
const NOBODY: &str = "http://127.0.0.1:9";

struct Folder {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

/// Two databases: a library with two tables, and one table of notes.
fn folder() -> Folder {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    for (path, text) in [
        (
            "library/migrations/0001_shelves.sql",
            "CREATE TABLE shelves (\n  id bigint PRIMARY KEY,\n  label text NOT NULL\n);\n",
        ),
        (
            "library/migrations/0002_books.sql",
            "CREATE TABLE books (\n  id bigint PRIMARY KEY,\n  shelf_id bigint NOT NULL REFERENCES shelves (id)\n);\n",
        ),
        ("notes/migrations/0001_notes.sql", "CREATE TABLE notes (body text);\n"),
        (
            "library/repo.py",
            "def add_book(db):\n    db.execute(\"INSERT INTO books (shelf_id) VALUES (1)\")\n",
        ),
    ] {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    // What `--path` finds its way up to.
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    Folder { _dir: dir, root, repo }
}

impl Folder {
    fn argus_at(&self, dir: &str, daemon: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_argus"))
            .args(args)
            .current_dir(self.root.join(dir))
            .env("HOME", self.root.join("home"))
            .env("ARGUS_DAEMON", daemon)
            .output()
            .unwrap()
    }

    fn argus(&self, args: &[&str]) -> Output {
        self.argus_at("repo", NOBODY, args)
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

#[test]
fn the_own_graph_tells_the_tables() {
    let f = folder();
    let none = refused(&f.argus(&["schema"]));
    assert!(
        none.contains("has no code graph of its own, and no Argus daemon answers at http://127.0.0.1:9. Open the Argus app or run `argus serve`, or run `argus index` in the folder."),
        "{none}"
    );
    assert!(!f.repo.join(".argus").exists(), "asking makes no graph");

    text(&f.argus(&["index"]));
    let all = text(&f.argus(&["schema"]));
    assert!(
        all.contains("  books: 2 columns, refers to shelves  library/migrations/0002_books.sql:1\n")
            && all.contains("  notes: 1 column  notes/migrations/0001_notes.sql:1\n"),
        "{all}"
    );
    let books = text(&f.argus(&["schema", "Books"]));
    assert!(books.starts_with("books: a table of library/migrations"), "{books}");
    assert!(
        books.contains("\n  shelf_id bigint NOT NULL  library/migrations/0002_books.sql:3\n"),
        "{books}"
    );
    assert!(books.contains("\nWritten by\n  add_book"), "{books}");
    assert!(!books.contains("Files have changed"), "{books}");

    // From another folder, and from one inside the repository.
    assert_eq!(text(&f.argus_at("home", NOBODY, &["schema", "--path", "../repo"])), all);
    assert_eq!(
        text(&f.argus_at("home", NOBODY, &["schema", "--path", "../repo/library"])),
        all
    );
    let both = refused(&f.argus(&["schema", "--path", ".", "--repo", "."]));
    assert!(both.contains("cannot be used with"), "{both}");
    let nowhere = refused(&f.argus(&["schema", "--path", "nowhere"]));
    assert!(nowhere.contains("cannot open nowhere"), "{nowhere}");

    // One database of the two.
    let notes = text(&f.argus(&["schema", "--database", "notes/migrations"]));
    assert!(notes.contains("notes: 1 column") && !notes.contains("books"), "{notes}");
    let other = refused(&f.argus(&["schema", "--database", "archive"]));
    assert!(
        other.contains(
            "There is no database `archive`. There is: migrations:library/migrations, migrations:notes/migrations."
        ),
        "{other}"
    );

    // What changed since is said.
    std::fs::write(f.repo.join("later.py"), "x = 1\n").unwrap();
    let later = text(&f.argus(&["schema", "notes"]));
    assert!(
        later.ends_with("\nFiles have changed since they were read.\n"),
        "{later}"
    );
}

#[test]
fn an_unknown_table_gets_the_three_closest_names() {
    let f = folder();
    text(&f.argus(&["index"]));
    let no = refused(&f.argus(&["schema", "book"]));
    assert!(
        no.contains("No table `book` was found. The closest names: books, notes, shelves."),
        "{no}"
    );
    let no = refused(&f.argus(&["schema", "books", "--database", "notes/migrations"]));
    assert!(
        no.contains("No table `books` was found in the database `notes/migrations`. The closest names: notes."),
        "{no}"
    );
    let out = f.argus(&["schema", "book", "--json"]);
    assert!(!out.status.success());
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert!(
        value["reason"].as_str().unwrap().contains("books, notes, shelves"),
        "{value}"
    );
}

#[test]
fn the_answer_is_given_as_json_too() {
    let f = folder();
    text(&f.argus(&["index"]));
    let json = |args: &[&str]| -> Value { serde_json::from_str(&text(&f.argus(args))).unwrap() };
    let all = json(&["schema", "--json"]);
    assert_eq!((&all["ok"], &all["fresh"]), (&Value::Bool(true), &Value::Bool(true)));
    assert_eq!(all["databases"].as_array().unwrap().len(), 2);
    let notes = json(&["schema", "--json", "--database", "migrations:notes/migrations"]);
    assert_eq!(notes["databases"].as_array().unwrap().len(), 1);
    assert_eq!(notes["databases"][0]["tables"][0]["columns"][0]["name"], "body");

    let shelves = json(&["schema", "shelves", "--json"]);
    let shelves = &shelves["tables"][0];
    assert_eq!(shelves["database"], "migrations:library/migrations");
    assert_eq!(shelves["table"]["columns"][1]["nullable"], false);
    assert_eq!(shelves["referred_to_by"][0]["table"], "books");
    let books = json(&["schema", "books", "--json"]);
    assert_eq!(books["tables"][0]["uses"][0]["by"], "add_book");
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
    let out = refused(&f.argus_at("repo", &url, &["schema"]));
    assert!(out.contains("has no code graph yet"), "{out}");

    daemon.add_repo(&f.repo).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    let answer = loop {
        let out = f.argus_at("repo", &url, &["schema", "books"]);
        if out.status.success() {
            break text(&out);
        }
        let why = refused(&out);
        assert!(why.contains("is being indexed") && Instant::now() < until, "{why}");
    };
    assert!(answer.starts_with("books: a table of library/migrations"), "{answer}");
    assert!(answer.contains("\nWritten by\n  add_book"), "{answer}");
    assert!(!f.repo.join(".argus").exists(), "the folder has no graph of its own");
}

/// Codex runs commands in a sandbox that keeps them off the network: the
/// daemon that has the folder is not reached, and that is said, not that there
/// is no graph.
#[cfg(target_os = "macos")]
#[test]
fn a_daemon_that_a_sandbox_keeps_out_of_reach_is_said_to_be_that() {
    let f = folder();
    let mut cfg = Config::new(f.root.join("data"));
    cfg.port = 0;
    let daemon = Daemon::open(cfg).unwrap();
    let (server, addr) = bind(&daemon).unwrap();
    let url = format!("http://{addr}");
    let served = daemon.clone();
    // Ends with the test's process.
    std::thread::spawn(move || run(served, server));
    daemon.add_repo(&f.repo).unwrap();
    let sandboxed = |args: &[&str]| {
        Command::new("/usr/bin/sandbox-exec")
            .args([
                "-p",
                "(version 1)(allow default)(deny network-outbound (remote ip \"localhost:*\"))",
            ])
            .arg(env!("CARGO_BIN_EXE_argus"))
            .args(args)
            .current_dir(&f.repo)
            .env("HOME", f.root.join("home"))
            .env("ARGUS_DAEMON", &url)
            .output()
            .unwrap()
    };
    for command in [&["schema"][..], &["same", "--all"], &["ask", "who calls add_book"]] {
        let out = sandboxed(command);
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            said.contains(&format!(
                "has no code graph of its own, and this command may not connect to the Argus daemon at {url}"
            )),
            "{command:?}: {said}"
        );
        assert!(said.contains("Run it outside the sandbox"), "{said}");
    }
    // Where nothing listens, nothing is said of a sandbox.
    let out = refused(&f.argus(&["schema"]));
    assert!(
        out.contains(&format!(
            "has no code graph of its own, and no Argus daemon answers at {NOBODY}."
        )),
        "{out}"
    );
}

/// The head of a request, after its body is read too: a connection that is
/// closed with something unread is reset, and the answer is lost with it.
fn whole_request(stream: &std::net::TcpStream) -> String {
    let mut from = std::io::BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") && from.read_line(&mut head).unwrap() > 0 {}
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().unwrap())
    });
    from.read_exact(&mut vec![0; length.unwrap_or(0)]).unwrap();
    head
}

/// A daemon that names itself and answers every other question with `refusal`.
fn older_daemon(refusal: (&'static str, &'static str)) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // Ends with the test's process.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = whole_request(&stream);
            let (status, body) = if request.starts_with("GET /health ") {
                ("200 OK", r#"{"name":"argus","api":"/api"}"#)
            } else {
                refusal
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[test]
fn with_an_older_daemon_the_own_graph_is_read_and_its_absence_explained() {
    let f = folder();
    // What version 0.1.0 says, and what a server without such a path does.
    let refusals = [
        ("400 Bad Request", r#"{"error":"no such endpoint"}"#),
        ("404 Not Found", r#"{"ok":false,"error":"unknown"}"#),
    ];
    let daemons = refusals.map(older_daemon);
    for url in &daemons {
        let none = refused(&f.argus_at("repo", url, &["schema"]));
        assert!(
            none.contains("has no code graph of its own, and the Argus that is running is older than this command"),
            "{none}"
        );
    }
    let url = &daemons[0];
    text(&f.argus(&["index"]));
    let all = text(&f.argus_at("repo", url, &["schema"]));
    assert!(all.contains("  books: 2 columns"), "{all}");
}
