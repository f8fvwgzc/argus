//! The Reviewer's routes of the daemon (desktop/DESIGN.md section 9), end to
//! end through a real socket: a real daemon with real code graphs and its own
//! database, real git repositories, a stand-in for the provider and a `gh`
//! that answers from files. The real `gh` and the real provider are never used.

use argus_proxy::server::{bind, Config, Daemon};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEY: &str = "sk-test-do-not-show-0123456789";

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

fn repository(root: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(root).unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    for (path, text) in files {
        std::fs::write(root.join(path), text).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "First"]);
}

/// A Codex session in `cwd`: a folder is a project once Codex worked there.
fn session(home: &Path, number: usize, cwd: &Path) {
    let day = home.join("sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let id = format!("00000000-0000-0000-0000-00000000000{number}");
    let meta = json!({
        "timestamp": "2026-01-01T00:00:00.000Z",
        "type": "session_meta",
        "payload": {
            "id": id, "timestamp": "2026-01-01T00:00:00.000Z", "cwd": cwd,
            "originator": "codex_cli_rs", "source": "cli",
        },
    });
    let file = day.join(format!("rollout-2026-01-01T00-00-0{number}-{id}.jsonl"));
    std::fs::write(file, format!("{meta}\n")).unwrap();
}

/// A daemon that serves on its own port until it is dropped.
struct Served {
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
    daemon: Option<Arc<Daemon>>,
    agent: ureq::Agent,
    base: String,
}

impl Served {
    fn open(root: &Path) -> Served {
        let mut cfg = Config::new(root.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(root.join("codex"));
        let daemon = Daemon::open(cfg).unwrap();
        let (server, addr) = bind(&daemon).unwrap();
        let server = Arc::new(server);
        let (listening, serving) = (server.clone(), daemon.clone());
        let thread = std::thread::spawn(move || {
            for request in listening.incoming_requests() {
                let daemon = serving.clone();
                std::thread::spawn(move || daemon.handle(request));
            }
        });
        Served {
            server,
            thread: Some(thread),
            daemon: Some(daemon),
            agent: ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build()),
            base: format!("http://{addr}/argus/api"),
        }
    }

    /// One call; its answer must not hold the API key.
    fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let url = format!("{}/{path}", self.base);
        let response = match method {
            "GET" => self.agent.get(url).call(),
            "DELETE" => self.agent.delete(url).call(),
            _ => self
                .agent
                .post(url)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
        };
        let response = response.unwrap();
        let status = response.status().as_u16();
        let text = String::from_utf8(response.into_body().read_to_vec().unwrap()).unwrap();
        assert!(!text.contains(KEY), "{method} {path} shows the key");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn get(&self, path: &str) -> Value {
        let (status, answer) = self.call("GET", path, &Value::Null);
        assert_eq!(status, 200, "{path}: {answer}");
        answer
    }

    fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.call("POST", path, &body);
        assert_eq!(status, 200, "{path}: {answer}");
        answer
    }

    /// The error of a call that is refused.
    fn refused(&self, method: &str, path: &str, body: Value) -> String {
        let (status, answer) = self.call(method, path, &body);
        assert_eq!(status, 400, "{path}: {answer}");
        answer["error"].as_str().unwrap().to_string()
    }

    /// Follow a review as the app does, with the last number it has seen, until
    /// the agent is done. Returns the review and its rows by number.
    fn follow(&self, id: &str) -> (Value, BTreeMap<i64, Value>) {
        let mut rows = BTreeMap::new();
        let mut after = 0;
        let until = Instant::now() + Duration::from_secs(90);
        loop {
            let seen = self.get(&format!("reviews/{id}?after={after}"));
            for item in seen["items"].as_array().unwrap() {
                let seq = item["seq"].as_i64().unwrap();
                after = after.max(seq);
                rows.insert(seq, item.clone());
            }
            if seen["review"]["state"] != "running" {
                let open = rows.values().find(|i| i["running"] == true);
                assert!(open.is_none(), "{open:?}");
                return (seen["review"].clone(), rows);
            }
            assert!(Instant::now() < until, "still running: {seen:#}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // The databases close with the last holder of the daemon.
        if let Some(daemon) = self.daemon.take() {
            let until = Instant::now() + Duration::from_secs(20);
            while Arc::strong_count(&daemon) > 1 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// The stand-in provider: answers the next script, and keeps each request.
struct Provider {
    server: Arc<tiny_http::Server>,
    turns: Arc<Mutex<VecDeque<Vec<Value>>>>,
    bodies: Arc<Mutex<Vec<String>>>,
}

impl Provider {
    fn new() -> Provider {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let turns: Arc<Mutex<VecDeque<Vec<Value>>>> = Arc::default();
        let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
        let (listening, script, got) = (server.clone(), turns.clone(), bodies.clone());
        std::thread::spawn(move || {
            for mut request in listening.incoming_requests() {
                let key = request.headers().iter().find(|h| h.field.equiv("Authorization"));
                assert_eq!(key.unwrap().value.as_str(), format!("Bearer {KEY}"));
                if request.url().ends_with("/models") {
                    let list = r#"{"data":[{"id":"stand-in-model"},{"id":"stand-in-audio"}]}"#;
                    let _ = request.respond(tiny_http::Response::from_string(list));
                    continue;
                }
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                got.lock().unwrap().push(body);
                let items = script.lock().unwrap().pop_front().unwrap_or_default();
                let mut stream = String::new();
                for (i, item) in items.iter().enumerate() {
                    let done = json!({ "type": "response.output_item.done", "output_index": i, "item": item });
                    stream += &format!("data: {done}\n\n");
                }
                let usage = json!({ "input_tokens": 100, "output_tokens": 10 });
                let end = json!({ "type": "response.completed", "response": { "usage": usage } });
                stream += &format!("data: {end}\n\n");
                let _ = request.respond(tiny_http::Response::from_string(stream));
            }
        });
        Provider { server, turns, bodies }
    }

    fn play(&self, turns: Vec<Vec<Value>>) {
        *self.turns.lock().unwrap() = turns.into();
    }

    /// The body of the last request.
    fn last(&self) -> Value {
        serde_json::from_str(self.bodies.lock().unwrap().last().unwrap()).unwrap()
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({ "type": "function_call", "call_id": id, "name": name, "arguments": args.to_string() })
}

fn say(text: &str) -> Value {
    json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] })
}

fn output(body: &Value, id: &str) -> String {
    let items = body["input"].as_array().unwrap().iter();
    let found = items
        .filter(|i| i["type"] == "function_call_output" && i["call_id"] == id)
        .map(|i| i["output"].as_str().unwrap().to_string())
        .next();
    found.unwrap_or_else(|| panic!("no output of {id}: {body:#}"))
}

/// A `gh` in a folder of its own, for `PATH`.
fn fake_gh(dir: &Path, base: &str, head: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let pull = json!({
        "number": 7, "title": "Change the order route", "body": "", "author": { "login": "dev" },
        "baseRefName": "main", "baseRefOid": base, "headRefName": "feat/x", "headRefOid": head,
        "url": "https://github.com/o/shop/pull/7", "state": "OPEN", "isDraft": false,
        "updatedAt": "2026-12-01T10:00:00Z", "statusCheckRollup": [{ "state": "SUCCESS" }],
    });
    std::fs::write(dir.join("pull.json"), pull.to_string()).unwrap();
    std::fs::write(dir.join("pulls.json"), json!([pull]).to_string()).unwrap();
    let gh = dir.join("gh");
    let script = r#"#!/bin/sh
here="$(dirname "$0")"
case "$*" in
"api user") echo '{"login":"dev"}';;
"pr list "*) cat "$here/pulls.json";;
"pr view 7 "*) cat "$here/pull.json";;
"api --method POST repos/{owner}/{repo}/pulls/7/reviews --input -")
  cat > "$here/sent.json"; echo '{"html_url":"https://github.com/o/shop/pull/7#pullrequestreview-1"}';;
