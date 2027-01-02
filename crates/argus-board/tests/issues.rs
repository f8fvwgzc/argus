//! Issues and contexts: what is stored, and what is refused.

// Symbolic links and a shell script as Codex.
#![cfg(unix)]

mod common;

use argus_board::{Board, Host};
use common::{commit, git, Bench};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn an_issue_has_the_shape_of_the_contract() {
    let b = Bench::new();
    let empty = b.get("board?project=p1");
    let codex = b.host.codex();
    let column =
        |kind: &str, name: &str, color: &str| json!({ "id": kind, "name": name, "kind": kind, "color": color });
    let six = json!([
        column("backlog", "Backlog", "grey"),
        column("todo", "Todo", "blue"),
        column("in_progress", "In progress", "navy"),
        column("hold", "On hold", "amber"),
        column("done", "Done", "green"),
        column("canceled", "Canceled", "grey"),
    ]);
    assert_eq!(keys(&empty), ["issues", "contexts", "codex", "columns"]);
    assert_eq!(
        empty,
        json!({ "issues": [], "contexts": [], "codex": { "path": codex }, "columns": six })
    );
    assert_eq!(keys(&six[0]), ["id", "name", "kind", "color"]);
    let issue = b.post(
        "board/issues",
        json!({ "project_id": "p1", "title": " Fix  the cache ", "body": "It's \"lost\"\n" }),
    );
    assert_eq!(
        keys(&issue),
        [
            "id",
            "project_id",
            "number",
            "title",
            "body",
            "status",
            "position",
            "contexts",
            "branch",
            "worktree",
            "session_id",
            "plan",
            "created_at",
            "updated_at",
            "run",
            "use",
            "routes",
            "column",
            "service",
            "tasks",
            "repository"
        ]
    );
    let mut rest = issue.clone();
    let id = rest["id"].take();
    assert_eq!(id.as_str().unwrap().len(), 16);
    let at = issue["created_at"].as_i64().unwrap();
    let codex = json!({ "use": { "provider": "codex", "model": "", "effort": "" }, "provider": "Codex",
                        "label": "Codex's own setting", "why": "The default", "error": null });
    assert_eq!(
        rest,
        json!({
            "id": null, "project_id": "p1", "number": 1, "title": "Fix the cache", "body": "It's \"lost\"\n",
            "status": "backlog", "position": 1.0, "contexts": [], "branch": "", "worktree": null,
            "session_id": null, "plan": "", "created_at": at, "updated_at": at,
            "run": { "state": "idle", "mode": null, "use": null, "started_at": 0, "error": null, "last": "" },
            "use": null, "routes": { "discuss": codex, "plan": codex, "work": codex },
            "column": "", "service": "", "tasks": [], "repository": ""
        })
    );
    assert_eq!(b.get("board?project=p1")["issues"], json!([issue]));
    assert_eq!(b.get("board?project=p2")["issues"], json!([]));
    assert_eq!(b.get("board/")["issues"], json!([issue]));
    assert_eq!(b.get("board")["columns"], six, "all projects: one column per kind");

    *b.host.codex.lock().unwrap() = None;
    assert_eq!(b.get("board")["codex"], json!({ "path": null }));
}

#[test]
fn issues_move_between_and_within_columns() {
    let b = Bench::new();
    let (one, two, three) = (b.issue("One"), b.issue("Two"), b.issue("Three"));
    let order = |status: &str| -> Vec<i64> {
        let board = b.get("board?project=p1");
        let issues = board["issues"].as_array().unwrap().iter();
        let column = issues.filter(|i| i["status"] == status);
        column.map(|i| i["number"].as_i64().unwrap()).collect()
    };
    let set = |id: &str, change: Value| b.post(&format!("board/issues/{id}"), change);
    assert_eq!(order("backlog"), [1, 2, 3]);

    set(&three, json!({ "position": 1.5 }));
    assert_eq!(order("backlog"), [1, 3, 2]);
    // To another column: at the end, or where the caller says.
    assert_eq!(set(&one, json!({ "status": "todo" }))["position"], 1.0);
    assert_eq!(set(&two, json!({ "status": "todo" }))["position"], 2.0);
    let moved = set(&three, json!({ "status": "todo", "position": 0.5 }));
    assert_eq!(
        (moved["status"].as_str(), moved["position"].as_f64()),
        (Some("todo"), Some(0.5))
    );
    assert_eq!(order("todo"), [3, 1, 2]);
    // The same status is no move.
    assert_eq!(set(&three, json!({ "status": "todo" }))["position"], 0.5);

    let before = b.read(&one);
    let after = set(
        &one,
        json!({ "title": "Uno", "body": "b", "plan": "p", "branch": "feat/x" }),
    );
    assert_eq!(
        (&after["title"], &after["body"], &after["plan"], &after["branch"]),
        (&json!("Uno"), &json!("b"), &json!("p"), &json!("feat/x"))
    );
    assert!(after["updated_at"].as_i64() > before["updated_at"].as_i64());
    assert_eq!(after["created_at"], before["created_at"]);
    assert_eq!(set(&one, json!({ "branch": null }))["branch"], "");
    assert_eq!(set(&one, json!({}))["title"], "Uno");
}

