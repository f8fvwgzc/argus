//! Codex runs, with a fake Codex: how it is called and what comes of it.

// Symbolic links and a shell script as Codex.
#![cfg(unix)]

mod common;

use argus_board::Host;
use common::{commit, git, until, Bench, ANSWER, HANG};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The arguments of a run in the git project `dir`; `rest` is what follows the graph tools.
/// Nobody is there to answer a question, so the last setting is that there is none.
fn args(sandbox: &str, dir: &Path, rest: &[&str]) -> Vec<String> {
    let mut all = args_with_questions(sandbox, dir, rest);
    let end = all.iter().position(|arg| arg == "resume").unwrap_or(all.len() - 1);
    all.splice(end..end, ["-c", "approval_policy=\"never\""].map(String::from));
    all
}

/// The same where a model answers Codex's questions.
fn args_with_questions(sandbox: &str, dir: &Path, rest: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = ["exec", "--json", "-s", sandbox, "-C"].map(String::from).into();
    all.push(dir.to_str().unwrap().to_string());
    all.extend(["-c".to_string(), graph_tools(dir)]);
    all.extend(rest.iter().map(|s| s.to_string()));
    all
}

/// Where a Codex that works in `dir` finds the graph tools.
fn graph_tools(dir: &Path) -> String {
    format!(
        "mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp?repo={}\"",
        dir.display()
    )
}

/// What Codex's settings say of the project.
fn trust(b: &Bench, level: &str) {
    let home = b.host.codex_home();
    std::fs::create_dir_all(&home).unwrap();
    let config = format!("[projects.{:?}]\ntrust_level = \"{level}\"\n", b.repo());
    std::fs::write(home.join("config.toml"), config).unwrap();
}

fn alive(pid_file: &Path) -> bool {
    let pid = std::fs::read_to_string(pid_file).unwrap();
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
    !state.is_empty() && !state.starts_with('Z')
}

#[test]
fn a_talk_starts_a_thread_and_goes_on_in_it() {
    let b = Bench::new();
    let note = b.post(
        "board/contexts",
        json!({ "project_id": "p1", "title": "Meeting", "body": "Keep it small." }),
    );
    let issue = b.post(
        "board/issues",
        json!({ "project_id": "p1", "title": "Fix the cache", "body": "It forgets.", "contexts": [note["id"]] }),
    );
    let id = issue["id"].as_str().unwrap();
    let running = b.run(id, json!({ "mode": "discuss", "message": "Why?" }));
    assert_eq!(running["run"]["state"], "running");
    assert_eq!(running["run"]["mode"], "discuss");
    assert!(running["run"]["started_at"].as_i64().unwrap() > 0);

    let done = b.ended(id);
    assert_eq!(done["run"]["state"], "idle", "{done}");
    assert_eq!(
        (&done["run"]["error"], &done["run"]["last"]),
        (&Value::Null, &json!("All good."))
    );
    assert_eq!(
        (&done["session_id"], &done["status"], &done["plan"]),
        (&json!("thread-1"), &json!("backlog"), &json!(""))
    );
    let call = b.called(1);
    assert_eq!(call.args, args("read-only", &b.repo(), &["-"]));
    assert_eq!(call.cwd, b.repo());
    let bin = b.host.dir.join("bin");
    assert!(call.path.starts_with(bin.to_str().unwrap()), "{}", call.path);
    for part in ["Issue #1: Fix the cache", "It forgets.", "Keep it small.", "Why?"] {
        assert!(call.stdin.contains(part), "{part} is missing in {}", call.stdin);
    }

    b.run(id, json!({ "mode": "discuss", "message": "And now?" }));
    b.ended(id);
    let call = b.called(2);
    assert_eq!(call.args, args("read-only", &b.repo(), &["resume", "thread-1", "-"]));
    assert_eq!(call.cwd, b.repo());
    assert_eq!(call.stdin, "Message from the developer:\n\nAnd now?\n");
}

#[test]
fn a_codex_that_starts_graph_tools_itself_is_not_told_of_others() {
    let b = Bench::new();
    b.host.codex_starts_graph_tools.store(true, Ordering::SeqCst);
    let id = b.issue("One");
    b.discuss(&id, "Why?");
    let plain = [
        "exec",
        "--json",
        "-s",
        "read-only",
        "-C",
        b.repo().to_str().unwrap(),
        "-c",
        "approval_policy=\"never\"",
        "-",
    ]
    .map(String::from);
    assert_eq!(b.called(1).args, plain);
    // It is about Codex only.
    b.choose(&id, "claude", "");
    b.discuss(&id, "Sure?");
    assert!(b.called(2).args.contains(&"--mcp-config".to_string()));
    // The settings of the project can do the same, but not before Codex trusts the project.
    let b = Bench::new();
    let own = b.repo().join(".codex");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(
        own.join("config.toml"),
        "[mcp_servers.local_graph]\ncommand = \"argus\"\n",
    )
    .unwrap();
    let id = b.issue("One");
    b.discuss(&id, "Why?");
    assert_eq!(b.called(1).args, args("read-only", &b.repo(), &["-"]));
    trust(&b, "trusted");
    b.discuss(&id, "Sure?");
    assert!(!b.called(2).args.iter().any(|arg| arg.contains("local_graph")));
}

