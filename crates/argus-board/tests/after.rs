//! `GET board/issues/<id>/after`: what the work of an issue has come to. Real
//! small repositories, a made-up `gh`, and a host that stands for the Reviewer
//! and the profiles.

// A shell script as Codex and as `gh`.
#![cfg(unix)]

mod common;

use argus_board::{Recording, Reviewed};
use common::{commit, git, Bench, HANG};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// An issue of `p1` that was worked on; its id and its worktree.
fn worked(b: &Bench, title: &str) -> (String, PathBuf) {
    let id = b.issue(title);
    b.run(&id, json!({ "mode": "work" }));
    let issue = b.ended(&id);
    (id, PathBuf::from(issue["worktree"].as_str().unwrap()))
}

fn after(b: &Bench, id: &str) -> Value {
    b.get(&format!("board/issues/{id}/after"))
}

/// The same, looked at anew.
fn again(b: &Bench, id: &str) -> Value {
    b.get(&format!("board/issues/{id}/after?remote=1"))
}

/// What a look must leave as it is in the checkout `dir` and in its repository.
fn state(dir: &Path) -> Vec<String> {
    let index = git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]);
    vec![
        git(dir, &["for-each-ref"]),
        git(dir, &["rev-parse", "HEAD"]),
        git(dir, &["symbolic-ref", "HEAD"]),
        git(dir, &["status", "--porcelain=v1", "--untracked-files=all"]),
        git(dir, &["diff"]),
        git(dir, &["diff", "--cached"]),
        git(dir, &["stash", "list"]),
        format!("{:?}", std::fs::read(index).unwrap()),
    ]
}

#[test]
fn while_a_run_works_there_git_is_asked_less_often() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Fix the cache");
    b.behave(HANG);
    b.run(&id, json!({ "mode": "work", "message": "Go on" }));
    b.called(2);
    let seen = after(&b, &id);
    assert_eq!(seen["changes"]["files"], 0);
    // Half a minute of the run's changes are not looked at, unless the user asks.
    std::fs::write(worktree.join("new.rs"), "fn new() {}\n").unwrap();
    b.host.later(10);
    assert_eq!(after(&b, &id), seen);
    assert_eq!(again(&b, &id)["changes"]["files"], 1);
    std::fs::write(worktree.join("more.rs"), "fn more() {}\n").unwrap();
    b.host.later(10);
    assert_eq!(after(&b, &id)["changes"]["files"], 1);
    b.host.later(30);
    assert_eq!(after(&b, &id)["changes"]["files"], 2);
    // Once it is over, the next look is at most seconds old.
    std::fs::write(worktree.join("last.rs"), "fn last() {}\n").unwrap();
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    b.ended(&id);
    b.host.later(6);
    assert_eq!(after(&b, &id)["changes"]["files"], 3);
}

const NOTHING: &str =
    r#"{"changes":null,"base":"main","conflicts":null,"pull_request":null,"review":null,"profile":null}"#;

#[test]
fn an_issue_without_work_has_no_facts_and_an_unknown_one_is_refused() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    // Every key, in the order of the contract.
    assert_eq!(after(&b, &id).to_string(), NOTHING);
    assert_eq!(again(&b, &id).to_string(), NOTHING);
    assert_eq!(
        b.refused("GET", "board/issues/nope/after", Value::Null),
        "no such issue: nope"
    );
    assert_eq!(
        b.refused("GET", "board/issues/nope/after?remote=1", Value::Null),
        "no such issue: nope"
    );
    assert_eq!(
        b.refused("POST", &format!("board/issues/{id}/after"), json!({})),
        "no such endpoint"
    );
    // A folder that is no repository has no default branch either.
    let note = b.post("board/issues", json!({ "project_id": "p2", "title": "Write it down" }));
    let none = NOTHING.replace("\"main\"", "\"\"");
    assert_eq!(after(&b, note["id"].as_str().unwrap()).to_string(), none);
}

