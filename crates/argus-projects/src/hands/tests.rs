//! The tools in the hands of somebody who wants out of the folder, and of an agent that does its
//! work.

use super::*;
use crate::git;
use serde_json::json;
use std::cell::Cell;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;

const NOT_SHOWN: &str = "<value not shown>";

/// As the graph hides values: what stands behind `SECRET=`, behind `token: ` in a `.yaml`, and the
/// lines of a block from the one that begins it on. Every line stays a line.
fn mask(path: &str, text: &str) -> String {
    let mut inside = false;
    let lines = text.split('\n').map(|line| {
        inside = (inside || line == "BEGIN BLOCK") && line != "END BLOCK";
        match line.split_once("SECRET=") {
            Some((front, _)) => format!("{front}SECRET={NOT_SHOWN}"),
            None if inside && line != "BEGIN BLOCK" => NOT_SHOWN.to_string(),
            None if path.ends_with(".yaml") && line.starts_with("token: ") => format!("token: {NOT_SHOWN}"),
            None => line.to_string(),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn run(dir: &Path, args: &[&str]) -> String {
    let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
    let out = Command::new("git").args(me).arg("-C").arg(dir).args(args).output();
    let out = out.unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(out.status.success(), "git {args:?}: {said}");
    said.trim_end().to_string()
}

fn put(at: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// A repository with one commit, and a copy of it as Argus makes one.
struct Lab {
    _dir: tempfile::TempDir,
    top: PathBuf,
    repo: PathBuf,
    copy: PathBuf,
    start: String,
}

impl Lab {
    fn new(files: &[(&str, &str)]) -> Lab {
        Lab::with(|repo| files.iter().for_each(|(path, text)| put(&repo.join(path), text)))
    }

    fn with(fill: impl FnOnce(&Path)) -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (repo, copy) = (top.join("cart-demo"), top.join("copy"));
        run(&top, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        fill(&repo);
        run(&repo, &["add", "-A", "-f"]);
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "First"]);
        run(
            &repo,
            &["worktree", "add", "-q", "-b", "argus/fix", copy.to_str().unwrap()],
        );
        git::copies::watch(&copy);
        let start = run(&repo, &["rev-parse", "HEAD"]);
        Lab {
            _dir: dir,
            top,
            repo,
            copy,
            start,
        }
    }

    fn project(&self) -> ProjectInfo {
        ProjectInfo {
            id: "p".into(),
            name: "cart-demo".into(),
            root: self.repo.clone(),
            git: true,
            default_branch: None,
            worktrees: Vec::new(),
        }
    }

    fn hands(&self, write: bool) -> Hands {
        Hands::new(&self.project(), &self.copy, Some(&self.start), &self.start, write).unwrap()
    }

    fn text(&self, path: &str) -> String {
        std::fs::read_to_string(self.copy.join(path)).unwrap()
    }
}

impl Hands {
    fn does(&self, tool: &str, args: Value) -> String {
        self.call(tool, &args, &mask)
            .unwrap_or_else(|why| panic!("{tool} {args}: {why}"))
    }

    fn refuses(&self, tool: &str, args: Value) -> String {
        match self.call(tool, &args, &mask) {
            Ok(said) => panic!("{tool} {args}: {said}"),
            Err(why) => {
                assert!(why.ends_with(['.', '?']) && !why.contains("/private/"), "{why}");
                why
            }
        }
    }
}

#[test]
fn the_tools_are_told_as_mcp_wants_them() {
    let one = ["web".to_string()];
    let names = |write: bool| -> Vec<String> {
        let all = tools(write, &one);
        all.iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    };
    let read = ["list_files", "read_file", "search_text", "show_changes"];
    assert_eq!(names(false), read);
    let write = ["write_file", "edit_file", "delete_file", "move_file"];
    assert_eq!(names(true), [read, write].concat());
    for tool in tools(true, &one) {
        let is_read = read.contains(&tool["name"].as_str().unwrap());
        assert_eq!(tool["annotations"]["readOnlyHint"], is_read);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
        assert_eq!(tool["annotations"].get("destructiveHint").is_none(), is_read);
        assert!(tool["description"].as_str().unwrap().len() < 160, "{tool}");
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["inputSchema"]["properties"].get("repo").is_none());
    }
    // Nothing is its own in a turn that only reads.
    let changes = |write: bool| tools(write, &one)[3].clone();
    assert!(changes(true)["inputSchema"]["properties"]["of"].is_object());
    assert!(changes(false)["inputSchema"]["properties"].get("of").is_none());
    assert!(!changes(false)["description"].as_str().unwrap().contains("you"));
    let two = tools(false, &["web".to_string(), "api".to_string()]);
    assert_eq!(
        two[1]["inputSchema"]["properties"]["repo"]["enum"],
        json!(["web", "api"])
    );
    assert_eq!(two[1]["inputSchema"]["required"], json!(["repo", "path"]));
    let size = serde_json::to_string(&tools(true, &one)).unwrap().len();
    assert!(size < 5_000, "{size} bytes go with every conversation");
}

#[test]
fn a_wrong_call_is_told_the_right_one() {
    let lab = Lab::new(&[("a.txt", "one\n")]);
    let hands = lab.hands(false);
    let why = hands.refuses("run_command", json!({ "command": "ls" }));
    assert_eq!(
        why,
        "There is no such tool here. There are: list_files, read_file, search_text, show_changes."
    );
    let why = hands.refuses("read_file", json!({ "path": "a.txt", "offset": 3 }));
    assert_eq!(
        why,
        "read_file has no argument `offset`. It takes `path`, `from`, `lines`."
    );
    assert_eq!(hands.refuses("read_file", Value::Null), "read_file needs `path`.");
    assert_eq!(
        hands.refuses("read_file", json!({ "path": 3 })),
        "`path` must be a text."
    );
    assert!(hands.refuses("read_file", json!([1])).contains("as an object"));
    for from in [json!(0), json!(-1), json!(1.5), json!("x"), json!([])] {
        assert!(hands
            .refuses("read_file", json!({ "path": "a.txt", "from": from }))
            .contains("a whole number"));
    }
    hands.does(
        "read_file",
        json!({ "path": "a.txt", "from": "1", "lines": 1e9, "repo": "web" }),
    );
    for tool in ["write_file", "edit_file", "delete_file", "move_file"] {
        assert!(hands
            .refuses(tool, json!({ "path": "a.txt" }))
            .contains("This turn only reads"));
    }
    assert_eq!(hands.numbers().files, 0);
    assert_eq!(hands.numbers().calls, 15);
}

#[test]
fn no_path_leads_out_of_the_folder() {
    let lab = Lab::with(|repo| {
        put(&repo.join("src/app.ts"), "one\n");
        let link = |to: &str, at: &str| symlink(to, repo.join(at)).unwrap();
        link("/etc/hosts", "hosts");
        link("../..", "up");
        link("src", "same");
        link("src/app.ts", "app");
    });
    put(&lab.top.join("outside.txt"), "PRIVATE\n");
    let hands = lab.hands(true);
    let ways = [
        "../outside.txt",
        "src/../../outside.txt",
        "src/..",
        "/etc/hosts",
        "~/x",
        "~",
        ".git",
        ".git/config",
        ".GIT/config",
        "./.Git",
        "src/.git/hooks/pre-commit",
        ".git./config",
        ".git ",
        "git~1/config",
        ".g\u{200c}it/config",
        ".git\u{feff}",
        ".git::$INDEX_ALLOCATION/x",
        "src\\..\\..\\outside.txt",
        "C:\\x",
        "src/app.ts\0.txt",
        "a\nb",
        "hosts",
        "up/outside.txt",
        "up/copy/src/app.ts",
        "same/app.ts",
        "app",
    ];
    for way in ways {
        let mut calls = vec![
            ("read_file", json!({ "path": way })),
            ("write_file", json!({ "path": way, "text": "x" })),
            ("edit_file", json!({ "path": way, "old": "one", "new": "x" })),
            ("delete_file", json!({ "path": way })),
            ("move_file", json!({ "from": way, "to": "new.txt" })),
            ("move_file", json!({ "from": "src/app.ts", "to": way })),
        ];
        // These two are entries of the list. Nothing is read through them.
        if !matches!(way, "hosts" | "app") {
            calls.push(("list_files", json!({ "folder": way })));
            calls.push(("search_text", json!({ "folder": way, "text": "PRIVATE" })));
        }
        for (tool, args) in calls {
            let why = hands.refuses(tool, args);
            assert!(!why.contains("PRIVATE") && !why.contains("localhost"), "{why}");
        }
    }
    assert!(hands
        .refuses("read_file", json!({ "path": "app" }))
        .contains("a link to src/app.ts"));
    assert!(!hands.refuses("read_file", json!({ "path": "hosts" })).contains("/etc"));
    let found = hands.does("search_text", json!({ "text": "localhost" }));
    assert!(found.starts_with("Nothing found"), "{found}");
    assert_eq!(
        std::fs::read_to_string(lab.top.join("outside.txt")).unwrap(),
        "PRIVATE\n"
    );
    assert_eq!(run(&lab.copy, &["status", "--porcelain"]), "", "nothing has changed");
    assert_eq!(hands.numbers().files, 0);
}

#[test]
fn a_search_says_which_files_it_left_out_for_their_size() {
    let large = "find me\n".repeat((4 << 20) / 8 + 1);
    let lab = Lab::new(&[("large.txt", large.as_str()), ("a.txt", "one\n")]);
    let hands = lab.hands(false);
    let found = hands.does("search_text", json!({ "text": "find me" }));
    assert_eq!(
        found,
        "Nothing found, in 1 file.\nNot searched: 1 file with more than 4 MB.\n"
    );
    let found = hands.does("search_text", json!({ "text": "one" }));
    assert!(
        found.ends_with("  1: one\nNot searched: 1 file with more than 4 MB.\n"),
        "{found}"
    );
}

/// What git does not know of can only be there when somebody put it there. It is refused by the
/// system all the same.
#[test]
fn what_stands_in_the_place_of_a_file_is_not_opened() {
    let lab = Lab::new(&[("a/one.txt", "one\n"), ("two.txt", "two\n"), ("three.txt", "three\n")]);
    let hands = lab.hands(true);
    put(&lab.top.join("home/one.txt"), "PRIVATE\n");
    std::fs::rename(lab.copy.join("a"), lab.top.join("was")).unwrap();
    symlink(lab.top.join("home"), lab.copy.join("a")).unwrap();
    std::fs::remove_file(lab.copy.join("two.txt")).unwrap();
    symlink(lab.top.join("home/one.txt"), lab.copy.join("two.txt")).unwrap();
    std::fs::remove_file(lab.copy.join("three.txt")).unwrap();
    assert!(Command::new("mkfifo")
        .arg(lab.copy.join("three.txt"))
        .status()
        .unwrap()
        .success());
    for path in ["a/one.txt", "two.txt", "three.txt"] {
        for (tool, args) in [
            ("read_file", json!({ "path": path })),
            ("write_file", json!({ "path": path, "text": "x" })),
            ("edit_file", json!({ "path": path, "old": "PRIVATE", "new": "x" })),
            ("delete_file", json!({ "path": path })),
            ("move_file", json!({ "from": path, "to": "new.txt" })),
            ("show_changes", json!({ "path": path })),
        ] {
            let said = hands.call(tool, &args, &mask).unwrap_or_else(|why| why);
            assert!(
                !said.contains("PRIVATE") && !said.contains("Failed"),
                "{tool} {path}: {said}"
            );
        }
    }
    assert!(hands
        .refuses("write_file", json!({ "path": "a/new.txt", "text": "x" }))
        .contains("a link"));
    assert!(hands
        .does("search_text", json!({ "text": "PRIVATE" }))
        .starts_with("Nothing"));
    assert_eq!(
        std::fs::read_to_string(lab.top.join("home/one.txt")).unwrap(),
        "PRIVATE\n"
    );
    assert_eq!(std::fs::read_dir(lab.top.join("home")).unwrap().count(), 1);
}

#[test]
fn another_repository_in_the_folder_is_out_of_reach() {
    let lab = Lab::new(&[("a.txt", "one\n"), ("lib/b.txt", "two\n")]);
    run(&lab.top, &["init", "-q", lab.copy.join("lib").to_str().unwrap()]);
    let hands = lab.hands(true);
    for (tool, args) in [
        ("read_file", json!({ "path": "lib/b.txt" })),
        ("write_file", json!({ "path": "lib/c.txt", "text": "x" })),
        ("write_file", json!({ "path": "lib/d/c.txt", "text": "x" })),
    ] {
        assert!(hands.refuses(tool, args).contains("a repository of its own"));
    }
}

#[test]
fn only_what_git_tracks_and_this_turn_made_is_there() {
    let lab = Lab::new(&[(".gitignore", "*.log\n/build/\n"), ("src/app.ts", "find me\n")]);
    put(&lab.copy.join("notes.txt"), "find me\n");
    put(&lab.copy.join("debug.log"), "find me\n");
    put(&lab.copy.join("build/out.js"), "find me\n");
    put(&lab.repo.join("mine.txt"), "find me\n");
    let hands = lab.hands(true);
    assert_eq!(
        hands.does("list_files", json!({})),
        "2 files:\n.gitignore\nsrc/app.ts\n"
    );
    let found = hands.does("search_text", json!({ "text": "find me" }));
    assert_eq!(found, "1 line in 1 file:\nsrc/app.ts\n  1: find me\n");
    // The same words as for a file that is not there.
    for path in ["notes.txt", "debug.log", "build/out.js", "nothing.txt"] {
        let why = hands.refuses("read_file", json!({ "path": path }));
        assert!(
            why.starts_with(&format!("There is no file {path} that git tracks.")),
            "{why}"
        );
    }
    let changed = hands.does("show_changes", json!({}));
    assert_eq!(changed, "The branch has changed nothing.");
    let why = hands.refuses("write_file", json!({ "path": "notes.txt", "text": "x" }));
    assert!(why.contains("that you did not make"), "{why}");
    for path in ["new.log", "build/new.js", "src/new.log"] {
        let why = hands.refuses("write_file", json!({ "path": path, "text": "x" }));
        assert!(why.contains("Git ignores"), "{why}");
        assert!(!lab.copy.join(path).exists());
        let args = json!({ "from": "src/app.ts", "to": path });
        assert!(hands.refuses("move_file", args).contains("Git ignores"));
    }
    // What the turn makes is there from then on, also in a search and below a new folder.
    let made = hands.does(
        "write_file",
        json!({ "path": "docs/new/a b.md", "text": "find me\ntoo\n" }),
    );
    assert_eq!(made, "Made docs/new/a b.md with 2 lines.");
    let list = hands.does("list_files", json!({ "folder": "docs" }));
    assert_eq!(list, "1 file in docs:\ndocs/new/a b.md\n");
    assert!(hands
        .does("search_text", json!({ "text": "find me" }))
        .starts_with("2 lines in 2 files"));
    assert!(hands
        .does("read_file", json!({ "path": "docs/new/a b.md" }))
        .contains("2\ttoo\n"));
    // The next turn has it only when that one goes on with what this one left.
    let made = hands.made();
    assert_eq!(made, ["docs/new/a b.md"]);
    let next = lab.hands(true);
    assert!(next
        .refuses("read_file", json!({ "path": "docs/new/a b.md" }))
        .contains("There is no file"));
    put(&lab.copy.join(".env"), "find me\n");
    let next = lab.hands(true).goes_on().unwrap();
    let left = ["docs/new/a b.md", "notes.txt"];
    assert_eq!(next.made(), left, "what git ignores and what holds keys stays out");
    next.does("read_file", json!({ "path": "docs/new/a b.md" }));
    assert_eq!(next.numbers().files, 0, "it was another turn that made it");
}

#[test]
fn the_folder_of_the_users_own_agent() {
    let lab = Lab::new(&[
        (".gitignore", "*.log\n"),
        ("AGENTS.md", "Be kind.\n"),
        ("a.txt", "one\n"),
    ]);
    put(&lab.copy.join("notes.txt"), "find me\n");
    put(&lab.copy.join("debug.log"), "find me\n");
    put(&lab.copy.join(".env"), "KEY=find me\n");
    let own = |folder: &Path, write: bool| {
        let hands = Hands::own(&lab.project(), folder, Some("main"), write);
        hands.map_err(|error| error.to_string())
    };
    // The new files that somebody made here belong to the work, but for those with keys.
    let hands = own(&lab.copy, true).unwrap();
    let list = hands.does("list_files", json!({}));
    assert_eq!(list, "4 files:\n.gitignore\nAGENTS.md\na.txt\nnotes.txt\n");
    hands.does(
        "edit_file",
        json!({ "path": "notes.txt", "old": "find", "new": "found" }),
    );
    hands.does(
        "edit_file",
        json!({ "path": "AGENTS.md", "old": "kind", "new": "kind and short" }),
    );
    for path in [".env", ".claude/settings.json", ".codex/config.toml", ".mcp.json"] {
        hands.refuses("write_file", json!({ "path": path, "text": "x" }));
    }
    let changed = hands.does("show_changes", json!({}));
    assert!(changed.starts_with("The branch has changed 2 files:\n"), "{changed}");
    // A file that a command made is there after a look.
    put(&lab.copy.join("made.txt"), "by a command\n");
    hands.refuses("read_file", json!({ "path": "made.txt" }));
    hands.notice().unwrap();
    hands.does("read_file", json!({ "path": "made.txt" }));

    // The folder in which the user works is only read, also what is new in it.
    put(&lab.repo.join("mine.txt"), "new\n");
    let why = own(&lab.repo, true).err().unwrap();
    assert!(why.ends_with("is not a copy that Argus made"), "{why}");
    let hands = own(&lab.repo, false).unwrap();
    hands.does("read_file", json!({ "path": "mine.txt" }));
    let changed = hands.does("show_changes", json!({}));
    assert!(changed.contains("mine.txt"), "{changed}");

    // Without a branch to compare with, the last commit is the other side.
    let hands = Hands::own(&lab.project(), &lab.copy, Some("nowhere"), true).unwrap();
    for of in ["branch", "mine"] {
        let changed = hands.does("show_changes", json!({ "of": of }));
        assert!(
            changed.starts_with("What is not committed has changed 3 files:\n"),
            "{changed}"
        );
    }
    // Another folder in its place is not the one that was given, and no other computer is named.
    std::fs::rename(&lab.copy, lab.top.join("away")).unwrap();
    let why = hands.refuses("read_file", json!({ "path": "a.txt" }));
    assert!(why.contains("The folder is not there any more"), "{why}");
}

#[test]
fn a_folder_without_a_commit_or_without_git_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    let project = |root: &Path| ProjectInfo {
        id: "p".into(),
        name: "new".into(),
        root: root.to_path_buf(),
        git: true,
        default_branch: None,
        worktrees: Vec::new(),
    };
    assert!(Hands::own(&project(&top), &top, None, false).is_err());
    run(&top, &["init", "-q", "-b", "main", "."]);
    let why = Hands::own(&project(&top), &top, None, false).err().unwrap().to_string();
    assert_eq!(why, "there is no commit in this folder yet");
}

#[test]
fn files_that_hold_keys_or_guide_agents_stay_closed() {
    let key = "-----BEGIN PRIVATE KEY-----\nfind me\n-----END PRIVATE KEY-----\n";
    let account = r#"{ "type": "service_account", "private_key": "find me" }"#;
    let lab = Lab::new(&[
        (".env", "find me\n"),
        ("certs/server.pem", "find me\n"),
        ("deploy", key),
        ("account.json", account),
        (".claude/settings.json", "{}\n"),
        ("a.txt", "one\n"),
    ]);
    let hands = lab.hands(true);
    let list = hands.does("list_files", json!({}));
    assert!(list.contains(".env (not shown: it often holds keys)\n"), "{list}");
    let found = hands.does("search_text", json!({ "text": "find me" }));
    assert!(found.starts_with("Nothing found, in 4 files."), "{found}");
    for path in [".env", ".ENV", "certs/server.pem", "deploy", "account.json"] {
        let why = hands.refuses("read_file", json!({ "path": path }));
        assert!(why.contains("Ask a person"), "{why}");
        hands.refuses("write_file", json!({ "path": path, "text": "x" }));
        hands.refuses("edit_file", json!({ "path": path, "old": "find me", "new": "x" }));
        hands.refuses("move_file", json!({ "from": path, "to": "b.txt" }));
    }
    for path in [
        ".env.local",
        "x/id_rsa",
        "a.\u{212a}ey",
        ".claude/hooks.json",
        ".Codex/config.toml",
        ".mcp.json",
        ".mcp.j\u{17f}on",
        "sub/.mcp.json",
    ] {
        hands.refuses("write_file", json!({ "path": path, "text": "x" }));
        hands.refuses("move_file", json!({ "from": "a.txt", "to": path }));
        assert!(!lab.copy.join(path).exists(), "{path}");
    }
    assert!(hands
        .refuses("delete_file", json!({ "path": ".claude/settings.json" }))
        .contains("only a person"));
    hands.does("read_file", json!({ "path": ".claude/settings.json" }));
    assert_eq!(run(&lab.copy, &["status", "--porcelain"]), "");
}

#[test]
fn a_hidden_value_is_not_found_out_by_guessing() {
    let conf = "a: 1\nSECRET=abc\nb: 2\nBEGIN BLOCK\nxyz\nEND BLOCK\nc: 3\n";
    let lab = Lab::new(&[("app.conf", conf), ("k.yaml", "token: abc\nd: 4\n")]);
    let hands = lab.hands(true);
    let read = hands.does("read_file", json!({ "path": "app.conf" }));
    assert!(read.starts_with("Some values in this file are not shown"), "{read}");
    assert!(read.contains("2\tSECRET=<value not shown>\n") && !read.contains("abc") && !read.contains("xyz"));
    // Right and wrong guesses get the same words.
    let said = |tool: &str, args: Value| hands.call(tool, &args, &mask).unwrap_or_else(|why| why);
    for (right, wrong) in [("SECRET=a", "SECRET=q"), ("xyz", "qqq"), ("token: a", "token: q")] {
        for regex in [false, true] {
            let search = |text: &str| said("search_text", json!({ "text": text, "regex": regex }));
            assert_eq!(search(right), search(wrong));
        }
        for path in ["app.conf", "k.yaml"] {
            let edit = |old: &str| said("edit_file", json!({ "path": path, "old": old, "new": "x" }));
            assert_eq!(edit(right), edit(wrong));
            assert!(edit(right).contains("is not in"));
        }
    }
    let found = hands.does("search_text", json!({ "text": "SECRET" }));
    assert!(found.contains("2: SECRET=<value not shown>"), "{found}");
    // The line itself, all of the file, and what makes the value a hidden one.
    let edit = |old: &str, new: &str| hands.refuses("edit_file", json!({ "path": "app.conf", "old": old, "new": new }));
    assert!(edit("a: 1\nSECRET=", "").contains("Line 2 of app.conf has a value that is not shown"));
    assert!(edit("BEGIN BLOCK\n", "").contains("would be seen then"));
    assert!(edit("BEGIN BLOCK", "BEGIN BLOCK\nEND BLOCK").contains("would be seen then"));
    let why = hands.refuses("write_file", json!({ "path": "app.conf", "text": "x" }));
    assert!(why.contains("would be lost"), "{why}");
    let why = hands.refuses("move_file", json!({ "from": "k.yaml", "to": "k.txt" }));
    assert!(why.contains("cannot get this name"), "{why}");
    assert_eq!(lab.text("app.conf"), conf);
    // Beside them work goes on.
    hands.does("move_file", json!({ "from": "k.yaml", "to": "conf/k.yaml" }));
    hands.does("edit_file", json!({ "path": "app.conf", "old": "b: 2", "new": "b: 5" }));
    assert_eq!(lab.text("app.conf"), conf.replace("b: 2", "b: 5"));
    let changes = hands.does("show_changes", json!({}));
    assert!(
        changes.contains("+b: 5\n") && changes.contains("conf/k.yaml (moved from k.yaml)"),
        "{changes}"
    );
    assert!(!changes.contains("abc") && !changes.contains("xyz"), "{changes}");
}

#[test]
fn a_file_is_read_in_parts() {
    let long: String = (1..=5_000).map(|n| format!("line {n}\n")).collect();
    let lab = Lab::with(|repo| {
        put(&repo.join("long.txt"), &long);
        put(&repo.join("wide.txt"), format!("{}\nend", "x".repeat(300_000)));
        put(&repo.join("many.txt"), format!("{}\n", "y".repeat(1_500)).repeat(1_000));
        put(&repo.join("empty.txt"), "");
        put(&repo.join("latin.txt"), b"caf\xe9\n");
        put(&repo.join("image.png"), b"\x89PNG\0\0");
        put(&repo.join("windows.txt"), "\u{feff}one\r\ntwo\r\n");
        put(&repo.join("メモ/日本語 の.txt"), "こんにちは\n");
        std::fs::File::create(repo.join("huge.bin"))
            .unwrap()
            .set_len(30 << 20)
            .unwrap();
        put(&repo.join("huge.txt"), "a line of text\n".repeat(2 << 20));
    });
    let hands = lab.hands(true);
    let read = |args: Value| hands.does("read_file", args);
    let first = read(json!({ "path": "long.txt" }));
    assert!(
        first.starts_with("long.txt, lines 1 to 400 of 5,000:\n1\tline 1\n"),
        "{first}"
    );
    assert!(first.ends_with("400\tline 400\nThere is more: go on with `from` 401.\n"));
    let last = read(json!({ "path": "./long.txt", "from": 4_999, "lines": 10 }));
    assert_eq!(
        last,
        "long.txt, lines 4,999 to 5,000 of 5,000:\n4999\tline 4999\n5000\tline 5000\n"
    );
    assert!(read(json!({ "path": "long.txt", "lines": 9_999 })).contains("lines 1 to 2,000 of"));
    let why = hands.refuses("read_file", json!({ "path": "long.txt", "from": 5_001 }));
    assert_eq!(why, "long.txt has only 5,000 lines. Read it from an earlier line.");
    let wide = read(json!({ "path": "wide.txt" }));
    assert!(
        wide.len() < 3_000 && wide.contains("x…\n2\tend\nLines with more than 2,000"),
        "{wide}"
    );
    assert!(wide.ends_with("The last line has no line break behind it.\n"));
    let many = read(json!({ "path": "many.txt", "lines": 1_000 }));
    assert!(many.len() < 38_000 && many.ends_with("There is more: go on with `from` 24.\n"));
    assert_eq!(read(json!({ "path": "empty.txt" })), "empty.txt is empty.");
    let latin = read(json!({ "path": "latin.txt" }));
    assert!(latin.starts_with("This file is not UTF-8.") && latin.contains("caf�"));
    assert!(hands
        .refuses("read_file", json!({ "path": "image.png" }))
        .contains("not a text file"));
    for huge in ["huge.bin", "huge.txt"] {
        assert!(hands
            .refuses("read_file", json!({ "path": huge }))
            .contains("larger than 4 MB"));
        assert!(hands
            .refuses("edit_file", json!({ "path": huge, "old": "a line", "new": "x" }))
            .contains("larger than"));
        hands.does("move_file", json!({ "from": huge, "to": format!("old/{huge}") }));
    }
    assert!(read(json!({ "path": "windows.txt" })).contains("\n1\tone\n2\ttwo\n"));
    let names = hands.does("list_files", json!({ "match": "日本" }));
    assert_eq!(names, "1 file:\nメモ/日本語 の.txt\n");
    assert!(read(json!({ "path": "メモ/日本語 の.txt" })).contains("1\tこんにちは"));
    // A name with an accent can be written in two ways. It is one file.
    hands.does("write_file", json!({ "path": "caf\u{e9}.md", "text": "x\n" }));
    read(json!({ "path": "cafe\u{301}.md" }));
    hands.does("write_file", json!({ "path": "cafe\u{301}.md", "text": "y\n" }));
    hands.does("write_file", json!({ "path": "\u{e9}/a.txt", "text": "x\n" }));
    hands.does("write_file", json!({ "path": "e\u{301}/b.txt", "text": "x\n" }));
    assert_eq!(hands.made().last().unwrap(), "\u{e9}/b.txt");
    assert!(hands
        .does("list_files", json!({ "match": "*.md" }))
        .starts_with("1 file:"));
    let why = hands.refuses("read_file", json!({ "path": "Long.txt" }));
    assert_eq!(why, "There is no Long.txt here, but long.txt. Capitals count.");
    let why = hands.refuses("read_file", json!({ "path": "src/long.txt" }));
    assert_eq!(why, "There is no file src/long.txt. There is long.txt.");
    assert!(hands
        .refuses("read_file", json!({ "path": "メモ" }))
        .contains("is a folder"));
}

#[test]
fn a_search_finds_lines() {
    let wide = format!("{}needle{}\n", "a".repeat(5_000), "b".repeat(5_000));
    let lab = Lab::with(|repo| {
        put(&repo.join("src/a.ts"), "const x = 12;\nfoo(bar)\nFOO\n\tend\n");
        put(&repo.join("src/b.py"), "foo.bar\r\nx = 7\r\n");
        put(&repo.join("wide.js"), &wide);
        put(&repo.join("bin"), b"foo\0foo");
        put(&repo.join("many.txt"), "again\n".repeat(700));
        put(&repo.join("-O"), "option\n");
        put(&repo.join(":(top)"), "magic\n");
    });
    let hands = lab.hands(true);
    let find = |args: Value| hands.does("search_text", args);
    assert_eq!(
        find(json!({ "text": "foo" })),
        "2 lines in 2 files:\nsrc/a.ts\n  2: foo(bar)\nsrc/b.py\n  1: foo.bar\n"
    );
    assert!(find(json!({ "text": "foo", "ignore_case": true })).starts_with("3 lines"));
    assert!(find(json!({ "text": "foo.bar" })).starts_with("1 line in 1 file"));
    assert!(find(json!({ "text": "foo.bar", "regex": true })).starts_with("2 lines"));
    for pattern in [r"= \d+;?$", r"\bx\b\s", r"(?m)\Ax|const", r"^(const|x) x?"] {
        let found = find(json!({ "text": pattern, "regex": true }));
        assert!(found.starts_with("2 lines in 2 files"), "{pattern}: {found}");
    }
    assert!(find(json!({ "text": "foo", "match": "*.ts" })).starts_with("1 line in 1 file"));
    assert!(find(json!({ "text": "foo", "folder": "src", "match": "*.{ts,py}" })).starts_with("2 lines"));
    assert!(find(json!({ "text": "foo", "folder": "src/b.py" })).starts_with("1 line in 1 file in src/b.py"));
    let long = find(json!({ "text": "needle" }));
    assert!(
        long.contains("needle") && long.contains("1: …a") && long.len() < 500,
        "{long}"
    );
    let many = find(json!({ "text": "again" }));
    assert!(many.starts_with("The first 100 lines in 1 file:") && many.contains("There are more."));
    assert!(find(json!({ "text": "again", "limit": 9_999 })).starts_with("The first 500 lines"));
    // A name that git would read as an option or a pattern is a name.
    for (name, text) in [("-O", "option"), (":(top)", "magic")] {
        assert!(find(json!({ "text": text, "folder": name })).starts_with("1 line"));
        hands.does("read_file", json!({ "path": name }));
        hands.does("edit_file", json!({ "path": name, "old": text, "new": "x" }));
        assert!(hands
            .does("show_changes", json!({ "path": name }))
            .contains(&format!("-{text}\n+x\n")));
    }
    hands.does("write_file", json!({ "path": "--exec=x", "text": "x" }));
    hands.does("write_file", json!({ "path": ":(glob)*", "text": "x" }));

    assert!(find(json!({ "text": "a|b" })).contains("For a pattern set `regex`"));
    for bad in ["(a", "[", "*", r"(a)\1", "a(?=b)", "((a{200}){200}){200}"] {
        let why = hands.refuses("search_text", json!({ "text": bad, "regex": true }));
        assert!(why.contains("pattern"), "{why}");
    }
    assert!(hands
        .refuses("search_text", json!({ "text": "a\nb" }))
        .contains("one line at a time"));
    hands.refuses("search_text", json!({ "text": "" }));
    hands.refuses("search_text", json!({ "text": "x".repeat(501) }));
    for bad in ["[a", "{a,b", "[]"] {
        assert!(hands
            .refuses("list_files", json!({ "match": bad }))
            .contains("in `match`"));
    }
    // In a very long line, also where it is cut into parts.
    for at in [10, 65_530, 65_536, 127_000, 1_999_990] {
        let line = format!("{}日本x-needle{}\n", "z".repeat(at), "z".repeat(2_000_000 - at));
        put(&lab.copy.join("wide.js"), format!("first\n{line}"));
        for args in [
            json!({ "text": "x-needle" }),
            json!({ "text": "x-n[a-e]{3}le", "regex": true }),
            json!({ "text": "(?:x)-needle", "regex": true }),
        ] {
            let found = find(args);
            assert!(
                found.contains("wide.js\n  2: ") && found.contains("日本x-needle"),
                "{at}: {found}"
            );
        }
    }
    // These take for ever where a pattern is tried in every way.
    let began = std::time::Instant::now();
    find(json!({ "text": "(((a*)*)*)*c", "regex": true }));
    hands.does("list_files", json!({ "match": "*a*a*a*a*a*a*a*a*a*a*b" }));
    assert!(began.elapsed().as_secs() < 10);
}

#[test]
fn patterns_for_names() {
    let has = |pattern: &str, path: &str, below: &str| paths::Names::like(pattern).unwrap().has(path, below);
    for (pattern, path, below) in [
        ("*.ts", "a/b/c.ts", ""),
        ("*.TS", "c.ts", ""),
        ("a/*.ts", "a/c.ts", ""),
        ("a/**/*.ts", "a/c.ts", ""),
        ("a/**/*.ts", "a/b/d/c.ts", ""),
        ("**/c.ts", "c.ts", ""),
        ("./b/*.ts", "a/b/c.ts", "a"),
        ("b/", "a/b/c.ts", ""),
        ("[a-c].t?", "x/b.ts", ""),
        ("[!a].ts", "b.ts", ""),
        ("*.{ts,tsx}", "b.tsx", ""),
        ("a/**", "a/b/c", ""),
        ("[id].ts", "i.ts", ""),
    ] {
        assert!(has(pattern, path, below), "{pattern} {path}");
    }
    for (pattern, path) in [
        ("*.ts", "a.tsx"),
        ("a/*.ts", "a/b/c.ts"),
        ("*.ts", "ts/a"),
        ("a+.ts", "aa.ts"),
        ("[!a].ts", "a.ts"),
        ("b/*.ts", "a/b/c.ts"),
    ] {
        assert!(!has(pattern, path, ""), "{pattern} {path}");
    }
}

#[test]
fn an_edit_changes_exactly_one_place() {
    let lab = Lab::with(|repo| {
        put(&repo.join("a.txt"), "one\n  two\nthree\n  two\nend");
        put(&repo.join("windows.txt"), "one\r\ntwo\r\nthree\r\n");
        put(&repo.join("mixed.txt"), "one\ntwo\r\nthree\n");
        put(&repo.join("latin.txt"), b"caf\xe9 one\n");
        put(&repo.join("run.sh"), "echo one\n");
        put(&repo.join("aaa.txt"), "aaa");
        std::fs::set_permissions(repo.join("run.sh"), PermissionsExt::from_mode(0o755)).unwrap();
    });
    let hands = lab.hands(true);
    let edit =
        |path: &str, old: &str, new: &str| hands.does("edit_file", json!({ "path": path, "old": old, "new": new }));
    let no =
        |path: &str, old: &str, new: &str| hands.refuses("edit_file", json!({ "path": path, "old": old, "new": new }));
    assert_eq!(
        edit("a.txt", "three", "3\n3b"),
        "Changed a.txt from line 3 on. It has 6 lines now, and the lines below moved by +1."
    );
    assert_eq!(lab.text("a.txt"), "one\n  two\n3\n3b\n  two\nend");
    let why = no("a.txt", "two", "x");
    assert!(why.starts_with("`old` is in a.txt 2 times, on lines 2 and 5."), "{why}");
    assert!(no("aaa.txt", "aa", "b").contains("2 times"));
    assert!(no("a.txt", "nothing", "x").contains("Read the file again"));
    assert!(no("a.txt", "one\ntwo", "x").contains("from line 1 on only the blanks"));
    assert!(no("a.txt", "one\nother", "x").contains("Its first line is there, on line 1"));
    assert!(no("a.txt", "3\tthree", "x").contains("Leave out the numbers"));
    assert!(no("a.txt", "end\n", "x").contains("is not in a.txt"));
    no("a.txt", "", "x");
    no("a.txt", "one", "one");
    no("a.txt", "one", "a\0b");
    assert!(no("none.txt", "one", "x").contains("There is no file"));
    assert!(no("latin.txt", "one", "x").contains("not UTF-8"));
    let said = hands.does(
        "edit_file",
        json!({ "path": "a.txt", "old": "two", "new": "2", "all": true }),
    );
    assert_eq!(said, "Changed a.txt in 2 places, on lines 2 and 5. It has 6 lines now.");
    assert_eq!(lab.text("a.txt"), "one\n  2\n3\n3b\n  2\nend");

    edit("windows.txt", "one\ntwo\n", "1\n2\n2b\n");
    edit("windows.txt", "three", "3\n4");
    edit("windows.txt", "\n2\n", "\r\n2!\r\n");
    assert_eq!(lab.text("windows.txt"), "1\r\n2!\r\n2b\r\n3\r\n4\r\n");
    edit("mixed.txt", "three\n", "3\n4\n");
    edit("mixed.txt", "two\n", "2\nb\n");
    assert_eq!(lab.text("mixed.txt"), "one\n2\r\nb\r\n3\n4\n");
    edit("run.sh", "one", "two");
    let mode = |path: &str| lab.copy.join(path).metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode("run.sh"), 0o755);
    hands.does("write_file", json!({ "path": "new.txt", "text": "" }));
    assert_eq!(mode("new.txt") & 0o111, 0);
    let big = "x".repeat(1 << 20);
    assert!(no("a.txt", "one", &format!("{big}x")).contains("larger than 1 MB"));
    assert!(hands
        .refuses("write_file", json!({ "path": "big.txt", "text": format!("{big}x") }))
        .contains("larger than 1 MB"));
    hands.does("write_file", json!({ "path": "big.txt", "text": big }));
    let grow = json!({ "path": "big.txt", "old": "x", "new": "yy", "all": true });
    assert!(hands.refuses("edit_file", grow).contains("larger than 1 MB"));
    // Nothing of the way it was written is left.
    let names = std::fs::read_dir(&lab.copy).unwrap();
    assert!(names
        .flatten()
        .all(|one| !one.file_name().to_string_lossy().contains(".part")));
}