#[test]
fn numbers_are_never_given_twice() {
    let b = Bench::new();
    b.issue("One");
    let two = b.issue("Two");
    b.delete(&format!("board/issues/{two}"));
    assert_eq!(b.read(&b.issue("Three"))["number"], 3);
    // Also when every issue is gone, and for another board on the same database.
    for i in b.get("board")["issues"].as_array().unwrap() {
        b.delete(&format!("board/issues/{}", i["id"].as_str().unwrap()));
    }
    let b = Bench {
        host: b.host.clone(),
        board: Board::new(),
    };
    assert_eq!(b.read(&b.issue("Four"))["number"], 4);
    let other = b.post("board/issues", json!({ "project_id": "p2", "title": "First there" }));
    assert_eq!(other["number"], 1, "each project counts for itself");

    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| b.issue("At once"));
        }
    });
    let board = b.get("board?project=p1");
    let of = |key: &str| -> Vec<f64> {
        let issues = board["issues"].as_array().unwrap().iter();
        issues.map(|i| i[key].as_f64().unwrap()).collect()
    };
    let expected: Vec<f64> = (4..=12).map(f64::from).collect();
    assert_eq!(of("number"), expected);
    // The one of the other project stands at 2: a board can have the issues of several.
    let expected: Vec<f64> = (1..=10).filter(|n| *n != 2).map(f64::from).collect();
    assert_eq!(of("position"), expected, "no two at the same place");
}

#[test]
fn wrong_requests_change_nothing() {
    let b = Bench::new();
    let id = b.issue("One");
    let before = b.get("board");
    let one = format!("board/issues/{id}");
    for (path, body, says) in [
        ("board/issues", json!({ "title": "x" }), "`project_id` is required"),
        (
            "board/issues",
            json!({ "project_id": "p9", "title": "x" }),
            "no such project: p9",
        ),
        ("board/issues", json!({ "project_id": "p1" }), "`title` is required"),
        (
            "board/issues",
            json!({ "project_id": "p1", "title": " " }),
            "`title` is empty",
        ),
        (
            "board/issues",
            json!({ "project_id": "p1", "title": "x", "status": "open" }),
            "`status` must be",
        ),
        (
            "board/issues",
            json!({ "project_id": "p1", "title": "x", "contexts": ["c9"] }),
            "no such context: c9",
        ),
        ("board/issues", Value::Null, "JSON object"),
        (&one, json!({ "title": "x".repeat(201) }), "201 characters"),
        (&one, json!({ "body": "x".repeat(200_001) }), "200001 characters"),
        (&one, json!({ "position": "first" }), "`position` must be a number"),
        (&one, json!({ "project_id": "p2" }), "another project"),
        ("board/issues/nope", json!({ "title": "x" }), "no such issue: nope"),
        ("board/issues/nope/stop", json!({}), "no such issue: nope"),
        (
            "board/contexts",
            json!({ "project_id": "p1", "title": "" }),
            "`title` is empty",
        ),
        ("board/contexts/nope", json!({}), "no such context: nope"),
        ("board/nothing", json!({}), "no such endpoint"),
    ] {
        let error = b.refused("POST", path, body.clone());
        assert!(error.contains(says), "{path} {body}: {error}");
    }
    assert!(b
        .refused("DELETE", "board/issues/nope", Value::Null)
        .contains("no such issue"));
    assert!(b
        .refused("DELETE", "board/contexts/nope", Value::Null)
        .contains("no such context"));
    assert!(b
        .refused("GET", "board?project=p9", Value::Null)
        .contains("no such project"));
    assert!(b.refused("PUT", &one, json!({})).contains("no such endpoint"));
    assert_eq!(b.get("board"), before);
}

