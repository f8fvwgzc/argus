//! What passes between Codex, the daemon and a provider, over real sockets:
//! Codex's list of models, which gets the compaction limit, the reasoning the
//! provider kept from the model, a reasoning level that is changed inside a
//! conversation, and the models of this computer.
use argus_core::codex_setup::{CodexRoute, CodexSetup};
use argus_proxy::server::{serve as serve_here, Config, Daemon, ReadSetup, Serving};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A provider that answers each request with the bytes it was given last.
#[derive(Clone, Default)]
struct Provider {
    answer: Arc<Mutex<Vec<u8>>>,
    /// The first line and the headers of each request, and its body.
    asked: Arc<Mutex<Vec<(String, String)>>>,
}

impl Provider {
    fn start(&self) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    line.make_ascii_lowercase();
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                provider.asked.lock().unwrap().push((head, body));
                let answer = provider.answer.lock().unwrap().clone();
                let _ = stream.write_all(&answer);
            }
        });
        port
    }

    /// Answer with `status`, `headers` and `body` from now on.
    fn answers(&self, status: &str, headers: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        );
        *self.answer.lock().unwrap() = [head.as_bytes(), body].concat();
    }

    fn lists(&self, body: impl AsRef<[u8]>) {
        self.answers(
            "200 OK",
            "Content-Type: application/json\r\nETag: W/\"list-1\"\r\nX-Models-Etag: list-1\r\n",
            body.as_ref(),
        );
    }
}

/// No answer here takes this long.
const LONG: Duration = Duration::from_secs(10);

/// One daemon at a time in this file: each reserves much address space.
static OPEN: Mutex<()> = Mutex::new(());

/// A daemon in front of a [`Provider`], serving on its own port until dropped.
struct Argus {
    base: String,
    provider: Provider,
    agent: ureq::Agent,
    serving: Serving,
    daemon: Arc<Daemon>,
    dir: Arc<tempfile::TempDir>,
    _open: MutexGuard<'static, ()>,
}

fn argus() -> Argus {
    start(Arc::new(tempfile::tempdir().unwrap()), connected())
}

/// Codex as `argus codex connect` leaves it.
fn connected() -> CodexSetup {
    CodexSetup {
        route: CodexRoute::Through,
        ..CodexSetup::default()
    }
}

/// A daemon on the data in `dir`, for a Codex that is set up as `codex` says.
fn start(dir: Arc<tempfile::TempDir>, codex: CodexSetup) -> Argus {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let provider = Provider::default();
    let port = provider.start();
    let mut cfg = Config::new(dir.path().join("data"));
    cfg.port = 0;
    cfg.upstream_api = format!("http://127.0.0.1:{port}/v1");
    cfg.upstream_chatgpt = format!("http://127.0.0.1:{port}/codex");
    cfg.codex_home = Some(dir.path().join("codex"));
    cfg.home = Some(dir.path().join("home"));
    cfg.codex_setup = ReadSetup::new(move || codex.clone());
    let daemon = Daemon::open(cfg).unwrap();
    let serving = serve_here(&daemon).unwrap();
    let addr = serving.address;
    Argus {
        base: format!("http://{addr}"),
        provider,
        agent: ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(LONG))
            .build()
            .into(),
        serving,
        daemon,
        dir,
        _open: open,
    }
}

impl Drop for Argus {
    /// Stop listening and wait until nothing else holds the daemon, so that its
    /// databases are closed.
    fn drop(&mut self) {
        self.serving.end();
        let deadline = Instant::now() + Duration::from_secs(60);
        while Arc::strong_count(&self.daemon) > 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// An answer as a client gets it: the status, the headers and the body, `None`
/// when that broke off.
type Answer = (u16, Vec<(String, String)>, Option<Vec<u8>>);

impl Argus {
    /// Another daemon on the same data, after this one has ended.
    fn restart(self) -> Argus {
        let dir = self.dir.clone();
        drop(self);
        start(dir, connected())
    }

    fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base));
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        let answer = if method == "GET" {
            self.agent.run(request.body(()).unwrap())
        } else {
            self.agent.run(request.body(body.to_vec()).unwrap())
        }
        .unwrap();
        let status = answer.status().as_u16();
        let headers = answer.headers().iter();
        let headers = headers
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string()))
            .collect();
        let mut body = Vec::new();
        let read = answer.into_body().into_reader().read_to_end(&mut body);
        (status, headers, read.is_ok().then_some(body))
    }

    /// The list as Codex asks for it with a ChatGPT sign-in.
    fn list(&self) -> Answer {
        let headers = [
            ("chatgpt-account-id", "acct_1"),
            ("authorization", "Bearer token"),
            ("accept-encoding", "gzip, br"),
        ];
        self.call("GET", "/v1/models?client_version=0.160.0", &headers, b"")
    }

    /// `body` on its way to Codex.
    fn through(&self, body: &str) -> String {
        self.provider.lists(body);
        String::from_utf8(self.list().2.unwrap()).unwrap()
    }

    fn set_limit(&self, limit: u64) {
        self.api("settings", json!({ "compact_limit": limit }));
    }

    fn api(&self, path: &str, body: Value) {
        let json = [("content-type", "application/json")];
        let path = format!("/argus/api/{path}");
        let (status, _, answer) = self.call("POST", &path, &json, body.to_string().as_bytes());
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer.unwrap()));
    }

    fn status(&self) -> Value {
        let (_, _, body) = self.call("GET", "/argus/api/status", &[], b"");
        serde_json::from_slice(&body.unwrap()).unwrap()
    }

    /// `state` and `text` of `compaction` in the status.
    fn compaction(&self) -> (String, String) {
        let status = self.status();
        let word = |key: &str| status["compaction"][key].as_str().unwrap().to_string();
        (word("state"), word("text"))
    }
}