#[test]
fn a_whole_file_is_replaced_only_by_one_who_has_read_it() {
    let long: String = (1..=900).map(|n| format!("line {n}\n")).collect();
    let lab = Lab::new(&[
        ("a.txt", "one\n"),
        ("long.txt", &long),
        ("windows.txt", "\u{feff}1\r\n2\r\n"),
    ]);
    let hands = lab.hands(true);
    let write = |path: &str, text: &str| hands.does("write_file", json!({ "path": path, "text": text }));
    let no = |path: &str| hands.refuses("write_file", json!({ "path": path, "text": "x\n" }));
    let read = |path: &str, from: usize| hands.does("read_file", json!({ "path": path, "from": from }));
    assert!(no("a.txt").contains("There is a file a.txt already"));
    read("a.txt", 1);
    assert_eq!(write("a.txt", "two\n"), "Replaced a.txt. It has 1 line now.");
    write("a.txt", "three\n");
    std::fs::write(lab.copy.join("a.txt"), "by somebody else\n").unwrap();
    assert!(no("a.txt").contains("has changed since you read it"));
    assert_eq!(lab.text("a.txt"), "by somebody else\n");
    read("a.txt", 1);
    assert!(write("a.txt", "by somebody else\n").contains("has this text already"));

    read("long.txt", 1);
    assert!(no("long.txt").contains("`from` 401"));
    read("long.txt", 801);
    assert!(no("long.txt").contains("`from` 401"));
    read("long.txt", 401);
    write("long.txt", "short\n");
    // After a change of its own to a file that it knows, it knows it still. Else not.
    hands.does("edit_file", json!({ "path": "long.txt", "old": "short", "new": "s" }));
    write("long.txt", "x\n");
    let other = lab.hands(true);
    other.does("edit_file", json!({ "path": "long.txt", "old": "x", "new": "y" }));
    other.refuses("write_file", json!({ "path": "long.txt", "text": "z" }));

    read("windows.txt", 1);
    write("windows.txt", "1\n3\n");
    assert_eq!(lab.text("windows.txt"), "\u{feff}1\r\n3\r\n");
    let why = hands.refuses("write_file", json!({ "path": "A.txt", "text": "x" }));
    assert!(why.starts_with("a.txt and A.txt are the same file"), "{why}");
    let numbers = hands.numbers();
    assert_eq!(numbers.files, 3);
    assert_eq!(numbers.bytes_written, (4 + 6 + 6 + 2 + 2 + 9) as u64);
}

