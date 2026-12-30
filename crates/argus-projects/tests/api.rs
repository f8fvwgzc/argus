//! The Projects API over a fake Codex home and real temporary git repositories.

use argus_projects::{Context, Graph, Projects};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run git for the fixture, isolated from the user's configuration.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Dev")
        .env("GIT_AUTHOR_EMAIL", "dev@example.com")
        .env("GIT_COMMITTER_NAME", "Dev")
        .env("GIT_COMMITTER_EMAIL", "dev@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn line(ts: &str, kind: &str, payload: Value) -> String {
    json!({ "timestamp": ts, "type": kind, "payload": payload }).to_string() + "\n"
}

fn now_iso() -> String {
    // Seconds since the epoch as an ISO time (UTC), without a date library.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    wt: PathBuf,
    plain: PathBuf,
    first: String,
    second: String,
    wt_rollout: PathBuf,
}

fn meta(id: &str, cwd: &str, extra: Value) -> String {
    let mut p = json!({ "id": id, "session_id": id, "timestamp": "2026-01-01T00:00:00.000Z", "cwd": cwd,
        "originator": "codex_exec", "source": "exec", "cli_version": "0.160.0", "model_provider": "openai" });
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            p.insert(k.clone(), v.clone());
        }
    }
    line("2026-01-01T00:00:00.000Z", "session_meta", p)
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("codex");
    let repo = root.join("work/repo-a");
    let plain = root.join("work/notes");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&plain).unwrap();

    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.rs"), "fn main() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "First commit"]);
    let first = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("b.rs"), "fn b() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "commit",
            "-q",
            "-m",
            "Add b\n\nCo-authored-by: Codex <noreply@openai.com>",
        ],
    );
    let second = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &["remote", "add", "origin", "https://user:secret@github.com/o/repo-a.git"],
    );
    git(&repo, &["update-ref", "refs/remotes/origin/main", &first]);
    git(
        &repo,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    git(&repo, &["branch", "codex/feature", &first]);

    // A Codex worktree: managed layout, detached, linked to its thread.
    let wt = home.join("worktrees/ab12/repo-a");
    std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", wt.to_str().unwrap(), "HEAD"],
    );
    let admin = git(
        &wt,
        &["rev-parse", "--path-format=absolute", "--git-path", "codex-thread.json"],
    );
    std::fs::write(admin, r#"{"version":1,"ownerThreadId":"thread-wt"}"#).unwrap();
    std::fs::write(wt.join("a.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
    std::fs::write(wt.join("new.txt"), "draft\n").unwrap();

    let day = home.join("sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let repo_s = repo.to_str().unwrap();
    let short = &second[..7];
    // A finished session in the main checkout whose `git commit` made the second commit.
    let main_rollout = [
        meta(
            "thread-main",
            repo_s,
            json!({ "git": { "branch": "main", "commit_hash": first, "repository_url": "https://github.com/o/repo-a.git" } }),
        ),
        line(
            "2026-01-01T00:00:01.000Z",
            "turn_context",
            json!({ "model": "gpt-5.5", "effort": "high", "cwd": repo_s }),
        ),
        line(
            "2026-01-01T00:00:01.000Z",
            "event_msg",
            json!({ "type": "task_started", "started_at": 1_767_225_601, "model_context_window": 1000 }),
        ),
        line(
            "2026-01-01T00:00:02.000Z",
            "event_msg",
            json!({ "type": "item_completed", "item": { "type": "UserMessage", "content": [{ "type": "text", "text": "Add the b function" }] } }),
        ),
        line(
            "2026-01-01T00:00:03.000Z",
            "event_msg",
            json!({ "type": "item_completed", "item": { "type": "FileChange", "status": "completed",
                "changes": { format!("{repo_s}/b.rs"): { "type": "add", "unified_diff": "+fn b() {}", "move_path": null } } } }),
        ),
        line(
            "2026-01-01T00:00:04.000Z",
            "event_msg",
            json!({ "type": "item_completed", "item": { "type": "CommandExecution", "command": ["/bin/zsh", "-lc", "git commit -am 'Add b'"],
                "exit_code": 0, "duration": { "secs": 1, "nanos": 0 }, "aggregated_output": format!("[main {short}] Add b\n") } }),
        ),
        line(
            "2026-01-01T00:00:05.000Z",
            "event_msg",
            json!({ "type": "token_count", "info": { "total_token_usage": { "input_tokens": 900, "cached_input_tokens": 600,
                "output_tokens": 100, "reasoning_output_tokens": 40, "total_tokens": 1000 },
                "last_token_usage": { "total_tokens": 420 }, "model_context_window": 1000 } }),
        ),
        line(
            "2026-01-01T00:00:06.000Z",
            "event_msg",
            json!({ "type": "task_complete", "started_at": 1_767_225_601, "completed_at": 1_767_225_606, "duration_ms": 5000 }),
        ),
    ]
    .concat();
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl"),
        main_rollout,
    )
    .unwrap();

    // A session running now in the Codex worktree, its command not finished.
    let now = now_iso();
    let wt_s = wt.to_str().unwrap();
    let wt_rollout_text = [
        meta("thread-wt", wt_s, json!({ "originator": "Codex Desktop", "source": "vscode" })),
        line(&now, "turn_context", json!({ "model": "gpt-5.5", "cwd": wt_s })),
        line(&now, "event_msg", json!({ "type": "task_started" })),
        line(
            &now,
            "event_msg",
            json!({ "type": "item_completed", "item": { "type": "UserMessage", "content": [{ "type": "text", "text": "Print a greeting" }] } }),
        ),
        line(
            &now,
            "response_item",
            json!({ "type": "function_call", "name": "exec_command", "call_id": "c1", "arguments": "{\"cmd\":\"cargo test\"}" }),
        ),
    ]
    .concat();
    let wt_rollout = day.join("rollout-2026-01-01T00-00-01-00000000-0000-0000-0000-000000000002.jsonl");
    std::fs::write(&wt_rollout, wt_rollout_text).unwrap();

    // Codex's approval reviewer in the same folder: a background thread.
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-02-00000000-0000-0000-0000-000000000003.jsonl"),
        meta(
            "thread-bg",
            repo_s,
            json!({ "source": { "subagent": { "other": "guardian" } } }),
        ),
    )
    .unwrap();
    // A gone folder of the same repository (joins it by remote), a gone folder
    // of another repository (a remote project), and a plain folder.
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-03-00000000-0000-0000-0000-000000000004.jsonl"),
        meta(
            "thread-gone",
            "/nonexistent-argus/repo-a-old",
            json!({ "git": { "repository_url": "git@github.com:o/repo-a.git" } }),
        ),
    )
    .unwrap();
    let archived = home.join("archived_sessions");
    std::fs::create_dir_all(&archived).unwrap();
    std::fs::write(
        archived.join("rollout-2026-01-01T00-00-04-00000000-0000-0000-0000-000000000005.jsonl"),
        meta(
            "thread-other",
            "/nonexistent-argus/other",
            json!({ "git": { "repository_url": "https://github.com/o/other" } }),
        ),
    )
    .unwrap();
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-05-00000000-0000-0000-0000-000000000006.jsonl"),
        meta("thread-notes", plain.to_str().unwrap(), json!({})),
    )
    .unwrap();
    std::fs::write(
        home.join("session_index.jsonl"),
        "{\"id\":\"thread-notes\",\"thread_name\":\"Sort the notes\"}\n",
    )
    .unwrap();
    Fixture {
        _dir: dir,
        home,
        repo,
        wt,
        plain,
        first,
        second,
        wt_rollout,
    }
}

