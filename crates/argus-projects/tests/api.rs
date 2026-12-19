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