#[test]
fn a_codex_run_gets_the_settings_of_the_daemon() {
    let b = Bench::new();
    let address = "openai_base_url=\"http://127.0.0.1:1/v1\"";
    *b.host.codex_options.lock().unwrap() = vec![
        ("openai_base_url".into(), json!("http://127.0.0.1:1/v1")),
        ("model_auto_compact_token_limit".into(), json!(150_000)),
    ];
    let given = ["-c", address, "-c", "model_auto_compact_token_limit=150000"];
    let id = b.issue("One");
    b.discuss(&id, "Why?");
    let first = [&given[..], &["-"]].concat();
    assert_eq!(b.called(1).args, args("read-only", &b.repo(), &first));
    // Codex keeps no setting with a thread.
    b.discuss(&id, "And now?");
    let later = [&given[..], &["resume", "thread-1", "-"]].concat();
    assert_eq!(b.called(2).args, args("read-only", &b.repo(), &later));
    // A limit of the project's own counts more, but not before Codex trusts the project.
    let own = b.repo().join(".codex");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("config.toml"), "model_auto_compact_token_limit = 100000\n").unwrap();
    b.discuss(&id, "And here?");
    assert_eq!(b.called(3).args, args("read-only", &b.repo(), &later));
    trust(&b, "trusted");
    b.discuss(&id, "And now?");
    let own = [&given[..2], &["resume", "thread-1", "-"]].concat();
    assert_eq!(b.called(4).args, args("read-only", &b.repo(), &own));
    trust(&b, "untrusted");
    b.discuss(&id, "And now?");
    assert_eq!(b.called(5).args, args("read-only", &b.repo(), &later));
    // They are Codex's.
    b.choose(&id, "claude", "");
    b.discuss(&id, "Sure?");
    let claude = b.called(6);
    assert_eq!(claude.name, "claude");
    assert!(!claude.args.iter().any(|arg| arg.contains("openai_base_url")));
    assert!(!b.talk(&id).iter().any(|row| row.starts_with("note")));
}

#[test]
fn a_codex_run_asks_only_where_a_model_answers() {
    let b = Bench::new();
    let id = b.issue("One");
    b.discuss(&id, "Why?");
    assert_eq!(b.called(1).args, args("read-only", &b.repo(), &["-"]));
    let resume = ["resume", "thread-1", "-"];
    // The project's own settings choose one, but not before Codex trusts the project.
    let own = b.repo().join(".codex");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("config.toml"), "approvals_reviewer = \"auto_review\"\n").unwrap();
    b.discuss(&id, "And now?");
    assert_eq!(b.called(2).args, args("read-only", &b.repo(), &resume));
    trust(&b, "trusted");
    b.discuss(&id, "And now?");
    assert_eq!(b.called(3).args, args_with_questions("read-only", &b.repo(), &resume));
    // The user's do.
    std::fs::remove_file(own.join("config.toml")).unwrap();
    b.host.codex_model_reviews.store(true, Ordering::SeqCst);
    b.discuss(&id, "And now?");
    assert_eq!(b.called(4).args, args_with_questions("read-only", &b.repo(), &resume));
}

#[test]
fn an_issue_says_once_that_codex_goes_elsewhere() {
    let b = Bench::new();
    let why = "Codex uses the provider 'acme' (config.toml), so its requests do not go through Argus.";
    *b.host.codex_elsewhere.lock().unwrap() = Some(why.into());
    let id = b.issue("One");
    let notes = || -> Vec<String> {
        let rows = b.talk(&id).into_iter();
        rows.filter_map(|row| row.strip_prefix("note: ").map(String::from))
            .collect()
    };
    b.discuss(&id, "Why?");
    assert_eq!(b.called(1).args, args("read-only", &b.repo(), &["-"]));
    let kinds: Vec<Value> = b.items(&id).iter().map(|item| item["kind"].clone()).collect();
    assert_eq!(kinds[..3], ["user", "run", "note"], "under the run it is about");
    b.discuss(&id, "And now?");
    assert_eq!(notes(), [why]);

    // Another daemon reads the same conversation from its database.
    let again = argus_board::Board::new();
    let host: std::sync::Arc<dyn Host> = b.host.clone();
    let path = format!("board/issues/{id}/items");
    let call = argus_board::Call {
        method: "GET",
        path: &path,
        query: "",
        body: &Value::Null,
        local: true,
    };
    assert_eq!(again.handle(&host, &call).unwrap()["items"], json!(b.items(&id)));

    // It is no part of what another model is told, and not about one.
    b.choose(&id, "claude", "");
    b.discuss(&id, "Sure?");
    let told = b.called(3).stdin;
    assert!(told.contains("All good.") && !told.contains("acme"), "{told}");
    assert_eq!(notes(), [why]);

    let other = "Codex's model address is https://llm.example.com, so its requests do not go through Argus.";
    *b.host.codex_elsewhere.lock().unwrap() = Some(other.into());
    b.choose(&id, "codex", "");
    b.discuss(&id, "Once more?");
    assert_eq!(notes(), [why, other]);
}

#[test]
fn a_plan_is_saved_and_makes_the_issue_ready() {
    let b = Bench::new();
    let waiting = b.issue("Waiting");
    b.post(&format!("board/issues/{waiting}"), json!({ "status": "todo" }));
    let id = b.issue("Plan me");
    // Not `echo`: some shells turn the `\n` in it into a line break.
    b.behave(
        r##"
cat <<'END'
{"type":"thread.started","thread_id":"thread-1"}
{"type":"turn.started"}
no JSON at all
{"type":"moon.rose","item":7}
{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"Let me look."}}
{"type":"error","message":"Reconnecting... 1/5"}
{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"\n# Goal\nKeep entries.\n"}}
{"type":"turn.completed","usage":{}}
END
"##,
    );
    b.run(&id, json!({ "mode": "plan" }));
    let done = b.ended(&id);
    assert_eq!(done["run"]["state"], "idle", "{done}");
    assert_eq!(done["plan"], "# Goal\nKeep entries.");
    assert_eq!(
        (done["status"].as_str(), done["position"].as_f64()),
        (Some("todo"), Some(2.0))
    );
    assert_eq!(b.called(1).args, args("read-only", &b.repo(), &["-"]));

    // An issue the user has moved on stays where it is, and a failed run keeps the plan.
    b.post(&format!("board/issues/{id}"), json!({ "status": "hold" }));
    b.run(&id, json!({ "mode": "plan", "message": "Smaller" }));
    assert_eq!(b.ended(&id)["status"], "hold");
    b.behave("echo '{\"type\":\"turn.started\"}'\necho '{\"type\":\"turn.completed\"}'\n");
    b.run(&id, json!({ "mode": "plan" }));
    let failed = b.ended(&id);
    assert_eq!(failed["run"]["state"], "failed");
    assert_eq!(failed["run"]["error"], "Codex ended without a plan, ask again");
    assert_eq!(failed["plan"], "# Goal\nKeep entries.");
}