*) echo "gh does not know: $*" >&2; exit 1;;
esac
"#;
    std::fs::write(&gh, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    gh
}

/// A `codex` and a `claude` nobody is signed in to: the daemon looks at both,
/// and must not find the user's own.
fn fake_clis(dir: &Path) {
    let script = r#"#!/bin/sh
case "$*" in
--version) echo "1.2.3 (stand-in)";;
"login status") echo "Not logged in" >&2; exit 1;;
"auth status") echo '{"loggedIn":false,"authMethod":"none"}'; exit 1;;
*) echo "not expected: $*" >&2; exit 9;;
esac
"#;
    use std::os::unix::fs::PermissionsExt;
    for name in ["codex", "claude"] {
        std::fs::write(dir.join(name), script).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

const SHOP: &str = "from fastapi import FastAPI\n\napp = FastAPI()\n\n\n@app.post(\"/orders\")\ndef create_order(body: dict):\n    return {\"id\": 1}\n";
const WEB: &str =
    "export async function order(body) {\n  return fetch(\"/orders\", { method: \"POST\", body: JSON.stringify(body) });\n}\n";

fn finding() -> Value {
    json!({
        "kind": "contract", "severity": "high", "title": "The answer lost its `id`",
        "body": "`web` reads `id` from the answer of `POST /orders`; it is called `order_id` now.",
        "file": "app.py", "line": 9, "side": "new", "quote": "    return {\"order_id\": 1}",
        "confidence": "verified", "challenge": "Looked for a reader of `order_id` in both repositories: none.",
        "fix": "Answer with both names until `web` is changed.",
    })
}

fn finish() -> Value {
    json!({ "verdict": "request_changes", "summary": "It breaks `web`." })
}

#[test]
fn a_review_from_the_settings_to_github_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (shop, web) = (root.join("work/shop"), root.join("work/web"));
    repository(&shop, &[("app.py", SHOP)]);
    repository(&web, &[("order.js", WEB)]);
    let base = git(&shop, &["rev-parse", "HEAD"]);
    git(&shop, &["checkout", "-q", "-b", "feat/x"]);
    std::fs::write(shop.join("app.py"), SHOP.replace("\"id\"", "\"order_id\"")).unwrap();
    git(&shop, &["commit", "-q", "-am", "Rename the id"]);
    let head = git(&shop, &["rev-parse", "HEAD"]);
    git(&shop, &["checkout", "-q", "main"]);
    session(&root.join("codex"), 1, &shop);
    session(&root.join("codex"), 2, &web);

    // The only test of this file: nothing else reads the environment meanwhile.
    let gh = fake_gh(&root.join("bin"), &base, &head);
    fake_clis(&root.join("bin"));
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", root.join("bin").display()));
    std::env::remove_var("OPENAI_API_KEY");
    std::env::remove_var("ANTHROPIC_API_KEY");

    let served = Served::open(&root);
    let daemon = served.daemon.clone().unwrap();
    daemon.add_repo(&shop).unwrap();
    daemon.add_repo(&web).unwrap();
    // Where a CLI finds the graph tools: this daemon, at the port it got.
    let tools = argus_board::Host::mcp_url(daemon.as_ref()).unwrap();
    assert_eq!(tools, served.base.replace("/argus/api", "/mcp"));
    drop(daemon);

    // Settings: no model is assumed, and the key goes in but never out.
    let projects = served.get("projects");
    let projects = projects["projects"].as_array().unwrap();
    let project = projects.iter().find(|p| p["name"] == "shop").unwrap()["id"].clone();
    let settings = served.get("reviewer");
    assert_eq!(settings["route"]["use"], Value::Null);
    assert_eq!(settings["gh"], json!({ "path": gh, "login": "dev" }));
    let branches = json!({ "kind": "branches", "base": "main", "head": "feat/x" });
    let wanted = json!({ "project_id": project, "target": branches });
    assert!(served.refused("POST", "reviews", wanted.clone()).contains("Settings"));
    let provider = Provider::new();
    let base_url = format!("http://{}/v1", provider.server.server_addr());
    let connected = served.post("providers/openai", json!({ "api_key": KEY, "base_url": base_url }));
    assert_eq!(connected["providers"][0]["path"], json!(root.join("bin/codex")));
    assert_eq!(connected["providers"][2]["key"], "file");
    let models = served.get("providers/openai/models")["models"].clone();
    assert_eq!(
        (models.as_array().unwrap().len(), &models[0]["id"]),
        (1, &json!("stand-in-model"))
    );
    assert!(served
        .refused("POST", "reviews", wanted.clone())
        .contains("has no model"));
    served.post("providers/openai", json!({ "models": models }));
    let settings = served.post("reviewer", json!({ "max_tokens": 3_000_000 }));
    assert_eq!(
        (&settings["max_tokens"], &settings["route"]["label"]),
        (&json!(3_000_000), &json!("stand-in-model · medium"))
    );

    let targets = served.get(&format!("reviewer/targets?project={}", project.as_str().unwrap()));
    assert_eq!(
        (&targets["prs"][0]["number"], &targets["prs"][0]["checks"]),
        (&json!(7), &json!("pass"))
    );
    assert!(
        targets["branches"].as_array().unwrap().contains(&json!("feat/x")),
        "{targets}"
    );

    // The review: the consumer is in the other repository's own graph.
    provider.play(vec![
        vec![
            call("diff", "read_diff", json!({ "paths": ["app.py"] })),
            call("who", "find_consumers", json!({ "target": "POST /orders" })),
            call("outline", "get_file_outline", json!({ "file": "app.py" })),
        ],
        vec![call("finding", "report_finding", finding())],
        vec![call("end", "finish_review", finish())],
    ]);
    let started = served.post("reviews", wanted.clone());
    assert_eq!(started["state"], "running", "{started}");
    let id = started["id"].as_str().unwrap().to_string();
    let (review, rows) = served.follow(&id);
    assert_eq!(review["verdict"], "request_changes", "{review:#}\n{rows:#?}");
    assert_eq!((&review["project"], &review["head"]), (&json!("shop"), &json!(head)));
    let body = provider.last();
    let who = output(&body, "who");
    assert!(who.contains("## web") && who.contains("order.js"), "{who}");
    let used = who.lines().find(|l| l.contains("order.js")).unwrap();
    assert!(used.contains("[unresolved"), "never shown as a known link: {used}");
    let outline = output(&body, "outline");
    assert!(
        outline.contains("create_order") && outline.contains("not the version under review"),
        "{outline}"
    );
    let kinds: Vec<&str> = rows.values().map(|i| i["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["tool", "tool", "tool", "finding", "verdict"]);
    assert!(served
        .refused("GET", &format!("reviews/{id}/github"), Value::Null)
        .contains("pull request"));

    // The reason of a dismissal is a convention in the repository's memory.
    let judged = json!({ "state": "dismissed", "reason": "Every client of orders tolerates renamed fields" });
    served.post(&format!("reviews/{id}/findings/f1"), judged);
    provider.play(vec![
        vec![call(
            "recall",
            "recall_memory",
            json!({ "query": "orders clients renamed fields" }),
        )],
        vec![say("You told me so.")],
    ]);
    served.post(
        &format!("reviews/{id}/message"),
        json!({ "text": "Why was f1 dismissed?" }),
    );
    let (review, rows) = served.follow(&id);
    assert_eq!(review["state"], "idle", "{review:#}");
    assert_eq!(rows.values().last().unwrap()["text"], "You told me so.");
    let facts = output(&provider.last(), "recall");
    assert!(
        facts.contains("tolerates renamed fields") && facts.contains("convention"),
        "{facts}"
    );

    // After a restart everything is there, and the pull request goes to GitHub
    // only when the user says so.
    drop(served);
    let served = Served::open(&root);
    let kept = served.get(&format!("reviews/{id}"));
    assert_eq!(kept["review"], review);
    assert_eq!(kept["items"].as_array().unwrap().len(), rows.len());
    provider.play(vec![
        vec![
            call("diff", "read_diff", json!({ "paths": ["app.py"] })),
            call("search", "search_code", json!({ "pattern": "order_id" })),
        ],
        vec![call("finding", "report_finding", finding())],
        vec![call("end", "finish_review", finish())],
    ]);
    let wanted = json!({ "project_id": project, "target": { "kind": "pr", "number": 7 } });
    let pull = served.post("reviews", wanted)["id"].as_str().unwrap().to_string();
    let (review, _) = served.follow(&pull);
    assert_eq!(review["title"], "#7 Change the order route", "{review:#}");
    assert_eq!(review["stage"]["checks"], "pass");
    let first = provider.last()["input"][0]["content"][0]["text"].to_string();
    assert!(
        first.contains("tolerates renamed fields"),
        "earlier notes are given at the start: {first}"
    );
    let shown = served.get(&format!("reviews/{pull}/github"));
    assert_eq!(
        (&shown["comments"][0]["path"], &shown["comments"][0]["line"]),
        (&json!("app.py"), &json!(8))
    );
    assert!(!root.join("bin/sent.json").exists());
    let posted = served.post(&format!("reviews/{pull}/github"), json!({ "event": "COMMENT" }));
    assert!(posted["url"].as_str().unwrap().starts_with("https://github.com/"));
    let sent: Value = serde_json::from_str(&std::fs::read_to_string(root.join("bin/sent.json")).unwrap()).unwrap();
    assert_eq!((&sent["body"], &sent["commit_id"]), (&shown["body"], &json!(head)));

    // The Board finds them for an issue of that branch: first the review of the branch,
    // and once GitHub has named the pull request, the newer one of that. The finding
    // that was dismissed is not counted. The newest recording of the repository is there too.
    let issue = json!({ "project_id": project, "title": "Rename the id", "branch": "feat/x", "worktree": shop });
    let issue = served.post("board/issues", issue)["id"].as_str().unwrap().to_string();
    let after = served.get(&format!("board/issues/{issue}/after"));
    let made_at = |review: &str| served.get(&format!("reviews/{review}"))["review"]["created_at"].clone();
    assert_eq!(
        after["review"],
        json!({ "id": id, "state": "idle", "findings": 0, "made_at": made_at(&id) }),
        "{after}"
    );
    assert_eq!(
        (&after["pull_request"], &after["profile"], &after["base"]),
        (&Value::Null, &Value::Null, &json!("main"))
    );
    assert_eq!(after["changes"], json!({ "files": 0, "added": 0, "removed": 0 }));
    assert_eq!(after["conflicts"]["files"], json!([]));
    let stacks = root.join("orders.folded");
    std::fs::write(&stacks, format!("create_order ({}/app.py:7) 60\n", shop.display())).unwrap();
    let import = json!({ "path": stacks, "repo": shop, "title": "Orders under load" });
    let recorded = served.post("profiles/import", import)["profile"].clone();
    let after = served.get(&format!("board/issues/{issue}/after?remote=1"));
    assert_eq!(
        after["pull_request"],
        json!({
            "number": 7, "url": "https://github.com/o/shop/pull/7", "state": "open", "mergeable": "unknown",
            "checked_at": after["pull_request"]["checked_at"],
        }),
        "{after}"
    );
    assert_eq!(
        after["review"],
        json!({ "id": pull, "state": "idle", "findings": 1, "made_at": made_at(&pull) })
    );
    let seconds = recorded["recorded_at"].as_i64().unwrap() / 1000;
    assert_eq!(
        after["profile"],
        json!({ "id": recorded["id"], "name": "Orders under load", "recorded_at": seconds }),
        "{recorded}"
    );
    assert!(seconds > 1_700_000_000 && seconds < 100_000_000_000, "{seconds}");
    // Its title is in no answer.
    assert!(!after.to_string().contains("Rename"), "{after}");

    let list = served.get(&format!("reviews?project={}", project.as_str().unwrap()));
    let ids: Vec<&str> = list["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [pull.as_str(), id.as_str()]);
    let (_, deleted) = served.call("DELETE", &format!("reviews/{id}"), &Value::Null);
    assert_eq!(deleted, json!({ "deleted": true }));
    assert!(served
        .refused("GET", &format!("reviews/{id}"), Value::Null)
        .contains("no such review"));
}
