//! Chats with Codex (desktop/DESIGN.md section 14) through a real daemon and
//! socket: with a stand-in for Codex's server, and, when it is asked for, with
//! the real Codex against a stand-in for OpenAI.

use argus_core::codex_setup::{CodexRoute, CodexSetup};
use argus_proxy::server::{serve as serve_here, Config, Daemon, ReadSetup, Serving};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod common;

/// Codex's server as the tests of the chats use it.
const CODEX: &str = include_str!("../../argus-chat/tests/common/codex.sh");

/// Both tests change this process's environment, so one goes after the other.
static ENVIRONMENT: Mutex<()> = Mutex::new(());

struct Served {
    daemon: Arc<Daemon>,
    serving: Serving,
    base: String,
    agent: ureq::Agent,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.daemon.end_runs();
        self.serving.end();
    }
}

type Answer = (u16, Value);

fn read(response: ureq::http::Response<ureq::Body>) -> Answer {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

impl Served {
    /// A daemon on a free port. `upstream` is where it finds OpenAI.
    fn new(place: &Place, upstream: &str) -> Served {
        let mut cfg = Config::new(place.root.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(place.home.clone());
        cfg.upstream_api = upstream.to_string();
        // The command line reads Codex's settings; here a file says where they lead.
        let elsewhere = place.root.join("elsewhere");
        cfg.codex_setup = ReadSetup::new(move || CodexSetup {
            route: match std::fs::read_to_string(&elsewhere) {
                Ok(why) => CodexRoute::Elsewhere(why),
                Err(_) => CodexRoute::Open,
            },
            ..CodexSetup::default()
        });
        let daemon = Daemon::open(cfg).unwrap();
        let serving = serve_here(&daemon).unwrap();
        let addr = serving.address;
        let config = ureq::Agent::config_builder().http_status_as_error(false);
        let config = config.timeout_global(Some(Duration::from_secs(40))).build();
        Served {
            daemon,
            serving,
            base: format!("http://{addr}/argus/api/"),
            agent: ureq::Agent::new_with_config(config),
        }
    }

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

    /// Look at `path` until `until` is true of it.
    fn until(&self, path: &str, until: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let seen = self.get(path);
            if until(&seen) {
                return seen;
            }
            assert!(Instant::now() < end, "GET {path}: {seen:#}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn state(&self, id: &str, state: &str) -> Value {
        self.until(&format!("chat/{id}"), |chat| chat["thread"]["state"] == state)
    }
}

/// Throwaway folders with a repository that Codex knows.
struct Place {
    root: PathBuf,
    repo: PathBuf,
    bin: PathBuf,
    /// Codex's home folder.
    home: PathBuf,
    _dir: tempfile::TempDir,
    _one: MutexGuard<'static, ()>,
}

fn run(program: &str, args: &[&str], dir: &Path, input: &str) {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success(), "{program} {args:?}");
}

impl Place {
    fn new() -> Place {
        let one = ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (repo, bin, home) = (root.join("work/repo-a"), root.join("bin"), root.join("codex"));
        for folder in [&repo, &bin, &home, &root.join("home")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(repo.join("a.rs"), "fn warm_cache() {}\n").unwrap();
        let who = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
        run("git", &["init", "-q", "-b", "main"], &repo, "");
        run("git", &["add", "."], &repo, "");
        run("git", &[&who[..], &["commit", "-q", "-m", "Add a"]].concat(), &repo, "");
        Place {
            root,
            repo,
            bin,
            home,
            _dir: dir,
            _one: one,
        }
    }
}

fn is_alive(pid: &str) -> bool {
    let probe = Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status();
    probe.unwrap().success()
}

/// Whether the process ends within a moment.
fn ends(pid: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while is_alive(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    !is_alive(pid)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn items(chat: &Value) -> &Vec<Value> {
    chat["items"].as_array().unwrap()
}

#[test]
fn the_chats_over_http() {
    let place = Place::new();
    // One Codex session makes the repository a project.
    let day = place.home.join("sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let meta = json!({ "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta",
                       "payload": { "id": "thread-0", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": place.repo,
                                    "originator": "codex_cli_rs", "source": "cli" } });
    let session = day.join("rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl");
    std::fs::write(session, format!("{meta}\n")).unwrap();
    // Written by another process: one that this process has open for writing
    // while a test starts a program could not be run.
    run("sh", &["-c", "cat > codex && chmod +x codex"], &place.bin, CODEX);
    for (name, text) in [("version", "0.160.0"), ("config", "{}")] {
        std::fs::write(place.bin.join(name), text).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(place.bin.clone()).chain(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());
    let api = Served::new(&place, "http://127.0.0.1:9/v1");
    let file = |name: &str| std::fs::read_to_string(place.bin.join(name)).unwrap_or_default();

    let page = api.get("chat");
    assert_eq!(
        (&page["codex"]["path"], &page["threads"]),
        (&json!(place.bin.join("codex")), &json!([]))
    );
    let page = api.until("chat", |page| page["codex"]["account"] == "ChatGPT Pro");
    assert_eq!(
        (&page["codex"]["ready"], &page["through"]),
        (&json!(true), &json!(true))
    );
    // Codex's settings name no address, so it is given this daemon's.
    let own = api.base.trim_end_matches("/argus/api/");
    assert!(
        file("started").contains(&format!("arg openai_base_url=\"{own}/v1\"\n")),
        "{}",
        file("started")
    );

    // A page on another site cannot start Codex, nor say yes to anything.
    let new = json!({ "folder": place.repo, "text": "hello" });
    let json_type = ("Content-Type", "application/json");
    for path in ["chat", "chat/x/answer"] {
        for headers in [
            vec![],
            vec![("Content-Type", "text/plain")],
            vec![json_type, ("Origin", "https://evil.example")],
        ] {
            let (status, answer) = api.send(path, &headers, &new);
            assert_eq!(status, 403, "{path} {headers:?}: {answer}");
        }
    }

    // Settings for Codex that lie in the folder wait for the user, and the app is told so by a key.
    let settings = place.repo.join(".codex");
    std::fs::create_dir(&settings).unwrap();
    std::fs::write(settings.join("config.json"), r#"{"model":"x"}"#).unwrap();
    let (status, no) = api.try_post("chat", new);
    assert_eq!((status, &no["needs"]), (400, &json!("trust")), "{no}");
    assert!(text(&no["error"]).contains("They set \u{201c}model\u{201d}."), "{no}");
    std::fs::remove_dir_all(&settings).unwrap();

    let project = api.get("projects")["projects"][0]["id"].clone();
    let new = json!({ "project_id": project, "place": "new_worktree", "text": "Hello in a tree", "access": "ask" });
    let thread = api.post("chat", new);
    let id = text(&thread["id"]);
    let made = place.root.join("data/worktrees/repo-a/chat-hello-in-a-tree");
    assert_eq!((&thread["cwd"], &thread["worktree"]), (&json!(made), &json!(true)));
    assert_eq!((&thread["project_id"], text(&thread["project"])), (&project, "repo-a"));
    assert!(made.join("a.rs").is_file(), "a checkout of the project");
    assert_eq!(text(&thread["branch"]), "argus/chat-hello-in-a-tree");
    let started = file("heard");
    let started = started.lines().find(|line| line.contains("\"thread/start\"")).unwrap();
    assert!(
        started.contains(&format!("{own}/mcp?repo={}", made.display())),
        "{started}"
    );
    assert!(
        started.contains(r#""approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":"read-only""#),
        "{started}"
    );
    api.state(id, "idle");

    api.post(&format!("chat/{id}/send"), json!({ "text": "ask me" }));
    let chat = api.state(id, "waiting");
    let answer = format!("chat/{id}/answer");
    let (status, no) = api.try_post(&answer, json!({ "question": "q0", "choice": "accept" }));
    assert_eq!(
        (status, no),
        (400, json!({ "error": "This question is not open any more." }))
    );
    api.post(
        &answer,
        json!({ "question": chat["questions"][0]["id"], "choice": "accept" }),
    );
    api.state(id, "idle");
    assert!(file("answers").contains(r#"{"decision":"accept"}"#));
    let threads = api.get("chat")["threads"].clone();
    assert_eq!((threads.as_array().unwrap().len(), &threads[0]["id"]), (1, &json!(id)));

    // The user sends Codex elsewhere: the chats go on, and the page says so.
    let why = "Codex goes to the company's own address.";
    std::fs::write(place.root.join("elsewhere"), why).unwrap();
    let page = api.until("chat", |page| {
        page["through"] == false && page["codex"]["ready"] == true
    });
    assert_eq!(text(&page["route_note"]), why);
    api.until("chat", |_| file("started").matches("start\n").count() == 2);
    let started = file("started");
    let last = started.rsplit("start\n").next().unwrap();
    assert!(!last.contains("openai_base_url"), "{last}");

    api.post(&format!("chat/{id}/send"), json!({ "text": "wait" }));
    let began = Instant::now();
    drop(api);
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    assert_eq!(
        file("started").matches("start\n").count(),
        file("started").matches("end\n").count()
    );
}

/// A server with one model on this computer, and the bodies it got. Where it may write files it
/// writes one, and else it says what it sees.
fn small_model() -> (String, Arc<Mutex<Vec<Value>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            if request.method() != &tiny_http::Method::Post {
                let list = json!({ "object": "list", "data": [{ "id": "small", "object": "model" }] });
                let _ = request.respond(tiny_http::Response::from_string(list.to_string()));
                continue;
            }
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or(Value::Null);
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let last = messages.last().cloned().unwrap_or_default();
            let can_write = body["tools"].to_string().contains("\"write_file\"");
            let delta = match last["role"] == "user" && can_write {
                true => {
                    let args = json!({ "path": "new.rs", "text": "fn b() {}\n" }).to_string();
                    let call = json!({ "index": 0, "id": "call_1", "type": "function",
                                       "function": { "name": "write_file", "arguments": args } });
                    json!({ "role": "assistant", "tool_calls": [call] })
                }
                false => json!({ "role": "assistant", "content": "It warms the cache." }),
            };
            let end = if delta["content"].is_string() {
                "stop"
            } else {
                "tool_calls"
            };
            let piece = |delta: Value, end: Value| {
                let choice = json!({ "index": 0, "delta": delta, "finish_reason": end });
                format!("data: {}\n\n", json!({ "choices": [choice] }))
            };
            let usage = json!({ "choices": [], "usage": { "prompt_tokens": 700, "completion_tokens": 9 } });
            let (words, end) = (piece(delta, Value::Null), piece(json!({}), json!(end)));
            log.lock().unwrap().push(body);
            let kind = tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap();
            let answer = format!("{words}{end}data: {usage}\n\ndata: [DONE]\n\n");
            let _ = request.respond(tiny_http::Response::from_string(answer).with_header(kind));
        }
    });
    (base, received)
}

#[test]
fn a_model_of_this_computer_answers_in_chats_without_codex() {
    let place = Place::new();
    run("sh", &["-c", "cat > codex && chmod +x codex"], &place.bin, CODEX);
    for (name, text) in [("version", "0.160.0"), ("config", "{}")] {
        std::fs::write(place.bin.join(name), text).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(place.bin.clone()).chain(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());
    let (address, asked) = small_model();
    let api = Served::new(&place, "http://127.0.0.1:9/v1");
    api.post("local-models/add", json!({ "address": address, "served": "small" }));
    let page = api.until("chat", |page| page["codex"]["ready"] == true);
    let own = page["models"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((&own["id"], &own["agent"]), (&json!("local/small"), &json!("argus")));

    // One with each of them; the model says whose it is.
    let codex = api.post("chat", json!({ "folder": place.repo, "text": "Hello" }));
    assert!(codex["agent"].is_null(), "{codex}");
    api.state(text(&codex["id"]), "idle");
    let new = json!({ "folder": place.repo, "text": "What does a.rs do?", "model": "local/small", "access": "read" });
    let chat = api.post("chat", new);
    let id = text(&chat["id"]);
    assert_eq!((&chat["agent"], &chat["state"]), (&json!("argus"), &json!("running")));
    let done = api.state(id, "idle");
    let said: Vec<&str> = items(&done).iter().map(|item| text(&item["text"])).collect();
    assert_eq!(said, ["What does a.rs do?", "It warms the cache.", "discuss"]);
    assert_eq!(done["thread"]["tokens"]["context"], 700);
    let pace = text(&items(&done)[2]["why"]);
    assert!(pace.starts_with("first words after ") && pace.ends_with(" s"), "{pace}");
    assert!(done["thread"]["tokens"]["window"].as_u64() > Some(700), "{done}");
    {
        let asked = asked.lock().unwrap();
        let sent = asked[0].to_string();
        assert!(
            sent.contains("What does a.rs do?") && sent.contains("files stay as they are"),
            "{sent}"
        );
        assert!(!sent.contains("\"write_file\""), "it can only read: {sent}");
    }
    let ids = |page: &Value| -> Vec<String> {
        let threads = page["threads"].as_array().unwrap().iter();
        threads.map(|thread| text(&thread["id"]).to_string()).collect()
    };
    assert!(ids(&api.get("chat")).contains(&id.to_string()));
    assert!(ids(&api.get("chat")).contains(&text(&codex["id"]).to_string()));
    let list = api.get("chat/threads");
    assert_eq!((ids(&list), &list["next"]), (vec![id.to_string()], &Value::Null));
    assert!(ids(&api.get("chat/threads?search=warms")).contains(&id.to_string()));
    assert!(ids(&api.get("chat/threads?search=nothing")).is_empty());

    // It changes files in a worktree of its own.
    api.post(&format!("chat/{id}/send"), json!({ "text": "Add b", "access": "work" }));
    let done = api.state(id, "idle");
    let dir = PathBuf::from(text(&done["thread"]["cwd"]));
    assert!(dir.starts_with(place.root.join("data/worktrees")), "{done}");
    assert_eq!(std::fs::read_to_string(dir.join("new.rs")).unwrap(), "fn b() {}\n");
    assert!(!place.repo.join("new.rs").exists());
    let (status, no) = api.try_post(
        &format!("chat/{id}/send"),
        json!({ "text": "Hi", "model": "gpt-6.2-sol" }),
    );
    assert!(status == 400 && text(&no["error"]).contains("Begin a new chat"), "{no}");
    drop(api);

    // Codex cannot be used any more. The chats with this model are there as before, also a new one
    // that names no model, since Codex's settings name this one.
    std::fs::write(place.bin.join("version"), "0.100.0").unwrap();
    std::fs::write(place.home.join("config.toml"), "model = \"local/small\"\n").unwrap();
    let api = Served::new(&place, "http://127.0.0.1:9/v1");
    let page = api.until("chat", |page| text(&page["codex"]["error"]).contains("too old"));
    assert_eq!(
        (ids(&page), &page["models"][0]["id"]),
        (vec![id.to_string()], &json!("local/small"))
    );
    let list = api.get("chat/threads");
    assert!(ids(&list) == [id] && text(&list["error"]).contains("too old"), "{list}");
    assert!(ids(&api.get("chat/threads?archived=1")).is_empty());
    let new = api.post(
        "chat",
        json!({ "folder": place.repo, "text": "And now?", "place": "folder" }),
    );
    assert_eq!((&new["agent"], &new["model"]), (&json!("argus"), &json!("local/small")));
    api.state(text(&new["id"]), "idle");
    // The one from before goes on in its conversation: nothing of it is told anew.
    api.post(
        &format!("chat/{id}/send"),
        json!({ "text": "Is it good?", "access": "read" }),
    );
    assert_eq!(items(&api.state(id, "idle")).len(), 10);
    let asked = asked.lock().unwrap();
    let last = asked.last().unwrap()["messages"].as_array().unwrap();
    let users = last.iter().filter(|message| message["role"] == "user").count();
    assert_eq!(users, 3, "{last:#?}");
}

/// A command that Codex runs in its sandbox reaches this daemon as soon as the user
/// gave it the network. It must not answer the question that Codex asked about it.
#[cfg(target_os = "macos")]
#[test]
fn a_program_in_a_sandbox_cannot_act_for_the_user() {
    let place = Place::new();
    let api = Served::new(&place, "http://127.0.0.1:9/v1");
    let curl = |sandbox: &[&str], path: &str, more: &[&str]| {
        let url = format!("{}{path}", api.base);
        let start = ["/usr/bin/curl", "-s", "-m", "30", "-w", "\n%{http_code}"];
        common::by_the_user(&[sandbox, &start, more, &[&url]].concat())
    };
    let inside = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)"];
    if curl(&inside, "chat", &[]).trim().is_empty() {
        return; // This test runs in a sandbox itself, and there is none in another.
    }
    let post = ["-X", "POST", "-H", "Content-Type: application/json", "-d", "{}"];
    for path in [
        "chat",
        "chat/x/answer",
        "projects/x/git",
        "board/issues",
        "reviews",
        "providers/x",
    ] {
        let refused = curl(&inside, path, &post);
        assert!(
            refused.contains("a program that runs in a sandbox") && refused.ends_with("\n403"),
            "{path}: {refused}"
        );
        let answered = curl(&[], path, &post);
        assert!(!answered.ends_with("\n403"), "{path}: {answered}");
        // An agent that has no sandbox: the daemon runs in this process, and this starts it.
        let url = format!("{}{path}", api.base);
        let agent = Command::new("/usr/bin/curl")
            .args(["-s", "-m", "30"])
            .args(post)
            .arg(&url)
            .output();
        let refused = String::from_utf8(agent.unwrap().stdout).unwrap();
        assert!(refused.contains("a program that Argus started"), "{path}: {refused}");
    }
    // What Argus's page asks for comes from a browser, and that runs in one too.
    assert!(curl(&inside, "chat", &[]).ends_with("\n200"));
    assert!(curl(&inside, "settings", &post).ends_with("\n200"));
}

/// What the model does: a word in the last message decides, and after a command
/// it says that it is done.
fn model_answer(body: &Value) -> String {
    let input = body["input"].as_array().cloned().unwrap_or_default();
    let kind = |item: &Value| item["type"].as_str().unwrap_or("message").to_string();
    let said = |item: &Value| {
        let parts = item["content"].as_array().into_iter().flatten();
        parts.filter_map(|part| part["text"].as_str()).collect::<String>()
    };
    // The messages since the last answer. Codex's own instructions are among them.
    let new = input.iter().rev();
    let new = new.take_while(|item| kind(item) == "message" && item["role"] != "assistant");
    let typed: String = new
        .filter(|item| item["role"] == "user")
        .map(said)
        .filter(|text| !text.contains("environment_context"))
        .collect();
    // Argus writes the first letter as a capital one.
    let says = |words: &str| typed.to_lowercase().contains(words);
    let command = |command: String, more: Value| {
        let mut args = json!({ "cmd": command, "yield_time_ms": 25_000 });
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        // The models that write their calls as a script have no such tool themselves.
        match body.to_string().contains(r#""name":"exec""#) {
            true => json!({ "type": "custom_tool_call", "call_id": "call", "name": "exec",
                            "input": format!("const r = await tools.exec_command({args}); text(r.output);") }),
            false => {
                json!({ "type": "function_call", "call_id": "call", "name": "exec_command", "arguments": args.to_string() })
            }
        }
    };
    let message = |text: &str| json!({ "type": "message", "role": "assistant", "id": "msg", "content": [{ "type": "output_text", "text": text }] });
    let item = if input.iter().any(|item| kind(item) == "compaction_trigger") {
        json!({ "type": "compaction", "encrypted_content": "summary" })
    } else if let Some(file) = says("make ").then(|| typed.split_whitespace().last()).flatten() {
        let asks = json!({ "sandbox_permissions": "require_escalated", "justification": "Outside?" });
        command(format!("touch {file}"), asks)
    } else if says("slowly") {
        command("sleep 2".into(), json!({}))
    } else if says("forever") {
        command("echo $$ > pid; exec sleep 25".into(), json!({}))
    } else if says("serve") {
        // The model does not wait for its end.
        command("echo $$ > pid; exec sleep 26".into(), json!({ "yield_time_ms": 500 }))
    } else {
        message(if typed.is_empty() { "Done." } else { "Hello." })
    };
    let usage = json!({ "input_tokens": 1000, "input_tokens_details": { "cached_tokens": 900 },
                        "output_tokens": 50, "output_tokens_details": { "reasoning_tokens": 30 }, "total_tokens": 1050 });
    let events = [
        json!({ "type": "response.created", "response": { "id": "r" } }),
        json!({ "type": "response.output_item.done", "item": item }),
        json!({ "type": "response.completed", "response": { "id": "r", "usage": usage } }),
    ];
    let line = |event: &Value| format!("event: {}\ndata: {event}\n\n", text(&event["type"]));
    events.iter().map(line).collect()
}

/// A stand-in for OpenAI, and the bodies it got.
fn openai() -> (String, Arc<Mutex<Vec<Value>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            if !request.url().ends_with("/responses") || request.method() != &tiny_http::Method::Post {
                let _ = request.respond(tiny_http::Response::from_string("{}").with_status_code(404));
                continue;
            }
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or(Value::Null);
            let answer = model_answer(&body);
            log.lock().unwrap().push(body);
            let kind = tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap();
            let _ = request.respond(tiny_http::Response::from_string(answer).with_header(kind));
        }
    });
    (base, received)
}

#[test]
#[ignore = "needs the Codex CLI, 0.160.0 or newer"]
fn a_chat_with_the_real_codex() {
    let place = Place::new();
    let codex = argus_core::programs::find_program("codex").expect("the Codex CLI is not installed");
    println!("{}", codex.display());
    // Nothing leaves this machine, and nothing here belongs to a real account.
    for (name, value) in [
        ("HOME", place.root.join("home").as_os_str()),
        ("HTTPS_PROXY", "http://127.0.0.1:9".as_ref()),
        ("HTTP_PROXY", "http://127.0.0.1:9".as_ref()),
        ("NO_PROXY", "127.0.0.1,localhost".as_ref()),
    ] {
        std::env::set_var(name, value);
    }
    let settings = "model = \"gpt-6-luna\"\nmodel_reasoning_effort = \"low\"\ncli_auth_credentials_store = \"file\"\n\
                    check_for_update_on_startup = false\n[analytics]\nenabled = false\n[features]\napps = false\nplugins = false\n";
    std::fs::write(place.home.join("config.toml"), settings).unwrap();
    let login = json!({ "auth_mode": "apikey", "OPENAI_API_KEY": "made-up" });
    std::fs::write(place.home.join("auth.json"), login.to_string()).unwrap();
    let (upstream, received) = openai();
    let api = Served::new(&place, &upstream);
    let page = api.until("chat", |page| {
        page["codex"]["ready"] == true || page["codex"]["error"] != ""
    });
    assert_eq!(
        (text(&page["codex"]["error"]), text(&page["codex"]["account"])),
        ("", "API key")
    );
    assert_eq!(
        (text(&page["defaults"]["model"]), text(&page["defaults"]["effort"])),
        ("gpt-6-luna", "low")
    );

    let thread = api.post(
        "chat",
        json!({ "folder": place.repo, "text": "hello", "effort": "high" }),
    );
    let id = text(&thread["id"]).to_string();
    assert_eq!((text(&thread["branch"]), text(&thread["effort"])), ("main", "high"));
    let chat = api.state(&id, "idle");
    let kinds: Vec<&str> = items(&chat).iter().map(|item| text(&item["kind"])).collect();
    assert_eq!(kinds, ["user", "assistant", "run"]);
    assert_eq!(
        items(&chat)[2]["tokens"],
        json!({ "input": 1000, "cached": 900, "output": 50, "reasoning": 30 })
    );
    assert!(text(&items(&chat)[2]["label"]).ends_with(" · high"));
    let send = |api: &Served, text: &str| api.post(&format!("chat/{id}/send"), json!({ "text": text }));

    // A command outside of the folder needs a yes.
    let outside = place.root.join("outside.txt");
    send(&api, &format!("make {}", outside.display()));
    let chat = api.state(&id, "waiting");
    let question = &chat["questions"][0];
    assert_eq!(
        (text(&question["kind"]), text(&question["command"])),
        ("command", &*format!("touch {}", outside.display()))
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(!outside.exists(), "nobody said yes");
    api.post(
        &format!("chat/{id}/answer"),
        json!({ "question": question["id"], "choice": "accept" }),
    );
    api.state(&id, "idle");
    assert!(outside.exists());

    // A message into the turn that runs.
    let works = |chat: &Value| {
        items(chat)
            .iter()
            .any(|item| item["kind"] == "tool" && item["running"] == true)
    };
    let at = format!("chat/{id}");
    send(&api, "go slowly");
    api.until(&at, works);
    send(&api, "and politely");
    let chat = api.state(&id, "idle");
    let typed = items(&chat).iter().filter(|item| item["text"] == "and politely");
    assert_eq!(
        typed.map(|item| (&item["ok"], &item["running"])).collect::<Vec<_>>(),
        [(&json!(true), &json!(false))]
    );
    assert_eq!(
        items(&chat).iter().filter(|item| item["kind"] == "run").count(),
        3,
        "no turn of its own"
    );

    // What the model leaves running goes on without its turn, until a stop.
    let commands = |chat: &Value| -> Vec<(bool, String)> {
        let tools = items(chat).iter().filter(|item| item["kind"] == "tool");
        tools
            .map(|item| (item["running"] == true, text(&item["text"]).to_string()))
            .collect()
    };
    let stopped = (false, "stopped".to_string());
    let process = |place: &Place| std::fs::read_to_string(place.repo.join("pid")).unwrap();
    send(&api, "serve it");
    let chat = api.state(&id, "idle");
    assert_eq!(commands(&chat).last().unwrap(), &(true, String::new()));
    let server = process(&place);
    assert!(is_alive(&server));
    // Ending a turn ends its command as well, and only that.
    send(&api, "go on forever");
    api.until(&at, |chat| {
        commands(chat).iter().filter(|(running, _)| *running).count() == 2
    });
    let end = Instant::now() + Duration::from_secs(5);
    while process(&place) == server && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let began = Instant::now();
    assert_eq!(api.post(&format!("{at}/stop"), json!({}))["state"], "idle");
    assert!(began.elapsed() < Duration::from_secs(5));
    let chat = api.until(&at, |chat| commands(chat).last() == Some(&stopped));
    let last = items(&chat).last().unwrap();
    assert_eq!((text(&last["kind"]), text(&last["text"])), ("run", "stopped"));
    assert!(ends(&process(&place)) && is_alive(&server));
    api.post(&format!("{at}/stop"), json!({}));
    api.until(&at, |chat| commands(chat).iter().all(|(running, _)| !running));
    assert!(ends(&server));
    // A stop is no yes.
    let never = place.root.join("never.txt");
    send(&api, &format!("make {}", never.display()));
    api.state(&id, "waiting");
    api.post(&format!("{at}/stop"), json!({}));
    let chat = api.state(&id, "idle");
    assert_eq!(
        (commands(&chat).last().unwrap(), &chat["questions"]),
        (&stopped, &json!([]))
    );
    assert!(!never.exists());

    api.post(&format!("{at}/compact"), json!({}));
    let summarized = |chat: &Value| {
        items(chat)
            .iter()
            .any(|item| text(&item["text"]).starts_with("Codex summarized"))
    };
    api.until(&at, |chat| summarized(chat) && chat["thread"]["state"] == "idle");

    // Another daemon goes on with it.
    let began = Instant::now();
    drop(api);
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    let api = Served::new(&place, &upstream);
    let list = api.until("chat/threads", |list| list["threads"] != json!([]));
    assert_eq!(
        (text(&list["threads"][0]["id"]), text(&list["threads"][0]["source"])),
        (&*id, "argus")
    );
    let chat = api.get(&at);
    assert!(
        summarized(&chat) && text(&items(&chat)[0]["text"]) == "hello",
        "{chat:#}"
    );
    let rows = items(&chat).len();
    send(&api, "hello again");
    let chat = api.until(&at, |chat| {
        items(chat).len() == rows + 3 && chat["thread"]["state"] == "idle"
    });
    assert_eq!(
        (text(&chat["thread"]["last"]), text(&chat["thread"]["effort"])),
        ("Hello.", "high")
    );
    drop(api);

    // The level came with the start, and never as an item of a later message.
    let bodies = received.lock().unwrap();
    assert!(
        bodies.iter().all(|body| body["reasoning"]["effort"] == "high"),
        "{:?}",
        bodies.iter().map(|body| &body["reasoning"]).collect::<Vec<_>>()
    );
    assert!(!bodies
        .iter()
        .any(|body| body["input"].to_string().contains("configuration_update")));
    // Codex would trust the folder by itself. Nobody said so, and its settings stay as they were.
    let now = std::fs::read_to_string(place.home.join("config.toml")).unwrap();
    assert_eq!(now, settings);
}