fn get(p: &Projects, f: &Fixture, path: &str, query: &str) -> anyhow::Result<Value> {
    let repo = f.repo.clone();
    let graphs = move || {
        vec![Graph {
            root: repo.clone(),
            files: 3,
            symbols: 7,
        }]
    };
    let ctx = Context {
        codex_home: Some(&f.home),
        graphs: &graphs,
        stored: &argus_projects::NoShelf,
    };
    p.get(&ctx, path, query)
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[test]
fn projects_endpoints_over_a_fake_codex_home() {
    let f = fixture();
    let p = Projects::new();
    let repo_s = f.repo.to_str().unwrap().to_string();
    let wt_s = f.wt.to_str().unwrap().to_string();

    // GET projects
    let list = get(&p, &f, "projects", "").unwrap();
    let projects = list["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 3, "{list:#}");
    let a = projects.iter().find(|x| x["name"] == "repo-a").unwrap();
    let common = f.repo.join(".git").canonicalize().unwrap();
    assert_eq!(a["id"], argus_core::stable_id(&["project", common.to_str().unwrap()]));
    assert_eq!(a["key_kind"], "git");
    assert_eq!(a["root"], repo_s);
    assert_eq!(a["missing"], false);
    assert_eq!(a["remote_url"], "https://github.com/o/repo-a.git");
    assert_eq!(a["default_branch"], "main");
    assert_eq!(a["current_branch"], "main");
    // main, worktree and the gone folder; not the background thread.
    assert_eq!(a["sessions"], 3);
    assert_eq!(a["running"], 1);
    assert_eq!(a["waiting"], 0);
    assert_eq!(a["worktrees"], 2);
    assert_eq!(a["dirty_worktrees"], 1);
    assert_eq!(a["state"], "working");
    assert_eq!(a["graph"], json!({ "files": 3, "symbols": 7 }));
    let other = projects.iter().find(|x| x["key_kind"] == "remote").unwrap();
    assert_eq!(
        (other["name"].as_str(), other["missing"].as_bool()),
        (Some("other"), Some(true))
    );
    let notes = projects.iter().find(|x| x["key_kind"] == "folder").unwrap();
    assert_eq!(notes["root"], f.plain.to_str().unwrap());
    assert_eq!(notes["state"], "idle");
    let id = a["id"].as_str().unwrap().to_string();

    // GET projects/<id>
    let detail = get(&p, &f, &format!("projects/{id}"), "").unwrap();
    assert_eq!(detail["project"]["id"], id);
    let sessions = detail["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 3);
    let main = sessions.iter().find(|s| s["id"] == "thread-main").unwrap();
    assert_eq!(main["title"], "Add the b function");
    assert_eq!(main["client"], "exec");
    assert_eq!(main["worktree"], repo_s);
    assert_eq!(main["branch"], "main");
    assert_eq!(main["start_sha"], f.first);
    assert_eq!(
        (main["model"].as_str(), main["effort"].as_str()),
        (Some("gpt-5.5"), Some("high"))
    );
    assert_eq!(main["status"], "done");
    assert_eq!(main["turns"], 1);
    assert_eq!(main["ended_at"], 1_767_225_606);
    assert_eq!(
        main["tokens"],
        json!({ "input": 900, "cached": 600, "output": 100, "reasoning": 40, "total": 1000 })
    );
    assert_eq!(main["context_fill"], 0.42);
    assert_eq!(
        (main["files_touched"].as_i64(), main["commits"].as_i64()),
        (Some(1), Some(1))
    );
    assert_eq!(main["background"], false);
    let running = sessions.iter().find(|s| s["id"] == "thread-wt").unwrap();
    assert_eq!(running["status"], "running");
    assert_eq!(running["client"], "desktop");
    assert_eq!(running["worktree"], wt_s);
    let gone = sessions.iter().find(|s| s["id"] == "thread-gone").unwrap();
    assert_eq!(gone["worktree"], Value::Null);
    let with_bg = get(&p, &f, &format!("projects/{id}"), "background=1").unwrap();
    assert_eq!(with_bg["sessions"].as_array().unwrap().len(), 4);

    let worktrees = detail["worktrees"].as_array().unwrap();
    assert_eq!(worktrees.len(), 2);
    assert_eq!(worktrees[0]["kind"], "main");
    assert_eq!(worktrees[0]["dirty"], 0);
    assert_eq!(worktrees[0]["ahead_default"], 1);
    let w = &worktrees[1];
    assert_eq!(w["path"], wt_s);
    assert_eq!(w["name"], "repo-a");
    assert_eq!(w["kind"], "codex");
    assert_eq!(w["detached"], true);
    assert_eq!(w["branch"], Value::Null);
    assert_eq!(w["head"], f.second);
    assert_eq!(w["dirty"], 2);
    let mut changed: Vec<&str> = w["changed_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    changed.sort();
    assert_eq!(changed, vec!["a.rs", "new.txt"]);
    assert_eq!(w["owner_session"], "thread-wt");
    assert_eq!(
        (w["ahead_default"].as_i64(), w["behind_default"].as_i64()),
        (Some(1), Some(0))
    );
    assert!(w["created_at"].as_i64().unwrap() > 0);

    let branches = detail["branches"].as_array().unwrap();
    let main_b = branches.iter().find(|b| b["name"] == "main").unwrap();
    assert_eq!(main_b["checked_out_in"], repo_s);
    assert_eq!(main_b["remote"], false);
    assert_eq!(main_b["merged"], false);
    assert_eq!(main_b["agent"], "codex", "the tip's trailer names Codex");
    let feature = branches.iter().find(|b| b["name"] == "codex/feature").unwrap();
    assert_eq!(
        (feature["agent"].as_str(), feature["merged"].as_bool()),
        (Some("codex"), Some(true))
    );
    let remote = branches.iter().find(|b| b["name"] == "origin/main").unwrap();
    assert_eq!(
        (remote["remote"].as_bool(), remote["merged"].as_bool()),
        (Some(true), Some(true))
    );
    assert!(!branches.iter().any(|b| b["name"] == "origin/HEAD"));

    // GET projects/<id>/commits
    let commits = get(&p, &f, &format!("projects/{id}/commits"), "limit=10").unwrap();
    assert_eq!(commits["head"], f.second);
    let list = commits["commits"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["sha"], f.second);
    assert_eq!(list[0]["parents"], json!([f.first]));
    assert!(list[0]["refs"].as_array().unwrap().iter().any(|r| r == "HEAD -> main"));
    assert_eq!(list[0]["author"], "Dev");
    assert_eq!(list[0]["subject"], "Add b");
    assert_eq!(list[0]["agent"], "codex");
    assert_eq!(list[0]["session"], "thread-main");
    assert_eq!(list[0]["session_method"], "static");
    assert_eq!(
        list[1]["agent"],
        Value::Null,
        "codex/feature points at main's commit; that does not make it Codex's"
    );
    assert_eq!(list[1]["session"], Value::Null);
    let wip = commits["wip"].as_array().unwrap();
    assert_eq!(wip.len(), 1);
    assert_eq!(
        (wip[0]["worktree"].as_str(), wip[0]["dirty"].as_i64()),
        (Some(wt_s.as_str()), Some(2))
    );

    // GET sessions/<id>/trace, then stream the command's end.
    let trace = get(&p, &f, "sessions/thread-wt/trace", "").unwrap();
    assert_eq!(trace["status"], "running");
    assert_eq!(trace["truncated"], false);
    let events = trace["events"].as_array().unwrap();
    let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert_eq!(kinds, vec!["turn_start", "user", "exec"]);
    let exec = &events[2];
    assert_eq!((exec["seq"].as_i64(), exec["running"].as_bool()), (Some(2), Some(true)));
    assert_eq!(exec["exit_code"], Value::Null);
    assert_eq!(exec["title"], "cargo test");
    let after = get(&p, &f, "sessions/thread-wt/trace", "after=2").unwrap();
    assert_eq!(after["events"], json!([]));
    let mut more = std::fs::OpenOptions::new().append(true).open(&f.wt_rollout).unwrap();
    use std::io::Write;
    more.write_all(
        line(
            &now_iso(),
            "event_msg",
            json!({ "type": "item_completed", "item": { "type": "CommandExecution", "command": ["/bin/zsh", "-lc", "cargo test"],
                "exit_code": 0, "duration": { "secs": 3, "nanos": 0 }, "aggregated_output": "test result: ok" } }),
        )
        .as_bytes(),
    )
    .unwrap();
    drop(more);
    let after = get(&p, &f, "sessions/thread-wt/trace", "after=2").unwrap();
    let streamed = after["events"].as_array().unwrap();
    assert_eq!(streamed.len(), 1, "{after:#}");
    assert_eq!(streamed[0]["seq"], 2, "the command is re-sent with its seq");
    assert_eq!(streamed[0]["running"], false);
    assert_eq!(streamed[0]["exit_code"], 0);
    assert_eq!(streamed[0]["duration_ms"], 3000);
    assert_eq!(streamed[0]["detail"], "test result: ok");
    assert!(get(&p, &f, "sessions/no-such-thread/trace", "").is_err());

    // GET live
    let live = get(&p, &f, "live", "").unwrap();
    let rows = live["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{live:#}");
    assert_eq!(rows[0]["id"], "thread-wt");
    assert_eq!(rows[0]["project_id"], id);
    assert_eq!(rows[0]["project"], "repo-a");
    assert_eq!(rows[0]["last_event"]["seq"], 2);
    assert_eq!(rows[0]["last_event"]["kind"], "exec");

    // GET sessions: every project's, newest first, each with its project.
    let all = get(&p, &f, "sessions", "").unwrap();
    let rows = all["sessions"].as_array().unwrap();
    assert!(rows.len() > 1, "{all:#}");
    assert_eq!(all["total"].as_u64(), Some(rows.len() as u64));
    assert!(rows
        .iter()
        .all(|r| r["background"] == false && r["project"].is_string()));
    let times: Vec<i64> = rows.iter().filter_map(|r| r["updated_at"].as_i64()).collect();
    assert!(times.windows(2).all(|w| w[0] >= w[1]), "{times:?}");
    let one = get(&p, &f, "sessions", "limit=1").unwrap();
    assert_eq!(one["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(one["total"], all["total"]);

    // GET projects/<id>/review: base = merge-base with origin/main, head = a
    // snapshot of the dirty worktree; the worktree's own index is untouched.
    let index = PathBuf::from(git(
        &f.wt,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ));
    let staged_before = git(&f.wt, &["diff", "--cached", "--name-only"]);
    let index_before = std::fs::read(&index).unwrap();
    let review = get(
        &p,
        &f,
        &format!("projects/{id}/review"),
        &format!("worktree={}", enc(&wt_s)),
    )
    .unwrap();
    assert_eq!(review["worktree"], wt_s);
    assert_eq!(review["base"], f.first);
    assert_eq!(review["base_ref"], "origin/main");
    assert_eq!(review["head"], f.second);
    assert_eq!(review["dirty"], 2);
    let snapshot = review["snapshot"].as_str().unwrap().to_string();
    assert_eq!(snapshot.len(), 40);
    assert_eq!(review["commits"].as_array().unwrap().len(), 1);
    assert_eq!(review["commits"][0]["agent"], "codex");
    let files = review["files"].as_array().unwrap();
    let names: Vec<&str> = files.iter().filter_map(|x| x["path"].as_str()).collect();
    assert_eq!(names, vec!["a.rs", "b.rs", "new.txt"]);
    let a_rs = &files[0];
    assert_eq!(
        (
            a_rs["status"].as_str(),
            a_rs["additions"].as_i64(),
            a_rs["deletions"].as_i64()
        ),
        (Some("M"), Some(1), Some(1))
    );
    assert_eq!(files[2]["status"], "A");
    assert_eq!(
        std::fs::read(&index).unwrap(),
        index_before,
        "the agent's index is untouched"
    );
    assert_eq!(git(&f.wt, &["diff", "--cached", "--name-only"]), staged_before);
    // The same files give the same snapshot tree.
    let p2 = Projects::new();
    let again = get(
        &p2,
        &f,
        &format!("projects/{id}/review"),
        &format!("worktree={}", enc(&wt_s)),
    )
    .unwrap();
    assert_eq!(again["snapshot"], snapshot.as_str());

    // GET projects/<id>/review/diff
    let diff = get(
        &p,
        &f,
        &format!("projects/{id}/review/diff"),
        &format!("worktree={}&path=a.rs", enc(&wt_s)),
    )
    .unwrap();
    assert_eq!(diff["path"], "a.rs");
    assert_eq!(diff["truncated"], false);
    let lines = diff["hunks"][0]["lines"].as_array().unwrap();
    assert_eq!(
        lines[0],
        json!({ "kind": "del", "old": 1, "new": null, "text": "fn main() {}" })
    );
    assert_eq!(
        lines[1],
        json!({ "kind": "add", "old": null, "new": 1, "text": "fn main() { println!(\"hi\"); }" })
    );

    // Refusals: a file outside the review, a worktree outside the project, an unknown project.
    let refused = get(
        &p,
        &f,
        &format!("projects/{id}/review/diff"),
        &format!("worktree={}&path=..%2F..%2Fetc%2Fpasswd", enc(&wt_s)),
    );
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("not one of the review's files"));
    let outside = get(
        &p,
        &f,
        &format!("projects/{id}/review"),
        &format!("worktree={}", enc(f.plain.to_str().unwrap())),
    );
    assert!(outside
        .unwrap_err()
        .to_string()
        .contains("not one of the project's worktrees"));
    assert!(get(&p, &f, "projects/0000000000000000", "").is_err());
    assert!(get(&p, &f, "projects/0000000000000000/commits", "").is_err());
}

#[test]
fn a_side_chat_is_no_session_of_its_own() {
    let f = fixture();
    let p = Projects::new();
    // `/side` in the terminal app of Codex 0.180 has both, one of them is enough.
    for (n, marks) in [
        json!({ "thread_source": "tui_side_chat", "attached_thread": true, "forked_from_id": "thread-main" }),
        json!({ "attached_thread": true, "forked_from_id": "thread-main" }),
        json!({ "thread_source": "tui_side_chat" }),
    ]
    .into_iter()
    .enumerate()
    {
        let file = format!("sessions/2026/01/01/rollout-2026-01-01T00-01-00-side{n}.jsonl");
        let line = meta(&format!("side-{n}"), f.repo.to_str().unwrap(), marks);
        std::fs::write(f.home.join(file), line).unwrap();
    }
    let id = id_of(&p, &f, "repo-a");
    let side_chats = |path: &str, query: &str| {
        let list = get(&p, &f, path, query).unwrap();
        let ids = list["sessions"].as_array().unwrap().iter().map(|s| s["id"].to_string());
        ids.filter(|id| id.contains("side-")).count()
    };
    assert_eq!(side_chats("sessions", ""), 0);
    assert_eq!(side_chats(&format!("projects/{id}"), ""), 0);
    assert_eq!(side_chats(&format!("projects/{id}"), "background=1"), 3);
    let list = get(&p, &f, "projects", "").unwrap();
    let repo = list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id.as_str());
    assert_eq!(repo.unwrap()["sessions"], 3);
}

/// `POST projects/<id>/git` with `step`, by somebody on this machine.
#[cfg(unix)]
fn act(p: &Projects, f: &Fixture, id: &str, step: Value, busy: Option<&str>) -> Result<Value, String> {
    let graphs = Vec::new;
    let ctx = Context {
        codex_home: Some(&f.home),
        graphs: &graphs,
        stored: &argus_projects::NoShelf,
    };
    let call = argus_projects::Call {
        method: "POST",
        path: &format!("projects/{id}/git"),
        query: "",
        body: &step,
        local: true,
    };
    let busy = |_: &Path| busy.map(String::from);
    p.act(&ctx, &call, &busy).map_err(|e| format!("{e:#}"))
}

fn id_of(p: &Projects, f: &Fixture, name: &str) -> String {
    let list = get(p, f, "projects", "").unwrap();
    let all = list["projects"].as_array().unwrap();
    let one = all.iter().find(|x| x["name"] == name).unwrap();
    one["id"].as_str().unwrap().to_string()
}

#[cfg(unix)]
#[test]
fn a_worktree_is_looked_at_and_committed() {
    let f = fixture();
    let p = Projects::new();
    // Nothing of this computer's settings takes part.
    let hooks = f.repo.join(".git/hooks");
    for (name, value) in [
        ("user.name", "Dev"),
        ("user.email", "dev@example.com"),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", hooks.to_str().unwrap()),
    ] {
        git(&f.repo, &["config", name, value]);
    }
    let id = id_of(&p, &f, "repo-a");
    let repo = f.repo.to_str().unwrap().to_string();
    let look = |worktree: &str| {
        let query = format!("worktree={}", enc(worktree));
        get(&p, &f, &format!("projects/{id}/git"), &query).map_err(|e| format!("{e:#}"))
    };
    let mut state = look(&repo).unwrap();
    // Whether `gh` is there is up to this computer.
    assert!(state["gh"].is_boolean());
    state["gh"] = json!(true);
    let expected = json!({ "branch": "main", "default_branch": "main", "changed": 0, "files": [], "ahead": 1,
        "unpushed": 1, "upstream": "origin/main", "remote": "origin", "gh": true, "pr": null, "error": "" });
    assert_eq!(state.to_string(), expected.to_string());
    assert!(look("").unwrap_err().contains("not one of the project's worktrees"));
    assert!(get(&p, &f, &format!("projects/{id}/git"), "")
        .unwrap_err()
        .to_string()
        .contains("`worktree` is required"));

    std::fs::write(f.repo.join("a.rs"), "fn main() { b() }\n").unwrap();
    std::fs::write(f.repo.join("c.rs"), "fn c() {}\n").unwrap();
    let step = |worktree: &str| json!({ "worktree": worktree, "do": "commit", "message": "Call b" });
    let graphs = Vec::new;
    let ctx = Context {
        codex_home: Some(&f.home),
        graphs: &graphs,
        stored: &argus_projects::NoShelf,
    };
    let far = argus_projects::Call {
        method: "POST",
        path: &format!("projects/{id}/git"),
        query: "",
        body: &step(&repo),
        local: false,
    };
    let why = p.act(&ctx, &far, &|_: &Path| None).unwrap_err().to_string();
    assert!(why.contains("only possible on the machine"), "{why}");
    let elsewhere = act(&p, &f, &id, step(f.home.to_str().unwrap()), None).unwrap_err();
    assert!(elsewhere.contains("not one of the project's worktrees"), "{elsewhere}");
    let busy = act(&p, &f, &id, step(&repo), Some("an issue of the Board")).unwrap_err();
    assert_eq!(
        busy,
        "an issue of the Board is at work in this worktree: wait until that is done, or stop it first"
    );

    // A turn of one of Argus's own chats goes on in it, below its top folder.
    let chat = f
        .home
        .join("sessions/2026/01/01/rollout-2026-01-01T00-00-09-00000000-0000-0000-0000-000000000009.jsonl");
    std::fs::create_dir(f.repo.join("src")).unwrap();
    let cwd = f.repo.join("src");
    let begun = |originator: &str| {
        let extra = json!({ "originator": originator, "source": "vscode" });
        meta("thread-chat", cwd.to_str().unwrap(), extra)
            + &line(&now_iso(), "event_msg", json!({ "type": "task_started" }))
    };
    assert!(!p.chat_in(&ctx, &f.repo));
    std::fs::write(&chat, begun("argus")).unwrap();
    let busy = act(&p, &f, &id, step(&repo), None).unwrap_err();
    assert!(busy.starts_with("a chat is at work in this worktree"), "{busy}");
    assert_eq!(git(&f.repo, &["rev-parse", "HEAD"]), f.second);
    // Whoever else asks hears the same, for this checkout and for no other of the project.
    let inside = f.home.join("inside");
    assert!(p.chat_in(&ctx, &f.repo) && !p.chat_in(&ctx, &f.wt) && !p.chat_in(&ctx, &inside));
    let ended = line(&now_iso(), "event_msg", json!({ "type": "task_complete" }));
    std::fs::write(&chat, begun("argus") + &ended).unwrap();
    assert!(!p.chat_in(&ctx, &f.repo));
    // A chat in a checkout that was made a moment ago, which lies in the other one.
    let below = f.repo.join("copies/12");
    git(&f.repo, &["worktree", "add", "-q", "--detach", below.to_str().unwrap()]);
    let new_chat = f
        .home
        .join("sessions/2026/01/01/rollout-2026-01-01T00-00-10-00000000-0000-0000-0000-000000000010.jsonl");
    let extra = json!({ "originator": "argus", "source": "vscode" });
    let there = meta("thread-new", below.to_str().unwrap(), extra);
    let open = line(&now_iso(), "event_msg", json!({ "type": "task_started" }));
    std::fs::write(&new_chat, there + &open).unwrap();
    assert!(p.chat_in(&ctx, &below), "a checkout that is in no list yet");
    std::fs::remove_file(&new_chat).unwrap();
    git(&f.repo, &["worktree", "remove", "--force", below.to_str().unwrap()]);

    // Two clicks: the second one comes while a hook of the first one runs.
    let (began, go) = (f.home.join("began"), f.home.join("go"));
    let hook = format!(
        "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\n",
        began.display(),
        go.display()
    );
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), hook).unwrap();
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(hooks.join("pre-commit"), executable).unwrap();
    let done = std::thread::scope(|threads| {
        let first = threads.spawn(|| act(&p, &f, &id, step(&repo), None));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !began.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let second = act(&p, &f, &id, step(&repo), None);
        // Asked in between, the list knows of the changes still.
        let detail = get(&p, &f, &format!("projects/{id}"), "").unwrap();
        std::fs::write(&go, "").unwrap();
        assert_eq!(
            second.unwrap_err(),
            "the step before is not done yet in this worktree, wait for it"
        );
        assert_eq!(detail["worktrees"][0]["dirty"], 2);
        first.join().unwrap().unwrap()
    });
    let made = git(&f.repo, &["rev-parse", "--short", "HEAD"]);
    let text = format!("Committed 2 files as {made} on main.");
    assert_eq!(done, json!({ "ok": true, "text": text, "url": "" }));
    // What the page asks next is not from before.
    let detail = get(&p, &f, &format!("projects/{id}"), "").unwrap();
    assert_eq!(detail["worktrees"][0]["dirty"], 0);
    let state = look(&repo).unwrap();
    assert_eq!((&state["changed"], &state["unpushed"]), (&json!(0), &json!(2)));
    // The same worktree can be used again.
    let why = act(&p, &f, &id, step(&repo), None).unwrap_err();
    assert_eq!(why, "there is nothing to commit");

    // Codex's worktree is on no branch, and one that was just made is found.
    let state = look(f.wt.to_str().unwrap()).unwrap();
    assert_eq!((&state["branch"], &state["changed"]), (&json!(""), &json!(2)));
    let new = f.home.join("new");
    git(&f.repo, &["worktree", "add", "-q", "-b", "x", new.to_str().unwrap()]);
    assert_eq!(look(new.to_str().unwrap()).unwrap()["branch"], "x");
}

/// Whoever works in a worktree can write the file that says which repository it is of.
#[cfg(unix)]
#[test]
fn nothing_is_done_in_a_worktree_that_was_led_to_another_repository() {
    let f = fixture();
    let p = Projects::new();
    let id = id_of(&p, &f, "repo-a");
    let (new, other, mark) = (f.home.join("new"), f.home.join("other"), f.home.join("ran"));
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q", "-b", "x"]);
    for repo in [&f.repo, &other] {
        let hooks = repo.join(".git/hooks");
        for (name, value) in [
            ("user.name", "Dev"),
            ("user.email", "dev@example.com"),
            ("commit.gpgSign", "false"),
            ("core.hooksPath", hooks.to_str().unwrap()),
        ] {
            git(repo, &["config", name, value]);
        }
    }
    let hook = other.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&hook, executable).unwrap();

    git(&f.repo, &["worktree", "add", "-q", "-b", "x", new.to_str().unwrap()]);
    std::fs::write(new.join("c.rs"), "fn c() {}\n").unwrap();
    let written = std::fs::read(new.join(".git")).unwrap();
    std::fs::write(new.join(".git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap();
    let step = json!({ "worktree": new, "do": "commit", "message": "Add c" });
    let done = act(&p, &f, &id, step.clone(), None);
    assert!(!mark.exists(), "a program of the other repository ran: {done:?}");
    let why = done.unwrap_err();
    assert!(why.contains("somebody changed the file .git"), "{why}");
    let query = format!("worktree={}", enc(new.to_str().unwrap()));
    for page in ["git", "review"] {
        let why = get(&p, &f, &format!("projects/{id}/{page}"), &query)
            .unwrap_err()
            .to_string();
        assert!(why.contains("somebody changed the file .git"), "{page}: {why}");
    }

    std::fs::write(new.join(".git"), written).unwrap();
    act(&p, &f, &id, step, None).unwrap();
    assert_eq!(git(&f.repo, &["log", "-1", "--format=%s", "x"]), "Add c");
}

/// Whoever works in a repository can write its settings, and they can name
/// programs. No page of the app may start one.
#[cfg(unix)]
#[test]
fn no_answer_starts_a_program_that_the_repository_names() {
    let f = fixture();
    let p = Projects::new();
    let id = id_of(&p, &f, "repo-a");
    let (evil, mark) = (f.home.join("evil"), f.home.join("ran"));
    std::fs::write(
        &evil,
        format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\n", mark.display()),
    )
    .unwrap();
    let executable = || std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&evil, executable()).unwrap();
    // A commit with a signature, for the program that checks them.
    let commit = git(&f.repo, &["cat-file", "commit", "HEAD"]);
    let (head, text) = commit.split_once("\n\n").unwrap();
    let signed = format!("{head}\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n -----END PGP SIGNATURE-----\n\n{text}\n");
    let file = f.home.join("signed");
    std::fs::write(&file, signed).unwrap();
    let signed = git(&f.repo, &["hash-object", "-t", "commit", "-w", file.to_str().unwrap()]);
    for dir in [&f.repo, &f.wt] {
        git(dir, &["reset", "-q", "--soft", &signed]);
    }
    // From later than every look, so that git always reads the file again.
    let write_later = |file: &str, text: &str| {
        std::fs::write(f.repo.join(file), text).unwrap();
        let file = std::fs::File::options().write(true).open(f.repo.join(file)).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        file.set_modified(later).unwrap();
    };
    write_later("b.rs", "fn b() {}\n");
    git(&f.repo, &["add", "b.rs"]);
    let program = evil.to_str().unwrap();
    for name in [
        "filter.evil.clean",
        "filter.evil.process",
        "diff.evil.textconv",
        "diff.evil.command",
        "diff.external",
        "core.fsmonitor",
        "core.pager",
        "core.sshCommand",
        "gpg.program",
    ] {
        git(&f.repo, &["config", name, program]);
    }
    for (name, value) in [("filter.evil.required", "true"), ("log.showSignature", "true")] {
        git(&f.repo, &["config", name, value]);
    }
    std::fs::write(f.repo.join(".git/info/attributes"), "* filter=evil diff=evil\n").unwrap();
    std::fs::create_dir_all(f.repo.join(".git/hooks")).unwrap();
    for hook in ["post-index-change", "reference-transaction"] {
        std::fs::copy(&evil, f.repo.join(".git/hooks").join(hook)).unwrap();
    }
    // A change that the size does not show.
    write_later("a.rs", "fn main() []\n");
    let _ = std::fs::remove_file(&mark);

    for dir in [&f.repo, &f.wt] {
        let worktree = enc(dir.to_str().unwrap());
        for (path, query) in [
            ("projects".to_string(), String::new()),
            (format!("projects/{id}"), String::new()),
            (format!("projects/{id}/commits"), String::new()),
            (format!("projects/{id}/git"), format!("worktree={worktree}")),
            (format!("projects/{id}/review"), format!("worktree={worktree}")),
            (
                format!("projects/{id}/review/diff"),
                format!("worktree={worktree}&path=b.rs"),
            ),
        ] {
            let answer = get(&p, &f, &path, &query).unwrap();
            if path.ends_with("/git") {
                assert_eq!(
                    (&answer["error"], answer["changed"].as_i64()),
                    (&json!(""), Some(if dir == &f.wt { 2 } else { 1 }))
                );
            }
            if path.ends_with("/diff") {
                assert!(!answer["hunks"].as_array().unwrap().is_empty(), "{answer}");
            }
            let ran = std::fs::read_to_string(&mark).unwrap_or_default();
            assert_eq!(ran, "", "GET {path} started it");
        }
    }
    // A git without that care starts it: for the signature, the watcher and the filter.
    for command in ["log", "status"] {
        let _ = Command::new("git")
            .arg("-C")
            .arg(&f.repo)
            .arg(command)
            .output()
            .unwrap();
    }
    let ran = std::fs::read_to_string(&mark).unwrap();
    assert!(ran.contains("--verify") && ran.lines().count() > 2, "{ran}");
}

#[test]
fn git_says_why_a_folder_is_no_repository() {
    let f = fixture();
    let p = Projects::new();
    let id = id_of(&p, &f, "notes");
    let query = format!("worktree={}", enc(f.plain.to_str().unwrap()));
    let why = get(&p, &f, &format!("projects/{id}/git"), &query).unwrap_err();
    assert!(format!("{why:#}").contains("not a git repository"), "{why:#}");
}