#[test]
fn the_changes_are_counted_and_a_clean_merge_has_no_conflicts() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Fix the cache");
    let seen = after(&b, &id);
    let checked = seen["conflicts"]["checked_at"].as_i64().unwrap();
    assert!(checked >= 1_000, "{seen}");
    assert_eq!(
        seen,
        json!({
            "changes": { "files": 0, "added": 0, "removed": 0 }, "base": "main",
            "conflicts": { "checked_at": checked, "files": [] },
            "pull_request": null, "review": null, "profile": null,
        })
    );
    // Committed work, a change that is not committed and a new file, counted together
    // from where the work began, also when the default branch has moved on.
    commit(&worktree, "a.rs", "fn a() {}\nfn more() {}\n");
    std::fs::write(worktree.join("a.rs"), "fn a() {}\nfn more() {}\nfn still_more() {}\n").unwrap();
    std::fs::write(worktree.join("new.rs"), "fn new() {}\n").unwrap();
    commit(&b.repo(), "other.rs", "fn other() {}\n");
    // What git said in the last seconds is given again, with the time it was asked.
    assert_eq!(after(&b, &id), seen);
    b.host.later(2);
    assert_eq!(after(&b, &id), seen);
    let before = (state(&worktree), state(&b.repo()));
    b.host.later(2);
    let seen = after(&b, &id);
    assert_eq!(seen["changes"], json!({ "files": 2, "added": 3, "removed": 0 }));
    assert_eq!(seen["conflicts"]["files"], json!([]));
    assert_eq!(seen["conflicts"]["checked_at"], json!(checked + 7), "{seen}");
    assert_eq!((state(&worktree), state(&b.repo())), before);
    // A caller that asks for GitHub has git asked anew as well.
    std::fs::remove_file(worktree.join("new.rs")).unwrap();
    assert_eq!(after(&b, &id), seen);
    let seen = again(&b, &id);
    assert_eq!(seen["changes"], json!({ "files": 1, "added": 2, "removed": 0 }));
    assert_eq!(seen["conflicts"]["checked_at"], json!(checked + 9), "{seen}");
    assert_eq!(after(&b, &id), seen);
}

#[test]
fn a_conflict_names_its_files_and_changes_nothing_in_the_repository() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Fix the cache");
    commit(&worktree, "a.rs", "fn a() { 1 }\n");
    commit(&b.repo(), "a.rs", "fn a() { 2 }\n");
    std::fs::write(worktree.join("new.rs"), "fn new() {}\n").unwrap();
    let before = (state(&worktree), state(&b.repo()));
    let seen = again(&b, &id);
    assert_eq!(seen["conflicts"]["files"], json!(["a.rs"]), "{seen}");
    assert_eq!(seen["changes"], json!({ "files": 2, "added": 2, "removed": 1 }));
    assert_eq!(seen["base"], "main");
    assert_eq!((state(&worktree), state(&b.repo())), before);
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.rs")).unwrap(),
        "fn a() { 1 }\n"
    );
    // Settled in the worktree, it merges.
    let merged = std::process::Command::new("git")
        .arg("-C")
        .arg(&worktree)
        .args([
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "merge",
            "-q",
            "main",
        ])
        .output()
        .unwrap();
    assert!(!merged.status.success());
    commit(&worktree, "a.rs", "fn a() { 3 }\n");
    assert_eq!(again(&b, &id)["conflicts"]["files"], json!([]));
}

#[test]
fn without_a_base_or_a_folder_git_says_less() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Fix the cache");
    commit(&worktree, "a.rs", "fn a() { 1 }\n");
    std::fs::write(worktree.join("new.rs"), "fn new() {}\n").unwrap();
    assert_eq!(
        again(&b, &id)["changes"],
        json!({ "files": 2, "added": 2, "removed": 1 })
    );
    // No default branch is known: what is not committed is counted, nothing is merged.
    b.host.projects.lock().unwrap()[0].default_branch = None;
    let seen = after(&b, &id);
    assert_eq!(
        seen,
        json!({
            "changes": { "files": 1, "added": 1, "removed": 0 }, "base": "",
            "conflicts": null, "pull_request": null, "review": null, "profile": null,
        }),
        "a look at another base is a new look"
    );
    // One that is named and not there.
    b.host.projects.lock().unwrap()[0].default_branch = Some(("trunk".into(), "origin/trunk".into()));
    let seen = after(&b, &id);
    assert_eq!(
        (&seen["base"], &seen["conflicts"], &seen["changes"]["files"]),
        (&json!("trunk"), &Value::Null, &json!(1))
    );
    // The project is no longer listed: its issue still answers.
    let projects = std::mem::take(&mut *b.host.projects.lock().unwrap());
    let seen = again(&b, &id);
    assert_eq!(
        (&seen["base"], &seen["conflicts"], &seen["changes"]["files"]),
        (&json!(""), &Value::Null, &json!(1))
    );
    *b.host.projects.lock().unwrap() = projects;
    b.host.projects.lock().unwrap()[0].default_branch = Some(("main".into(), "main".into()));
    assert_eq!(again(&b, &id)["conflicts"]["files"], json!([]));
    // The folder is gone.
    std::fs::remove_dir_all(&worktree).unwrap();
    let seen = after(&b, &id);
    assert_eq!(
        seen,
        json!({
            "changes": null, "base": "main", "conflicts": null,
            "pull_request": null, "review": null, "profile": null,
        })
    );
    assert_eq!(again(&b, &id), seen);
}

