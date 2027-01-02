//! The issue board (desktop/DESIGN.md section 8) through a real daemon and
//! socket, over a fake Codex home, a temporary repository and a fake `codex`.

use argus_core::codex_setup::{CodexRoute, CodexSetup};
use argus_proxy::enhance::{enhance, Templates};
use argus_proxy::server::{serve as serve_here, Config, Daemon, ReadSetup, Serving};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Writes down how it was called, then answers; a run that may write changes a
/// file, one asked to wait does so until it is ended, and one asked to rewrite a task
/// answers in the form for that.
const CODEX: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
case "$*" in
    --version) echo "codex-cli 0.160.0"; exit ;;
    "login status") echo "Logged in using ChatGPT"; exit ;;
esac
printf '%s\n' "$*" >> "$here/calls"
prompt=$(cat)
printf '%s' "$prompt" > "$here/prompt"
echo '{"type":"thread.started","thread_id":"board-thread"}'
echo '{"type":"turn.started"}'
case "$prompt" in *"wait for me"*) exec sleep 60 ;; esac
case "$*" in *workspace-write*) echo 'fn b() {}' > b.rs ;; esac
case "$prompt" in *"Rewrite one task of the plan"*)
cat <<'END'
{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"Title: Test the cache twice\nFiles: tests/cache.rs\nPut two entries.\nCheck: `cargo test`."}}
{"type":"turn.completed","usage":{}}
END
exit ;; esac
echo '{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"The answer."}}'
echo '{"type":"turn.completed","usage":{}}'
"#;

/// Writes down how it was called, and knows one open pull request.
const GH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
printf '%s: %s\n' "$(pwd -P)" "$*" >> "$here/gh-calls"
echo '[{"mergeable":"MERGEABLE","number":12,"state":"OPEN","url":"https://github.com/o/repo-a/pull/12"}]'
"#;

/// Write a program through another process: this one must not hold it open for
/// writing while another thread forks (Linux refuses to run it then).
fn write_program(path: &Path, text: &str) {
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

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
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Served {
    serving: Serving,
    _daemon: Arc<Daemon>,
    base: String,
    agent: ureq::Agent,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.serving.end();
    }
}

fn serve(daemon: Arc<Daemon>) -> Served {
    let serving = serve_here(&daemon).unwrap();
    let addr = serving.address;
    let config = ureq::Agent::config_builder().http_status_as_error(false);
    let config = config.timeout_global(Some(Duration::from_secs(60))).build();
    Served {
        serving,
        _daemon: daemon,
        base: format!("http://{addr}/argus/api/"),
        agent: ureq::Agent::new_with_config(config),
    }
}

/// A model provider that keeps the body of every request, and where it is.
fn provider() -> (String, Arc<Mutex<Vec<Value>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let body = serde_json::from_reader(request.as_reader()).unwrap_or(Value::Null);
            log.lock().unwrap().push(body);
            let _ = request.respond(tiny_http::Response::from_string("{}"));
        }
    });
    (base, received)
}

type Answer = (u16, Value);