/// A list as a provider may write it, with `limit` where Argus writes it: a
/// spacing of its own, fields Argus does not know, a number and an escape that
/// are others when JSON is read and written again, and names in other places.
fn list(limit: Option<u64>) -> String {
    let (missing, null) = match limit {
        Some(n) => (format!(",\"auto_compact_token_limit\":{n}"), n.to_string()),
        None => (String::new(), "null".to_string()),
    };
    format!(
        r#" {{ "etag":"x", "models" : [
  {{"slug":"gpt-6-luna","name":"\u004cuna }}]","context_window":272000{missing},"weight":1.50,"id":12345678901234567890123}},
  {{ "auto_compact_token_limit" : {null} , "slug":"gpt-6.2-sol", "nested":{{"context_window":1,"slug":"x"}}, "context_window" : 500000 }},
  {{"slug":"limited","context_window":500000,"auto_compact_token_limit":120000}},
  {{"slug":"small","context_window":166666,"auto_compact_token_limit":null}},
  {{"slug":"codex-auto-review","context_window":272000}},
  {{"slug":"unknown","context_window":null}}
], "context_window":900000 }}
"#
    )
}

#[test]
fn codex_gets_the_limit_with_its_list_of_models() {
    let argus = argus();
    argus.provider.lists(list(None));
    let (status, headers, body) = argus.list();
    assert_eq!(status, 200);
    assert_eq!(String::from_utf8(body.unwrap()).unwrap(), list(Some(150_000)));
    let mut kept: Vec<&(String, String)> = headers
        .iter()
        .filter(|(k, _)| k != "connection" && k != "transfer-encoding")
        .collect();
    kept.sort();
    let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
    assert_eq!(
        kept,
        [
            &pair("content-type", "application/json"),
            &pair("etag", "W/\"list-1\""),
            &pair("x-models-etag", "list-1"),
        ]
    );
    let (asked, _) = argus.provider.asked.lock().unwrap()[0].clone();
    assert!(
        asked.starts_with("get /codex/models?client_version=0.160.0 "),
        "{asked}"
    );
    assert!(asked.contains("\naccept-encoding: identity\r\n"), "{asked}");
    assert!(!asked.contains("gzip"), "{asked}");

    let mut told = argus.status()["compaction"].take();
    let at = told["asked_at"].take().as_i64().unwrap();
    assert!((argus.daemon.now() - at).abs() < 60);
    let model = |id: &str, window: Value, own: Value, limit: Value| json!({ "id": id, "window": window, "own": own, "limit": limit });
    assert_eq!(
        told,
        json!({
            "limit": 150_000,
            "now": 150_000,
            "state": "argus",
            "text": "Codex compacts at 150,000 tokens, as set here. 3 other models compact at limits of their own.",
            "config_limit": null,
            "config_source": "",
            "asked_at": null,
            "models": [
                model("gpt-6-luna", json!(272_000), Value::Null, json!(150_000)),
                model("gpt-6.2-sol", json!(500_000), Value::Null, json!(150_000)),
                model("limited", json!(500_000), json!(120_000), json!(120_000)),
                // 90% of its window is less than the limit: Codex compacts there anyway.
                model("small", json!(166_666), Value::Null, Value::Null),
                model("codex-auto-review", json!(272_000), Value::Null, Value::Null),
                model("unknown", Value::Null, Value::Null, Value::Null),
            ],
        })
    );
    // Another Argus knows nothing of a list it did not pass on.
    let argus = argus.restart();
    assert_eq!(argus.compaction().0, "waiting");
}

#[test]
fn a_changed_limit_counts_for_the_next_list() {
    let argus = argus();
    let (state, text) = argus.compaction();
    assert_eq!(state, "waiting");
    assert_eq!(
        text,
        "Codex gets this limit when it next asks Argus for its list of models, which it does with a ChatGPT sign-in; \
         with an API key, set `model_auto_compact_token_limit = 150000` in ~/.codex/config.toml. Chats and issues in \
         Argus have the limit either way."
    );
    let one = r#"{"models":[{"slug":"gpt-6-luna","context_window":272000},{"slug":"codex-auto-review"}]}"#;
    let with = |limit: &str| one.replace("272000", &format!("272000,\"auto_compact_token_limit\":{limit}"));
    assert_eq!(argus.through(one), with("150000"));
    assert_eq!(
        argus.compaction(),
        pair("argus", "Codex compacts at 150,000 tokens, as set here.")
    );

    argus.set_limit(200_000);
    assert_eq!(
        argus.compaction(),
        pair(
            "waiting",
            "Codex gets the new limit with its next list of models: after the next answer in an open conversation, at \
             its start, or within five minutes while it runs."
        )
    );
    assert_eq!(argus.through(one), with("200000"));
    assert_eq!(
        argus.compaction(),
        pair("argus", "Codex compacts at 200,000 tokens, as set here.")
    );

    argus.set_limit(0);
    assert_eq!(
        argus.compaction(),
        pair(
            "off",
            "No limit is set here. Codex goes back to 90% of the model's window with its next list of models: after \
             the next answer in an open conversation, at its start, or within five minutes while it runs."
        )
    );
    assert_eq!(argus.through(one), one);
    assert_eq!(
        argus.compaction(),
        pair(
            "off",
            "No limit is set here, so Codex compacts at 90% of the model's window."
        )
    );
    assert_eq!(argus.status()["compaction"]["models"][0]["limit"], Value::Null);
}

/// With less room than that the conversation would be compacted again after a few steps.
#[test]
fn a_compaction_that_leaves_much_of_a_conversation_raises_the_limit_for_a_day() {
    let argus = argus();
    let one = r#"{"models":[{"slug":"gpt-6-luna","context_window":272000}]}"#;
    let with = |limit: &str| one.replace("272000", &format!("272000,\"auto_compact_token_limit\":{limit}"));
    let ask = |input: &[Value], tokens: i64| {
        let usage =
            json!({ "input_tokens": tokens, "input_tokens_details": { "cached_tokens": 0 }, "output_tokens": 9 });
        let done = json!({ "type": "response.completed", "response": { "id": "r", "output": [], "usage": usage } });
        let answer = format!("event: response.completed\ndata: {done}\n\n");
        let kind = "Content-Type: text/event-stream\r\n";
        argus.provider.answers("200 OK", kind, answer.as_bytes());
        let body = json!({ "model": "gpt-6-luna", "prompt_cache_key": "long", "stream": true, "input": input });
        let headers = [("chatgpt-account-id", "acct_1"), ("content-type", "application/json")];
        let (status, _, body) = argus.call("POST", "/v1/responses", &headers, body.to_string().as_bytes());
        assert_eq!((status, body.is_some()), (200, true));
    };
    let compacted = |summary: &str| {
        let kept = json!({ "type": "compaction", "encrypted_content": summary });
        vec![user("hello"), kept, user("go on")]
    };
    ask(&[user("hello")], 140_000);
    // 90,000 are three fifths of the limit.
    ask(&compacted("one"), 90_000);
    assert_eq!(argus.through(one), with("150000"));
    ask(&compacted("two"), 98_000);
    assert_eq!(argus.through(one), with("170000"));
    let status = argus.status()["compaction"].take();
    assert_eq!((&status["limit"], &status["now"]), (&json!(150_000), &json!(170_000)));
    assert_eq!(
        status["text"],
        "Codex compacts at 170,000 tokens, as set here. A compaction left so much of a conversation that the next one \
         would have come at once, so the limit is 170,000 tokens for now instead of 150,000."
    );
    // The requests after it say nothing of what it left, and less does not bring the limit down at once.
    let mut later = compacted("two");
    later.extend([assistant("Yes."), user("and that")]);
    ask(&later, 160_000);
    ask(&compacted("three"), 20_000);
    assert_eq!(argus.through(one), with("170000"));
    argus.daemon.advance_clock(24 * 3600);
    assert_eq!(argus.through(one), with("150000"));
    // It is looked at without the map after a compaction as well.
    argus.api("settings", json!({ "working_map": "off" }));
    ask(&compacted("four"), 110_000);
    assert_eq!(argus.through(one), with("190000"));
    // Who leaves it to Codex gets no limit from here.
    argus.set_limit(0);
    ask(&compacted("five"), 200_000);
    assert_eq!(argus.through(one), one);
}

