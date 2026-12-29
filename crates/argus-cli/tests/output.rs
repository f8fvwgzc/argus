//! A command whose output nobody reads to its end (`argus ask ... | head -1`), and what a command
//! says beside its answer.
#![cfg(unix)]

use argus_core::AppRecord;
use argus_store::{GraphStore, Store};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

const SIGPIPE: i32 = 13;

/// Held while a command starts and while a pipe is made. macOS makes a pipe first and marks
/// it as not to be inherited after that, so a command that another test starts in between
/// would keep the reading end open, and the writer would find a reader.
static STARTING: Mutex<()> = Mutex::new(());

fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

const CODE: &str = "def save():\n    return 1\n\n\ndef keep():\n    return save()\n";

const BEHIND: &str = "argus: the graph does not hold the files as they are now, so this can be out of date. \
                      Run `argus index` to bring it up to date.";

fn argus(repo: &Path, args: &[&str], out: Stdio) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_argus"));
    command
        .args(args)
        .current_dir(repo)
        .env("HOME", repo.parent().unwrap())
        .env_remove("CODEX_HOME")
        // A port nothing listens on: no daemon of this computer is asked.
        .env("ARGUS_DAEMON", "http://127.0.0.1:9")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(Stdio::piped());
    let child = {
        let _one = starting();
        command.spawn().unwrap()
    };
    // The end for writing goes with the command, or this program would hold it open.
    drop(command);
    child.wait_with_output().unwrap()
}

/// The answer, and what `argus` says beside it.
fn answer(repo: &Path, args: &[&str]) -> (String, Vec<String>) {
    let out = argus(repo, args, Stdio::piped());
    let said = String::from_utf8(out.stderr).unwrap();
    let said = said.lines().filter(|l| l.starts_with("argus: ")).map(str::to_string);
    (String::from_utf8(out.stdout).unwrap(), said.collect())
}

#[test]
fn a_command_ends_without_a_word_when_nobody_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("a.py"), CODE).unwrap();
    let query = "MATCH (s:Symbol) RETURN s.name;";
    let commands: &[&[&str]] = &[
        &["index"],
        &["search", "save"],
        &["pack", "change save"],
        &["impact", "save"],
        &["trace", "keep"],
        &["deps", "save"],
        &["ask", "who calls save"],
        &["ask", "--json", "who calls save"],
        &["schema"],
        &["route", "change save"],
        &["arch"],
        &["map"],
        &["overview"],
        &["stats"],
        &["query", query],
        &["watch"],
        &["graphs"],
        &["usage", "discover"],
        &["run", "change save", "--dry-run"],
        // These write to the output by themselves, and the error comes back.
        &["init"],
        &["codex", "status"],
        &["codex", "status", "--json"],
    ];
    // Closed already, so it does not matter how fast the command is.
    let nobody = || {
        let _one = starting();
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        Stdio::from(writer)
    };
    for args in commands {
        let out = argus(&repo, args, nobody());
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.signal(), Some(SIGPIPE), "{args:?}: {} {said}", out.status);
        assert!(!said.contains("panicked") && !said.contains("pipe"), "{args:?}: {said}");
    }
    // The graph was closed on the way out: no log is left to bring back.
    assert!(!repo.join(".argus/graph.lbug.wal").exists());

    // What fails for another reason still says so.
    let failed = argus(&repo, &["impact", "nothing_of_this_name", "--depth", "x"], nobody());
    assert_eq!(failed.status.code(), Some(2));
    let failed = argus(&repo, &["query", "MATCH"], Stdio::piped());
    assert_eq!(failed.status.code(), Some(1), "{}", failed.status);
    assert!(!failed.stderr.is_empty());
}

#[test]
fn an_answer_of_a_graph_that_is_behind_the_files_says_so_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("a.py"), CODE).unwrap();
    let run = |args: &[&str]| answer(&repo, args);
    let commands: &[&[&str]] = &[
        &["search", "save"],
        &["pack", "change save"],
        &["impact", "save"],
        &["trace", "keep"],
        &["deps", "save"],
        &["arch"],
        &["map"],
        &["overview"],
    ];
    assert_eq!(run(&["impact", "save"]).1, [BEHIND], "never indexed");
    run(&["index"]);
    let answers: Vec<String> = commands
        .iter()
        .map(|args| {
            let (answer, said) = run(args);
            assert!(!answer.is_empty() && said.is_empty(), "{args:?}: {answer}{said:?}");
            answer
        })
        .collect();

    std::fs::write(repo.join("b.py"), "def load():\n    return 2\n").unwrap();
    for (args, answer) in commands.iter().zip(answers) {
        assert_eq!(run(args), (answer, vec![BEHIND.to_string()]), "{args:?}");
    }
    // It is why nothing is found.
    assert_eq!(run(&["impact", "load"]), (String::new(), vec![BEHIND.to_string()]));
    run(&["index"]);
    assert!(run(&["impact", "load"]).1.is_empty());
}

#[test]
fn a_graph_is_compared_with_the_files_of_the_folder_it_is_about() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for file in ["shop/a.py", "shop/app/a.py", "notes/b.py"] {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, CODE).unwrap();
    }
    let index = |folder: &str, of: &str| assert!(!answer(&root.join(folder), &["index", of]).0.is_empty());
    let is_behind = |folder: &str| {
        let (_, said) = answer(&root.join(folder), &["search", "save"]);
        assert!(said.is_empty() || said == [BEHIND], "{said:?}");
        !said.is_empty()
    };
    let write = |file: &str| std::fs::write(root.join(file), "def load():\n    return 2\n").unwrap();

    index("notes", "../shop");
    assert!(!is_behind("notes"), "the graph of another folder");
    write("notes/new.py");
    assert!(!is_behind("notes"));
    index("shop", "app");
    write("shop/new.py");
    assert!(!is_behind("shop"), "the graph of a part");
    write("shop/app/new.py");
    assert!(is_behind("shop") && is_behind("notes"));

    // A folder that is copied or moved takes its graph along, which names the old place.
    index("shop", ".");
    let copied = Command::new("cp")
        .arg("-R")
        .args([root.join("shop"), root.join("copy")])
        .status();
    assert!(copied.unwrap().success());
    assert!(!is_behind("shop") && !is_behind("copy"));
    write("copy/newer.py");
    assert!(!is_behind("shop") && is_behind("copy"));
    index("copy", ".");
    std::fs::rename(root.join("copy"), root.join("moved")).unwrap();
    assert!(!is_behind("moved"));
    std::fs::remove_file(root.join("moved/newer.py")).unwrap();
    assert!(is_behind("moved"));
}

#[test]
fn a_graph_that_another_version_made_is_not_said_to_be_behind_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("a.py"), CODE).unwrap();
    answer(&repo, &["index"]);
    let rules = AppRecord {
        kind: "graph".into(),
        id: "rules".into(),
        data: "{}".into(),
        ..AppRecord::default()
    };
    // `argus` runs here with a home without the extension for searches.
    let store = Store::open_without_fts(&repo.join(".argus/graph.lbug")).unwrap();
    store.put_records(&[rules]).unwrap();
    drop(store);
    let (found, said) = answer(&repo, &["search", "save"]);
    assert!(found.contains("a.save"), "{found}");
    let of_another = "argus: another version of Argus made this graph, so what this one finds can be missing. \
                      Run `argus index` to bring it up to date.";
    assert_eq!(said, [of_another]);
    answer(&repo, &["index"]);
    assert!(answer(&repo, &["search", "save"]).1.is_empty());
}
