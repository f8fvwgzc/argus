//! A command whose output nobody reads to its end (`argus ask ... | head -1`).
#![cfg(unix)]

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const SIGPIPE: i32 = 13;

fn argus(repo: &Path, args: &[&str], out: Stdio) -> Output {
    Command::new(env!("CARGO_BIN_EXE_argus"))
        .args(args)
        .current_dir(repo)
        .env("HOME", repo.parent().unwrap())
        .env_remove("CODEX_HOME")
        // A port nothing listens on: no daemon of this computer is asked.
        .env("ARGUS_DAEMON", "http://127.0.0.1:9")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap()
}

#[test]
fn a_command_ends_without_a_word_when_nobody_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let code = "def save():\n    return 1\n\n\ndef keep():\n    return save()\n";
    std::fs::write(repo.join("a.py"), code).unwrap();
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
