//! `argus memory` as it is called: the memory that the running daemon has for Codex, and the one
//! beside the repository's own graph where that one cannot be asked.

mod older;

use argus_proxy::server::{bind, run, Config, Daemon};
use older::{daemon_that_says, older_daemon, program_that_says};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A port nothing listens on. Only `an_argus_on_another_port_is_found_where_argus_daemon_looks_for_it`
/// leaves out the address. It asks nothing that changes something, as it would come to a daemon of this
/// computer when its own does not answer.
const NOBODY: &str = "http://127.0.0.1:9";

const RETAIN: [&str; 7] = [
    "memory",
    "retain",
    "Tokens expire after 15 minutes",
    "--kind",
    "decision",
    "--key",
    "auth.token-expiry",
];
const RECALL: [&str; 3] = ["memory", "recall", "token expiry"];
/// What is said of the two commands that [`correct_twice`] writes.
const RETAINED: &str = "retained cli-correction:cargo bench: Stored\nretained cli-correction:cargo test: Stored\n";
/// The fact in an answer, but for its date.
const FACT: &str = "- [decision] Tokens expire after 15 minutes (auth.token-expiry; ";

struct Folder {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.email=dev@example.com", "-c", "user.name=dev"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A repository (`repo`), and a worktree of it on a branch of its own (`fix`).
fn folder() -> Folder {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("repo");
    for folder in [&repo, &root.join("home")] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(repo.join("tokens.py"), "def renew(token):\n    return token\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&repo, &["worktree", "add", "-q", "-b", "fix", "../fix"]);
    Folder { _dir: dir, root }
}

impl Folder {
    /// A daemon on a port of its own, which knows none of the folders. It ends with the test's
    /// process.
    fn serve(&self) -> (Arc<Daemon>, String) {
        let mut cfg = Config::new(self.root.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(self.root.join("codex"));
        let daemon = Daemon::open(cfg).unwrap();
        let (server, addr) = bind(&daemon).unwrap();
        let served = daemon.clone();
        std::thread::spawn(move || run(served, server));
        (daemon, format!("http://{addr}"))
    }

    fn argus(&self, dir: &str, daemon: &str, args: &[&str]) -> Output {
        self.command(dir, args).env("ARGUS_DAEMON", daemon).output().unwrap()
    }

    /// One that is not told where the daemon is.
    fn command(&self, dir: &str, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_argus"));
        command
            .args(args)
            .current_dir(self.root.join(dir))
            .env("HOME", self.root.join("home"))
            .env_remove("CODEX_HOME")
            .env_remove("ARGUS_DAEMON");
        command
    }
}

/// Two sessions of Codex in `cwd`, both with the same commands that it had to correct.
fn correct_twice(codex_home: &Path, cwd: &Path) {
    let result = |exit: i32, text: &str| {
        format!("Chunk ID: 1a2b\nWall time: 1.0 seconds\nProcess exited with code {exit}\nOriginal token count: 10\nOutput:\n{text}")
    };
    let usage = "error: unexpected argument '--nocapturee' found\n\nUsage: cargo test [OPTIONS] [TESTNAME]\n";
    let bench = "error: unexpected argument '--no-runn' found\n\nUsage: cargo bench [OPTIONS] [BENCHNAME]\n";
    let calls = [
        ("cargo test --nocapturee", result(2, usage)),
        (
            "cargo test -- --nocapture",
            result(0, "test result: ok. 1 passed; 0 failed\n"),
        ),
        ("cargo bench --no-runn", result(2, bench)),
        ("cargo bench --no-run", result(0, "Finished `bench` profile\n")),
    ];
    let dir = codex_home.join("sessions/2026/11/10");
    std::fs::create_dir_all(&dir).unwrap();
    for session in ["a", "b"] {
        let line = |kind: &str, payload: Value| {
            json!({ "timestamp": "2026-11-10T10:00:00.000Z", "type": kind, "payload": payload }).to_string() + "\n"
        };
        let mut text = line("session_meta", json!({ "id": session, "cwd": cwd }));
        for (n, (command, output)) in calls.iter().enumerate() {
            let id = format!("call_{n}");
            let arguments = json!({ "cmd": command }).to_string();
            let call =
                json!({ "type": "function_call", "name": "exec_command", "call_id": id, "arguments": arguments });
            text += &line("response_item", call);
            let result = json!({ "type": "function_call_output", "call_id": id, "output": output });
            text += &line("response_item", result);
        }
        std::fs::write(dir.join(format!("rollout-2026-11-10T10-00-00-{session}.jsonl")), text).unwrap();
    }
}

/// What a command printed, and what it said beside it.
fn said(out: Output) -> (String, String) {
    let [text, note] = [out.stdout, out.stderr].map(|bytes| String::from_utf8(bytes).unwrap());
    assert!(out.status.success(), "{note}");
    (text, note)
}

fn refused(out: Output) -> String {
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn what_is_stored_in_a_terminal_is_in_the_memory_of_the_running_argus() {
    let f = folder();
    let (daemon, url) = f.serve();
    for dir in ["repo", "fix"] {
        daemon.add_repo(&f.root.join(dir)).unwrap();
    }
    let until = Instant::now() + Duration::from_secs(60);
    let (text, note) = loop {
        let out = f.argus("repo", &url, &RETAIN);
        if out.status.success() {
            break said(out);
        }
        let why = refused(out);
        assert!(why.contains("is being indexed") && Instant::now() < until, "{why}");
    };
    assert!(
        text.starts_with("Stored: ") && text.ends_with(" (linked to 0 code entities)\n"),
        "{text}"
    );
    assert_eq!(
        note,
        "argus: kept by the Argus that is running. Codex can find it, in every worktree of this repository that Argus \
         has a graph of.\n"
    );

    // Every worktree gets it, a moment later.
    let recalled = |dir: &str| f.argus(dir, &url, &RECALL);
    let (text, note) = said(recalled("repo"));
    assert!(text.contains(FACT), "{text}");
    assert!(note.contains(" facts, ") && !note.contains("argus: "), "{note}");
    while !String::from_utf8_lossy(&recalled("fix").stdout).contains(FACT) {
        assert!(Instant::now() < until, "{:?}", recalled("fix"));
    }
    let (page, _) = said(f.argus("repo", &url, &["memory", "page", "decisions"]));
    assert!(page.contains("- Tokens expire after 15 minutes _(since "), "{page}");
    let (pages, _) = said(f.argus("repo", &url, &["memory", "pages"]));
    assert!(
        pages.contains(&format!(" file(s) written to {}/data/graphs/", f.root.display())),
        "{pages}"
    );

    // What it refuses is not kept elsewhere.
    let why = refused(f.argus(
        "repo",
        &url,
        &["memory", "retain", "Tokens are long", "--kind", "rumour"],
    ));
    assert!(why.contains("unknown kind `rumour`; use one of world, "), "{why}");
    let why = refused(f.argus("repo", &url, &["memory", "page", "plans"]));
    assert!(why.contains("no page `plans`; "), "{why}");
    for dir in ["repo", "fix"] {
        assert!(
            !f.root.join(dir).join(".argus").exists(),
            "{dir} has no graph of its own"
        );
    }
}

/// A correction is for Codex too, so it is stored where a fact is.
#[test]
fn a_command_that_was_corrected_twice_is_stored_as_a_fact_is() {
    let f = folder();
    let repo = f.root.join("repo");
    correct_twice(&f.root.join("home/.codex"), &repo);
    let retain = ["usage", "discover", "--retain"];
    let recall = ["memory", "recall", "cargo test"];
    let fact =
        "- [convention] Use `cargo test -- --nocapture` instead of `cargo test --nocapturee` (unexpected argument; \
                seen 2 times). (cli-correction:cargo test; ";

    let (_, note) = said(f.argus("repo", NOBODY, &retain));
    let own = repo.join(".argus/graph.lbug");
    let kept = format!(
        "{RETAINED}argus: kept in {}, which only commands in a terminal and `argus mcp` read. The Argus that Codex \
         goes through did not get it: no Argus daemon answers at {NOBODY}. Open the Argus app or run `argus daemon \
         start --port 9`. Store it again to give it to Codex.\n",
        own.display()
    );
    assert_eq!(note, kept);
    assert!(said(f.argus("repo", NOBODY, &recall)).0.contains(fact));

    let (daemon, url) = f.serve();
    daemon.add_repo(&repo).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    let note = loop {
        let out = f.argus("repo", &url, &retain);
        if out.status.success() {
            break said(out).1;
        }
        let why = refused(out);
        assert!(why.contains("is being indexed") && Instant::now() < until, "{why}");
    };
    // It is a new one there: nothing was stored in that memory before.
    assert!(
        note.starts_with(&format!("{RETAINED}argus: kept by the Argus that is running. ")),
        "{note}"
    );
    let (text, _) = said(f.argus("repo", &url, &recall));
    assert!(text.contains(fact), "{text}");
}

#[test]
fn a_correction_that_cannot_be_stored_is_named_and_the_ones_before_it_are_said_to_be_kept() {
    let f = folder();
    correct_twice(&f.root.join("home/.codex"), &f.root.join("repo"));
    let daemon = daemon_that_says(vec![
        (
            "200 OK",
            r#"{"text":"Stored: a (linked to 0 code entities)\n","note":""}"#,
        ),
        (
            "200 OK",
            r#"{"why":"indexing","reason":"This folder is being indexed."}"#,
        ),
    ]);
    assert_eq!(
        refused(f.argus("repo", &daemon, &["usage", "discover", "--retain"])),
        "retained cli-correction:cargo bench: Stored\nargus: kept by the Argus that is running. Codex can find it, in \
         every worktree of this repository that Argus has a graph of.\nError: stopped at cli-correction:cargo test\n\n\
         Caused by:\n    the fact is not stored. This folder is being indexed.\n"
    );
    let daemon = daemon_that_says(vec![(
        "200 OK",
        r#"{"why":"indexing","reason":"This folder is being indexed."}"#,
    )]);
    assert_eq!(
        refused(f.argus("repo", &daemon, &["usage", "discover", "--retain"])),
        "Error: stopped at cli-correction:cargo bench; 1 more not tried\n\nCaused by:\n    the fact is not stored. \
         This folder is being indexed.\n"
    );
}

/// `argus daemon start --port 8788` leaves in the log where Argus runs, and one that starts at login
/// has a LaunchAgent that says it.
#[test]
fn an_argus_on_another_port_is_found_where_argus_daemon_looks_for_it() {
    let f = folder();
    let older = older_daemon(("400 Bad Request", r#"{"error":"no such endpoint"}"#));
    let home = f.root.join("home");
    std::fs::create_dir(home.join(".argus")).unwrap();
    let log = format!("argus: proxy and page on {older} (data in ~/.argus)\n");
    std::fs::write(home.join(".argus/serve.log"), log).unwrap();
    let all = |args: &[&str]| {
        let out = f.command("repo", args).output().unwrap();
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    for command in [
        &["ask", "who calls renew"][..],
        &["schema"],
        &["same", "--all"],
        &RECALL,
        &["profile", "list"],
    ] {
        let text = all(command);
        assert!(text.contains(" is older than this command"), "{command:?}: {text}");
    }
    // Without the text of another one: a report is private.
    assert!(all(&["report"]).contains(&older), "the report is not of {older}");

    let at_login = older_daemon((
        "200 OK",
        r#"{"why":"indexing","reason":"This folder is being indexed."}"#,
    ));
    let port = at_login.rsplit(':').next().unwrap();
    let agents = home.join("Library/LaunchAgents");
    std::fs::create_dir_all(&agents).unwrap();
    let agent = format!(
        "<plist><dict><key>ProgramArguments</key><array><string>/bin/argus</string><string>serve</string>\
         <string>--port</string><string>{port}</string></array></dict></plist>"
    );
    std::fs::write(agents.join("io.github.f8fvwgzc.argus.daemon.plist"), agent).unwrap();
    assert_eq!(all(&RECALL), "Error: This folder is being indexed.\n");
}

/// They would wait up to a minute for each answer.
#[test]
fn the_report_and_the_comparison_look_first_whether_an_argus_answers() {
    let f = folder();
    let task = "[[task]]\nname = \"slip\"\nprompt = \"Print the slip\"\ncheck = \"true\"\n";
    std::fs::write(f.root.join("repo/tasks.toml"), task).unwrap();
    let (report, comparison) = (&["report"][..], &["ab", "tasks.toml"][..]);
    let page = program_that_says("<p>Hello</p>", vec![("200 OK", "<p>Hello</p>")]);
    for command in [report, comparison] {
        for (at, why) in [
            (NOBODY, format!("no Argus daemon answers at {NOBODY}")),
            (&page, format!("what answers at {page} is not an Argus daemon")),
        ] {
            let port = at.rsplit(':').next().unwrap();
            assert_eq!(
                refused(f.argus("repo", at, command)),
                format!("Error: {why}. Open the Argus app or run `argus daemon start --port {port}`.\n")
            );
        }
    }
    // It answers as an Argus from before the rename does, but nothing in its status is of Argus.
    let other = program_that_says(r#"{"ok":true}"#, vec![("200 OK", r#"{"ok":true}"#)]);
    assert_eq!(
        refused(f.argus("repo", &other, comparison)),
        format!("Error: what answers at {other} is not an Argus daemon\n")
    );
}

#[test]
fn a_fact_that_no_running_argus_takes_is_kept_beside_the_own_graph_and_said_to_be_there() {
    let f = folder();
    let (_daemon, knows_nothing) = f.serve();
    let older = older_daemon(("400 Bad Request", r#"{"error":"no such endpoint"}"#));
    let refuses = daemon_that_says(vec![(
        "403 Forbidden",
        r#"{"error":"requests for another host name are refused"}"#,
    )]);
    let own = f.root.join("repo/.argus/graph.lbug");
    let own = own.display();
    let nobody =
        "no Argus daemon answers at http://127.0.0.1:9. Open the Argus app or run `argus daemon start --port 9`.";
    let no = format!("the Argus at {refuses} refused it: requests for another host name are refused.");
    for (daemon, stored, why) in [
        (NOBODY, "Stored: ", nobody),
        (&older, "Repeated: ", "it is older than this command. Update Argus."),
        (
            &knows_nothing,
            "Repeated: ",
            "it has no graph of this folder. Add the folder there.",
        ),
        (&refuses, "Repeated: ", &no),
    ] {
        let (text, note) = said(f.argus("repo", daemon, &RETAIN));
        assert!(text.starts_with(stored), "{text}");
        assert_eq!(
            note,
            format!(
                "argus: kept in {own}, which only commands in a terminal and `argus mcp` read. The Argus that Codex \
                 goes through did not get it: {why} Store it again to give it to Codex.\n"
            )
        );
        let place =
            format!("argus: this is the memory in {own}. The Argus that Codex goes through did not answer: {why}\n");
        let (text, note) = said(f.argus("repo", daemon, &RECALL));
        assert!(text.contains(FACT), "{text}");
        assert!(note.starts_with(&format!("{place}1 facts, ")), "{note}");
        // It can also be why there is no answer.
        let no_page = refused(f.argus("repo", daemon, &["memory", "page", "plans"]));
        assert!(
            no_page.starts_with(&format!("{place}Error: no page `plans`")),
            "{no_page}"
        );
    }

    // A graph that is named leaves the daemon out.
    let named = f.root.join("notes/graph.lbug");
    let named = named.to_str().unwrap();
    let (_, note) = said(f.argus("repo", &knows_nothing, &[&["--db", named], &RETAIN[..]].concat()));
    assert_eq!(note, format!("argus: kept in {named}.\n"));
    let (text, note) = said(f.argus("repo", &knows_nothing, &[&["--db", named], &RECALL[..]].concat()));
    assert!(text.contains(FACT) && note.lines().count() == 1, "{text}{note}");
}

/// An empty one would hide a graph in a folder with the old name.
#[test]
fn a_question_to_a_memory_makes_no_graph() {
    let f = folder();
    let own = f.root.join("repo/.argus/graph.lbug");
    let own = own.to_str().unwrap();
    for question in [&RECALL[..], &["memory", "pages"], &["memory", "page", "decisions"]] {
        assert_eq!(
            refused(f.argus("repo", NOBODY, &[&["--db", own], question].concat())),
            format!("Error: there is no graph at {own}.\n")
        );
        assert_eq!(
            refused(f.argus("repo", NOBODY, question)),
            format!(
                "Error: there is no graph at {own}. The Argus that Codex goes through did not answer: no Argus daemon \
                 answers at {NOBODY}. Open the Argus app or run `argus daemon start --port 9`.\n"
            )
        );
        assert!(!f.root.join("repo/.argus").exists(), "{question:?}");
    }
}

#[test]
fn a_fact_that_is_stored_nowhere_is_said_not_to_be() {
    let f = folder();
    // This one has the folder, but not now.
    let indexing = older_daemon((
        "200 OK",
        r#"{"why":"indexing","reason":"This folder is being indexed."}"#,
    ));
    let not_now = "This folder is being indexed.\n";
    assert_eq!(
        refused(f.argus("repo", &indexing, &RECALL)),
        format!("Error: {not_now}")
    );
    assert_eq!(
        refused(f.argus("repo", &indexing, &RETAIN)),
        format!("Error: the fact is not stored. {not_now}")
    );

    // Nobody answers, and the repository has no room for a graph.
    let place = f.root.join("repo/.argus");
    std::fs::write(&place, "").unwrap();
    let why = refused(f.argus("repo", NOBODY, &RETAIN));
    let expected = format!(
        "Error: the fact is not stored. The Argus that Codex goes through did not get it: no Argus daemon answers at \
         {NOBODY}. Open the Argus app or run `argus daemon start --port 9`. Store it again to give it to Codex.\n\n\
         Caused by:\n    0: cannot create {}\n    1: ",
        place.display()
    );
    assert!(why.starts_with(&expected), "{why}");
}