#[test]
fn a_second_argus_does_not_touch_the_model_server_of_the_first() {
    let argus = argus();
    let server = argus.dir.path().join("data/local-server.json");
    std::fs::write(&server, "{}").unwrap();
    let second = Daemon::open(Config::new(argus.dir.path().join("data")));
    let error = format!("{:#}", second.err().unwrap());
    assert!(error.starts_with("cannot open the usage log"), "{error}");
    assert!(server.exists());
}

/// A model of this computer behind a server that the user started.
struct Here {
    argus: Argus,
    server: Provider,
}

impl Here {
    /// What the provider lists, with one model that a user can choose.
    const LIST: &str = r#"{"models": [ {"slug":"gpt-6-luna","visibility":"list","priority":3,"weight":1.50},
  {"slug":"codex-auto-review","visibility":"hide"} ], "more": 1}"#;

    fn new() -> Here {
        let (argus, server) = (argus(), Provider::default());
        let address = format!("http://127.0.0.1:{}/v1", server.start());
        argus.api("local-models/add", json!({ "address": address, "served": "small" }));
        let piece =
            |delta: Value, end: Value| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
        let words = piece(json!({ "role": "assistant", "content": "Ready." }), Value::Null);
        let usage = json!({ "choices": [], "usage": { "prompt_tokens": 20, "completion_tokens": 3 } });
        let end = piece(json!({}), json!("stop"));
        let answer = format!("data: {words}\n\ndata: {end}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
        server.answers("200 OK", "Content-Type: text/event-stream\r\n", answer.as_bytes());
        argus.provider.lists(Here::LIST);
        Here { argus, server }
    }

    fn post(&self, path: &str, more: &[(&str, &str)], body: &Value) -> (u16, String) {
        let headers = [
            &[("chatgpt-account-id", "acct_1"), ("content-type", "application/json")],
            more,
        ];
        let body = body.to_string();
        let (status, _, answer) = self.argus.call("POST", path, &headers.concat(), body.as_bytes());
        (status, String::from_utf8(answer.unwrap()).unwrap())
    }

    /// The bodies that the server here and the provider got.
    fn asked(&self) -> (Vec<String>, Vec<String>) {
        let of = |who: &Provider| {
            let asked = who.asked.lock().unwrap();
            let bodies = asked.iter().map(|(_, body)| body.clone());
            bodies.filter(|body| !body.is_empty()).collect()
        };
        (of(&self.server), of(&self.argus.provider))
    }
}

fn to_local(input: &[Value]) -> Value {
    json!({ "model": "local/small", "instructions": "Be short.", "stream": true, "input": input })
}

#[test]
fn a_model_of_this_computer_is_in_the_list_while_the_user_wants_it() {
    let here = Here::new();
    let listed = || String::from_utf8(here.argus.list().2.unwrap()).unwrap();
    let all = listed();
    let body: Value = serde_json::from_str(&all).unwrap();
    let own = body["models"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&own["slug"], &own["visibility"]),
        (&json!("local/small"), &json!("list"))
    );
    assert!(own["context_window"].is_u64(), "{own}");
    // The provider's keep every byte.
    let (before, _) = Here::LIST.split_once(" ], ").unwrap();
    assert!(all.starts_with(before) && all.ends_with("], \"more\": 1}"), "{all}");
    here.argus.api("local-models", json!({ "on": false }));
    assert_eq!(listed(), Here::LIST);
    here.argus.api("local-models", json!({ "on": true }));
    assert_eq!(listed(), all);
    here.argus.api("local-models/model/small", json!({ "remove": true }));
    assert_eq!(listed(), Here::LIST);
    // A Codex that has it still in its list hears so, and the provider does not hear of it.
    let (status, text) = here.post("/v1/responses", &[], &to_local(&[user("hello")]));
    assert_eq!(status, 400);
    assert!(
        text.contains("Argus has no model local/small on this computer"),
        "{text}"
    );
    let (local, provider) = here.asked();
    assert!(local.is_empty() && provider.is_empty(), "{local:?} {provider:?}");
}

#[test]
fn a_model_of_this_computer_answers_and_nothing_of_it_goes_to_the_provider() {
    let here = Here::new();
    let request = to_local(&[user("hello")]);
    let (status, text) = here.post("/v1/responses", &[], &request);
    assert_eq!(status, 200, "{text}");
    assert!(text.contains("response.completed") && text.contains("Ready."), "{text}");
    let (local, _) = here.asked();
    let [asked] = &local[..] else { panic!("{local:?}") };
    let asked: Value = serde_json::from_str(asked).unwrap();
    assert_eq!(asked["model"], "small");
    assert!(asked["messages"].to_string().contains("hello"), "{asked}");
    // What else Codex can ask a provider has no answer here.
    for path in [
        "/v1/responses/compact",
        "/v1/chat/completions",
        "/v1/alpha/search",
        "/v1/memories",
    ] {
        let (status, text) = here.post(path, &[], &request);
        assert_eq!(status, 400, "{path}: {text}");
        assert!(text.contains("cannot do this"), "{text}");
    }
    // A page in a browser gets nothing of it.
    for origin in ["https://example.com", "null"] {
        let (status, text) = here.post("/v1/responses", &[("origin", origin)], &request);
        assert_eq!(status, 403, "{origin}: {text}");
    }
    let (local, provider) = here.asked();
    assert_eq!((local.len(), provider.len()), (1, 0), "{provider:?}");
}