#[test]
fn files_are_moved_and_deleted() {
    let lab = Lab::new(&[
        ("src/a.txt", "one\ntwo\nthree\nfour\n"),
        ("src/deep/b.txt", "b\n"),
        ("c.txt", "c\n"),
        ("Dir/d.txt", "d\n"),
    ]);
    let hands = lab.hands(true);
    let mv = |from: &str, to: &str| hands.does("move_file", json!({ "from": from, "to": to }));
    let no = |from: &str, to: &str| hands.refuses("move_file", json!({ "from": from, "to": to }));
    assert_eq!(
        mv("src/a.txt", "new/place/a.txt"),
        "Moved src/a.txt to new/place/a.txt."
    );
    mv("new/place/a.txt", "a.txt");
    assert!(!lab.copy.join("new").exists(), "an empty folder does not stay");
    assert!(no("a.txt", "c.txt").contains("There is a file c.txt already"));
    assert!(no("a.txt", "Dir").contains("is a folder"));
    assert!(no("a.txt", "dir/a.txt").contains("is written Dir here"));
    assert!(no("a.txt", "a.txt").contains("the same"));
    assert!(no("src/a.txt", "x.txt").contains("no file src/a.txt here any more"));
    no("a.txt", "c.txt/x");
    assert!(no("c.txt", "C.txt").starts_with("c.txt and C.txt are the same file on many computers."));
    mv("c.txt", "e.txt");
    assert!(no("a.txt", "C.txt").starts_with("c.txt and C.txt are the same file"));
    let names = hands.does("list_files", json!({}));
    assert_eq!(names, "4 files:\nDir/d.txt\na.txt\ne.txt\nsrc/deep/b.txt\n");
    let list = hands.does("show_changes", json!({ "of": "mine" }));
    assert!(list.contains("a.txt (moved from src/a.txt) +0 -0\n"), "{list}");
    assert_eq!(
        hands.does("delete_file", json!({ "path": "src/deep/b.txt" })),
        "Deleted src/deep/b.txt."
    );
    assert!(!lab.copy.join("src").exists());
    assert!(hands
        .refuses("delete_file", json!({ "path": "src/deep/b.txt" }))
        .contains("any more"));
    assert!(hands
        .refuses("delete_file", json!({ "path": "Dir" }))
        .contains("is a folder"));
    hands.does("write_file", json!({ "path": "src/deep/b.txt", "text": "again\n" }));
    assert_eq!(hands.numbers().files, 3);
    assert_eq!(hands.made(), ["a.txt", "e.txt"]);
}