#[test]
fn a_run_shown_as_ended_comes_with_its_plan() {
    // The app stops asking once a run is idle: it must have the plan by then.
    let b = Bench::new();
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let pollers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    while !over.load(Ordering::SeqCst) {
                        for i in b.get("board")["issues"].as_array().unwrap() {
                            let ended = i["run"]["mode"] == "plan" && i["run"]["state"] == "idle";
                            if ended && i["plan"] == "" {
                                return Err(i.to_string());
                            }
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        for n in 0..15 {
            let id = b.issue(&format!("Issue {n}"));
            b.run(&id, json!({ "mode": "plan" }));
            b.ended(&id);
        }
        over.store(true, Ordering::SeqCst);
        for poller in pollers {
            assert_eq!(poller.join().unwrap(), Ok(()));
        }
    });
}

#[test]
fn a_folder_without_git_is_only_read() {
    let b = Bench::new();
    let issue = b.post("board/issues", json!({ "project_id": "p2", "title": "Sort" }));
    let id = issue["id"].as_str().unwrap();
    b.run(id, json!({ "mode": "discuss", "message": "How?" }));
    b.ended(id);
    let dir = b.host.dir.join("notes");
    let mut expected = args("read-only", &dir, &["-"]);
    expected.insert(6, "--skip-git-repo-check".into());
    assert_eq!(b.called(1).args, expected);
    let error = b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "work" }));
    assert!(error.contains("notes is not a git repository"), "{error}");
    assert!(
        error.contains("make the folder one on the page of this issue"),
        "{error}"
    );
    assert_eq!((b.calls(), b.read(id)["run"]["state"].as_str()), (1, Some("idle")));

    // A folder that holds repositories: they are named, and nobody is told to make
    // the folder one.
    for name in ["web", "api"] {
        std::fs::create_dir_all(dir.join(name).join(".git")).unwrap();
    }
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    let error = b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "work" }));
    assert!(error.contains("notes is not a git repository"), "{error}");
    assert!(
        error.contains("It holds the repositories api, web: choose the one"),
        "{error}"
    );
    assert!(!error.contains("git init"), "{error}");
}

#[test]
fn work_happens_in_a_worktree_of_its_own() {
    let b = Bench::new();
    let id = b.issue("Fix the Cache, please!");
    let path = format!("board/issues/{id}");
    b.post(&path, json!({ "plan": "1. Do it" }));
    let worktree = b.host.dir.join("data/worktrees/repo-a/1-fix-the-cache-please");

    let running = b.run(&id, json!({ "mode": "work" }));
    assert_eq!(running["status"], "in_progress");
    assert_eq!(running["branch"], "argus/1-fix-the-cache-please");
    assert_eq!(running["worktree"], json!(worktree));
    b.ended(&id);
    let call = b.called(1);
    assert_eq!(call.args, args("workspace-write", &worktree, &["-"]));
    assert_eq!(call.cwd, worktree);
    assert!(call.stdin.contains("<plan>\n1. Do it\n</plan>"), "{}", call.stdin);
    assert_eq!(
        git(&worktree, &["branch", "--show-current"]),
        "argus/1-fix-the-cache-please"
    );
    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]),
        git(&b.repo(), &["rev-parse", "main"])
    );
    assert!(worktree.join("a.rs").exists());

    // It goes on in the same worktree, and other modes read there too.
    b.run(&id, json!({ "mode": "work", "message": "Go on" }));
    b.ended(&id);
    let resume = ["resume", "thread-1", "-"];
    assert_eq!(b.called(2).args, args("workspace-write", &worktree, &resume));
    assert!(!b.called(2).stdin.contains("<plan>"), "the thread has the plan");
    b.run(&id, json!({ "mode": "discuss", "message": "Why so?" }));
    b.ended(&id);
    assert_eq!(b.called(3).args, args("read-only", &worktree, &resume));
    assert_eq!(b.called(3).cwd, worktree);

    // Deleting the issue leaves the work alone.
    b.delete(&path);
    assert!(worktree.join("a.rs").exists());
    git(&b.repo(), &["rev-parse", "--verify", "argus/1-fix-the-cache-please"]);
}

#[test]
fn a_worktree_is_in_use_only_while_the_work_goes_on() {
    let b = Bench::new();
    b.behave(HANG);
    let id = b.issue("One");
    let issue = b.run(&id, json!({ "mode": "work" }));
    let worktree = PathBuf::from(issue["worktree"].as_str().unwrap());
    assert_eq!(b.called(1).cwd, worktree);
    assert!(b.board.works_in(&worktree));
    let link = b.host.dir.join("link");
    std::os::unix::fs::symlink(&worktree, &link).unwrap();
    assert!(b.board.works_in(&link), "the same folder by another name");
    assert!(!b.board.works_in(&b.repo()));
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    b.ended(&id);
    assert!(!b.board.works_in(&worktree));

    // A question only reads there.
    b.run(&id, json!({ "mode": "discuss", "message": "Why so?" }));
    assert_eq!(b.called(2).cwd, worktree);
    assert!(!b.board.works_in(&worktree));
}

