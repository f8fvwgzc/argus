//! The daemon between a client and a stand-in provider, over real sockets.
use argus_core::UsageRecord;
use argus_proxy::responses::inspect;
use argus_proxy::server::{bind, Config, Daemon, Settings};
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const STREAM: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}\n\n\
event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\n\
event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":1200,\"input_tokens_details\":{\"cached_tokens\":1000},\"output_tokens\":300,\"output_tokens_details\":{\"reasoning_tokens\":250},\"total_tokens\":1500}}}\n\n";

/// What the stand-in provider received: (method, url, headers, body).
type Received = Arc<Mutex<Vec<(String, String, Vec<(String, String)>, Vec<u8>)>>>;

/// How the stand-in answers a `/responses` request: (url, body, index of the
/// request) -> (status, body).
type Answer = Box<dyn Fn(&str, &[u8], usize) -> (u16, String) + Send>;

/// A provider that records every request and answers `/responses` with a
/// fixed event stream.
fn provider() -> (u16, Received) {
    provider_with(Box::new(|_, _, _| (200, STREAM.to_string())))
}

/// A provider that records every request and answers `/responses` as `answer` says.
fn provider_with(answer: Answer) -> (u16, Received) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let received: Received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        let mut n = 0;
        for mut request in server.incoming_requests() {
            let mut body = Vec::new();
            request.as_reader().read_to_end(&mut body).unwrap();
            let headers = request
                .headers()
                .iter()
                .map(|h| {
                    (
                        h.field.as_str().as_str().to_ascii_lowercase(),
                        h.value.as_str().to_string(),
                    )
                })
                .collect();
            let url = request.url().to_string();
            log.lock().unwrap().push((
                request.method().as_str().to_string(),
                url.clone(),
                headers,
                body.clone(),
            ));
            let header = |k: &str, v: &str| tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap();
            let response = if url.ends_with("/responses") {
                let (status, text) = answer(&url, &body, n);
                n += 1;
                let kind = if status == 200 {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                tiny_http::Response::from_string(text)
                    .with_status_code(status)
                    .with_header(header("Content-Type", kind))
                    .with_header(header("x-request-id", "req_42"))
            } else {
                tiny_http::Response::from_string("{\"data\":[{\"id\":\"gpt-test\"}]}")
                    .with_header(header("Content-Type", "application/json"))
            };
            request.respond(response).unwrap();
        }
    });
    (port, received)
}

/// The event stream with other usage numbers.
fn stream_with(input: i64, cached: i64) -> String {
    STREAM
        .replace("\"input_tokens\":1200", &format!("\"input_tokens\":{input}"))
        .replace("\"cached_tokens\":1000", &format!("\"cached_tokens\":{cached}"))
}

const REFUSAL: &str = r#"{"error":{"message":"Your input exceeds the context window of this model.","type":"invalid_request_error","code":"context_length_exceeded"}}"#;

/// Daemons open at once in this test binary. Each holds databases whose
/// buffer pools reserve a large share of the address space, so only a few
/// may be open together.
const OPEN_AT_ONCE: usize = 4;
static OPEN: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// A place among the [`OPEN_AT_ONCE`] daemons, held until dropped.
struct Slot;

impl Slot {
    fn take() -> Slot {
        let (count, freed) = &OPEN;
        let mut n = count.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= OPEN_AT_ONCE {
            n = freed.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *OPEN.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        OPEN.1.notify_one();
    }
}

/// A daemon serving on its own port until dropped. Dropped, it stops
/// listening and waits until nothing else holds the daemon, so its databases
/// are closed.
struct Serving {
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
    addr: std::net::SocketAddr,
    daemon: Arc<Daemon>,
}

impl Serving {
    fn start(daemon: Arc<Daemon>) -> Serving {
        let (server, addr) = bind(&daemon).unwrap();
        let server = Arc::new(server);
        let (listening, serving) = (server.clone(), daemon.clone());
        let thread = std::thread::spawn(move || {
            for request in listening.incoming_requests() {
                let daemon = serving.clone();
                std::thread::spawn(move || daemon.handle(request));
            }
        });
        Serving {
            server,
            thread: Some(thread),
            addr,
            daemon,
        }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        while Arc::strong_count(&self.daemon) > 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Running {
    base: String,
    received: Received,
    agent: ureq::Agent,
    repo: PathBuf,
    // Dropped in this order: the daemon, its folder, then its slot.
    serving: Serving,
    dir: tempfile::TempDir,
    _slot: Slot,
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn start() -> Running {
    start_with(provider(), |_| {})
}

/// A daemon in front of `provider`, its data folder prepared by `prepare`
/// before the daemon opens it.
fn start_with((provider_port, received): (u16, Received), prepare: impl FnOnce(&Path)) -> Running {
    start_tuned((provider_port, received), prepare, |_| {})
}

/// [`start_with`], with the daemon's configuration changed by `tune`.
fn start_tuned(
    (provider_port, received): (u16, Received),
    prepare: impl FnOnce(&Path),
    tune: impl FnOnce(&mut Config),
) -> Running {
    let slot = Slot::take();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    let repo = repo.canonicalize().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    prepare(&dir.path().join("data"));
    let mut cfg = config(dir.path(), &repo, provider_port);
    tune(&mut cfg);
    let daemon = Daemon::open(cfg).unwrap();
    let serving = Serving::start(daemon);
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build());
    Running {
        base: format!("http://{}", serving.addr),
        received,
        agent,
        repo,
        serving,
        dir,
        _slot: slot,
    }
}

fn config(dir: &Path, repo: &Path, provider_port: u16) -> Config {
    let mut cfg = Config::new(dir.join("data"));
    cfg.port = 0;
    cfg.workspaces = vec![repo.parent().unwrap().to_path_buf()];
    cfg.upstream_api = format!("http://127.0.0.1:{provider_port}/v1");
    cfg.upstream_chatgpt = format!("http://127.0.0.1:{provider_port}/chatgpt");
    // These tests compare the client's own bytes; the prompt enhancer has its own.
    cfg.enhance_prompts = false;
    // Their first requests carry tool outputs, to exercise the rules.
    cfg.untouched_copies = false;
    // These tests read a changed file's graph right after the change.
    cfg.refresh_wait = Duration::from_secs(120);
    // They share the machine: a slow read must not change a working map.
    cfg.map_time = Duration::from_secs(60);
    cfg.profile_time = Duration::from_secs(60);
    cfg.note_time = Duration::from_secs(60);
    cfg
}

impl Running {
    fn post(&self, path: &str, body: &[u8], headers: &[(&str, &str)]) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut builder = ureq::http::Request::builder()
            .method("POST")
            .uri(format!("{}{path}", self.base));
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let response = self.agent.run(builder.body(body.to_vec()).unwrap()).unwrap();
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        (status, headers, response.into_body().read_to_vec().unwrap())
    }

    fn get(&self, path: &str) -> (u16, Vec<u8>) {
        let response = self.agent.get(format!("{}{path}", self.base)).call().unwrap();
        (response.status().as_u16(), response.into_body().read_to_vec().unwrap())
    }

    fn json(&self, path: &str) -> Value {
        serde_json::from_slice(&self.get(path).1).unwrap()
    }

    /// A Responses request with an API key; the status and the body relayed.
    fn send(&self, body: &Value) -> (u16, Vec<u8>) {
        let (status, _, answer) = self.post(
            "/v1/responses",
            &serde_json::to_vec(body).unwrap(),
            &[
                ("authorization", "Bearer test-key"),
                ("content-type", "application/json"),
            ],
        );
        (status, answer)
    }

    /// POST a JSON body to the page's API.
    fn api(&self, path: &str, body: &Value) -> Value {
        let (status, _, answer) = self.post(
            path,
            body.to_string().as_bytes(),
            &[("content-type", "application/json")],
        );
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(status, 200, "{answer}");
        answer
    }

    /// What the provider received, as JSON, in order.
    fn sent(&self) -> Vec<Value> {
        self.received
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, url, _, _)| url.ends_with("/responses"))
            .map(|(_, _, _, body)| serde_json::from_slice(body).unwrap_or(Value::Null))
            .collect()
    }

    fn add_repo(&self) {
        let add = json!({ "path": self.repo.to_string_lossy() });
        self.api("/argus/api/repos", &add);
        self.wait_ready();
    }

    /// Another project beside the first one, with one file in it. Both have a graph.
    fn add_beside(&self, name: &str, file: &str, text: &str) -> PathBuf {
        let other = self.repo.parent().unwrap().join(name);
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(file), text).unwrap();
        let other = other.canonicalize().unwrap();
        for root in [&self.repo, &other] {
            self.api("/argus/api/repos", &json!({ "path": root.to_string_lossy() }));
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.json("/argus/api/status");
            let repos = status["repos"].as_array().unwrap();
            if repos.len() == 2 && repos.iter().all(|x| x["state"] == "ready") {
                return other;
            }
            assert!(Instant::now() < deadline, "not ready: {status}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn last(&self) -> (String, String, Vec<(String, String)>, Vec<u8>) {
        self.received
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("the provider received a request")
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.json("/argus/api/status");
            let state = status["repos"][0]["state"].as_str().unwrap_or("").to_string();
            if state == "ready" {
                return;
            }
            assert!(
                state != "failed" && Instant::now() < deadline,
                "repository not ready: {status}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn user(text: &str) -> Value {
    json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] })
}

fn passing_run() -> String {
    let mut run = String::from(
        "============================= test session starts ==============================\ncollected 300 items\n\n",
    );
    for i in 0..300 {
        run.push_str(&format!(
            "tests/test_orders.py::test_case_number_{i} PASSED                              [{:3}%]\n",
            i / 3
        ));
    }
    run + "\n============================= 300 passed in 9.87s ==============================\n"
}

fn request_body(cwd: &Path, conversation: &str, typed: &str) -> Value {
    json!({
        "model": "gpt-test",
        "prompt_cache_key": conversation,
        "instructions": "You are a coding agent.",
        "input": [
            user(&format!("<environment_context>\n  <cwd>{}</cwd>\n</environment_context>", cwd.display())),
            user(typed),
            { "type": "function_call", "name": "shell", "call_id": "c1", "arguments": json!({ "command": ["bash", "-lc", "pytest -v"] }).to_string() },
            { "type": "function_call_output", "call_id": "c1", "output": format!("Exit code: 0\nWall time: 9.9 seconds\nOutput:\n{}", passing_run()) },
        ],
        "stream": true,
    })
}

/// A conversation Argus first meets with history in it (a copy of another
/// conversation, a side chat): the history goes exactly as the client sent
/// it, so the provider's cache of the original serves it, and a tool output
/// that comes after is shortened as usual.
#[test]
fn a_conversation_first_met_with_history_keeps_that_history_s_bytes() {
    let r = start_tuned(provider(), |_| {}, |cfg| cfg.untouched_copies = true);
    let headers = [
        ("authorization", "Bearer test-key"),
        ("content-type", "application/json"),
        ("originator", "codex_cli_rs"),
    ];
    let first = request_body(Path::new("/somewhere/else"), "conv-copy", "run the tests");
    let raw = serde_json::to_vec(&first).unwrap();
    assert_eq!(r.post("/v1/responses", &raw, &headers).0, 200);
    let (_, _, _, sent) = r.last();
    let sent: Value = serde_json::from_slice(&sent).unwrap();
    assert_eq!(sent["input"], first["input"], "the copied history goes as it is");
    // The next request: the same history, then a new run of the tests.
    let mut next = first.clone();
    let items = next["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "function_call", "name": "shell", "call_id": "c2", "arguments": json!({ "command": ["bash", "-lc", "pytest -v"] }).to_string() }));
    items.push(json!({ "type": "function_call_output", "call_id": "c2", "output": format!("Exit code: 0\nWall time: 9.9 seconds\nOutput:\n{}", passing_run()) }));
    let raw = serde_json::to_vec(&next).unwrap();
    assert_eq!(r.post("/v1/responses", &raw, &headers).0, 200);
    let (_, _, _, sent) = r.last();
    let sent: Value = serde_json::from_slice(&sent).unwrap();
    assert_eq!(sent["input"][3], first["input"][3], "the old output keeps its bytes");
    let new_output = sent["input"][5]["output"].as_str().unwrap();
    assert!(
        new_output.len() * 5 < next["input"][5]["output"].as_str().unwrap().len(),
        "{new_output}"
    );
}

/// The headers Codex sends with an API key.
const CODEX: [(&str, &str); 3] = [
    ("authorization", "Bearer test-key"),
    ("content-type", "application/json"),
    ("originator", "codex_cli_rs"),
];

/// The request `asked` as Codex sends it, in a folder Argus has no graph of.
fn turn(conversation: &str, items: &[Value]) -> Value {
    let mut input = vec![user(
        "<environment_context>\n  <cwd>/somewhere/else</cwd>\n</environment_context>",
    )];
    input.extend_from_slice(items);
    json!({
        "model": "gpt-test",
        "prompt_cache_key": conversation,
        "instructions": "You are a coding agent.",
        "input": input,
        "stream": true,
    })
}

/// [`turn`] in the folder that Argus has a graph of, once it was added.
fn turn_in(r: &Running, conversation: &str, items: &[Value]) -> Value {
    let mut body = turn(conversation, items);
    let cwd = r.repo.join("orders_api");
    body["input"][0] = user(&format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        cwd.display()
    ));
    body
}

/// Requests that name code of that folder.
const ORDER: &str = "create_order must validate the payload";
const MAIL: &str = "BaseMailer must keep one connection open";

fn is_pack(item: &Value) -> bool {
    item["role"] == "user" && text_of(item).contains("Code-graph context")
}

/// A run of the tests whose output Argus shortens, as a call and its output.
fn test_run(call: &str) -> [Value; 2] {
    run_of_tests(call, "pytest -v")
}

/// [`test_run`] of another command line.
fn run_of_tests(call: &str, command: &str) -> [Value; 2] {
    [
        json!({ "type": "function_call", "name": "shell", "call_id": call, "arguments": json!({ "command": ["bash", "-lc", command] }).to_string() }),
        json!({ "type": "function_call_output", "call_id": call, "output": format!("Exit code: 0\nWall time: 9.9 seconds\nOutput:\n{}", passing_run()) }),
    ]
}

impl Running {
    /// Send `body` as Codex does and return the input items the provider got.
    fn forwarded(&self, body: &Value, extra: &[(&str, &str)]) -> Vec<Value> {
        let headers: Vec<(&str, &str)> = CODEX.iter().chain(extra).copied().collect();
        let (status, _, _) = self.post("/v1/responses", &serde_json::to_vec(body).unwrap(), &headers);
        assert_eq!(status, 200);
        let sent: Value = serde_json::from_slice(&self.last().3).unwrap();
        sent["input"].as_array().unwrap().clone()
    }
}

/// The provider's cache of the first request serves the second: every item of
/// it is there again, unchanged.
#[track_caller]
fn assert_extends(second: &[Value], first: &[Value]) {
    for (i, item) in first.iter().enumerate() {
        assert_eq!(second.get(i), Some(item), "item {i} changed between two requests");
    }
}

const ASKED: &str = "fix the failing refund test in the orders service";
const NEXT: &str = "explain why the refund total was rounded twice in the orders service";

/// A daemon as it is installed: every typed request enhanced, and the history
/// of a conversation first met midway left as the client has it. Only the
/// focus line is off: a coin would add it to some of the conversations.
fn as_installed(provider: (u16, Received)) -> Running {
    let r = start_tuned(
        provider,
        |_| {},
        |cfg| {
            cfg.enhance_prompts = true;
            cfg.untouched_copies = true;
        },
    );
    r.api("/argus/api/settings", &json!({ "focus_line": "off" }));
    r
}

fn text_of(item: &Value) -> &str {
    item["content"][0]["text"].as_str().unwrap()
}

/// True when the item is `asked` in its template, not as it was typed.
fn enhanced(item: &Value, asked: &str) -> bool {
    let sent = text_of(item);
    sent.to_lowercase().contains(&asked.to_lowercase()) && sent.len() > asked.len() + 20
}

fn shortened(item: &Value) -> bool {
    item["output"].as_str().unwrap().len() < passing_run().len() / 2
}

fn answer(text: &str) -> Value {
    json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] })
}

fn breaks(r: &Running) -> (u64, u64) {
    let monitor = r.json("/argus/api/status")["monitor"].clone();
    (
        monitor["proxy_breaks"].as_u64().unwrap(),
        monitor["client_breaks"].as_u64().unwrap(),
    )
}

#[test]
fn a_typed_request_reaches_the_provider_enhanced_and_stays_as_it_was() {
    let r = as_installed(provider());
    let first = r.forwarded(&turn("conv-enhanced", &[user(ASKED)]), &[]);
    assert!(
        enhanced(&first[1], ASKED),
        "sent enhanced, though nothing else in the request changed: {}",
        first[1]
    );
    // A command that ran, whose output is shortened.
    let [call, output] = test_run("c1");
    let items = [user(ASKED), call, output];
    let second = r.forwarded(&turn("conv-enhanced", &items), &[]);
    assert_extends(&second, &first);
    assert!(shortened(&second[3]), "{}", second[3]);
    // Codex asks for the summary of a compaction: a request of its own kind,
    // and the largest of the conversation. Everything before its prompt is
    // read from the cache.
    let mut asking = items.to_vec();
    asking.push(user("Write a handoff summary of the work so far for another model."));
    let third = r.forwarded(
        &turn("conv-enhanced", &asking),
        &[("x-codex-turn-metadata", r#"{"request_kind":"compaction"}"#)],
    );
    assert_extends(&third, &second);
    assert_eq!(third[4], asking[3], "Codex's own prompt goes as it is");
    assert_eq!(breaks(&r), (0, 0));
    let shown = r.json("/argus/api/status")["prompts"]["recent"].clone();
    assert_eq!(shown.as_array().unwrap().len(), 1, "{shown}");
}

/// What the desktop app or an editor adds to a message, as newer versions of Codex send it.
fn client_context(text: &str) -> Value {
    json!({ "type": "function_call_output", "name": "selection", "namespace": "agent", "output": text })
}

#[test]
fn a_first_request_with_context_of_the_client_is_no_copy() {
    let r = as_installed(provider());
    let context = client_context(&passing_run());
    let items = [context.clone(), user(ASKED)];
    let first = r.forwarded(&turn("conv-context", &items), &[]);
    assert_eq!(first[1], context, "as it came");
    assert!(enhanced(&first[2], ASKED));
    let copies = r.json("/argus/api/status")["monitor"]["copies"].clone();
    assert_eq!(copies["no_parent"]["sessions"], 0, "{copies}");
    // Behind the message too.
    let [call, output] = test_run("c1");
    let items = [
        &items[..],
        &[call, output, answer("Done."), user(NEXT), context.clone()],
    ]
    .concat();
    let later = r.forwarded(&turn("conv-context", &items), &[]);
    assert_extends(&later, &first);
    assert!(shortened(&later[4]) && enhanced(&later[6], NEXT));
    assert_eq!(later[7], context);
}

#[test]
fn a_request_typed_in_a_conversation_met_midway_is_enhanced_and_its_history_is_not() {
    let r = as_installed(provider());
    let [call, output] = test_run("c1");
    let history = [user(ASKED), call, output, answer("The refund test passes now.")];
    let mut items = history.to_vec();
    items.push(user(NEXT));
    let first = r.forwarded(&turn("conv-midway", &items), &[]);
    assert_eq!(
        first[1..5],
        history,
        "what went out before Argus saw it stays as it went out"
    );
    assert!(enhanced(&first[5], NEXT), "{}", first[5]);
    // The turn goes on: the request typed last is not decided again.
    let [call, output] = test_run("c2");
    items.extend([call, output]);
    let second = r.forwarded(&turn("conv-midway", &items), &[]);
    assert_extends(&second, &first);
    assert!(shortened(&second[7]), "a new output is shortened as usual");
    // Met in the middle of a turn: the request was sent as typed before.
    let [call, output] = test_run("c3");
    let third = r.forwarded(&turn("conv-in-a-turn", &[user(ASKED), call, output]), &[]);
    assert_eq!(third[1], user(ASKED));
    assert_eq!(breaks(&r), (0, 0));
}

#[test]
fn a_refused_enhanced_request_is_sent_again_as_typed_and_stays_so() {
    let r = as_installed(provider_with(Box::new(|_, body, _| {
        if String::from_utf8_lossy(body).contains("## Method") {
            (400, REFUSAL.to_string())
        } else {
            (200, STREAM.to_string())
        }
    })));
    let body = turn("conv-refused", &[user(ASKED)]);
    let first = r.forwarded(&body, &[]);
    assert_eq!(first[1], user(ASKED));
    assert_eq!(r.last().3, serde_json::to_vec(&body).unwrap(), "the client's own bytes");
    assert_eq!(r.sent().len(), 2, "sent enhanced once, then as typed");
    let [call, output] = test_run("c1");
    let second = r.forwarded(&turn("conv-refused", &[user(ASKED), call, output]), &[]);
    assert_extends(&second, &first);
    let status = r.json("/argus/api/status");
    assert_eq!(status["monitor"]["raw_retries"], 1);
    assert_eq!(status["monitor"]["proxy_breaks"], 0);
    assert_eq!(status["prompts"]["recent"], json!([]), "not shown as enhanced");
}

#[test]
fn a_held_out_conversation_sends_its_requests_enhanced_and_nothing_else_changed() {
    let r = as_installed(provider());
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    let first = r.forwarded(&turn("conv-held", &[user(ASKED)]), &[]);
    assert!(enhanced(&first[1], ASKED), "{}", first[1]);
    let [call, output] = test_run("c1");
    let second = r.forwarded(&turn("conv-held", &[user(ASKED), call, output.clone()]), &[]);
    assert_extends(&second, &first);
    assert_eq!(second[3], output, "every rule in shadow");
    assert_eq!(r.json("/argus/api/status")["sessions"][0]["mode"], "proxy-holdout");
}

#[test]
fn a_request_codex_makes_by_itself_is_never_enhanced() {
    let r = as_installed(provider());
    let body = turn("conv-review", &[user(ASKED)]);
    let review = [("x-openai-subagent", "review")];
    let sent = r.forwarded(&body, &review);
    assert_eq!(sent[1], user(ASKED));
    assert_eq!(r.last().3, serde_json::to_vec(&body).unwrap(), "byte-identical");
    // In a conversation with an enhanced request, that one keeps its bytes.
    let typed = r.forwarded(&turn("conv-typed", &[user(ASKED)]), &[]);
    let items = [user(ASKED), answer("Done."), user(NEXT)];
    let sent = r.forwarded(&turn("conv-typed", &items), &review);
    assert_extends(&sent, &typed);
    assert_eq!(sent[3], user(NEXT));
}

#[test]
fn a_copy_of_a_conversation_goes_out_with_the_bytes_its_parent_sent() {
    let r = as_installed(provider());
    let [call, output] = test_run("c1");
    let history = [user(ASKED), call, output];
    r.forwarded(&turn("conv-parent", &[user(ASKED)]), &[]);
    let parent = r.forwarded(&turn("conv-parent", &history), &[]);
    assert!(enhanced(&parent[1], ASKED) && shortened(&parent[3]));

    // A fork: the parent's history under a new id, and a new request.
    let mut items = history.to_vec();
    items.extend([answer("The refund test passes now."), user(NEXT)]);
    let copy = r.forwarded(&turn("conv-copy", &items), &[]);
    assert_extends(&copy, &parent);
    assert_eq!(copy[4], items[3]);
    assert!(enhanced(&copy[5], NEXT), "{}", copy[5]);
    // The copy goes on by itself: another run is shortened, and the same
    // run again is sent whole, as it would be in the parent (the model asked
    // again for what the shortened one left out).
    let [call, output] = run_of_tests("c2", "pytest -v tests/test_refunds.py");
    items.extend([call, output]);
    let [call, output] = test_run("c3");
    items.extend([call, output.clone()]);
    let next = r.forwarded(&turn("conv-copy", &items), &[]);
    assert_extends(&next, &copy);
    assert!(shortened(&next[7]));
    assert_eq!(next[9], output);
    // What the parent did after the copy was made is not the copy's.
    let later = r.forwarded(
        &turn(
            "conv-parent",
            &[history.as_slice(), &[user("thanks, ship it now")]].concat(),
        ),
        &[],
    );
    assert_extends(&later, &parent);
    let status = r.json("/argus/api/status");
    assert_eq!(status["monitor"]["proxy_breaks"], 0, "{}", status["monitor"]);
    let row = |id: &str| session_row(&status, id);
    assert!(
        row("conv-copy")["removed_tokens_sent"].as_i64().unwrap() > 0,
        "what the copy's requests left out is counted for it: {}",
        row("conv-copy")
    );
    assert_eq!(
        status["monitor"]["copies"],
        json!({
            "from_parent": { "sessions": 1, "input_tokens": 1200, "cached_input_tokens": 1000 },
            "no_parent": { "sessions": 0, "input_tokens": 0, "cached_input_tokens": 0 },
        }),
        "its first request only"
    );

    // A copy belongs in the arm of its parent, whatever its own bucket says:
    // what Argus changed in the parent is in its history.
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    let again = r.forwarded(&turn("conv-second-copy", &items[..5]), &[]);
    assert_extends(&again, &parent);
    assert_eq!(
        session_row(&r.json("/argus/api/status"), "conv-second-copy")["mode"],
        "proxy"
    );
}

#[test]
fn what_is_typed_in_a_copy_gets_its_code_and_the_history_before_it_does_not() {
    let r = as_installed(provider());
    r.add_repo();
    let turn = |conversation: &str, items: &[Value]| turn_in(&r, conversation, items);
    r.forwarded(&turn("conv-parent", &[user(ORDER)]), &[]);
    let [call, output] = test_run("c0");
    let mut items = vec![user(ORDER), call, output];
    let parent = r.forwarded(&turn("conv-parent", &items), &[]);
    assert!(enhanced(&parent[1], ORDER) && is_pack(&parent[2]), "{parent:?}");
    items.extend([answer("It does now."), user(MAIL)]);
    let copy = r.forwarded(&turn("conv-copy", &items), &[]);
    assert_extends(&copy, &parent);
    let typed = parent.len() + 1;
    assert!(enhanced(&copy[typed], MAIL), "{}", copy[typed]);
    assert!(is_pack(&copy[typed + 1]) && text_of(&copy[typed + 1]).contains("notifier/src/mailer.ts"));
    let [call, output] = test_run("c1");
    items.extend([call, output]);
    let next = r.forwarded(&turn("conv-copy", &items), &[]);
    assert_extends(&next, &copy);

    // Without its parent, only what is typed behind the history gets something.
    let history = [user(ORDER), answer("It does now.")];
    let resumed = r.forwarded(&turn("conv-unknown", &[&history[..], &[user(MAIL)]].concat()), &[]);
    assert_eq!(resumed[1..3], history);
    assert!(is_pack(&resumed[4]), "{resumed:?}");
    // One that the model works on already went out without it.
    let [call, output] = test_run("c2");
    let midway = r.forwarded(&turn("conv-in-a-turn", &[user(MAIL), call, output]), &[]);
    assert_eq!(midway[1], user(MAIL));
    assert!(!midway.iter().any(|item| item["type"] == "message" && is_pack(item)));
    assert_eq!(breaks(&r), (0, 0));
}

#[test]
fn an_apps_own_prompt_in_a_copy_goes_out_as_it_is_behind_the_parents_bytes() {
    const ASKS: &str = "Suggest three short requests the user could send next. Return only the requests.";
    let sample = [("x-codex-turn-metadata", r#"{"thread_source":"thread_sample"}"#)];
    let r = as_installed(provider());
    let [call, output] = test_run("c1");
    let mut items = vec![user(ASKED)];
    r.forwarded(&turn("conv-parent", &items), &[]);
    items.extend([call, output]);
    let parent = r.forwarded(&turn("conv-parent", &items), &[]);
    assert!(enhanced(&parent[1], ASKED) && shortened(&parent[3]));
    items.extend([answer("The refund test passes now."), user(ASKS)]);
    let copy = r.forwarded(&turn("conv-sample", &items), &sample);
    assert_extends(&copy, &parent);
    assert_eq!(copy[4..], items[3..], "nobody typed it");
    // Without the parent the history goes out as the app has it.
    let alone = r.forwarded(
        &turn("conv-other-sample", &[user(NEXT), answer("Done."), user(ASKS)]),
        &sample,
    );
    assert_eq!(alone[1..], [user(NEXT), answer("Done."), user(ASKS)]);
    // The conversation goes on as before.
    items.pop();
    items.push(user(NEXT));
    let next = r.forwarded(&turn("conv-parent", &items), &[]);
    assert_extends(&next, &parent);
    assert!(enhanced(&next[5], NEXT), "{}", next[5]);
    let status = r.json("/argus/api/status");
    let row = |id: &str| session_row(&status, id);
    assert_eq!(row("conv-parent")["mode"], "proxy");
    assert_eq!(row("conv-sample")["mode"], "proxy-background");
    assert_eq!(row("conv-sample")["background"], "sample");
    assert_eq!(breaks(&r), (0, 0));
}

#[test]
fn what_codex_reads_for_its_memories_is_no_request_of_the_chat_that_is_open() {
    // codex-rs/memories/write/src/runtime.rs: under the thread that was opened just now, before its first request.
    let reads = [
        ("thread-id", "conv-chat"),
        ("x-openai-subagent", "memory_consolidation"),
        (
            "x-codex-turn-metadata",
            r#"{"request_kind":"memory","thread_source":"user"}"#,
        ),
    ];
    let types = [
        ("thread-id", "conv-chat"),
        (
            "x-codex-turn-metadata",
            r#"{"request_kind":"turn","thread_source":"user"}"#,
        ),
    ];
    let r = as_installed(provider());
    r.add_repo();
    let turn = |items: &[Value]| turn_in(&r, "conv-chat", items);
    let old = "Analyze this rollout and tell what to remember.";
    let sent = r.forwarded(&turn(&[user(old)]), &reads);
    assert_eq!(sent[1..], [user(old)], "nobody typed it");
    let mut items = vec![user(ORDER)];
    let first = r.forwarded(&turn(&items), &types);
    assert!(enhanced(&first[1], ORDER) && is_pack(&first[2]), "{first:?}");
    r.forwarded(&turn(&[user(old), user("Another rollout.")]), &reads);
    items.extend([answer("It does now."), user(MAIL)]);
    let second = r.forwarded(&turn(&items), &types);
    assert_extends(&second, &first);
    let typed = first.len() + 1;
    assert!(
        enhanced(&second[typed], MAIL) && is_pack(&second[typed + 1]),
        "{second:?}"
    );
    let status = r.json("/argus/api/status");
    let row = |id: &str| {
        let row = session_row(&status, id);
        (row["mode"].clone(), row["background"].clone(), row["requests"].clone())
    };
    assert_eq!(row("conv-chat"), (json!("proxy"), Value::Null, json!(2)));
    let label = json!("memory_consolidation");
    assert_eq!(row("conv-chat-memory"), (json!("proxy-background"), label, json!(2)));
    assert_eq!(breaks(&r), (0, 0));
}

#[test]
fn what_an_agent_is_told_by_another_one_goes_out_as_it_is() {
    let r = as_installed(provider());
    r.add_repo();
    let turn = |conversation: &str, items: &[Value]| turn_in(&r, conversation, items);
    let told = r.forwarded(
        &turn("conv-agent", &[user(ORDER)]),
        &[("x-openai-subagent", "collab_spawn")],
    );
    assert_eq!(told[1], user(ORDER), "nobody typed it");
    assert!(is_pack(&told[2]), "{told:?}");
    // Newer agents get their task as an item of its own. Neither they nor a review have a typed message to be called by.
    let task = json!({ "type": "agent_message", "author": "/root", "recipient": "/root/look",
                       "content": [{ "type": "input_text", "text": ORDER }] });
    let named = r#"{"agent_name":"/root/look","request_kind":"turn","thread_source":"subagent"}"#;
    let newer = r.forwarded(
        &turn("conv-newer", std::slice::from_ref(&task)),
        &[("x-codex-turn-metadata", named)],
    );
    assert_eq!(newer[1..], [task]);
    let prompt =
        json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Review it." }] });
    r.forwarded(&turn("conv-review", &[prompt]), &[("x-openai-subagent", "review")]);
    let status = r.json("/argus/api/status");
    let name = |id: &str| session_row(&status, id)["task"].clone();
    assert_eq!(name("conv-agent"), ORDER);
    assert_eq!(
        (name("conv-newer"), name("conv-review")),
        (json!("Agent look"), json!("Code review"))
    );
    let copies = &status["monitor"]["copies"];
    assert_eq!(copies["no_parent"]["sessions"], 0, "a new agent is no copy: {copies}");
}

/// Codex's own first item with the id `id`: a copy of a conversation gets a new one.
fn opened(mut body: Value, id: &str) -> Value {
    body["input"][0]["id"] = json!(id);
    body
}

#[test]
fn a_copy_whose_first_item_has_a_new_id_goes_out_with_its_parents_bytes() {
    let r = as_installed(provider());
    let [call, output] = test_run("c1");
    let mut items = vec![user(ASKED)];
    r.forwarded(&opened(turn("conv-parent", &items), "msg_1"), &[]);
    items.extend([call, output]);
    let parent = r.forwarded(&opened(turn("conv-parent", &items), "msg_1"), &[]);
    assert!(enhanced(&parent[1], ASKED) && shortened(&parent[3]));
    items.extend([answer("The refund test passes now."), user(NEXT)]);
    let copy = r.forwarded(&opened(turn("conv-copy", &items), "msg_2"), &[]);
    assert_eq!(copy[0]["id"], "msg_2", "as the client has it");
    assert_extends(&copy[1..], &parent[1..]);
    // Another id is no change of the history, and breaks nothing.
    let same = r.forwarded(&opened(turn("conv-copy", &items), "msg_3"), &[]);
    assert_extends(&same[1..], &copy[1..]);
    assert_eq!(breaks(&r), (0, 0));
    let copies = &r.json("/argus/api/status")["monitor"]["copies"];
    assert_eq!(
        (&copies["from_parent"]["sessions"], &copies["no_parent"]["sessions"]),
        (&json!(1), &json!(0))
    );
}

#[test]
fn a_copy_of_a_held_out_conversation_keeps_its_enhanced_requests() {
    let r = as_installed(provider());
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    let [call, output] = test_run("c1");
    let mut items = vec![user(ASKED), call, output];
    let parent = r.forwarded(&turn("conv-held", &items), &[]);
    assert_eq!(parent[1..], items[..], "met midway: as the client has it");
    let parent = r.forwarded(&turn("conv-held-new", &[user(ASKED)]), &[]);
    assert!(enhanced(&parent[1], ASKED));
    items.extend([answer("The refund test passes now."), user(NEXT)]);

    // With a share held out the copy is held out like its parent.
    let held = r.forwarded(&turn("conv-held-copy", &items), &[]);
    assert_eq!(
        held[1..5],
        items[..4],
        "the parent that shares the most sent it as it is"
    );
    assert!(enhanced(&held[5], NEXT), "and the request typed now enhanced");
    // Without one, it is an ordinary conversation, with its parent's bytes.
    r.api("/argus/api/settings", &json!({ "holdout_share": 0.0 }));
    let free = r.forwarded(
        &turn("conv-free-copy", &[user(ASKED), answer("Done."), user(NEXT)]),
        &[("x-codex-turn-metadata", &fork_of("conv-held-new"))],
    );
    assert_extends(&free, &parent);
    let status = r.json("/argus/api/status");
    let mode = |id: &str| session_row(&status, id)["mode"].clone();
    assert_eq!(
        (mode("conv-held-copy"), mode("conv-free-copy")),
        (json!("proxy-holdout"), json!("proxy"))
    );
}

/// What Codex says of a thread that it made as a copy of `parent`.
fn fork_of(parent: &str) -> String {
    json!({ "forked_from_thread_id": parent }).to_string()
}

#[test]
fn a_conversation_that_only_opens_with_the_same_request_is_no_copy() {
    let [call, output] = test_run("c1");
    for (case, later) in [
        ("one request", vec![]),
        ("under way", vec![user(ASKED), call, output]),
        ("the same short answer", vec![user(ASKED), answer("Done."), user(THIRD)]),
    ] {
        let r = as_installed(provider());
        r.forwarded(&turn("conv-new", &[user(ASKED)]), &[]);
        if !later.is_empty() {
            r.forwarded(&turn("conv-new", &later), &[]);
        }
        // Another thread, under way before Argus was connected, began with the same
        // words. The provider has its history as the client sent it.
        let items = [user(ASKED), answer("Done."), user(NEXT)];
        let sent = r.forwarded(&turn("conv-older", &items), &[]);
        assert_eq!(sent[1..3], items[..2], "{case}");
        assert!(enhanced(&sent[3], NEXT), "{case}");
        let copies = r.json("/argus/api/status")["monitor"]["copies"].clone();
        assert_eq!(copies["no_parent"]["sessions"], 1, "{case}");
    }
}

/// Copies that were made of one conversation at different places. The parent's record
/// has all that was sent there, a shorter copy in memory only a part of it.
#[test]
fn a_copy_does_not_go_by_a_relative_that_has_less_of_its_history() {
    let mut cfg = None;
    let r = start_tuned(
        provider(),
        |_| {},
        |c| {
            c.enhance_prompts = true;
            c.untouched_copies = true;
            cfg = Some(c.clone());
        },
    );
    let cfg = cfg.unwrap();
    r.api("/argus/api/settings", &json!({ "focus_line": "off" }));
    let mut items = vec![user(ASKED)];
    items.extend(test_run("c1"));
    items.extend([answer("The refund test passes now."), user(NEXT)]);
    items.extend(run_of_tests("c2", "pytest -v tests/test_refunds.py"));
    let sent = [1, 3, 5, 7].map(|n| r.forwarded(&turn("conv-parent", &items[..n]), &[]));
    let parent = sent.last().unwrap();
    assert!(shortened(&parent[3]) && enhanced(&parent[5], NEXT) && shortened(&parent[7]));
    let of_parent = fork_of("conv-parent");
    let named = [("x-codex-turn-metadata", of_parent.as_str())];
    let early = [&items[..4], &[user(THIRD)]].concat();
    items.extend([answer("It was the tax."), user(THIRD)]);

    let r = r.restarted(&cfg, |_| {});
    let copy = r.forwarded(&turn("conv-early", &early), &named);
    assert_eq!(copy[..5], parent[..5]);
    let copy = r.forwarded(&turn("conv-late", &items), &named);
    assert_extends(&copy, parent);

    // The parent is compacted, and begins with the same words still.
    let r = r.restarted(&cfg, |_| {});
    let short = [user(ASKED), summary("Half done."), user("go on")];
    r.forwarded(&turn("conv-parent", &short), &[]);
    let copy = r.forwarded(&turn("conv-before", &items), &named);
    assert_extends(&copy, parent);
    assert_eq!(breaks(&r).0, 0);
}

#[test]
fn a_copy_made_while_its_parents_request_is_answered_has_what_that_one_decided() {
    let [call, output] = test_run("c1");
    let asked = [user(ASKED), call, output, answer("It passes."), user(NEXT)];
    let stopped = user("<turn_aborted>\nStopped.\n</turn_aborted>");
    let side = json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "A side chat." }] });
    // Of all that the parent was asked, or from further up with a message of Codex behind it.
    for (asked, shared, message) in [(&asked[..3], 3, stopped), (&asked[..], 4, side)] {
        // The record of the parent is written when the answer is there.
        let slow = provider_with(Box::new(|_, _, n| {
            if n == 1 {
                std::thread::sleep(Duration::from_millis(1500));
            }
            (200, STREAM.to_string())
        }));
        let r = as_installed(slow);
        r.forwarded(&turn("conv-parent", &asked[..1]), &[]);
        let body = turn("conv-parent", asked);
        let (parent, copy) = std::thread::scope(|s| {
            let under_way = s.spawn(|| r.send(&body));
            while r.sent().len() < 2 {
                std::thread::sleep(Duration::from_millis(20));
            }
            let parent: Value = serde_json::from_slice(&r.last().3).unwrap();
            let items = [&asked[..shared], &[message, user(THIRD)]].concat();
            let fork = fork_of("conv-parent");
            let copy = r.forwarded(&turn("conv-side", &items), &[("x-codex-turn-metadata", &fork)]);
            assert_eq!(under_way.join().unwrap().0, 200);
            (parent["input"].as_array().unwrap().clone(), copy)
        });
        assert!(shortened(&parent[3]));
        assert_extends(&copy, &parent[..=shared]);
        assert!(enhanced(copy.last().unwrap(), THIRD));
    }
}

#[test]
fn what_a_request_decided_is_kept_when_its_answer_breaks_off() {
    // Newer versions of Codex drop an answer when the person types on: its usage never comes.
    let (begun, _) = STREAM.split_once("event: response.completed").unwrap();
    let dropped = provider_with(Box::new(move |_, _, n| {
        (200, if n == 0 { begun } else { STREAM }.to_string())
    }));
    let (r, cfg) = with_templates(dropped);
    let mut items = vec![user(ASKED)];
    let first = r.forwarded(&turn("conv-dropped", &items), &[]);
    assert!(enhanced(&first[1], ASKED));
    let r = r.restarted(&cfg, |store| {
        let record = record_of(store, "conv-dropped");
        assert_eq!((record.input_tokens, record.added_tokens_sent), (0, 0));
    });
    items.push(user(NEXT));
    let body = turn("conv-dropped", &items);
    let second = r.forwarded(&body, &[]);
    assert_extends(&second, &first);
    assert!(enhanced(&second[2], NEXT));
    // What was added counts for the requests alone whose input does.
    let added = tokens_more(&second, body["input"].as_array().unwrap());
    r.restarted(&cfg, |store| {
        let record = record_of(store, "conv-dropped");
        assert_eq!((record.input_tokens, record.added_tokens_sent), (1200, added));
    });
}

#[test]
fn what_a_request_decided_is_kept_when_argus_ends_while_the_model_thinks() {
    use std::io::Write;
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let received = Received::default();
    let (thinking, done) = std::sync::mpsc::channel::<()>();
    let log = received.clone();
    std::thread::spawn(move || {
        let (begun, _) = STREAM.split_once("event: response.completed").unwrap();
        for mut request in server.incoming_requests() {
            let mut body = Vec::new();
            request.as_reader().read_to_end(&mut body).unwrap();
            let (method, url) = (request.method().to_string(), request.url().to_string());
            log.lock().unwrap().push((method, url, Vec::new(), body));
            let mut writer = request.into_writer();
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nTransfer-Encoding: chunked";
            write!(writer, "{head}\r\n\r\n{:x}\r\n{begun}\r\n", begun.len()).unwrap();
            writer.flush().unwrap();
            // Nothing more until the test lets go of its end.
            let _ = done.recv();
            let _ = writer.write_all(b"0\r\n\r\n").and_then(|_| writer.flush());
        }
    });
    let (r, cfg) = with_templates((port, received));
    let mut items = vec![user(ASKED)];
    let mut later = cfg.clone();
    let first = std::thread::scope(|s| {
        let under_way = s.spawn(|| r.forwarded(&turn("conv-ended", &items), &[]));
        // What the next Argus finds on the disk when this one ends now.
        let deadline = Instant::now() + Duration::from_secs(20);
        for n in 0.. {
            assert!(Instant::now() < deadline, "nothing is stored while the model thinks");
            later.data_dir = r.dir.path().join(format!("later-{n}"));
            copy_dir(&cfg.data_dir, &later.data_dir);
            let stored = Store::open(&later.data_dir.join("usage.lbug"))
                .and_then(|store| store.get_usage(&argus_core::stable_id(&["session", "conv-ended"])));
            if matches!(stored, Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(thinking);
        under_way.join().unwrap()
    });
    assert!(enhanced(&first[1], ASKED));
    let r = r.restarted(&later, |_| {});
    items.push(user(NEXT));
    let second = r.forwarded(&turn("conv-ended", &items), &[]);
    assert_extends(&second, &first);
    assert!(enhanced(&second[2], NEXT));
}

/// A provider whose answer comes in pieces, each after some milliseconds; an empty one is its end.
/// The other end gets how long after the last piece the connection was closed.
fn speaks(pieces: Vec<(u64, String)>) -> ((u16, Received), std::sync::mpsc::Receiver<Duration>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tell, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            stream.write_all(head.as_bytes()).unwrap();
            for (wait, piece) in &pieces {
                std::thread::sleep(Duration::from_millis(*wait));
                write!(stream, "{:x}\r\n{piece}\r\n", piece.len()).unwrap();
            }
            let said = Instant::now();
            let _ = reader.read(&mut [0]);
            let _ = tell.send(said.elapsed());
        }
    });
    ((port, Received::default()), closed)
}

#[test]
fn a_client_that_leaves_while_the_model_thinks_ends_the_request() {
    use std::io::{Read, Write};
    let begun = "event: response.created\ndata: {}\n\n";
    let (provider, closed) = speaks(vec![(0, begun.to_string())]);
    let r = start_with(provider, |_| {});
    let body = turn("conv-left", &[user("hello")]).to_string();
    let address = r.base.trim_start_matches("http://");
    let mut client = std::net::TcpStream::connect(address).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let length = body.len();
    let head = format!("POST /v1/responses HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer test-key\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n");
    client.write_all((head + &body).as_bytes()).unwrap();
    let (mut answer, mut buf) = (Vec::new(), [0; 4096]);
    while !String::from_utf8_lossy(&answer).contains(begun) {
        let n = client.read(&mut buf).unwrap();
        assert!(n > 0, "{}", String::from_utf8_lossy(&answer));
        answer.extend_from_slice(&buf[..n]);
    }
    // As long as it is there, the model may think.
    std::thread::sleep(Duration::from_millis(1200));
    assert!(closed.try_recv().is_err());
    let left = Instant::now();
    drop(client);
    closed
        .recv_timeout(Duration::from_secs(20))
        .expect("the provider goes on for nobody");
    assert!(left.elapsed() < Duration::from_secs(10), "{:?}", left.elapsed());
}

#[test]
fn a_client_that_waits_gets_every_byte_and_is_only_asked_for_between_events() {
    let (first, second) = ("event: a\ndata: {}\n\n", ["event: b\nda", "ta: {}\n", "\n"]);
    let pieces = [
        (0, first),
        (1300, second[0]),
        (1300, second[1]),
        (0, second[2]),
        (0, ""),
    ];
    let (provider, _closed) = speaks(pieces.map(|(wait, piece)| (wait, piece.to_string())).to_vec());
    let r = start_with(provider, |_| {});
    let (status, answer) = r.send(&turn("conv-stays", &[user("hello")]));
    let answer = String::from_utf8(answer).unwrap();
    assert_eq!(status, 200);
    // Of a comment every reader of such a stream takes no notice.
    let (before, after) = answer.split_once(first).unwrap();
    let after = after.trim_start_matches(":\n\n");
    assert_eq!((before, after), ("", &*second.concat()));
    assert!(answer.len() > first.len() + after.len(), "nobody asked");
}

#[test]
fn connections_of_the_same_moment_are_all_answered() {
    use std::io::{Read, Write};
    let r = start();
    let address = r.base.trim_start_matches("http://");
    for round in 0..20 {
        let open = (0..12).map(|_| std::net::TcpStream::connect(address).unwrap());
        let mut open: Vec<_> = open.collect();
        // Codex keeps its connections, so none of them makes room for another.
        for stream in &mut open {
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let asked = format!("GET /health HTTP/1.1\r\nHost: {address}\r\n\r\n");
            stream.write_all(asked.as_bytes()).unwrap();
        }
        for stream in &mut open {
            let mut first = [0; 12];
            let read = stream.read_exact(&mut first);
            assert!(read.is_ok() && &first == b"HTTP/1.1 200", "round {round}: {read:?}");
        }
    }
}

#[test]
fn a_copy_of_a_conversation_that_opens_with_a_screenshot_is_found() {
    let r = as_installed(provider());
    let [call, output] = test_run("c1");
    // Without the names Codex gives its parts, a message that opens with a tag
    // is not taken for a typed one.
    let shot = user("<image name=[Image #1]> what is wrong here");
    r.forwarded(&turn("conv-shot", std::slice::from_ref(&shot)), &[]);
    let parent = r.forwarded(&turn("conv-shot", &[shot.clone(), call.clone(), output.clone()]), &[]);
    assert_ne!(parent[3], output, "shortened");
    let items = [shot, call, output, answer("The test failed."), user(NEXT)];
    let copy = r.forwarded(&turn("conv-shot-copy", &items), &[]);
    assert_extends(&copy, &parent);
    assert!(enhanced(&copy[5], NEXT));
}

#[test]
fn a_run_with_the_features_off_is_not_enhanced_either() {
    let r = as_installed(provider());
    let arm = |arm: &str, on: bool| {
        r.api(
            "/argus/api/settings",
            &json!({ "inject_context": on, "shorten_outputs": on, "enhance_prompts": on, "ab_arm": arm }),
        )
    };
    arm("off", false);
    let body = turn("conv-off", &[user(ASKED)]);
    r.forwarded(&body, &[]);
    assert_eq!(r.last().3, serde_json::to_vec(&body).unwrap(), "byte-identical");
    arm("on", true);
    assert!(enhanced(&r.forwarded(&turn("conv-on", &[user(ASKED)]), &[])[1], ASKED));
    // The run ends with the settings it read before: the enhancer on again.
    arm("", true);
    assert!(enhanced(
        &r.forwarded(&turn("conv-typed", &[user(ASKED)]), &[])[1],
        ASKED
    ));
}

const THIRD: &str = "review the refund rounding in the orders service for mistakes";

/// The enhancer switched off from the page: a request typed from then on goes
/// out as it was typed, and stays so when the switch is turned on again.
#[test]
fn with_the_enhancer_off_a_new_typed_request_is_sent_as_typed() {
    let r = as_installed(provider());
    let set = r.api("/argus/api/settings", &json!({ "enhance_prompts": false }));
    assert_eq!(set["enhance_prompts"], false);
    assert_eq!(r.json("/argus/api/status")["settings"]["enhance_prompts"], false);
    let body = turn("conv-plain", &[user(ASKED)]);
    r.forwarded(&body, &[]);
    assert_eq!(r.last().3, serde_json::to_vec(&body).unwrap(), "byte-identical");
    let body = turn("conv-plain", &[user(ASKED), answer("Done."), user(NEXT)]);
    r.forwarded(&body, &[]);
    assert_eq!(r.last().3, serde_json::to_vec(&body).unwrap(), "byte-identical");
    let status = r.json("/argus/api/status");
    assert_eq!(status["prompts"]["recent"], json!([]), "nothing rewritten");
    // On again: what went as typed stays so; only the new message is rewritten.
    r.api("/argus/api/settings", &json!({ "enhance_prompts": true }));
    let items = [user(ASKED), answer("Done."), user(NEXT), answer("Done."), user(THIRD)];
    let sent = r.forwarded(&turn("conv-plain", &items), &[]);
    assert_eq!((&sent[1], &sent[3]), (&user(ASKED), &user(NEXT)));
    assert!(enhanced(&sent[5], THIRD), "{}", sent[5]);
}

/// A request rewritten before the enhancer went off is sent again with the
/// same bytes, so the provider's cache still serves it; the requests after it
/// go as typed.
#[test]
fn a_request_enhanced_before_the_switch_went_off_keeps_its_bytes() {
    let r = as_installed(provider());
    let first = r.forwarded(&turn("conv-switch", &[user(ASKED)]), &[]);
    assert!(enhanced(&first[1], ASKED));
    r.api("/argus/api/settings", &json!({ "enhance_prompts": false }));
    let items = [user(ASKED), answer("Done."), user(NEXT)];
    let second = r.forwarded(&turn("conv-switch", &items), &[]);
    assert_extends(&second, &first);
    assert_eq!(second[3], user(NEXT), "a new request goes as typed");
    let items = [user(ASKED), answer("Done."), user(NEXT), answer("Done."), user(THIRD)];
    let third = r.forwarded(&turn("conv-switch", &items), &[]);
    assert_extends(&third, &second);
    assert_eq!(third[5], user(THIRD));
    // The page still lists the rewrite made before.
    let recent = r.json("/argus/api/status")["prompts"]["recent"].clone();
    assert_eq!(recent.as_array().map(Vec::len), Some(1), "{recent}");
    assert_eq!(recent[0]["original"], ASKED);
}

/// The switch is saved in `daemon.json` and read back by a new daemon, which
/// still sends a request rewritten before with its bytes.
#[test]
fn the_enhancer_switch_is_saved_and_read_back() {
    let mut cfg = None;
    let r = start_tuned(
        provider(),
        |_| {},
        |c| {
            c.enhance_prompts = true;
            c.untouched_copies = true;
            cfg = Some(c.clone());
        },
    );
    let cfg = cfg.unwrap();
    assert_eq!(
        r.json("/argus/api/status")["settings"]["enhance_prompts"],
        true,
        "on by default"
    );
    let first = r.forwarded(&turn("conv-saved", &[user(ASKED)]), &[]);
    assert!(enhanced(&first[1], ASKED));
    r.api(
        "/argus/api/settings",
        &json!({ "enhance_prompts": false, "pack_conversation_budget": 2500 }),
    );
    let file = cfg.data_dir.join("daemon.json");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["settings"]["enhance_prompts"], false, "{saved}");

    let r = r.restarted(&cfg, |_| {});
    let settings = r.json("/argus/api/status")["settings"].clone();
    assert_eq!(
        (
            settings["enhance_prompts"].clone(),
            settings["pack_conversation_budget"].clone()
        ),
        (json!(false), json!(2500)),
        "{settings}"
    );
    let items = [user(ASKED), answer("Done."), user(NEXT)];
    let sent = r.forwarded(&turn("conv-saved", &items), &[]);
    assert_eq!(sent[1], first[1], "replayed after the restart with the same bytes");
    assert_eq!(sent[3], user(NEXT), "a new request goes as typed");

    // Switched on again, saved and read back the same way.
    r.api("/argus/api/settings", &json!({ "enhance_prompts": true }));
    let r = r.restarted(&cfg, |_| {});
    assert_eq!(r.json("/argus/api/status")["settings"]["enhance_prompts"], true);
}

#[test]
fn an_enhanced_request_keeps_its_bytes_after_a_restart() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.canonicalize().unwrap().join("shop");
    let mut cfg = config(dir.path(), &repo, port);
    cfg.enhance_prompts = true;
    cfg.untouched_copies = true;
    let _slot = Slot::take();
    let start = || {
        let serving = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build());
        let base = format!("http://{}", serving.addr);
        (serving, agent, base)
    };
    let send = |agent: &ureq::Agent, base: &str, body: &Value| {
        let mut request = agent.post(format!("{base}/v1/responses"));
        for (name, value) in CODEX {
            request = request.header(name, value);
        }
        let response = request.send(serde_json::to_vec(body).unwrap()).unwrap();
        assert_eq!(response.status().as_u16(), 200);
        response.into_body().read_to_vec().unwrap();
    };
    let last = || -> Vec<Value> {
        let received = _received.lock().unwrap();
        let sent: Value = serde_json::from_slice(&received.last().unwrap().3).unwrap();
        sent["input"].as_array().unwrap().clone()
    };
    let first = {
        let (_serving, agent, base) = start();
        send(&agent, &base, &turn("conv-restart", &[user(ASKED)]));
        last()
    };
    assert!(enhanced(&first[1], ASKED));
    // A new daemon on the same data folder, in the middle of the turn.
    let [call, output] = test_run("c1");
    let turn = turn("conv-restart", &[user(ASKED), call, output]);
    {
        let (_serving, agent, base) = start();
        send(&agent, &base, &turn);
    }
    assert_extends(&last(), &first);

    // The record as v0.0.20 wrote it, with nothing shortened in it. That
    // version sent the request enhanced only with a lowered effort.
    for (level, enhanced_then) in [("low", true), ("top", false)] {
        let store = Store::open(&cfg.data_dir.join("usage.lbug")).unwrap();
        let mut record = store
            .get_usage(&argus_core::stable_id(&["session", "conv-restart"]))
            .unwrap()
            .unwrap();
        let mut monitor: Value = serde_json::from_str(&record.monitor).unwrap();
        let ledger = monitor["ledger"].as_object_mut().unwrap();
        assert_eq!(ledger.remove("prompts_on_wire"), Some(json!(true)));
        ledger.insert("outputs".to_string(), json!({}));
        record.monitor = monitor.to_string();
        record.level = level.to_string();
        store.put_usage(&record).unwrap();
        drop(store);
        let (_serving, agent, base) = start();
        send(&agent, &base, &turn);
        assert_eq!(enhanced(&last()[1], ASKED), enhanced_then, "{level}: {}", last()[1]);
    }
}

#[test]
fn a_cache_break_is_counted_under_what_changed() {
    let r = start();
    let image = |name: &str| {
        json!({ "type": "message", "role": "user", "content": [
            { "type": "input_text", "text": "what is wrong in this screenshot" },
            { "type": "input_image", "image_url": format!("data:image/png;base64,{name}") },
        ] })
    };
    let asked_with_image = |text: &str, name: &str| {
        let mut item = image(name);
        item["content"][0]["text"] = json!(text);
        item
    };
    // Codex sends an attached image again with other bytes.
    r.forwarded(&turn("conv-image", &[image("AAAA"), answer("a")]), &[]);
    r.forwarded(&turn("conv-image", &[image("BBBB"), answer("a"), user("and now")]), &[]);
    // A compaction: the history gives way to a summary.
    let [call, output] = test_run("c1");
    r.forwarded(&turn("conv-compacted", &[user(ASKED), call, output]), &[]);
    let summary =
        "Another language model started to solve this problem and produced a summary of its thinking process.";
    r.forwarded(&turn("conv-compacted", &[user(ASKED), user(summary), user(NEXT)]), &[]);
    // The person edits an earlier request.
    r.forwarded(&turn("conv-edited", &[user(ASKED), answer("a")]), &[]);
    r.forwarded(
        &turn("conv-edited", &[user("fix the refund test, not the others")]),
        &[],
    );
    // The same with a screenshot that stays: the words changed, not the image.
    r.forwarded(
        &turn("conv-edited-2", &[asked_with_image("what is wrong here", "AAAA")]),
        &[],
    );
    r.forwarded(
        &turn("conv-edited-2", &[asked_with_image("what is cut off here", "AAAA")]),
        &[],
    );

    let status = r.json("/argus/api/status");
    let causes: Vec<(String, u64, i64)> = status["monitor"]["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["cause"].as_str().unwrap().to_string(),
                c["breaks"].as_u64().unwrap(),
                c["uncached_tokens"].as_i64().unwrap(),
            )
        })
        .collect();
    let mut sorted = causes.clone();
    sorted.sort();
    // The provider of these tests reports 1,200 input tokens, 1,000 of them cached.
    assert_eq!(
        sorted,
        [
            ("client: compaction".to_string(), 1, 200),
            ("client: image".to_string(), 1, 200),
            ("client: typed message".to_string(), 2, 400),
        ],
        "{}",
        status["monitor"]
    );
    assert_eq!(status["monitor"]["client_breaks"], 4);
    let image_row = status["prefix"]["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "conv-image")
        .unwrap();
    assert_eq!(image_row["causes"]["client: image"]["breaks"], 1, "{image_row}");
}

#[test]
fn a_request_is_shortened_relayed_and_measured() {
    let r = start();
    let body = request_body(Path::new("/somewhere/else"), "conv-a", "run the tests");
    let raw = serde_json::to_vec(&body).unwrap();
    let (status, headers, answer) = r.post(
        "/v1/responses",
        &raw,
        &[
            ("authorization", "Bearer test-key"),
            ("content-type", "application/json"),
            ("originator", "codex_cli_rs"),
        ],
    );

    // The client gets the provider's answer, byte for byte.
    assert_eq!(status, 200);
    assert_eq!(String::from_utf8(answer).unwrap(), STREAM);
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "content-type" && v.contains("text/event-stream")),
        "{headers:?}"
    );
    assert!(
        headers.iter().any(|(k, v)| k == "x-request-id" && v == "req_42"),
        "provider headers are relayed: {headers:?}"
    );

    // The provider got the caller's credentials and a smaller body.
    let (method, url, sent_headers, sent) = r.last();
    assert_eq!((method.as_str(), url.as_str()), ("POST", "/v1/responses"));
    assert!(
        sent_headers
            .iter()
            .any(|(k, v)| k == "authorization" && v == "Bearer test-key"),
        "{sent_headers:?}"
    );
    assert!(sent_headers
        .iter()
        .any(|(k, v)| k == "originator" && v == "codex_cli_rs"));
    assert!(sent.len() * 5 < raw.len(), "{} of {} bytes", sent.len(), raw.len());
    let sent: Value = serde_json::from_slice(&sent).unwrap();
    assert!(
        sent["input"][3]["output"]
            .as_str()
            .unwrap()
            .starts_with("Exit code: 0\nWall time: 9.9 seconds\nOutput:\nok"),
        "{sent}"
    );
    for field in ["model", "prompt_cache_key", "instructions", "stream"] {
        assert_eq!(sent[field], body[field], "{field}");
    }
    assert_eq!(sent["input"][1], body["input"][1]);

    // The usage of the stream is on the page's API.
    let status = r.json("/argus/api/status");
    let session = &status["sessions"][0];
    assert_eq!(session["task"], "run the tests", "{status}");
    assert_eq!(
        (
            session["input_tokens"].as_i64(),
            session["cached_input_tokens"].as_i64()
        ),
        (Some(1200), Some(1000))
    );
    assert_eq!(
        (session["output_tokens"].as_i64(), session["reasoning_tokens"].as_i64()),
        (Some(300), Some(250))
    );
    assert_eq!(session["outputs_shortened"], 1);
    assert!(session["tokens_before"].as_i64() > session["tokens_after"].as_i64());

    // The second turn of the same conversation adds up and repeats the rewrite.
    let first_output = sent["input"][3].clone();
    let mut next = body.clone();
    next["input"].as_array_mut().unwrap().push(user("thanks"));
    r.post(
        "/v1/responses",
        &serde_json::to_vec(&next).unwrap(),
        &[("authorization", "Bearer test-key")],
    );
    let again: Value = serde_json::from_slice(&r.last().3).unwrap();
    assert_eq!(again["input"][3], first_output, "the cached prefix must not change");
    let status = r.json("/argus/api/status");
    assert_eq!(status["sessions"][0]["input_tokens"], 2400);
    assert_eq!(status["sessions"][0]["requests"], 2);
    assert_eq!(status["saved"]["outputs_shortened"], 1);
}

#[test]
fn what_the_proxy_does_not_understand_passes_untouched() {
    let r = start();
    // Not JSON: forwarded as it came.
    let (status, _, _) = r.post("/v1/responses", b"{this is not json", &[("authorization", "Bearer k")]);
    assert_eq!(status, 200);
    assert_eq!(r.last().3, b"{this is not json");
    // Another endpoint, another method, with its query string.
    let (status, body) = r.get("/v1/models?limit=5");
    assert_eq!(
        (status, String::from_utf8(body).unwrap().as_str()),
        (200, "{\"data\":[{\"id\":\"gpt-test\"}]}")
    );
    let (method, url, _, _) = r.last();
    assert_eq!((method.as_str(), url.as_str()), ("GET", "/v1/models?limit=5"));
    // A ChatGPT login is sent to the other upstream.
    r.post(
        "/v1/responses",
        b"{}",
        &[("chatgpt-account-id", "acct_1"), ("authorization", "Bearer token")],
    );
    assert_eq!(r.last().1, "/chatgpt/responses");
    // Nothing of these became a session.
    assert_eq!(
        r.json("/argus/api/status")["sessions"].as_array().unwrap().len(),
        1,
        "only the `{{}}` body parsed as a request"
    );
}

#[test]
fn a_websocket_upgrade_is_declined_so_the_agent_uses_http() {
    let r = start();
    let response = r
        .agent
        .run(
            ureq::http::Request::builder()
                .method("GET")
                .uri(format!("{}/v1/responses", r.base))
                .header("connection", "Upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                .body(())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(response.status().as_u16(), 426);
    assert!(r.received.lock().unwrap().is_empty(), "nothing reached the provider");
}

#[test]
fn each_agent_thread_gets_its_own_record() {
    let r = start();
    let body = serde_json::to_vec(&request_body(
        Path::new("/somewhere/else"),
        "shared-key",
        "run the tests",
    ))
    .unwrap();
    r.post("/v1/responses", &body, &[("thread-id", "thread-parent")]);
    r.post("/v1/responses", &body, &[("thread-id", "thread-child")]);
    let status = r.json("/argus/api/status");
    assert_eq!(status["sessions"].as_array().unwrap().len(), 2, "{status}");
    // On the Board an agent's work is part of the thread it works for.
    let counted = |thread: &str| argus_board::Host::counted(r.serving.daemon.as_ref(), thread);
    let alone = counted("thread-parent");
    assert!(alone.input > 0 && counted("thread-child") == alone, "{alone:?}");
    let of_parent = [("thread-id", "thread-child"), ("session-id", "thread-parent")];
    r.post("/v1/responses", &body, &of_parent);
    assert_eq!(counted("thread-parent").total(), 2 * alone.total());
    assert_eq!(counted("thread-child"), alone);
    // What Codex reads for its memories meanwhile is no part of it.
    let for_memory = [
        ("thread-id", "thread-parent"),
        ("session-id", "thread-parent"),
        ("x-codex-turn-metadata", r#"{"request_kind":"memory"}"#),
    ];
    r.post("/v1/responses", &body, &for_memory);
    assert_eq!(counted("thread-parent").total(), 2 * alone.total());
    assert_eq!(counted("thread-other").total(), 0);
}

#[test]
fn a_compressed_request_body_is_read_and_forwarded_plain() {
    let r = start();
    let body = request_body(Path::new("/somewhere/else"), "conv-z", "run the tests");
    let raw = serde_json::to_vec(&body).unwrap();
    let packed = ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest);
    let (status, _, _) = r.post(
        "/v1/responses",
        &packed,
        &[("content-encoding", "zstd"), ("authorization", "Bearer k")],
    );
    assert_eq!(status, 200);
    let (_, _, headers, sent) = r.last();
    assert!(!headers.iter().any(|(k, _)| k == "content-encoding"), "{headers:?}");
    let sent: Value = serde_json::from_slice(&sent).expect("the provider got plain JSON");
    assert!(sent["input"][3]["output"].as_str().unwrap().contains("Output:\nok"));
}

#[test]
fn an_unreachable_provider_is_an_error_the_client_can_read() {
    let _slot = Slot::take();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::new(dir.path().join("data"));
    cfg.port = 0;
    cfg.upstream_api = "http://127.0.0.1:9/v1".to_string();
    let serving = Serving::start(Daemon::open(cfg).unwrap());
    let addr = serving.addr;
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build());
    let response = agent.post(format!("http://{addr}/v1/responses")).send("{}").unwrap();
    assert_eq!(response.status().as_u16(), 502);
    let body: Value = serde_json::from_slice(&response.into_body().read_to_vec().unwrap()).unwrap();
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("argus proxy: the provider could not be reached"),
        "{body}"
    );
}

#[test]
fn the_api_answers_under_both_names_and_an_unknown_endpoint_is_never_relayed() {
    let r = start();
    // `/health` names the API prefix; its first key stays `"ok":true` (the install script greps for it).
    let (code, body) = r.get("/health");
    assert_eq!(code, 200);
    let text = String::from_utf8(body).unwrap();
    assert!(text.starts_with(r#"{"ok":true"#), "{text}");
    let health: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (health["name"].as_str(), health["api"].as_str()),
        (Some("argus"), Some("/argus/api"))
    );
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    // The prefix of before the rename still answers, for old clients and pages.
    let new = r.json("/argus/api/status");
    let old = r.json("/lge/api/status");
    assert!(new["settings"].is_object() && old["settings"].is_object());
    assert_eq!(new["settings"], old["settings"]);
    assert_eq!(r.json("/lge/api/sessions/nobody/requests")["known"], false);
    let saved = r.api("/lge/api/settings", &json!({ "holdout_share": 0.0 }));
    assert_eq!(saved["holdout_share"], 0.0);

    // An endpoint no version has is an error under either prefix, never a request to the provider.
    for path in ["/argus/api/x", "/lge/api/x", "/argus/api/", "/argus/api/status/more"] {
        let (code, body) = r.get(path);
        assert_eq!(code, 400, "{path}");
        assert!(String::from_utf8_lossy(&body).contains("no such endpoint"), "{path}");
    }
    assert!(r.received.lock().unwrap().is_empty(), "nothing reached the provider");
}

#[test]
fn a_folder_is_indexed_and_its_graph_reaches_the_request_and_the_tools() {
    let r = start();
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("<title>Argus</title>") && page.contains("Folders in the graph"));

    // Folders outside the allowed workspace are refused; browsing lists what is inside.
    let (status, _, refused) = r.post(
        "/argus/api/repos",
        br#"{"path":"/etc"}"#,
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&refused));
    let workspace = r.repo.parent().unwrap().to_string_lossy().to_string();
    let listing = r.json(&format!("/argus/api/browse?path={}", workspace.replace('/', "%2F")));
    assert_eq!(listing["folders"][0]["name"], "shop", "{listing}");
    // A page on another site cannot drive the daemon.
    let (status, _, _) = r.post(
        "/argus/api/repos",
        br#"{"path":"/tmp"}"#,
        &[("origin", "https://evil.example")],
    );
    assert_eq!(status, 403);

    let add = json!({ "path": r.repo.to_string_lossy() }).to_string();
    let (status, _, _) = r.post(
        "/argus/api/repos",
        add.as_bytes(),
        &[("content-type", "application/json"), ("origin", r.base.as_str())],
    );
    assert_eq!(status, 200);
    r.wait_ready();
    let status = r.json("/argus/api/status");
    assert_eq!(
        (
            status["repos"][0]["name"].as_str(),
            status["repos"][0]["files"].as_i64()
        ),
        (Some("shop"), Some(17)),
        "{status}"
    );

    // A typed message about the code gets the graph's context right after it.
    let cwd = r.repo.join("orders_api");
    let body = request_body(&cwd, "conv-b", "create_order must validate the payload");
    r.post(
        "/v1/responses",
        &serde_json::to_vec(&body).unwrap(),
        &[("authorization", "Bearer k")],
    );
    let sent: Value = serde_json::from_slice(&r.last().3).unwrap();
    let items = sent["input"].as_array().unwrap();
    assert_eq!(items.len(), 5, "one context item was added");
    assert_eq!(items[1], body["input"][1], "the typed message itself is untouched");
    let context = items[2]["content"][0]["text"].as_str().unwrap();
    assert!(
        context.starts_with("<argus_context>") && context.ends_with("</argus_context>"),
        "{context}"
    );
    assert!(
        context.contains("orders_api/routes.py:10-15  function create_order"),
        "{context}"
    );
    assert_eq!(items[2]["role"], "user");

    // The next turn carries the same context bytes at the same place.
    let mut next = body.clone();
    next["input"].as_array_mut().unwrap().push(user("ok, do it"));
    r.post(
        "/v1/responses",
        &serde_json::to_vec(&next).unwrap(),
        &[("authorization", "Bearer k")],
    );
    let again: Value = serde_json::from_slice(&r.last().3).unwrap();
    assert_eq!(again["input"][2], items[2]);
    assert_eq!(again["input"].as_array().unwrap().len(), 6, "small talk adds nothing");
    let status = r.json("/argus/api/status");
    assert_eq!(status["saved"]["contexts_added"], 1);
    assert_eq!(
        status["sessions"][0]["recommended_level"], "top",
        "the router's advice is logged, not applied: {status}"
    );

    // The same graph over MCP on HTTP.
    let rpc = |message: Value| -> Value {
        let (status, _, body) = r.post(
            "/mcp",
            message.to_string().as_bytes(),
            &[
                ("content-type", "application/json"),
                ("accept", "application/json, text/event-stream"),
            ],
        );
        assert_eq!(status, 200);
        serde_json::from_slice(&body).unwrap()
    };
    let init = rpc(
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "argus");
    let (status, _, _) = r.post(
        "/mcp",
        br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 202);
    let found = rpc(
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "analyze_change_impact", "arguments": { "target": "create_order" } } }),
    );
    let text = found["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("web_gateway/src/ordersClient.ts [inferred 0.60]: createOrder")
            && found["result"]["isError"] == false,
        "{text}"
    );
}

#[test]
fn bulky_folders_are_reported_with_the_line_that_hides_them() {
    let r = start();
    std::fs::create_dir_all(r.repo.join("artifacts/2025")).unwrap();
    std::fs::write(r.repo.join("artifacts/2025/build.tar"), vec![0u8; 4096]).unwrap();
    std::fs::create_dir_all(r.repo.join("logs")).unwrap();
    std::fs::write(r.repo.join("logs/today.log"), "x").unwrap();
    std::fs::write(r.repo.join(".gitignore"), "/logs/\n").unwrap();
    // Before anything is indexed, no repository and nothing to report.
    assert!(r.json("/argus/api/status")["repos"].as_array().unwrap().is_empty());

    let add = json!({ "path": r.repo.to_string_lossy() }).to_string();
    let (status, _, _) = r.post(
        "/argus/api/repos",
        add.as_bytes(),
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 200);
    r.wait_ready();
    let status = r.json("/argus/api/status");
    let bulky = status["repos"][0]["bulky"].as_array().unwrap();
    assert_eq!(bulky.len(), 1, "the ignored `logs/` is not reported: {status}");
    assert_eq!(bulky[0]["path"], "artifacts");
    assert_eq!(bulky[0]["ignore_line"], "/artifacts/");
    // The fixture is not a git repository, where rg reads `.ignore` but not `.gitignore`.
    assert!(
        bulky[0]["ignore_file"].as_str().unwrap().ends_with("/.ignore"),
        "{status}"
    );
    assert_eq!(
        (bulky[0]["files"].as_u64(), bulky[0]["bytes"].as_u64()),
        (Some(1), Some(4096))
    );
    assert!(bulky[0]["reason"].as_str().unwrap().contains("archives"), "{status}");
    // The page renders the warning from these fields.
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("d.ignore_line") && page.contains("Searches would read"));

    // Found when the folder is indexed, not on every status call: a folder
    // added since shows only after the next index.
    std::fs::create_dir_all(r.repo.join("dist")).unwrap();
    std::fs::write(r.repo.join("dist/bundle.js"), "var a;").unwrap();
    for _ in 0..3 {
        let again = r.json("/argus/api/status");
        assert_eq!(again["repos"][0]["bulky"].as_array().unwrap().len(), 1, "{again}");
    }
    let (status, _, _) = r.post(
        "/argus/api/repos",
        add.as_bytes(),
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 200);
    r.wait_ready();
    let status = r.json("/argus/api/status");
    let lines: Vec<&str> = status["repos"][0]["bulky"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["ignore_line"].as_str().unwrap())
        .collect();
    assert_eq!(lines, ["/artifacts/", "/dist/"], "{status}");

    // A folder deleted after it was added shows as missing, not ready, and
    // can still be removed from the list.
    let parked = r.repo.with_file_name("shop-parked");
    std::fs::rename(&r.repo, &parked).unwrap();
    let gone = r.json("/argus/api/status");
    assert_eq!(gone["repos"][0]["state"], "missing", "{gone}");
    assert!(gone["repos"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("no longer exists"));
    std::fs::rename(&parked, &r.repo).unwrap();
    assert_eq!(r.json("/argus/api/status")["repos"][0]["state"], "ready");

    // `DELETE /argus/api/repos` with the path in a JSON body (as `argus ab` sends it).
    let response = r
        .agent
        .run(
            ureq::http::Request::builder()
                .method("DELETE")
                .uri(format!("{}/argus/api/repos", r.base))
                .header("content-type", "application/json")
                .body(add.clone().into_bytes())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let answer: Value = serde_json::from_slice(&response.into_body().read_to_vec().unwrap()).unwrap();
    assert_eq!(answer["removed"], true, "{answer}");
    assert!(r.json("/argus/api/status")["repos"].as_array().unwrap().is_empty());
}

/// A passing pytest run of `n` tests.
fn run_of(n: usize) -> String {
    let mut run = format!(
        "============================= test session starts ==============================\ncollected {n} items\n\n"
    );
    for i in 0..n {
        run.push_str(&format!(
            "tests/test_orders.py::test_case_number_{i} PASSED                              [{:3}%]\n",
            i * 100 / n
        ));
    }
    run + &format!("\n============================= {n} passed in 9.87s ==============================\n")
}

/// Append a shell call that ran `cmd` and printed `output`.
fn push_call(body: &mut Value, id: &str, cmd: &str, output: &str) {
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "function_call", "name": "shell", "call_id": id, "arguments": json!({ "command": ["bash", "-lc", cmd] }).to_string() }));
    items.push(json!({ "type": "function_call_output", "call_id": id, "output": format!("Exit code: 0\nWall time: 9.9 seconds\nOutput:\n{output}") }));
}

fn has_context(body: &Value) -> bool {
    body.to_string().contains("<argus_context>")
}

#[test]
fn a_refused_rewrite_is_sent_again_without_its_new_rewrites() {
    let r = start_with(
        provider_with(Box::new(|_, body, _| {
            if String::from_utf8_lossy(body).contains("<argus_context>") {
                (400, REFUSAL.to_string())
            } else {
                (200, STREAM.to_string())
            }
        })),
        |_| {},
    );
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    // Turn 1: the test run is shortened; nothing about the code yet.
    let mut body = request_body(&cwd, "conv-r", "please help me");
    let (status, _) = r.send(&body);
    assert_eq!(status, 200);
    let first = r.sent().pop().unwrap();
    assert!(!has_context(&first));
    let shortened = first["input"][3].clone();
    assert!(
        shortened["output"].as_str().unwrap().contains("Output:\nok"),
        "{shortened}"
    );

    // Turn 2: a message about the code gets a pack; the provider refuses it.
    body["input"]
        .as_array_mut()
        .unwrap()
        .push(user("create_order must validate the payload"));
    let (status, answer) = r.send(&body);
    assert_eq!(status, 200, "the client gets the retry's answer");
    assert_eq!(String::from_utf8(answer).unwrap(), STREAM);
    let sent = r.sent();
    assert_eq!(sent.len(), 3, "the refused request and its retry");
    assert!(has_context(&sent[1]), "the first try carried the pack");
    assert!(!has_context(&sent[2]), "the retry did not");
    assert_eq!(sent[2]["input"][3], shortened, "an earlier decision keeps its bytes");
    assert_eq!(sent[2]["input"].as_array().unwrap().len(), 5);

    // Turn 3: the reverted item stays as the client sent it.
    body["input"].as_array_mut().unwrap().push(user("ok, do it"));
    let (status, _) = r.send(&body);
    assert_eq!(status, 200);
    let sent = r.sent();
    assert_eq!(sent.len(), 4, "no retry needed");
    assert!(!has_context(&sent[3]));
    assert_eq!(sent[3]["input"][3], shortened);

    let status = r.json("/argus/api/status");
    let session = &status["sessions"][0];
    assert_eq!(session["raw_retries"], 1, "{session}");
    assert_eq!(session["requests"], 3, "a retry is not another request");
    assert_eq!(status["monitor"]["raw_retries"], 1);
    let traces = r.json("/argus/api/sessions/conv-r/requests");
    let requests = traces["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 3, "{traces}");
    assert_eq!(
        (
            requests[1]["request"].as_u64(),
            requests[1]["retried"].as_bool(),
            requests[1]["status"].as_u64()
        ),
        (Some(2), Some(true), Some(200))
    );
    assert_eq!(requests[1]["proxy_added_tokens"], 0, "the retry added nothing");
}

/// A provider that refuses the second request, and only when the third one has its answer.
fn refusing_late() -> (u16, Received) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let received: Received = Arc::default();
    let log = received.clone();
    std::thread::spawn(move || {
        for (n, mut request) in server.incoming_requests().enumerate() {
            let mut body = Vec::new();
            request.as_reader().read_to_end(&mut body).unwrap();
            let url = request.url().to_string();
            log.lock().unwrap().push(("POST".into(), url, Vec::new(), body));
            std::thread::spawn(move || {
                let (status, text) = if n == 1 { (400, REFUSAL) } else { (200, STREAM) };
                if n == 1 {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                let answer = tiny_http::Response::from_string(text).with_status_code(status);
                let _ = request.respond(answer);
            });
        }
    });
    (port, received)
}

#[test]
fn a_late_refusal_undoes_nothing_that_went_out_since() {
    let (r, _) = with_templates(refusing_late());
    let [call, output] = test_run("c1");
    let mut items = vec![user(ASKED), call, output];
    r.forwarded(&turn("conv-late", &items[..1]), &[]);
    // The person stops the request with the test run in it and types on.
    let given_up = turn("conv-late", &items);
    let next = std::thread::scope(|s| {
        let waits = s.spawn(|| r.send(&given_up));
        while r.sent().len() < 2 {
            std::thread::sleep(Duration::from_millis(20));
        }
        items.extend([user("<turn_aborted>\nStopped.\n</turn_aborted>"), user(NEXT)]);
        let (status, _) = r.send(&turn("conv-late", &items));
        assert_eq!((status, r.sent().len()), (200, 3), "the first one has no answer yet");
        assert_eq!(waits.join().unwrap().0, 200);
        r.sent()[2]["input"].as_array().unwrap().clone()
    });
    assert!(shortened(&next[3]) && enhanced(next.last().unwrap(), NEXT));
    let sent = r.sent();
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[3], given_up, "sent again as it came");
    // What the accepted one had stays as it was.
    items.extend([answer("It passes."), user(THIRD)]);
    let last = r.forwarded(&turn("conv-late", &items), &[]);
    assert_extends(&last, &next);
    assert!(enhanced(last.last().unwrap(), THIRD));
    let status = r.json("/argus/api/status");
    assert_eq!(status["sessions"][0]["raw_retries"], 1, "{status}");
    let traces = r.json("/argus/api/sessions/conv-late/requests");
    let mut requests = traces["requests"].as_array().unwrap().clone();
    requests.sort_by_key(|request| request["request"].as_u64());
    let of = |n: usize, key: &str| requests[n][key].as_i64().unwrap();
    assert_eq!(requests[1]["retried"], true, "{traces}");
    assert_eq!((of(1, "proxy_removed_tokens"), of(1, "proxy_added_tokens")), (0, 0));
    assert!(of(2, "proxy_removed_tokens") > 0 && of(2, "proxy_added_tokens") > 0);
    assert_eq!(requests[1]["largest_outputs"][0]["shortened"], false, "{traces}");
}

#[test]
fn a_rate_limit_is_relayed_without_a_retry() {
    let r = start_with(
        provider_with(Box::new(|_, _, _| {
            (
                429,
                r#"{"error":{"type":"rate_limit_exceeded","code":"rate_limit_exceeded"}}"#.to_string(),
            )
        })),
        |_| {},
    );
    let (status, answer) = r.send(&request_body(Path::new("/somewhere/else"), "conv-l", "run the tests"));
    assert_eq!(status, 429);
    assert!(String::from_utf8(answer).unwrap().contains("rate_limit_exceeded"));
    assert_eq!(r.sent().len(), 1, "never retried");
    assert!(r.sent()[0]["input"][3]["output"]
        .as_str()
        .unwrap()
        .contains("Output:\nok"));
}

#[test]
fn an_unchanged_request_or_one_with_only_old_rewrites_is_never_retried() {
    // The first request is accepted, every later one refused.
    let r = start_with(
        provider_with(Box::new(|_, _, n| {
            if n == 0 {
                (200, STREAM.to_string())
            } else {
                (400, REFUSAL.to_string())
            }
        })),
        |_| {},
    );
    let mut body = request_body(Path::new("/somewhere/else"), "conv-o", "run the tests");
    assert_eq!(r.send(&body).0, 200);
    // Only the earlier decision changes this body: a retry would send the same.
    body["input"].as_array_mut().unwrap().push(user("thanks"));
    let (status, answer) = r.send(&body);
    assert_eq!(status, 400);
    assert_eq!(
        String::from_utf8(answer).unwrap(),
        REFUSAL,
        "the refusal is relayed as it came"
    );
    assert_eq!(r.sent().len(), 2);
    // A body Argus did not change at all.
    let plain = json!({ "model": "gpt-test", "prompt_cache_key": "conv-u", "input": [user("hello")] });
    let raw = serde_json::to_vec(&plain).unwrap();
    let (status, _, _) = r.post("/v1/responses", &raw, &[("authorization", "Bearer k")]);
    assert_eq!(status, 400);
    assert_eq!(r.sent().len(), 3);
    assert_eq!(r.last().3, raw, "forwarded byte for byte");
    assert_eq!(r.json("/argus/api/status")["monitor"]["raw_retries"], 0);
}

#[test]
fn old_settings_load_with_the_skeleton_mapped() {
    let r = start_with(provider(), |data| {
        std::fs::write(
            data.join("daemon.json"),
            r#"{"repos":[],"settings":{"inject_context":true,"shorten_outputs":true,"shorten_reads":true,"context_budget":1500,"auto_index":true}}"#,
        )
        .unwrap();
    });
    let status = r.json("/argus/api/status");
    let settings = &status["settings"];
    assert_eq!(settings["rules"]["skeleton"], "on", "{settings}");
    assert_eq!(settings["shorten_reads"], true);
    assert_eq!(settings["rules"]["check"], "on");
    assert_eq!(settings["rules"]["noise"], "shadow");
    assert_eq!(settings["holdout_share"], 0.0);
    assert_eq!(
        settings["pack_conversation_budget"], 3000,
        "a missing key takes its default"
    );
    assert_eq!(status["settings_error"], Value::Null);
    // An older client that changes only shorten_reads, sending the rest back.
    let mut back = settings.clone();
    back["shorten_reads"] = json!(false);
    let saved = r.api("/argus/api/settings", &back);
    assert_eq!(saved["rules"]["skeleton"], "shadow");
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(r.dir.path().join("data/daemon.json")).unwrap()).unwrap();
    assert_eq!(file["settings"]["rules"]["skeleton"], "shadow");
    assert_eq!(file["settings"]["shorten_reads"], false);
}

#[test]
fn an_unreadable_settings_file_starts_from_the_defaults_and_says_so() {
    let r = start_with(provider(), |data| {
        std::fs::write(
            data.join("daemon.json"),
            r#"{"repos":[],"settings":{"rules":{"check":"often"}}}"#,
        )
        .unwrap();
    });
    let status = r.json("/argus/api/status");
    assert_eq!(status["settings"], serde_json::to_value(Settings::default()).unwrap());
    let error = status["settings_error"].as_str().expect("an error is shown");
    assert!(error.contains("daemon.json"), "{error}");
    assert!(
        r.dir.path().join("data/daemon.json.unreadable").exists(),
        "the old file is kept"
    );
    // The defaults are in use: a check run is shortened.
    r.send(&request_body(Path::new("/somewhere/else"), "conv-c", "run the tests"));
    assert!(r.sent()[0]["input"][3]["output"]
        .as_str()
        .unwrap()
        .contains("Output:\nok"));
    // Saving from the page clears it.
    r.api("/argus/api/settings", &json!({ "inject_context": true }));
    assert_eq!(r.json("/argus/api/status")["settings_error"], Value::Null);
}

#[test]
fn the_holdout_arm_forwards_the_clients_bytes_and_is_fixed_per_conversation() {
    let r = start();
    assert_eq!(
        r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }))["holdout_share"],
        1.0
    );
    let mut held = request_body(Path::new("/somewhere/else"), "conv-h", "run the tests");
    let raw = serde_json::to_vec(&held).unwrap();
    let (status, _, _) = r.post("/v1/responses", &raw, &[("authorization", "Bearer k")]);
    assert_eq!(status, 200);
    assert_eq!(r.last().3, raw, "byte-identical");
    let status = r.json("/argus/api/status");
    assert_eq!(status["sessions"][0]["mode"], "proxy-holdout");
    let check = status["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "check")
        .unwrap()
        .clone();
    assert_eq!(
        (
            check["stats"]["items"].as_u64(),
            check["stats"]["shadow_items"].as_u64()
        ),
        (Some(0), Some(1)),
        "what it would have saved is counted: {check}"
    );
    assert_eq!(status["holdout"]["holdout"]["sessions"], 1);
    assert_eq!(status["holdout"]["note"], "not enough sessions");

    // Share 0 holds nobody new out; the held-out conversation stays in its arm.
    r.api("/argus/api/settings", &json!({ "holdout_share": 0.0 }));
    held["input"].as_array_mut().unwrap().push(user("thanks"));
    let raw = serde_json::to_vec(&held).unwrap();
    r.post("/v1/responses", &raw, &[("authorization", "Bearer k")]);
    assert_eq!(r.last().3, raw, "still in the holdout arm");
    r.send(&request_body(Path::new("/somewhere/else"), "conv-p", "run the tests"));
    assert!(r.sent()[2]["input"][3]["output"]
        .as_str()
        .unwrap()
        .contains("Output:\nok"));
    let status = r.json("/argus/api/status");
    let modes: Vec<(&str, &str)> = status["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["mode"].as_str().unwrap()))
        .collect();
    assert!(
        modes.contains(&("conv-h", "proxy-holdout")) && modes.contains(&("conv-p", "proxy")),
        "{modes:?}"
    );
}

#[test]
fn a_conversation_continues_its_counters_after_a_restart() {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.canonicalize().unwrap().join("shop");
    let cfg = config(dir.path(), &repo, port);
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build());
    let mut body = request_body(Path::new("/somewhere/else"), "conv-s", "run the tests");
    let send = |addr: std::net::SocketAddr, body: &Value| {
        let response = agent
            .post(format!("http://{addr}/v1/responses"))
            .header("authorization", "Bearer k")
            .send(serde_json::to_vec(body).unwrap())
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        response.into_body().read_to_vec().unwrap();
    };

    let _slot = Slot::take();
    // The first daemon serves one request and stops.
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        send(first.addr, &body);
    }
    // A new daemon on the same data folder: the stored record goes on.
    let second = Serving::start(Daemon::open(cfg).unwrap());
    let addr = second.addr;
    body["input"].as_array_mut().unwrap().push(user("thanks"));
    send(addr, &body);
    let status: Value = serde_json::from_slice(
        &agent
            .get(format!("http://{addr}/argus/api/status"))
            .call()
            .unwrap()
            .into_body()
            .read_to_vec()
            .unwrap(),
    )
    .unwrap();
    let session = &status["sessions"][0];
    assert_eq!(session["input_tokens"], 2400, "{session}");
    assert_eq!(session["output_tokens"], 600);
    assert_eq!(session["requests"], 2);
    assert_eq!(status["sessions"].as_array().unwrap().len(), 1);
    assert!(session["removed_tokens_sent"].as_i64().unwrap() > 0);
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[test]
fn a_rule_with_too_many_recoveries_is_demoted_for_new_items_only() {
    let r = start_with(provider(), |data| {
        // Stored sessions of the last days: 200 judged check items, 40 of them recovered.
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        store
            .put_usage(&UsageRecord {
                id: "earlier".to_string(),
                task_id: "earlier".to_string(),
                mode: "proxy".to_string(),
                started_at: now - 3600,
                finished_at: now - 3600,
                rule_stats: json!({ "by_rule": { "check": { "items": 200, "judged": 200, "recovered": 40 } } })
                    .to_string(),
                ..UsageRecord::default()
            })
            .unwrap();
    });
    let mut body = request_body(Path::new("/somewhere/else"), "conv-d", "run the tests");
    r.send(&body);
    let before = r.sent()[0]["input"][3].clone();
    assert!(before["output"].as_str().unwrap().contains("Output:\nok"));
    // The check runs once per 50 recorded responses.
    let filler = json!({ "model": "gpt-test", "prompt_cache_key": "filler", "input": [user("hello")] });
    for _ in 0..49 {
        assert_eq!(r.send(&filler).0, 200);
    }
    let status = r.json("/argus/api/status");
    let reason = status["settings"]["demoted"]["check"]
        .as_str()
        .expect("check is demoted")
        .to_string();
    assert!(reason.starts_with("recovery 20.0% over 200 items since 20"), "{reason}");
    let check = status["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "check")
        .unwrap()
        .clone();
    assert_eq!(
        (check["mode"].as_str(), check["effective_mode"].as_str()),
        (Some("on"), Some("shadow"))
    );
    assert_eq!(check["demoted"], reason.as_str());
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(r.dir.path().join("data/daemon.json")).unwrap()).unwrap();
    assert_eq!(file["settings"]["demoted"]["check"], reason.as_str(), "saved");

    // The earlier item keeps its bytes; a new one is sent whole.
    push_call(&mut body, "c2", "pytest -v tests/test_orders.py", &run_of(301));
    r.send(&body);
    let sent = r.sent().pop().unwrap();
    assert_eq!(sent["input"][3], before);
    assert_eq!(sent["input"][5], body["input"][5], "sent as the client sent it");

    // Re-enabled: counting starts again from now, and new items are shortened.
    let saved = r.api("/argus/api/settings", &json!({ "clear_demotion": "check" }));
    assert!(saved["demoted"].as_object().unwrap().is_empty());
    assert!(saved["rule_since"]["check"].as_i64().is_some());
    push_call(&mut body, "c3", "pytest -q tests", &run_of(302));
    r.send(&body);
    let sent = r.sent().pop().unwrap();
    assert_eq!(sent["input"][3], before);
    assert_eq!(sent["input"][5], body["input"][5], "decided once");
    assert!(
        sent["input"][7]["output"].as_str().unwrap().contains("Output:\nok"),
        "{}",
        sent["input"][7]
    );
}

#[test]
fn a_cold_restart_is_counted_after_an_idle_gap() {
    let r = start_with(
        provider_with(Box::new(|_, _, n| match n {
            0 => (200, stream_with(50_000, 0)),
            _ => (200, stream_with(52_000, 1_000)),
        })),
        |_| {},
    );
    let mut body = request_body(Path::new("/somewhere/else"), "conv-g", "run the tests");
    r.send(&body);
    r.serving.daemon.advance_clock(400);
    body["input"].as_array_mut().unwrap().push(user("still there?"));
    r.send(&body);
    let status = r.json("/argus/api/status");
    let session = &status["sessions"][0];
    assert_eq!(
        (session["cold_restarts"].as_u64(), session["cold_tokens"].as_i64()),
        (Some(1), Some(49_000)),
        "{session}"
    );
    assert_eq!(status["monitor"]["cold_restarts"], 1);
}

#[test]
fn a_tool_called_from_inside_an_exec_script_is_not_listed_as_never_called() {
    let r = start();
    let mut body = request_body(Path::new("/somewhere/else"), "conv-nested", "reset the browser");
    body["tools"] = json!([
        { "type": "function", "name": "view_image", "description": "Shows an image.", "parameters": { "type": "object" } },
        { "type": "namespace", "name": "mcp__cua_repl__", "description": "Computer use.", "tools": [
            { "type": "function", "name": "js_reset", "description": "Resets.", "parameters": { "type": "object" } },
            { "type": "function", "name": "js", "description": "Runs.", "parameters": { "type": "object" } }
        ] },
        { "type": "namespace", "name": "clock", "description": "Time.", "tools": [
            { "type": "function", "name": "curr_time", "description": "The time.", "parameters": { "type": "object" } }
        ] }
    ]);
    let ghosts = |r: &Running| -> Vec<String> {
        r.json("/argus/api/status")["ghost_tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["name"].as_str().unwrap().to_string())
            .collect()
    };
    r.send(&body);
    let before = ghosts(&r);
    assert!(
        ["mcp__cua_repl__js_reset", "clockcurr_time", "view_image"]
            .iter()
            .all(|n| before.iter().any(|g| g == n)),
        "{before:?}"
    );
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "custom_tool_call", "call_id": "s1", "name": "exec",
        "input": "await tools.mcp__cua_repl__js_reset({});\nconst t = await tools.clock__curr_time();\ntext(String(t));" }));
    items.push(json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": "ok" }));
    r.send(&body);
    let after = ghosts(&r);
    assert!(
        !after
            .iter()
            .any(|g| g == "mcp__cua_repl__js_reset" || g == "clockcurr_time"),
        "{after:?}"
    );
    assert!(after.iter().any(|g| g == "mcp__cua_repl__js"), "{after:?}");
    assert!(after.iter().any(|g| g == "view_image"), "{after:?}");
}

#[test]
fn a_tool_that_is_declared_again_counts_once_in_a_request() {
    let r = start();
    let tool = |text: &str| json!({ "type": "function", "name": "view_image", "description": text, "parameters": { "type": "object" } });
    let mut body = request_body(Path::new("/somewhere/else"), "conv-again", "run the tests");
    body["tools"] = json!([tool("Shows an image.")]);
    let seen = |body: &Value| {
        r.send(body);
        let status = r.json("/argus/api/status");
        let row = &status["ghost_tools"][0];
        assert_eq!(row["name"], "view_image", "{status}");
        (row["requests_seen"].as_u64().unwrap(), row["tokens"].as_u64().unwrap())
    };
    let (_, once) = seen(&body);
    // Newer versions of Codex send a tool that changed once more, behind the history.
    let changed = tool("Shows an image, in full size or a part of it, for you to look at.");
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "additional_tools", "role": "developer", "tools": [changed] }));
    let (requests, tokens) = seen(&body);
    assert_eq!(requests, 2);
    assert!(tokens > once, "the last definition: {tokens}");
}

#[test]
fn the_status_reports_rules_holdout_prefix_ghost_tools_monitor_and_annuity() {
    let r = start();
    let mut body = request_body(Path::new("/somewhere/else"), "conv-t", "run the tests");
    body["tools"] = json!([
        { "type": "function", "name": "shell", "description": "Runs a shell command.", "parameters": { "type": "object" } },
        { "type": "function", "name": "view_image", "description": "Shows an image.", "parameters": { "type": "object" } },
        { "type": "namespace", "name": "mcp__docs__", "description": "Docs.", "tools": [
            { "type": "function", "name": "lookup", "description": "Looks a term up.", "parameters": { "type": "object" } },
            { "type": "function", "name": "fetch", "description": "Fetches a page.", "parameters": { "type": "object" } }
        ] }
    ]);
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "function_call", "name": "lookup", "namespace": "mcp__docs__", "call_id": "m1", "arguments": "{}" }));
    items.push(json!({ "type": "function_call_output", "call_id": "m1", "output": "a short answer" }));
    r.send(&body);
    let status = r.json("/argus/api/status");

    let rules = status["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 14);
    let check = rules.iter().find(|x| x["id"] == "check").unwrap();
    assert_eq!(
        (check["kind"].as_str(), check["mode"].as_str()),
        (Some("lossy"), Some("on"))
    );
    assert_eq!(check["stats"]["items"], 1);
    assert_eq!(check["healthy"], false, "too few judged items to say");
    assert!(rules
        .iter()
        .any(|x| x["id"] == "rerun_delta" && x["kind"] == "measure_only"));
    assert_eq!(status["thresholds"]["min_judged"], 200);
    assert!(status["cohorts"].is_array());
    // Started while nobody was held out: not placed in an arm at random.
    assert_eq!(status["holdout"]["proxy"]["sessions"], 0);
    assert_eq!(status["holdout"]["left_out"], 1);
    assert_eq!(status["holdout"]["note"], "not enough sessions");

    let prefix = &status["prefix"];
    assert_eq!(
        (prefix["proxy_breaks"].as_u64(), prefix["client_breaks"].as_u64()),
        (Some(0), Some(0))
    );
    // The old key stays for clients of a daemon from before the rename.
    assert_eq!(prefix["lge_breaks"], prefix["proxy_breaks"]);
    assert!(prefix["fixed"]["instructions_tokens"].as_u64().unwrap() > 0);
    let groups = prefix["fixed"]["groups"].as_array().unwrap();
    let docs = groups
        .iter()
        .find(|g| g["group"] == "docs")
        .expect("the MCP server is a group");
    assert_eq!((docs["mcp"].as_bool(), docs["tools"].as_u64()), (Some(true), Some(2)));
    assert_eq!(docs["config"], "[mcp_servers.docs]");
    assert!(groups.iter().any(|g| g["group"] == "built-in" && g["tools"] == 2));
    let ghosts: Vec<&str> = status["ghost_tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    assert!(
        ghosts.contains(&"mcp__docs__fetch") && ghosts.contains(&"view_image"),
        "{ghosts:?}"
    );
    assert!(
        !ghosts.contains(&"mcp__docs__lookup") && !ghosts.contains(&"shell"),
        "called: {ghosts:?}"
    );

    assert_eq!(status["monitor"]["raw_retries"], 0);
    assert_eq!(status["monitor"]["cold_restarts"], 0);
    let removed = status["annuity"]["removed_tokens_sent"].as_i64().unwrap();
    assert!(removed > 0, "{}", status["annuity"]);
    let session = &status["sessions"][0];
    assert_eq!(session["removed_tokens_sent"].as_i64(), Some(removed));
    assert_eq!(session["added_tokens_sent"], 0);
    assert_eq!(session["net_tokens"].as_i64(), Some(removed));
    let share = session["net_share"].as_f64().unwrap();
    assert!(
        (share - removed as f64 / (1200 + removed) as f64).abs() < 1e-9,
        "{share}"
    );
    assert_eq!(status["settings_error"], Value::Null);

    // The trace of the request, for `argus ab`.
    let traces = r.json("/argus/api/sessions/conv-t/requests");
    assert_eq!(traces["known"], true);
    let t = &traces["requests"][0];
    assert_eq!(
        (
            t["request"].as_u64(),
            t["input_tokens"].as_i64(),
            t["cached_input_tokens"].as_i64()
        ),
        (Some(1), Some(1200), Some(1000))
    );
    assert_eq!(
        (t["output_tokens"].as_i64(), t["reasoning_tokens"].as_i64()),
        (Some(300), Some(250))
    );
    assert_eq!(t["proxy_removed_tokens"].as_i64(), Some(removed));
    assert_eq!(
        t["lge_removed_tokens"], t["proxy_removed_tokens"],
        "the old key stays for old clients"
    );
    let largest = t["largest_outputs"].as_array().unwrap();
    assert_eq!(largest.len(), 2, "{t}");
    assert_eq!(
        (largest[0]["command"].as_str(), largest[0]["shortened"].as_bool()),
        (Some("pytest -v"), Some(true))
    );
    assert_eq!(
        (largest[1]["command"].as_str(), largest[1]["shortened"].as_bool()),
        (Some("mcp__docs__lookup"), Some(false))
    );
    assert!(largest[0]["tokens"].as_u64().unwrap() > largest[1]["tokens"].as_u64().unwrap());
    let unknown = r.json("/argus/api/sessions/nobody/requests");
    assert_eq!(
        (unknown["known"].as_bool(), unknown["requests"].as_array().map(Vec::len)),
        (Some(false), Some(0))
    );
}

#[test]
fn each_trace_keeps_its_own_request_when_the_next_one_arrives_early() {
    // Codex sends the next request of a conversation as soon as the previous
    // answer is complete, while the proxy may still be relaying its end. Here
    // the first answer is slow, so the second request is rewritten before the
    // first one's trace is taken.
    let slow = provider_with(Box::new(|_, _, n| {
        if n == 0 {
            std::thread::sleep(Duration::from_millis(1500));
        }
        (200, stream_with(1000 + n as i64, 0))
    }));
    let received = slow.1.clone();
    let r = start_with(slow, |_| {});
    let first = request_body(Path::new("/somewhere/else"), "conv-race", "run the tests");
    let mut second = first.clone();
    let input = second["input"].as_array_mut().unwrap();
    input.push(json!({ "type": "function_call", "name": "shell", "call_id": "c2", "arguments": json!({ "command": ["bash", "-lc", "ls"] }).to_string() }));
    input.push(json!({ "type": "function_call_output", "call_id": "c2", "output": "Exit code: 0\nWall time: 0.1 seconds\nOutput:\nREADME.md\n" }));
    std::thread::scope(|s| {
        let a = s.spawn(|| r.send(&first));
        let arrived = || {
            received
                .lock()
                .unwrap()
                .iter()
                .any(|(_, url, ..)| url.ends_with("/responses"))
        };
        while !arrived() && !a.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let b = s.spawn(|| r.send(&second));
        assert_eq!(a.join().unwrap().0, 200);
        assert_eq!(b.join().unwrap().0, 200);
    });
    let traces = r.json("/argus/api/sessions/conv-race/requests");
    let mut got: Vec<(u64, i64)> = traces["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["request"].as_u64().unwrap(), t["input_tokens"].as_i64().unwrap()))
        .collect();
    got.sort();
    assert_eq!(got, vec![(1, 1000), (2, 1001)], "{traces}");
}

// ------------------------------------------------- restarts, packs, settings, origin

fn send_to(agent: &ureq::Agent, addr: std::net::SocketAddr, body: &Value) {
    let response = agent
        .post(format!("http://{addr}/v1/responses"))
        .header("authorization", "Bearer k")
        .send(serde_json::to_vec(body).unwrap())
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    response.into_body().read_to_vec().unwrap();
}

fn status_of(agent: &ureq::Agent, addr: std::net::SocketAddr) -> Value {
    let answer = agent
        .get(format!("http://{addr}/argus/api/status"))
        .call()
        .unwrap()
        .into_body()
        .read_to_vec()
        .unwrap();
    serde_json::from_slice(&answer).unwrap()
}

/// The check rule's (items, judged) on the status page.
fn check_items(status: &Value) -> (u64, u64) {
    let rules = status["rules"].as_array().unwrap();
    let check = rules.iter().find(|x| x["id"] == "check").unwrap();
    (
        check["stats"]["items"].as_u64().unwrap(),
        check["stats"]["judged"].as_u64().unwrap(),
    )
}

fn plain_agent() -> ureq::Agent {
    ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build())
}

#[test]
fn a_restart_does_not_count_old_items_again() {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    let agent = plain_agent();
    let mut body = request_body(Path::new("/somewhere/else"), "conv-dc", "run the tests");
    // Three more calls, so the pytest item is judged.
    for i in 2..=4 {
        push_call(&mut body, &format!("c{i}"), &format!("ls dir{i}"), "a\n");
    }
    let _slot = Slot::take();
    let before = {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        send_to(&agent, first.addr, &body);
        body["input"].as_array_mut().unwrap().push(user("thanks"));
        send_to(&agent, first.addr, &body);
        check_items(&status_of(&agent, first.addr))
    };
    assert_eq!(before, (1, 1));
    for again in ["thanks again", "and again"] {
        let next = Serving::start(Daemon::open(cfg.clone()).unwrap());
        body["input"].as_array_mut().unwrap().push(user(again));
        send_to(&agent, next.addr, &body);
        assert_eq!(
            check_items(&status_of(&agent, next.addr)),
            before,
            "the one item is counted once"
        );
    }
    assert_eq!(received.lock().unwrap().len(), 4);
}

#[test]
fn a_restart_keeps_old_items_bytes_whatever_the_settings_say_now() {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    let agent = plain_agent();
    let mut body = request_body(Path::new("/somewhere/else"), "conv-rs", "run the tests");
    let _slot = Slot::take();
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        send_to(&agent, first.addr, &body);
        // Only new items follow the new mode.
        let r = agent
            .post(format!("http://{}/argus/api/settings", first.addr))
            .header("content-type", "application/json")
            .send(json!({ "rules": { "check": "shadow" } }).to_string())
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        body["input"].as_array_mut().unwrap().push(user("thanks"));
        send_to(&agent, first.addr, &body);
    }
    let second = Serving::start(Daemon::open(cfg).unwrap());
    body["input"].as_array_mut().unwrap().push(user("thanks again"));
    send_to(&agent, second.addr, &body);
    let sent: Vec<Value> = received
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, _, b)| serde_json::from_slice(b).unwrap())
        .collect();
    assert!(sent[0]["input"][3]["output"]
        .as_str()
        .unwrap()
        .contains("ok: 300 passed"));
    assert_eq!(sent[1]["input"][3], sent[0]["input"][3], "same daemon: replayed");
    assert_eq!(
        sent[2]["input"][3], sent[0]["input"][3],
        "after a restart: the same bytes"
    );
}

#[test]
fn a_pack_keeps_its_place_when_the_graph_goes_away() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    let mut body = request_body(&cwd, "conv-g", "create_order must validate the payload");
    r.send(&body);
    let first = r.sent().pop().unwrap();
    assert!(has_context(&first), "a pack was added");
    // Added again from the page: indexed again, so no graph for a while.
    r.api("/argus/api/repos", &json!({ "path": r.repo.to_string_lossy() }));
    body["input"].as_array_mut().unwrap().push(user("thanks"));
    r.send(&body);
    let second = r.sent().pop().unwrap();
    assert_eq!(second["input"][2], first["input"][2]);
    r.wait_ready();
    let response = r
        .agent
        .run(
            ureq::http::Request::builder()
                .method("DELETE")
                .uri(format!("{}/argus/api/repos", r.base))
                .header("content-type", "application/json")
                .body(json!({ "path": r.repo.to_string_lossy() }).to_string().into_bytes())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    body["input"].as_array_mut().unwrap().push(user("thanks again"));
    r.send(&body);
    let third = r.sent().pop().unwrap();
    assert_eq!(third["input"][2], first["input"][2], "the old message keeps its pack");
}

#[test]
fn a_message_seen_before_the_graph_never_gets_a_pack_later() {
    let r = start();
    let cwd = r.repo.join("orders_api");
    let mut body = request_body(&cwd, "conv-late", "create_order must validate the payload");
    r.send(&body);
    let first = r.sent().pop().unwrap();
    assert!(!has_context(&first), "no graph yet");
    r.add_repo();
    body["input"].as_array_mut().unwrap().push(user("thanks"));
    r.send(&body);
    let second = r.sent().pop().unwrap();
    assert!(!has_context(&second));
    assert_eq!(second["input"][2], first["input"][2], "the old prefix keeps its bytes");
}

#[test]
fn a_refused_pack_does_not_stop_a_later_one() {
    let r = start_with(
        provider_with(Box::new(|_, body, n| {
            if n == 0 && String::from_utf8_lossy(body).contains("<argus_context>") {
                (400, REFUSAL.to_string())
            } else {
                (200, STREAM.to_string())
            }
        })),
        |_| {},
    );
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    let mut body = request_body(&cwd, "conv-x", "create_order must validate the payload");
    r.send(&body);
    let sent = r.sent();
    assert_eq!(sent.len(), 2, "refused, then retried");
    assert!(has_context(&sent[0]) && !has_context(&sent[1]));
    // No pack about this code reached the model: the next message about it gets one.
    body["input"]
        .as_array_mut()
        .unwrap()
        .push(user("create_order should validate the payload fields too"));
    r.send(&body);
    assert!(has_context(&r.sent().pop().unwrap()));
}

#[test]
fn unreadable_settings_stay_in_the_file_until_saved_from_the_page() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.canonicalize().unwrap();
    let cfg = config(dir.path(), &repo, port);
    std::fs::create_dir_all(&cfg.data_dir).unwrap();
    let file = cfg.data_dir.join("daemon.json");
    let settings = json!({ "shorten_outputs": false, "inject_context": false, "rules": { "check": "often" } });
    std::fs::write(
        &file,
        json!({ "repos": [repo.to_string_lossy()], "settings": settings }).to_string(),
    )
    .unwrap();
    let agent = plain_agent();
    let _slot = Slot::take();
    {
        let _first = Serving::start(Daemon::open(cfg.clone()).unwrap());
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        kept["settings"], settings,
        "the user's settings are not replaced by the defaults"
    );
    assert_eq!(kept["repos"], json!([repo.to_string_lossy()]));
    let second = Serving::start(Daemon::open(cfg).unwrap());
    let status = status_of(&agent, second.addr);
    assert!(!status["settings_error"].is_null(), "the user is still told");
    // Saving from the page ends it.
    let r = agent
        .post(format!("http://{}/argus/api/settings", second.addr))
        .header("content-type", "application/json")
        .send(json!({ "inject_context": true }).to_string())
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["settings"]["inject_context"], true);
    assert!(status_of(&agent, second.addr)["settings_error"].is_null());
}

#[test]
fn only_this_daemons_own_pages_may_drive_it() {
    let r = start();
    let change = br#"{"holdout_share":1.0,"shorten_outputs":false}"#;
    for origin in [
        "http://localhost.attacker.example",
        "http://127.0.0.1.nip.io",
        "http://localhost:1@evil.example",
        "https://evil.example",
    ] {
        let (status, _, _) = r.post(
            "/argus/api/settings",
            change,
            &[("origin", origin), ("content-type", "application/json")],
        );
        assert_eq!(status, 403, "{origin}");
    }
    // A form or a text/plain POST needs no preflight in a browser: refused.
    let (status, _, _) = r.post("/argus/api/settings", change, &[("content-type", "text/plain")]);
    assert_eq!(status, 403);
    let s = r.json("/argus/api/status");
    assert_eq!(
        (
            s["settings"]["holdout_share"].as_f64(),
            s["settings"]["shorten_outputs"].as_bool()
        ),
        (Some(0.0), Some(true))
    );
    // DNS rebinding: a page under another name that resolves here.
    let response = r
        .agent
        .run(
            ureq::http::Request::builder()
                .method("GET")
                .uri(format!("{}/argus/api/status", r.base))
                .header("host", "rebind.attacker.example")
                .body(())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(response.status().as_u16(), 403);
    // The daemon's own page, under any loopback name, still works.
    for origin in [r.base.clone(), r.base.replace("127.0.0.1", "localhost")] {
        let (status, _, _) = r.post(
            "/argus/api/settings",
            br#"{"inject_context":true}"#,
            &[
                ("origin", origin.as_str()),
                ("content-type", "application/json; charset=utf-8"),
            ],
        );
        assert_eq!(status, 200, "{origin}");
    }
}

#[test]
fn a_page_of_another_site_cannot_call_the_graph_tools() {
    let list = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let json_type = ("content-type", "application/json");
    let r = start();
    let call = |r: &Running, headers: &[(&str, &str)]| r.post("/mcp", list, headers).0;
    for headers in [
        &[json_type, ("origin", "https://evil.example")][..],
        // What a browser sends for a page whose address it keeps to itself.
        &[json_type, ("origin", "null")],
        &[json_type, ("origin", "http://127.0.0.1.nip.io")],
        // The page's own name resolves to this machine.
        &[json_type, ("host", "rebind.attacker.example")],
        // Sent without asking first.
        &[("content-type", "text/plain")],
        &[],
    ] {
        assert_eq!(call(&r, headers), 403, "{headers:?}");
    }
    // Codex and Claude Code send no origin; a page of this machine has its own.
    assert_eq!(call(&r, &[json_type]), 200);
    for origin in [&r.base, "http://localhost:3000", "http://[::1]:8787"] {
        assert_eq!(call(&r, &[json_type, ("origin", origin)]), 200, "{origin}");
    }
    // An image on another site's page starts nothing.
    let ask = |site: &str| {
        let request = r.agent.get(format!("{}/argus/api/status", r.base));
        request.header("sec-fetch-site", site).call().unwrap().status().as_u16()
    };
    assert_eq!((ask("cross-site"), ask("same-origin")), (403, 200));
    drop(r);

    // Where others may reach it, they know it by other names.
    let r = start_tuned(provider(), |_| {}, |cfg| cfg.host = "0.0.0.0".to_string());
    assert_eq!(call(&r, &[json_type, ("host", "argus:8787")]), 200);
    assert_eq!(
        call(
            &r,
            &[
                json_type,
                ("host", "rebind.example"),
                ("origin", "http://rebind.example")
            ]
        ),
        403
    );
}

// ------------------------------------------------- background requests, pack cost, long sessions

const ABOUT_ROUTES: &str = "create_order must validate the payload";
const ABOUT_AUDIT: &str = "record the delivery of the email in the audit log";
const ABOUT_MAILER: &str = "sendEmail should retry on a timeout";
/// In a file that the packs for the others do not name.
const ABOUT_HANDLER: &str = "getOrderHandler should answer 404 when there is no order";

/// The desktop app's prompt for a task's title, with the task after it.
fn title_prompt(task: &str) -> String {
    format!("You are a helpful assistant. You will be presented with a user prompt, and your job is to provide a short title for a task that will be created from that prompt.\n\nThe user prompt:\n{task}")
}

impl Running {
    /// A Responses request with `headers` added; what the provider received.
    fn send_with(&self, body: &Value, headers: &[(&str, &str)]) -> Value {
        let mut all = vec![("authorization", "Bearer k"), ("content-type", "application/json")];
        all.extend_from_slice(headers);
        let (status, _, _) = self.post("/v1/responses", &serde_json::to_vec(body).unwrap(), &all);
        assert_eq!(status, 200);
        serde_json::from_slice(&self.last().3).unwrap()
    }
}

/// The status row of the session `id`.
fn session_row(status: &Value, id: &str) -> Value {
    status["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .unwrap_or_else(|| panic!("no session {id}: {status}"))
        .clone()
}

#[test]
fn codex_background_requests_get_no_pack_and_are_counted_by_label() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    // Every new conversation would be held out; a background one never is.
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    let shortened = |sent: &Value| sent["input"][3]["output"].as_str().unwrap().contains("Output:\nok");

    // Codex's sub-agent header.
    let guardian = r.send_with(
        &request_body(&cwd, "bg-header", ABOUT_ROUTES),
        &[("x-openai-subagent", "guardian")],
    );
    assert!(!has_context(&guardian), "no pack: {guardian}");
    assert!(shortened(&guardian), "the rules apply as usual: {guardian}");
    // The same key in the body's client metadata.
    let mut metadata = request_body(&cwd, "bg-meta", ABOUT_ROUTES);
    metadata["client_metadata"] = json!({ "x-openai-subagent": "review" });
    let review = r.send_with(&metadata, &[]);
    assert!(!has_context(&review) && shortened(&review), "{review}");
    // The approval reviewer's model.
    let mut model = request_body(&cwd, "bg-model", ABOUT_ROUTES);
    model["model"] = json!("codex-auto-review");
    let reviewer = r.send_with(&model, &[]);
    assert!(!has_context(&reviewer) && shortened(&reviewer), "{reviewer}");
    // The desktop app's title prompt.
    let titled = r.send_with(&request_body(&cwd, "bg-title", &title_prompt(ABOUT_ROUTES)), &[]);
    assert!(!has_context(&titled) && shortened(&titled), "{titled}");
    // A later request of a background session gets none either.
    let mut next = request_body(&cwd, "bg-header", ABOUT_ROUTES);
    next["input"].as_array_mut().unwrap().push(user(ABOUT_AUDIT));
    let later = r.send_with(&next, &[("x-openai-subagent", "guardian")]);
    assert!(!has_context(&later), "{later}");

    // A spawned agent does real work: a conversation like any other.
    r.api("/argus/api/settings", &json!({ "holdout_share": 0.0 }));
    let spawned = r.send_with(
        &request_body(&cwd, "spawned", ABOUT_ROUTES),
        &[("x-openai-subagent", "collab_spawn")],
    );
    assert!(has_context(&spawned), "{spawned}");

    let status = r.json("/argus/api/status");
    for (id, label) in [
        ("bg-header", "guardian"),
        ("bg-meta", "review"),
        ("bg-model", "guardian"),
        ("bg-title", "title"),
    ] {
        let s = session_row(&status, id);
        assert_eq!(
            (s["mode"].as_str(), s["background"].as_str()),
            (Some("proxy-background"), Some(label)),
            "{s}"
        );
        assert_eq!(s["outputs_shortened"], 1, "{s}");
        assert_eq!(s["packs_added"], 0, "{s}");
    }
    assert_eq!(
        session_row(&status, "bg-header")["input_tokens"],
        2400,
        "the usage is recorded"
    );
    let spawned = session_row(&status, "spawned");
    assert_eq!(
        (spawned["mode"].as_str(), spawned["background"].as_str()),
        (Some("proxy"), None)
    );
    let by_label: Vec<(&str, u64, u64)> = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["label"].as_str().unwrap(),
                b["sessions"].as_u64().unwrap(),
                b["requests"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        by_label,
        [("guardian", 2, 3), ("review", 1, 1), ("title", 1, 1)],
        "{}",
        status["background"]
    );
    // Left out of the holdout comparison and the before-and-after numbers.
    // The spawned agent's session started with no share held out: it is
    // left out of the arms too, and counted as such.
    assert_eq!(status["holdout"]["proxy"]["sessions"], 0);
    assert_eq!(status["holdout"]["holdout"]["sessions"], 0);
    assert_eq!(status["holdout"]["left_out"], 1, "{}", status["holdout"]);
    let modes: Vec<&str> = status["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["mode"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["proxy"]);
    assert_eq!(status["packs"]["added"], 1);
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("x.background") && page.contains("s.background"));
}

#[test]
fn the_pack_budget_is_a_setting_that_bounds_what_packs_add() {
    let r = start();
    assert_eq!(Settings::default().pack_conversation_budget, 3000);
    let status = r.json("/argus/api/status");
    assert_eq!(status["settings"]["pack_conversation_budget"], 3000);
    assert_eq!(status["long_sessions"]["note"], Value::Null, "no long session, no note");
    let saved = r.api("/argus/api/settings", &json!({ "pack_conversation_budget": 250 }));
    assert_eq!(saved["pack_conversation_budget"], 250);
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(r.dir.path().join("data/daemon.json")).unwrap()).unwrap();
    assert_eq!(file["settings"]["pack_conversation_budget"], 250);
    r.add_repo();
    let sent = r.send_with(
        &request_body(&r.repo.join("orders_api"), "conv-budget", ABOUT_ROUTES),
        &[],
    );
    assert!(!has_context(&sent), "no room for a pack: {sent}");
    let status = r.json("/argus/api/status");
    assert_eq!(
        (
            status["packs"]["added"].as_u64(),
            status["packs"]["over_budget"].as_u64()
        ),
        (Some(0), Some(1)),
        "{}",
        status["packs"]
    );
    assert_eq!(session_row(&status, "conv-budget")["packs_over_budget"], 1);
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("pack_conversation_budget"));
}

#[test]
fn a_compaction_retires_old_packs_and_the_monitor_calls_it_the_clients_break() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    let environment = user(&format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        cwd.display()
    ));
    let body = |items: &[Value]| json!({ "model": "gpt-test", "prompt_cache_key": "conv-compact", "input": items, "stream": true });
    let call = |id: &str| {
        [
            json!({ "type": "function_call", "name": "shell", "call_id": id, "arguments": json!({ "command": ["bash", "-lc", "git status"] }).to_string() }),
            json!({ "type": "function_call_output", "call_id": id, "output": "Exit code: 0\nWall time: 0.1 seconds\nOutput:\nOn branch main\n" }),
        ]
    };
    let forwarded = |sent: &Value| sent["input"].as_array().unwrap().clone();

    // Two turns: a pack, a follow-up pack.
    let mut items = vec![environment.clone(), user(ABOUT_ROUTES)];
    let first = forwarded(&r.send_with(&body(&items), &[]));
    items.extend(call("c1"));
    items.push(user(ABOUT_AUDIT));
    let second = forwarded(&r.send_with(&body(&items), &[]));
    assert_eq!(second[..first.len()], first[..], "the cached prefix must not change");
    let audit_pack = second.last().unwrap().clone();
    assert!(has_context(&audit_pack));

    // Codex compacts in the middle of the turn (codex-rs/core/src/compact.rs):
    // the user messages it keeps, the initial context before the last of them,
    // and its summary. The first pack goes, the newest message keeps its own.
    let mut items = vec![
        user(ABOUT_ROUTES),
        environment,
        user(ABOUT_AUDIT),
        user("Another language model started to solve this problem and produced a summary of its thinking process. Here is the summary:\nhalf done."),
    ];
    let fourth = forwarded(&r.send_with(&body(&items), &[]));
    assert_eq!(fourth[..3], items[..3]);
    assert_eq!(fourth[3], audit_pack, "the newest message's pack, the same bytes");
    assert_eq!(fourth.len(), items.len() + 1);

    // Two more turns: every byte sent before is sent again.
    items.extend(call("c3"));
    items.push(user("ok, do it"));
    let fifth = forwarded(&r.send_with(&body(&items), &[]));
    assert_eq!(fifth[..fourth.len()], fourth[..], "the cached prefix must not change");
    items.push(user(ABOUT_HANDLER));
    let sixth = forwarded(&r.send_with(&body(&items), &[]));
    assert_eq!(sixth[..fifth.len()], fifth[..], "the cached prefix must not change");
    assert!(
        has_context(sixth.last().unwrap()),
        "a pack about a file not seen before"
    );

    let status = r.json("/argus/api/status");
    assert_eq!(
        (
            status["prefix"]["proxy_breaks"].as_u64(),
            status["prefix"]["client_breaks"].as_u64()
        ),
        (Some(0), Some(1)),
        "the compaction is the client's break: {}",
        status["prefix"]
    );
    let row = session_row(&status, "conv-compact");
    assert_eq!(
        (row["packs_added"].as_u64(), row["packs_retired"].as_u64()),
        (Some(3), Some(1)),
        "{row}"
    );
    assert_eq!(status["packs"]["retired"], 1);
}

#[test]
fn long_sessions_are_named_in_a_note_under_the_table() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        let record = |id: &str, mode: &str, requests: u64, mean: i64| UsageRecord {
            id: id.to_string(),
            task_id: id.to_string(),
            session_id: id.to_string(),
            task: format!("task {id}"),
            mode: mode.to_string(),
            started_at: now - 600,
            finished_at: now - 60,
            input_tokens: mean * requests as i64,
            monitor: json!({ "requests": requests }).to_string(),
            ..UsageRecord::default()
        };
        for rec in [
            record("long", "proxy", 50, 150_001),
            record("at-the-limit", "proxy", 50, 150_000),
            record("few-requests", "proxy", 49, 400_000),
            record("background", "proxy-background", 80, 300_000),
        ] {
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    let long = &status["long_sessions"];
    let named: Vec<&str> = long["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(named, ["long"], "{long}");
    assert_eq!(long["sessions"][0]["mean_input_tokens"], 150_001);
    assert_eq!(
        (long["min_requests"].as_u64(), long["min_mean_input_tokens"].as_u64()),
        (Some(50), Some(150_000))
    );
    let note = long["note"].as_str().expect("a note");
    // Argus passes the limit of its settings on; only with an API key it is set by hand.
    let (here, by_hand) = note.split_once("With an API key").expect("both ways");
    assert!(here.contains("\"Codex compacts at\" in Argus's Settings"), "{note}");
    assert!(
        by_hand.contains("model_auto_compact_token_limit in ~/.codex/config.toml"),
        "{note}"
    );
    // Every row shows its requests and the mean input per request.
    let few = session_row(&status, "few-requests");
    assert_eq!(
        (few["requests"].as_u64(), few["mean_input_tokens"].as_i64()),
        (Some(49), Some(400_000))
    );
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("long_sessions") && page.contains("mean_input_tokens"));
}

#[test]
fn codex_temporary_threads_are_background_by_their_thread_source() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    // The TUI's task title (codex-rs/tui/src/app/thread_title.rs): its own
    // prompt, no sub-agent header, the thread source in the turn metadata header.
    let prompt =
        format!("Generate a concise, single-line task title of at most 36 characters.\n\nUser prompt:\n{ABOUT_ROUTES}");
    let title = r.send_with(
        &request_body(&cwd, "tui-title", &prompt),
        &[(
            "x-codex-turn-metadata",
            r#"{"turn_id":"t1","thread_source":"thread_title"}"#,
        )],
    );
    assert!(!has_context(&title), "no pack: {title}");
    // A recap (thread source `system`), named in the body's client metadata.
    let mut recap = request_body(&cwd, "tui-recap", ABOUT_ROUTES);
    recap["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"thread_source":"system"}"# });
    let recap = r.send_with(&recap, &[]);
    assert!(!has_context(&recap), "no pack: {recap}");
    // A thread someone works in.
    let mut work = request_body(&cwd, "tui-work", ABOUT_ROUTES);
    work["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"thread_source":"user"}"# });
    assert!(has_context(&r.send_with(&work, &[])));

    let status = r.json("/argus/api/status");
    for (id, mode, label) in [
        ("tui-title", "proxy-background", Some("title")),
        ("tui-recap", "proxy-background", Some("recap")),
        ("tui-work", "proxy", None),
    ] {
        let s = session_row(&status, id);
        assert_eq!(
            (s["mode"].as_str(), s["background"].as_str()),
            (Some(mode), label),
            "{s}"
        );
    }
}

#[test]
fn past_background_threads_are_left_out_of_before_and_after() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    let day = home.join("sessions/2026/11/01");
    std::fs::create_dir_all(&day).unwrap();
    // Rollouts as Codex writes them: session_meta (codex-rs/protocol SessionMeta), then usage.
    let rollout = |id: &str, meta: Value| {
        let mut payload = json!({ "id": id });
        payload
            .as_object_mut()
            .unwrap()
            .extend(meta.as_object().unwrap().clone());
        format!(
            "{}\n{}\n",
            json!({ "type": "session_meta", "payload": payload }),
            json!({ "type": "event_msg", "payload": { "type": "token_count", "info": { "total_token_usage": { "input_tokens": 9000, "cached_input_tokens": 0, "output_tokens": 10, "reasoning_output_tokens": 1 } } } })
        )
    };
    for (n, (id, meta)) in [
        ("main-1", json!({ "source": "cli" })),
        ("spawned-1", json!({ "source": { "subagent": { "thread_spawn": { "parent_thread_id": "main-1", "depth": 1 } } }, "thread_source": "subagent" })),
        ("guard-1", json!({ "source": { "subagent": { "other": "guardian" } } })),
        ("review-1", json!({ "source": { "subagent": "review" } })),
        ("memory-1", json!({ "source": "cli", "thread_source": "memory_consolidation" })),
    ]
    .into_iter()
    .enumerate()
    {
        std::fs::write(
            day.join(format!("rollout-2026-11-01T00-00-0{n}-{id}.jsonl")),
            rollout(id, meta),
        )
        .unwrap();
    }
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let agent = plain_agent();
    let imported: Value = serde_json::from_slice(
        &agent
            .post(format!("http://{}/argus/api/import-history", s.addr))
            .header("content-type", "application/json")
            .send("{}")
            .unwrap()
            .into_body()
            .read_to_vec()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        (imported["imported"].as_u64(), imported["background"].as_u64()),
        (Some(2), Some(3)),
        "{imported}"
    );
    // The approval reviewer through the proxy is left out the same way.
    let mut body = request_body(Path::new("/somewhere/else"), "guard-2", "review this command");
    body["model"] = json!("codex-auto-review");
    send_to(&agent, s.addr, &body);
    let status = status_of(&agent, s.addr);
    let modes: Vec<(&str, u64)> = status["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["mode"].as_str().unwrap(), m["sessions"].as_u64().unwrap()))
        .collect();
    assert_eq!(modes, [("history", 2)], "{}", status["modes"]);
}

#[test]
fn compressed_rollouts_are_imported_and_a_corrupt_one_is_counted_as_unreadable() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    let day = home.join("sessions/2026/07/20");
    std::fs::create_dir_all(&day).unwrap();
    let rollout = |id: &str| {
        format!(
            "{}\n{}\n",
            json!({ "type": "session_meta", "payload": { "id": id, "source": "cli" } }),
            json!({ "type": "event_msg", "payload": { "type": "token_count", "info": { "total_token_usage": { "input_tokens": 9000, "cached_input_tokens": 0, "output_tokens": 10, "reasoning_output_tokens": 1 } } } })
        )
    };
    let packed =
        ruzstd::encoding::compress_to_vec(rollout("old-1").as_bytes(), ruzstd::encoding::CompressionLevel::Fastest);
    std::fs::write(day.join("rollout-2026-07-20T00-00-00-old-1.jsonl.zst"), packed).unwrap();
    std::fs::write(
        day.join("rollout-2026-07-20T00-00-01-old-2.jsonl.zst"),
        b"not zstd at all",
    )
    .unwrap();
    std::fs::write(day.join("rollout-2026-07-20T00-00-02-new-1.jsonl"), rollout("new-1")).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let imported: Value = serde_json::from_slice(
        &plain_agent()
            .post(format!("http://{}/argus/api/import-history", s.addr))
            .header("content-type", "application/json")
            .send("{}")
            .unwrap()
            .into_body()
            .read_to_vec()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        (imported["imported"].as_u64(), imported["unreadable"].as_u64()),
        (Some(2), Some(1)),
        "{imported}"
    );
}

#[test]
fn copied_and_edited_sessions_are_imported_with_what_they_used() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    let day = home.join("sessions/2026/12/25");
    std::fs::create_dir_all(&day).unwrap();
    // Codex's running total goes on from the other file.
    let rollout = |name: &str, meta: Value, used: i64, total: i64| {
        let text = format!(
            "{}\n{}\n",
            json!({ "type": "session_meta", "payload": meta }),
            json!({ "type": "token_usage_record", "payload": { "thread_id": meta["id"],
                "usage": { "input_tokens": used, "output_tokens": 0 },
                "thread_token_usage": { "input_tokens": total, "output_tokens": 0 } } })
        );
        std::fs::write(day.join(format!("rollout-2026-12-25T00-00-00-{name}.jsonl")), text).unwrap();
    };
    rollout("t1", json!({ "id": "t1" }), 9_000, 9_000);
    let base = json!({ "thread_id": "t1", "end_byte_offset": 10 });
    let next = |n: usize| format!("t1_01a2ab93-0000-7000-8000-{n:012}");
    rollout(&next(2), json!({ "id": "t1", "history_base": base }), 500, 4_500);
    rollout(&next(3), json!({ "id": "t1", "history_base": base }), 600, 4_600);
    // Here the first message was edited. The second file is one that somebody copied.
    for name in [next(4), next(4) + " copy"] {
        rollout(&name, json!({ "id": "t1" }), 800, 800);
    }
    rollout(
        "copy",
        json!({ "id": "copy", "forked_from_id": "t1", "history_base": base }),
        70,
        9_070,
    );
    // One that was put away counts too.
    std::fs::create_dir_all(home.join("archived_sessions")).unwrap();
    let copy = "rollout-2026-12-25T00-00-00-copy.jsonl";
    let archived = home.join("archived_sessions").join(copy);
    std::fs::rename(day.join(copy), &archived).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let agent = plain_agent();
    let import = || -> Value {
        let url = format!("http://{}/argus/api/import-history", s.addr);
        let answer = agent.post(url).header("content-type", "application/json").send("{}");
        serde_json::from_slice(&answer.unwrap().into_body().read_to_vec().unwrap()).unwrap()
    };
    assert_eq!(import()["imported"], 2);
    let status = status_of(&agent, s.addr);
    let past = &status["modes"][0];
    assert_eq!((&past["mode"], &past["sessions"]), (&json!("history"), &json!(2)));
    assert_eq!(past["input_tokens"], 9_000 + 500 + 600 + 800 + 70);
    let again = import();
    assert_eq!((&again["imported"], &again["skipped"]), (&json!(0), &json!(2)));
    // One that went on since then, or that an older Argus counted wrong, is counted again.
    std::fs::remove_file(&archived).unwrap();
    rollout(
        "copy",
        json!({ "id": "copy", "forked_from_id": "t1", "history_base": base }),
        90,
        9_090,
    );
    let again = import();
    assert_eq!((&again["imported"], &again["skipped"]), (&json!(1), &json!(1)));
    let past = &status_of(&agent, s.addr)["modes"][0];
    assert_eq!((&past["mode"], &past["sessions"]), (&json!("history"), &json!(2)));
    assert_eq!(past["input_tokens"], 9_000 + 500 + 600 + 800 + 90);
    // Also as one that used nothing itself.
    let meta = json!({ "id": "copy", "forked_from_id": "t1", "history_base": base });
    let nothing = json!({ "type": "session_meta", "payload": meta }).to_string() + "\n";
    std::fs::write(day.join(copy), nothing).unwrap();
    let again = import();
    assert_eq!((&again["imported"], &again["skipped"]), (&json!(1), &json!(1)));
    let past = &status_of(&agent, s.addr)["modes"][0];
    assert_eq!(past["input_tokens"], 9_000 + 500 + 600 + 800);
    assert_eq!(import()["imported"], 0);
}

#[test]
fn held_out_sessions_are_not_counted_in_the_pack_totals() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    let mut body = request_body(&cwd, "held-out", ABOUT_ROUTES);
    assert!(!has_context(&r.send_with(&body, &[])));
    body["input"]
        .as_array_mut()
        .unwrap()
        .push(user("create_order must also validate the payload size"));
    assert!(!has_context(&r.send_with(&body, &[])));
    let status = r.json("/argus/api/status");
    let packs = &status["packs"];
    assert_eq!(
        (
            packs["added"].as_u64(),
            packs["known"].as_u64(),
            packs["over_budget"].as_u64(),
            packs["holdout_would_add"].as_u64()
        ),
        (Some(0), Some(0), Some(0), Some(1)),
        "{packs}"
    );
    assert_eq!(session_row(&status, "held-out")["mode"], "proxy-holdout");
}

#[test]
fn a_background_session_from_before_its_label_leaves_the_holdout_arm() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    let agent = plain_agent();
    let mut body = request_body(Path::new("/somewhere/else"), "old-guard", "review this command");
    let _slot = Slot::take();
    // Served by a daemon that did not tell background requests apart: a
    // held-out session without a label and without a pack.
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let settings = json!({ "holdout_share": 1.0 }).to_string();
        let response = agent
            .post(format!("http://{}/argus/api/settings", first.addr))
            .header("content-type", "application/json")
            .send(settings)
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        send_to(&agent, first.addr, &body);
        let status = status_of(&agent, first.addr);
        assert_eq!(session_row(&status, "old-guard")["mode"], "proxy-holdout");
    }
    // After the restart its next request is the reviewer's.
    let second = Serving::start(Daemon::open(cfg).unwrap());
    body["input"].as_array_mut().unwrap().push(user("and this one"));
    body["model"] = json!("codex-auto-review");
    send_to(&agent, second.addr, &body);
    let status = status_of(&agent, second.addr);
    let row = session_row(&status, "old-guard");
    assert_eq!(
        (row["mode"].as_str(), row["background"].as_str()),
        (Some("proxy-background"), Some("guardian")),
        "{row}"
    );
    assert_eq!(status["holdout"]["holdout"]["sessions"], 0, "{}", status["holdout"]);
}

#[test]
fn the_long_session_note_counts_requests_as_the_table_does() {
    // The provider fails the request: no usage, so the stored record keeps 49 requests.
    let failing = provider_with(Box::new(|_, _, _| {
        (500, r#"{"error":{"type":"server_error","message":"boom"}}"#.to_string())
    }));
    let r = start_with(failing, |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        store
            .put_usage(&UsageRecord {
                id: argus_core::stable_id(&["session", "long-thread"]),
                task_id: "long-thread".to_string(),
                session_id: "long-thread".to_string(),
                task: "a long task".to_string(),
                mode: "proxy".to_string(),
                started_at: now - 600,
                finished_at: now - 60,
                input_tokens: 50 * 200_000,
                monitor: json!({ "requests": 49 }).to_string(),
                ..UsageRecord::default()
            })
            .unwrap();
    });
    let body = request_body(Path::new("/somewhere/else"), "long-thread", "run the tests");
    let (status, _, _) = r.post(
        "/v1/responses",
        &serde_json::to_vec(&body).unwrap(),
        &[("authorization", "Bearer k"), ("thread-id", "long-thread")],
    );
    assert_eq!(status, 500);
    let status = r.json("/argus/api/status");
    let row = session_row(&status, "long-thread");
    assert_eq!(
        (row["requests"].as_u64(), row["mean_input_tokens"].as_i64()),
        (Some(50), Some(200_000))
    );
    let named: Vec<(&str, u64)> = status["long_sessions"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["requests"].as_u64().unwrap()))
        .collect();
    assert_eq!(named, [("long-thread", 50)], "{}", status["long_sessions"]);
    let note = status["long_sessions"]["note"].as_str().unwrap();
    assert!(!note.contains('`'), "the page shows the note as text: {note}");
}

#[test]
fn the_long_session_note_names_an_old_long_session_below_sixty_newer_background_sessions() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        store
            .put_usage(&UsageRecord {
                id: argus_core::stable_id(&["session", "old-long"]),
                task_id: "old-long".to_string(),
                session_id: "old-long".to_string(),
                task: "a long task".to_string(),
                mode: "proxy".to_string(),
                started_at: now - 200_000,
                finished_at: now - 129_600,
                input_tokens: 60 * 200_000,
                monitor: json!({ "requests": 60 }).to_string(),
                ..UsageRecord::default()
            })
            .unwrap();
        for n in 0..60 {
            store
                .put_usage(&UsageRecord {
                    id: argus_core::stable_id(&["session", &format!("review-{n}")]),
                    task_id: format!("review-{n}"),
                    session_id: format!("review-{n}"),
                    task: "review an action".to_string(),
                    model: "codex-auto-review".to_string(),
                    mode: "proxy-background".to_string(),
                    started_at: now - 3_000 + n,
                    finished_at: now - 2_900 + n,
                    input_tokens: 30_000,
                    monitor: json!({ "requests": 1, "background": "guardian" }).to_string(),
                    ..UsageRecord::default()
                })
                .unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    let named: Vec<&str> = status["long_sessions"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(named, ["old-long"], "{}", status["long_sessions"]);
    let row = session_row(&status, "old-long");
    assert_eq!(row["requests"].as_u64(), Some(60));
    let rows = status["sessions"].as_array().unwrap();
    let background = rows.iter().filter(|s| s["mode"] == "proxy-background").count();
    assert_eq!(background, 10, "background sessions have a window of their own");
    assert!(status["prefix"]["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == "old-long"));
}

#[test]
fn the_cards_say_what_they_count_since_when_and_a_restart_keeps_the_stored_ones() {
    let before = argus_retrieve::unix_now();
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        store
            .put_usage(&UsageRecord {
                id: argus_core::stable_id(&["session", "earlier"]),
                task_id: "earlier".to_string(),
                session_id: "earlier".to_string(),
                task: "an earlier task".to_string(),
                mode: "proxy".to_string(),
                started_at: now - 600,
                finished_at: now - 60,
                input_tokens: 400_000,
                removed_tokens_sent: 120_000,
                added_tokens_sent: 3_000,
                monitor: json!({ "requests": 10 }).to_string(),
                ..UsageRecord::default()
            })
            .unwrap();
    });
    let status = r.json("/argus/api/status");
    // The live counts start at zero with the daemon; the stored ones stay.
    assert_eq!(status["saved"]["tokens_before"], 0);
    assert_eq!(status["annuity"]["removed_tokens_sent"], 120_000);
    assert_eq!(status["annuity"]["added_tokens_sent"], 3_000);
    let since = status["saved"]["since"]
        .as_i64()
        .expect("since when the live counts run");
    assert!(since >= before && since <= argus_retrieve::unix_now(), "{since}");
    // The page says so on both cards, and shows the stored totals.
    let page = String::from_utf8(r.get("/").1).unwrap();
    for card in ["'Removed from tool output'", "'Graph context added'"] {
        let line = page.lines().find(|l| l.contains(card)).expect(card);
        assert!(line.contains("since the daemon started"), "{line}");
    }
    assert!(page.contains("'Kept out of requests'") && page.contains("'Packs sent'"));
}

#[test]
fn the_request_for_a_compactions_summary_gets_no_new_pack_and_is_counted_apart() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    let mut body = request_body(&cwd, "conv-summary", ABOUT_ROUTES);
    let first = r.send_with(&body, &[]);
    assert!(has_context(&first));
    // Codex asks for the summary in the conversation itself
    // (codex-rs/core/src/compact.rs): the history and its prompt, with the
    // turn metadata's request kind, and no sub-agent header.
    body["input"].as_array_mut().unwrap().push(user(ABOUT_AUDIT));
    body["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    let summary = r.send_with(&body, &[]);
    let sent = summary["input"].as_array().unwrap();
    let before = first["input"].as_array().unwrap();
    assert_eq!(sent[..before.len()], before[..], "the cached prefix must not change");
    assert_eq!(sent.len(), before.len() + 1, "no new pack: {summary}");

    let status = r.json("/argus/api/status");
    let row = session_row(&status, "conv-summary");
    assert_eq!(
        (row["mode"].as_str(), row["background"].as_str()),
        (Some("proxy"), None)
    );
    let compaction: Vec<(Option<u64>, u64)> = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["label"] == "compaction")
        .map(|b| (b["sessions"].as_u64(), b["requests"].as_u64().unwrap()))
        .collect();
    assert_eq!(compaction, [(None, 1)], "{}", status["background"]);
}

// ---- router: lowering the reasoning effort --------------------------------------

/// A conversation's genuine first request: Codex's environment context and
/// one typed message, nothing of an earlier turn.
fn first_request(cwd: &Path, conversation: &str, typed: &str) -> Value {
    json!({
        "model": "gpt-test",
        "prompt_cache_key": conversation,
        "instructions": "You are a coding agent.",
        "input": [
            user(&format!("<environment_context>\n  <cwd>{}</cwd>\n</environment_context>", cwd.display())),
            user(typed),
        ],
        "stream": true,
    })
}

/// A function nothing calls: a change to it stays in one file.
fn add_one_file_function(repo: &Path) {
    std::fs::write(
        repo.join("orders_api/strings.py"),
        "def shout_text(text):\n    \"\"\"Upper-case a line of text.\"\"\"\n    return text.upper()\n",
    )
    .unwrap();
}

const ONE_FILE: &str = "shout_text should trim whitespace";

fn with_effort(mut body: Value, effort: &str) -> Value {
    body["reasoning"] = json!({ "effort": effort, "summary": "auto" });
    body
}

fn effort_sent(r: &Running) -> String {
    let sent: Value = serde_json::from_slice(&r.last().3).unwrap();
    sent["reasoning"]["effort"].as_str().unwrap_or("").to_string()
}

#[test]
fn the_router_lowers_the_effort_only_when_asked_and_never_raises_it() {
    let r = start();
    // A function nothing calls: a change to it stays in one file.
    std::fs::write(
        r.repo.join("orders_api/strings.py"),
        "def shout_text(text):\n    \"\"\"Upper-case a line of text.\"\"\"\n    return text.upper()\n",
    )
    .unwrap();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    let one_file = "shout_text should trim whitespace";
    // Names its function: what a search would find is not the same with and
    // without the full-text extension of the person who runs the tests.
    let one_service = "find_order should return None for a missing row";

    // Off by default: the recommendation is logged, the effort kept.
    assert_eq!(r.json("/argus/api/status")["settings"]["router_apply"], "off");
    r.send(&with_effort(first_request(&cwd, "conv-r0", one_file), "high"));
    assert_eq!(effort_sent(&r), "high");
    let row = session_row(&r.json("/argus/api/status"), "conv-r0");
    assert_eq!(
        (row["recommended_level"].as_str(), row["applied_level"].as_str()),
        (Some("low"), Some("")),
        "{row}"
    );

    // low-only: a one-file task is sent at low effort, on every request.
    assert_eq!(
        r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }))["router_apply"],
        "low-only"
    );
    let mut first = with_effort(first_request(&cwd, "conv-r1", one_file), "high");
    r.send(&first);
    assert_eq!(effort_sent(&r), "low");
    let row = session_row(&r.json("/argus/api/status"), "conv-r1");
    assert_eq!(row["applied_level"], "low", "{row}");
    // A task in one service with several files keeps its effort.
    r.send(&with_effort(first_request(&cwd, "conv-r2", one_service), "high"));
    assert_eq!(effort_sent(&r), "high");

    // low-and-medium: the one-service task is sent at medium.
    r.api("/argus/api/settings", &json!({ "router_apply": "low-and-medium" }));
    r.send(&with_effort(first_request(&cwd, "conv-r3", one_service), "high"));
    assert_eq!(effort_sent(&r), "medium");
    // Never raised: a client already at low stays at low, and nothing is applied.
    r.send(&with_effort(first_request(&cwd, "conv-r4", one_service), "low"));
    assert_eq!(effort_sent(&r), "low");
    let row = session_row(&r.json("/argus/api/status"), "conv-r4");
    assert_eq!(row["applied_level"], "", "{row}");
    // A request that names no effort is left alone.
    r.send(&first_request(&cwd, "conv-r5", one_file));
    let sent: Value = serde_json::from_slice(&r.last().3).unwrap();
    assert!(sent.get("reasoning").is_none(), "{sent}");

    // Switched off later: a conversation keeps the effort it started with,
    // and a new one keeps the client's.
    r.api("/argus/api/settings", &json!({ "router_apply": "off" }));
    first["input"].as_array_mut().unwrap().push(user("ok, do it"));
    r.send(&first);
    assert_eq!(effort_sent(&r), "low", "the same effort for the whole conversation");
    r.send(&with_effort(first_request(&cwd, "conv-r6", one_file), "high"));
    assert_eq!(effort_sent(&r), "high");

    // Held out: the client's bytes, whatever the setting.
    r.api(
        "/argus/api/settings",
        &json!({ "router_apply": "low-only", "holdout_share": 1.0 }),
    );
    let held = with_effort(first_request(&cwd, "conv-r7", one_file), "high");
    let raw = serde_json::to_vec(&held).unwrap();
    r.post("/v1/responses", &raw, &[("authorization", "Bearer k")]);
    assert_eq!(r.last().3, raw, "byte-identical");

    // An unknown value is refused and changes nothing.
    let (status, _, _) = r.post(
        "/argus/api/settings",
        br#"{"router_apply":"always"}"#,
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 400);
    assert_eq!(r.json("/argus/api/status")["settings"]["router_apply"], "low-only");
}

/// About the function of [`add_one_file_function`].
const ABOUT_ONE_FILE: &str = "shout_text should trim whitespace";
/// The rules every question on an issue of the board carries.
const BOARD_RULES: &str = "Discuss this issue with the developer. Read the code you need and answer with facts \
    from it, naming files and functions. This run is read-only: change nothing.";

#[test]
fn a_run_of_the_issue_board_keeps_the_effort_the_user_chose() {
    let r = start();
    add_one_file_function(&r.repo);
    r.add_repo();
    r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }));
    let cwd = r.repo.join("orders_api");
    let asked = format!("{ABOUT_ONE_FILE}\n\n{BOARD_RULES}");
    assert!(argus_board::is_board_prompt(&asked));
    r.send(&with_effort(first_request(&cwd, "conv-typed", ABOUT_ONE_FILE), "high"));
    assert_eq!(effort_sent(&r), "low");
    r.send(&with_effort(first_request(&cwd, "conv-board", &asked), "high"));
    assert_eq!(effort_sent(&r), "high");
    let row = session_row(&r.json("/argus/api/status"), "conv-board");
    assert_eq!(
        (row["recommended_level"].as_str(), row["applied_level"].as_str()),
        (Some("low"), Some("")),
        "{row}"
    );
    // Also behind a brief longer than what the router reads.
    let long = format!("Issue #1: x\n\n{}\n\n{BOARD_RULES}", "brief ".repeat(5_000));
    assert!(inspect(&first_request(&cwd, "c", &long)).board_run);
    assert!(!inspect(&first_request(&cwd, "c", ABOUT_ONE_FILE)).board_run);

    // It has its brief in either arm, so it is in none.
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    r.send(&first_request(&cwd, "conv-typed-2", ABOUT_ONE_FILE));
    r.send(&first_request(&cwd, "conv-board-2", &asked));
    let status = r.json("/argus/api/status");
    let mode = |id: &str| session_row(&status, id)["mode"].as_str().unwrap().to_string();
    assert_eq!(
        (mode("conv-typed-2").as_str(), mode("conv-board-2").as_str()),
        ("proxy-holdout", "proxy")
    );
    let h = &status["holdout"];
    assert_eq!(
        (h["proxy"]["sessions"].as_u64(), h["holdout"]["sessions"].as_u64()),
        (Some(0), Some(1)),
        "{h}"
    );
}

#[test]
fn an_applied_effort_holds_after_a_restart() {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    std::fs::write(
        repo.join("orders_api/strings.py"),
        "def shout_text(text):\n    \"\"\"Upper-case a line of text.\"\"\"\n    return text.upper()\n",
    )
    .unwrap();
    let repo = repo.canonicalize().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let cfg = config(dir.path(), &repo, port);
    let agent = plain_agent();
    let mut body = with_effort(
        first_request(&repo.join("orders_api"), "conv-ra", "shout_text should trim whitespace"),
        "high",
    );
    let effort_of_last = || -> String {
        let last = received.lock().unwrap().last().cloned().unwrap();
        let sent: Value = serde_json::from_slice(&last.3).unwrap();
        sent["reasoning"]["effort"].as_str().unwrap_or("").to_string()
    };

    let _slot = Slot::take();
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let post = |path: &str, v: &Value| {
            let response = agent
                .post(format!("http://{}{path}", first.addr))
                .header("content-type", "application/json")
                .send(v.to_string())
                .unwrap();
            assert_eq!(response.status().as_u16(), 200);
        };
        post("/argus/api/repos", &json!({ "path": repo.to_string_lossy() }));
        post("/argus/api/settings", &json!({ "router_apply": "low-only" }));
        let deadline = Instant::now() + Duration::from_secs(60);
        while status_of(&agent, first.addr)["repos"][0]["state"] != "ready" {
            assert!(Instant::now() < deadline, "repository not ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        send_to(&agent, first.addr, &body);
        assert_eq!(effort_of_last(), "low");
    }
    // A new daemon: the conversation keeps its effort even with the setting
    // switched off in between, before its graph is ready again.
    let mut state: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("data/daemon.json")).unwrap()).unwrap();
    state["settings"]["router_apply"] = json!("off");
    std::fs::write(dir.path().join("data/daemon.json"), state.to_string()).unwrap();
    let second = Serving::start(Daemon::open(cfg).unwrap());
    body["input"].as_array_mut().unwrap().push(user("ok, do it"));
    send_to(&agent, second.addr, &body);
    assert_eq!(effort_of_last(), "low", "the same effort for the whole conversation");
}

#[test]
fn a_conversation_argus_first_sees_midway_keeps_its_effort() {
    let r = start();
    add_one_file_function(&r.repo);
    r.add_repo();
    r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }));
    let cwd = r.repo.join("orders_api");

    // A thread Argus has no record of, already under way (resumed, forked, or
    // started before Argus was connected): its earlier requests went out at high.
    let mut midway = with_effort(first_request(&cwd, "conv-midway", ONE_FILE), "high");
    let items = midway["input"].as_array_mut().unwrap();
    items.push(
        json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Looking." }] }),
    );
    items.push(json!({ "type": "function_call", "name": "shell", "call_id": "c1", "arguments": json!({ "command": ["bash", "-lc", "git status"] }).to_string() }));
    items.push(json!({ "type": "function_call_output", "call_id": "c1", "output": "On branch main\n" }));
    r.send(&midway);
    assert_eq!(effort_sent(&r), "high");
    midway["input"].as_array_mut().unwrap().push(user("ok, do it"));
    r.send(&midway);
    assert_eq!(effort_sent(&r), "high", "the same effort for the whole conversation");
    let row = session_row(&r.json("/argus/api/status"), "conv-midway");
    assert_eq!(
        (row["recommended_level"].as_str(), row["applied_level"].as_str()),
        (Some("low"), Some("")),
        "{row}"
    );

    // The first request Argus sees asks for a compaction's summary.
    let mut summary_first = with_effort(first_request(&cwd, "conv-summary-first", ONE_FILE), "high");
    summary_first["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    r.send(&summary_first);
    assert_eq!(effort_sent(&r), "high");
    summary_first.as_object_mut().unwrap().remove("client_metadata");
    summary_first["input"].as_array_mut().unwrap().push(user("go on"));
    r.send(&summary_first);
    assert_eq!(effort_sent(&r), "high");
    let row = session_row(&r.json("/argus/api/status"), "conv-summary-first");
    assert_eq!(row["applied_level"], "", "{row}");
}

#[test]
fn a_refused_lowered_effort_on_a_later_request_falls_back_to_the_clients_effort() {
    // Another model that takes no low effort.
    let refusing = provider_with(Box::new(|_, body, _| {
        let sent: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        if sent["model"] == "gpt-other" && sent["reasoning"]["effort"] == "low" {
            let error = r#"{"error":{"message":"Unsupported value: 'low'.","type":"invalid_request_error","code":"unsupported_value"}}"#;
            (400, error.to_string())
        } else {
            (200, STREAM.to_string())
        }
    }));
    let r = start_with(refusing, |_| {});
    add_one_file_function(&r.repo);
    r.add_repo();
    r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }));
    let mut body = with_effort(
        first_request(&r.repo.join("orders_api"), "conv-refused", ONE_FILE),
        "high",
    );
    r.send(&body);
    assert_eq!(effort_sent(&r), "low");

    // The thread moves to the other model.
    body["model"] = json!("gpt-other");
    body["input"].as_array_mut().unwrap().push(user("go on"));
    let (status, _) = r.send(&body);
    assert_eq!(status, 200, "sent again at the client's effort");
    assert_eq!(r.sent().len(), 3, "the first request, the refused one and its retry");
    assert_eq!(effort_sent(&r), "high");
    body["input"].as_array_mut().unwrap().push(user("and the rest"));
    let (status, _) = r.send(&body);
    assert_eq!(status, 200);
    assert_eq!(effort_sent(&r), "high", "the client's effort from now on");
    assert_eq!(r.sent().len(), 4);
    let row = session_row(&r.json("/argus/api/status"), "conv-refused");
    assert_eq!(
        (row["applied_level"].as_str(), row["raw_retries"].as_u64()),
        (Some(""), Some(1)),
        "{row}"
    );
}

#[test]
fn the_router_reads_the_whole_first_message() {
    let r = start();
    add_one_file_function(&r.repo);
    r.add_repo();
    r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }));
    // The first 200 characters are about the one-file function; the rest
    // names code in another service.
    let filler = "Please keep the wording as it is and the tone as it was before. ".repeat(4);
    let task = format!("{ONE_FILE}. {filler}Then also change sendEmail in the notifier to match.");
    assert!(task.find("sendEmail").unwrap() > 200);
    r.send(&with_effort(
        first_request(&r.repo.join("orders_api"), "conv-whole", &task),
        "high",
    ));
    assert_eq!(effort_sent(&r), "high");
    let row = session_row(&r.json("/argus/api/status"), "conv-whole");
    assert_ne!(row["recommended_level"], "low", "{row}");
    assert_eq!(row["applied_level"], "", "{row}");
}

#[test]
fn the_compaction_request_of_an_applied_conversation_keeps_its_effort() {
    let r = start();
    add_one_file_function(&r.repo);
    r.add_repo();
    r.api("/argus/api/settings", &json!({ "router_apply": "low-only" }));
    let mut body = with_effort(
        first_request(&r.repo.join("orders_api"), "conv-applied", ONE_FILE),
        "high",
    );
    r.send(&body);
    assert_eq!(effort_sent(&r), "low");
    let before: Value = serde_json::from_slice(&r.last().3).unwrap();
    // Codex asks for the summary within the conversation, with the turn's settings.
    body["input"].as_array_mut().unwrap().push(user("ok, do it"));
    body["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    r.send(&body);
    assert_eq!(effort_sent(&r), "low", "the conversation's effort");
    let summary: Value = serde_json::from_slice(&r.last().3).unwrap();
    let (old, new) = (
        before["input"].as_array().unwrap(),
        summary["input"].as_array().unwrap(),
    );
    assert_eq!(new[..old.len()], old[..], "the cached prefix must not change");
}

#[test]
fn an_applied_effort_holds_after_a_restart_before_any_usage() {
    // The first answer is cut before its usage (the user interrupted it).
    let cut = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}\n\n";
    let (port, received) = provider_with(Box::new(move |_, _, n| {
        (200, if n == 0 { cut.to_string() } else { STREAM.to_string() })
    }));
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    add_one_file_function(&repo);
    let repo = repo.canonicalize().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let cfg = config(dir.path(), &repo, port);
    let agent = plain_agent();
    let mut body = with_effort(first_request(&repo.join("orders_api"), "conv-cut", ONE_FILE), "high");
    let effort_of_last = || -> String {
        let last = received.lock().unwrap().last().cloned().unwrap();
        let sent: Value = serde_json::from_slice(&last.3).unwrap();
        sent["reasoning"]["effort"].as_str().unwrap_or("").to_string()
    };
    let _slot = Slot::take();
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let post = |path: &str, v: &Value| {
            let response = agent
                .post(format!("http://{}{path}", first.addr))
                .header("content-type", "application/json")
                .send(v.to_string())
                .unwrap();
            assert_eq!(response.status().as_u16(), 200);
        };
        post("/argus/api/repos", &json!({ "path": repo.to_string_lossy() }));
        post("/argus/api/settings", &json!({ "router_apply": "low-only" }));
        let deadline = Instant::now() + Duration::from_secs(60);
        while status_of(&agent, first.addr)["repos"][0]["state"] != "ready" {
            assert!(Instant::now() < deadline, "repository not ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        send_to(&agent, first.addr, &body);
        assert_eq!(effort_of_last(), "low");
    }
    let mut state: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("data/daemon.json")).unwrap()).unwrap();
    state["settings"]["router_apply"] = json!("off");
    std::fs::write(dir.path().join("data/daemon.json"), state.to_string()).unwrap();
    let second = Serving::start(Daemon::open(cfg).unwrap());
    body["input"].as_array_mut().unwrap().push(user("ok, do it"));
    send_to(&agent, second.addr, &body);
    assert_eq!(effort_of_last(), "low", "the same effort for the whole conversation");
}

// ---- stored records of older versions, and what the page counts ------------------

/// A stored proxy record of the conversation `key`.
fn stored(key: &str, mode: &str, task: &str, monitor: Value) -> UsageRecord {
    let now = argus_retrieve::unix_now();
    UsageRecord {
        id: argus_core::stable_id(&["session", key]),
        task_id: key.to_string(),
        session_id: key.to_string(),
        task: task.to_string(),
        model: "gpt-test".to_string(),
        mode: mode.to_string(),
        started_at: now - 3600,
        finished_at: now - 600,
        input_tokens: 60 * 200_000,
        monitor: if monitor.is_null() {
            String::new()
        } else {
            monitor.to_string()
        },
        ..UsageRecord::default()
    }
}

/// What a usage record keeps of a typed message: trimmed, 200 characters.
fn kept(text: &str) -> String {
    text.trim().chars().take(200).collect()
}

#[test]
fn stored_sessions_of_codexs_own_prompts_are_background_without_a_new_request() {
    let long = json!({ "requests": 60, "randomized": true });
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let transcript = format!("{}\n\n{}", argus_usage::GUARDIAN_PROMPT, "the transcript ".repeat(30));
        let mut guardian = stored("old-guardian", "proxy", &kept(&transcript), long.clone());
        guardian.model = "codex-auto-review".to_string();
        guardian.added_tokens_sent = 400_000;
        let title = stored(
            "old-title",
            "proxy",
            &kept(&title_prompt("rename the settings page")),
            long.clone(),
        );
        let memory = stored(
            "old-memory",
            "proxy-holdout",
            &kept(&format!("{}\n\nSummaries follow.", argus_usage::MEMORY_PROMPT)),
            long.clone(),
        );
        let mut reviewer = stored("old-reviewer", "proxy", "is this command safe", long.clone());
        reviewer.model = "codex-auto-review".to_string();
        // A session someone worked in whose last request went to the reviewer
        // under a version that counted it.
        let mut worked = stored(
            "worked",
            "proxy",
            "fix the login form",
            json!({ "requests": 60, "randomized": true, "background_requests": { "guardian": 1 } }),
        );
        worked.model = "codex-auto-review".to_string();
        let work = stored("work", "proxy", "fix the order form", long.clone());
        for rec in [guardian, title, memory, reviewer, worked, work] {
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    for (id, label) in [
        ("old-guardian", "guardian"),
        ("old-title", "title"),
        ("old-memory", "memory_consolidation"),
        ("old-reviewer", "guardian"),
    ] {
        let row = session_row(&status, id);
        assert_eq!(
            (row["mode"].as_str(), row["background"].as_str()),
            (Some("proxy-background"), Some(label)),
            "{row}"
        );
    }
    for id in ["worked", "work"] {
        assert_eq!(session_row(&status, id)["mode"], "proxy", "{id}");
    }
    let proxy = status["modes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["mode"] == "proxy")
        .cloned();
    assert_eq!(
        proxy.map(|m| m["sessions"].clone()),
        Some(json!(2)),
        "{}",
        status["modes"]
    );
    assert_eq!(status["holdout"]["proxy"]["sessions"], 2);
    assert_eq!(status["holdout"]["holdout"]["sessions"], 0);
    let by_label: Vec<(&str, u64, u64)> = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["label"].as_str().unwrap(),
                b["sessions"].as_u64().unwrap(),
                b["requests"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        by_label,
        [("guardian", 2, 121), ("memory_consolidation", 1, 60), ("title", 1, 60)],
        "{}",
        status["background"]
    );
    let named: Vec<&str> = status["long_sessions"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(named.len(), 2, "{named:?}");
    assert!(named.contains(&"worked") && named.contains(&"work"), "{named:?}");
    assert_eq!(status["packs"]["tokens_sent_background"], 400_000);

    // Nothing was written: the stored records keep their mode.
    let Running { serving, dir, .. } = r;
    drop(serving);
    let store = Store::open(&dir.path().join("data/usage.lbug")).unwrap();
    let old = store
        .get_usage(&argus_core::stable_id(&["session", "old-guardian"]))
        .unwrap()
        .unwrap();
    assert_eq!(old.mode, "proxy");
}

#[test]
fn a_restored_session_of_the_reviewers_prompt_with_packs_becomes_background_and_keeps_its_bytes() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    let repo = repo.canonicalize().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let cfg = config(dir.path(), &repo, port);
    let agent = plain_agent();
    let cwd = repo.join("orders_api");
    let mut body = request_body(&cwd, "old-review", ABOUT_ROUTES);
    let _slot = Slot::take();
    // A version that did not tell the reviewer's requests apart gave its
    // conversation a pack.
    let first = {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let response = agent
            .post(format!("http://{}/argus/api/repos", first.addr))
            .header("content-type", "application/json")
            .send(json!({ "path": repo.to_string_lossy() }).to_string())
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let deadline = Instant::now() + Duration::from_secs(60);
        while status_of(&agent, first.addr)["repos"][0]["state"] != "ready" {
            assert!(Instant::now() < deadline, "repository not ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        let (url, _) = (format!("http://{}/v1/responses", first.addr), ());
        let sent = agent
            .post(url)
            .header("authorization", "Bearer k")
            .send(serde_json::to_vec(&body).unwrap())
            .unwrap();
        assert_eq!(sent.status().as_u16(), 200);
        sent.into_body().read_to_vec().unwrap();
        let status = status_of(&agent, first.addr);
        assert_eq!(session_row(&status, "old-review")["packs_added"], 1);
        status
    };
    let forwarded: Value = {
        let r = _received.lock().unwrap();
        serde_json::from_slice(&r.last().unwrap().3).unwrap()
    };
    assert!(has_context(&forwarded["input"][2]), "{forwarded}");
    drop(first);
    // As that version stored it: the reviewer's prompt was its first message.
    {
        let store = Store::open(&dir.path().join("data/usage.lbug")).unwrap();
        let id = argus_core::stable_id(&["session", "old-review"]);
        let mut rec = store.get_usage(&id).unwrap().unwrap();
        rec.task = kept(&format!("{}\n\nThe transcript.", argus_usage::GUARDIAN_PROMPT));
        store.put_usage(&rec).unwrap();
    }
    let second = Serving::start(Daemon::open(cfg).unwrap());
    let deadline = Instant::now() + Duration::from_secs(60);
    while status_of(&agent, second.addr)["repos"][0]["state"] != "ready" {
        assert!(Instant::now() < deadline, "repository not ready");
        std::thread::sleep(Duration::from_millis(100));
    }
    let last_sent = || -> Value {
        let r = _received.lock().unwrap();
        serde_json::from_slice(&r.last().unwrap().3).unwrap()
    };
    // A message an ordinary conversation gets a follow-up pack for.
    let mut control = request_body(&cwd, "control", ABOUT_ROUTES);
    send_to(&agent, second.addr, &control);
    control["input"].as_array_mut().unwrap().push(user(ABOUT_MAILER));
    send_to(&agent, second.addr, &control);
    let control = last_sent();
    assert!(
        has_context(control["input"].as_array().unwrap().last().unwrap()),
        "an ordinary conversation gets a pack: {control}"
    );
    body["input"].as_array_mut().unwrap().push(user(ABOUT_MAILER));
    send_to(&agent, second.addr, &body);
    let sent = last_sent();
    let (old, new) = (
        forwarded["input"].as_array().unwrap(),
        sent["input"].as_array().unwrap(),
    );
    assert_eq!(new[..old.len()], old[..], "the cached prefix must not change");
    assert_eq!(new.len(), old.len() + 1, "no new pack: {sent}");
    let row = session_row(&status_of(&agent, second.addr), "old-review");
    assert_eq!(
        (row["mode"].as_str(), row["background"].as_str()),
        (Some("proxy-background"), Some("guardian")),
        "{row}"
    );
    // Stored so by its request: the page alone never writes.
    drop(second);
    let store = Store::open(&dir.path().join("data/usage.lbug")).unwrap();
    let rec = store
        .get_usage(&argus_core::stable_id(&["session", "old-review"]))
        .unwrap()
        .unwrap();
    let monitor: Value = serde_json::from_str(&rec.monitor).unwrap();
    assert_eq!(
        (rec.mode.as_str(), monitor["background"].as_str()),
        ("proxy-background", Some("guardian")),
        "{monitor}"
    );
}

/// A pack sent before a restart by a version whose ledger kept no pack text,
/// and the conversation's next request sent at once after the restart, while
/// the folder is indexed again. With `task`, the stored session's first typed
/// message as that version kept it. Returns (the prefix sent before the
/// restart, what was sent after it, the status after it).
fn the_next_request_while_the_folder_is_indexed_again(task: Option<&str>) -> (Vec<Value>, Vec<Value>, Value) {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    // Enough files that indexing again takes a while.
    let generated = repo.join("generated");
    std::fs::create_dir_all(&generated).unwrap();
    for i in 0..1500 {
        std::fs::write(
            generated.join(format!("helper_{i}.py")),
            format!("def helper_{i}(value):\n    return value + {i}\n"),
        )
        .unwrap();
    }
    let repo = repo.canonicalize().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let cfg = config(dir.path(), &repo, port);
    let agent = plain_agent();
    let cwd = repo.join("orders_api");
    let mut body = request_body(&cwd, "conv-restart", ABOUT_ROUTES);
    let _slot = Slot::take();
    let last_sent = || -> Vec<Value> {
        let r = received.lock().unwrap();
        let sent: Value = serde_json::from_slice(&r.last().unwrap().3).unwrap();
        sent["input"].as_array().unwrap().clone()
    };
    {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        let response = agent
            .post(format!("http://{}/argus/api/repos", first.addr))
            .header("content-type", "application/json")
            .send(json!({ "path": repo.to_string_lossy() }).to_string())
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let deadline = Instant::now() + Duration::from_secs(120);
        while status_of(&agent, first.addr)["repos"][0]["state"] != "ready" {
            assert!(Instant::now() < deadline, "repository not ready");
            std::thread::sleep(Duration::from_millis(100));
        }
        send_to(&agent, first.addr, &body);
    }
    let before = last_sent();
    assert!(has_context(&before[2]), "a pack: {before:?}");
    // As an older version stored it: no pack text.
    {
        let store = Store::open(&dir.path().join("data/usage.lbug")).unwrap();
        let id = argus_core::stable_id(&["session", "conv-restart"]);
        let mut rec = store.get_usage(&id).unwrap().unwrap();
        let mut monitor: Value = serde_json::from_str(&rec.monitor).unwrap();
        monitor["ledger"].as_object_mut().unwrap().remove("pack_texts");
        rec.monitor = monitor.to_string();
        if let Some(task) = task {
            rec.task = kept(task);
        }
        store.put_usage(&rec).unwrap();
    }
    // The folder is in daemon.json: the restarted daemon indexes it again.
    let second = Serving::start(Daemon::open(cfg).unwrap());
    assert_eq!(
        status_of(&agent, second.addr)["repos"][0]["state"],
        "indexing",
        "the folder is still being indexed when the request comes"
    );
    body["input"].as_array_mut().unwrap().push(user("go on"));
    send_to(&agent, second.addr, &body);
    let after = last_sent();
    let status = status_of(&agent, second.addr);
    drop(second);
    (before, after, status)
}

#[test]
fn the_first_request_after_a_restart_waits_for_the_graph_to_send_an_older_pack_again() {
    let (before, after, status) = the_next_request_while_the_folder_is_indexed_again(None);
    assert_eq!(after[..before.len()], before[..], "the cached prefix must not change");
    assert_eq!(session_row(&status, "conv-restart")["mode"], "proxy");
}

#[test]
fn a_restored_background_session_waits_for_the_graph_to_send_an_older_pack_again() {
    let task = format!("{}\n\nThe transcript.", argus_usage::GUARDIAN_PROMPT);
    let (before, after, status) = the_next_request_while_the_folder_is_indexed_again(Some(&task));
    assert_eq!(after[..before.len()], before[..], "the cached prefix must not change");
    let row = session_row(&status, "conv-restart");
    assert_eq!(
        (row["mode"].as_str(), row["background"].as_str()),
        (Some("proxy-background"), Some("guardian")),
        "{row}"
    );
}

#[test]
fn one_more_request_of_a_stored_background_session_keeps_its_earlier_requests_and_input() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // Recorded before v0.0.3: no label, no request counted by label.
        let transcript = format!("{}\n\n{}", argus_usage::GUARDIAN_PROMPT, "the transcript ".repeat(30));
        let old = stored(
            "old-guardian",
            "proxy",
            &kept(&transcript),
            json!({ "requests": 60, "randomized": true }),
        );
        // Recorded by v0.0.3: a label and its requests, no input by label.
        let v3 = stored(
            "v3-title",
            "proxy-background",
            "name the task",
            json!({ "requests": 60, "background": "title", "background_requests": { "title": 60 } }),
        );
        for rec in [old, v3] {
            store.put_usage(&rec).unwrap();
        }
    });
    let label_row = |status: &Value, label: &str| -> (u64, u64, i64, i64) {
        let row = status["background"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["label"] == label)
            .cloned()
            .unwrap_or_else(|| panic!("no {label}: {}", status["background"]));
        (
            row["sessions"].as_u64().unwrap(),
            row["requests"].as_u64().unwrap(),
            row["input_tokens"].as_i64().unwrap(),
            row["request_input_tokens"].as_i64().unwrap(),
        )
    };
    let status = r.json("/argus/api/status");
    assert_eq!(label_row(&status, "guardian"), (1, 60, 12_000_000, 12_000_000));
    assert_eq!(label_row(&status, "title"), (1, 60, 12_000_000, 12_000_000));

    let cwd = Path::new("/somewhere/else");
    let transcript = format!("{}\n\n{}", argus_usage::GUARDIAN_PROMPT, "the transcript ".repeat(30));
    r.send(&request_body(cwd, "old-guardian", &transcript));
    r.send(&request_body(cwd, "v3-title", "name the task"));
    let status = r.json("/argus/api/status");
    assert_eq!(label_row(&status, "guardian"), (1, 61, 12_001_200, 12_001_200));
    assert_eq!(label_row(&status, "title"), (1, 61, 12_001_200, 12_001_200));
}

#[test]
fn a_stored_session_told_only_by_the_reviewers_model_stays_a_work_session_after_a_typed_request() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // Recorded before v0.0.3, its last request to the reviewer.
        for key in ["typed-next", "reviewer-next"] {
            let mut rec = stored(key, "proxy", "fix the login form", json!({ "requests": 60 }));
            rec.model = "codex-auto-review".to_string();
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    for key in ["typed-next", "reviewer-next"] {
        assert_eq!(
            session_row(&status, key)["background"],
            "guardian",
            "the page cannot tell it from the reviewer's"
        );
    }
    let cwd = Path::new("/somewhere/else");
    r.send(&request_body(cwd, "typed-next", "fix the login form"));
    let mut reviewer = request_body(cwd, "reviewer-next", "fix the login form");
    reviewer["model"] = json!("codex-auto-review");
    r.send(&reviewer);
    let status = r.json("/argus/api/status");
    let typed = session_row(&status, "typed-next");
    assert_eq!(
        (typed["mode"].as_str(), typed["background"].as_str()),
        (Some("proxy"), None),
        "{typed}"
    );
    let review = session_row(&status, "reviewer-next");
    assert_eq!(
        (review["mode"].as_str(), review["background"].as_str()),
        (Some("proxy-background"), Some("guardian")),
        "{review}"
    );
}

#[test]
fn the_pack_line_leaves_sessions_of_v002_out_of_the_tokens_no_count_covers() {
    let key = |text: &str| {
        let mut bytes = b"context\0".to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        argus_core::content_hash(&bytes)[..12].to_string()
    };
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // v0.0.2: no pack counts, two packs in its ledger.
        let ledger = json!({ "contexts": { key(ABOUT_ROUTES): true, key(ABOUT_AUDIT): true } });
        let mut v2 = stored(
            "packs-v2",
            "proxy",
            "a task",
            json!({ "requests": 9, "ledger": ledger }),
        );
        v2.added_tokens_sent = 1000;
        // Before v0.0.2: nothing but its tokens.
        let mut v1 = stored("packs-v1", "proxy", "an older task", Value::Null);
        v1.added_tokens_sent = 300;
        for rec in [v2, v1] {
            store.put_usage(&rec).unwrap();
        }
    });
    let packs = r.json("/argus/api/status")["packs"].clone();
    assert_eq!(
        (
            packs["added"].as_u64(),
            packs["tokens_sent"].as_i64(),
            packs["tokens_sent_uncounted"].as_i64()
        ),
        (Some(2), Some(1300), Some(300)),
        "{packs}"
    );
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("in sessions whose records count no pack"));
    assert!(page.contains("count their packs as added (from their ledger)"));
}

#[test]
fn the_tool_output_and_pack_cards_leave_out_sessions_of_an_ab_run() {
    let r = start();
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    r.send(&request_body(&cwd, "work-session", ABOUT_ROUTES));
    r.api("/argus/api/settings", &json!({ "ab_arm": "on" }));
    r.send(&request_body(&cwd, "ab-session", ABOUT_ROUTES));
    r.api("/argus/api/settings", &json!({ "ab_arm": "" }));
    let status = r.json("/argus/api/status");
    let ab = session_row(&status, "ab-session");
    assert!(ab["removed_tokens_sent"].as_i64().unwrap() > 0, "shortened: {ab}");
    assert!(ab["added_tokens_sent"].as_i64().unwrap() > 0, "a pack: {ab}");
    let work = session_row(&status, "work-session");
    let saved = &status["saved"];
    assert_eq!(
        (
            saved["outputs_shortened"].as_u64(),
            saved["contexts_added"].as_u64(),
            saved["tokens_before"].as_i64().unwrap() - saved["tokens_after"].as_i64().unwrap()
        ),
        (Some(1), Some(1), work["removed_tokens_sent"].as_i64().unwrap()),
        "{saved}"
    );
}

#[test]
fn the_folder_note_reads_only_a_status_requested_after_the_folder_was_sent() {
    let r = start();
    let page = String::from_utf8(r.get("/").1).unwrap();
    // A status requested before the POST cannot clear the note.
    assert!(page.contains("if (pending && seq > pendingAfter)"));
    assert!(page.contains("function watch(root) { pending = root; pendingAfter = statusSeq; }"));
    assert!(page.contains("watch(a.root)"));
    // Re-index: watched once the daemon has the folder indexing.
    assert!(page.contains("await api('repos', 'POST', { path: b.dataset.reindex }); watch(b.dataset.reindex);"));
    // An answer older than the one shown is dropped.
    assert!(page.contains("if (seq < shownSeq) return;"));
}

#[test]
fn a_session_recorded_before_request_counts_shows_no_requests_instead_of_zero() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        store
            .put_usage(&stored("before-counts", "proxy", "an old task", Value::Null))
            .unwrap();
        store
            .put_usage(&stored("counted", "proxy", "a newer task", json!({ "requests": 4 })))
            .unwrap();
    });
    let status = r.json("/argus/api/status");
    let old = session_row(&status, "before-counts");
    assert_eq!(
        (old["requests"].clone(), old["mean_input_tokens"].clone()),
        (Value::Null, Value::Null),
        "{old}"
    );
    let counted = session_row(&status, "counted");
    assert_eq!(counted["requests"], 4);
    assert_eq!(status["holdout"]["left_out"], 2);
    assert!(
        status["holdout"]["left_out_note"]
            .as_str()
            .unwrap()
            .contains("1 sessions recorded before v0.0.2 have no request count"),
        "{}",
        status["holdout"]
    );
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("nn(x.requests)"));
}

#[test]
fn only_sessions_assigned_while_the_holdout_share_was_above_zero_are_compared() {
    let r = start();
    let cwd = Path::new("/somewhere/else");
    r.send(&request_body(cwd, "before-share", "run the tests"));
    r.api("/argus/api/settings", &json!({ "holdout_share": 1.0 }));
    r.send(&request_body(cwd, "held", "run the tests"));
    // A share so small that nobody new is held out, but every new conversation is placed at random.
    r.api("/argus/api/settings", &json!({ "holdout_share": 1e-12 }));
    r.send(&request_body(cwd, "after-share", "run the tests"));
    let status = r.json("/argus/api/status");
    let modes: Vec<(&str, String)> = ["before-share", "held", "after-share"]
        .iter()
        .map(|id| (*id, session_row(&status, id)["mode"].as_str().unwrap_or("").to_string()))
        .collect();
    assert_eq!(
        modes,
        [
            ("before-share", "proxy".to_string()),
            ("held", "proxy-holdout".to_string()),
            ("after-share", "proxy".to_string())
        ]
    );
    let h = &status["holdout"];
    assert_eq!(
        (
            h["proxy"]["sessions"].as_u64(),
            h["holdout"]["sessions"].as_u64(),
            h["left_out"].as_u64()
        ),
        (Some(1), Some(1), Some(1)),
        "{h}"
    );
}

#[test]
fn sessions_of_an_ab_run_are_kept_out_of_the_cards_but_still_listed_with_their_requests() {
    // A daemon stopped in the middle of a run starts without its arm.
    let r = start_with(provider(), |data| {
        std::fs::write(data.join("daemon.json"), r#"{"repos":[],"settings":{"ab_arm":"on"}}"#).unwrap();
    });
    assert_eq!(r.json("/argus/api/status")["settings"]["ab_arm"], "");
    let cwd = Path::new("/somewhere/else");
    assert_eq!(r.api("/argus/api/settings", &json!({ "ab_arm": "on" }))["ab_arm"], "on");
    r.send(&request_body(cwd, "ab-session", "run the tests"));
    r.api("/argus/api/settings", &json!({ "ab_arm": "" }));
    r.send(&request_body(cwd, "work-session", "run the tests"));
    let (status, _, _) = r.post(
        "/argus/api/settings",
        br#"{"ab_arm":"maybe"}"#,
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 400);

    let status = r.json("/argus/api/status");
    let modes: Vec<(&str, u64)> = status["modes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["mode"].as_str().unwrap(), m["sessions"].as_u64().unwrap()))
        .collect();
    assert_eq!(modes, [("ab", 1), ("proxy", 1)], "{}", status["modes"]);
    let ab = session_row(&status, "ab-session");
    assert_eq!(
        (ab["mode"].as_str(), ab["ab_arm"].as_str(), ab["requests"].as_u64()),
        (Some("proxy"), Some("on"), Some(1)),
        "argus ab counts its requests from this row: {ab}"
    );
    assert_eq!(session_row(&status, "work-session")["ab_arm"], Value::Null);
}

#[test]
fn the_pack_line_separates_tokens_of_sessions_recorded_before_pack_counts() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let mut older = stored("packs-v2", "proxy", "an older task", json!({ "requests": 5 }));
        older.added_tokens_sent = 1000;
        older.started_at -= 86_400;
        let mut newer = stored(
            "packs-v3",
            "proxy",
            "a newer task",
            json!({ "requests": 5, "packs_added": 1 }),
        );
        newer.added_tokens_sent = 500;
        for rec in [older, newer] {
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    let packs = &status["packs"];
    assert_eq!(
        (
            packs["tokens_sent"].as_i64(),
            packs["tokens_sent_uncounted"].as_i64(),
            packs["tokens_sent_background"].as_i64()
        ),
        (Some(1500), Some(1000), Some(0)),
        "{packs}"
    );
    let since = packs["since"].as_i64().expect("since when");
    assert_eq!(since, session_row(&status, "packs-v2")["started_at"].as_i64().unwrap());
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("tokens_sent_uncounted") && page.contains("pk.since"));
}

#[test]
fn compaction_requests_are_counted_with_their_input_tokens_not_as_sessions() {
    let r = start();
    let mut body = request_body(Path::new("/somewhere/else"), "conv-compacting", "run the tests");
    r.send(&body);
    body["input"].as_array_mut().unwrap().push(user("go on"));
    body["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    r.send(&body);
    let status = r.json("/argus/api/status");
    let row = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["label"] == "compaction")
        .cloned()
        .unwrap_or_else(|| panic!("{}", status["background"]));
    assert_eq!(
        (
            row["sessions"].clone(),
            row["requests"].as_u64(),
            row["request_input_tokens"].as_i64()
        ),
        (Value::Null, Some(1), Some(1200)),
        "{row}"
    );
    let session = session_row(&status, "conv-compacting");
    assert_eq!(
        (session["mode"].as_str(), session["input_tokens"].as_i64()),
        (Some("proxy"), Some(2400))
    );
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("Input tokens of these requests"));
}

#[test]
fn the_long_session_note_says_when_each_session_last_ran() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let now = argus_retrieve::unix_now();
        let mut older = stored("long-before", "proxy", "a task two days ago", json!({ "requests": 60 }));
        older.started_at = now - 3 * 86_400;
        older.finished_at = now - 2 * 86_400;
        let mut newer = stored("long-now", "proxy", "a task today", json!({ "requests": 60 }));
        newer.finished_at = now - 60;
        for rec in [older, newer] {
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    let named: Vec<(&str, i64)> = status["long_sessions"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["finished_at"].as_i64().expect("when")))
        .collect();
    assert_eq!(named.len(), 2, "{}", status["long_sessions"]);
    assert_eq!(
        (named[0].0, named[1].0),
        ("long-now", "long-before"),
        "the latest first"
    );
    assert!(named[0].1 > named[1].1);
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("last request ${esc(when(l.finished_at))}"));
}

#[test]
fn the_pack_line_counts_packs_of_older_versions_as_added() {
    // A conversation of v0.0.2: its ledger had three packs, no pack counts.
    let messages = [ABOUT_ROUTES, ABOUT_AUDIT, ABOUT_MAILER];
    let key = |text: &str| {
        let mut bytes = b"context\0".to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        argus_core::content_hash(&bytes)[..12].to_string()
    };
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        let contexts: serde_json::Map<String, Value> = messages.iter().map(|m| (key(m), json!(true))).collect();
        // Anchored to a history the conversation no longer has.
        let anchors: serde_json::Map<String, Value> = messages.iter().map(|m| (key(m), json!(1))).collect();
        let monitor = json!({ "requests": 9, "ledger": { "contexts": contexts, "anchors": anchors } });
        store
            .put_usage(&stored("older-packs", "proxy", ABOUT_ROUTES, monitor))
            .unwrap();
    });
    r.add_repo();
    let cwd = r.repo.join("orders_api");
    // The history Codex sends after a compaction: the messages, the context, a summary, a new message.
    let mut items: Vec<Value> = messages.iter().map(|m| user(m)).collect();
    items.push(user(&format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        cwd.display()
    )));
    items.push(user("Another language model started to solve this problem and produced a summary of its thinking process. Here is the summary:\nhalf done."));
    items.push(user("ok, do it"));
    let body = json!({ "model": "gpt-test", "prompt_cache_key": "older-packs", "input": items, "stream": true });
    r.send_with(&body, &[]);
    let status = r.json("/argus/api/status");
    let packs = &status["packs"];
    assert_eq!(
        (packs["added"].as_u64(), packs["retired"].as_u64()),
        (Some(3), Some(3)),
        "{packs}"
    );
    let row = session_row(&status, "older-packs");
    assert_eq!(
        (row["packs_added"].as_u64(), row["packs_retired"].as_u64()),
        (Some(3), Some(3))
    );
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("retired after the history was rewritten"));
}

// ---- folders: Codex's own requests and folders --------------------------------------

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

/// A git folder with one commit of `file`.
fn git_folder(dir: &Path, file: &str, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "first"]);
}

fn saved_repos(r: &Running) -> Vec<String> {
    std::fs::read_to_string(r.dir.path().join("data/daemon.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| serde_json::from_value(v["repos"].clone()).ok())
        .unwrap_or_default()
}

#[test]
fn codex_background_requests_never_add_a_folder_to_the_graph() {
    let r = start();
    let notes = r.repo.parent().unwrap().join("notes");
    git_folder(&notes, "summary.py", "def summarise_notes(text):\n    return text\n");
    let notes = notes.canonicalize().unwrap();
    r.send_with(
        &request_body(&notes, "bg-consolidation", "summarise_notes should keep headings"),
        &[("x-openai-subagent", "memory_consolidation")],
    );
    let mut reviewer = request_body(&notes, "bg-reviewer", "summarise_notes should keep headings");
    reviewer["model"] = json!("codex-auto-review");
    r.send_with(&reviewer, &[]);
    r.send_with(&request_body(&notes, "bg-title", &title_prompt("keep headings")), &[]);
    let status = r.json("/argus/api/status");
    assert_eq!(status["repos"], json!([]), "{}", status["repos"]);
    assert!(saved_repos(&r).is_empty());
    // A conversation someone works in still adds it.
    r.send_with(&request_body(&notes, "fg", "summarise_notes should keep headings"), &[]);
    let status = r.json("/argus/api/status");
    assert_eq!(status["repos"][0]["name"], "notes", "{}", status["repos"]);
    assert_eq!(saved_repos(&r), [notes.to_string_lossy().to_string()]);
}

#[test]
fn codex_own_memory_folders_are_never_indexed() {
    let r = start();
    let workspace = r.repo.parent().unwrap().to_path_buf();
    // Codex's memory baseline: a one-commit repository with its marker.
    let memory = workspace.join("agent-home/memories_v2");
    git_folder(&memory, "memory_summary.md", "# Summary\n");
    std::fs::write(memory.join(".git/codex-baseline-version"), "1\n").unwrap();
    r.send_with(&request_body(&memory, "in-memory", "summarise the notes"), &[]);
    assert_eq!(r.json("/argus/api/status")["repos"], json!([]));
    let (status, _, answer) = r.post(
        "/argus/api/repos",
        json!({ "path": memory.to_string_lossy() }).to_string().as_bytes(),
        &[("content-type", "application/json")],
    );
    assert_eq!(status, 400);
    assert!(String::from_utf8_lossy(&answer).contains("Codex keeps for itself"));
    // A plain git folder beside it is added as before.
    let plain = workspace.join("plain");
    git_folder(&plain, "tool.py", "def run_tool():\n    return 1\n");
    r.send_with(&request_body(&plain, "in-plain", "run_tool should return two"), &[]);
    let status = r.json("/argus/api/status");
    assert_eq!(status["repos"][0]["name"], "plain", "{}", status["repos"]);
}

/// A Codex worktree task (or a workspace folder) holds several checkouts and
/// is not a repository itself: it gets one graph of all of them, on the
/// branches checked out there. A folder without repositories gets none.
#[test]
fn a_folder_of_repositories_gets_one_graph_of_its_checkouts() {
    let r = start();
    let work = r.repo.parent().unwrap().to_path_buf();
    let task = work.join("task-1");
    git_folder(&task.join("api"), "orders.py", "def create_order():\n    return 1\n");
    git_folder(&task.join("web"), "app.py", "def render():\n    return 1\n");
    let plain = work.join("notes");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(plain.join("todo.md"), "# todo\n").unwrap();
    r.send_with(
        &request_body(&plain, "in-notes", "write the release notes for the api"),
        &[],
    );
    assert_eq!(r.json("/argus/api/status")["repos"], json!([]));
    r.send_with(
        &request_body(&task, "in-task", "create_order should validate the payload"),
        &[],
    );
    let status = r.json("/argus/api/status");
    let names: Vec<String> = status["repos"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["name"].as_str().map(str::to_string))
        .collect();
    assert_eq!(names, vec!["task-1".to_string()], "{}", status["repos"]);
}

/// A worktree in a folder of its checkout is indexed for the session that works in
/// it, from a copy of the graph of the checkout, which has nothing of it. Its
/// first request does not wait for that: it goes without context, and the
/// requests after the graph is there have it.
#[test]
fn a_worktree_inside_its_checkout_gets_a_graph_of_its_own() {
    let r = start();
    git(&r.repo, &["init", "-q"]);
    std::fs::write(r.repo.join(".gitignore"), "/.worktrees/\n").unwrap();
    git(&r.repo, &["add", "."]);
    git(&r.repo, &["commit", "-q", "-m", "first"]);
    let tree = r.repo.join(".worktrees/fast");
    git(&r.repo, &["worktree", "add", "-q", ".worktrees/fast"]);
    let add = "def add_discount(total):\n    return total - 1\n";
    std::fs::write(tree.join("orders_api/discount.py"), add).unwrap();
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-q", "-m", "second"]);
    let head = |dir: &Path| argus_index::git::head_commit(dir).unwrap();
    let (first, second) = (head(&r.repo), head(&tree));

    r.add_repo();
    let ask = |conversation: &str| {
        let body = request_body(
            &tree.join("orders_api"),
            conversation,
            "add_discount should take a rate",
        );
        r.send_with(&body, &[]).to_string()
    };
    let at_once = ask("in-tree");
    assert!(!at_once.contains("orders_api/discount.py"), "{at_once}");
    assert!(!at_once.contains("# Context for the message above"), "{at_once}");
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        let status = r.json("/argus/api/status");
        let repos = status["repos"].as_array().unwrap();
        if repos.len() == 2 && repos.iter().all(|repo| repo["state"] == "ready") {
            break status;
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let repos = status["repos"].as_array().unwrap();
    let mut roots: Vec<&str> = repos.iter().map(|repo| repo["root"].as_str().unwrap()).collect();
    roots.sort();
    assert_eq!(roots, [&r.repo, &tree].map(|p| p.to_str().unwrap()), "{status}");
    let later = ask("in-tree-again");
    assert!(later.contains("orders_api/discount.py"), "{later}");

    let Running { serving, dir, .. } = r;
    drop(serving);
    let graph = |root: &Path| {
        let folder = argus_proxy::graphs::dir_name(root);
        Store::open(&dir.path().join("data/graphs").join(folder).join("graph.lbug")).unwrap()
    };
    let (main, own) = (graph(tree.ancestors().nth(2).unwrap()), graph(&tree));
    assert!(main.file_info("orders_api/discount.py").unwrap().is_none());
    assert!(!main
        .file_hashes()
        .unwrap()
        .keys()
        .any(|path| path.contains("worktrees")));
    let read_at = |path: &str| own.file_info(path).unwrap().unwrap().indexed_commit;
    assert_eq!(read_at("orders_api/discount.py"), second);
    assert_eq!(read_at("orders_api/repo.py"), first, "copied, not read again");
    // Its own commits, and its own path.
    assert!(!own
        .memories_by_key(&format!("commit:{}", &second[..12]))
        .unwrap()
        .is_empty());
    assert_eq!(
        own.repository().unwrap().unwrap(),
        (tree.to_string_lossy().into_owned(), second)
    );
}

/// What `argus memory` asks the daemon. A fact that it stores is one of those that Codex gets,
/// in every checkout of the project.
#[test]
fn a_fact_that_is_stored_from_a_terminal_comes_back_in_the_requests_of_every_checkout() {
    // Codex need not have run here for that.
    let r = start_tuned(
        provider(),
        |_| {},
        |cfg| cfg.codex_home = Some(cfg.data_dir.with_file_name("codex")),
    );
    git(&r.repo, &["init", "-q"]);
    git(&r.repo, &["add", "."]);
    git(&r.repo, &["commit", "-q", "-m", "first"]);
    let tree = r.repo.parent().unwrap().join("shop-fix");
    git(&r.repo, &["worktree", "add", "-q", "-b", "fix", tree.to_str().unwrap()]);
    let ask = |repo: &Path, tool: &str, arguments: Value| {
        let body = json!({ "repo": repo, "tool": tool, "arguments": arguments });
        r.api("/argus/api/memory", &body)
    };
    let fact = |text: &str, kind: &str| json!({ "text": text, "kind": kind, "key": "", "tags": [] });
    let empty = "create_order answers 422 for an order without lines";
    assert_eq!(ask(&r.repo, "retain", fact(empty, "decision"))["why"], "unknown_folder");
    for root in [&r.repo, &tree] {
        r.api("/argus/api/repos", &json!({ "path": root }));
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let wait = |what: &str| {
        assert!(Instant::now() < deadline, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let is_ready = |status: &Value| {
        status["repos"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["state"] == "ready")
    };
    while !is_ready(&r.json("/argus/api/status")) {
        wait("the graphs");
    }

    let kept = ask(&r.repo, "retain", fact(empty, "decision"));
    let text = kept["text"].as_str().unwrap();
    assert!(
        text.starts_with("Stored: ") && text.ends_with(" (linked to 1 code entities)\n"),
        "{kept}"
    );
    let late = "create_order writes the audit line last";
    ask(&tree, "retain", fact(late, "convention"));

    let known = |folder: &Path, line: &str| {
        let query = json!({ "query": "create_order", "budget": 800 });
        while !ask(folder, "recall", query.clone())["text"]
            .as_str()
            .unwrap()
            .contains(line)
        {
            wait(line);
        }
    };
    for (n, folder) in [&r.repo, &tree].into_iter().enumerate() {
        // The other checkouts are told beside the answer.
        known(folder, &format!("- [decision] {empty} (2"));
        known(folder, &format!("- [convention] {late} (branch fix; 2"));
        let body = request_body(folder, &format!("in-{n}"), "create_order should check the payload");
        let sent = r.send_with(&body, &[]).to_string();
        let (_, memory) = sent.split_once("## From project memory").expect("a memory part");
        assert!(memory.contains(empty) && memory.contains(late), "{sent}");
    }

    // What the memory does not take is said, and is no reason to look for another one.
    let refused = ask(&r.repo, "retain", fact("Orders have lines.", "rumour"));
    assert_eq!(
        refused,
        json!({ "ok": true, "why": "refused", "reason": "unknown kind `rumour`; use one of world, experience, \
                 decision, convention, observation" })
    );
    let page = ask(&r.repo, "page", json!({ "slug": "decisions" }));
    assert!(page["text"].as_str().unwrap().contains(empty), "{page}");
}

#[test]
fn folders_inside_codex_home_are_codexs_own_except_its_worktrees() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = work.canonicalize().unwrap();
    let home = work.join("agent-home");
    let plugins = home.join(".tmp/plugins");
    git_folder(&plugins, "plugin.py", "def plugin():\n    return 1\n");
    let skills = home.join("vendor_imports/skills");
    git_folder(&skills, "skill.py", "def skill():\n    return 1\n");
    let nested = home.join("memories/memories_v2");
    git_folder(&nested, "memory_summary.md", "# Summary\n");
    // The desktop app's worktree of the user's own repository: its `.git` is a file.
    let tree = home.join("worktrees/ab12/shop");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("cart.py"), "def cart():\n    return 1\n").unwrap();
    std::fs::write(tree.join(".git"), "gitdir: /elsewhere/.git/worktrees/ab12\n").unwrap();
    let mut cfg = config(dir.path(), &work.join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let post = |path: &Path| {
        let request = ureq::http::Request::builder()
            .method("POST")
            .uri(format!("http://{}/argus/api/repos", s.addr))
            .header("content-type", "application/json")
            .body(json!({ "path": path.to_string_lossy() }).to_string().into_bytes())
            .unwrap();
        let response = plain_agent().run(request).unwrap();
        let status = response.status().as_u16();
        (
            status,
            String::from_utf8_lossy(&response.into_body().read_to_vec().unwrap()).to_string(),
        )
    };
    for own in [&plugins, &skills, &nested] {
        let (status, answer) = post(own);
        assert_eq!(status, 400, "{}: {answer}", own.display());
        assert!(answer.contains("keeps for itself"), "{answer}");
    }
    let (status, answer) = post(&tree);
    assert_eq!(status, 200, "{answer}");
}

#[test]
fn a_saved_codex_memory_folder_is_left_out_when_the_daemon_starts() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = work.canonicalize().unwrap();
    let home = work.join("agent-home");
    let marked = home.join("memories_v2");
    git_folder(&marked, "memory_summary.md", "# Summary\n");
    std::fs::write(marked.join(".git/codex-baseline-version"), "1\n").unwrap();
    // A reset cut short: no marker, but Codex's memory folder by its place.
    let unmarked = home.join("memories");
    git_folder(&unmarked, "memory_summary.md", "# Summary\n");
    let plain = work.join("plain");
    git_folder(&plain, "tool.py", "def run_tool():\n    return 1\n");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let listed = [&marked, &unmarked, &plain].map(|p| p.to_string_lossy().to_string());
    std::fs::write(data.join("daemon.json"), json!({ "repos": listed }).to_string()).unwrap();
    let mut cfg = config(dir.path(), &work.join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let status = status_of(&plain_agent(), s.addr);
    let roots: Vec<&str> = status["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["root"].as_str().unwrap())
        .collect();
    assert_eq!(roots, [plain.to_string_lossy()], "{}", status["repos"]);
    let file: Value = serde_json::from_str(&std::fs::read_to_string(data.join("daemon.json")).unwrap()).unwrap();
    assert_eq!(file["repos"], json!([plain.to_string_lossy()]));
}

#[test]
fn a_background_request_does_not_change_the_folder_the_graph_tools_answer_for() {
    let r = start();
    let other = r.add_beside("other", "helper.py", "def other_helper():\n    return 1\n");
    r.send_with(&request_body(&r.repo.join("orders_api"), "fg-shop", ABOUT_ROUTES), &[]);
    r.send_with(
        &request_body(&other, "bg-other", "is this command safe"),
        &[("x-openai-subagent", "guardian")],
    );
    let (status, _, body) = r.post(
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "search_code_context", "arguments": { "question": "where is create_order" } } })
            .to_string()
            .as_bytes(),
        &[
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
        ],
    );
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    let text = answer["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(text.contains("orders_api"), "{answer}");
}

#[test]
fn the_page_says_when_a_folder_is_indexed_and_shows_a_setting_it_could_not_save() {
    let r = start();
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(
        page.contains("is indexed: ${n(r.files)} files"),
        "the indexing note is replaced when done"
    );
    assert!(page.contains("watch(a.root)"));
    assert!(
        page.contains("e.target.value = (state && state.settings && state.settings.router_apply) || 'off'"),
        "a select that was not saved shows the daemon's value again"
    );
}

// ---- the measures added after the first week of real data ------------------------

/// A guardian request of `parent` on `thread`: the policy as instructions and `items`
/// as messages of about 1,500 tokens each (their text is `word`, many times).
fn guardian_request(parent: &str, items: &[&str]) -> Value {
    let text = |w: &str| format!("{} ", w).repeat(1500);
    let mut input: Vec<Value> = items.iter().map(|w| user(&text(w))).collect();
    input.push(user(">>> APPROVAL REQUEST"));
    json!({
        "model": "codex-auto-review", "prompt_cache_key": format!("guardian:{parent}"),
        "instructions": "You are the approval reviewer.", "input": input, "stream": true,
    })
}

fn send_guardian(r: &Running, parent: &str, thread: &str, items: &[&str]) -> Value {
    let body = guardian_request(parent, items);
    let (status, _, _) = r.post(
        "/v1/responses",
        &serde_json::to_vec(&body).unwrap(),
        &[
            ("authorization", "Bearer test-key"),
            ("content-type", "application/json"),
            ("thread-id", thread),
            ("session-id", thread),
            ("x-codex-parent-thread-id", parent),
            ("x-openai-subagent", "guardian"),
        ],
    );
    assert_eq!(status, 200);
    body
}

#[test]
fn a_guardian_request_is_measured_against_the_previous_request_of_the_same_parent() {
    let r = start_with(provider_with(Box::new(|_, _, _| (200, stream_with(30_000, 0)))), |_| {});
    let first = send_guardian(&r, "p1", "t1", &["alpha", "beta", "gamma"]);
    let second = send_guardian(&r, "p1", "t2", &["alpha", "beta", "delta"]);
    // Another parent: no previous sibling, not counted.
    send_guardian(&r, "p2", "t3", &["alpha", "beta", "gamma"]);
    let status = r.json("/argus/api/status");
    let g = &status["guardian"];
    // Shared: the instructions, the tools and the first two items, as estimated for the bytes sent.
    let shared =
        argus_proxy::guardian::signature(&second).common_prefix_tokens(&argus_proxy::guardian::signature(&first));
    assert!(shared > 3000, "{shared}");
    assert_eq!(g["with_previous"], 1, "{g}");
    assert_eq!(g["lcp_tokens"].as_i64(), Some(shared), "{g}");
    assert_eq!(g["long_prefix"], 1);
    // The stand-in reports nothing cached: all of the shared prefix was shareable and uncached.
    assert_eq!(g["shareable_uncached"].as_i64(), Some(shared.min(30_000)), "{g}");
    assert_eq!(g["splits"]["key_same"]["requests"], 1, "{g}");
    assert_eq!(g["splits"]["new_thread"]["requests"], 1);
    assert_eq!(g["splits"]["proxy_unchanged_bytes"]["requests"], 1);
    assert_eq!(
        g["splits"]["lge_unchanged_bytes"]["requests"], 1,
        "the old key stays for old clients"
    );
    assert!(g["splits"].get("key_different").is_none());
    // Counts only: the measure holds no text of the requests.
    assert!(!g.to_string().contains("alpha"), "{g}");
}

#[test]
fn guardian_threads_are_counted_apart_from_the_parents_they_work_for() {
    let r = start_with(
        provider_with(Box::new(|_, _, _| (200, stream_with(30_000, 10_000)))),
        |_| {},
    );
    // Two parents over five reviewer threads, three of them with a single request.
    send_guardian(&r, "p1", "t1", &["a"]);
    send_guardian(&r, "p1", "t1", &["a", "b"]);
    send_guardian(&r, "p1", "t2", &["a", "b"]);
    send_guardian(&r, "p2", "t3", &["c"]);
    send_guardian(&r, "p2", "t4", &["c"]);
    send_guardian(&r, "p2", "t4", &["c", "d"]);
    send_guardian(&r, "p2", "t5", &["c", "d"]);
    let g = r.json("/argus/api/status")["guardian"].clone();
    assert_eq!(
        (g["parents"].as_u64(), g["threads"].as_u64()),
        (Some(2), Some(5)),
        "{g}"
    );
    assert_eq!(g["single_request_threads"], 3, "{g}");
    assert_eq!(g["requests"], 7);
    assert!((g["requests_per_parent"].as_f64().unwrap() - 3.5).abs() < 1e-9);
    // Cached tokens of the measured requests are the provider's.
    assert_eq!(
        g["cached_tokens"].as_i64(),
        Some(10_000 * g["with_previous"].as_i64().unwrap())
    );
}

#[test]
fn guardian_requests_of_older_records_count_in_the_split_by_changed_bytes() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // Before the rename under the old name only, since then under both.
        for (key, splits) in [
            ("g-old", json!({ "lge_changed_bytes": { "requests": 4 } })),
            (
                "g-new",
                json!({ "lge_changed_bytes": { "requests": 2 }, "proxy_changed_bytes": { "requests": 2 } }),
            ),
        ] {
            let monitor = json!({ "requests": 4, "background": "guardian", "background_requests": { "guardian": 4 },
                                  "guardian": { "with_previous": 4, "splits": splits } });
            store
                .put_usage(&stored(key, "proxy-background", "review", monitor))
                .unwrap();
        }
    });
    let splits = r.json("/argus/api/status")["guardian"]["splits"].clone();
    assert_eq!(splits["proxy_changed_bytes"]["requests"], 6, "{splits}");
    assert_eq!(splits["lge_changed_bytes"]["requests"], 6, "{splits}");
}

#[test]
fn the_background_table_gives_the_cached_and_uncached_input_of_each_label() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        for (key, input, cached) in [("g-one", 33_000, 8_000), ("g-two", 74_000, 70_000)] {
            let mut rec = stored(
                key,
                "proxy-background",
                "review",
                json!({ "requests": 1, "background": "guardian", "background_requests": { "guardian": 1 } }),
            );
            rec.input_tokens = input;
            rec.cached_input_tokens = cached;
            store.put_usage(&rec).unwrap();
        }
    });
    let status = r.json("/argus/api/status");
    let row = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["label"] == "guardian")
        .unwrap()
        .clone();
    assert_eq!(
        (row["cached_tokens"].as_i64(), row["uncached_tokens"].as_i64()),
        (Some(78_000), Some(29_000)),
        "{row}"
    );
    assert_eq!(row["input_counted_requests"], 2);
}

#[test]
fn compaction_requests_of_older_records_are_not_shown_as_costing_nothing() {
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // Recorded before v0.0.5: requests counted by label, no input by label.
        let mut rec = stored(
            "old-long",
            "proxy",
            "fix the cart",
            json!({ "requests": 60, "background_requests": { "compaction": 5 } }),
        );
        rec.input_tokens = 1000;
        store.put_usage(&rec).unwrap();
    });
    let status = r.json("/argus/api/status");
    let row = status["background"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["label"] == "compaction")
        .unwrap()
        .clone();
    assert_eq!(
        (row["requests"].as_u64(), row["input_counted_requests"].as_u64()),
        (Some(5), Some(0)),
        "{row}"
    );
    assert_eq!(row["cached_tokens"], Value::Null, "nothing known, not 0");
    // The page prints a dash for it, and says how many requests a sum leaves out.
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("input_counted_requests") && page.contains("requests not counted"));
}

#[test]
fn an_arm_without_sessions_has_no_typical_values() {
    let r = start();
    let status = r.json("/argus/api/status");
    let proof = &status["proof"];
    for test in ["argus", "batch_reads", "focus_line"] {
        for arm in ["treated", "control"] {
            assert_eq!(proof[test][arm]["families"], 0, "{proof}");
            assert!(proof[test][arm]["typical"].as_object().unwrap().is_empty(), "{proof}");
        }
    }
    assert_eq!(proof["working_map"]["per_compaction"], Value::Null);
    assert_eq!(proof["calculated"]["share"], Value::Null);
    let thinking = &proof["thinking"];
    assert_eq!(
        json!([
            thinking["tokens"],
            thinking["share_of_output"],
            thinking["share_of_cost"],
            thinking["per_message"]
        ]),
        json!([0, null, null, null]),
        "{thinking}"
    );
    // The medians an app from before the proof reads.
    assert_eq!(status["holdout"]["proxy"]["sessions"], 0);
    assert!(status["holdout"]["proxy"]["medians"].as_object().unwrap().is_empty());
    assert!(status["holdout"]["holdout"]["medians"].as_object().unwrap().is_empty());
    let page = String::from_utf8(r.get("/").1).unwrap();
    assert!(page.contains("return v == null ? null") && page.contains("${a || '–'}"));
}

#[test]
fn the_status_says_what_argus_and_its_tests_save() {
    const DAY: i64 = 86_400;
    let now = argus_retrieve::unix_now();
    let r = start_with(provider(), |data| {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        // With Argus a message costs half of what it costs held out, give or take 4%.
        for i in 0..24 {
            let key = format!("c{i:02}");
            let (mode, cost) = if i % 2 == 0 {
                ("proxy", 1_000_000)
            } else {
                ("proxy-holdout", 2_000_000)
            };
            let window = json!({ "at": 1, "arm": null, "sent": false, "map_tokens": 300, "map_files": 3,
                "requests": 20, "again_calls": 4, "again_tokens": 4_000, "again_named": 3,
                "search_calls": 2, "search_tokens": 600, "tool_tokens": 9_000, "closed": true });
            let monitor = json!({ "requests": 20, "randomized": true, "family": key, "typed_messages": 2,
                "windows": [window] });
            let mut rec = stored(&key, mode, "fix the order form", monitor);
            rec.input_tokens = cost + cost / 100 * (i / 2 % 5);
            (rec.output_tokens, rec.reasoning_tokens) = (1_000, if mode == "proxy" { 200 } else { 400 });
            // Two of them were last worked in before today.
            rec.finished_at = if i < 4 { now - 2 * DAY } else { now };
            rec.started_at = rec.finished_at - 3600;
            rec.pack_tokens = if mode == "proxy" { 100 } else { 0 };
            store.put_usage(&rec).unwrap();
        }
        // Started before the 30 days, and worked in today.
        let mut old = stored("old", "proxy", "fix the order form", json!({ "requests": 20 }));
        (old.started_at, old.finished_at, old.pack_tokens) = (now - 40 * DAY, now, 7);
        store.put_usage(&old).unwrap();
    });
    let status = r.json("/argus/api/status");
    let proof = &status["proof"];
    assert_eq!(proof["window_days"], 30);
    assert_eq!(
        (
            &proof["argus"]["treated"]["families"],
            &proof["argus"]["control"]["families"]
        ),
        (&json!(12), &json!(12)),
        "the old conversation is not one of them: {proof}"
    );
    assert_eq!(proof["argus"]["verdict"], "saves", "{proof}");
    let effect = &proof["argus"]["effects"][0];
    assert_eq!(effect["metric"], "cost_per_message");
    assert!((effect["percent"].as_f64().unwrap() + 50.0).abs() < 1.0, "{effect}");
    // 12 conversations with a pack in 30 days; today all but two of them, and the old one.
    assert_eq!(proof["calculated"]["added_once"], 1_200, "{proof}");
    assert_eq!(proof["calculated_today"]["added_once"], 1_007, "{proof}");
    // Of the tests, those of the map and of the focus line run by themselves. No conversation
    // here was in one.
    let map = &proof["working_map"];
    let settings = &status["settings"];
    assert_eq!(
        json!([settings["working_map"], settings["batch_reads"], settings["focus_line"]]),
        json!(["trial", "off", "trial"])
    );
    assert_eq!(
        (&map["verdict"], &map["compactions"]),
        (&json!("not_enough"), &json!(24)),
        "{map}"
    );
    assert_eq!(map["per_compaction"]["again_tokens"], 4_000.0, "{map}");
    assert_eq!(proof["batch_reads"]["verdict"], "off", "{proof}");
    assert_eq!(proof["focus_line"]["verdict"], "not_enough", "{proof}");
    // What Codex thought, in both groups, and what the comparison says about it.
    let thinking = &proof["thinking"];
    assert_eq!(
        json!([
            thinking["window_days"],
            thinking["tokens"],
            thinking["output_tokens"],
            thinking["share_of_output"],
            thinking["per_message"]
        ]),
        json!([30, 7_200, 24_000, 0.3, 150.0]),
        "{thinking}"
    );
    let text = thinking["text"].as_str().unwrap();
    assert!(
        text.contains("Codex used 7,200 tokens to think") && text.contains("less than 1% of the cost"),
        "{text}"
    );
    assert!(text.contains("With Argus it thinks 50.0% less per message"), "{text}");
    // An app from before the proof still has its medians.
    assert_eq!(status["holdout"]["proxy"]["sessions"], 12, "{}", status["holdout"]);
}

#[test]
fn the_page_has_a_choice_for_each_test_and_for_the_limit_and_shows_the_thinking() {
    let r = start();
    let status = r.json("/argus/api/status");
    let page = String::from_utf8(r.get("/").1).unwrap();
    for setting in ["working_map", "batch_reads", "focus_line", "compact_limit"] {
        assert!(!status["settings"][setting].is_null(), "{setting} is no setting");
        assert!(page.contains(&format!("<select id=\"{setting}\"")), "{setting}");
    }
    for key in ["pf.focus_line", "pf.thinking", "s.compaction", "x.withheld_reasoning"] {
        assert!(page.contains(key), "{key}");
    }
}

#[test]
fn the_proof_follows_a_setting_and_a_new_conversation_at_once_and_the_rest_soon() {
    let r = start();
    let verdicts = || {
        let proof = r.json("/argus/api/status")["proof"].clone();
        ["batch_reads", "focus_line", "working_map"].map(|test| proof[test]["verdict"].as_str().unwrap().to_string())
    };
    assert_eq!(verdicts(), ["off", "not_enough", "not_enough"]);
    // A test just started must not be called off until a cache runs out, and one just
    // stopped must not go on. Each alone.
    for (setting, mode, after) in [
        ("batch_reads", "trial", ["not_enough", "not_enough", "not_enough"]),
        ("focus_line", "off", ["not_enough", "off", "not_enough"]),
        ("working_map", "off", ["not_enough", "off", "off"]),
    ] {
        r.api("/argus/api/settings", &json!({ setting: mode }));
        assert_eq!(verdicts(), after, "{setting}");
    }
    let cost = || {
        r.json("/argus/api/status")["proof"]["calculated"]["cost"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(cost(), 0.0);
    let mut body = request_body(Path::new("/somewhere/else"), "conv-p", "run the tests");
    r.send(&body);
    let first = cost();
    assert!(first > 0.0);
    body["input"].as_array_mut().unwrap().push(user("and once more"));
    r.send(&body);
    r.serving.daemon.advance_clock(31);
    assert!(cost() > first, "{first}");
}

#[test]
fn a_message_seen_before_its_folder_has_a_graph_is_counted_and_a_folder_shows_its_index_time() {
    let r = start();
    // A folder that is no repository: no graph, so no pack, for good.
    r.send(&request_body(
        Path::new("/somewhere/else"),
        "conv-nograph",
        "fix the checkout total",
    ));
    let status = r.json("/argus/api/status");
    assert_eq!(status["packs"]["no_graph"], 1, "{}", status["packs"]);
    assert_eq!(session_row(&status, "conv-nograph")["packs_no_graph"], 1);
    r.add_repo();
    let status = r.json("/argus/api/status");
    assert!(
        status["repos"][0]["index_seconds"].as_f64().unwrap() > 0.0,
        "{}",
        status["repos"]
    );
}

#[test]
fn a_graph_on_disk_records_its_folder_is_listed_with_its_size_and_is_deleted_only_when_not_listed() {
    let r = start();
    r.add_repo();
    let status = r.json("/argus/api/status");
    let graphs = status["graphs"]["graphs"].as_array().unwrap().clone();
    assert_eq!(graphs.len(), 1, "{}", status["graphs"]);
    let g = &graphs[0];
    assert_eq!(g["root"].as_str(), Some(r.repo.to_string_lossy().as_ref()));
    assert!(g["bytes"].as_u64().unwrap() > 0);
    assert_eq!((g["listed"].as_bool(), g["exists"].as_bool()), (Some(true), Some(true)));
    let dir = g["dir"].as_str().unwrap().to_string();
    let data = r.dir.path().join("data/graphs").join(&dir);
    assert_eq!(
        std::fs::read_to_string(data.join("root.txt")).unwrap(),
        r.repo.to_string_lossy()
    );
    let delete = |query: &str| -> (u16, Value) {
        let response = r
            .agent
            .delete(format!("{}/argus/api/graphs?{query}", r.base))
            .call()
            .unwrap();
        let code = response.status().as_u16();
        (
            code,
            serde_json::from_slice(&response.into_body().read_to_vec().unwrap()).unwrap(),
        )
    };
    let (code, answer) = delete(&format!("dir={dir}"));
    assert_eq!(code, 400, "{answer}");
    assert!(data.exists(), "a listed folder keeps its graph");
    // Removed from the list: the graph stays, shown as not listed, and now it may be deleted.
    let removed = r
        .agent
        .delete(format!("{}/argus/api/repos?path={}", r.base, r.repo.display()))
        .call()
        .unwrap();
    assert_eq!(removed.status().as_u16(), 200);
    let status = r.json("/argus/api/status");
    assert_eq!(status["graphs"]["graphs"][0]["listed"], false);
    assert_eq!(status["graphs"]["unlisted"], 1);
    let (code, answer) = delete("dir=..");
    assert_eq!(code, 400, "{answer}");
    let (code, answer) = delete(&format!("path={}", r.repo.display()));
    assert_eq!(code, 200, "{answer}");
    assert!(answer["bytes"].as_u64().unwrap() > 0);
    assert!(!data.exists());
}

#[test]
fn the_configuration_column_names_only_keys_codex_reads() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    let plugin = home.join("plugins/cache/market/computer/1");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join(".mcp.json"),
        r#"{"mcpServers":{"cua_repl":{"command":"x"}}}"#,
    )
    .unwrap();
    std::fs::write(home.join("config.toml"), "[mcp_servers.docs]\ncommand = \"docs\"\n").unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home);
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let agent = plain_agent();
    let function = |name: &str| json!({ "type": "function", "name": name, "description": "d", "parameters": { "type": "object" } });
    let namespace = |name: &str, tools: &[&str]| json!({ "type": "namespace", "name": name, "description": "d", "tools": tools.iter().map(|t| function(t)).collect::<Vec<_>>() });
    let mut body = request_body(Path::new("/somewhere/else"), "conv-cfg", "run the tests");
    body["tools"] = json!([
        function("exec_command"),
        function("request_user_input"),
        namespace(
            "collaboration",
            &[
                "spawn_agent",
                "wait_agent",
                "send_message",
                "followup_task",
                "interrupt_agent",
                "list_agents"
            ]
        ),
        namespace("clock", &["curr_time"]),
        namespace("mcp__cua_repl__", &["js"]),
        namespace("mcp__docs__", &["lookup"]),
        namespace("mcp__other__", &["x"]),
    ]);
    send_to(&agent, s.addr, &body);
    let status = status_of(&agent, s.addr);
    let groups = status["prefix"]["fixed"]["groups"].as_array().unwrap();
    let config_of = |g: &str| {
        groups.iter().find(|x| x["group"] == g).unwrap()["config"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(
        config_of("collaboration").starts_with("[agents] enabled = false"),
        "{}",
        config_of("collaboration")
    );
    assert_eq!(config_of("clock"), "", "no switch is known");
    assert_eq!(config_of("built-in"), "", "no key for a group of built-in tools");
    assert_eq!(config_of("docs"), "[mcp_servers.docs]");
    assert!(
        config_of("cua_repl").starts_with("[plugins.\"computer@market\"] enabled = false"),
        "{}",
        config_of("cua_repl")
    );
    assert_eq!(config_of("other"), "", "declared nowhere");
    let ghost = |name: &str| {
        status["ghost_tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == name)
            .unwrap()["config"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(ghost("request_user_input").starts_with("[tools.experimental_request_user_input] enabled = false"));
    assert_eq!(ghost("exec_command"), "", "no invented key");
    assert!(ghost("collaborationsend_message").contains("[agents] enabled = false"));
    // Only read: the file is as it was.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("codex/config.toml")).unwrap(),
        "[mcp_servers.docs]\ncommand = \"docs\"\n"
    );
}

#[test]
fn unread_script_outputs_show_on_the_status_as_a_count_and_a_share_of_tool_output() {
    let r = start();
    let text: String = (0..180)
        .map(|i| format!("STEP 1: entry {i} describes the order flow through the checkout service and its retries\n"))
        .collect();
    let script = "const cmds = [\"rg -n x src\", \"git status --short\"];\nfor (let i = 0; i < cmds.length; i++) { const r = await tools.exec_command({cmd: cmds[i], workdir: \"/repo\"}); text(`STEP ${i+1}: ${cmds[i]}\\n${r.output}`); }";
    let mut body = request_body(Path::new("/somewhere/else"), "conv-unread", "check the repo");
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": script }));
    items.push(json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": [
        { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
        { "type": "input_text", "text": text },
    ] }));
    r.send(&body);
    r.send(&body);
    let u = r.json("/argus/api/status")["unread_scripts"].clone();
    assert_eq!(u["outputs"], 1, "{u}");
    assert!(u["tokens"].as_u64().unwrap() > 2000);
    let share = u["share"].as_f64().unwrap();
    assert!(
        share > 0.0 && share < 1.0,
        "{u}: the pytest output of the request is tool output too"
    );
}

#[test]
fn a_cut_output_names_no_file_where_codex_could_not_read_it() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("environments.toml"), "default = \"devbox\"\n").unwrap();
    let r = start_tuned(
        provider(),
        |_| {},
        |cfg| cfg.codex_home = Some(home.path().to_path_buf()),
    );
    let log: String = (1..=900)
        .map(|n| format!("[{n}/900] Packing crate_{n}.bin from {} parts\n", n % 17 + 2))
        .collect();
    let script = "for (const name of ['clean', 'pack']) { const r = await tools.exec_command({cmd: `./plant ${name}`}); text(r.output); }";
    let mut body = request_body(Path::new("/somewhere/else"), "conv-elsewhere", "pack the crates");
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": script }));
    items.push(json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": [
        { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
        { "type": "input_text", "text": log },
    ] }));
    r.send(&body);
    let sent = r.sent().pop().unwrap();
    let text = sent["input"].as_array().unwrap().last().unwrap()["output"][1]["text"]
        .as_str()
        .unwrap();
    assert!(
        text.len() < log.len() / 2
            && text.ends_with(" tokens shown, whole output: run it again with ARGUS_RAW=1 in front\n"),
        "{text}"
    );
}

#[test]
fn what_argus_wrap_shortened_is_counted_once_and_stays_after_a_restart() {
    let (port, received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    // Without a list of models: Codex passes on 10,000 tokens of an output.
    cfg.codex_home = Some(dir.path().join("codex"));
    let agent = plain_agent();
    let file = "/tmp/argus-501/3f2a9c1b04.txt";
    let closing = |shown, whole| argus_proxy::wrapped::line("one line per commit", shown, whole, Some(file));
    let mut body = request_body(Path::new("/somewhere/else"), "conv-wrap", "what changed?");
    let _slot = Slot::take();
    // What a conversation starts with counts as another one's. A rule shortens it.
    let by_rules = {
        let first = Serving::start(Daemon::open(cfg.clone()).unwrap());
        send_to(&agent, first.addr, &body);
        let saved = status_of(&agent, first.addr)["saved"].clone();
        saved["tokens_before"].as_i64().unwrap() - saved["tokens_after"].as_i64().unwrap()
    };
    assert!(by_rules > 0);
    // Far below the size the proxy itself would shorten.
    push_call(
        &mut body,
        "c2",
        "git log -20",
        &format!("6dab0229 one\n{}\n", closing(40, 6607)),
    );
    // One script that printed two of them, longer than Codex shows.
    let items = body["input"].as_array_mut().unwrap();
    let long: String = (0..400).map(|n| format!("root {n} /sbin/launchd\n")).collect();
    let count = argus_retrieve::budget::count;
    let last = format!("{long}{}\n", closing(count(&long), 61_766));
    let script = "const cmds = [\"git log -9\", \"ps aux\"];\nfor (const cmd of cmds) { const r = await tools.exec_command({cmd}); text(r.output); }";
    items.push(json!({ "type": "custom_tool_call", "call_id": "s1", "name": "exec", "input": script }));
    items.push(json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": [
        { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
        { "type": "input_text", "text": format!("a\n{}\n", closing(30, 5000)) },
        { "type": "input_text", "text": last },
    ] }));
    let printed: usize = items.last().unwrap()["output"]
        .as_array()
        .unwrap()
        .iter()
        .map(|part| count(part["text"].as_str().unwrap()))
        .sum();
    push_call(&mut body, "c3", &format!("sed -n 1,20p {file}"), "commit 6dab0229\n");
    // Codex shows 10,000 tokens of all a script prints.
    let shown = 40 + 30 + count(&long);
    let removed = 6_567 + (10_000 - printed);
    let wanted = json!({ "commands": 3, "tokens_before": shown + removed, "tokens_after": shown, "opened": 1 });
    for (at, again) in ["thanks", "thanks again", "and again"].into_iter().enumerate() {
        let next = Serving::start(Daemon::open(cfg.clone()).unwrap());
        send_to(&agent, next.addr, &body);
        body["input"].as_array_mut().unwrap().push(user(again));
        send_to(&agent, next.addr, &body);
        let status = status_of(&agent, next.addr);
        assert_eq!(status["wrapped"], wanted, "{again}");
        // They are missing from every request that carries the outputs, like
        // what a rule took out of the first one.
        let requests = 2 * (at as i64 + 1);
        let sent_less = &status["annuity"]["removed_tokens_sent"];
        let wanted = requests * removed as i64 + (requests + 1) * by_rules;
        assert_eq!(sent_less, wanted, "{again}");
    }
    // The proxy adds no change of its own to such an output.
    let sent = &received.lock().unwrap()[6];
    for text in [closing(40, 6607), closing(30, 5000), closing(count(&long), 61_766)] {
        assert!(sent.3.windows(text.len()).any(|w| w == text.as_bytes()), "{text}");
    }
}

#[test]
fn what_argus_wrap_kept_out_of_held_out_conversations_is_in_the_total_too() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    // Without a list of models: Codex passes on 10,000 tokens of an output.
    cfg.codex_home = Some(dir.path().join("codex"));
    let agent = plain_agent();
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let response = agent
        .post(format!("http://{}/argus/api/settings", s.addr))
        .header("content-type", "application/json")
        .send(json!({ "holdout_share": 1.0 }).to_string())
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let mut body = request_body(Path::new("/somewhere/else"), "conv-held", "what changed?");
    send_to(&agent, s.addr, &body);
    let closing = argus_proxy::wrapped::line("one line per commit", 40, 6607, None);
    push_call(&mut body, "c2", "git log -20", &format!("6dab0229 one\n{closing}\n"));
    for requests in 1..3 {
        send_to(&agent, s.addr, &body);
        let status = status_of(&agent, s.addr);
        assert_eq!(status["sessions"][0]["mode"], "proxy-holdout");
        // No rule changed anything: the wrapper alone did, before the request was made.
        assert_eq!(status["annuity"]["removed_tokens_sent"], requests * 6_567);
        assert_eq!(status["annuity"]["added_tokens_sent"], 0);
        assert_eq!(status["wrapped"]["commands"], 1);
    }
}

/// What `script` prints with the function `name` of the page in front of it; `None` when
/// node is not installed.
fn run_of_page(page: &str, name: &str, script: &str) -> Option<String> {
    let from = page.find(&format!("function {name}(")).expect(name);
    let code = &page[from..from + page[from..].find("\n\n").unwrap()];
    let Ok(output) = std::process::Command::new("node")
        .args(["-e", &format!("{code}\n{script}")])
        .output()
    else {
        eprintln!("node is not installed: {name} was not run");
        return None;
    };
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Some(String::from_utf8(output.stdout).unwrap())
}

#[test]
fn a_mention_link_in_a_task_is_shown_by_its_label_only() {
    let page = String::from_utf8(start().get("/").1).unwrap();
    let out = run_of_page(
        &page,
        "clean_task",
        "process.stdout.write(clean_task('use [$figma](/p/SKILL.md) and [@T](thread://1), keep [a link](http://x) and [$a$&](q)'));",
    );
    if let Some(out) = out {
        assert_eq!(out, "use $figma and @T, keep [a link](http://x) and $a$&");
    }
    for place in ["clean_task(x.task)", "clean_task(l.task)", "clean_task(c.task)"] {
        assert!(page.contains(place), "{place}");
    }
}

#[test]
fn the_page_tells_thinking_that_was_left_out_from_what_a_new_turn_leaves_out() {
    let page = include_str!("../src/ui.html");
    let withheld = "{items: 1240, reasons: {prefix_mismatch: 1, user_mismatch: 2, turn_boundary: 1237}}";
    let script = format!(
        "process.stdout.write([{withheld}, {{items: 2}}, {{items: 5, reasons: {{turn_boundary: 5}}}}, undefined, null]\n\
         .map(left_out).join('|'));"
    );
    if let Some(counts) = run_of_page(page, "left_out", &script) {
        assert_eq!(counts, "3|2|0|0|0");
    }
    let script = format!(
        "var n = v => v.toLocaleString('en-US'), times = v => n(v) + ' times';\n\
         process.stdout.write([{withheld}, {{items: 2}}].map(left_out_words).join('|'));"
    );
    if let Some(words) = run_of_page(page, "left_out_words", &script) {
        assert_eq!(
            words,
            "1,240 times: the conversation before it had changed (1); user mismatch (2); \
             a new turn had begun, which is normal (1,237)|2 times"
        );
    }
}

#[test]
fn the_page_shows_what_the_map_did_to_thinking_where_it_was_counted() {
    let page = include_str!("../src/ui.html");
    let effect = |metric: &str| format!("{{metric: '{metric}', difference: -1200.4, low: -2000.6, high: -399.5}}");
    let rows = |metrics: &[&str]| {
        let effects: Vec<String> = metrics.iter().map(|metric| effect(metric)).collect();
        let script = format!(
            "var n = v => v.toLocaleString('en-US'), arm = {{windows: 20, find_calls: 5, find_tokens: 900}};\n\
             process.stdout.write(map_rows({{trial: {{with: arm, without: arm, effects: [{}]}}}}).join('').replace(/<[^>]*>+/g, '|'));",
            effects.join(", ")
        );
        run_of_page(page, "map_rows", &script)
    };
    if let Some(rows) = rows(&["find_calls", "find_tokens", "net_tokens", "reasoning_tokens"]) {
        assert!(
            rows.contains("|Difference in thinking||–||-1,200 (-2,001 to -399)|"),
            "{rows}"
        );
    }
    if let Some(rows) = rows(&["find_calls", "find_tokens", "net_tokens"]) {
        assert!(
            rows.contains("The map's own tokens counted") && !rows.contains("thinking"),
            "{rows}"
        );
    }
}

#[test]
fn the_page_offers_the_limit_that_is_set_also_when_it_is_another() {
    let page = include_str!("../src/ui.html");
    let drawn = |limit: &str| {
        let script = format!(
            "var box = {{}}, $ = () => box, n = v => v.toLocaleString('en-US');\nshow_limit({limit});\n\
             const names = box.innerHTML.match(/>[^<]+</g).map(name => name.slice(1, -1));\n\
             process.stdout.write([box.value, ...names].join('|'));"
        );
        run_of_page(page, "show_limit", &script)
    };
    let listed = "Leave it to Codex|120,000 tokens|150,000 tokens|200,000 tokens|250,000 tokens";
    for (limit, names) in [
        ("150000", format!("150000|{listed}")),
        ("0", format!("0|{listed}")),
        (
            "180000",
            format!("180000|{}", listed.replace("|200,000", "|180,000 tokens|200,000")),
        ),
        ("1000000", format!("1000000|{listed}|1,000,000 tokens")),
    ] {
        if let Some(out) = drawn(limit) {
            assert_eq!(out, names);
        }
    }
}

#[test]
fn the_compaction_estimate_endpoint_is_a_get_that_changes_nothing_and_is_cached_until_a_rollout_changes() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    let day = home.join("sessions/2026/07/20");
    std::fs::create_dir_all(&day).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home.clone());
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let agent = plain_agent();
    let get = || -> Value {
        serde_json::from_slice(
            &agent
                .get(format!("http://{}/argus/api/compact-whatif", s.addr))
                .call()
                .unwrap()
                .into_body()
                .read_to_vec()
                .unwrap(),
        )
        .unwrap()
    };
    let first = get();
    assert_eq!(first["sessions"].as_array().map(Vec::len), Some(0));
    let caveat = first["caveats"][0].as_str().unwrap();
    assert!(
        caveat.contains("\"Codex compacts at\" in Argus's Settings") && caveat.contains("with an API key"),
        "{caveat}"
    );
    let second = get();
    assert_eq!(
        first["generated_at"], second["generated_at"],
        "cached while no rollout changed"
    );
    assert!(
        !home.join("config.toml").exists(),
        "nothing is written to the agent home"
    );
    // A POST is not an endpoint.
    let post = agent
        .post(format!("http://{}/argus/api/compact-whatif", s.addr))
        .header("content-type", "application/json")
        .send("{}")
        .unwrap();
    assert_eq!(post.status().as_u16(), 400);
    // A rollout appears: the answer is made again.
    std::fs::write(
        day.join("rollout-2026-07-20T00-00-00-a.jsonl"),
        format!(
            "{}\n",
            json!({ "type": "session_meta", "payload": { "id": "a", "source": "cli" } })
        ),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let third = get();
    assert!(third["generated_at"].as_i64() >= first["generated_at"].as_i64());
    assert!(third["rollouts_read"].as_u64().is_some());
}

#[test]
fn the_trim_estimate_endpoint_is_a_get_that_lists_the_policies_and_writes_nothing() {
    let (port, _received) = provider();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let home = dir.path().join("codex");
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let mut cfg = config(dir.path(), &work.canonicalize().unwrap().join("shop"), port);
    cfg.codex_home = Some(home.clone());
    let _slot = Slot::take();
    let s = Serving::start(Daemon::open(cfg).unwrap());
    let agent = plain_agent();
    let v: Value = serde_json::from_slice(
        &agent
            .get(format!("http://{}/argus/api/trim-whatif", s.addr))
            .call()
            .unwrap()
            .into_body()
            .read_to_vec()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v["sessions"].as_array().map(Vec::len), Some(0), "{v}");
    assert_eq!(v["policies"].as_array().map(Vec::len), Some(8), "{v}");
    assert!(v["caveats"][0].as_str().unwrap().contains("not a measured saving"));
    assert_eq!(
        std::fs::read_dir(&home).unwrap().count(),
        1,
        "nothing is written to the agent home"
    );
}

#[test]
fn the_page_has_the_compaction_estimate_block_under_the_long_session_note_and_loads_it_on_open() {
    let page = include_str!("../src/ui.html");
    let note = page.find("id=\"long_note\"").expect("the long-session note");
    let block = page.find("id=\"whatif_box\"").expect("the estimate block");
    assert!(block > note && block - note < 600, "directly under the note");
    assert!(page.contains("<details id=\"whatif_box\""), "collapsed");
    assert!(
        page.contains("api('compact-whatif')") && page.contains("'toggle'"),
        "one fetch, when opened"
    );
    assert!(
        page.contains("$('whatif_box').hidden = !longList.length"),
        "only when a long session is listed"
    );
    // How to get another limit is told by the caveats of the answer, and by nothing else.
    assert!(page.contains("w.caveats") && !page.contains("model_auto_compact_token_limit"));
}

#[test]
fn the_page_says_when_cached_counts_cover_fewer_input_tokens_and_shows_no_estimate_as_such() {
    let page = include_str!("../src/ui.html");
    assert!(page.contains("b.cached_basis_tokens < b.request_input_tokens"));
    assert!(page.contains("input tokens</span>"));
    assert!(page.contains("c.delta_pct == null ? `At ${n(c.limit)}: no estimate.`"));
}

/// Codex 0.180 waits a second for the names of a server's tools. The first index of the new
/// worktree of an issue takes longer.
#[test]
fn the_graph_tools_are_named_before_the_graph_of_a_new_worktree_is_there() {
    let r = start_tuned(
        provider(),
        |_| {},
        |cfg| cfg.workspaces.push(cfg.data_dir.canonicalize().unwrap()),
    );
    let root = r.dir.path().canonicalize().unwrap().join("data/worktrees/shop/1-new");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    for n in 0..600 {
        let text = format!("def part_{n}(x):\n    return x + {n}\n");
        std::fs::write(root.join(format!("part_{n}.py")), text).unwrap();
    }
    let ask = |method: &str, params: Value| -> Value {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let path = format!("/mcp?repo={}", root.display());
        let (status, _, answer) = r.post(
            &path,
            message.to_string().as_bytes(),
            &[("content-type", "application/json")],
        );
        assert_eq!(status, 200);
        serde_json::from_slice::<Value>(&answer).unwrap()["result"].take()
    };
    let is_ready = || {
        let status = r.json("/argus/api/status");
        let mut repos = status["repos"].as_array().unwrap().iter();
        repos.any(|repo| repo["root"] == json!(root) && repo["state"] == "ready")
    };
    ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
    let named = ask("tools/list", json!({}));
    assert!(named["tools"].as_array().unwrap().len() > 3, "{named}");
    assert!(!is_ready(), "the answers waited for the graph");
    // It is made meanwhile, for the first call.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !is_ready() {
        assert!(Instant::now() < deadline, "nobody indexes it");
        std::thread::sleep(Duration::from_millis(50));
    }
    let found = ask(
        "tools/call",
        json!({ "name": "search_symbols", "arguments": { "query": "part_77" } }),
    );
    let found = found["content"][0]["text"].as_str().unwrap();
    assert!(found.contains("part_77"), "{found}");
}

#[test]
fn a_graph_tool_call_is_answered_whatever_its_shape_and_from_the_folder_it_names() {
    let r = start();
    let other = r.add_beside("billing", "invoices.py", INVOICES);
    // The newest request someone typed came from the shop.
    r.send_with(&request_body(&r.repo.join("orders_api"), "fg-shop", ABOUT_ROUTES), &[]);

    let post = |path: &str, session: Option<&str>, message: Value| -> (Vec<(String, String)>, Value) {
        let mut headers = vec![
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
        ];
        if let Some(id) = session {
            headers.push(("mcp-session-id", id));
        }
        let (status, headers, body) = r.post(path, message.to_string().as_bytes(), &headers);
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        (headers, serde_json::from_slice(&body).unwrap())
    };
    let call = |path: &str, session: Option<&str>, name: &str, arguments: Value| -> (String, bool) {
        let (_, answer) = post(
            path,
            session,
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": arguments } }),
        );
        let result = &answer["result"];
        (
            result["content"][0]["text"].as_str().unwrap_or("").to_string(),
            result["isError"].as_bool().unwrap_or(true),
        )
    };
    let (headers, _) = post(
        "/mcp",
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
    );
    let session = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("mcp-session-id"))
        .map(|(_, v)| v.clone())
        .expect("a session id");
    let session = Some(session.as_str());

    // Other names for the argument, the server's name in front of the
    // tool's, the arguments as a JSON string: answered, not failed.
    let (text, err) = call(
        "/mcp",
        session,
        "local_graph.analyze_change_impact",
        json!({ "file": "orders_api/repo.py" }),
    );
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    let (text, err) = call(
        "/mcp",
        session,
        "search_code_context",
        json!("{\"query\":\"where is create_order\"}"),
    );
    assert!(!err && text.contains("orders_api"), "{text}");
    let (text, err) = call("/mcp", session, "analyze_change_impact", json!({ "budget": 900 }));
    assert!(!err && text.contains("needs `target`"), "{text}");

    // A file named by its absolute path decides the folder for that call.
    // The session's later calls go by the working folder again: one look at
    // a file of another folder does not move the session there.
    let (text, err) = call(
        "/mcp",
        session,
        "get_file_outline",
        json!({ "path": other.join("invoices.py").to_string_lossy() }),
    );
    assert!(!err && text.starts_with("invoices.py: "), "{text}");
    let (text, err) = call("/mcp", session, "search_symbols", json!({ "name": "total_due" }));
    assert!(!err && !text.contains("invoices.total_due"), "{text}");
    let (text, err) = call(
        "/mcp",
        session,
        "analyze_change_impact",
        json!({ "target": "orders_api/routes.py" }),
    );
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    // A session that named no file is answered for the newest request's folder.
    let (text, err) = call("/mcp", None, "analyze_change_impact", json!({ "target": "total_due" }));
    assert!(
        !err && text.contains(&format!("Nothing in the graph of {}", r.repo.display())),
        "{text}"
    );

    // A folder that is not indexed is an answer that names it.
    let (text, err) = call(
        "/mcp?repo=/nowhere/at/all",
        session,
        "search_symbols",
        json!({ "query": "x" }),
    );
    assert!(
        !err && text.starts_with("No indexed folder holds /nowhere/at/all"),
        "{text}"
    );
    // An empty batch and an optional method are answered at once.
    let (_, answer) = post("/mcp", session, json!([]));
    assert_eq!(answer["error"]["code"], -32600, "{answer}");
    let (_, answer) = post(
        "/mcp",
        Some("a-session-of-before-a-restart"),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/templates/list" }),
    );
    assert_eq!(answer["result"]["resourceTemplates"], json!([]), "{answer}");

    // The status page lists the calls: tool, time, the shape of the
    // arguments (never their values) and how each ended.
    let status = r.json("/argus/api/status");
    let calls = status["graph_calls"].as_array().unwrap();
    assert_eq!(calls.len(), 8, "{calls:?}");
    assert_eq!(calls[0]["tool"], "analyze_change_impact");
    assert_eq!(calls[0]["arguments"], "file: string");
    assert_eq!(calls[0]["outcome"], "answered");
    assert_eq!(calls[0]["folder"], r.repo.to_string_lossy().as_ref());
    assert_eq!(calls[3]["folder"], other.to_string_lossy().as_ref());
    assert!(calls
        .iter()
        .all(|c| c["seconds"].is_number() && c["waited"].is_number()));
    assert!(!status.to_string().contains("where is create_order"));
}

/// A graph tool call as Codex sends it, over a connection that all threads
/// share: its `_meta` says which one asks. The text of the answer.
fn asks_the_graph(r: &Running, thread: Option<&str>, tool: &str, arguments: Value) -> String {
    let meta = thread.map(|thread| json!({ "callId": "call_1", "threadId": thread }));
    calls_the_graph(r, meta, tool, arguments)
}

/// [`asks_the_graph`] with this `_meta`.
fn calls_the_graph(r: &Running, meta: Option<Value>, tool: &str, arguments: Value) -> String {
    let mut params = json!({ "name": tool, "arguments": arguments });
    if let Some(meta) = meta {
        params["_meta"] = meta;
    }
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
    let headers = [("content-type", "application/json"), ("mcp-session-id", "shared")];
    let (status, _, body) = r.post("/mcp", message.to_string().as_bytes(), &headers);
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    answer["result"]["content"][0]["text"].as_str().unwrap().to_string()
}

/// The other project of [`Running::add_beside`].
const INVOICES: &str = "def total_due(invoice):\n    return invoice.amount\n";

#[test]
fn a_conversation_that_moves_to_another_folder_gets_the_code_of_that_one() {
    let r = start();
    let billing = r.add_beside("billing", "invoices.py", INVOICES);
    let mut items = vec![at(&r.repo.join("orders_api")), user(ABOUT_ROUTES)];
    let first = r.forwarded(&asking("moves", &items), &[]);
    let found = |items: &[Value]| {
        let pack = items.iter().rfind(|item| is_pack(item)).expect("code from the graph");
        text_of(pack).to_string()
    };
    assert!(found(&first).contains("def create_order"), "{first:?}");
    // As Codex does it: where it is now stands before the next message, and no word of before.
    items.extend([
        answer("Done."),
        at(&billing),
        user("total_due must round to whole cents"),
    ]);
    let second = r.forwarded(&asking("moves", &items), &[]);
    assert_extends(&second, &first);
    assert!(found(&second).contains("def total_due"), "{second:?}");
    let search = |name: &str| asks_the_graph(&r, Some("moves"), "search_symbols", json!({ "query": name }));
    assert!(search("total_due").contains("invoices.py"));
    assert!(search("create_order").contains("No symbol matches"));
}

#[test]
fn each_conversation_is_answered_from_the_project_it_works_in() {
    let r = start();
    let billing = r.add_beside("billing", "invoices.py", INVOICES);
    let both = r.repo.parent().unwrap().canonicalize().unwrap();
    // Both at work at once, the one in billing asked last.
    r.send_with(&request_body(&r.repo.join("orders_api"), "in-shop", ABOUT_ROUTES), &[]);
    r.send_with(&request_body(&billing, "in-billing", "round what is due"), &[]);
    let finds = |meta: Value, name: &str| {
        let text = calls_the_graph(&r, Some(meta), "search_symbols", json!({ "query": name }));
        !text.contains("No symbol matches") && text.contains(name)
    };
    let by = |thread: &str| json!({ "callId": "call_1", "threadId": thread });
    let in_script = |thread: &str| json!({ "callId": "exec-0f8b0a52-7d0e", "threadId": thread });
    // One whose requests Argus has not seen: Codex names its git repository.
    let unseen = |root: &Path| {
        let roots = json!({ root.to_str().unwrap(): { "has_changes": false } });
        json!({ "callId": "call_1", "threadId": "unseen", "x-codex-turn-metadata": { "workspaces": roots } })
    };
    for (meta, here, there) in [
        (by("in-shop"), "create_order", "total_due"),
        (by("in-billing"), "total_due", "create_order"),
        (in_script("in-shop"), "create_order", "total_due"),
        (in_script("in-billing"), "total_due", "create_order"),
        (unseen(&r.repo), "create_order", "total_due"),
        (unseen(&billing), "total_due", "create_order"),
    ] {
        assert!(finds(meta.clone(), here) && !finds(meta.clone(), there), "{meta}");
    }
    // Relative paths are those of its own folder too.
    let outline = asks_the_graph(&r, Some("in-shop"), "get_file_outline", json!({ "path": "routes.py" }));
    assert!(outline.starts_with("orders_api/routes.py: "), "{outline}");
    // A fact is kept in its own project.
    let fact = json!({ "text": "Orders are rounded to whole cents.", "kind": "decision" });
    let kept = asks_the_graph(&r, Some("in-shop"), "retain_memory", fact);
    assert!(!kept.contains("No indexed folder"), "{kept}");
    let recalled = |thread: &str| {
        let text = asks_the_graph(
            &r,
            Some(thread),
            "recall_memory",
            json!({ "query": "rounded to whole cents" }),
        );
        text.contains("whole cents.")
    };
    assert!(recalled("in-shop") && !recalled("in-billing"));

    // Where no graph is, another project is no answer.
    let text = calls_the_graph(
        &r,
        Some(unseen(Path::new("/nowhere/at/all"))),
        "search_symbols",
        json!({ "query": "create_order" }),
    );
    // None comes by itself for a folder in no git repository.
    let none = "No indexed folder holds /nowhere/at/all, so the graph has no answer. It gets a graph only when";
    assert!(text.starts_with(none), "{text}");
    // Nor is it for one that Argus knows nothing of, and its facts are not kept there.
    let fact = json!({ "text": "Nobody rounds anything here.", "kind": "decision" });
    for (tool, arguments) in [
        ("search_symbols", json!({ "query": "total_due" })),
        ("retain_memory", fact),
    ] {
        let text = asks_the_graph(&r, Some("stranger"), tool, arguments);
        assert!(
            text.starts_with("It is not known here where you work, so the graph has no answer."),
            "{text}"
        );
    }
    // One that works above both is told which of them an answer is about. The one last worked in
    // is a guess, and nothing is kept there for it.
    r.send_with(&request_body(&both, "above", "compare the two"), &[]);
    let of_billing = format!(
        "note: this answer is about {}, one of the folders in {}. ",
        billing.canonicalize().unwrap().display(),
        both.display()
    );
    let above = |tool: &str, arguments: Value| asks_the_graph(&r, Some("above"), tool, arguments);
    let text = above("search_symbols", json!({ "query": "total_due" }));
    assert!(
        text.starts_with(&of_billing) && text.contains("invoices.total_due"),
        "{text}"
    );
    let fact = json!({ "text": "Invoices have no tax.", "kind": "decision" });
    let text = above("retain_memory", fact.clone());
    assert!(text.starts_with("Not stored: "), "{text}");
    // It goes on in the one it named a file of, whoever asked last.
    let file = billing.join("invoices.py");
    let text = above("get_file_outline", json!({ "path": file.to_string_lossy() }));
    assert!(text.starts_with("invoices.py: "), "{text}");
    r.send_with(&request_body(&r.repo, "in-shop", ABOUT_ROUTES), &[]);
    assert!(finds(by("in-shop"), "create_order"));
    let text = above("search_symbols", json!({ "query": "invoices" }));
    assert!(text.starts_with(&of_billing), "{text}");
    let text = above("retain_memory", fact);
    assert!(text.starts_with(&of_billing) && text.contains("\nstored"), "{text}");
    let text = asks_the_graph(&r, Some("in-billing"), "recall_memory", json!({ "query": "tax" }));
    assert!(text.contains("Invoices have no tax."), "{text}");
}

#[test]
fn a_graph_tool_points_only_to_an_answer_that_is_still_in_the_conversation() {
    // Both kinds of pointer: to a whole answer, and to source shown before.
    let whole = |r: &Running, thread: Option<&str>| {
        let ask = |tool: &str, arguments: Value| {
            let text = asks_the_graph(r, thread, tool, arguments);
            // A thread that Argus has not seen is told first which folder the answer is about.
            match text.split_once('\n') {
                Some((note, answer)) if note.starts_with("note: this answer is about") => answer.to_string(),
                _ => text,
            }
        };
        let impact = ask("analyze_change_impact", json!({ "target": "insert_order" }));
        let source = ask("get_relevant_source", json!({ "symbols": ["insert_order"] }));
        assert!(
            impact.starts_with("# Impact of changing") || impact.starts_with("Same answer as call"),
            "{impact}"
        );
        assert!(
            source.contains("def insert_order") || source.contains("(source returned earlier in this session"),
            "{source}"
        );
        [
            impact.starts_with("# Impact of changing"),
            source.contains("def insert_order"),
        ]
    };
    const WHOLE: [bool; 2] = [true; 2];
    const POINTED: [bool; 2] = [false; 2];
    let (r, cfg) = with_notes(provider(), &json!({}));
    r.add_repo();
    let main = Some("conv-g");
    // Who does not say who asks, and a thread Argus has not seen: every time.
    for thread in [None, main, None, main] {
        assert_eq!(whole(&r, thread), WHOLE, "{thread:?}");
    }
    let mut items = vec![at(&r.repo), user("please help me")];
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!(whole(&r, main), WHOLE);
    items.extend(some_work());
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!(whole(&r, main), POINTED, "the history only grew");
    // A sub-agent on the same connection never saw them.
    let agent = [("thread-id", "agent-g"), ("x-openai-subagent", "collab_spawn")];
    r.forwarded(&turn_in(&r, "conv-g", &[user("read the mailer")]), &agent);
    assert_eq!(whole(&r, Some("agent-g")), WHOLE);
    assert_eq!(whole(&r, main), WHOLE, "asked again after a pointer");

    // The compaction: its own request still has everything, the next has not.
    let mut asks = items.clone();
    asks.push(user("You are performing a context checkpoint compaction."));
    let mut request = asking("conv-g", &asks);
    request["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    r.forwarded(&request, &[]);
    let mut items = vec![user("please help me"), at(&r.repo), summary("Half done.")];
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!(whole(&r, main), WHOLE);
    items.extend(some_work());
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!(whole(&r, main), POINTED);

    // A rollback leaves a history that starts like the one before.
    items.truncate(3);
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!(whole(&r, main), WHOLE);
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    for _ in 0..2 {
        assert_eq!(whole(&r, main), WHOLE, "not seen since the restart");
    }
    r.forwarded(&asking("conv-g", &items), &[]);
    assert_eq!([whole(&r, main), whole(&r, main)], [WHOLE, POINTED]);
}

#[test]
fn a_changed_file_is_indexed_beside_the_calls_when_the_wait_for_it_is_short() {
    // No wait at all for the index: every call answers from the graph as it is.
    let r = start_tuned(provider(), |_| {}, |cfg| cfg.refresh_wait = Duration::ZERO);
    r.add_repo();
    let call = |name: &str, arguments: Value| -> (String, bool) {
        let (status, _, body) = r.post(
            "/mcp",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } })
                .to_string()
                .as_bytes(),
            &[("content-type", "application/json")],
        );
        assert_eq!(status, 200);
        let answer: Value = serde_json::from_slice(&body).unwrap();
        (
            answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
            answer["result"]["isError"].as_bool().unwrap_or(true),
        )
    };
    let (text, err) = call("search_symbols", json!({ "query": "quibble_zephyr" }));
    assert!(!err && !text.contains("orders_api.routes.quibble_zephyr"), "{text}");
    let file = r.repo.join("orders_api/routes.py");
    let mut source = std::fs::read_to_string(&file).unwrap();
    source.push_str("\n\ndef quibble_zephyr(order_id):\n    return find_order(order_id)\n");
    std::fs::write(&file, source).unwrap();
    // The index catches up in the background; no call fails or waits for it,
    // and the status page answers meanwhile.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let started = Instant::now();
        let (text, err) = call("search_symbols", json!({ "query": "quibble_zephyr" }));
        assert!(!err, "{text}");
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
        assert_eq!(r.json("/argus/api/status")["repos"][0]["state"], "ready");
        if text.contains("orders_api.routes.quibble_zephyr") {
            break;
        }
        assert!(Instant::now() < deadline, "never indexed: {text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ---- notes: the working map, the batch line, and the windows -----------------------

const MAP_LINE: &str = "Where the work stood before the summary above";
const BATCH: &str = "Read several things in one step:";
const FOCUS: &str = "Go by what the tools have shown:";

/// A daemon as installed, without the prompt enhancer and with nothing that a
/// coin decides unless `settings` ask for it, and its configuration to open it
/// again with.
fn with_notes(provider: (u16, Received), settings: &Value) -> (Running, Config) {
    let mut cfg = None;
    let r = start_tuned(
        provider,
        |_| {},
        |c| {
            c.untouched_copies = true;
            cfg = Some(c.clone());
        },
    );
    r.api(
        "/argus/api/settings",
        &json!({ "working_map": "shadow", "focus_line": "off" }),
    );
    r.api("/argus/api/settings", settings);
    (r, cfg.unwrap())
}

impl Running {
    /// Stop the daemon and let `between` work on its closed data folder, then
    /// open it again.
    fn restarted(self, cfg: &Config, between: impl FnOnce(&Store)) -> Running {
        let Running {
            received,
            agent,
            repo,
            serving,
            dir,
            _slot,
            ..
        } = self;
        drop(serving);
        between(&Store::open(&cfg.data_dir.join("usage.lbug")).unwrap());
        let serving = Serving::start(Daemon::open(cfg.clone()).unwrap());
        Running {
            base: format!("http://{}", serving.addr),
            received,
            agent,
            repo,
            serving,
            dir,
            _slot,
        }
    }
}

/// The stored record of a conversation.
fn monitor_of(store: &Store, conversation: &str) -> Value {
    let record = store
        .get_usage(&argus_core::stable_id(&["session", conversation]))
        .unwrap()
        .unwrap_or_else(|| panic!("no record of {conversation}"));
    serde_json::from_str(&record.monitor).unwrap()
}

fn at(cwd: &Path) -> Value {
    user(&format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        cwd.display()
    ))
}

fn summary(text: &str) -> Value {
    user(&format!("Another language model started to solve this problem and produced a summary of its thinking process. Here is the summary:\n{text}"))
}

/// A request with these input items.
fn asking(conversation: &str, items: &[Value]) -> Value {
    json!({ "model": "gpt-test", "prompt_cache_key": conversation, "instructions": "You are a coding agent.", "input": items, "stream": true })
}

fn shell(id: &str, command: &str, output: &str) -> [Value; 2] {
    [
        json!({ "type": "function_call", "name": "shell", "call_id": id, "arguments": json!({ "command": ["bash", "-lc", command] }).to_string() }),
        json!({ "type": "function_call_output", "call_id": id, "output": format!("Exit code: 0\nWall time: 0.1 seconds\nOutput:\n{output}\n") }),
    ]
}

/// Work in the fixture repository a map can be made of.
fn some_work() -> Vec<Value> {
    [
        shell("n1", "sed -n '1,24p' orders_api/routes.py", "routes"),
        shell("n2", "sed -n '13,27p' orders_api/repo.py", "repo"),
    ]
    .concat()
}

fn says(items: &[Value], what: &str) -> usize {
    items
        .iter()
        .filter(|i| i["content"][0]["text"].as_str().is_some_and(|t| t.contains(what)))
        .count()
}

#[test]
fn notes_keep_every_byte_over_many_requests_and_restarts() {
    let (r, cfg) = with_notes(
        provider(),
        &json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on" }),
    );
    r.add_repo();
    // The first message gets a pack, and the lines behind it.
    let mut items = vec![at(&r.repo), user(ABOUT_ROUTES)];
    let first = r.forwarded(&asking("conv-n", &items), &[]);
    assert_eq!(first.len(), 4, "{first:?}");
    assert_eq!((&first[0], &first[1]), (&items[0], &items[1]));
    assert!(text_of(&first[2]).starts_with("<argus_context>") && text_of(&first[3]).starts_with("<argus_context>"));
    assert_eq!(first[3]["role"], "user");
    for line in [BATCH, FOCUS] {
        assert_eq!((says(&first[2..3], line), says(&first[3..], line)), (0, 1), "{line}");
    }
    let mut last = first;
    let more = |r: &Running, items: &mut Vec<Value>, last: &mut Vec<Value>, with: &[Value]| {
        items.extend_from_slice(with);
        let sent = r.forwarded(&asking("conv-n", items), &[]);
        assert_extends(&sent, last);
        assert_eq!(sent.len(), last.len() + with.len());
        *last = sent;
    };
    more(&r, &mut items, &mut last, &some_work());
    more(&r, &mut items, &mut last, &shell("n3", "ls", "a"));
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    more(&r, &mut items, &mut last, &shell("n4", "ls orders_api", "a"));
    more(&r, &mut items, &mut last, &shell("n5", "git status", "clean"));

    // Codex asks for the summary: the same bytes and its prompt, nothing else.
    let mut asks = items.clone();
    asks.push(user("You are performing a context checkpoint compaction."));
    let mut request = asking("conv-n", &asks);
    request["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
    let sent = r.forwarded(&request, &[]);
    assert_extends(&sent, &last);
    assert_eq!(sent.len(), last.len() + 1);

    // The compaction: the old lines are gone with the cache, the map and the
    // lines stand in one note right behind the summary.
    let mut items = vec![user(ABOUT_ROUTES), at(&r.repo), summary("Half done.")];
    let sent = r.forwarded(&asking("conv-n", &items), &[]);
    assert_eq!((says(&sent, MAP_LINE), says(&sent, BATCH)), (1, 1), "{sent:?}");
    let note = sent.last().unwrap();
    assert_eq!((&sent[sent.len() - 2], &note["role"]), (&items[2], &json!("developer")));
    for text in ["orders_api/repo.py", BATCH, FOCUS] {
        assert!(text_of(note).contains(text), "{text}: {note}");
    }
    let mut last = sent;
    more(
        &r,
        &mut items,
        &mut last,
        &shell("n6", "cat orders_api/repo.py", "the file"),
    );
    more(&r, &mut items, &mut last, &shell("n7", "rg -n find_order", "a match"));
    assert_eq!(breaks(&r).0, 0);
    // After a restart the settings and the graph say nothing about old items.
    let r = r.restarted(&cfg, |store| {
        let m = monitor_of(store, "conv-n");
        assert_eq!(
            json!([
                m["batch_lines"],
                m["focus_lines"],
                m["maps_added"],
                m["maps_would_add"],
                m["typed_messages"]
            ]),
            json!([2, 2, 1, 0, 1]),
            "{m}"
        );
        assert_eq!((&m["batch_arm"], m.get("focus_arm")), (&Value::Null, None));
        assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(m["family"].as_str().unwrap().len(), 12);
        assert!(m["note_tokens"].as_u64().unwrap() > 150, "{m}");
        let [w] = &m["windows"].as_array().unwrap()[..] else {
            panic!("{m}")
        };
        assert_eq!(
            json!([
                w["arm"],
                w["sent"],
                w["map_files"],
                w["requests"],
                w["again_calls"],
                w["again_named"],
                w["search_calls"],
                w["input"],
                w["cached"],
                w["output"],
                w["reasoning"],
                w["closed"]
            ]),
            json!([null, true, 2, 3, 1, 1, 1, 3600, 3000, 900, 750, false]),
            "{w}"
        );
        assert_eq!(m["ledger"]["notes"].as_array().unwrap().len(), 2);
    });
    r.api(
        "/argus/api/settings",
        &json!({ "working_map": "off", "batch_reads": "off", "focus_line": "off", "inject_context": false }),
    );
    more(&r, &mut items, &mut last, &shell("n8", "ls", "a"));
    more(&r, &mut items, &mut last, &[answer("Done."), user("thanks")]);
    assert_eq!(breaks(&r).0, 0);
}

/// What Codex wrote is in the files, and the graph reads them again by itself.
#[test]
fn a_map_names_what_was_made_before_an_earlier_summary_also_after_a_restart() {
    let (r, cfg) = with_notes(provider(), &json!({ "working_map": "on" }));
    r.add_repo();
    let component = "export function RefundSheet() {\n  return null;\n}\n";
    let table = "CREATE TABLE refunds (\n  id INTEGER PRIMARY KEY\n);\n";
    let mut items = vec![at(&r.repo), user("please help me")];
    r.forwarded(&asking("conv-made", &items), &[]);
    for (id, path, text) in [
        ("m1", "web_gateway/src/RefundSheet.tsx", component),
        ("m2", "db/refunds.sql", table),
    ] {
        let file = r.repo.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        let lines: String = text.lines().map(|line| format!("+{line}\n")).collect();
        let patch = format!("*** Begin Patch\n*** Add File: {path}\n{lines}*** End Patch");
        items.push(json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": id, "input": patch }));
        items.push(json!({ "type": "custom_tool_call_output", "call_id": id, "output": "Done!" }));
        r.forwarded(&asking("conv-made", &items), &[]);
    }
    // A summary takes longer than this, after which the files are looked at again.
    std::thread::sleep(Duration::from_millis(400));
    let made = "- db/refunds.sql (changed): table refunds 1-3\n\
                - web_gateway/src/RefundSheet.tsx (changed): RefundSheet 1-3\n";
    let mut items = vec![user("please help me"), at(&r.repo), summary("Half done.")];
    let sent = r.forwarded(&asking("conv-made", &items), &[]);
    assert!(text_of(&sent[3]).contains(made), "{}", sent[3]);
    items.extend(some_work());
    let last = r.forwarded(&asking("conv-made", &items), &[]);

    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    assert_eq!(r.forwarded(&asking("conv-made", &items), &[]), last);
    let items = [user("please help me"), at(&r.repo), summary("More is done.")];
    let sent = r.forwarded(&asking("conv-made", &items), &[]);
    let map = text_of(&sent[3]);
    assert!(map.contains(made) && map.contains("- orders_api/repo.py: "), "{map}");
    assert_eq!(breaks(&r).0, 0);
}

#[test]
fn a_refused_note_is_sent_again_without_it_and_counts_nothing_twice() {
    let refuses = Box::new(|_: &str, body: &[u8], _: usize| {
        let body = String::from_utf8_lossy(body);
        if body.contains(MAP_LINE) || body.contains(BATCH) {
            (400, REFUSAL.to_string())
        } else {
            (200, STREAM.to_string())
        }
    });
    let (r, cfg) = with_notes(
        provider_with(refuses),
        &json!({ "working_map": "on", "batch_reads": "on" }),
    );
    r.add_repo();
    let task = "please help me";
    let mut items = vec![at(&r.repo), user(task)];
    let sent = r.forwarded(&asking("conv-x", &items), &[]);
    assert_eq!(sent, items, "the retry goes out as the client sent it");
    assert_eq!(r.sent().len(), 2);
    items.extend(some_work());
    assert_eq!(r.forwarded(&asking("conv-x", &items), &[]), items);
    assert_eq!(r.sent().len(), 3, "no second try needed");
    let mut items = vec![user(task), at(&r.repo), summary("Half done.")];
    assert_eq!(r.forwarded(&asking("conv-x", &items), &[]), items);
    assert_eq!(r.sent().len(), 5);
    items.extend(shell("x1", "cat orders_api/repo.py", "the file"));
    assert_eq!(r.forwarded(&asking("conv-x", &items), &[]), items);
    assert_eq!((r.sent().len(), breaks(&r).0), (6, 0));
    r.restarted(&cfg, |store| {
        let m = monitor_of(store, "conv-x");
        assert_eq!(
            json!([
                m["typed_messages"],
                m["batch_lines"],
                m["note_tokens"],
                m["maps_added"],
                m["maps_would_add"]
            ]),
            json!([1, 0, 0, 0, 1]),
            "{m}"
        );
        let [w] = &m["windows"].as_array().unwrap()[..] else {
            panic!("{m}")
        };
        assert_eq!(
            json!([w["sent"], w["requests"], w["again_calls"], w["input"]]),
            json!([false, 2, 1, 2400]),
            "{w}"
        );
    });
}

#[test]
fn a_copy_of_a_conversation_with_notes_goes_out_with_its_parents_bytes() {
    let (r, cfg) = with_notes(
        provider(),
        &json!({ "working_map": "on", "batch_reads": "trial", "focus_line": "trial" }),
    );
    r.add_repo();
    // A parent in the arms that get the lines.
    let start = [at(&r.repo), user("please help me")];
    let (parent, _) = (0..40)
        .map(|i| format!("conv-parent-{i}"))
        .map(|id| (id.clone(), r.forwarded(&asking(&id, &start), &[])))
        .find(|(_, sent)| says(sent, BATCH) == 1 && says(sent, FOCUS) == 1)
        .expect("one of forty");
    let mut items = start.to_vec();
    items.extend(some_work());
    r.forwarded(&asking(&parent, &items), &[]);
    let mut items = vec![user("please help me"), at(&r.repo), summary("Half done.")];
    items.push(answer("The checks are in."));
    let of_parent = r.forwarded(&asking(&parent, &items), &[]);
    assert_eq!([MAP_LINE, BATCH, FOCUS].map(|line| says(&of_parent, line)), [1, 1, 1]);
    items.push(user("now do the same for the mailer"));
    let copy = r.forwarded(&asking("conv-the-copy", &items), &[]);
    assert_extends(&copy, &of_parent);
    items.extend(shell("y1", "ls", "a"));
    assert_extends(&r.forwarded(&asking("conv-the-copy", &items), &[]), &copy);
    assert_eq!(breaks(&r).0, 0);
    r.restarted(&cfg, |store| {
        let (p, c) = (monitor_of(store, &parent), monitor_of(store, "conv-the-copy"));
        assert_eq!((&c["family"], &c["batch_arm"]), (&p["family"], &json!(true)));
        assert_eq!(p["batch_arm"], true);
        assert_eq!((&p["focus_arm"], &c["focus_arm"]), (&json!(true), &json!(true)));
        assert_eq!(
            json!([
                c["note_tokens"],
                c["batch_lines"],
                c["focus_lines"],
                c["typed_messages"],
                c["windows"]
            ]),
            json!([0, 0, 0, 1, []]),
            "{c}"
        );
    });
}

#[test]
fn a_copy_made_after_a_restart_is_known_by_the_name_codex_gives_its_parent() {
    let (r, cfg) = with_notes(
        provider(),
        &json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on" }),
    );
    r.add_repo();
    let named = |field: &str| json!({ field: "conv-parent" }).to_string();
    let (fork, child) = (named("forked_from_thread_id"), named("parent_thread_id"));
    let mut items = vec![at(&r.repo), user(ABOUT_ROUTES)];
    r.forwarded(&asking("conv-parent", &items), &[]);
    items.extend(some_work());
    let before = r.forwarded(&asking("conv-parent", &items), &[]);
    assert_eq!(
        (says(&before, BATCH), before.len()),
        (1, items.len() + 2),
        "a pack and the lines"
    );
    items.push(answer("The checks are in."));

    // A fork after a restart: the pack and the lines stand where they stood.
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    let mut fork_items = items.clone();
    fork_items.push(user("now do the same for the mailer"));
    let asked = opened(asking("conv-fork", &fork_items), "msg_2");
    let copy = r.forwarded(&asked, &[("x-codex-turn-metadata", &fork)]);
    assert_extends(&copy[1..], &before[1..]);
    fork_items.extend(shell("y1", "ls", "a"));
    let more = r.forwarded(&opened(asking("conv-fork", &fork_items), "msg_2"), &[]);
    assert_extends(&more, &copy);

    // The parent's history is compacted, and Argus restarts again: an agent
    // that starts with the history has the map behind the summary.
    assert_extends(&r.forwarded(&asking("conv-parent", &items), &[]), &before);
    let mut items = vec![user(ABOUT_ROUTES), at(&r.repo), summary("Half done.")];
    items.push(answer("Going on."));
    let parent = r.forwarded(&asking("conv-parent", &items), &[]);
    assert_eq!(says(&parent, MAP_LINE), 1);
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    items.push(user("look at the mailer"));
    let asked = opened(asking("conv-child", &items), "msg_9");
    let agent = [
        ("x-openai-subagent", "collab_spawn"),
        ("x-codex-turn-metadata", child.as_str()),
    ];
    let copy = r.forwarded(&asked, &agent);
    assert_extends(&copy[1..], &parent[1..]);
    assert_eq!(breaks(&r).0, 0);
    let copies = &r.json("/argus/api/status")["monitor"]["copies"];
    assert_eq!(copies["from_parent"]["sessions"], 2, "{copies}");

    // Without the name nobody can tell: it goes out as the client has it.
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    let unknown = r.forwarded(&asking("conv-unknown", &items), &[]);
    assert_eq!(unknown[..items.len() - 1], items[..items.len() - 1]);
}

#[test]
fn lines_that_stand_further_up_are_left_out_alike_after_a_restart_and_in_a_copy() {
    let (r, cfg) = with_notes(provider(), &json!({}));
    let file: String = (1..=200)
        .map(|n| format!("    pub fn price_{n}(&self) -> Money {{ self.lines[{n}].price }}\n"))
        .collect();
    let edited = file.replace("self.lines[90].price", "self.lines[90].net");
    let mut items = vec![user("please help me")];
    items.extend(shell("a", "cat src/order.rs", &file));
    r.forwarded(&asking("conv-parent", &items), &[]);
    items.extend(shell("b", "cat src/order.rs src/none.rs", &edited));
    let parent = r.forwarded(&asking("conv-parent", &items), &[]);
    assert_eq!(parent[..4], items[..4]);
    let said = parent[4]["output"].as_str().unwrap();
    let new = said
        .lines()
        .filter(|line| line.contains("pub fn") && !line.starts_with("argus: "));
    assert_eq!(new.collect::<Vec<_>>(), [edited.lines().nth(89).unwrap()], "{said}");

    let r = r.restarted(&cfg, |_| {});
    items.push(answer("The prices are there."));
    let parent_later = r.forwarded(&asking("conv-parent", &items), &[]);
    assert_extends(&parent_later, &parent);
    let r = r.restarted(&cfg, |_| {});
    items.push(user("now do the same for the mailer"));
    let fork = json!({ "forked_from_thread_id": "conv-parent" }).to_string();
    let copy = r.forwarded(&asking("conv-fork", &items), &[("x-codex-turn-metadata", &fork)]);
    assert_extends(&copy, &parent_later);
    assert_eq!(breaks(&r).0, 0);
    let status = r.json("/argus/api/status");
    let rules = status["rules"].as_array().unwrap();
    let rule = rules.iter().find(|rule| rule["id"] == "repeat_lines").unwrap();
    assert_eq!(rule["stats"]["items"], 1, "counted once: {rule}");
}

#[test]
fn nothing_is_added_when_held_out_or_not_asked_for_and_the_map_is_counted() {
    for (settings, sent_by, built) in [
        (json!({ "working_map": "shadow" }), "proxy", 1),
        (json!({ "working_map": "off" }), "proxy", 0),
        (
            json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on", "holdout_share": 1.0 }),
            "proxy-holdout",
            1,
        ),
        (
            json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on", "inject_context": false }),
            "proxy",
            1,
        ),
        // The arm of an `argus ab` run with the features off.
        (
            json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on", "inject_context": false, "shorten_outputs": false, "enhance_prompts": false, "ab_arm": "off" }),
            "proxy",
            1,
        ),
    ] {
        let (r, cfg) = with_notes(provider(), &settings);
        r.add_repo();
        let mut items = vec![at(&r.repo), user("please help me")];
        let untouched = |items: &[Value]| {
            let raw = serde_json::to_vec(&asking("conv-u", items)).unwrap();
            assert_eq!(r.post("/v1/responses", &raw, &CODEX).0, 200);
            assert!(
                r.last().3 == raw,
                "{settings}: {}",
                String::from_utf8_lossy(&r.last().3)
            );
        };
        untouched(&items);
        items.extend(some_work());
        untouched(&items);
        let mut items = vec![at(&r.repo), user("please help me"), summary("Half done.")];
        untouched(&items);
        items.extend(shell("u1", "cat orders_api/repo.py", "the file"));
        untouched(&items);
        r.restarted(&cfg, |store| {
            let m = monitor_of(store, "conv-u");
            assert_eq!(
                json!([
                    m["maps_would_add"],
                    m["maps_added"],
                    m["batch_lines"],
                    m["focus_lines"],
                    m["note_tokens"],
                    m["batch_arm"]
                ]),
                json!([built, 0, 0, 0, 0, null]),
                "{settings}: {m}"
            );
            assert_eq!(m.get("focus_arm"), None, "{settings}");
            let windows = m["windows"].as_array().unwrap();
            assert_eq!(windows.len(), built);
            for w in windows {
                assert_eq!(json!([w["arm"], w["sent"], w["again_named"]]), json!([null, false, 1]));
                assert!(w["map_tokens"].as_u64().unwrap() > 50, "{w}");
            }
            let record = store
                .get_usage(&argus_core::stable_id(&["session", "conv-u"]))
                .unwrap()
                .unwrap();
            assert_eq!(record.mode, sent_by);
        });
    }
}

#[test]
fn the_trials_of_the_lines_put_half_in_each_arm_each_with_its_own_coin() {
    let (r, cfg) = with_notes(provider(), &json!({ "batch_reads": "trial", "focus_line": "trial" }));
    let ids: Vec<String> = (0..60).map(|i| format!("conv-t{i}")).collect();
    let lines = |r: &Running, id: &str, items: &[Value]| {
        let sent = r.forwarded(&turn(id, items), &[]);
        [BATCH, FOCUS].map(|line| says(&sent, line) == 1)
    };
    let typed = [user("please help me")];
    let arms: Vec<[bool; 2]> = ids.iter().map(|id| lines(&r, id, &typed)).collect();
    for line in 0..2 {
        let with = arms.iter().filter(|a| a[line]).count();
        assert!((18..=42).contains(&with), "{with} of 60");
    }
    // What one test does is not mixed up with the other.
    for both in [[false, false], [false, true], [true, false], [true, true]] {
        let n = arms.iter().filter(|a| **a == both).count();
        assert!((5..=25).contains(&n), "{both:?}: {n} of 60");
    }

    // Conversations a line cannot be sent in are in no arm: met with a
    // history, a run of the board, Codex's own requests, told by AGENTS.md.
    let i = arms.iter().position(|a| *a == [true, true]).unwrap();
    let under_way = [user("another task"), answer("Done."), user("more")];
    let board = [user(&format!("please help me\n\n{BOARD_RULES}"))];
    let agents = [
        user(&format!("# AGENTS.md instructions for /somewhere/else\n\n- Batch related read-only commands (several file ranges, or a search and the reads it points to) into one exec script: one call per command.\n- {FOCUS} change it.\n")),
        user("please help me"),
    ];
    let title = [user(&title_prompt("please help me"))];
    let mut none = Vec::new();
    for (name, items) in [
        ("under-way", &under_way[..]),
        ("board", &board),
        ("agents", &agents),
        ("title", &title),
    ] {
        for k in 0..6 {
            let id = format!("conv-{name}-{k}");
            assert_eq!(r.forwarded(&turn(&id, items), &[])[1..], *items, "{id}");
            none.push(id);
        }
    }
    // One that starts in Codex's Plan mode has nothing to change yet: only the other test.
    let plan = [
        json!({ "type": "message", "role": "developer", "content": [
            { "type": "input_text", "text": "<collaboration_mode># Plan Mode (Conversational)</collaboration_mode>" },
        ] }),
        user("please help me"),
    ];
    let planning: Vec<String> = (0..12).map(|k| format!("conv-plan-{k}")).collect();
    for id in &planning {
        assert!(!lines(&r, id, &plan)[1], "{id}");
    }
    // Switched off, no new conversation gets them, and none that has them loses them.
    r.api(
        "/argus/api/settings",
        &json!({ "batch_reads": "off", "focus_line": "off" }),
    );
    for k in 0..6 {
        assert_eq!(lines(&r, &format!("conv-later-{k}"), &typed), [false, false]);
    }
    let more = [typed[0].clone(), answer("Done."), user("more")];
    assert_eq!(lines(&r, &ids[i], &more), [true, true]);
    r.restarted(&cfg, |store| {
        let stored: Vec<Value> = ids
            .iter()
            .map(|id| monitor_of(store, id))
            .map(|m| json!([m["batch_arm"], m["focus_arm"]]))
            .collect();
        assert_eq!(stored, arms.iter().map(|a| json!(a)).collect::<Vec<_>>());
        for id in &none {
            let m = monitor_of(store, id);
            assert_eq!(
                json!([
                    m["batch_arm"],
                    m["batch_reads"],
                    m["batch_lines"],
                    m["focus_line"],
                    m["focus_lines"]
                ]),
                json!([null, false, 0, false, 0]),
                "{id}: {m}"
            );
            assert_eq!(m.get("focus_arm"), None, "{id}");
        }
        for id in &planning {
            let m = monitor_of(store, id);
            let focus = (m["focus_line"].as_bool(), m.get("focus_arm"));
            assert_eq!(focus, (Some(false), None), "{id}: {m}");
            assert!(m["batch_arm"].is_boolean(), "{id}: {m}");
        }
        let families: std::collections::HashSet<String> = ids
            .iter()
            .map(|id| monitor_of(store, id)["family"].to_string())
            .collect();
        assert_eq!(families.len(), ids.len(), "each its own");
    });
}

#[test]
fn a_sub_agent_shares_the_family_and_the_arm_of_its_parent() {
    let (r, cfg) = with_notes(provider(), &json!({ "batch_reads": "trial", "focus_line": "trial" }));
    for i in 0..8 {
        let id = format!("conv-s{i}");
        let thread = format!("{id}-agent");
        let main = r.forwarded(&turn(&id, &[user("please help me")]), &[("thread-id", &id)]);
        let agent = r.forwarded(
            &turn(&id, &[user("read the mailer")]),
            &[("thread-id", &thread), ("x-openai-subagent", "collab_spawn")],
        );
        for line in [BATCH, FOCUS] {
            assert_eq!(says(&main, line), says(&agent, line), "{id}: {line}");
        }
    }
    r.restarted(&cfg, |store| {
        let records: Vec<(String, Value)> = store
            .list_usage(0)
            .unwrap()
            .into_iter()
            .map(|u| (u.session_id, serde_json::from_str(&u.monitor).unwrap()))
            .collect();
        let families: std::collections::HashMap<String, usize> =
            records.iter().fold(Default::default(), |mut n, (_, m)| {
                *n.entry(m["family"].to_string()).or_default() += 1;
                n
            });
        assert_eq!(records.len(), 16, "a record of its own for each thread: {records:?}");
        assert_eq!(families.values().copied().collect::<Vec<_>>(), [2; 8], "{records:?}");
    });
}

/// The share held out and the tests of the lines are tossed for with the
/// settings of the moment: a sub-agent started after a change of them must not
/// toss again, or its family stands partly in each arm.
#[test]
fn a_sub_agent_stays_in_the_arm_its_parent_drew_when_the_settings_change() {
    let (r, cfg) = with_notes(
        provider(),
        &json!({ "holdout_share": 0.2, "batch_reads": "trial", "focus_line": "trial" }),
    );
    let ids: Vec<String> = (0..24).map(|i| format!("conv-r{i}")).collect();
    let agent = |r: &Running, id: &str, name: &str| {
        let thread = format!("{id}-{name}");
        r.forwarded(
            &turn(id, &[user(&format!("read the mailer for {name}"))]),
            &[("thread-id", &thread), ("x-openai-subagent", "collab_spawn")],
        );
    };
    for id in &ids {
        r.forwarded(&turn(id, &[user("please help me")]), &[("thread-id", id)]);
    }
    let drawn = |store: &Store, id: &str| {
        let (record, m) = (record_of(store, id), monitor_of(store, id));
        json!([
            record.mode,
            m["randomized"],
            m["share"],
            m["family"],
            m["batch_reads"],
            m["batch_arm"],
            m["focus_line"],
            m["focus_arm"]
        ])
    };
    let families_hold = |store: &Store, names: &[&str]| {
        let mut held_out = 0;
        for id in &ids {
            let parent = drawn(store, id);
            assert_eq!((&parent[1], &parent[2]), (&json!(true), &json!(0.2)), "{id}");
            held_out += usize::from(parent[0] == "proxy-holdout");
            for name in names {
                assert_eq!(drawn(store, &format!("{id}-{name}")), parent, "{id}-{name}");
            }
        }
        assert!(
            (1..24).contains(&held_out),
            "{held_out} of 24: both arms are in the test"
        );
    };

    // The parent is in memory.
    r.api(
        "/argus/api/settings",
        &json!({ "holdout_share": 0.5, "batch_reads": "on", "focus_line": "on" }),
    );
    for id in &ids {
        agent(&r, id, "first");
    }
    // Its record alone knows it: the daemon restarted.
    let r = r.restarted(&cfg, |store| families_hold(store, &["first"]));
    for id in &ids {
        agent(&r, id, "second");
    }
    // Nobody new is held out: the parent still is, and so is its sub-agent.
    r.api(
        "/argus/api/settings",
        &json!({ "holdout_share": 0.0, "batch_reads": "off", "focus_line": "off" }),
    );
    for id in &ids {
        agent(&r, id, "third");
    }
    r.serving.daemon.advance_clock(31);
    let argus = r.json("/argus/api/status")["proof"]["argus"].clone();
    assert_eq!(
        json!([argus["left_out"]["mixed"], argus["left_out"]["not_random"]]),
        json!([0, 0]),
        "{argus}"
    );
    let families = ["treated", "control"].map(|arm| argus[arm]["families"].as_u64().unwrap());
    assert_eq!(families.iter().sum::<u64>(), 24, "{argus}");
    r.restarted(&cfg, |store| families_hold(store, &["first", "second", "third"]));
}

/// Without its parent in memory or stored, a sub-agent is placed as before.
#[test]
fn a_sub_agent_of_an_unknown_parent_draws_its_own_arm() {
    let (r, cfg) = with_notes(provider(), &json!({ "holdout_share": 1.0 }));
    r.forwarded(
        &turn("conv-unknown", &[user("read the mailer")]),
        &[("thread-id", "agent-alone"), ("x-openai-subagent", "collab_spawn")],
    );
    // A background conversation is in no arm: there is nothing to take from it.
    r.forwarded(&turn("conv-title", &[user(&title_prompt("please help me"))]), &[]);
    r.forwarded(
        &turn("conv-title", &[user("read the mailer")]),
        &[("thread-id", "agent-of-title"), ("x-openai-subagent", "collab_spawn")],
    );
    r.restarted(&cfg, |store| {
        for id in ["agent-alone", "agent-of-title"] {
            assert_eq!(record_of(store, id).mode, "proxy-holdout", "{id}");
            let m = monitor_of(store, id);
            assert_eq!(json!([m["randomized"], m["share"]]), json!([true, 1.0]), "{id}: {m}");
        }
    });
}

#[test]
fn the_settings_of_the_notes_are_checked_stored_and_shown() {
    let mut cfg = None;
    let r = start_tuned(provider(), |_| {}, |c| cfg = Some(c.clone()));
    let cfg = cfg.unwrap();
    let shown = |r: &Running| {
        let s = &r.json("/argus/api/status")["settings"];
        assert_eq!(
            json!([s["table_notes"], s["duplicate_notes"]]),
            json!([s["profile_notes"], s["profile_notes"]]),
            "set together below"
        );
        json!([s["working_map"], s["batch_reads"], s["profile_notes"], s["focus_line"]])
    };
    // The settings of the notes behind tool outputs follow the same rules.
    let alike = |patch: &Value| {
        let mut patch = patch.clone();
        if let Some(word) = patch.get("profile_notes").cloned() {
            patch["table_notes"] = word.clone();
            patch["duplicate_notes"] = word;
        }
        patch
    };
    let as_installed = json!(["trial", "off", "shadow", "trial"]);
    assert_eq!(shown(&r), as_installed);
    for (patch, then) in [
        (
            json!({ "working_map": "shadow", "batch_reads": "trial", "profile_notes": "trial", "focus_line": "on" }),
            json!(["shadow", "trial", "trial", "on"]),
        ),
        (
            json!({ "working_map": "on", "batch_reads": "shadow", "focus_line": "trial" }),
            json!(["on", "off", "trial", "trial"]),
        ),
        (
            json!({ "batch_reads": "on", "profile_notes": "off", "focus_line": "shadow" }),
            json!(["on", "on", "off", "off"]),
        ),
        (json!({ "holdout_share": 0.2 }), json!(["on", "on", "off", "off"])),
    ] {
        r.api("/argus/api/settings", &alike(&patch));
        assert_eq!(shown(&r), then, "{patch}");
    }
    for patch in [
        json!({ "table_notes": "yes" }),
        json!({ "duplicate_notes": 1 }),
        json!({ "working_map": "sometimes" }),
        json!({ "batch_reads": true }),
        json!({ "focus_line": "half" }),
        json!({ "holdout_share": 0.5, "batch_reads": "" }),
        json!({ "holdout_share": 0.5, "profile_notes": "yes" }),
    ] {
        let (status, _, answer) = r.post(
            "/argus/api/settings",
            patch.to_string().as_bytes(),
            &[("content-type", "application/json")],
        );
        assert_eq!(status, 400, "{patch}");
        let answer = String::from_utf8(answer).unwrap();
        let takes = if !patch["batch_reads"].is_null() {
            r#"batch_reads: expected \"off\", \"trial\" or \"on\", got"#
        } else if !patch["focus_line"].is_null() {
            r#"focus_line: expected \"off\", \"trial\" or \"on\", got"#
        } else if !patch["table_notes"].is_null() {
            r#"table_notes: expected \"off\", \"shadow\", \"trial\" or \"on\", got"#
        } else if !patch["duplicate_notes"].is_null() {
            r#"duplicate_notes: expected \"off\", \"shadow\", \"trial\" or \"on\", got"#
        } else if !patch["profile_notes"].is_null() {
            r#"profile_notes: expected \"off\", \"shadow\", \"trial\" or \"on\", got"#
        } else {
            r#"working_map: expected \"off\", \"shadow\", \"trial\" or \"on\", got"#
        };
        assert!(answer.contains(takes), "{answer}");
    }
    let status = r.json("/argus/api/status");
    assert_eq!(
        status["settings"]["holdout_share"], 0.2,
        "a refused change changes nothing"
    );
    let r = r.restarted(&cfg, |_| {});
    assert_eq!(shown(&r), json!(["on", "on", "off", "off"]), "kept in the file");

    // A word this version does not know costs no other setting.
    let file = cfg.data_dir.join("daemon.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut saved: Value = serde_json::from_str(&text).unwrap();
    saved["settings"]["working_map"] = json!("half");
    saved["settings"]["batch_reads"] = json!(7);
    saved["settings"]["focus_line"] = json!(true);
    saved["settings"]["profile_notes"] = json!("always");
    saved["settings"]["table_notes"] = json!("always");
    saved["settings"]["duplicate_notes"] = json!(1);
    let r = r.restarted(&cfg, |_| std::fs::write(&file, saved.to_string()).unwrap());
    let status = r.json("/argus/api/status");
    assert_eq!(shown(&r), as_installed);
    assert_eq!(
        (&status["settings"]["holdout_share"], &status["settings_error"]),
        (&json!(0.2), &Value::Null)
    );
    // A file from before these settings.
    let settings = saved["settings"].as_object_mut().unwrap();
    settings.remove("working_map");
    settings.remove("batch_reads");
    settings.remove("focus_line");
    settings.remove("profile_notes");
    settings.remove("table_notes");
    settings.remove("duplicate_notes");
    let r = r.restarted(&cfg, |_| std::fs::write(&file, saved.to_string()).unwrap());
    assert_eq!(shown(&r), as_installed);
    assert_eq!(r.json("/argus/api/status")["settings_error"], Value::Null);
}

#[test]
fn the_line_behind_the_first_message_outlives_every_compaction_and_a_restart() {
    // A long run by itself, with a map that is counted and not sent.
    let (mut r, cfg) = with_notes(provider(), &json!({ "batch_reads": "on" }));
    r.add_repo();
    let start = vec![at(&r.repo), user("please help me")];
    let first = r.forwarded(&asking("conv-e", &start), &[]);
    assert_eq!(says(&first, BATCH), 1);
    for c in 1..=11 {
        let mut items = start.clone();
        if c > 1 {
            items.push(summary(&format!("Part {} is done.", c - 1)));
        }
        let mut last: Vec<Value> = first.clone();
        for k in 0..2 {
            items.extend(shell(&format!("w{c}-{k}"), "cat orders_api/repo.py", "the file"));
            let sent = r.forwarded(&asking("conv-e", &items), &[]);
            assert_extends(&sent, &last);
            last = sent;
        }
        assert_eq!(breaks(&r).0, 0, "in part {c}");
        if c % 4 == 0 {
            r = r.restarted(&cfg, |_| {});
            r.wait_ready();
        }
    }
    r.restarted(&cfg, |store| {
        let m = monitor_of(store, "conv-e");
        assert_eq!(
            (&m["batch_lines"], &m["prefix"]["proxy_breaks"]),
            (&json!(1), &json!(0)),
            "{m}"
        );
    });
}

#[test]
fn a_first_message_sent_again_after_a_restart_has_the_bytes_it_had() {
    let (r, cfg) = with_notes(provider(), &json!({ "batch_reads": "on" }));
    r.add_repo();
    let mut items = vec![at(&r.repo), user("please help me")];
    assert_eq!(says(&r.forwarded(&asking("conv-r", &items), &[]), BATCH), 1);
    items.extend(some_work());
    r.forwarded(&asking("conv-r", &items), &[]);
    // The person goes back and edits the first message: this request is the
    // third, and no line is decided in it, nor after a restart.
    let edited = vec![at(&r.repo), user("please help me with the orders")];
    let before = r.forwarded(&asking("conv-r", &edited), &[]);
    assert_eq!(before, edited);
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    assert_eq!(r.forwarded(&asking("conv-r", &edited), &[]), before);
}

#[test]
fn a_compaction_after_a_restart_closes_the_window_before_it() {
    let (r, cfg) = with_notes(provider(), &json!({}));
    r.add_repo();
    let mut items = vec![at(&r.repo), user("please help me")];
    items.extend(some_work());
    r.forwarded(&asking("conv-w", &items), &[]);
    let compacted = |n: usize| {
        vec![
            at(&r.repo),
            user("please help me"),
            summary(&format!("Part {n} is done.")),
        ]
    };
    let (one, two) = (compacted(1), compacted(2));
    r.forwarded(&asking("conv-w", &one), &[]);
    let windows = |store: &Store| -> Vec<(u64, bool)> {
        let of = monitor_of(store, "conv-w")["windows"].clone();
        let of = of.as_array().unwrap().iter();
        of.map(|w| (w["requests"].as_u64().unwrap(), w["closed"].as_bool().unwrap()))
            .collect()
    };
    let r = r.restarted(&cfg, |store| assert_eq!(windows(store), [(1, false)]));
    r.wait_ready();
    // The daemon has seen no request: the first one shows it what is old.
    let mut items = one;
    items.extend(shell("w1", "ls", "a"));
    r.forwarded(&asking("conv-w", &items), &[]);
    r.forwarded(&asking("conv-w", &two), &[]);
    r.restarted(&cfg, |store| assert_eq!(windows(store), [(1, true), (1, false)]));
}

#[test]
fn what_an_agent_is_asked_by_another_is_no_message_of_the_person() {
    let (r, cfg) = with_notes(provider(), &json!({}));
    r.forwarded(
        &turn("conv-s", &[user("fix the failing refund test")]),
        &[("thread-id", "conv-s")],
    );
    let spawned: [&[(&str, &str)]; 4] = [
        &[("x-openai-subagent", "collab_spawn")],
        &[("x-codex-turn-metadata", r#"{"subagent_kind":"thread_spawn"}"#)],
        &[("x-codex-turn-metadata", r#"{"thread_source":"subagent"}"#)],
        &[],
    ];
    for (i, headers) in spawned.iter().enumerate() {
        let thread = format!("agent-{i}");
        let headers = [&[("thread-id", thread.as_str())], *headers].concat();
        let mut body = turn("conv-s", &[user(&format!("look at part {i}"))]);
        if i == 3 {
            body["client_metadata"] = json!({ "x-openai-subagent": "collab_spawn" });
        }
        r.forwarded(&body, &headers);
        // And what it is told later.
        let items = [
            user(&format!("look at part {i}")),
            answer("Done."),
            user("and the next"),
        ];
        body["input"] = turn("conv-s", &items)["input"].clone();
        r.forwarded(&body, &headers);
    }
    let r = r.restarted(&cfg, |store| {
        let families = |m: &Value| m["family"].as_str().unwrap().to_string();
        let person = monitor_of(store, "conv-s");
        let mut sum = person["typed_messages"].as_u64().unwrap();
        for i in 0..4 {
            let m = monitor_of(store, &format!("agent-{i}"));
            assert_eq!(families(&m), families(&person));
            assert_eq!(m["typed_messages"], 0, "agent {i}: {m}");
            sum += m["typed_messages"].as_u64().unwrap();
        }
        assert_eq!(sum, 1, "what the person typed");
        // One recorded by a version that did not count them.
        let mut old = store
            .get_usage(&argus_core::stable_id(&["session", "agent-0"]))
            .unwrap()
            .unwrap();
        let mut m: Value = serde_json::from_str(&old.monitor).unwrap();
        m.as_object_mut().unwrap().remove("typed_messages");
        old.monitor = m.to_string();
        store.put_usage(&old).unwrap();
    });
    let items = [
        user("look at part 0"),
        answer("Done."),
        user("and the next"),
        answer("Done."),
        user("go on"),
    ];
    r.forwarded(
        &turn("conv-s", &items),
        &[("thread-id", "agent-0"), ("x-openai-subagent", "collab_spawn")],
    );
    r.restarted(&cfg, |store| {
        assert_eq!(monitor_of(store, "agent-0")["typed_messages"], 0)
    });
}

/// [`as_installed`], and its configuration to open it again with.
fn with_templates(provider: (u16, Received)) -> (Running, Config) {
    let mut cfg = None;
    let r = start_tuned(
        provider,
        |_| {},
        |c| {
            c.enhance_prompts = true;
            c.untouched_copies = true;
            cfg = Some(c.clone());
        },
    );
    r.api("/argus/api/settings", &json!({ "focus_line": "off" }));
    (r, cfg.unwrap())
}

/// Tokens of the messages of `sent` less those of `typed`, item by item.
fn tokens_more(sent: &[Value], typed: &[Value]) -> i64 {
    assert_eq!(sent.len(), typed.len());
    let count = |item: &Value| {
        item["content"][0]["text"]
            .as_str()
            .map_or(0, argus_retrieve::budget::count) as i64
    };
    sent.iter().zip(typed).map(|(a, b)| count(a) - count(b)).sum()
}

fn record_of(store: &Store, conversation: &str) -> UsageRecord {
    store
        .get_usage(&argus_core::stable_id(&["session", conversation]))
        .unwrap()
        .unwrap()
}

#[test]
fn what_the_templates_add_is_counted_in_every_request_of_either_arm() {
    for (share, mode) in [(0.0, "proxy"), (1.0, "proxy-holdout")] {
        let (r, cfg) = with_templates(provider());
        r.api("/argus/api/settings", &json!({ "holdout_share": share }));
        let mut total = 0;
        let mut ask = |r: &Running, id: &str, items: &[Value], compaction: bool| -> Vec<Value> {
            let mut body = turn(id, items);
            if compaction {
                body["client_metadata"] = json!({ "x-codex-turn-metadata": r#"{"request_kind":"compaction"}"# });
            }
            let sent = r.forwarded(&body, &[]);
            let typed = body["input"].as_array().unwrap();
            let more = tokens_more(&sent, typed);
            if id == "conv-q" {
                total += more;
            }
            sent
        };
        // The first message, a step after it, and the summary asked for.
        let mut items = vec![user(ASKED)];
        let first = ask(&r, "conv-q", &items, false);
        assert!(enhanced(&first[1], ASKED), "{mode}");
        let once = tokens_more(&first, turn("conv-q", &items)["input"].as_array().unwrap());
        assert!(once > 20, "{once}");
        items.extend([
            answer("Let me see."),
            shell("q1", "ls", "a")[0].clone(),
            shell("q1", "ls", "a")[1].clone(),
        ]);
        assert_extends(&ask(&r, "conv-q", &items, false), &first);
        let mut asks = items.clone();
        asks.push(user("You are performing a context checkpoint compaction."));
        assert_extends(&ask(&r, "conv-q", &asks, true), &first);
        // After a restart the same bytes, counted the same.
        let r = r.restarted(&cfg, |store| {
            let (record, m) = (record_of(store, "conv-q"), monitor_of(store, "conv-q"));
            assert_eq!(record.mode, mode);
            assert_eq!(
                (record.added_tokens_sent, &m["prompt_tokens"]),
                (3 * once, &json!(once))
            );
            assert_eq!((record.pack_tokens, &m["typed_messages"]), (0, &json!(1)), "{m}");
        });
        assert_extends(&ask(&r, "conv-q", &items, false), &first);
        // After the compaction, with a second message.
        let items = [user(ASKED), summary("Half done."), user(NEXT)];
        let after = ask(&r, "conv-q", &items, false);
        assert!(enhanced(&after[1], ASKED) && enhanced(&after[3], NEXT), "{mode}");
        let twice = tokens_more(&after, turn("conv-q", &items)["input"].as_array().unwrap());
        // A copy starts with the bytes of its parent: they are in its
        // requests, and not added once more.
        let copied = [
            user(ASKED),
            summary("Half done."),
            user(NEXT),
            answer("It was rounded."),
            user("thanks"),
        ];
        let of_copy = ask(&r, "conv-q-copy", &copied, false);
        assert_extends(&of_copy, &after);
        let in_copy = tokens_more(&of_copy, turn("conv-q", &copied)["input"].as_array().unwrap());
        assert_eq!(
            r.json("/argus/api/status")["saved"]["prompt_tokens"],
            twice - once + in_copy - twice
        );
        r.restarted(&cfg, |store| {
            let (record, m) = (record_of(store, "conv-q"), monitor_of(store, "conv-q"));
            assert_eq!(
                (record.added_tokens_sent, &m["prompt_tokens"]),
                (total, &json!(twice)),
                "{mode}"
            );
            let (record, m) = (record_of(store, "conv-q-copy"), monitor_of(store, "conv-q-copy"));
            assert_eq!(record.added_tokens_sent, in_copy);
            assert_eq!(m["prompt_tokens"], in_copy - twice, "{m}");
        });
    }
}

#[test]
fn a_refused_template_is_not_counted() {
    let refuses = Box::new(|_: &str, body: &[u8], _: usize| {
        if String::from_utf8_lossy(body).contains("## Method") {
            (400, REFUSAL.to_string())
        } else {
            (200, STREAM.to_string())
        }
    });
    let (r, cfg) = with_templates(provider_with(refuses));
    let mut items = vec![user(ASKED)];
    r.forwarded(&turn("conv-rt", &items), &[]);
    items.extend(shell("t1", "ls", "a"));
    let sent = r.forwarded(&turn("conv-rt", &items), &[]);
    assert_eq!((sent[1..].to_vec(), r.sent().len()), (items, 3));
    r.restarted(&cfg, |store| {
        let (record, m) = (record_of(store, "conv-rt"), monitor_of(store, "conv-rt"));
        assert_eq!((record.added_tokens_sent, &m["prompt_tokens"]), (0, &json!(0)), "{m}");
        assert_eq!(m["typed_messages"], 1);
    });
}

#[test]
fn a_conversation_records_the_share_held_out_when_it_started() {
    let (r, cfg) = with_notes(provider(), &json!({ "holdout_share": 0.3 }));
    let start = [user("please help me")];
    r.forwarded(&turn("conv-h", &start), &[]);
    r.api("/argus/api/settings", &json!({ "holdout_share": 0.1 }));
    // The same conversation, a copy of it, and a new one.
    let more = [start[0].clone(), answer("Done."), user("and the mailer")];
    r.forwarded(&turn("conv-h", &more), &[]);
    r.forwarded(
        &turn("conv-h-copy", &[&more[..], &[answer("Done."), user("thanks")]].concat()),
        &[("x-codex-turn-metadata", &fork_of("conv-h"))],
    );
    r.forwarded(&turn("conv-h-new", &[user("another task")]), &[]);
    let r = r.restarted(&cfg, |store| {
        for (id, share) in [("conv-h", 0.3), ("conv-h-copy", 0.3), ("conv-h-new", 0.1)] {
            assert_eq!(monitor_of(store, id)["share"], json!(share), "{id}");
        }
        // One of an older version says nothing about it.
        let mut old = record_of(store, "conv-h-new");
        let mut m: Value = serde_json::from_str(&old.monitor).unwrap();
        m.as_object_mut().unwrap().remove("share");
        old.monitor = m.to_string();
        store.put_usage(&old).unwrap();
    });
    let more = [user("another task"), answer("Done."), user("more of it")];
    r.forwarded(&turn("conv-h-new", &more), &[]);
    r.restarted(&cfg, |store| {
        assert_eq!(monitor_of(store, "conv-h-new")["share"], Value::Null)
    });
}

#[test]
fn the_status_sums_what_the_notes_and_the_templates_did() {
    let (r, _cfg) = with_notes(
        provider(),
        &json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on" }),
    );
    r.add_repo();
    for id in ["conv-1", "conv-2"] {
        let mut items = vec![at(&r.repo), user("please help me")];
        items.extend(some_work());
        // Met with its first message alone, as Codex sends it.
        r.forwarded(&asking(id, &items[..2]), &[]);
        r.forwarded(&asking(id, &items), &[]);
        r.forwarded(
            &asking(id, &[at(&r.repo), user("please help me"), summary("Half done.")]),
            &[],
        );
    }
    let saved = r.json("/argus/api/status")["saved"].clone();
    assert_eq!(
        json!([
            saved["maps_added"],
            saved["maps_would_add"],
            saved["batch_lines"],
            saved["focus_lines"],
            saved["typed_messages"],
            saved["prompt_tokens"]
        ]),
        json!([2, 0, 2, 2, 2, 0]),
        "{saved}"
    );
    assert!(saved["note_tokens"].as_u64().unwrap() > 300, "{saved}");
}

#[test]
fn the_proof_says_at_once_that_nothing_can_be_sent_without_context() {
    let (r, _cfg) = with_notes(provider(), &json!({ "batch_reads": "trial", "working_map": "trial" }));
    let verdicts = || {
        let proof = r.json("/argus/api/status")["proof"].clone();
        json!([proof["batch_reads"]["verdict"], proof["working_map"]["verdict"]])
    };
    assert_eq!(verdicts(), json!(["not_enough", "not_enough"]));
    r.api("/argus/api/settings", &json!({ "inject_context": false }));
    assert_eq!(verdicts(), json!(["blocked", "blocked"]));
    r.api("/argus/api/settings", &json!({ "inject_context": true }));
    assert_eq!(verdicts(), json!(["not_enough", "not_enough"]));
}

#[test]
fn the_proof_says_at_once_that_the_line_cannot_be_sent_without_the_enhancer() {
    let (r, _cfg) = with_notes(provider(), &json!({ "batch_reads": "trial", "working_map": "trial" }));
    let proof = || r.json("/argus/api/status")["proof"].clone();
    let verdicts = || {
        let p = proof();
        json!([p["batch_reads"]["verdict"], p["working_map"]["verdict"]])
    };
    assert_eq!(verdicts(), json!(["not_enough", "not_enough"]));
    // The line needs the enhancer; the map does not.
    r.api(
        "/argus/api/settings",
        &json!({ "enhance_prompts": false, "inject_context": true }),
    );
    assert_eq!(verdicts(), json!(["blocked", "not_enough"]));
    assert_eq!(
        proof()["batch_reads"]["headline"],
        "Not sent: \"Rewrite each request you type\" is off."
    );
    r.api("/argus/api/settings", &json!({ "enhance_prompts": true }));
    assert_eq!(verdicts(), json!(["not_enough", "not_enough"]));
}

#[test]
fn the_status_says_whether_the_compaction_estimate_may_have_something_to_show() {
    let available = |home: bool, records: &[(&str, &str, Option<u64>, i64)], opened: bool| -> bool {
        let r = start_tuned(
            provider(),
            |data| {
                let store = Store::open(&data.join("usage.lbug")).unwrap();
                for (id, mode, requests, input) in records {
                    let monitor = requests.map_or(json!({}), |n| json!({ "requests": n }));
                    let mut rec = stored(id, mode, "fix the order form", monitor);
                    rec.input_tokens = *input;
                    store.put_usage(&rec).unwrap();
                }
            },
            |cfg| {
                let folder = cfg.data_dir.parent().unwrap().join("codex");
                std::fs::create_dir_all(folder.join("sessions")).unwrap();
                cfg.codex_home = home.then_some(folder);
            },
        );
        if opened {
            r.serving.daemon.advance_clock(60);
            assert_eq!(r.json("/argus/api/compact-whatif")["sessions"], json!([]));
        }
        let status = r.json("/argus/api/status");
        assert_eq!(status["long_sessions"]["sessions"], json!([]), "its limit is higher");
        status["whatif_available"].as_bool().unwrap()
    };
    let long = ("long", "proxy", Some(50), 50 * 60_001);
    assert!(available(true, &[long], false));
    assert!(available(true, &[("imported", "import", None, 50 * 60_001)], false));
    assert!(!available(false, &[long], false), "no rollouts to read");
    assert!(!available(true, &[long], true), "it was opened, and had nothing");
    for (what, records) in [
        ("nothing recorded", &[][..]),
        ("short", &[("a", "proxy", Some(49), 49 * 90_000)]),
        ("small", &[("a", "proxy", Some(200), 200 * 60_000)]),
        ("background", &[("a", "proxy-background", Some(50), 50 * 90_000)]),
    ] {
        assert!(!available(true, records, false), "{what}");
    }
}

#[test]
fn a_record_from_before_the_notes_goes_on_with_its_bytes() {
    let (r, cfg) = with_notes(provider(), &json!({}));
    r.add_repo();
    let mut items = vec![at(&r.repo), user(ABOUT_ROUTES)];
    let first = r.forwarded(&asking("conv-o", &items), &[]);
    items.extend(some_work());
    items.extend(test_run("o1"));
    let last = r.forwarded(&asking("conv-o", &items), &[]);
    assert_extends(&last, &first);
    let mut family = Value::Null;
    let r = r.restarted(&cfg, |store| {
        let mut record = store
            .get_usage(&argus_core::stable_id(&["session", "conv-o"]))
            .unwrap()
            .unwrap();
        let mut monitor: Value = serde_json::from_str(&record.monitor).unwrap();
        family = monitor["family"].clone();
        let m = monitor.as_object_mut().unwrap();
        for key in [
            "family",
            "typed_messages",
            "batch_reads",
            "batch_arm",
            "batch_lines",
            "focus_line",
            "focus_lines",
            "maps_added",
            "maps_would_add",
            "note_tokens",
            "windows",
            "version",
        ] {
            assert!(m.remove(key).is_some(), "{key}");
        }
        assert!(m["ledger"].as_object_mut().unwrap().remove("notes").is_some());
        record.monitor = monitor.to_string();
        store.put_usage(&record).unwrap();
    });
    r.wait_ready();
    r.api(
        "/argus/api/settings",
        &json!({ "working_map": "on", "batch_reads": "on", "focus_line": "on" }),
    );
    items.push(answer("Done."));
    let sent = r.forwarded(&asking("conv-o", &items), &[]);
    assert_extends(&sent, &last);
    assert_eq!([BATCH, FOCUS].map(|line| says(&sent, line)), [0, 0]);
    assert_eq!(sent.len(), last.len() + 1);
    // Its next compaction gets a map like any other, and it never gets a line.
    let items = vec![user(ABOUT_ROUTES), at(&r.repo), summary("Half done.")];
    let sent = r.forwarded(&asking("conv-o", &items), &[]);
    assert_eq!([MAP_LINE, BATCH, FOCUS].map(|line| says(&sent, line)), [1, 0, 0]);
    assert_eq!(breaks(&r).0, 0);
    r.restarted(&cfg, |store| {
        let m = monitor_of(store, "conv-o");
        assert_eq!(
            json!([
                m["family"],
                m["typed_messages"],
                m["batch_arm"],
                m["version"],
                m["maps_added"]
            ]),
            json!([family, 1, null, null, 1]),
            "{m}"
        );
    });
}

// ---- profiles: where the time goes -------------------------------------------------

const MEASURED: &str = "## Measured: where the time goes";
const TOO_SLOW: &str = "this is far too slow, make it faster";

impl Running {
    /// The answer to a request without a body, whatever its status.
    fn answer(&self, method: &str, path: &str) -> (u16, Value) {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base));
        let response = self.agent.run(request.body(()).unwrap()).unwrap();
        let status = response.status().as_u16();
        (
            status,
            serde_json::from_slice(&response.into_body().read_to_vec().unwrap()).unwrap(),
        )
    }

    /// Import a profile of the fixture: `insert` samples in `insert_order`,
    /// 60 in `create_order`.
    fn import_profile(&self, title: &str, insert: usize) -> Value {
        let (file, root) = (
            self.dir.path().join(format!("{title}.folded")),
            self.repo.to_string_lossy(),
        );
        let stacks = format!(
            "create_order ({root}/orders_api/routes.py:13);insert_order ({root}/orders_api/repo.py:16) {insert}\n\
             create_order ({root}/orders_api/routes.py:14) 60\n"
        );
        std::fs::write(&file, stacks).unwrap();
        let body = json!({ "path": file.to_string_lossy(), "repo": root, "title": title });
        self.api("/argus/api/profiles/import", &body)
    }

    /// `path` of the profiles' API, for the fixture.
    fn profiles(&self, path: &str) -> Value {
        self.json(&format!(
            "/argus/api/profiles{path}?repo={}",
            self.repo.to_string_lossy()
        ))
    }
}

/// Code and profile are often written in the second of the import.
#[test]
fn a_profile_was_recorded_when_its_file_was_written_to_the_millisecond() {
    let r = start();
    r.add_repo();
    let imported = r.import_profile("the import", 240);
    let file = r.dir.path().join("the import.folded").metadata().unwrap();
    let written = file.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(
        imported["profile"]["recorded_at"],
        json!(written.as_millis() as i64),
        "{imported}"
    );
    let hot = r.profiles("/hot");
    assert!(hot["text"].as_str().is_some_and(|t| t.starts_with(MEASURED)), "{hot}");
}

#[test]
fn a_profile_is_imported_listed_drawn_shown_and_deleted() {
    let r = start();
    r.add_repo();
    assert_eq!(r.profiles("")["profiles"], json!([]));
    let none = r.profiles("/hot");
    assert_eq!(
        (&none["text"], &none["reason"], &none["reason_key"]),
        (
            &Value::Null,
            &json!("There is no profile of this folder."),
            &json!("no_profile")
        )
    );

    let imported = r.import_profile("the import", 240);
    let profile = &imported["profile"];
    assert_eq!(
        json!([
            profile["title"],
            profile["samples"],
            profile["own_share"],
            profile["tied_share"],
            profile["time_of_file"]
        ]),
        json!(["the import", 300, 1.0, 1.0, true])
    );
    assert_eq!(imported["dropped"], 0);
    let text = imported["hot"]["text"].as_str().unwrap();
    assert!(text.starts_with(MEASURED), "{text}");
    for line in [
        "1. orders_api/repo.py:13-20 insert_order: 80%; hottest line 16: `cur.execute(`; reached from create_order",
        "2. orders_api/routes.py:10-15 create_order: 20%; hottest line 14: `publish_order_created(order_id)`",
    ] {
        assert!(text.lines().any(|l| l == line), "{text}");
    }
    assert_eq!(
        json!([
            imported["hot"]["profile_notes"],
            imported["hot"]["packs"],
            imported["hot"]["reason"]
        ]),
        json!(["shadow", true, null])
    );

    // The same text by its id, and for the folder, under both addresses.
    let id = profile["id"].as_str().unwrap();
    assert_eq!(r.profiles(&format!("/{id}/hot")), imported["hot"]);
    assert_eq!(r.profiles("/hot"), imported["hot"]);
    assert_eq!(r.json(&format!("/lge/api/profiles/{id}/hot")), imported["hot"]);
    let mut head = profile.clone();
    head["repo"] = json!(r.repo.to_string_lossy());
    assert_eq!(r.profiles("")["profiles"], json!([head]));
    assert_eq!(r.json("/lge/api/profiles")["profiles"], json!([head]));
    let inside = format!("/argus/api/profiles?repo={}/orders_api", r.repo.to_string_lossy());
    assert_eq!(r.json(&inside)["profiles"], json!([head]));
    let (status, refused) = r.answer("GET", "/argus/api/profiles?repo=/etc");
    assert!(
        status == 400 && refused["error"].as_str().unwrap().contains("outside the folders"),
        "{refused}"
    );

    // The tree, with the functions as they are now.
    let file = r.repo.join("orders_api/repo.py");
    let code = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, code.replace("RETURNING id", "RETURNING order_id")).unwrap();
    let drawn = r.json(&format!("/argus/api/profiles/{id}?width=1000"));
    let functions = drawn["functions"].as_array().unwrap();
    let named: Vec<Value> = drawn["boxes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            json!([
                functions[b["function"].as_u64().unwrap() as usize]["name"],
                b["depth"],
                b["x"],
                b["width"]
            ])
        })
        .collect();
    assert_eq!(
        named,
        [
            json!(["(all)", 0, 0.0, 1000.0]),
            json!(["create_order", 1, 0.0, 1000.0]),
            json!(["insert_order", 2, 0.0, 800.0])
        ],
        "{drawn}"
    );
    let state = |name: &str| {
        let all = drawn["symbols"].as_array().unwrap();
        all.iter().find(|s| s["name"] == name).unwrap()["change"].clone()
    };
    assert_eq!(
        (state("insert_order"), state("create_order")),
        (json!("changed"), json!("same"))
    );
    // The same functions with every call, for a page that draws the tree itself.
    let calls = r.json(&format!("/argus/api/profiles/{id}/calls"));
    assert_eq!(calls["calls"], json!([[0, 0, 0.0], [1, 0, 60.0], [2, 1, 240.0]]));
    for same in ["profile", "functions", "symbols", "compared"] {
        assert_eq!(calls[same], drawn[same], "{same}");
    }
    assert_eq!(calls["compared"], true);
    let hot = r.profiles(&format!("/{id}/hot"));
    assert_eq!((&hot["text"], &hot["reason_key"]), (&Value::Null, &json!("changed")));
    std::fs::write(&file, code).unwrap();

    // Kept over a restart, deleted once.
    let delete = format!("/argus/api/profiles/{id}");
    assert_eq!(r.answer("DELETE", &delete), (200, json!({ "deleted": true })));
    assert_eq!(r.answer("DELETE", &delete), (200, json!({ "deleted": false })));
    assert_eq!(r.answer("GET", &delete).0, 400);
    assert_eq!(r.profiles("")["profiles"], json!([]));
}

#[test]
fn only_this_computer_gives_profiles_and_only_from_whole_paths() {
    let r = start();
    r.add_repo();
    let id = r.import_profile("the import", 240)["profile"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let file = r.dir.path().join("the import.folded").to_string_lossy().into_owned();
    let repo = r.repo.to_string_lossy().into_owned();
    let import = |body: Value, headers: &[(&str, &str)]| {
        let mut all = vec![("content-type", "application/json")];
        all.extend_from_slice(headers);
        let (status, _, answer) = r.post("/argus/api/profiles/import", body.to_string().as_bytes(), &all);
        let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
        (status, answer["error"].as_str().unwrap_or_default().to_string())
    };
    let whole = json!({ "path": file, "repo": repo });
    assert_eq!(import(whole.clone(), &[("origin", "https://evil.example")]).0, 403);
    for (body, error) in [
        (json!({ "repo": repo }), "`path` is required"),
        (json!({ "path": file }), "`repo` is required"),
        (
            json!({ "path": "the import.folded", "repo": repo }),
            "`path` must be absolute",
        ),
        (
            json!({ "path": file, "repo": "work/shop" }),
            "`repo` must be an absolute path",
        ),
        (
            json!({ "path": file, "repo": format!("{repo}/gone") }),
            "does not exist",
        ),
        (json!({ "path": repo, "repo": repo }), "is not a file"),
        (
            json!({ "path": file, "repo": r.dir.path().join("data") }),
            "outside the folders",
        ),
        // Argus has no graph of it and it is no repository: nothing to tie to.
        (
            json!({ "path": file, "repo": r.repo.parent().unwrap() }),
            "is not a git repository",
        ),
    ] {
        let (status, said) = import(body.clone(), &[]);
        assert!(status == 400 && said.contains(error), "{body}: {status} {said}");
    }
    let delete = ureq::http::Request::builder()
        .method("DELETE")
        .uri(format!("{}/argus/api/profiles/{id}", r.base))
        .header("origin", "https://evil.example");
    assert_eq!(r.agent.run(delete.body(()).unwrap()).unwrap().status().as_u16(), 403);
    assert_eq!(r.profiles("")["profiles"].as_array().unwrap().len(), 1);
    // Nothing records: there is no such route.
    assert_eq!(import(whole, &[]).0, 200);
    for path in [
        "/argus/api/profiles/record",
        "/argus/api/profiles/run",
        "/argus/api/profiles",
    ] {
        let (status, _, answer) = r.post(path, br#"{"command":"ls"}"#, &[("content-type", "application/json")]);
        let answer = String::from_utf8_lossy(&answer).into_owned();
        assert!(
            status == 400 && answer.contains("no such endpoint"),
            "{path}: {status} {answer}"
        );
    }
}

#[test]
fn in_shadow_a_profile_is_counted_and_the_request_goes_out_byte_for_byte() {
    for (settings, notes) in [
        (json!({}), json!([1, 0, 1])),
        (json!({ "profile_notes": "off" }), json!([0, 0, 0])),
        (json!({ "profile_notes": "on", "holdout_share": 1.0 }), json!([1, 0, 1])),
        (
            json!({ "profile_notes": "on", "inject_context": false }),
            json!([0, 0, 0]),
        ),
        // The arm of an `argus ab` run with the features off.
        (
            json!({ "profile_notes": "on", "inject_context": false, "shorten_outputs": false, "enhance_prompts": false, "ab_arm": "off" }),
            json!([0, 0, 0]),
        ),
    ] {
        let (r, cfg) = with_notes(provider(), &settings);
        r.add_repo();
        r.import_profile("the import", 240);
        let items = [at(&r.repo), user(TOO_SLOW)];
        let raw = serde_json::to_vec(&asking("conv-p", &items)).unwrap();
        for _ in 0..2 {
            assert_eq!(r.post("/v1/responses", &raw, &CODEX).0, 200);
            assert!(
                r.last().3 == raw,
                "{settings}: {}",
                String::from_utf8_lossy(&r.last().3)
            );
        }
        let counted = |n: &Value| json!([n["asked"], n["added"], n["would_add"]]);
        let status = r.json("/argus/api/status");
        let shown = &status["profile_notes"];
        // A run of `argus ab` is no session of a person.
        let live = settings["ab_arm"].is_null();
        assert_eq!(
            counted(shown),
            if live { notes.clone() } else { json!([0, 0, 0]) },
            "{settings}"
        );
        if settings == json!({}) {
            let tokens = r.profiles("/hot")["tokens"].clone();
            assert_eq!(shown["tokens_would_add"], tokens);
            assert_eq!(
                shown["headline"],
                json!(format!(
                    "1 of 1 message about speed would have got a text of {tokens} tokens on average. Nothing was sent."
                ))
            );
            assert!(
                shown["detail"].as_str().unwrap().starts_with("Reading took "),
                "{shown}"
            );
        }
        r.restarted(&cfg, |store| {
            assert_eq!(
                counted(&monitor_of(store, "conv-p")["profile_notes"]),
                notes,
                "{settings}"
            );
        });
    }
}

const ACCOUNTS: &str =
    "CREATE TABLE shop_accounts (\n  id uuid,\n  email text\n);\nCREATE TABLE shop_events (\n  id uuid,\n  account_id uuid,\n  action text\n);\n";
const LOGINS: &str = "CREATE TABLE login_events (\n  id uuid,\n  account_id uuid,\n  action text\n);\n";

/// A file that a patch of Codex adds, and the call and its output.
fn adds(r: &Running, id: &str, path: &str, text: &str) -> [Value; 2] {
    let file = r.repo.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    let lines: String = text.lines().map(|l| format!("+{l}\n")).collect();
    [
        json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": id, "input": format!("*** Begin Patch\n*** Add File: {path}\n{lines}*** End Patch") }),
        json!({ "type": "custom_tool_call_output", "call_id": id, "output": "Done!" }),
    ]
}

/// Waits until the notes worked out beside the requests are done.
fn settled(r: &Running) {
    assert!(r.serving.daemon.notes_settled(Duration::from_secs(120)));
}

/// Waits until the graph has read the file that was just written. The daemon looks
/// at the folder again only a moment after its last look, and these requests come
/// faster than those of Codex.
fn wait_for_schema(r: &Running, is_read: impl Fn(&str) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let schema = r.api("/argus/api/schema", &json!({ "repo": r.repo })).to_string();
        if is_read(&schema) {
            return;
        }
        assert!(Instant::now() < deadline, "never read: {schema}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// As installed, and with every reason not to send one, what goes out is what
/// Codex sent, as before there were notes about tables and code.
#[test]
fn in_shadow_a_new_table_is_counted_and_the_request_goes_out_byte_for_byte() {
    let on = json!({ "table_notes": "on", "duplicate_notes": "on" });
    let with = |more: Value| {
        let mut all = on.clone();
        all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        all
    };
    for (settings, notes) in [
        (json!({}), json!([1, 0, 1])),
        (
            json!({ "table_notes": "off", "duplicate_notes": "off" }),
            json!([0, 0, 0]),
        ),
        (with(json!({ "holdout_share": 1.0 })), json!([1, 0, 1])),
        (with(json!({ "inject_context": false })), json!([1, 0, 1])),
        // The arm of an `argus ab` run with the features off.
        (
            with(
                json!({ "inject_context": false, "shorten_outputs": false, "enhance_prompts": false, "ab_arm": "off" }),
            ),
            json!([1, 0, 1]),
        ),
    ] {
        let (r, cfg) = with_notes(provider(), &settings);
        std::fs::create_dir_all(r.repo.join("db")).unwrap();
        std::fs::write(r.repo.join("db/0001_accounts.sql"), ACCOUNTS).unwrap();
        r.add_repo();
        let mut items = vec![at(&r.repo), user("hello there")];
        for step in 0..3 {
            match step {
                1 => {
                    items.extend(adds(&r, "t1", "db/0002_logins.sql", LOGINS));
                    wait_for_schema(&r, |schema| schema.contains("login_events"));
                }
                2 => items.extend(shell("t2", "ls", "a")),
                _ => {}
            }
            let raw = serde_json::to_vec(&asking("conv-t", &items)).unwrap();
            assert_eq!(r.post("/v1/responses", &raw, &CODEX).0, 200);
            assert!(
                r.last().3 == raw,
                "{settings}: {}",
                String::from_utf8_lossy(&r.last().3)
            );
            // What a request does not wait for is counted with a later one.
            settled(&r);
        }
        let counted = |n: &Value| json!([n["found"], n["added"], n["would_add"]]);
        let status = r.json("/argus/api/status");
        let shown = &status["table_notes"];
        // A run of `argus ab` is no session of a person.
        let live = settings["ab_arm"].is_null();
        assert_eq!(
            counted(&shown["closest"]),
            if live { notes.clone() } else { json!([0, 0, 0]) },
            "{settings}"
        );
        let head = match &settings {
            s if s["table_notes"] == "off" => "Off: nothing is worked out.",
            s if s["inject_context"] == false => "Not sent: \"Add graph context\" is off.",
            _ => "1 new table; 1 note of ",
        };
        let said = shown["headline"].as_str().unwrap();
        assert!(said.starts_with(head), "{settings}: {said}");
        assert!(status["duplicate_notes"]["headline"].is_string());
        r.restarted(&cfg, |store| {
            let m = monitor_of(store, "conv-t");
            assert_eq!(counted(&m["behind"]["tables"]), notes, "{settings}");
            assert_eq!(m["told"].as_array().unwrap().len() as u64, notes[2].as_u64().unwrap());
        });
    }
}

/// The note goes out right behind the edit, with the same bytes after a
/// restart, and what came of it is counted on.
#[test]
fn a_note_about_a_table_keeps_its_bytes_and_its_outcome_after_a_restart() {
    let (r, cfg) = with_notes(provider(), &json!({ "table_notes": "on" }));
    std::fs::create_dir_all(r.repo.join("db")).unwrap();
    std::fs::write(r.repo.join("db/0001_accounts.sql"), ACCOUNTS).unwrap();
    r.add_repo();
    let mut items = vec![at(&r.repo), user("hello there")];
    r.forwarded(&asking("conv-t", &items), &[]);
    items.extend(adds(&r, "t1", "db/0002_logins.sql", LOGINS));
    wait_for_schema(&r, |schema| schema.contains("login_events"));
    let first = r.forwarded(&asking("conv-t", &items), &[]);
    assert_eq!(first.len(), items.len() + 1);
    let note = first.last().unwrap();
    assert_eq!(note["role"], "developer");
    let text = note["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains(
            "The edit of db/0002_logins.sql adds the table login_events. The existing table closest to it, by name and columns:\n- shop_events(id, account_id, action) db/0001_accounts.sql:5\n"
        ),
        "{text}"
    );

    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    items.extend(shell("t2", "ls", "a"));
    let second = r.forwarded(&asking("conv-t", &items), &[]);
    assert_extends(&second, &first);
    assert_eq!((second.len(), breaks(&r).0), (items.len() + 1, 0));
    // Codex takes the table out and extends the old one.
    items.extend(adds(
        &r,
        "t3",
        "db/0002_logins.sql",
        "ALTER TABLE shop_events ADD COLUMN ip text;\n",
    ));
    wait_for_schema(&r, |schema| !schema.contains("login_events"));
    let third = r.forwarded(&asking("conv-t", &items), &[]);
    assert_extends(&third, &second);
    let shown = r.json("/argus/api/status")["table_notes"].clone();
    assert_eq!(
        shown["outcomes"]["sent"],
        json!({ "things": 1, "had_read": 0, "new_gone": 1, "calls_old": 0, "old_changed": 1 }),
        "{shown}"
    );
    assert_eq!(shown["closest"]["added"], 1, "counted once");
}

/// The daemon ends while the answer to the request with a new note still
/// streams: no usage came, and the note goes out again all the same.
#[test]
fn a_note_whose_answer_never_ended_keeps_its_bytes_after_a_restart() {
    // The answer to the request with the note stops before its usage.
    let cut = STREAM.split("event: response.completed").next().unwrap().to_string();
    let answer: Answer = Box::new(move |_, _, n| (200, if n == 1 { cut.clone() } else { STREAM.to_string() }));
    let (r, cfg) = with_notes(provider_with(answer), &json!({ "table_notes": "on" }));
    std::fs::create_dir_all(r.repo.join("db")).unwrap();
    std::fs::write(r.repo.join("db/0001_accounts.sql"), ACCOUNTS).unwrap();
    r.add_repo();
    let mut items = vec![at(&r.repo), user("hello there")];
    r.forwarded(&asking("conv-c", &items), &[]);
    items.extend(adds(&r, "t1", "db/0002_logins.sql", LOGINS));
    wait_for_schema(&r, |schema| schema.contains("login_events"));
    let first = r.forwarded(&asking("conv-c", &items), &[]);
    assert_eq!(first.len(), items.len() + 1, "a note");

    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    items.extend(shell("t2", "ls", "a"));
    let second = r.forwarded(&asking("conv-c", &items), &[]);
    assert_extends(&second, &first);
    assert_eq!(second.len(), items.len() + 1);
}

const SLUG: &str = "(text: string): string {
  const lower = text.trim().toLowerCase();
  const words = lower.split(/[^a-z0-9]+/).filter((word) => word.length > 1);
  const short = words.slice(0, 8).join(\"-\");
  return short.padEnd(3, \"x\");
}
";
const TABLE_NOTE: &str = "<argus_context>
From Argus, not the user. The edit of db/0002_logins.sql adds the table login_events. The existing table closest to it, by name and columns:
- shop_events(id, account_id, action) db/0001_accounts.sql:5
If it already holds this, extend it (a column, a kind) and take the new table out. If not, go on.
</argus_context>";
const SAME_NOTE: &str = "<argus_context>
From Argus, not the user. The tree as it is now has the same code twice:
- slugify (pages/billing/export.ts:1-6, new) is the same code as toSlug (pages/lib/strings.ts:1-6, used by 1 file).
Use the old one and take the new one out, unless the two must be able to change separately. If so, say it in one line.
</argus_context>";

/// The whole way: a project with code and tables, and a conversation in which
/// Codex copies a function and adds a table. `on` puts both notes where the thing
/// was just done, with the same bytes from then on, also after a restart. `shadow`
/// sends what Codex sent, and counts the same.
#[test]
fn a_copied_function_and_a_new_table_are_told_or_only_counted() {
    let mut counted = Vec::new();
    for mode in ["on", "shadow"] {
        let (r, mut cfg) = with_notes(provider(), &json!({ "table_notes": mode, "duplicate_notes": mode }));
        // The daemon this test asks is one that has the time, whatever else the computer does.
        cfg.note_time = Duration::from_secs(60);
        let r = r.restarted(&cfg, |_| {});
        for (path, text) in [
            ("db/0001_accounts.sql", ACCOUNTS.to_string()),
            ("pages/lib/strings.ts", format!("export function toSlug{SLUG}")),
            (
                "pages/home.ts",
                "import { toSlug } from \"./lib/strings\";\n\nexport const home = toSlug(\"Home\");\n".to_string(),
            ),
        ] {
            let file = r.repo.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        r.add_repo();

        let note = |text: &str| json!({ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": text }] });
        // What Codex has, and what is to reach the provider.
        let mut items = vec![at(&r.repo), user("hello there")];
        let mut expected = items.clone();
        let ask = |r: &Running, items: &[Value], expected: &[Value]| {
            let raw = serde_json::to_vec(&asking("conv-w", items)).unwrap();
            assert_eq!(r.post("/v1/responses", &raw, &CODEX).0, 200);
            assert_eq!(
                String::from_utf8(r.last().3).unwrap(),
                asking("conv-w", expected).to_string(),
                "{mode}"
            );
            settled(r);
        };
        ask(&r, &items, &expected);

        // The copy. Nothing yet: Codex is still writing.
        let copy = adds(
            &r,
            "w1",
            "pages/billing/export.ts",
            &format!("export function slugify{SLUG}"),
        );
        items.extend(copy.clone());
        expected.extend(copy);
        ask(&r, &items, &expected);
        // The table is told behind its own edit.
        let table = adds(&r, "w2", "db/0002_logins.sql", LOGINS);
        wait_for_schema(&r, |schema| schema.contains("login_events"));
        items.extend(table.clone());
        expected.extend(table);
        if mode == "on" {
            expected.push(note(TABLE_NOTE));
        }
        ask(&r, &items, &expected);
        // The copy when Codex looks at something.
        items.extend(shell("w3", "ls", "a"));
        expected.extend(shell("w3", "ls", "a"));
        if mode == "on" {
            expected.push(note(SAME_NOTE));
        }
        ask(&r, &items, &expected);

        items.extend(shell("w4", "git status", "clean"));
        expected.extend(shell("w4", "git status", "clean"));
        ask(&r, &items, &expected);
        let r = r.restarted(&cfg, |_| {});
        r.wait_ready();
        items.extend(shell("w5", "ls", "b"));
        expected.extend(shell("w5", "ls", "b"));
        ask(&r, &items, &expected);
        assert_eq!(breaks(&r).0, 0);

        let status = r.json("/argus/api/status");
        let (sent, other) = match mode {
            "on" => (["added", "tokens"], ["would_add", "tokens_would_add"]),
            _ => (["would_add", "tokens_would_add"], ["added", "tokens"]),
        };
        for (shown, text) in [
            (&status["table_notes"]["closest"], TABLE_NOTE),
            (&status["duplicate_notes"]["same"], SAME_NOTE),
        ] {
            let tokens = argus_retrieve::budget::count(text);
            assert_eq!(json!([shown[sent[0]], shown[sent[1]]]), json!([1, tokens]), "{shown}");
            assert_eq!(json!([shown[other[0]], shown[other[1]]]), json!([0, 0]), "{shown}");
        }
        let told = if mode == "on" { "sent" } else { "not_sent" };
        counted.push(["table_notes", "duplicate_notes"].map(|setting| {
            let shown = &status[setting];
            let counts = if setting == "table_notes" { "closest" } else { "same" };
            json!([shown[counts]["found"], shown[counts]["silent"], shown["outcomes"][told]])
        }));
    }
    assert_eq!(
        counted[0], counted[1],
        "found, the reasons for silence, and what came of it"
    );
}

#[test]
fn a_text_of_a_profile_keeps_its_bytes_after_a_restart_a_deletion_and_a_change() {
    let (r, cfg) = with_notes(provider(), &json!({ "profile_notes": "on" }));
    r.add_repo();
    let id = r.import_profile("the import", 240)["profile"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let text = r.profiles("/hot")["text"].as_str().unwrap().to_string();
    let mut items = vec![at(&r.repo), user(TOO_SLOW)];
    let first = r.forwarded(&asking("conv-p", &items), &[]);
    assert_eq!(
        (first.len(), says(&first, &text)),
        (3, 1),
        "the very text that is shown"
    );

    assert_eq!(
        r.answer("DELETE", &format!("/argus/api/profiles/{id}")).1["deleted"],
        true
    );
    let file = r.repo.join("orders_api/repo.py");
    let code = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, code.replace("RETURNING id", "RETURNING order_id")).unwrap();
    items.extend(shell("p1", "ls", "a"));
    let second = r.forwarded(&asking("conv-p", &items), &[]);
    assert_extends(&second, &first);
    let r = r.restarted(&cfg, |_| {});
    items.extend(shell("p2", "ls", "b"));
    let third = r.forwarded(&asking("conv-p", &items), &[]);
    assert_extends(&third, &second);
    assert_eq!((third.len(), breaks(&r).0), (second.len() + 2, 0));
    // The folder has none any more.
    let other = [at(&r.repo), user(TOO_SLOW)];
    r.wait_ready();
    assert_eq!(r.forwarded(&asking("conv-q", &other), &[]), other);
    let shown = r.json("/argus/api/status")["profile_notes"].clone();
    assert_eq!(
        json!([shown["asked"], shown["added"], shown["silent"]]),
        json!([2, 1, { "no_profile": 1 }])
    );
}

/// Of two profiles that hold, a message about speed hears of the newer one:
/// the text of the older one says so, and the newer one is not said to be
/// told instead of itself.
#[test]
fn the_text_of_an_older_profile_names_the_newer_one_that_is_told() {
    let (r, _) = with_notes(provider(), &json!({ "profile_notes": "on" }));
    r.add_repo();
    let older = r.import_profile("before the cache", 240)["profile"]["id"].clone();
    r.serving.daemon.advance_clock(60);
    let newer = r.import_profile("after the cache", 200)["profile"]["id"].clone();
    let hot = |id: &Value| r.profiles(&format!("/{}/hot", id.as_str().unwrap()));
    let (of_older, of_newer) = (hot(&older), hot(&newer));
    assert!(of_older["text"].is_string(), "{of_older}");
    assert_eq!(of_older["told_instead"], "after the cache", "{of_older}");
    assert_eq!(of_newer["told_instead"], Value::Null, "{of_newer}");
    assert_eq!(r.profiles("/hot")["id"], newer);
}

#[test]
fn a_profile_is_kept_over_a_restart_and_too_old_after_a_month() {
    let (r, cfg) = with_notes(provider(), &json!({ "profile_notes": "on" }));
    r.add_repo();
    r.import_profile("the import", 240);
    let (list, hot) = (r.profiles(""), r.profiles("/hot"));
    let r = r.restarted(&cfg, |_| {});
    r.wait_ready();
    assert_eq!((r.profiles(""), r.profiles("/hot")), (list, hot));
    r.serving.daemon.advance_clock(32 * 86_400);
    let hot = r.profiles("/hot");
    assert_eq!(
        hot["reason"],
        "The profile was recorded more than 32 days ago; one older than 30 days is not used."
    );
    let items = [at(&r.repo), user(TOO_SLOW)];
    assert_eq!(r.forwarded(&asking("conv-p", &items), &[]), items);
}

/// The folder of code is in a git repository that starts above the folders the
/// daemon may read: nothing from up there is read or shown.
#[test]
fn a_profile_shows_nothing_from_above_the_allowed_folders() {
    let mut inside = None;
    let r = start_tuned(
        provider(),
        |_| {},
        |cfg| {
            let above = cfg.workspaces[0].clone();
            let folder = above.join("allowed/shop");
            std::fs::create_dir_all(above.join(".git")).unwrap();
            std::fs::create_dir_all(folder.join(".git")).unwrap();
            std::fs::create_dir_all(above.join("allowed/plain")).unwrap();
            std::fs::write(above.join("above.py"), "def above():\n    return 'from above'\n").unwrap();
            std::fs::write(folder.join("app.py"), "def app():\n    return 'from inside'\n").unwrap();
            cfg.workspaces = vec![above.join("allowed").canonicalize().unwrap()];
            inside = Some((above.canonicalize().unwrap(), cfg.workspaces[0].clone()));
        },
    );
    let (above, allowed) = inside.unwrap();
    let file = above.join("up.folded");
    std::fs::write(&file, format!("above ({}/above.py:2) 300\n", above.display())).unwrap();
    let import = |repo: &Path| {
        let body = json!({ "path": file.to_string_lossy(), "repo": repo.to_string_lossy() });
        let headers = [("content-type", "application/json")];
        let (status, _, answer) = r.post("/argus/api/profiles/import", body.to_string().as_bytes(), &headers);
        (status, String::from_utf8(answer).unwrap())
    };
    let (status, answer) = import(&allowed.join("plain"));
    assert_eq!(status, 400, "{answer}");
    assert!(answer.contains("plain is not a git repository"), "{answer}");
    let (status, answer) = import(&allowed.join("shop"));
    assert_eq!(status, 200, "{answer}");
    assert!(!answer.contains("from above"), "{answer}");
    let answer: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["profile"]["own_share"], 0.0, "{answer}");
}

/// Codex asks a server of tools at these addresses how to sign in to it, at every start.
#[test]
fn the_provider_is_not_asked_how_to_sign_in_to_the_graph_tools() {
    let r = start();
    for path in [
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/mcp/.well-known/openid-configuration",
    ] {
        assert_eq!(r.get(path), (404, Vec::new()), "{path}");
    }
    assert!(r.received.lock().unwrap().is_empty());
}

/// The template of a request holds words the person did not type.
#[test]
fn only_the_words_a_person_typed_make_a_message_one_about_speed() {
    let r = as_installed(provider());
    r.add_repo();
    r.import_profile("the import", 240);
    r.api("/argus/api/settings", &json!({ "profile_notes": "on" }));
    for (i, (typed, asked)) in [("add a test for the orders", 0), (TOO_SLOW, 1)]
        .into_iter()
        .enumerate()
    {
        let sent = r.forwarded(&asking(&format!("conv-{i}"), &[at(&r.repo), user(typed)]), &[]);
        assert!(enhanced(&sent[1], typed), "{}", text_of(&sent[1]));
        assert_eq!(says(&sent, MEASURED), asked, "{typed}");
        assert_eq!(r.json("/argus/api/status")["profile_notes"]["asked"], asked, "{typed}");
    }
}