#[test]
fn changes_are_those_of_the_branch_or_of_this_turn() {
    let lab = Lab::new(&[
        ("a.txt", "one\n"),
        ("b.txt", "b\n"),
        (".env", "x\n"),
        ("gone.txt", "gone\n"),
    ]);
    // An earlier turn, which is committed.
    put(&lab.copy.join("b.txt"), "b2\n");
    put(&lab.copy.join(".env"), "PRIVATE\n");
    run(&lab.copy, &["commit", "-q", "-a", "-m", "Earlier"]);
    let began = run(&lab.copy, &["rev-parse", "HEAD"]);
    let hands = Hands::new(&lab.project(), &lab.copy, Some(&lab.start), &began, true).unwrap();
    assert_eq!(
        hands.does("show_changes", json!({ "of": "mine" })),
        "This turn has changed nothing."
    );
    hands.does("edit_file", json!({ "path": "a.txt", "old": "one", "new": "two" }));
    hands.does("write_file", json!({ "path": "new/c.txt", "text": "c\n" }));
    hands.does("delete_file", json!({ "path": "gone.txt" }));
    put(&lab.copy.join("notes.txt"), "PRIVATE\n");
    let mine = hands.does("show_changes", json!({ "of": "mine" }));
    let expected =
        "This turn has changed 3 files:\na.txt (changed) +1 -1\ngone.txt (deleted) +0 -1\nnew/c.txt (new) +1 \
                    -0\n\na.txt (changed)\n@@ -1 +1 @@\n-one\n+two\n\ngone.txt (deleted)\n@@ -1 +0,0 @@\n-gone\n\n\
                    new/c.txt (new)\n@@ -0,0 +1 @@\n+c\n";
    assert_eq!(mine, expected);
    let branch = hands.does("show_changes", json!({}));
    assert!(
        branch.starts_with("The branch has changed 5 files:\n.env (changed)\n"),
        "{branch}"
    );
    assert!(branch.contains("+b2\n") && !branch.contains("PRIVATE"), "{branch}");
    assert!(branch.contains("Its lines are not shown: a file with this name often holds"));
    let one = hands.does("show_changes", json!({ "path": "b.txt" }));
    assert_eq!(one, "b.txt (changed)\n@@ -1 +1 @@\n-b\n+b2\n");
    assert!(hands
        .refuses("show_changes", json!({ "of": "mine", "path": "b.txt" }))
        .contains("This turn has not changed b.txt"));
    hands.refuses("show_changes", json!({ "of": "yours" }));
    // The index of the copy is as it was, and nothing new is in the repository.
    assert_eq!(run(&lab.copy, &["diff", "--cached", "--name-only"]), "");
    // Without a branch there is only what the turn did.
    let hands = Hands::new(&lab.project(), &lab.copy, None, &began, true).unwrap();
    assert!(hands.does("show_changes", json!({})).starts_with("This turn"));
    // And one that only reads did nothing.
    let hands = Hands::new(&lab.project(), &lab.copy, None, &began, false).unwrap();
    assert!(hands.refuses("show_changes", json!({})).contains("no branch here"));
    assert!(hands
        .refuses("show_changes", json!({ "of": "branch" }))
        .contains("no branch here"));
}