#[test]
fn a_taken_name_is_never_reused() {
    let b = Bench::new();
    let repo = b.repo();
    git(&repo, &["branch", "argus/1-fix"]);
    let parent = b.host.dir.join("data/worktrees/repo-a");
    std::fs::create_dir_all(parent.join("1-fix-2")).unwrap();
    std::fs::write(parent.join("1-fix-2/mine.txt"), "keep").unwrap();
    let taken = git(&repo, &["rev-parse", "argus/1-fix"]);
    let newer = commit(&repo, "b.rs", "");

    let id = b.issue("Fix");
    let running = b.run(&id, json!({ "mode": "work" }));
    assert_eq!(running["branch"], "argus/1-fix-3");
    assert_eq!(running["worktree"], json!(parent.join("1-fix-3")));
    b.ended(&id);
    assert_eq!(git(&repo, &["rev-parse", "argus/1-fix"]), taken);
    assert_eq!(git(&repo, &["rev-parse", "argus/1-fix-3"]), newer);
    let kept = std::fs::read_to_string(parent.join("1-fix-2/mine.txt")).unwrap();
    assert_eq!(kept, "keep");
}

#[test]
fn a_new_branch_starts_from_the_newest_default_branch() {
    let b = Bench::new();
    let repo = b.repo();
    // Not pulled for a while: `origin/main` is ahead of `main`.
    let old = git(&repo, &["rev-parse", "main"]);
    let newer = commit(&repo, "b.rs", "");
    git(&repo, &["update-ref", "refs/remotes/origin/main", &newer]);
    git(&repo, &["reset", "-q", "--hard", &old]);
    git(&repo, &["config", "remote.origin.url", "nowhere"]);
    git(
        &repo,
        &["config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"],
    );
    b.host.projects.lock().unwrap()[0].default_branch = Some(("main".into(), "origin/main".into()));
    let work = |title: &str, change: Value| -> PathBuf {
        let id = b.issue(title);
        b.post(&format!("board/issues/{id}"), change);
        b.run(&id, json!({ "mode": "work" }));
        PathBuf::from(b.ended(&id)["worktree"].as_str().unwrap())
    };
    let head = |dir: &Path| git(dir, &["rev-parse", "HEAD"]);

    let first = work("Behind", json!({}));
    assert_eq!(head(&first), newer);
    let upstream = git(&first, &["for-each-ref", "--format=%(upstream)", "refs/heads/argus"]);
    assert_eq!(upstream, "", "a push from there must not aim at main");
    // Commits that are not pushed yet are part of it.
    let unpushed = commit(&repo, "c.rs", "");
    assert_eq!(head(&work("Ahead", json!({}))), unpushed);
    // The issue's own branch is where it starts, and stays as it is.
    git(&repo, &["branch", "feat/x", &old]);
    let own = work("On a branch", json!({ "branch": "feat/x" }));
    assert_eq!(head(&own), old);
    assert_eq!(git(&own, &["branch", "--show-current"]), "argus/3-on-a-branch");

    let id = b.issue("Typo");
    b.post(&format!("board/issues/{id}"), json!({ "branch": "feat/y" }));
    let error = b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "work" }));
    assert!(error.contains("repo-a has no branch feat/y"), "{error}");
}

#[test]
fn a_failed_worktree_changes_nothing() {
    let b = Bench::new();
    let repo = b.repo();
    // Git makes the worktree, then this hook makes it fail.
    let hooks = repo.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    common::write_program(
        &hooks.join("post-checkout"),
        "#!/bin/sh\necho 'no checkout today' >&2\nexit 1\n",
    );
    // A user's own setting of the hooks folder must not hide it.
    git(&repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let id = b.issue("Fix");
    let before = b.read(&id);
    let run = format!("board/issues/{id}/run");
    let error = b.refused("POST", &run, json!({ "mode": "work" }));
    assert!(
        error.contains("git could not make a worktree") && error.contains("no checkout today"),
        "{error}"
    );
    assert_eq!(b.read(&id), before);
    assert_eq!(b.calls(), 0, "Codex is not started");
    assert_eq!(git(&repo, &["branch", "--list", "argus/*"]), "");
    assert_eq!(git(&repo, &["worktree", "list"]).lines().count(), 1);
    assert!(!b.host.dir.join("data/worktrees/repo-a/1-fix").exists());

    // A repository without a commit has nothing to check out.
    let empty = b.host.dir.join("empty");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q", "-b", "main"]);
    {
        let mut projects = b.host.projects.lock().unwrap();
        projects[0].root = empty;
        projects[0].default_branch = None;
    }
    let error = b.refused("POST", &run, json!({ "mode": "work" }));
    assert!(error.contains("has no commit yet"), "{error}");
    assert_eq!(b.read(&id), before);
}

#[test]
fn a_failure_is_explained() {
    let b = Bench::new();
    let id = b.issue("Fail");
    let talk = json!({ "mode": "discuss", "message": "x" });
    let error_after = |script: &str| {
        b.behave(script);
        b.run(&id, talk.clone());
        let issue = b.ended(&id);
        assert_eq!(issue["run"]["state"], "failed", "{issue}");
        assert_eq!(issue["run"]["mode"], "discuss");
        issue["run"]["error"].as_str().unwrap().to_string()
    };
    assert_eq!(
        error_after("echo 'log line' >&2\necho 'Not logged in' >&2\nexit 1\n"),
        "Codex is not signed in. Run `codex login` in Terminal, then try again."
    );
    assert_eq!(error_after("exit 3\n"), "Codex ended with exit code 3");
    assert_eq!(error_after("kill -9 $$\n"), "Codex was ended by another program");
    // Its log is no reason, what it says of a conversation that is open elsewhere is one.
    let log = "echo 'ERROR codex_api::endpoint::responses_websocket: failed to connect' >&2\n";
    assert_eq!(
        error_after(&format!("{log}kill -9 $$\n")),
        "Codex was ended by another program"
    );
    let open = "echo 'ERROR codex_core::session: thread-store conflict: thread x already has an active writer' >&2\n\
                echo 'Error: thread/resume: thread x already has an active writer (code -32600)' >&2\nexit 1\n";
    assert_eq!(
        error_after(open),
        "This issue's conversation is open in another Codex. Close it there and try again in a minute."
    );
    assert_eq!(
        error_after(
            "echo '{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}'\n\
             echo '{\"type\":\"turn.failed\",\"error\":{\"message\":\"no credit left\"}}'\necho noise >&2\nexit 1\n"
        ),
        "no credit left"
    );
    assert_eq!(b.read(&id)["session_id"], "thread-1", "stored although the run failed");

    // The thread never read its prompt, so the next run sends all of it again.
    b.behave(ANSWER);
    b.run(&id, talk.clone());
    let issue = b.ended(&id);
    assert_eq!(
        (&issue["run"]["state"], &issue["run"]["error"]),
        (&json!("idle"), &Value::Null)
    );
    assert!(b.called(7).stdin.contains("Issue #1: Fail"));

    // The user deleted the thread: the next run starts another.
    let gone = error_after("echo 'Error: thread/resume: no rollout found for thread id thread-1' >&2\nexit 1\n");
    assert!(gone.contains("run again to start a new one"), "{gone}");
    assert_eq!(b.read(&id)["session_id"], Value::Null);
    b.behave(ANSWER);
    b.run(&id, talk);
    b.ended(&id);
    assert_eq!(b.called(9).args, args("read-only", &b.repo(), &["-"]));
    assert!(b.called(9).stdin.contains("Issue #1: Fail"));
}

/// Settings for Codex, of the user or of a project.
fn settings(folder: &Path, text: &str) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("config.toml"), text).unwrap();
}

