//! The Projects API routes of the daemon (desktop/DESIGN.md section 4), over a
//! fake Codex home and a temporary git repository, through a real socket.

use argus_proxy::server::{bind, Config, Daemon};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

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

fn line(kind: &str, payload: Value) -> String {
    json!({ "timestamp": "2026-01-01T00:00:00.000Z", "type": kind, "payload": payload }).to_string() + "\n"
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

struct Served {
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
    base: String,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve(daemon: Arc<Daemon>) -> Served {
    let (server, addr) = bind(&daemon).unwrap();
    let server = Arc::new(server);
    let listening = server.clone();
    let thread = std::thread::spawn(move || {
        for request in listening.incoming_requests() {
            let daemon = daemon.clone();
            std::thread::spawn(move || daemon.handle(request));
        }
    });
    Served {
        server,
        thread: Some(thread),
        base: format!("http://{addr}"),
    }
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder().http_status_as_error(false);
    ureq::Agent::new_with_config(config.timeout_global(Some(Duration::from_secs(60))).build())
}

fn read(response: ureq::http::Response<ureq::Body>) -> (u16, Value) {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn get(agent: &ureq::Agent, base: &str, path: &str) -> (u16, Value) {
    read(agent.get(format!("{base}{path}")).call().unwrap())
}

#[test]
fn projects_routes_answer_the_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("work/repo-a");
    let elsewhere = root.join("work/elsewhere");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.rs"), "fn a() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "commit",
            "-q",
            "-m",
            "Add a\n\nCo-authored-by: Codex <noreply@openai.com>",
        ],
    );
    std::fs::write(repo.join("a.rs"), "fn a() { 1 }\n").unwrap();

    let home = root.join("codex");
    let day = home.join("sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let repo_s = repo.to_str().unwrap();
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl"),
        [
            line(
                "session_meta",
                json!({ "id": "thread-1", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": repo_s, "originator": "codex_cli_rs", "source": "cli" }),
            ),
            line("event_msg", json!({ "type": "task_started", "started_at": 1_767_225_600 })),
            line(
                "event_msg",
                json!({ "type": "item_completed", "item": { "type": "UserMessage", "content": [{ "type": "text", "text": "Make a return 1" }] } }),
            ),
            line(
                "event_msg",
                json!({ "type": "task_complete", "started_at": 1_767_225_600, "completed_at": 1_767_225_660 }),
            ),
        ]
        .concat(),
    )
    .unwrap();

    let mut cfg = Config::new(root.join("data"));
    cfg.port = 0;
    cfg.codex_home = Some(home.clone());
    let daemon = Daemon::open(cfg).unwrap();
    let served = serve(daemon);
    let agent = agent();
    let base = served.base.clone();

    let (status, list) = get(&agent, &base, "/argus/api/projects");
    assert_eq!(status, 200, "{list}");
    assert!(list["scanned_at"].as_i64().unwrap() > 0);
    let projects = list["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1, "{list:#}");
    let p = &projects[0];
    for key in [
        "id",
        "name",
        "root",
        "key_kind",
        "missing",
        "remote_url",
        "default_branch",
        "current_branch",
        "sessions",
        "running",
        "waiting",
        "worktrees",
        "dirty_worktrees",
        "last_activity",
        "state",
        "graph",
    ] {
        assert!(p.get(key).is_some(), "projects[0] lacks {key}: {p}");
    }
    assert_eq!(p["name"], "repo-a");
    assert_eq!(p["key_kind"], "git");
    assert_eq!(p["sessions"], 1);
    assert_eq!(p["dirty_worktrees"], 1);
    assert_eq!(p["default_branch"], "main");
    let id = p["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 16);

    // The old prefix reaches the same endpoint.
    let (status, old) = get(&agent, &base, "/lge/api/projects");
    assert_eq!((status, old["projects"][0]["id"].as_str()), (200, Some(id.as_str())));

    let (status, detail) = get(&agent, &base, &format!("/argus/api/projects/{id}"));
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["project"]["id"], id.as_str());
    let s = &detail["sessions"][0];
    assert_eq!(
        (s["id"].as_str(), s["title"].as_str()),
        (Some("thread-1"), Some("Make a return 1"))
    );
    assert_eq!(
        (s["client"].as_str(), s["status"].as_str()),
        (Some("cli"), Some("done"))
    );
    assert_eq!(detail["worktrees"][0]["kind"], "main");
    assert_eq!(detail["worktrees"][0]["changed_files"], json!(["a.rs"]));
    assert_eq!(detail["branches"][0]["name"], "main");
    assert_eq!(detail["branches"][0]["agent"], "codex");

    let (status, commits) = get(&agent, &base, &format!("/argus/api/projects/{id}/commits?limit=5"));
    assert_eq!(status, 200, "{commits}");
    assert_eq!(commits["commits"].as_array().unwrap().len(), 1);
    assert_eq!(commits["commits"][0]["agent"], "codex");
    assert_eq!(commits["wip"][0]["dirty"], 1);

    let (status, trace) = get(&agent, &base, "/argus/api/sessions/thread-1/trace");
    assert_eq!(status, 200, "{trace}");
    let kinds: Vec<&str> = trace["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    assert_eq!(kinds, vec!["turn_start", "user", "turn_end"]);
    assert_eq!(trace["events"][2]["seq"], 2);

    let (status, live) = get(&agent, &base, "/argus/api/live");
    assert_eq!((status, live["sessions"].clone()), (200, json!([])));

    let wt = enc(repo_s);
    let (status, review) = get(&agent, &base, &format!("/argus/api/projects/{id}/review?worktree={wt}"));
    assert_eq!(status, 200, "{review}");
    assert_eq!(review["dirty"], 1);
    assert_eq!(review["files"][0]["path"], "a.rs");
    assert!(review["snapshot"].is_string());
    let (status, diff) = get(
        &agent,
        &base,
        &format!("/argus/api/projects/{id}/review/diff?worktree={wt}&path=a.rs"),
    );
    assert_eq!(status, 200, "{diff}");
    assert_eq!(diff["hunks"][0]["lines"][1]["kind"], "add");

    let (status, series) = get(&agent, &base, "/argus/api/usage/series?range=24h");
    assert_eq!(status, 200, "{series}");
    assert_eq!(series["bucket"], "hour");
    assert_eq!(series["buckets"].as_array().unwrap().len(), 24);
    assert_eq!(series["totals"]["input"], 0);
    let (status, year) = get(&agent, &base, "/argus/api/usage/series?range=1y");
    assert_eq!((status, year["bucket"].clone()), (200, json!("day")));
    assert_eq!(year["buckets"].as_array().unwrap().len(), 53 * 7);

    let (status, all) = get(&agent, &base, "/argus/api/sessions?limit=1");
    assert_eq!((status, all["total"].clone()), (200, json!(1)), "{all}");
    assert_eq!(all["sessions"][0]["id"], "thread-1");
    assert_eq!(all["sessions"][0]["project_id"], json!(id));

    // Refused with 400: an unknown project, a worktree outside the project, a
    // file outside the review, an unknown session, a bad range.
    for path in [
        "/argus/api/projects/0123456789abcdef".to_string(),
        "/argus/api/projects/0123456789abcdef/commits".to_string(),
        format!(
            "/argus/api/projects/{id}/review?worktree={}",
            enc(elsewhere.to_str().unwrap())
        ),
        format!("/argus/api/projects/{id}/review?worktree={}", enc("/")),
        format!("/argus/api/projects/{id}/review/diff?worktree={wt}&path=%2Fetc%2Fpasswd"),
        "/argus/api/sessions/no-such-thread/trace".to_string(),
        "/argus/api/usage/series?range=5y".to_string(),
    ] {
        let (status, body) = get(&agent, &base, &path);
        assert_eq!(status, 400, "{path}: {body}");
        assert!(body["error"].is_string(), "{path}: {body}");
    }
}

/// Works like a click on Commit and on Push does.
#[test]
fn a_worktree_is_committed_and_pushed_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, remote) = (root.join("repo"), root.join("remote.git"));
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    // The daemon's git reads the settings of this computer, these win over them.
    let hooks = repo.join(".git/hooks");
    for (name, value) in [
        ("user.name", "Dev"),
        ("user.email", "dev@example.com"),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", hooks.to_str().unwrap()),
    ] {
        git(&repo, &["config", name, value]);
    }
    std::fs::write(repo.join("a.rs"), "fn a() {}\n").unwrap();
    let day = root.join("codex/sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let meta = json!({ "id": "thread-1", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": repo,
                       "originator": "codex_cli_rs", "source": "cli" });
    let rollout = "rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl";
    std::fs::write(day.join(rollout), line("session_meta", meta)).unwrap();
    let mut cfg = Config::new(root.join("data"));
    cfg.port = 0;
    cfg.codex_home = Some(root.join("codex"));
    let served = serve(Daemon::open(cfg).unwrap());
    let agent = agent();

    let (_, list) = get(&agent, &served.base, "/argus/api/projects");
    let id = list["projects"][0]["id"].as_str().unwrap();
    let path = format!("/argus/api/projects/{id}/git");
    let look = |worktree: &str| get(&agent, &served.base, &format!("{path}?worktree={}", enc(worktree)));
    let post = |path: &str, headers: &[(&str, &str)], body: Value| {
        let mut request = agent.post(format!("{}{path}", served.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        read(request.send(body.to_string()).unwrap())
    };
    let json_type = ("Content-Type", "application/json");
    let step = |body: Value| post(&path, &[json_type], body);

    let commit = json!({ "worktree": repo, "do": "commit", "message": "Add a" });
    for headers in [&[][..], &[json_type, ("Origin", "https://evil.example")]] {
        assert_eq!(post(&path, headers, commit.clone()).0, 403);
    }
    let (status, state) = look(repo.to_str().unwrap());
    assert_eq!(
        (status, &state["branch"], &state["changed"], &state["error"]),
        (200, &json!("main"), &json!(1), &json!("")),
        "{state}"
    );
    let (status, done) = step(commit.clone());
    let made = git(&repo, &["rev-parse", "--short", "HEAD"]);
    let text = format!("Committed 1 file as {made} on main.");
    assert_eq!((status, done), (200, json!({ "ok": true, "text": text, "url": "" })));
    let (_, done) = step(json!({ "worktree": repo, "do": "push" }));
    assert_eq!(done["text"], "Pushed main to origin.", "{done}");
    assert_eq!(git(&remote, &["rev-parse", "--short", "main"]), made);
    let (_, state) = look(repo.to_str().unwrap());
    assert_eq!((&state["changed"], &state["unpushed"]), (&json!(0), &json!(0)));

    let (status, refused) = step(commit);
    assert_eq!(
        (status, refused),
        (400, json!({ "error": "there is nothing to commit" }))
    );
    assert_eq!(step(json!({ "worktree": root, "do": "push" })).0, 400);
    assert_eq!(look(root.to_str().unwrap()).0, 400);
    // The other paths of a project only read.
    assert_eq!(
        post(&path.replace("/git", "/review"), &[json_type], json!({})),
        (400, json!({ "error": "no such endpoint" }))
    );
}