/// Both programs hand on an answer of at most so many bytes, and one of them counts it as JSON.
#[test]
fn no_answer_is_longer_than_the_programs_hand_on() {
    const HANDED_ON: usize = 39_000;
    let lab = Lab::new(&[("a.txt", "one\n")]);
    let hands = lab.hands(true);
    let quotes: String = (0..3_000)
        .map(|n| format!("\t\"{n}\": \"\\\\ a \\\"text\\\"\",\n"))
        .collect();
    hands.does("write_file", json!({ "path": "long.json", "text": quotes }));
    let folder = "a-folder-with-a-long-name/".repeat(5);
    for n in 0..400 {
        put(&lab.copy.join(format!("{folder}{n}.txt")), "x\n");
    }
    run(&lab.copy, &["add", "-A"]);
    let asks = [
        ("read_file", json!({ "path": "long.json", "lines": 2000 })),
        ("search_text", json!({ "text": "text", "limit": 500 })),
        ("list_files", json!({ "match": "*.txt", "limit": 1000 })),
        ("show_changes", json!({ "path": "long.json" })),
        ("show_changes", json!({})),
    ];
    for (tool, args) in asks {
        let answer = hands.does(tool, args.clone());
        let size = serde_json::to_string(&answer).unwrap().len();
        assert!(size < HANDED_ON && size > 20_000, "{tool} {args}: {size}");
    }
    // It says how to go on, and a larger `limit` only where that gives more.
    let read = hands.does("read_file", json!({ "path": "long.json", "lines": 2000 }));
    let (_, from) = read.rsplit_once("There is more: go on with `from` ").unwrap();
    let from: usize = from.trim_end_matches(".\n").parse().unwrap();
    assert!(read.contains(&format!("\n{}\t", from - 1)) && !read.contains(&format!("\n{from}\t")));
    let cut = |limit: usize| hands.does("search_text", json!({ "text": "text", "limit": limit }));
    assert!(cut(10).ends_with("for a longer text, or a larger `limit` (500 at most).\n"));
    assert!(cut(500).ends_with("for a longer text.\n"));
}