/// How Codex 0.180 is called in the main folder: `model` are the options for the model, and
/// `rest` what follows the others.
fn args_of_180(b: &Bench, model: &[&str], rest: &[&str]) -> Vec<String> {
    let mut all = args("read-only", &b.repo(), rest);
    all.splice(6..6, model.iter().map(|s| s.to_string()));
    all
}

#[test]
fn codexs_own_setting_is_the_one_of_now() {
    let b = Bench::new();
    b.codex_is("0.180.0");
    let (home, resume) = (b.host.codex_home(), ["resume", "thread-1", "-"]);
    settings(&home, "model = \"gpt-a\"\nmodel_reasoning_effort = \"low\"\n");
    let id = b.issue("One");
    let own = |id: &str| b.post(&format!("board/issues/{id}"), json!({ "use": null }));

    // A new thread goes by the settings itself.
    b.discuss(&id, "Why?");
    assert_eq!(b.called(1).args, args_of_180(&b, &[], &["-"]));
    b.choose(&id, "codex", "gpt-dear");
    b.discuss(&id, "Make a plan");
    let dear = ["-m", "gpt-dear", "--effort", "high"];
    assert_eq!(b.called(2).args, args_of_180(&b, &dear, &resume));
    // One that goes on keeps what it had last: it is told what the settings name.
    own(&id);
    b.discuss(&id, "And now?");
    assert_eq!(b.called(3).args, args_of_180(&b, &["-m", "gpt-a"], &resume));
    let runs = b.items(&id).into_iter().filter(|item| item["kind"] == "run");
    let shown: Vec<Value> = runs.map(|run| run["use"]["model"].clone()).collect();
    assert_eq!(shown, ["", "gpt-dear", ""], "the Board says what was chosen");
    settings(&home, "model_reasoning_effort = \"low\"\n");
    b.discuss(&id, "And now?");
    assert_eq!(b.called(4).args, args_of_180(&b, &["--effort", "low"], &resume));

    // A project's own settings count more, once Codex trusts the project.
    settings(&b.repo().join(".codex"), "model = \"gpt-p\"\n");
    b.discuss(&id, "And here?");
    assert_eq!(b.called(5).args, args_of_180(&b, &["--effort", "low"], &resume));
    trust(&b, "trusted");
    b.discuss(&id, "And here?");
    assert_eq!(b.called(6).args, args_of_180(&b, &["-m", "gpt-p"], &resume));

    // Nothing names a model any more: only a new thread has the one of Codex. It is told
    // everything, and goes on from there.
    std::fs::remove_dir_all(b.repo().join(".codex")).unwrap();
    b.discuss(&id, "Which one now?");
    let call = b.called(7);
    assert_eq!(call.args, args_of_180(&b, &[], &["-"]));
    for part in ["Issue #1: One", "Make a plan", "Which one now?"] {
        assert!(call.stdin.contains(part), "{part} is missing in {}", call.stdin);
    }
    b.discuss(&id, "And then?");
    let call = b.called(8);
    assert_eq!(call.args, args_of_180(&b, &[], &resume));
    assert_eq!(call.stdin, "Message from the developer:\n\nAnd then?\n");
}

#[test]
fn an_older_codex_goes_by_its_settings_itself() {
    let b = Bench::new();
    b.codex_is("0.177.1");
    settings(&b.host.codex_home(), "model = \"gpt-a\"\n");
    let id = b.issue("One");
    b.choose(&id, "codex", "gpt-dear");
    b.discuss(&id, "Why?");
    b.post(&format!("board/issues/{id}"), json!({ "use": null }));
    b.discuss(&id, "And now?");
    let resume = ["resume", "thread-1", "-"];
    assert_eq!(b.called(2).args, args("read-only", &b.repo(), &resume));
}