#[test]
fn a_summary_of_a_model_here_reaches_the_provider_as_plain_words() {
    let here = Here::new();
    let trigger = json!({ "type": "compaction_trigger" });
    let (_, text) = here.post("/v1/responses", &[], &to_local(&[user("hello"), trigger]));
    let done = text.lines().filter_map(|line| line.strip_prefix("data: "));
    let done = done.filter_map(|data| serde_json::from_str::<Value>(data).ok());
    let mut items = done.filter(|event| event["type"] == "response.output_item.done");
    let item = items.next().unwrap()["item"].clone();
    assert_eq!(items.count(), 0);
    assert_eq!(item["type"], "compaction");
    assert!(
        item["encrypted_content"].as_str().unwrap().ends_with("Ready."),
        "{item}"
    );

    let done = json!({ "type": "response.completed", "response": { "id": "r", "output": [] } });
    let answer = format!("event: response.completed\ndata: {done}\n\n");
    let kind = "Content-Type: text/event-stream\r\n";
    here.argus.provider.answers("200 OK", kind, answer.as_bytes());
    let input = [user("hello"), item, user("go on")];
    let of_the_provider = |key: Option<&str>| {
        let mut body = json!({ "model": "gpt-6-luna", "stream": true, "input": input });
        if let Some(key) = key {
            body["prompt_cache_key"] = json!(key);
        }
        assert_eq!(here.post("/v1/responses", &[], &body).0, 200);
        let sent = here.asked().1.pop().unwrap();
        assert!(
            !sent.contains("argus-local-1") && !sent.contains("\"compaction\""),
            "{sent}"
        );
        let sent: Value = serde_json::from_str(&sent).unwrap();
        let words = |item: &&Value| item["type"] == "message" && item.to_string().contains("Ready.");
        sent["input"].as_array().unwrap().iter().find(words).cloned().unwrap()
    };
    // The same bytes each time, in a conversation that Argus knows and in one without a name.
    let first = of_the_provider(Some("one"));
    assert_eq!(first["role"], "user");
    assert_eq!(first, of_the_provider(Some("one")));
    assert_eq!(first, of_the_provider(None));
}