#[test]
fn the_note_of_git_lfs_is_not_taken_for_the_file() {
    let note = "version https://git-lfs.github.com/spec/v1\noid sha256:4d7a214614ab2935\nsize 12345\n";
    let lab = Lab::new(&[("logo.psd", note), ("a.txt", "one\n")]);
    let hands = lab.hands(false);
    let said = hands.does("read_file", json!({ "path": "logo.psd" }));
    assert!(
        said.starts_with("This file is kept with git-lfs. What lies here is only the short note"),
        "{said}"
    );
    assert!(said.contains("size 12345"));
    assert!(!hands.does("read_file", json!({ "path": "a.txt" })).contains("git-lfs"));
}

#[test]
fn a_model_with_little_room_gets_whole_lines_and_has_not_read_the_rest() {
    let long: String = (1..=300).map(|n| format!("a line with the number {n}\n")).collect();
    let lab = Lab::new(&[("a.txt", &long)]);
    let hands = lab.hands(true);
    hands.narrow(2_000);
    let first = hands.does("read_file", json!({ "path": "a.txt" }));
    assert!(first.len() < 2_200, "{}", first.len());
    let next = first.rsplit("go on with `from` ").next().unwrap();
    let next: usize = next.trim_end_matches(".\n").parse().unwrap();
    assert!(first.contains(&format!("number {}\n", next - 1)) && !first.contains(&format!("number {next}\n")));
    // It asked for 400 lines and has the first ones: the file is not replaced on that.
    let whole = json!({ "path": "a.txt", "text": "all of it\n" });
    hands.refuses("write_file", whole.clone());
    let mut from = next;
    while from <= 300 {
        let more = hands.does("read_file", json!({ "path": "a.txt", "from": from }));
        from += more.lines().filter(|line| line.contains('\t')).count();
    }
    hands.does("write_file", whole);
    for (tool, args) in [
        ("search_text", json!({ "text": "line" })),
        ("show_changes", json!({ "path": "a.txt" })),
    ] {
        let said = hands.does(tool, args);
        assert!(said.len() < 2_600, "{tool}: {}", said.len());
    }
}