#[test]
fn settings_of_a_project_wait_for_trust() {
    for (version, waits) in [("0.168.0", false), ("0.169.0", true)] {
        let b = Bench::new();
        b.codex_is(version);
        let limit = ("model_auto_compact_token_limit".to_string(), json!(150_000));
        *b.host.codex_options.lock().unwrap() = vec![limit];
        std::fs::create_dir(b.repo().join(".codex")).unwrap();
        commit(
            &b.repo(),
            ".codex/config.toml",
            "model_auto_compact_token_limit = 100000\n",
        );
        let id = b.issue("One");
        let work = |n: usize| {
            b.run(&id, json!({ "mode": "work" }));
            b.ended(&id);
            b.called(n)
                .args
                .iter()
                .any(|arg| arg.starts_with("model_auto_compact_token_limit"))
        };
        let notes = || b.talk(&id).into_iter().filter(|row| row.starts_with("note: ")).count();
        // Until 0.168 Codex trusts the project with the first work, and its limit counts then.
        assert_eq!(work(1), waits, "{version}");
        assert_eq!(notes(), usize::from(waits), "{version}");
        // It is said once, and no more when somebody has decided.
        assert!(work(2), "{version}: the fake Codex trusts nothing");
        assert_eq!(notes(), usize::from(waits), "{version}");
        if waits {
            let told = b.talk(&id).into_iter().find(|row| row.starts_with("note: ")).unwrap();
            assert!(told.contains("until you trust the project"), "{told}");
        }
        trust(&b, "trusted");
        assert!(!work(3), "{version}");
        assert_eq!(notes(), usize::from(waits), "{version}");
    }
}