/// Codex asks for its list of models again when an answer names another one than it has.
#[test]
fn an_open_conversation_is_told_once_of_another_limit() {
    let argus = argus();
    let ask = |key: &str, more: &[(&str, &str)], input: &[Value]| {
        let headers = [
            &[("chatgpt-account-id", "acct_1"), ("content-type", "application/json")],
            more,
        ];
        let body = json!({ "model": "gpt-6-luna", "prompt_cache_key": key, "input": input });
        let (_, headers, _) = argus.call("POST", "/v1/responses", &headers.concat(), body.to_string().as_bytes());
        let tags = headers.iter().filter(|(name, _)| name == "x-models-etag");
        tags.map(|(_, tag)| tag.clone()).collect::<Vec<_>>().join(" and ")
    };
    let answers = |status: &str| {
        let headers = "Content-Type: text/event-stream\r\nX-Models-Etag: list-1\r\n";
        argus.provider.answers(status, headers, b"data: {}\n\n");
    };
    answers("200 OK");
    argus.provider.lists(list(None).as_bytes());
    // One that goes on since before Argus was started: nobody knows what its Codex has.
    let old = [user("hello"), assistant("Hi."), user("go on")];
    assert_eq!(ask("old", &[], &old), "argus-150000");
    // One that begins has read the list. That can be five minutes old, from before the start.
    assert_eq!(ask("first", &[], &[user("hello")]), "argus-150000");
    argus.list();
    for key in ["old", "first"] {
        assert_eq!(ask(key, &[], &old), "list-1", "{key}");
    }
    assert_eq!(
        ask("early", &[], &[user("hello")]),
        "list-1",
        "from here since the start"
    );
    argus.daemon.advance_clock(600);
    assert_eq!(ask("late", &[], &[user("hello")]), "list-1");
    // A terminal can stand open for long before the first word: the id says since when.
    let before = "019c0000-0000-7000-8000-000000000001";
    assert_eq!(ask(before, &[], &[user("hello")]), "argus-150000");

    argus.set_limit(200_000);
    argus.list();
    assert_eq!(
        ask("soon", &[], &[user("hello")]),
        "argus-200000",
        "it was changed just now"
    );
    argus.set_limit(150_000);
    argus.list();
    argus.set_limit(200_000);
    let compaction = [("x-codex-turn-metadata", r#"{"request_kind":"compaction"}"#)];
    assert_eq!(
        ask("late", &compaction, &[user("hello")]),
        "list-1",
        "Codex does not look there"
    );
    answers("400 Bad Request");
    assert_eq!(ask("late", &[], &[user("hello")]), "list-1", "nor there");
    answers("200 OK");
    // Stopped before that answer came: nobody asks for the list, so the next one says it again.
    assert_eq!(ask("late", &[], &[user("hello")]), "argus-200000");
    for key in ["late", "old", "early"] {
        assert_eq!(ask(key, &[], &[user("hello")]), "argus-200000", "{key}");
        argus.list();
        assert_eq!(ask(key, &[], &[user("hello")]), "list-1", "{key}");
    }
    assert_eq!(ask("new", &[], &[user("hello")]), "argus-200000");
    // They share a list. One has it again with the limit of before, which the other had.
    argus.set_limit(150_000);
    assert_eq!(ask("new", &[], &[user("hello")]), "argus-150000");
    argus.list();
    // It is told each time, however often that happens.
    for _ in 0..4 {
        argus.set_limit(200_000);
        assert_eq!(ask("late", &[], &[user("hello")]), "argus-200000");
        argus.list();
        assert_eq!(ask("late", &[], &[user("hello")]), "list-1");
        argus.set_limit(150_000);
        argus.list();
    }
    argus.set_limit(200_000);
    argus.list();
    // An agent reads the list when it begins, whatever was said before in the conversation it works for.
    let agent = [("x-openai-subagent", "collab_spawn")];
    argus.daemon.advance_clock(600);
    assert_eq!(ask("agent", &agent, &old), "list-1");
    argus.set_limit(0);
    assert_eq!(ask("agent", &agent, &old), "argus-0");
    // One that does not ask here is not told for ever.
    let told: Vec<String> = (0..5).map(|_| ask("late", &[], &[user("hello")])).collect();
    assert_eq!(told, ["argus-0", "argus-0", "argus-0", "list-1", "list-1"]);

    // With an API key Codex never asks for that list.
    let key = |argus: &Argus| {
        let body = json!({ "model": "gpt-6-luna", "prompt_cache_key": "key", "input": [user("hello")] });
        let of = [("thread-id", "key")];
        argus.call("POST", "/v1/responses", &of, body.to_string().as_bytes()).1
    };
    assert!(key(&argus).contains(&pair("x-models-etag", "list-1")));
}

fn pair(state: &str, text: &str) -> (String, String) {
    (state.to_string(), text.to_string())
}

#[test]
fn what_is_no_list_of_codex_s_models_goes_through_byte_for_byte() {
    let argus = argus();
    let key = [("authorization", "Bearer key")];
    let one = r#"{"slug":"gpt-6-luna","context_window":272000}"#;
    let listed = format!(r#"{{"models":[{one}]}}"#);
    let big = |bytes: usize| {
        let rest = listed.len() + r#","pad":"""#.len();
        let pad = " ".repeat(bytes - rest);
        listed.replace("]}", &format!(r#"],"pad":"{pad}"}}"#))
    };
    const MOST: usize = 8 * 1024 * 1024;
    let bodies: Vec<Vec<u8>> = vec![
        // What an API key gets.
        br#"{"object":"list","data":[{"id":"gpt-6-luna","object":"model","context_window":272000}]}"#.to_vec(),
        b"".to_vec(),
        b"null".to_vec(),
        b"<html>busy</html>".to_vec(),
        listed[..listed.len() - 2].into(),
        format!("{listed}}}").into(),
        [listed.as_bytes(), b"\xff"].concat(),
        listed.replace("luna", "\u{0}").into(),
        b"{\"models\":[{\"slug\":\"\xff\",\"context_window\":272000}]}".to_vec(),
        format!(r#"[{listed}]"#).into(),
        format!(r#"{{"models":{one}}}"#).into(),
        format!(r#"{{"models":[{one},7]}}"#).into(),
        // Codex reads none of these either.
        format!(r#"{{"models":[{one},{{"context_window":272000}}]}}"#).into(),
        format!(r#"{{"models":[{one}],"models":[{one}]}}"#).into(),
        listed.replace("272000", r#"272000,"context_window":272000"#).into(),
        listed.replace("272000", "\"272000\"").into(),
        listed.replace("272000", "-1").into(),
        listed
            .replace("272000", r#"272000,"auto_compact_token_limit":"none""#)
            .into(),
        big(MOST + 1).into(),
    ];
    for body in &bodies {
        argus.provider.lists(body);
        let shown = String::from_utf8_lossy(&body[..body.len().min(120)]).to_string();
        for answer in [argus.call("GET", "/v1/models", &key, b""), argus.list()] {
            assert_eq!(answer.0, 200);
            assert!(answer.2.as_ref() == Some(body), "changed or cut: {shown}");
        }
        let (state, text) = argus.compaction();
        assert_eq!(state, "waiting", "{shown}");
        assert!(
            text.starts_with("Argus could not read Codex's list of models"),
            "{shown}: {text}"
        );
    }
    // Nothing but the size kept the last one from its limit.
    let full = big(MOST);
    assert_eq!(full.len(), MOST);
    assert!(argus
        .through(&full)
        .contains("272000,\"auto_compact_token_limit\":150000}"));

    // A list, but not one that may be changed: compressed, an error, or not
    // asked for as one.
    let headers = "Content-Type: application/json\r\n";
    argus.provider.answers(
        "200 OK",
        &format!("{headers}Content-Encoding: gzip\r\n"),
        listed.as_bytes(),
    );
    let (_, got, body) = argus.list();
    assert_eq!(body.unwrap(), listed.as_bytes());
    assert!(got.contains(&("content-encoding".to_string(), "gzip".to_string())));
    let (state, text) = argus.compaction();
    assert!(
        state == "waiting" && text.starts_with("Argus could not read"),
        "{state}: {text}"
    );
    for status in ["401 Unauthorized", "500 Internal Server Error", "203 Changed"] {
        argus.provider.answers(status, headers, listed.as_bytes());
        let (code, _, body) = argus.list();
        assert!(status.starts_with(&code.to_string()));
        assert_eq!(body.unwrap(), listed.as_bytes(), "{status}");
    }
    argus.provider.lists(&listed);
    for (method, path) in [
        ("GET", "/v1/models/gpt-6-luna"),
        ("GET", "/v1/my-models"),
        ("POST", "/v1/models"),
    ] {
        let (_, _, body) = argus.call(method, path, &key, b"{}");
        assert_eq!(body.unwrap(), listed.as_bytes(), "{method} {path}");
    }
}

#[test]
fn a_list_with_an_api_key_says_nothing_of_codex() {
    let argus = argus();
    argus
        .provider
        .lists(r#"{"object":"list","data":[{"id":"gpt-6-luna"}]}"#);
    argus.call("GET", "/v1/models", &[("authorization", "Bearer key")], b"");
    let told = argus.status()["compaction"].take();
    assert_eq!(told["state"], "waiting");
    assert_eq!(told["asked_at"], Value::Null);
    assert!(told["text"]
        .as_str()
        .unwrap()
        .starts_with("Codex gets this limit when it next asks"));

    // A Codex that had the list goes on with a key, and asks for none any more.
    // Another program with a key says nothing of Codex.
    argus.through(&list(None));
    let ask = |headers: &[(&str, &str)]| {
        argus.call("POST", "/v1/responses", headers, b"{}");
        argus.compaction().0
    };
    let (thread, key) = (("thread-id", "conv-1"), ("authorization", "Bearer key"));
    assert_eq!(ask(&[thread, key, ("chatgpt-account-id", "acct_1")]), "argus");
    assert_eq!(ask(&[key]), "argus");
    assert_eq!(ask(&[thread, key]), "waiting");
    assert_eq!(argus.status()["compaction"]["models"], json!([]));
    argus.through(&list(None));
    assert_eq!(argus.compaction().0, "argus");
}

#[test]
fn an_answer_that_breaks_off_is_seen_to_at_once() {
    let argus = argus();
    let cut_short = |argus: &Argus| {
        let mut answer = argus.provider.answer.lock().unwrap();
        let most = answer.len() - 40;
        answer.truncate(most);
    };
    argus.provider.lists(list(None));
    cut_short(&argus);
    let asked = Instant::now();
    let (status, _, body) = argus.list();
    assert_eq!((status, body), (200, None));
    // Codex keeps the list it had, so nothing is said of this one.
    assert_eq!(argus.status()["compaction"]["asked_at"], Value::Null);
    let headers = "Content-Type: text/event-stream\r\n";
    argus.provider.answers("200 OK", headers, &[b' '; 100]);
    cut_short(&argus);
    let (status, _, body) = argus.call("POST", "/v1/responses", &[], b"{}");
    assert_eq!((status, body), (200, None));
    assert!(asked.elapsed() < LONG, "the client waited: {:?}", asked.elapsed());
}

#[test]
fn a_limit_in_codex_s_own_settings_is_the_one_that_counts() {
    let codex = CodexSetup {
        compact_limit: Some((1_200_000, "/etc/codex/managed_config.toml".to_string())),
        ..CodexSetup::default()
    };
    let argus = start(Arc::new(tempfile::tempdir().unwrap()), codex);
    let told = pair(
        "config",
        "/etc/codex/managed_config.toml sets a limit of 1,200,000 tokens, and that wins over the setting here.",
    );
    assert_eq!(argus.compaction(), told);
    argus.through(&list(None));
    assert_eq!(argus.compaction(), told);
    argus.set_limit(0);
    assert_eq!(argus.compaction(), told);
    let status = argus.status()["compaction"].take();
    assert_eq!(status["config_limit"], 1_200_000);
    assert_eq!(status["config_source"], "/etc/codex/managed_config.toml");
    assert_eq!(status["limit"], 0);
}

#[test]
fn a_codex_that_is_not_connected_is_not_said_to_have_the_limit() {
    let open = "Codex is not connected to Argus, so it compacts at a limit of its own. Chats and issues in Argus have \
                the limit set here.";
    let elsewhere = "Codex's requests do not go through Argus, so it compacts at a limit of its own. To set this one, \
                     write `model_auto_compact_token_limit = 150000` into ~/.codex/config.toml. Chats and issues in \
                     Argus have it either way.";
    let company = CodexRoute::Elsewhere("Codex uses the provider 'acme' (config.toml).".to_string());
    for (route, text) in [(CodexRoute::Open, open), (company, elsewhere)] {
        let codex = CodexSetup {
            route,
            ..CodexSetup::default()
        };
        let argus = start(Arc::new(tempfile::tempdir().unwrap()), codex);
        assert_eq!(argus.compaction(), pair("waiting", text));
        // The Codex of a chat asks for the list through Argus.
        argus.through(&list(None));
        assert_eq!(argus.compaction(), pair("waiting", text));
        argus.set_limit(0);
        assert_eq!(argus.compaction().0, "off");
    }
}

#[test]
fn a_list_in_which_no_model_takes_the_limit_says_so() {
    let argus = argus();
    let own = r#"{"models":[{"slug":"a","context_window":500000,"auto_compact_token_limit":200000},{"slug":"b","context_window":100000}]}"#;
    assert_eq!(argus.through(own), own);
    assert_eq!(
        argus.compaction(),
        pair(
            "waiting",
            "The limit set here is not used: every model in Codex's list has one of its own, or a window too small for it."
        )
    );
    let one = own.replace("100000", "300000");
    assert!(argus
        .through(&one)
        .ends_with("300000,\"auto_compact_token_limit\":150000}]}"));
    assert_eq!(
        argus.compaction(),
        pair(
            "argus",
            "Codex compacts at 150,000 tokens, as set here. a compacts at a limit of its own."
        )
    );
}

impl Argus {
    /// Send a request of the conversation `key`, which the provider answers with
    /// the stream `closing` ends, and return the row of its session.
    fn answered(&self, key: &str, closing: &Value) -> Value {
        let stream = format!(
            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"input_transformations\":[]}}}}\n\n\
             event: {}\ndata: {closing}\n\n",
            closing["type"].as_str().unwrap()
        );
        self.provider
            .answers("200 OK", "Content-Type: text/event-stream\r\n", stream.as_bytes());
        assert_eq!(self.ask(key, &[user(QUESTION)]), stream, "relayed as it came");
        self.row(key)
    }

    /// The answer to `input` in the conversation `key`, at the level `medium`.
    fn ask(&self, key: &str, input: &[Value]) -> String {
        self.ask_model("gpt-test", key, input)
    }

    fn ask_model(&self, model: &str, key: &str, input: &[Value]) -> String {
        let request = json!({
            "model": model,
            "prompt_cache_key": key,
            "input": input,
            "reasoning": { "effort": "medium", "summary": "auto" },
            "stream": true,
        });
        let json = [("content-type", "application/json")];
        let (status, _, body) = self.call("POST", "/v1/responses", &json, request.to_string().as_bytes());
        assert_eq!(status, 200);
        String::from_utf8(body.unwrap()).unwrap()
    }

    fn row(&self, key: &str) -> Value {
        let status = self.status();
        let rows = status["sessions"].as_array().unwrap();
        rows.iter().find(|row| row["id"] == key).unwrap().clone()
    }
}

const QUESTION: &str = "why is the refund rounded twice";

fn user(text: &str) -> Value {
    json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] })
}

fn assistant(text: &str) -> Value {
    json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] })
}

/// The closing event of an answer that read a request without these items.
fn completed(withheld: Value) -> Value {
    json!({ "type": "response.completed", "response": {
        "usage": { "input_tokens": 1200, "output_tokens": 30 },
        "input_transformations": withheld,
    } })
}

fn removed(id: &str, reason: &str) -> Value {
    json!({ "id": id, "type": "reasoning", "action": "removed", "reason": reason })
}

#[test]
fn reasoning_the_provider_kept_from_the_model_is_counted_once_and_over_a_restart() {
    let argus = argus();
    let key = "conv-1";
    for nothing in [json!([]), Value::Null, json!("none"), json!([1, null, {}])] {
        let row = argus.answered(key, &completed(nothing));
        assert!(row.get("withheld_reasoning").is_none(), "{row}");
    }
    // Every later answer names an item again, for as long as it is in the history.
    let mut items = vec![
        removed("rs_1", "turn_boundary"),
        json!({ "id": "rs_2", "type": "reasoning", "action": "kept", "reason": "prefix_mismatch" }),
        json!({ "id": "msg_1", "type": "message", "action": "removed", "reason": "prefix_mismatch" }),
        removed("rs_3", "prefix_mismatch"),
    ];
    for _ in 0..2 {
        let row = argus.answered(key, &completed(json!(items)));
        assert_eq!(
            row["withheld_reasoning"],
            json!({ "items": 2, "reasons": { "prefix_mismatch": 1, "turn_boundary": 1 } })
        );
    }
    let argus = argus.restart();
    assert_eq!(argus.row(key)["withheld_reasoning"]["items"], 2);
    // The same again, one of them for another reason now, and new ones: a reason
    // Argus does not know, and what is no reason at all.
    items[0] = removed("rs_1", "prefix_mismatch");
    items.push(removed("rs_4", "new_reason"));
    items.push(removed("rs_5", "<b>Not a name</b>"));
    items.push(json!({ "type": "reasoning", "action": "removed" }));
    let counted =
        json!({ "items": 5, "reasons": { "new_reason": 1, "other": 2, "prefix_mismatch": 1, "turn_boundary": 1 } });
    for _ in 0..2 {
        let row = argus.answered(key, &completed(json!(items)));
        assert_eq!(row["withheld_reasoning"], counted);
        assert_eq!(row["input_tokens"].as_i64().unwrap() % 1200, 0, "the usage is read too");
    }
    // Another conversation has its own count, also of an answer that failed
    // without a word on what it used, and of one that was not streamed.
    let failed = json!({ "type": "response.failed", "response": { "input_transformations": [removed("rs_1", "model_mismatch")] } });
    let row = argus.answered("conv-2", &failed);
    let one = |reason: &str| json!({ "items": 1, "reasons": { reason: 1 } });
    assert_eq!(row["withheld_reasoning"], one("model_mismatch"));
    let whole = completed(json!([removed("rs_1", "end_user_mismatch")]))["response"].to_string();
    argus
        .provider
        .answers("200 OK", "Content-Type: application/json\r\n", whole.as_bytes());
    assert_eq!(argus.ask("conv-3", &[user(QUESTION)]), whole);
    assert_eq!(argus.row("conv-3")["withheld_reasoning"], one("end_user_mismatch"));
    assert_eq!(argus.row(key)["withheld_reasoning"], counted);
}

#[test]
fn a_model_that_codex_does_not_find_in_its_list_is_named_as_one_without_the_limit() {
    let argus = argus();
    let list = r#"{"models":[{"slug":"gpt-6-luna","context_window":272000}]}"#;
    let used = |argus: &Argus, model: &str| {
        let answer = completed(Value::Null)["response"].to_string();
        let headers = "Content-Type: application/json\r\n";
        argus.provider.answers("200 OK", headers, answer.as_bytes());
        argus.daemon.advance_clock(1);
        argus.ask_model(model, &format!("conv-{model}"), &[user(QUESTION)]);
    };
    let all = "Codex compacts at 150,000 tokens, as set here.";
    let but = |model: &str| {
        pair(
            "argus",
            &format!(
                "{all} {model} is not in Codex's list of models, so it has the limit only in the chats and issues \
                 of Argus. To set it everywhere, write `model_auto_compact_token_limit = 150000` into ~/.codex/config.toml."
            ),
        )
    };
    argus.through(list);
    // The entry counts for every model whose name starts with its own, also
    // behind the name of a provider.
    for model in ["gpt-6-luna", "gpt-6-luna-2026-12-01", "openai/gpt-6-luna"] {
        used(&argus, model);
        assert_eq!(argus.compaction(), pair("argus", all), "{model}");
    }
    used(&argus, "gpt-6");
    assert_eq!(argus.compaction(), but("gpt-6"));
    used(&argus, "openai/gpt-9-nova");
    assert_eq!(argus.compaction(), but("openai/gpt-9-nova"), "the newest of them");
    // Work with another model since, or a restart, does not change that.
    used(&argus, "gpt-6-luna");
    let argus = argus.restart();
    assert_eq!(argus.compaction().0, "waiting");
    argus.through(list);
    assert_eq!(argus.compaction(), but("openai/gpt-9-nova"));
    // A day without them does.
    argus.daemon.advance_clock(25 * 3600);
    assert_eq!(argus.compaction(), pair("argus", all));
}

/// The item with which newer versions of Codex change the reasoning level.
fn level(effort: &str) -> Value {
    json!({ "type": "configuration_update", "reasoning": { "effort": effort } })
}

/// Of a function nothing calls: a task the router calls small.
const SMALL: &str = "shout_text should trim whitespace";

impl Argus {
    /// A project with a graph; returns the opening item of a conversation in it.
    fn project(&self) -> Value {
        let shop = self.dir.path().join("work/shop");
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot/orders_api");
        std::fs::create_dir_all(&shop).unwrap();
        for file in std::fs::read_dir(from).unwrap() {
            let file = file.unwrap();
            if file.file_type().unwrap().is_file() {
                std::fs::copy(file.path(), shop.join(file.file_name())).unwrap();
            }
        }
        std::fs::write(
            shop.join("strings.py"),
            "def shout_text(text):\n    \"\"\"Upper-case a line of text.\"\"\"\n    return text.upper()\n",
        )
        .unwrap();
        let shop = shop.canonicalize().unwrap();
        self.api("repos", json!({ "path": shop }));
        let until = Instant::now() + Duration::from_secs(60);
        while self.status()["repos"][0]["state"] != "ready" {
            assert!(Instant::now() < until, "{}", self.status()["repos"]);
            std::thread::sleep(Duration::from_millis(50));
        }
        user(&format!(
            "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
            shop.display()
        ))
    }

    /// The level and the items the provider got when [`Argus::ask`] sent `input`.
    fn sent(&self, key: &str, input: &[Value]) -> (String, Vec<Value>) {
        let answer = completed(Value::Null)["response"].to_string();
        let headers = "Content-Type: application/json\r\n";
        self.provider.answers("200 OK", headers, answer.as_bytes());
        self.ask(key, input);
        let (_, body) = self.provider.asked.lock().unwrap().last().unwrap().clone();
        // An item that is not Argus's to change keeps its bytes.
        for update in input.iter().filter(|item| item["type"] == "configuration_update") {
            assert!(body.contains(&update.to_string()), "{body}");
        }
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["reasoning"]["summary"], "auto");
        let effort = body["reasoning"]["effort"].as_str().unwrap().to_string();
        (effort, body["input"].as_array().unwrap().clone())
    }
}

#[test]
fn a_level_set_inside_the_conversation_is_no_history_and_no_change_of_it() {
    let argus = argus();
    // Its coin gives a line of Argus's to one conversation and not to the other.
    argus.api("settings", json!({ "focus_line": "off" }));
    let here = argus.project();
    let (_, plain) = argus.sent("conv-plain", &[here.clone(), user(SMALL)]);
    assert!(plain.len() == 3, "Argus's context behind the message: {plain:?}");
    assert_ne!(plain[1], user(SMALL), "sent in its template");

    // The first request of a newer Codex: the same, with the level behind it.
    let first = [here, user(SMALL), level("high")];
    let (effort, sent) = argus.sent("conv-level", &first);
    assert_eq!(sent[..3], plain[..]);
    assert_eq!((effort.as_str(), &sent[3..]), ("medium", &[level("high")][..]));
    let row = argus.row("conv-level");
    assert_eq!(
        (&row["effort"], &row["packs_added"]),
        (&json!("high"), &json!(1)),
        "{row}"
    );
    assert_eq!(argus.row("conv-plain")["effort"], "medium");
    let copies = argus.status()["monitor"]["copies"].take();
    assert_eq!(copies["no_parent"]["sessions"], 0, "{copies}");

    // The next message, with another level: what was sent stays, the new one is
    // handled as new, and an update of something else leaves the level alone.
    let answer =
        json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Done." }] });
    let format = json!({ "type": "configuration_update", "text": { "format": { "type": "text" } } });
    let next = [
        &first[..],
        &[answer, user("and why is it upper-case at all"), level("low"), format],
    ]
    .concat();
    let (effort, again) = argus.sent("conv-level", &next);
    assert_eq!(again[..4], sent[..]);
    assert_eq!(effort, "medium");
    assert_ne!(again[5], next[4], "sent in its template");
    assert_eq!(argus.row("conv-level")["effort"], "low");
    let argus = argus.restart();
    assert_eq!(argus.row("conv-level")["effort"], "low");
}

#[test]
fn the_router_leaves_a_level_alone_that_is_set_inside_the_conversation() {
    let argus = argus();
    let here = argus.project();
    argus.api("settings", json!({ "router_apply": "low-only" }));
    let small = [here, user(SMALL)];
    let applied = |key: &str| {
        let row = argus.row(key);
        assert_eq!(row["recommended_level"], "low", "{row}");
        (
            row["applied_level"].as_str().unwrap().to_string(),
            row["effort"].clone(),
        )
    };
    assert_eq!(argus.sent("conv-plain", &small).0, "low");
    assert_eq!(applied("conv-plain"), ("low".to_string(), json!("low")));
    let with_level = [&small[..], &[level("medium")]].concat();
    assert_eq!(argus.sent("conv-level", &with_level).0, "medium");
    assert_eq!(applied("conv-level"), (String::new(), json!("medium")));
    // The first conversation goes on in a newer Codex. Its requests keep the level
    // they always had, for the cache; the item decides.
    let (effort, _) = argus.sent("conv-plain", &with_level);
    assert_eq!(
        (effort.as_str(), &argus.row("conv-plain")["effort"]),
        ("low", &json!("medium"))
    );
}

#[test]
fn the_skills_that_fit_go_with_a_message_to_a_model_here_and_the_api_changes_them() {
    let here = Here::new();
    let dir = here.argus.dir.path();
    for (name, about) in [
        ("kubernetes", "Kubernetes clusters, pods and ingress."),
        ("pdf", "Merge PDF files."),
    ] {
        let folder = dir.join("home/.agents/skills").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let text = format!("---\nname: {name}\ndescription: {about}\n---\n\nHow to do it.\n");
        std::fs::write(folder.join("SKILL.md"), text).unwrap();
    }
    let skills = |change: Option<Value>| -> Value {
        if let Some(change) = change {
            here.argus.api("skills", change);
        }
        serde_json::from_slice(&here.argus.call("GET", "/argus/api/skills", &[], b"").2.unwrap()).unwrap()
    };
    let all = skills(None);
    assert_eq!((&all["on"], &all["codex_list"]), (&json!(true), &json!(true)));
    assert_eq!(all["skills"][0]["name"], "kubernetes");

    let environment = user(&format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        dir.display()
    ));
    let asked = user("why do the pods of the kubernetes cluster restart");
    let first = [environment, asked];
    let later = [
        &first[..],
        &[assistant("They run out of memory."), user("fix this please")],
    ]
    .concat();
    for input in [&first[..], &later] {
        let (status, text) = here.post("/v1/responses", &[], &to_local(input));
        assert_eq!(status, 200, "{text}");
    }
    let got: Vec<Value> = here
        .asked()
        .0
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    let told = got[0]["messages"].to_string();
    assert!(
        told.contains("- kubernetes: Kubernetes clusters, pods and ingress"),
        "{told}"
    );
    assert!(!told.contains("- pdf:"), "{told}");
    // The second request begins with the bytes of the first, and names nothing again.
    let (one, two) = (
        got[0]["messages"].as_array().unwrap(),
        got[1]["messages"].as_array().unwrap(),
    );
    assert_eq!(one[..], two[..one.len()]);
    assert_eq!(got[1].to_string().matches("- kubernetes:").count(), 1);

    let off = skills(Some(json!({ "skills": { "kubernetes": "off" } })));
    assert_eq!(off["skills"][0]["state"], "off");
    let other = [first[0].clone(), user("why does the kubernetes cluster lose its pods")];
    here.post("/v1/responses", &[], &to_local(&other));
    assert!(!here.asked().0[2].contains("skills_that_may_fit"));
}