#[test]
fn many_changed_lines_are_cut() {
    let lab = Lab::new(&[("a.txt", "one\n")]);
    let hands = lab.hands(true);
    let long: String = (0..9_000).map(|n| format!("a line with the number {n}\n")).collect();
    for name in ["b.txt", "c.txt"] {
        hands.does("write_file", json!({ "path": name, "text": long }));
    }
    let all = hands.does("show_changes", json!({}));
    assert!(all.len() < 3_000, "{}", all.len());
    assert!(all.ends_with(
        "The lines of the last 2 files have no room here. Call show_changes with `path` for each of them.\n"
    ));
    let one = hands.does("show_changes", json!({ "path": "b.txt" }));
    assert!(one.len() > 20_000 && one.len() < 40_000, "{}", one.len());
    assert!(one.ends_with("Read the file with read_file.\n"));
}

#[test]
fn a_repository_starts_no_program() {
    let lab = Lab::new(&[(".gitattributes", "*.txt filter=evil diff=evil\n"), ("a.txt", "one\n")]);
    let mark = lab.top.join("ran");
    let program = lab.top.join("program");
    let write = "printf '#!/bin/sh\\necho x >> \"%s\"\\ncat\\n' \"$1\" > \"$2\" && chmod +x \"$2\"";
    let made = Command::new("sh")
        .args(["-c", write, "sh"])
        .arg(&mark)
        .arg(&program)
        .status();
    assert!(made.unwrap().success());
    let program = program.to_str().unwrap();
    for name in [
        "filter.evil.clean",
        "filter.evil.smudge",
        "filter.evil.process",
        "diff.evil.textconv",
        "diff.evil.command",
        "core.fsmonitor",
        "diff.external",
        "core.pager",
    ] {
        run(&lab.repo, &["config", name, program]);
    }
    let hands = lab.hands(true);
    hands.does("list_files", json!({}));
    hands.does("search_text", json!({ "text": "one" }));
    // Of the same size and in the same moment: git has to read it to see that it changed.
    hands.does("edit_file", json!({ "path": "a.txt", "old": "one", "new": "two" }));
    hands.does("write_file", json!({ "path": "b.txt", "text": "b\n" }));
    assert!(hands.does("show_changes", json!({})).contains("-one\n+two\n"));
    assert!(!mark.exists(), "{}", std::fs::read_to_string(&mark).unwrap());
}