const OPEN: &str =
    r#"echo '[{"mergeable":"MERGEABLE","number":12,"state":"OPEN","url":"https://github.com/o/r/pull/12"}]'"#;
const CONFLICTING: &str =
    r#"echo '[{"mergeable":"CONFLICTING","number":12,"state":"OPEN","url":"https://github.com/o/r/pull/12"}]'"#;
const MERGED: &str =
    r#"echo '[{"mergeable":"UNKNOWN","number":12,"state":"MERGED","url":"https://github.com/o/r/pull/12"}]'"#;
const SIGNED_OUT: &str = "echo 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4";

#[test]
fn github_is_asked_only_on_request_and_once_a_minute() {
    let b = Bench::new();
    let (id, _worktree) = worked(&b, "Fix the cache");
    // Not installed: nothing is known, and nothing is held against the next question.
    assert_eq!(again(&b, &id)["pull_request"], Value::Null);
    b.gh_does(OPEN);
    // Not without the request.
    assert_eq!(after(&b, &id)["pull_request"], Value::Null);
    assert_eq!(b.gh_calls(), [""; 0]);
    // Not for a caller on another machine.
    let path = format!("board/issues/{id}/after?remote=1");
    assert_eq!(b.get_from_elsewhere(&path)["pull_request"], Value::Null);
    assert_eq!(b.gh_calls(), [""; 0]);

    let seen = again(&b, &id);
    let asked_at = seen["pull_request"]["checked_at"].as_i64().unwrap();
    let pull = |state: &str, mergeable: &str, at: i64| {
        json!({
            "number": 12, "url": "https://github.com/o/r/pull/12", "state": state, "mergeable": mergeable,
            "checked_at": at,
        })
    };
    assert_eq!(seen["pull_request"], pull("open", "yes", asked_at));
    // In the project's folder, for the branch of the issue, and only reading.
    let call = format!(
        "{}: pr list --head argus/1-fix-the-cache --state all --json number,url,state,mergeable --limit 1",
        b.repo().display()
    );
    assert_eq!(b.gh_calls(), std::slice::from_ref(&call));

    // Within the minute the answer is the last one, whoever asks and however.
    b.gh_does(CONFLICTING);
    b.host.later(30);
    assert_eq!(again(&b, &id)["pull_request"], pull("open", "yes", asked_at));
    assert_eq!(after(&b, &id)["pull_request"], pull("open", "yes", asked_at));
    assert_eq!(
        b.get_from_elsewhere(&path)["pull_request"],
        pull("open", "yes", asked_at)
    );
    assert_eq!(b.gh_calls().len(), 1);
    // After it, a request asks again; a call without one never does.
    b.host.later(30);
    assert_eq!(after(&b, &id)["pull_request"], pull("open", "yes", asked_at));
    assert_eq!(b.gh_calls().len(), 1);
    let seen = again(&b, &id);
    let second = seen["pull_request"]["checked_at"].as_i64().unwrap();
    assert!(second >= asked_at + 60, "{second} after {asked_at}");
    assert_eq!(seen["pull_request"], pull("open", "no", second));
    assert_eq!(b.gh_calls(), [call.clone(), call.clone()]);
    b.gh_does(MERGED);
    assert_eq!(again(&b, &id)["pull_request"], pull("open", "no", second));
    b.host.later(60);
    let seen = again(&b, &id);
    let third = seen["pull_request"]["checked_at"].as_i64().unwrap();
    assert_eq!(seen["pull_request"], pull("merged", "unknown", third));
    // Each issue has its own minute.
    let (other, _) = worked(&b, "Another");
    assert_eq!(again(&b, &other)["pull_request"]["state"], "merged");
    assert!(
        b.gh_calls()[3].contains("--head argus/2-another "),
        "{:?}",
        b.gh_calls()
    );

    // A failure is no pull request and no error, and the next question waits as well.
    b.host.later(60);
    b.gh_does(SIGNED_OUT);
    assert_eq!(again(&b, &id)["pull_request"], Value::Null);
    assert_eq!(b.gh_calls().len(), 5);
    b.gh_does(OPEN);
    assert_eq!(again(&b, &id)["pull_request"], Value::Null);
    assert_eq!(after(&b, &id)["pull_request"], Value::Null);
    assert_eq!(b.gh_calls().len(), 5);
    b.host.later(60);
    assert_eq!(again(&b, &id)["pull_request"]["state"], "open");
    for no_answer in ["echo '[]'", "echo 'not JSON'", "exit 0", "kill -9 $$"] {
        b.host.later(60);
        b.gh_does(no_answer);
        assert_eq!(again(&b, &id)["pull_request"], Value::Null, "{no_answer}");
    }

    // An issue without a branch has no pull request to look for.
    let calls = b.gh_calls().len();
    b.gh_does(OPEN);
    let plain = b.issue("Not begun");
    assert_eq!(again(&b, &plain)["pull_request"], Value::Null);
    assert_eq!(b.gh_calls().len(), calls);
    // Nothing is kept of a deleted issue.
    b.delete(&format!("board/issues/{other}"));
    assert_eq!(
        b.refused("GET", &format!("board/issues/{other}/after"), Value::Null),
        format!("no such issue: {other}")
    );
}