#[test]
fn what_codex_says_beside_its_steps_is_shown_once() {
    let b = Bench::new();
    let id = b.issue("One");
    let say = |event: &str| format!("echo '{event}'\n");
    let done = |item: &str| say(&format!("{{\"type\":\"item.completed\",\"item\":{item}}}"));
    let started = |item: &str| say(&format!("{{\"type\":\"item.started\",\"item\":{item}}}"));
    let script = [
        say(r#"{"type":"thread.started","thread_id":"thread-1"}"#),
        say(r#"{"type":"turn.started"}"#),
        done(r#"{"id":"i0","type":"error","message":"Loaded only 32768 of 42000 bytes from AGENTS.md."}"#),
        done(r#"{"id":"i1","type":"error","message":"`x` is deprecated.","severity":"warning"}"#),
        // From a script Codex starts a search before it says what it looks for.
        started(r#"{"id":"i2","type":"web_search","query":"","action":{"type":"other"}}"#),
        done(r#"{"id":"i2","type":"web_search","query":"python login","action":{"type":"search"}}"#),
        started(r#"{"id":"i3","type":"collab_tool_call","tool":"spawn_agent","prompt":"Look","status":"in_progress"}"#),
        done(r#"{"id":"i3","type":"collab_tool_call","tool":"spawn_agent","prompt":"Look","status":"completed"}"#),
        done(r#"{"id":"i4","type":"agent_message","text":"Fine."}"#),
        say(r#"{"type":"turn.completed","usage":{}}"#),
    ];
    b.behave(&script.concat());
    let done = b.discuss(&id, "Why?");
    assert_eq!(
        (&done["run"]["state"], &done["run"]["error"]),
        (&json!("idle"), &Value::Null)
    );
    let steps = [
        "tool: web_search python login",
        "tool: spawn_agent Look",
        "assistant: Fine.",
    ];
    let first = [
        &[
            "user: Why?",
            "run: discuss",
            "note: Codex says: Loaded only 32768 of 42000 bytes from AGENTS.md.",
        ][..],
        &steps,
    ];
    assert_eq!(b.talk(&id), first.concat());
    assert!(b.items(&id).iter().all(|item| item["ok"] == true));
    b.discuss(&id, "And now?");
    let second = [&["user: And now?", "run: discuss"][..], &steps];
    assert_eq!(b.talk(&id)[first.concat().len()..], second.concat());
}

/// Like Codex, this runs its command in a group of its own (`set -m`), with
/// what Codex does on SIGINT and what both do on SIGTERM.
fn busy(on_interrupt: &str, on_term: &str) -> String {
    format!(
        r#"
trap 'echo INT >> "$call/signals"; {on_interrupt}' INT
trap '{on_term}' TERM
echo '{{"type":"thread.started","thread_id":"thread-1"}}'
echo '{{"type":"turn.started"}}'
set -m
sh -c 'trap "{on_term}" TERM; echo $$ > "$0/inner"; while :; do sleep 0.1; done' "$call" &
set +m
echo $$ > "$call/outer"
while :; do sleep 0.1; done
"#
    )
}

/// The files with the process ids of [`busy`] in its first call, once both run.
fn busy_pids(b: &Bench) -> [PathBuf; 2] {
    let pids = ["outer", "inner"].map(|name| b.host.dir.join("bin/calls/1").join(name));
    let written = |p: &PathBuf| std::fs::read_to_string(p).is_ok_and(|s| s.ends_with('\n'));
    until("both run", || pids.iter().all(written).then_some(()));
    assert!(pids.iter().all(|p| alive(p)));
    pids
}

fn signals(b: &Bench) -> String {
    std::fs::read_to_string(b.host.dir.join("bin/calls/1/signals")).unwrap_or_default()
}

#[test]
fn stop_ends_codex_and_what_it_started() {
    common::default_sigint();
    let b = Bench::new();
    let id = b.issue("Endless");
    // The worst case: it only notes the SIGINT, and ignores SIGTERM like its command.
    b.behave(&busy("", ""));
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    let [outer, inner] = busy_pids(&b);

    let began = Instant::now();
    let stopping = b.post(&format!("board/issues/{id}/stop"), json!({}));
    assert!(began.elapsed() < Duration::from_secs(2), "the caller does not wait");
    assert_eq!(
        (stopping["run"]["state"].as_str(), stopping["run"]["last"].as_str()),
        (Some("running"), Some("Stopping"))
    );
    let stopped = b.ended(&id);
    let took = began.elapsed();
    assert!(
        took >= Duration::from_secs(8),
        "3 s for SIGINT and 5 s for SIGTERM: {took:?}"
    );
    assert_eq!(signals(&b), "INT\n", "interrupted once, and first");
    assert_eq!(
        stopped["run"],
        json!({ "state": "idle", "mode": "discuss", "use": { "provider": "codex", "model": "", "effort": "" },
                "started_at": stopping["run"]["started_at"], "error": null, "last": "Stopped" })
    );
    assert!(!alive(&outer), "Codex is gone");
    assert!(!alive(&inner), "and its command");
    assert_eq!(stopped["session_id"], "thread-1", "the talk can go on");

    // Nothing runs any more: stopping again is no error.
    assert_eq!(b.post(&format!("board/issues/{id}/stop"), json!({})), stopped);
}

#[test]
fn a_codex_that_ends_when_interrupted_is_not_waited_for() {
    common::default_sigint();
    let b = Bench::new();
    let id = b.issue("Endless");
    // It leaves its command behind, which then gets the SIGTERM.
    b.behave(&busy("exit 1", "exit 0"));
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    let [outer, inner] = busy_pids(&b);
    let began = Instant::now();
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    let stopped = b.ended(&id);
    let took = began.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert_eq!(signals(&b), "INT\n");
    assert_eq!(
        (&stopped["run"]["state"], &stopped["run"]["error"]),
        (&json!("idle"), &Value::Null)
    );
    assert!(!alive(&outer) && !alive(&inner));
}

#[test]
fn one_run_per_issue_and_four_at_once() {
    let b = Bench::new();
    b.behave(HANG);
    let ids: Vec<String> = (1..=5).map(|n| b.issue(&format!("Issue {n}"))).collect();
    let talk = json!({ "mode": "discuss", "message": "x" });
    let path = |i: usize, what: &str| format!("board/issues/{}{what}", ids[i]);
    b.run(&ids[0], talk.clone());
    let error = b.refused("POST", &path(0, "/run"), talk.clone());
    assert!(error.contains("already works on this issue"), "{error}");
    let error = b.refused("DELETE", &path(0, ""), Value::Null);
    assert!(error.contains("stop the run first"), "{error}");
    // Its project is not taken out of Argus either while the model works.
    let works_for = |id: &str| b.board.works_for(&*b.host, &["p0".into(), id.into()]).unwrap();
    assert!(works_for("p1") && !works_for("p2"));
    for id in &ids[1..4] {
        b.run(id, talk.clone());
    }
    let error = b.refused("POST", &path(4, "/run"), talk.clone());
    assert!(error.contains("4 runs are active already"), "{error}");
    assert_eq!(b.read(&ids[4])["run"]["state"], "idle");
    // Everything else goes on while Codex works.
    b.post(&path(0, ""), json!({ "title": "Renamed" }));

    b.post(&path(1, "/stop"), json!({}));
    b.ended(&ids[1]);
    b.run(&ids[4], talk);
    until("the thread is stored", || {
        let issue = b.read(&ids[0]);
        (issue["session_id"] == "thread-1" && issue["title"] == "Renamed").then_some(())
    });
    b.delete(&path(1, ""));
}

#[test]
fn closing_the_board_ends_its_runs_in_time_and_starts_no_more() {
    common::default_sigint();
    let b = Bench::new();
    let other = Bench::new();
    let began = Instant::now();
    other.board.close();
    let idle = began.elapsed();

    b.behave(&busy("", ""));
    let id = b.issue("Endless");
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    let [outer, inner] = busy_pids(&b);
    // Also when somebody has just asked for a patient stop.
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    let began = Instant::now();
    b.board.close();
    let took = began.elapsed();
    assert!(!alive(&outer) && !alive(&inner));
    assert!(took < Duration::from_secs(5), "launchd waits no longer: {took:?}");
    assert_eq!(signals(&b), "INT\n");
    assert_eq!(b.read(&id)["run"]["last"], "Stopped");

    let error = b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "plan" }));
    assert!(error.contains("Argus is stopping"), "{error}");
    assert_eq!(b.calls(), 1);
    assert!(idle < Duration::from_millis(500), "nothing ran: {idle:?}");
}

#[test]
fn dropping_the_board_ends_its_runs() {
    let b = Bench::new();
    b.behave(&format!("echo $$ > \"$call/pid\"\n{HANG}"));
    let id = b.issue("Endless");
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    let pid = b.host.dir.join("bin/calls/1/pid");
    until("the thread is stored", || {
        (b.read(&id)["session_id"] == "thread-1").then_some(())
    });
    assert!(alive(&pid));
    let host = b.host.clone();
    drop(b.board);
    assert!(!alive(&pid));
    drop(host);
}

#[test]
fn a_run_that_cannot_start_leaves_no_trace() {
    let b = Bench::new();
    let id = b.issue("One");
    let before = b.read(&id);
    let run = format!("board/issues/{id}/run");
    let talk = json!({ "mode": "discuss", "message": "x" });
    for (body, says) in [
        (json!({ "mode": "discuss" }), "`message` is required"),
        (json!({ "mode": "discuss", "message": " \n" }), "`message` is required"),
        (json!({ "mode": "review" }), "`mode` must be discuss, plan or work"),
        (json!({}), "`mode` must be discuss, plan or work"),
    ] {
        let error = b.refused("POST", &run, body);
        assert!(error.contains(says), "{error}");
    }
    let error = b.refused_from_elsewhere(&run, talk.clone());
    assert!(error.contains("on the computer Argus runs on"), "{error}");
    let error = b.refused("POST", "board/issues/nope/run", talk.clone());
    assert!(error.contains("no such issue"), "{error}");

    // A prompt Codex would refuse: five notes of the longest body and an issue of one.
    let long = "x".repeat(200_000);
    let notes: Vec<Value> = (0..5)
        .map(|n| {
            let body = json!({ "project_id": "p1", "title": format!("Note {n}"), "body": long });
            b.post("board/contexts", body)["id"].clone()
        })
        .collect();
    let body = json!({ "project_id": "p1", "title": "Long", "body": long, "contexts": notes });
    let heavy = b.post("board/issues", body);
    let heavy_id = heavy["id"].as_str().unwrap();
    let error = b.refused(
        "POST",
        &format!("board/issues/{heavy_id}/run"),
        json!({ "mode": "work" }),
    );
    assert!(error.contains("unlink a context"), "{error}");
    assert_eq!(b.read(heavy_id), heavy, "no worktree was made for it");

    // It is there when it is looked at, and gone when it is to run. The look is on
    // a thread of its own, so wait for its end.
    let list = argus_board::Call {
        method: "GET",
        path: "providers",
        query: "",
        body: &Value::Null,
        local: true,
    };
    until("Codex was looked at", || {
        let all = b.host.providers().handle(&list).unwrap();
        let codex = all["providers"].as_array()?.iter().find(|p| p["id"] == "codex")?;
        (codex["state"] == "ready").then_some(())
    });
    let (codex, away) = (b.host.dir.join("bin/codex"), b.host.dir.join("away"));
    std::fs::rename(&codex, &away).unwrap();
    std::fs::create_dir(&codex).unwrap();
    let error = b.refused("POST", &run, talk.clone());
    assert!(error.contains("Codex could not be started"), "{error}");
    std::fs::remove_dir(&codex).unwrap();
    // Another provider would take its place, unless the issue names it.
    let named = b.issue("Two");
    b.choose(&named, "codex", "");
    let error = b.refused("POST", &format!("board/issues/{named}/run"), talk.clone());
    assert!(error.contains("Codex is not installed"), "{error}");
    std::fs::rename(&away, &codex).unwrap();
    assert_eq!(b.read(&id), before);
    assert_eq!(b.talk(&id), [""; 0]);
    assert_eq!(b.calls(), 0);
}

#[test]
fn a_worktree_that_is_gone_stops_only_the_work() {
    let b = Bench::new();
    let id = b.issue("One");
    let path = format!("board/issues/{id}");
    b.run(&id, json!({ "mode": "work" }));
    let worktree = b.ended(&id)["worktree"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(&worktree).unwrap();
    // It is merged, say: what is asked now is about the project.
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    assert_eq!(b.ended(&id)["worktree"], json!(worktree));
    b.run(&id, json!({ "mode": "plan" }));
    b.ended(&id);
    for n in [2, 3] {
        assert_eq!(b.called(n).cwd, b.repo());
    }
    assert_eq!(b.host.briefs_asked.lock().unwrap().len(), 1);
    let work = json!({ "mode": "work" });
    let error = b.refused("POST", &format!("{path}/run"), work.clone());
    assert!(
        error.contains("there is no folder") && error.contains("clear it"),
        "{error}"
    );
    b.post(&path, json!({ "worktree": null }));
    b.run(&id, work);
    let again = b.ended(&id);
    assert_eq!(
        (&again["run"]["state"], &again["branch"]),
        (&json!("idle"), &json!("argus/1-one-2"))
    );
    assert_eq!(json!(b.called(4).cwd), again["worktree"]);
}

#[test]
fn work_never_happens_in_the_projects_own_folder() {
    let b = Bench::new();
    let id = b.issue("One");
    let path = format!("board/issues/{id}");
    b.post(&path, json!({ "worktree": b.repo() }));
    let error = b.refused("POST", &format!("{path}/run"), json!({ "mode": "work" }));
    assert!(error.contains("is the main folder of repo-a"), "{error}");
    assert_eq!((b.calls(), &b.read(&id)["status"]), (0, &json!("backlog")));
    b.discuss(&id, "Why?");
    assert_eq!(b.called(1).cwd, b.repo());
}

#[test]
fn a_run_stopped_before_it_starts_never_starts() {
    let b = Bench::new();
    let (repo, dir) = (b.repo(), b.host.dir.clone());
    let hooks = repo.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let wait = format!(
        "#!/bin/sh\n: > '{0}/making'\nwhile [ ! -e '{0}/go' ]; do sleep 0.02; done\n",
        dir.display()
    );
    common::write_program(&hooks.join("post-checkout"), &wait);
    git(&repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let id = b.issue("One");
    let path = format!("board/issues/{id}");
    let error = std::thread::scope(|s| {
        let run = s.spawn(|| b.refused("POST", &format!("{path}/run"), json!({ "mode": "work" })));
        until("the worktree is being made", || {
            dir.join("making").exists().then_some(())
        });
        let stopping = b.post(&format!("{path}/stop"), json!({}));
        assert_eq!(stopping["run"]["last"], "Stopping");
        std::fs::write(dir.join("go"), "").unwrap();
        run.join().unwrap()
    });
    assert!(error.contains("stopped before it started"), "{error}");
    let issue = b.read(&id);
    assert_eq!(
        (&issue["status"], &issue["run"]["state"]),
        (&json!("backlog"), &json!("idle"))
    );
    assert_eq!((b.calls(), b.talk(&id)), (0, Vec::new()));
    // The worktree is there for the next start.
    b.run(&id, json!({ "mode": "work" }));
    assert_eq!(b.ended(&id)["worktree"], issue["worktree"]);
}