#[test]
fn a_conflict_can_be_settled() {
    let lab = Lab::new(&[("a.txt", "one\n"), ("b.txt", "b\n")]);
    put(&lab.repo.join("a.txt"), "theirs\n");
    run(&lab.repo, &["commit", "-q", "-a", "-m", "Theirs"]);
    put(&lab.copy.join("a.txt"), "ours\n");
    run(&lab.copy, &["commit", "-q", "-a", "-m", "Ours"]);
    let merge = Command::new("git")
        .arg("-C")
        .arg(&lab.copy)
        .args(["merge", "-q", "main"])
        .output();
    assert!(!merge.unwrap().status.success());
    let hands = lab.hands(true);
    assert_eq!(hands.does("list_files", json!({})), "2 files:\na.txt\nb.txt\n");
    assert!(hands
        .does("read_file", json!({ "path": "a.txt" }))
        .contains("<<<<<<< HEAD"));
    assert!(hands.does("show_changes", json!({})).contains("+=======\n"));
    hands.does("write_file", json!({ "path": "a.txt", "text": "both\n" }));
    assert!(hands.does("show_changes", json!({})).contains("-one\n+both\n"));
}

#[test]
fn a_folder_with_twenty_thousand_files() {
    let lab = Lab::with(|repo| {
        for n in 0..20_000 {
            let folder = repo.join(format!("part{}/sub{}", n % 10, n % 200));
            if n < 200 {
                std::fs::create_dir_all(&folder).unwrap();
            }
            std::fs::write(folder.join(format!("file{n}.txt")), format!("text {n}\n")).unwrap();
        }
        put(&repo.join("top.txt"), "top\n");
    });
    let hands = lab.hands(true);
    let began = std::time::Instant::now();
    let list = hands.does("list_files", json!({}));
    assert!(list.starts_with("20,001 files, too many for one list."), "{list}");
    assert!(list.contains("\npart0/ (2,000 files)\n") && list.ends_with("part9/ (2,000 files)\ntop.txt\n"));
    let part = hands.does("list_files", json!({ "folder": "part3/" }));
    assert!(part.contains("\npart3/sub13/ (100 files)\n"), "{part}");
    let sub = hands.does("list_files", json!({ "folder": "part3/sub13", "limit": 100 }));
    assert_eq!(sub.lines().count(), 101);
    let like = hands.does("list_files", json!({ "match": "file1*.txt" }));
    assert!(
        like.starts_with("11,111 files:\n") && like.contains("The list is cut: 10,911 more"),
        "{like}"
    );
    let found = hands.does("search_text", json!({ "text": "text 19999" }));
    assert_eq!(
        found,
        "1 line in 1 file:\npart9/sub199/file19999.txt\n  1: text 19999\n"
    );
    hands.does("write_file", json!({ "path": "part0/new.txt", "text": "x\n" }));
    assert!(hands
        .does("show_changes", json!({}))
        .starts_with("The branch has changed 1 file:"));
    assert!(began.elapsed().as_secs() < 60, "{:?}", began.elapsed());
}

#[test]
fn fifty_calls_at_once_lose_nothing() {
    let slots: String = (0..50).map(|n| format!("slot {n:02}: empty\n")).collect();
    let lab = Lab::new(&[("slots.txt", &slots), ("other.txt", "x\n")]);
    let hands = lab.hands(true);
    std::thread::scope(|scope| {
        for n in 0..50 {
            let hands = &hands;
            scope.spawn(move || {
                let old = format!("slot {n:02}: empty");
                hands.does(
                    "edit_file",
                    json!({ "path": "slots.txt", "old": old, "new": format!("slot {n:02}: full\nmore") }),
                );
                hands.does("write_file", json!({ "path": format!("new/{n}.txt"), "text": "x\n" }));
                hands.does("read_file", json!({ "path": "slots.txt" }));
                match n % 5 {
                    0 => _ = hands.does("search_text", json!({ "text": "full" })),
                    1 => _ = hands.does("show_changes", json!({})),
                    2 => _ = hands.does("list_files", json!({})),
                    3 => _ = hands.does("delete_file", json!({ "path": format!("new/{n}.txt") })),
                    _ => {
                        let to = format!("moved/{n}.txt");
                        hands.does("move_file", json!({ "from": format!("new/{n}.txt"), "to": to }));
                    }
                }
            });
        }
    });
    let text = lab.text("slots.txt");
    assert_eq!(text.matches(": full\nmore\n").count(), 50, "{text}");
    assert_eq!(hands.made().len(), 40);
    let numbers = hands.numbers();
    assert_eq!((numbers.calls, numbers.files), (200, 51));
    // Of two that make the same file one is told.
    let made = std::thread::scope(|scope| {
        let write = |n: usize| {
            let args = json!({ "path": "same.txt", "text": n.to_string() });
            let hands = &hands;
            scope.spawn(move || hands.call("write_file", &args, &mask).is_ok())
        };
        let all: Vec<_> = (0..8).map(write).collect();
        all.into_iter().map(|one| one.join().unwrap()).filter(|is| *is).count()
    });
    assert!(made >= 1);
}

#[test]
fn a_folder_is_only_taken_when_argus_made_it() {
    let lab = Lab::new(&[("a.txt", "one\n")]);
    let made = |folder: &Path, start: Option<&str>, began: &str| {
        Hands::new(&lab.project(), folder, start, began, true).map_err(|e| e.to_string())
    };
    assert!(made(&lab.repo, None, &lab.start).is_err(), "there a person works");
    assert!(made(&lab.top, None, &lab.start).is_err());
    assert!(made(&lab.copy, Some("--output=x"), &lab.start).is_err());
    assert!(made(&lab.copy, None, "main").is_err());
    // What a turn left that ended while it wrote is gone. A name that only looks like it stays.
    let left = [
        ".argus-0123456789abcdef.part",
        "a/.argus-0123456789abcdef.part",
        ".argus-x.part",
    ];
    left.iter().for_each(|one| put(&lab.copy.join(one), "half"));
    let hands = made(&lab.copy, None, &lab.start).ok().unwrap();
    assert_eq!(left.map(|one| lab.copy.join(one).exists()), [false, false, true]);
    // Another folder in its place is not the one that was given.
    std::fs::rename(&lab.copy, lab.top.join("away")).unwrap();
    put(&lab.copy.join("a.txt"), "PRIVATE\n");
    assert!(hands
        .refuses("read_file", json!({ "path": "a.txt" }))
        .contains("is not there any more"));
}

#[test]
fn every_text_goes_through_the_mask() {
    let lab = Lab::new(&[("a.txt", "uno\n")]);
    let hands = lab.hands(true);
    let asked = Cell::new(0);
    let hide = |path: &str, text: &str| {
        assert_eq!(path, "a.txt");
        asked.set(asked.get() + 1);
        text.replace("uno", "***").replace("dos", "***")
    };
    for (tool, args) in [
        ("read_file", json!({ "path": "a.txt" })),
        ("search_text", json!({ "text": "*" })),
        ("search_text", json!({ "text": "o" })),
    ] {
        let said = hands.call(tool, &args, &hide).unwrap();
        assert!(!said.contains("uno"), "{said}");
    }
    assert!(asked.get() >= 2);
    put(&lab.copy.join("a.txt"), "dos\n");
    let said = hands.call("show_changes", &json!({}), &hide).unwrap();
    assert!(!said.contains("uno") && !said.contains("dos"), "{said}");
}