#[test]
fn the_review_and_the_recording_come_from_those_who_keep_them() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Fix the cache");
    *b.host.review.lock().unwrap() = Some(Reviewed {
        id: "0123456789abcdef".into(),
        state: "idle".into(),
        findings: 4,
        made_at: 1_798_400_000,
    });
    *b.host.recording.lock().unwrap() = Some(Recording {
        id: "fedcba9876543210".into(),
        name: "checkout under load".into(),
        recorded_at: 1_798_300_000,
    });
    let seen = after(&b, &id);
    assert_eq!(
        seen["review"],
        json!({ "id": "0123456789abcdef", "state": "idle", "findings": 4, "made_at": 1_798_400_000 })
    );
    assert_eq!(
        seen["profile"],
        json!({ "id": "fedcba9876543210", "name": "checkout under load", "recorded_at": 1_798_300_000 })
    );
    // The review is looked for by what the issue has: its worktree and branch, and its
    // pull request once GitHub has named one.
    let work = |pull: Option<u64>| {
        (
            "p1".to_string(),
            pull,
            Some(worktree.clone()),
            "argus/1-fix-the-cache".to_string(),
        )
    };
    assert_eq!(*b.host.reviews_asked.lock().unwrap(), [work(None)]);
    b.gh_does(OPEN);
    again(&b, &id);
    after(&b, &id);
    assert_eq!(
        *b.host.reviews_asked.lock().unwrap(),
        [work(None), work(Some(12)), work(Some(12))]
    );
    // An issue that was not begun can have a review of nothing, and its repository a recording.
    let plain = b.issue("Not begun");
    let seen = after(&b, &plain);
    assert_eq!(
        (&seen["changes"], &seen["profile"]["id"]),
        (&Value::Null, &json!("fedcba9876543210"))
    );
    assert_eq!(
        b.host.reviews_asked.lock().unwrap().last(),
        Some(&("p1".to_string(), None, None, String::new()))
    );
}

#[test]
fn the_answer_holds_nothing_the_user_wrote() {
    let b = Bench::new();
    let (id, worktree) = worked(&b, "Zebra crossing");
    b.post(
        &format!("board/issues/{id}"),
        json!({ "body": "Giraffes forget entries.", "plan": "## Goal\nFeed the okapi.\n\n## Tasks\n1. Walk the lemur\n" }),
    );
    commit(&worktree, "a.rs", "fn a() { 1 }\n");
    commit(&b.repo(), "a.rs", "fn a() { 2 }\n");
    b.gh_does(OPEN);
    *b.host.review.lock().unwrap() = Some(Reviewed {
        id: "0123456789abcdef".into(),
        state: "running".into(),
        findings: 0,
        made_at: 5,
    });
    let seen = again(&b, &id);
    assert_eq!(seen["conflicts"]["files"], json!(["a.rs"]));
    let keys: Vec<&str> = seen.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["changes", "base", "conflicts", "pull_request", "review", "profile"]
    );
    let inner = |key: &str| seen[key].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(inner("changes"), ["files", "added", "removed"]);
    assert_eq!(inner("conflicts"), ["checked_at", "files"]);
    assert_eq!(
        inner("pull_request"),
        ["number", "url", "state", "mergeable", "checked_at"]
    );
    assert_eq!(inner("review"), ["id", "state", "findings", "made_at"]);
    let text = seen.to_string().to_lowercase();
    for word in ["zebra", "giraffe", "okapi", "lemur", "goal"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}