#[test]
fn contexts_belong_to_a_project_and_leave_their_issues_when_deleted() {
    let b = Bench::new();
    let make = |project: &str, title: &str| {
        b.post(
            "board/contexts",
            json!({ "project_id": project, "title": title, "body": "text", "branch": "main" }),
        )
    };
    let (one, two, foreign) = (make("p1", "One"), make("p1", "Two"), make("p2", "Other"));
    assert_eq!(
        keys(&one),
        [
            "id",
            "project_id",
            "title",
            "body",
            "branch",
            "worktree",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(b.get("board?project=p1")["contexts"], json!([one, two]));

    let (c1, c2) = (one["id"].as_str().unwrap(), two["id"].as_str().unwrap());
    let id = b.issue("Linked");
    let path = format!("board/issues/{id}");
    let linked = b.post(&path, json!({ "contexts": [c2, c1, c2] }));
    assert_eq!(linked["contexts"], json!([c2, c1]));
    let error = b.refused("POST", &path, json!({ "contexts": [foreign["id"]] }));
    assert!(error.contains("belongs to another project"), "{error}");
    assert_eq!(b.read(&id)["contexts"], json!([c2, c1]));

    let changed = b.post(&format!("board/contexts/{c1}"), json!({ "title": "Uno", "branch": "" }));
    assert_eq!(
        (&changed["title"], &changed["body"], &changed["branch"]),
        (&json!("Uno"), &json!("text"), &json!(""))
    );
    assert_eq!(
        b.get("board?project=p1")["contexts"][0]["title"],
        "Uno",
        "it keeps its place"
    );
    b.delete(&format!("board/contexts/{c1}"));
    assert_eq!(b.read(&id)["contexts"], json!([c2]));
}

#[test]
fn a_worktree_must_be_the_projects() {
    let b = Bench::new();
    let dir = &b.host.dir;
    let repo = b.repo();
    let id = b.issue("One");
    let path = format!("board/issues/{id}");
    let link = |to: &std::path::Path| b.post(&path, json!({ "worktree": to }))["worktree"].clone();

    // Another spelling of a known worktree is stored as the project spells it.
    std::os::unix::fs::symlink(&repo, dir.join("alias")).unwrap();
    assert_eq!(link(&dir.join("alias")), json!(repo));
    assert_eq!(b.post(&path, json!({ "worktree": null }))["worktree"], Value::Null);

    // One Argus made is fine before the project list shows it, a folder in it is not.
    let ours = dir.join("data/worktrees/repo-a/9-x");
    git(&repo, &["worktree", "add", "-q", "--detach", ours.to_str().unwrap()]);
    std::fs::create_dir(ours.join("src")).unwrap();
    assert_eq!(link(&ours), json!(ours));

    // Not the project's: elsewhere, another repository's under Argus' folder, gone, relative.
    let unlisted = dir.join("unlisted");
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", unlisted.to_str().unwrap()],
    );
    let foreign = dir.join("data/worktrees/repo-b/1-y");
    std::fs::create_dir_all(&foreign).unwrap();
    git(&foreign, &["init", "-q", "-b", "main"]);
    commit(&foreign, "b.rs", "");
    for bad in [
        unlisted,
        foreign,
        ours.join("src"),
        dir.join("notes"),
        "/".into(),
        dir.join("gone"),
        "repo-a".into(),
    ] {
        let error = b.refused("POST", &path, json!({ "worktree": bad }));
        assert!(
            error.contains("is not a worktree of repo-a") || error.contains("there is no folder"),
            "{bad:?}: {error}"
        );
        let body = json!({ "project_id": "p1", "title": "x", "worktree": bad });
        b.refused("POST", "board/contexts", body.clone());
        b.refused("POST", "board/issues", body);
    }
    assert_eq!(b.read(&id)["worktree"], json!(ours));
}

#[test]
fn a_new_issue_does_not_hold_up_other_changes() {
    let b = Bench::new();
    let other = b.issue("Other");
    // The answer says why a model is used, and for this rule that needs the project's name.
    let rule = json!({ "project": "p1", "use": { "provider": "codex", "model": "", "effort": "" } });
    let rules = argus_board::Call {
        method: "POST",
        path: "providers",
        query: "",
        body: &json!({ "rules": [rule] }),
        local: true,
    };
    b.host.providers().handle(&rules).unwrap();
    let (asks, is_asked) = channel();
    let (changed, is_changed) = channel();
    let (count, is_changed) = (AtomicUsize::new(0), Mutex::new(is_changed));
    let in_time = Arc::new(Mutex::new(None));
    let seen = in_time.clone();
    *b.host.on_projects.lock().unwrap() = Arc::new(move || {
        // The first look checks the project of the new issue, the second one is for its name.
        if count.fetch_add(1, Ordering::SeqCst) == 1 {
            asks.send(()).unwrap();
            let change = is_changed.lock().unwrap().recv_timeout(Duration::from_secs(5));
            *seen.lock().unwrap() = Some(change.is_ok());
        }
    });
    std::thread::scope(|s| {
        s.spawn(|| b.issue("New"));
        is_asked.recv().unwrap();
        b.post(&format!("board/issues/{other}"), json!({ "title": "Renamed" }));
        let _ = changed.send(());
    });
    assert_eq!(*in_time.lock().unwrap(), Some(true));
}