fn read(response: ureq::http::Response<ureq::Body>) -> Answer {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

impl Served {
    fn get(&self, path: &str) -> Value {
        let (status, body) = read(self.agent.get(format!("{}{path}", self.base)).call().unwrap());
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }

    fn send(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Answer {
        let mut request = self.agent.post(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        read(request.send(body.to_string()).unwrap())
    }

    fn try_post(&self, path: &str, body: Value) -> Answer {
        self.send(path, &[("Content-Type", "application/json")], &body)
    }

    fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.try_post(path, body);
        assert_eq!(status, 200, "POST {path}: {answer}");
        answer
    }

    fn put(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Answer {
        let mut request = self.agent.put(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        read(request.send(body.to_string()).unwrap())
    }

    fn delete(&self, path: &str) -> Answer {
        read(self.agent.delete(format!("{}{path}", self.base)).call().unwrap())
    }

    /// Call a graph tool as a CLI does that works in `root`; the text of the answer.
    fn tool(&self, root: &Path, name: &str, arguments: Value) -> String {
        let url = self.base.replace("/argus/api/", "/mcp");
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": name, "arguments": arguments } });
        let request = self
            .agent
            .post(format!("{url}?repo={}", root.display()))
            .header("Content-Type", "application/json");
        let (_, answer) = read(request.send(call.to_string()).unwrap());
        let text = answer["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    }

    /// The issue once its run has ended.
    fn ended(&self, id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let board = self.get("board");
            let mut issues = board["issues"].as_array().unwrap().iter();
            let issue = issues.find(|i| i["id"] == id).unwrap();
            if issue["run"]["state"] != "running" {
                return issue.clone();
            }
            assert!(Instant::now() < deadline, "the run does not end: {issue}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

// The only test of this file: it changes PATH, which is the whole process's.
#[test]
fn the_board_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, bin, day) = (
        root.join("work/repo-a"),
        root.join("bin"),
        root.join("codex/sessions/2026/01/01"),
    );
    for folder in [&repo, &bin, &day] {
        std::fs::create_dir_all(folder).unwrap();
    }
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.rs"), "fn warm_cache() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add a"]);
    let meta = json!({
        "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta",
        "payload": { "id": "thread-1", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": repo,
                     "originator": "codex_cli_rs", "source": "cli" }
    });
    std::fs::write(
        day.join("rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl"),
        format!("{meta}\n"),
    )
    .unwrap();

    // The daemon looks for `codex` and `gh` on PATH; those found must be the fakes.
    let codex = bin.join("codex");
    write_program(&codex, CODEX);
    write_program(&bin.join("gh"), GH);
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(bin.clone()).chain(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());

    let mut cfg = Config::new(root.join("data"));
    cfg.port = 0;
    cfg.codex_home = Some(root.join("codex"));
    let (upstream, received) = provider();
    cfg.upstream_api = upstream;
    let api = serve(Daemon::open(cfg).unwrap());

    let project = api.get("projects")["projects"][0]["id"].as_str().unwrap().to_string();
    let board = format!("board?project={project}");
    let column =
        |id: &str, name: &str, kind: &str, color: &str| json!({ "id": id, "name": name, "kind": kind, "color": color });
    let six = json!([
        column("backlog", "Backlog", "backlog", "grey"),
        column("todo", "Todo", "todo", "blue"),
        column("in_progress", "In progress", "in_progress", "navy"),
        column("hold", "On hold", "hold", "amber"),
        column("done", "Done", "done", "green"),
        column("canceled", "Canceled", "canceled", "grey"),
    ]);
    assert_eq!(
        api.get(&board),
        json!({ "issues": [], "contexts": [], "codex": { "path": codex }, "columns": six }),
        "the fake Codex, the six columns, and nothing else yet"
    );
    // The columns of the project are replaced with a PUT; what is wrong with them is said
    // with a 400, and a page on another site changes none.
    let json_type = ("Content-Type", "application/json");
    let columns = format!("board/columns?project={project}");
    let mut own = six.clone();
    own[3] = json!({ "name": "In review", "kind": "in_progress", "color": "violet" });
    let (status, answer) = api.put(&columns, &[json_type], &json!({ "columns": own }));
    assert_eq!(status, 200, "{answer}");
    let review = answer["columns"][3]["id"].as_str().unwrap().to_string();
    own[3] = column(&review, "In review", "in_progress", "violet");
    assert_eq!(answer, json!({ "columns": own }));
    assert_eq!(api.get(&board)["columns"], own);
    let double = json!({ "columns": [column("", "Todo", "todo", "grey"), column("", "todo", "todo", "grey")] });
    let said = "column 2: the name \"todo\" is taken by another column (capital letters make no difference)";
    assert_eq!(
        api.put(&columns, &[json_type], &double),
        (400, json!({ "error": said }))
    );
    let (status, answer) = api.put("board/columns", &[json_type], &json!({ "columns": own }));
    assert_eq!(status, 400, "{answer}");
    for send in [Served::put, Served::send] {
        let headers = [json_type, ("Origin", "https://evil.example")];
        let (status, answer) = send(&api, &columns, &headers, &json!({ "columns": six }));
        assert_eq!(status, 403, "{answer}");
    }
    assert_eq!(api.get(&board)["columns"], own);

    // A page on another site cannot create anything or start Codex.
    let new = json!({ "project_id": project, "title": "Fix the cache" });
    for headers in [
        vec![],
        vec![("Content-Type", "text/plain")],
        vec![json_type, ("Origin", "https://evil.example")],
    ] {
        let (status, answer) = api.send("board/issues", &headers, &new);
        assert_eq!(status, 403, "{headers:?}: {answer}");
    }
    assert_eq!(api.get(&board)["issues"], json!([]));

    let context = api.post(
        "board/contexts",
        json!({ "project_id": project, "title": "Decision", "body": "Keep it small.", "worktree": repo }),
    );
    assert_eq!(context["worktree"], json!(repo));
    let issue = api.post("board/issues", new);
    assert_eq!(
        (issue["number"].as_i64(), issue["status"].as_str()),
        (Some(1), Some("backlog"))
    );
    let id = issue["id"].as_str().unwrap();
    let path = format!("board/issues/{id}");
    let linked = api.post(&path, json!({ "contexts": [context["id"]], "body": "It forgets." }));
    assert_eq!(linked["contexts"], json!([context["id"]]));
    assert_eq!(
        (&linked["column"], &linked["service"], &linked["tasks"]),
        (&json!(""), &json!(""), &json!([]))
    );
    let placed = api.post(&path, json!({ "column": review, "service": "apps/api" }));
    assert_eq!(
        (&placed["status"], &placed["column"], &placed["service"]),
        (&json!("in_progress"), &json!(review), &json!("apps/api"))
    );
    assert_eq!(api.post(&path, json!({ "status": "backlog" }))["column"], "");
    for (path, body) in [
        ("board/issues", json!({ "project_id": "nope", "title": "x" })),
        ("board/issues", json!({ "project_id": project, "title": "" })),
        (path.as_str(), json!({ "status": "open" })),
        (path.as_str(), json!({ "column": "nope" })),
        (path.as_str(), json!({ "service": "../elsewhere" })),
        (path.as_str(), json!({ "tasks": [{}] })),
        (path.as_str(), json!({ "worktree": "/" })),
        (&format!("{path}/run"), json!({ "mode": "yolo" })),
        (&format!("{path}/run"), json!({ "mode": "discuss" })),
    ] {
        let (status, answer) = api.try_post(path, body);
        assert_eq!(status, 400, "{path}: {answer}");
        assert!(answer["error"].is_string(), "{path}: {answer}");
    }

    // Nobody added the project: the new issue did. The first run waits for its
    // graph, and what that says goes in front of the first message.
    assert_eq!(api.get("status")["repos"][0]["root"], json!(repo));
    api.post(&path, json!({ "body": "warm_cache forgets what it has read." }));

    // Ask, then work: one thread, first in the project, then in a worktree.
    let asked = api.post(&format!("{path}/run"), json!({ "mode": "discuss", "message": "Why?" }));
    assert_eq!(asked["run"]["state"], "running", "{asked}");
    let answered = api.ended(id);
    assert_eq!(
        (&answered["run"]["state"], &answered["run"]["last"]),
        (&json!("idle"), &json!("The answer.")),
        "{answered}"
    );
    assert_eq!(answered["session_id"], "board-thread");
    for mode in ["discuss", "plan", "work"] {
        assert_eq!(answered["routes"][mode]["use"]["provider"], "codex", "{answered}");
    }
    assert_eq!(answered["use"], Value::Null);
    let told = std::fs::read_to_string(bin.join("prompt")).unwrap();
    assert!(
        told.contains("<argus_context>") && told.contains("a.rs:1  function warm_cache"),
        "{told}"
    );
    // The proxy sends that message on as it is: no template around it, and no pack behind it.
    let message = |text: &str| json!([{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] }]);
    let through = |thread: &str, text: &str| {
        let body = json!({ "model": "gpt-test", "prompt_cache_key": thread, "input": [
            message(&format!("<environment_context>\n  <cwd>{}</cwd>\n</environment_context>", repo.display()))[0],
            message(text)[0],
        ] });
        let url = api.base.replace("/argus/api/", "/v1/responses");
        let request = api
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            .header("Authorization", "Bearer test");
        request.send(body.to_string()).unwrap();
        (body, received.lock().unwrap().last().cloned().unwrap())
    };
    let (sent, forwarded) = through("board-thread", &told);
    assert_eq!(forwarded["input"], sent["input"]);
    let (sent, forwarded) = through("another-thread", "warm_cache forgets what it has read.");
    assert_ne!(forwarded["input"], sent["input"], "a typed message gets its pack");
    api.post(&format!("{path}/run"), json!({ "mode": "work" }));
    let worked = api.ended(id);
    let worktree = root.join("data/worktrees/repo-a/1-fix-the-cache");
    assert_eq!(
        (&worked["status"], &worked["branch"], &worked["worktree"]),
        (&json!("in_progress"), &json!("argus/1-fix-the-cache"), &json!(worktree)),
        "{worked}"
    );
    let calls = || {
        let calls = std::fs::read_to_string(bin.join("calls")).unwrap();
        calls.lines().map(String::from).collect::<Vec<_>>()
    };
    let in_folder = |api: &Served, dir: &Path| {
        let mcp = api.base.replace("/argus/api/", "/mcp");
        format!(
            "-C {0} -c mcp_servers.local_graph.url=\"{mcp}?repo={0}\"",
            dir.display()
        )
    };
    // Codex's settings name no address and no limit, so both runs get the daemon's.
    let v1 = api.base.replace("/argus/api/", "/v1");
    let given =
        format!("-c openai_base_url=\"{v1}\" -c model_auto_compact_token_limit=150000 -c approval_policy=\"never\"");
    assert_eq!(
        calls(),
        [
            format!("exec --json -s read-only {} {given} -", in_folder(&api, &repo)),
            format!(
                "exec --json -s workspace-write {} {given} resume board-thread -",
                in_folder(&api, &worktree)
            ),
        ]
    );
    // Its graph tools answer for the new worktree, which was never indexed before.
    let found = api.tool(&worktree, "search_symbols", json!({ "query": "warm_cache" }));
    assert!(found.contains("a.warm_cache"), "{found}");
    // A folder of no project is not indexed because a call names it.
    let private = root.join("private");
    std::fs::create_dir(&private).unwrap();
    git(&private, &["init", "-q"]);
    for folder in [private, root.join("nowhere")] {
        let answer = api.tool(&folder, "search_symbols", json!({ "query": "warm_cache" }));
        assert!(answer.starts_with("No indexed folder holds"), "{answer}");
    }
    assert_eq!(api.get("status")["repos"].as_array().unwrap().len(), 2);
    // Its instructions reach the model as they are, without a template of the proxy around them.
    let told = std::fs::read_to_string(bin.join("prompt")).unwrap();
    assert!(told.contains("do not commit"), "{told}");
    // The folder the issue is about is in it, and the proxy still sends it on as it is.
    // (The fake Codex keeps the prompt without its last line break.)
    assert!(
        told.ends_with("\n\nThis issue is about the folder `apps/api` of the project."),
        "{told}"
    );
    let (sent, forwarded) = through("board-thread", &told);
    assert_eq!(forwarded["input"], sent["input"]);
    assert!(enhance("Add a cache to the cart total", &Templates::default()).is_some());
    assert!(enhance(&told, &Templates::default()).is_none());
    // The change is there for the review, not committed, and the main checkout is untouched.
    assert_eq!(git(&worktree, &["status", "--porcelain"]), "?? b.rs");
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    // The worktree can be linked elsewhere at once, as the project list knows it or not.
    let note = json!({ "worktree": worktree });
    let context_path = format!("board/contexts/{}", context["id"].as_str().unwrap());
    assert_eq!(api.post(&context_path, note)["worktree"], json!(worktree));

    // What the work has come to. Git counts it and tries the merge; GitHub is asked only
    // on request, through the `gh` on PATH, and not a second time within the minute.
    let after = api.get(&format!("{path}/after"));
    let checked = after["conflicts"]["checked_at"].clone();
    assert!(checked.as_i64().is_some_and(|at| at > 1_700_000_000), "{after}");
    let facts = |pull: Value| {
        json!({
            "changes": { "files": 1, "added": 1, "removed": 0 }, "base": "main",
            "conflicts": { "checked_at": checked, "files": [] },
            "pull_request": pull, "review": null, "profile": null,
        })
    };
    assert_eq!(after, facts(Value::Null));
    let keys: Vec<&String> = after.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["changes", "base", "conflicts", "pull_request", "review", "profile"]
    );
    assert!(!bin.join("gh-calls").exists(), "nobody asked for GitHub");
    let asked = api.get(&format!("{path}/after?remote=1"));
    let pull = asked["pull_request"].clone();
    assert_eq!(
        pull,
        json!({
            "number": 12, "url": "https://github.com/o/repo-a/pull/12", "state": "open", "mergeable": "yes",
            "checked_at": pull["checked_at"],
        })
    );
    assert!(pull["checked_at"].as_i64() >= checked.as_i64(), "{asked}");
    for again in ["", "?remote=1", "?remote=1"] {
        assert_eq!(api.get(&format!("{path}/after{again}"))["pull_request"], pull);
    }
    let asked_gh = std::fs::read_to_string(bin.join("gh-calls")).unwrap();
    assert_eq!(
        asked_gh,
        format!(
            "{}: pr list --head argus/1-fix-the-cache --state all --json number,url,state,mergeable --limit 1\n",
            repo.display()
        )
    );
    // The default branch moves on in the same file: the files of the conflict are named,
    // and the look leaves the worktree, its index and the refs as they are.
    std::fs::write(worktree.join("a.rs"), "fn warm_cache() { 1 }\n").unwrap();
    git(&worktree, &["add", "a.rs"]);
    git(&worktree, &["commit", "-q", "-m", "Mine"]);
    std::fs::write(repo.join("a.rs"), "fn warm_cache() { 2 }\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "Theirs"]);
    let state = || {
        let index = git(
            &worktree,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        );
        (
            git(&repo, &["for-each-ref"]),
            git(&worktree, &["status", "--porcelain", "--branch"]),
            git(&repo, &["status", "--porcelain", "--branch"]),
            std::fs::read(index).unwrap(),
        )
    };
    let before = state();
    let conflict = api.get(&format!("{path}/after?remote=1"));
    assert_eq!(conflict["conflicts"]["files"], json!(["a.rs"]), "{conflict}");
    assert_eq!(conflict["changes"], json!({ "files": 2, "added": 2, "removed": 1 }));
    assert_eq!(state(), before);
    // Back to where the work was, for what follows.
    git(&worktree, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    // An issue nobody knows is refused like everywhere, and a page of another site reads nothing.
    let unknown = api.agent.get(format!("{}board/issues/nope/after", api.base));
    assert_eq!(
        read(unknown.call().unwrap()),
        (400, json!({ "error": "no such issue: nope" }))
    );
    let foreign = api.agent.get(format!("{}{path}/after?remote=1", api.base));
    let (status, answer) = read(foreign.header("Origin", "https://evil.example").call().unwrap());
    assert_eq!(status, 403, "{answer}");

    // Stop, and what is refused while it runs.
    api.post(
        &format!("{path}/run"),
        json!({ "mode": "discuss", "message": "wait for me" }),
    );
    let (status, answer) = api.delete(&path);
    assert_eq!(status, 400, "{answer}");
    let (status, answer) = api.try_post(&format!("{path}/run"), json!({ "mode": "plan" }));
    assert_eq!(status, 400, "{answer}");
    // Its project stays in the list as well: the run would go on where nobody sees it.
    let project = api.get("board")["issues"][0]["project_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        api.delete(&format!("projects/{project}")),
        (
            400,
            json!({ "error": "a model works on an issue of this project, stop the run first" })
        )
    );
    api.post(&format!("{path}/stop"), json!({}));
    let stopped = api.ended(id);
    assert_eq!(
        (&stopped["run"]["state"], &stopped["run"]["last"]),
        (&json!("idle"), &json!("Stopped"))
    );

    // The tasks of a plan keep their details and what is left out. Until the plan is
    // approved the issue has no queue.
    let tasks = json!([
        { "title": "Keep the entry", "files": ["a.rs"], "detail": "Change `warm_cache`.\nCheck: `cargo test`." },
        { "title": "Say so", "skip": true },
        { "title": "Test it" },
    ]);
    let planned = api.post(&path, json!({ "plan": "1. Do it", "tasks": tasks }));
    assert_eq!(
        planned["tasks"],
        json!([
            { "title": "Keep the entry", "files": ["a.rs"], "done": false,
              "detail": "Change `warm_cache`.\nCheck: `cargo test`." },
            { "title": "Say so", "files": [], "done": false, "skip": true },
            { "title": "Test it", "files": [], "done": false },
        ])
    );
    assert!(planned.get("queue").is_none(), "{planned}");
    let (run, refine, items) = (format!("{path}/run"), format!("{path}/refine"), format!("{path}/items"));
    // A page on another site approves nothing, asks no model and drops nothing.
    let foreign = [json_type, ("Origin", "https://evil.example")];
    for (path, body) in [
        (&run, json!({ "mode": "work", "queue": true })),
        (&refine, json!({ "task": 0 })),
    ] {
        let (status, answer) = api.send(path, &foreign, &body);
        assert_eq!(status, 403, "{path}: {answer}");
    }
    let drop = api.agent.delete(format!("{}{refine}", api.base));
    let (status, answer) = read(drop.header("Origin", "https://evil.example").call().unwrap());
    assert_eq!(status, 403, "{answer}");
    let (status, answer) = api.try_post(&run, json!({ "mode": "plan", "queue": true }));
    assert_eq!(status, 400, "{answer}");

    // Approved, the chosen tasks go to Codex one by one, each a run in the issue's thread
    // and worktree, and the engine marks each when its run has ended well.
    let before = calls().len();
    let on = api.post(&run, json!({ "mode": "work", "queue": true }));
    assert_eq!(on["queue"], json!({ "state": "on", "at": 0, "why": "" }));
    assert_eq!(on["run"]["state"], "running", "{on}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let done = loop {
        let issue = api.get(&board)["issues"][0].clone();
        if issue["queue"]["state"] != "on" && issue["run"]["state"] != "running" {
            break issue;
        }
        assert!(Instant::now() < deadline, "the queue does not end: {issue}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(done["queue"], json!({ "state": "done", "at": null, "why": "" }));
    let marks: Vec<&Value> = done["tasks"].as_array().unwrap().iter().map(|t| &t["done"]).collect();
    assert_eq!(marks, [&json!(true), &json!(false), &json!(true)]);
    let work = format!(
        "exec --json -s workspace-write {} {given} resume board-thread -",
        in_folder(&api, &worktree)
    );
    assert_eq!(calls()[before..], [work.clone(), work]);
    let said = api.get(&items)["items"].clone();
    let mine: Vec<&Value> = said
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "user")
        .collect();
    let mine: Vec<&Value> = mine.iter().rev().take(2).rev().map(|i| &i["text"]).collect();
    assert_eq!(mine, [&json!("Task 1: Keep the entry"), &json!("Task 3: Test it")]);
    // The last run was told its one task and nothing of what the thread has; the proxy
    // knows that message as the board's and sends it on as it is.
    let told = std::fs::read_to_string(bin.join("prompt")).unwrap();
    assert!(
        told.starts_with("Do the work of this issue in the current folder"),
        "{told}"
    );
    assert!(
        told.contains(
            "\n\nDo only this task of the plan now:\n\n<task>\n3. Test it\n</task>\n\nStop when this task is done"
        ),
        "{told}"
    );
    assert!(!told.contains("<plan>") && !told.contains("<tasks>"), "{told}");
    let (sent, forwarded) = through("board-thread", &told);
    assert_eq!(forwarded["input"], sent["input"]);
    assert!(enhance(&told, &Templates::default()).is_none());
    let none_left = "no chosen task is left to do: choose a task of the plan, or take the mark off one";
    assert_eq!(
        api.try_post(&run, json!({ "mode": "work", "queue": true })),
        (400, json!({ "error": none_left }))
    );

    // One task is rewritten after the developer's ideas: a proposal beside the issue, by
    // the model that would plan, in a run that only reads and says nothing in the conversation.
    assert!(api.get(&items).get("refine").is_none());
    let before = (
        calls().len(),
        api.get(&items)["items"].clone(),
        api.get(&board)["issues"][0].clone(),
    );
    let asked = api.post(&refine, json!({ "task": 2, "note": "With two entries." }));
    assert_eq!(
        asked,
        json!({ "task": 2, "state": "running", "title": "", "files": [], "detail": "", "error": null, "by": "codex" })
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let proposal = loop {
        let refine = api.get(&items)["refine"].clone();
        if refine["state"] != "running" {
            break refine;
        }
        assert!(Instant::now() < deadline, "the task is not rewritten: {refine}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        proposal,
        json!({
            "task": 2, "state": "done", "title": "Test the cache twice", "files": ["tests/cache.rs"],
            "detail": "Put two entries.\nCheck: `cargo test`.", "error": null, "by": "codex",
        })
    );
    assert_eq!(
        calls()[before.0..],
        [format!(
            "exec --json -s read-only {} {given} -",
            in_folder(&api, &worktree)
        )]
    );
    assert_eq!(api.get(&items)["items"], before.1, "no row of the conversation");
    assert_eq!(api.get(&board)["issues"][0], before.2, "nothing of the issue");
    let told = std::fs::read_to_string(bin.join("prompt")).unwrap();
    assert!(
        told.starts_with("Task 3 of issue #1: Fix the cache\n\nRewrite one task of the plan"),
        "{told}"
    );
    // The list says that the task is done; the task itself stands there without that
    // mark, which a model would take for a part of the title it is asked for.
    assert!(
        told.ends_with(
            "3. Test it (done)\n</tasks>\n\n<task>\n3. Test it\n</task>\n\n<ideas>\nWith two entries.\n</ideas>"
        ),
        "{told}"
    );
    // The proxy knows it as the board's: the message goes on as it is, with no template
    // around it. It is the first of a thread and has no brief, so the proxy may put its
    // pack behind it, as behind any such message.
    let (sent, forwarded) = through("a-thread-of-its-own", &told);
    assert_eq!(
        (&forwarded["input"][0], &forwarded["input"][1]),
        (&sent["input"][0], &sent["input"][1])
    );
    assert!(enhance(&told, &Templates::default()).is_none());
    // Accepting it is a change of the tasks by the app, and then the proposal is dropped.
    let mut tasks = done["tasks"].clone();
    tasks[2] = json!({ "title": proposal["title"], "files": proposal["files"], "detail": proposal["detail"] });
    let accepted = api.post(&path, json!({ "tasks": tasks }));
    assert_eq!(accepted["tasks"][2]["title"], "Test the cache twice");
    assert_eq!(
        accepted["queue"],
        json!({ "state": "stopped", "at": 2, "why": "" }),
        "a task waits again"
    );
    assert_eq!(api.get(&items)["refine"], proposal);
    assert_eq!(api.delete(&refine), (200, json!({ "deleted": true })));
    assert!(api.get(&items).get("refine").is_none());
    // One that is dropped while the model works ends its run; what cannot be asked is said.
    api.post(&refine, json!({ "task": 0, "note": "wait for me" }));
    assert_eq!(api.get(&items)["refine"]["state"], "running");
    let (status, answer) = api.try_post(&refine, json!({ "task": 1 }));
    assert_eq!(status, 400, "{answer}");
    assert_eq!(api.delete(&refine), (200, json!({ "deleted": true })));
    assert!(api.get(&items).get("refine").is_none());
    let no_task = "the plan of this issue has no task 4, it has 3";
    assert_eq!(
        api.try_post(&refine, json!({ "task": 3, "note": "x" })),
        (400, json!({ "error": no_task }))
    );
    assert_eq!(api.delete("board/issues/nope/refine").0, 400);

    // What a run writes is committed once it is over.
    let git_path = format!("projects/{project}/git");
    let commit = json!({ "worktree": worktree, "do": "commit", "message": "Add b" });
    let hooks = repo.join(".git/hooks");
    for (name, value) in [
        ("user.name", "Dev"),
        ("user.email", "dev@example.com"),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", hooks.to_str().unwrap()),
    ] {
        git(&repo, &["config", name, value]);
    }
    let work = json!({ "mode": "work", "message": "wait for me" });
    api.post(&format!("{path}/run"), work);
    let (status, answer) = api.try_post(&git_path, commit.clone());
    let busy = "a run of the Board is at work in this worktree: wait until that is done, or stop it first";
    assert_eq!((status, answer), (400, json!({ "error": busy })));
    api.post(&format!("{path}/stop"), json!({}));
    api.ended(id);
    let text = api.post(&git_path, commit)["text"].clone();
    let made = git(&worktree, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(text, format!("Committed 1 file as {made} on argus/1-fix-the-cache."));

    assert_eq!(api.delete(&context_path), (200, json!({ "deleted": true })));
    assert_eq!(api.get(&board)["issues"][0]["contexts"], json!([]));
    assert_eq!(api.delete(&path), (200, json!({ "deleted": true })));
    assert_eq!(api.delete(&path).0, 400);
    assert!(worktree.join("b.rs").exists(), "the work stays");
    let next = api.post("board/issues", json!({ "project_id": project, "title": "Next" }));
    assert_eq!(next["number"], 2);

    // Where Codex's settings name another address, it keeps that, and has the limit all the same.
    // A model that answers its questions there goes on doing so.
    let why = "Codex uses the provider 'acme' (config.toml), so its requests do not go through Argus.";
    let mut cfg = Config::new(root.join("data-elsewhere"));
    cfg.port = 0;
    cfg.codex_home = Some(root.join("codex"));
    cfg.codex_setup = ReadSetup::new(move || CodexSetup {
        route: CodexRoute::Elsewhere(why.to_string()),
        model_reviews: true,
        ..CodexSetup::default()
    });
    let api = serve(Daemon::open(cfg).unwrap());
    let issue = api.post("board/issues", json!({ "project_id": project, "title": "Elsewhere" }));
    let id = issue["id"].as_str().unwrap();
    let ask = json!({ "mode": "discuss", "message": "Why?" });
    api.post(&format!("board/issues/{id}/run"), ask);
    api.ended(id);
    let limited = format!(
        "exec --json -s read-only {} -c model_auto_compact_token_limit=150000 -",
        in_folder(&api, &repo)
    );
    assert_eq!(calls().last(), Some(&limited));
    let items = api.get(&format!("board/issues/{id}/items"))["items"].clone();
    let notes: Vec<&Value> = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "note")
        .collect();
    assert_eq!(notes.len(), 1, "{items}");
    assert_eq!(notes[0]["text"], why);
}
