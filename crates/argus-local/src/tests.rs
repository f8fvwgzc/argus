//! The whole way of a request, with stand-ins for the program that runs a model and for other
//! servers on this computer.

use super::*;
use argus_core::process;
use argus_projects::Call;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

/// A model server with the answers that a test gives it; the last one again and again.
struct Stand {
    port: u16,
    asked: Arc<Mutex<Vec<Value>>>,
    /// What Docker was told of its models.
    told: Arc<Mutex<Vec<Value>>>,
    /// Docker's own list, when it stands in for Docker.
    list: Arc<Mutex<Option<Value>>>,
}

impl Stand {
    fn with(answers: &[(u16, String)]) -> Stand {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (asked, told) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (seen, heard, answers) = (asked.clone(), told.clone(), answers.to_vec());
        let list: Arc<Mutex<Option<Value>>> = Arc::default();
        let own = list.clone();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                let (status, text) = match request.url() {
                    "/v1/models" => (
                        200,
                        json!({ "object": "list", "data": [{ "id": "qwen/qwen3-8b" }] }).to_string(),
                    ),
                    "/engines/v1/models" => (
                        200,
                        json!({ "data": [{ "id": "docker.io/ai/qwen3:latest" }, { "id": "docker.io/ai/gemma3:4B" },
                            { "id": FULL }, { "id": "huggingface.co/unsloth/coder-7b-gguf:Q4_K_M" }] })
                        .to_string(),
                    ),
                    "/models" => match &*lock(&own) {
                        Some(list) => (200, list.to_string()),
                        None => (404, "no such page".to_string()),
                    },
                    "/models/create" => {
                        let wish: Value = serde_json::from_str(&body).unwrap();
                        let layer = |current: u64| {
                            json!({ "type": "progress", "message": "", "total": 47,
                            "layer": { "id": "sha256:1", "size": 40, "current": current } })
                        };
                        let end = json!({ "type": "success", "message": "Model pulled successfully" });
                        lock(&heard).push(wish);
                        (200, format!("{}\n{}\n{end}\n", layer(10), layer(40)))
                    }
                    "/api/models/maker/coder-7b-GGUF?blobs=true" => (401, json!({ "error": "no" }).to_string()),
                    "/api/models/unsloth/coder-7b-GGUF?blobs=true" => (
                        200,
                        json!({ "id": "unsloth/Coder-7B-GGUF", "gated": false, "cardData": { "license": "apache-2.0" },
                            "siblings": [{ "rfilename": "Coder-7B-Q4_K_M.gguf", "size": 4_683_000_000_u64 }] })
                        .to_string(),
                    ),
                    "/engines/_configure" => {
                        lock(&heard).push(serde_json::from_str(&body).unwrap());
                        (202, String::new())
                    }
                    "/v1/chat/completions" | "/engines/v1/chat/completions" => {
                        let mut seen = lock(&seen);
                        seen.push(serde_json::from_str(&body).unwrap());
                        answers[seen.len().min(answers.len()) - 1].clone()
                    }
                    other => panic!("{other}"),
                };
                let _ = request.respond(tiny_http::Response::from_string(text).with_status_code(status));
            }
        });
        Stand {
            port,
            asked,
            told,
            list,
        }
    }

    fn saying(text: &str) -> Stand {
        Stand::with(&[(200, words(text))])
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    /// It is Docker, which keeps a model of `size` in its full form.
    fn docker(self, size: &str) -> Stand {
        let config = json!({ "format": "safetensors", "size": size });
        *lock(&self.list) = Some(json!([{ "id": "sha256:1", "tags": [FULL], "config": config }]));
        self
    }
}

const FULL: &str = "huggingface.co/maker/coder-7b:latest";

fn words(text: &str) -> String {
    let piece = json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": null }] });
    let end = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] });
    let usage = json!({ "choices": [], "usage": { "prompt_tokens": 20, "completion_tokens": 3 } });
    format!("data: {piece}\n\ndata: {end}\n\ndata: {usage}\n\ndata: [DONE]\n\n")
}

/// Who asked: what they got, and after how many pieces they leave.
#[derive(Default)]
struct Asker {
    status: u16,
    renew: bool,
    got: String,
    pieces: usize,
    leaves: Option<usize>,
}

impl Client for Asker {
    fn begin(&mut self, status: u16, _kind: &str, renew: bool) -> io::Result<()> {
        self.status = status;
        self.renew = renew;
        Ok(())
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.pieces += 1;
        if self.leaves.is_some_and(|most| self.pieces > most) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.got.push_str(std::str::from_utf8(bytes).unwrap());
        Ok(())
    }
}

/// An Argus home with a program in it that stands in for llama-blood-server.
struct Home {
    dir: tempfile::TempDir,
    local: Arc<Local>,
}

impl Home {
    fn new(script: &str) -> Home {
        Home::with(script, |_| {})
    }

    /// Of this computer it sees only its own folder.
    fn with(script: &str, set: impl FnOnce(&mut Local)) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let program = home.join("llama-blood-server");
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo 'llama-blood-server 1.0.0' && exit\n\
             echo \"$@\" >> '{}/started'\n{script}\n",
            home.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        for name in ["one", "two"] {
            std::fs::write(home.join(format!("{name}.gguf")), gguf::tests::small("qwen3", name)).unwrap();
        }
        let mut local = Local::open(&home.join("data"));
        (local.home, local.servers) = (home.join("home"), Vec::new());
        local.ports = Vec::new;
        set(&mut local);
        std::fs::create_dir(home.join("data")).unwrap();
        let this = Home {
            dir,
            local: Arc::new(local),
        };
        this.post("local-models", json!({ "program": program })).unwrap();
        for name in ["one", "two"] {
            this.post("local-models/add", json!({ "file": home.join(format!("{name}.gguf")) }))
                .unwrap();
        }
        this
    }

    /// One whose program says that it listens where `stand` does.
    fn of(stand: &Stand) -> Home {
        let port = stand.port;
        Home::new(&format!(
            "echo 'listening on http://127.0.0.1:{port}' >&2\nexec sleep 60"
        ))
    }

    fn call(&self, method: &str, path: &str, body: Value) -> anyhow::Result<Value> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        assert!(Local::handles(path));
        self.local.handle(&Call {
            method,
            path,
            query,
            body: &body,
            local: true,
        })
    }

    fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.call("POST", path, body)
    }

    fn state(&self) -> Value {
        self.call("GET", "local-models", Value::Null).unwrap()
    }

    fn ask(&self, model: &str) -> Asker {
        let mut asker = Asker::default();
        self.ask_as(model, &mut asker);
        asker
    }

    fn ask_as(&self, model: &str, asker: &mut Asker) -> String {
        let request = json!({ "model": model, "stream": true, "input": [
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hello" }] }] });
        let request = request.to_string();
        assert_eq!(Local::named_in(request.as_bytes()).as_deref(), Some(model));
        self.local.answer(model, request.as_bytes(), asker)
    }

    fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.path().join("started")).unwrap_or_default();
        text.lines().map(String::from).collect()
    }

    fn server(&self) -> String {
        self.state()["server"]["state"].as_str().unwrap().to_string()
    }
}

fn lives(pid: u32) -> bool {
    process::began(pid).is_some()
}

#[test]
fn the_server_of_a_model_runs_from_the_first_request_to_the_last() {
    let stand = Stand::saying("Hello");
    let home = Home::of(&stand);
    assert_eq!(home.server(), "off");
    let asker = home.ask("local/one");
    assert_eq!(asker.status, 200);
    assert!(asker.got.contains("\"delta\":\"Hello\"") && asker.got.contains("event: response.completed"));
    let file = home.dir.path().join("one.gguf");
    let cache = home.dir.path().join("data/local-cache");
    let flags = format!(
        "{} --port 0 --agents 1 --ctx 32768 --tail 4352 --kv-cache-dir {} --kv-cache-size 8",
        file.display(),
        cache.display()
    );
    assert_eq!(home.starts(), [flags]);
    // Nobody else on this computer reads the prompts that are kept.
    assert_eq!(std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(lock(&stand.asked)[0]["model"], "one");

    assert!(home.ask("local/one").got.contains("Hello"));
    assert_eq!(home.starts().len(), 1, "the same server answers again");
    let state = home.state();
    assert_eq!(
        (&state["server"]["state"], &state["server"]["model"]),
        (&json!("running"), &json!("one"))
    );
    assert!(state["last"]["text"]
        .as_str()
        .unwrap()
        .starts_with("Read 20 tokens in "));
    let first = state["server"]["pid"].as_u64().unwrap() as u32;
    assert!(lives(first));

    // Another model takes its place, and a shorter window is another start.
    assert!(home.ask("local/two").got.contains("Hello"));
    assert!(!lives(first) && home.starts()[1].contains("two.gguf"));
    home.post("local-models/model/two", json!({ "window": 8192, "reply": 2000 }))
        .unwrap();
    home.ask("local/two");
    assert!(home.starts()[2].contains("--ctx 8192 --tail 2256"));

    let last = home.state()["server"]["pid"].as_u64().unwrap() as u32;
    home.local.close();
    assert!(!lives(last));
    assert!(home.ask("local/one").got.contains("Argus is ending"));
    assert_eq!(home.starts().len(), 3);
}

#[test]
fn a_server_that_rests_ends_and_no_prompts_are_kept_when_nobody_wants_them() {
    let home = Home::of(&Stand::saying("Hello"));
    home.ask("local/one");
    home.local.server.rest_after(Duration::from_millis(100));
    let until = Instant::now() + Duration::from_secs(20);
    while home.server() != "off" && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(home.server(), "off");
    assert!(home.dir.path().join("data/local-cache").exists());
    home.post("local-models", json!({ "disk_gb": 0 })).unwrap();
    assert!(!home.dir.path().join("data/local-cache").exists());
    home.ask("local/one");
    assert!(!home.starts()[1].contains("kv-cache"));
}

#[test]
fn a_server_that_cannot_start_says_why() {
    let home = Home::new(
        "echo 'llama-blood-server: reading' >&2\necho 'error: this kind of model is not supported' >&2\nexit 1",
    );
    let asker = home.ask("local/one");
    assert!(asker.got.contains("event: response.failed"));
    assert!(asker.got.contains("\"code\":\"invalid_prompt\""));
    assert!(asker
        .got
        .contains("one did not start: this kind of model is not supported."));
    let state = home.state();
    assert_eq!(
        (&state["server"]["state"], &state["last"]["ok"]),
        (&json!("failed"), &json!(false))
    );

    // Of a model that it has no code for, it names only a function that it lacks.
    let no_code = Home::new("echo 'error: Function attn_prefix_b1_r5_d128 was not found in the library' >&2\nexit 1");
    let file = no_code.dir.path().join("two.gguf");
    std::fs::write(&file, gguf::tests::with_heads("qwen3", "Qwen3 14B", 40)).unwrap();
    let got = no_code.ask("local/two").got;
    assert!(
        got.contains(
            "two did not start. llama.blood does not run it, because it has no code for the shape of this model on"
        ) && got.contains("Argus offers those that run")
            && !got.contains("attn_prefix"),
        "{got}"
    );
    let state = no_code.state();
    let note = |at: usize| state["models"][at]["note"].as_str();
    assert!(
        note(1).unwrap().contains("in groups of 5") && note(0).is_none(),
        "{state}"
    );

    // macOS ends a program it does not trust without a word.
    let silent = Home::new("kill -9 $$");
    assert!(silent
        .ask("local/one")
        .got
        .contains("macOS ends one that it does not trust"));
    std::fs::remove_file(silent.dir.path().join("llama-blood-server")).unwrap();
    assert!(silent.ask("local/one").got.contains("there is no program at"));
    std::fs::remove_file(silent.dir.path().join("two.gguf")).unwrap();
    assert!(silent.ask("local/two").got.contains("two.gguf cannot be read"));
}

#[test]
fn the_card_says_who_runs_a_model_and_when_it_answered() {
    let stand = Stand::saying("Hello");
    let home = Home::of(&stand);
    let says = || home.state()["server"]["text"].as_str().unwrap().to_string();
    let state = home.state();
    assert_eq!(
        (&state["program"]["version"], &state["program"]["problem"]),
        (&json!("1.0.0"), &Value::Null)
    );
    assert_eq!(state["models"][0]["by"], "llama.blood");
    assert_eq!(
        says(),
        "It works. It starts when you ask one of its 2 models, and ends after 10 minutes without a question."
    );
    assert!(home.starts().is_empty(), "a question for its version starts no model");

    // Another program runs the only model: then llama.blood is not missing.
    for id in ["one", "two"] {
        home.post(&format!("local-models/model/{id}"), json!({ "remove": true }))
            .unwrap();
    }
    assert!(says().starts_with("It works. Add a Llama or Qwen3 model below"));
    home.post(
        "local-models/add",
        json!({ "address": stand.address(), "served": "qwen/qwen3-8b" }),
    )
    .unwrap();
    let state = home.state();
    let name = state["models"][0]["name"].as_str().unwrap();
    assert_eq!(state["models"][0]["by"], Value::Null);
    assert_eq!(
        says(),
        format!(
            "It works, and has nothing to do: another server runs {name}. llama.blood is only for Llama and Qwen3 files."
        )
    );
    let docker = home.local.keeper("http://127.0.0.1:9777/engines/v1");
    assert_eq!(docker, Some(found::DOCKER));

    // What Codex asked after a try is the newer answer.
    home.post("local-models/model/qwen3-8b/try", json!({})).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while home.state()["tried"]["state"] != "ok" && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(home.state()["tried"]["state"], "ok");
    assert!(home.ask("local/qwen3-8b").got.contains("Hello"));
    let state = home.state();
    assert_eq!(state["tried"], Value::Null);
    assert_eq!(
        (&state["last"]["id"], &state["last"]["ok"]),
        (&json!("qwen3-8b"), &json!(true))
    );
    assert_eq!(state["last"]["minutes"], 0);

    // One that the system does not let run is not called installed.
    std::fs::write(home.dir.path().join("llama-blood-server"), "#!/bin/sh\nkill -9 $$\n").unwrap();
    assert_eq!(
        home.state()["program"]["problem"],
        "llama.blood does not start on this computer: the system ended it at its start."
    );
}

#[test]
fn who_leaves_is_not_waited_for() {
    let home = Home::new("exec sleep 60");
    let mut asker = Asker {
        leaves: Some(2),
        ..Asker::default()
    };
    let began = Instant::now();
    assert_eq!(home.ask_as("local/one", &mut asker), "the client left");
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_eq!(home.server(), "off");
}

#[test]
fn a_server_that_runs_already_is_asked_at_its_address() {
    let stand = Stand::saying("Hello");
    let home = Home::new("exit 1");
    let address = stand.address();
    let served = home
        .call("GET", &format!("local-models/served?address={address}"), Value::Null)
        .unwrap();
    assert_eq!(served, json!({ "address": address, "models": ["qwen/qwen3-8b"] }));
    let added = home
        .post(
            "local-models/add",
            json!({ "address": address, "served": "qwen/qwen3-8b" }),
        )
        .unwrap();
    assert_eq!(added["added"], "qwen3-8b");
    assert!(home.ask("local/qwen3-8b").got.contains("Hello"));
    assert_eq!(lock(&stand.asked)[0]["model"], "qwen/qwen3-8b");
    assert!(home.starts().is_empty());

    // It reads far less than it is sent: its own window is too short.
    let much = json!({ "model": "local/qwen3-8b", "input": "word ".repeat(2_000) }).to_string();
    home.local
        .answer("local/qwen3-8b", much.as_bytes(), &mut Asker::default());
    assert!(home.state()["last"]["text"]
        .as_str()
        .unwrap()
        .contains("read only a part"));

    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let gone = json!({ "address": format!("http://127.0.0.1:{free}"), "served": "gone" });
    let state = home.post("local-models/add", gone).unwrap();
    let problem = state["models"][3]["problem"].as_str().unwrap();
    assert!(
        problem.starts_with("No server answers at http://127.0.0.1:"),
        "{problem}"
    );
    assert!(home.ask("local/gone").got.contains("Start it, then ask again."));
    let far = json!({ "address": "http://192.168.1.9:1234/v1", "served": "x" });
    assert!(home
        .post("local-models/add", far)
        .unwrap_err()
        .to_string()
        .contains("this computer"));
}

#[test]
fn a_conversation_that_is_too_long_is_made_shorter() {
    let no = || {
        (
            400,
            json!({ "error": { "message": "the prompt has 9000 tokens, more than the context size of 8192" } })
                .to_string(),
        )
    };
    let stand = Stand::with(&[no(), (200, words("Hello"))]);
    let home = Home::of(&stand);
    assert!(home.ask("local/one").got.contains("Hello"));
    assert_eq!(lock(&stand.asked).len(), 2);
    let home = Home::of(&Stand::with(&[no()]));
    let got = home.ask("local/one").got;
    assert!(got.contains("\"code\":\"context_length_exceeded\"") && got.contains("longer than the window of one"));
    // Another refusal is shown, and a stream can end with one.
    let home = Home::of(&Stand::with(&[
        (500, json!({ "error": "out of memory" }).to_string()),
        (
            200,
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({ "error": { "message": "no more room" } })
            ),
        ),
    ]));
    assert!(home.ask("local/one").got.contains("refused the request: out of memory"));
    assert!(home.ask("local/one").got.contains("refused the request: no more room"));
}

#[test]
fn only_what_is_set_is_offered_and_answered() {
    let home = Home::of(&Stand::saying("Hello"));
    let list = br#"{"models":[{"slug":"gpt-6","visibility":"list","priority":1}]}"#;
    let names = |list: &[u8]| -> Vec<String> {
        let list: Value = serde_json::from_slice(list).unwrap();
        list["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["slug"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        names(&home.local.in_list(list.to_vec())),
        ["gpt-6", "local/one", "local/two"]
    );
    let chosen = |home: &Home| {
        let said = json!({ "models": [{ "id": "gpt-6-luna" }, { "id": "local/gone" }] });
        let (menu, chats) = (home.local.of_provider(said.clone()), home.local.of_chats(said));
        let ids = |list: &Value| {
            json!(list["models"]
                .as_array()
                .unwrap()
                .iter()
                .map(|it| &it["id"])
                .collect::<Vec<_>>())
        };
        assert_eq!(ids(&menu), ids(&chats));
        (ids(&menu), menu, chats)
    };
    let (ids, menu, chats) = chosen(&home);
    assert_eq!(ids, json!(["gpt-6-luna", "local/one", "local/two"]));
    assert_eq!(menu["models"][1]["name"], "one (this computer)");
    assert_eq!(chats["models"][1]["name"], "one");
    assert_eq!(chats["models"][1]["efforts"][0]["id"], menu["models"][1]["efforts"][0]);
    // Codex has no list while it is not signed in, and then it can do nothing with them either.
    // In a chat Argus's own agent works with them.
    assert_eq!(home.local.of_provider(json!({ "models": [] })), json!({ "models": [] }));
    let alone = home.local.of_chats(json!({ "models": [] }));
    assert_eq!(alone["models"].as_array().unwrap().len(), 2);
    assert_eq!(alone["models"][0]["agent"], "argus");
    home.post("local-models/model/two", json!({ "remove": true })).unwrap();
    assert_eq!(names(&home.local.in_list(list.to_vec())), ["gpt-6", "local/one"]);
    let asker = home.ask("local/two");
    assert!(
        asker.status == 400
            && asker
                .got
                .contains("Argus has no model local/two on this computer any longer.")
    );
    home.post("local-models", json!({ "on": false })).unwrap();
    assert_eq!(home.local.in_list(list.to_vec()), list);
    assert_eq!(chosen(&home).0, json!(["gpt-6-luna"]));
    assert!(home.ask("local/one").got.contains("switched off in Argus"));
    assert!(home.starts().is_empty());

    for (name, request) in [
        ("another model", r#"{"model":"gpt-6","input":"what is local/one?"}"#),
        ("no JSON", "local/one"),
        ("no name", r#"{"input":"local/"}"#),
    ] {
        assert_eq!(Local::named_in(request.as_bytes()), None, "{name}");
    }
}

#[test]
fn a_model_is_tried_from_the_settings() {
    let home = Home::of(&Stand::saying("I am ready."));
    home.post("local-models/model/one/try", Value::Null).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while home.state()["tried"]["state"] == "asking" && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        home.state()["tried"],
        json!({ "id": "one", "state": "ok", "text": "I am ready." })
    );
    assert!(home.post("local-models/model/none/try", Value::Null).is_err());
    assert!(home
        .post("local-models/model/one", json!({ "window": 100 }))
        .unwrap_err()
        .to_string()
        .contains("window"));
    let call = Call {
        method: "GET",
        path: "local-models",
        query: "",
        body: &Value::Null,
        local: false,
    };
    assert!(home.local.handle(&call).is_err(), "not for another computer");
}

#[test]
fn a_model_that_docker_keeps_is_added_with_one_click() {
    let stand = Stand::saying("Hello");
    let docker = format!("http://127.0.0.1:{}/engines/v1", stand.port);
    let free = "http://127.0.0.1:9/engines/v1".to_string();
    // What runs them is there; Docker lets nobody else ask it.
    let home = Home::with("exit 1", |local| local.servers = vec![(found::DOCKER, free)]);
    let store = home.dir.path().join("home/.docker/models");
    let sums = ["1", "2", "3"].map(|n| n.repeat(64));
    std::fs::create_dir_all(store.join("blobs/sha256")).unwrap();
    for (sum, kind) in sums.iter().zip(["qwen3", "gemma3", "llama"]) {
        std::fs::write(store.join("blobs/sha256").join(sum), gguf::tests::small(kind, kind)).unwrap();
    }
    let tags = ["ai/qwen3:latest", "ai/gemma3:4B", "ai/llama3.2:latest"];
    let models = sums.iter().zip(tags).map(
        |(sum, tag)| json!({ "id": sum, "tags": [format!("docker.io/{tag}")], "files": [format!("sha256:{sum}")] }),
    );
    let list = json!({ "models": models.collect::<Vec<_>>() }).to_string();
    std::fs::write(store.join("models.json"), list).unwrap();

    let found = |home: &Home| home.call("GET", "local-models/found", Value::Null).unwrap();
    let rows = found(&home)["files"].clone();
    let path = store.join("blobs/sha256").join(&sums[0]);
    assert_eq!(rows[0]["name"], "ai/qwen3");
    assert_eq!(rows[0]["add"], json!({ "file": path }));
    assert_eq!((&rows[0]["added"], &rows[0]["note"]), (&Value::Null, &Value::Null));
    assert_eq!(
        (&rows[1]["name"], &rows[1]["add"]),
        (&json!("ai/gemma3:4B"), &Value::Null)
    );
    let note = rows[1]["note"].as_str().unwrap();
    assert!(
        note.contains("of the kind gemma3") && note.contains("enable model-runner --tcp 12434"),
        "{note}"
    );
    let added = home.post("local-models/add", rows[0]["add"].clone()).unwrap();
    assert_eq!(added["added"], "qwen3");
    assert_eq!(found(&home)["files"][0]["added"], "qwen3");

    // Docker answers: it runs the one that llama.blood does not run, with the window set here.
    let other = Home::with("exit 1", |local| {
        (local.home, local.servers) = (home.local.home.clone(), vec![(found::DOCKER, docker.clone())]);
    });
    let rows = found(&other)["files"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 5, "no model is named twice");
    assert_eq!(rows[0]["add"], json!({ "file": path }));
    assert_eq!(
        rows[1]["add"],
        json!({ "address": docker, "served": "docker.io/ai/gemma3:4B" })
    );
    let added = other.post("local-models/add", rows[1]["add"].clone()).unwrap();
    assert_eq!(added["added"], "gemma3-4b");
    let window = added["models"][2]["window"].clone();
    assert!(
        window.as_u64().unwrap() > 16_384,
        "{window}: its file says what it can hold"
    );
    for _ in 0..2 {
        assert!(other.ask("local/gemma3-4b").got.contains("Hello"));
    }
    let wish = json!({ "model": "docker.io/ai/gemma3:4B", "context-size": window });
    assert_eq!(*lock(&stand.told), [wish]);
    assert!(other.starts().is_empty());
    assert_eq!(found(&other)["files"][1]["added"], "gemma3-4b");
}

/// A home with the model that Argus 0.10.2 added at the address that the user typed.
fn with_docker(stand: &Stand) -> Home {
    let home = Home::new("exit 1");
    lock(&home.local.saved).models.push(Model::at(&stand.address(), FULL));
    home
}

#[test]
fn docker_is_known_at_any_port_and_told_the_window() {
    let stand = Stand::saying("Hello").docker("1.5GB");
    let home = with_docker(&stand);
    assert!(home.ask("local/coder-7b").got.contains("Hello"));
    let wish = json!({ "model": FULL, "context-size": 16_384 });
    assert_eq!(*lock(&stand.told), [wish]);
    let address = format!("http://127.0.0.1:{}/engines/v1", stand.port);
    let model = home.state()["models"][2].clone();
    assert_eq!((&model["address"], &model["window"]), (&json!(address), &json!(16_384)));
    assert_eq!((&model["size_gb"], &model["problem"]), (&json!("1.5"), &Value::Null));
    assert!(model["note"].as_str().unwrap().contains("full form"));

    // It is in the list of what is installed, without a word of the user about the port.
    let found = home.call("GET", "local-models/found", Value::Null).unwrap();
    let rows = found["files"].as_array().unwrap();
    let row = rows
        .iter()
        .find(|row| row["name"] == "huggingface.co/maker/coder-7b")
        .unwrap();
    assert_eq!((&row["from"], &row["added"]), (&json!("Docker"), &json!("coder-7b")));
    static PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    PORT.store(stand.port, std::sync::atomic::Ordering::Relaxed);
    let other = Home::with("exit 1", |local| {
        local.ports = || vec![9, PORT.load(std::sync::atomic::Ordering::Relaxed)];
    });
    let found = other.call("GET", "local-models/found", Value::Null).unwrap();
    assert_eq!(found["files"].as_array().unwrap().len(), 4, "{found}");
    assert_eq!(found["files"][2]["add"], json!({ "address": address, "served": FULL }));
}

#[test]
fn the_full_form_of_a_model_is_read_where_docker_keeps_it() {
    let stand = Stand::saying("Hello").docker("1GB");
    let home = with_docker(&stand);
    let store = home.local.home.join(".docker/models");
    std::fs::create_dir_all(store.join("blobs/sha256")).unwrap();
    let sums = ["a", "b", "c"].map(|n| n.repeat(64));
    let config = json!({ "model_type": "qwen2", "num_hidden_layers": 28, "num_attention_heads": 28, "hidden_size": 3584,
        "num_key_value_heads": 4, "max_position_embeddings": 12_288 });
    let weights = [&2_u64.to_le_bytes()[..], b"{}", &[0; 2_000]].concat();
    for (sum, bytes) in sums
        .iter()
        .zip([b"{}".to_vec(), config.to_string().into_bytes(), weights])
    {
        std::fs::write(store.join("blobs/sha256").join(sum), bytes).unwrap();
    }
    let files: Vec<String> = sums.iter().map(|sum| format!("sha256:{sum}")).collect();
    let list = json!({ "models": [{ "id": "1", "tags": [FULL], "files": files }] });
    std::fs::write(store.join("models.json"), list.to_string()).unwrap();
    let model = home.state()["models"][2].clone();
    assert_eq!(model["window"], 12_288, "as long as it was made for: {model}");
    // 2,010 bytes of weights, 12,288 tokens of 57,344 bytes, and room to work in.
    assert_eq!(model["needs_gb"], "1.3");
}

#[test]
fn a_model_that_docker_cannot_start_says_why() {
    let said = "unable to load runner: error waiting for runner to be ready: vllm-metal terminated unexpectedly: \
                vllm-metal failed: e \"/Users/sam/.docker/core_client.py\", line 535, in __init__\n  with launch(\n";
    let stand = Stand::with(&[(500, said.to_string())]).docker("1.5GB");
    let got = with_docker(&stand).ask("local/coder-7b").got;
    assert!(
        got.contains("Docker could not start coder-7b. It keeps the model in its full form"),
        "{got}"
    );
    assert!(!got.contains("core_client"), "{got}");

    // One that has no room is not loaded for minutes first.
    let stand = Stand::saying("Hello").docker("900GB");
    let home = with_docker(&stand);
    let got = home.ask("local/coder-7b").got;
    assert!(
        got.contains("is kept in its full form (safetensors). With 8192 tokens it needs about 900.6 GB"),
        "{got}"
    );
    assert!(lock(&stand.asked).is_empty() && lock(&stand.told).is_empty());
    let problem = home.state()["models"][2]["problem"].clone();
    assert!(
        problem.as_str().unwrap().contains("No length fits. A smaller form"),
        "{problem}"
    );
}

#[test]
fn a_smaller_form_is_looked_for_shown_and_fetched_by_docker() {
    let stand = Stand::saying("Hello").docker("1.5GB");
    let mut home = with_docker(&stand);
    let local = Arc::get_mut(&mut home.local).unwrap();
    local.hub = format!("http://127.0.0.1:{}", stand.port);
    local.web = outbound::client(|config| config.http_status_as_error(false));
    let wait = |until: &dyn Fn(&Value) -> bool| {
        for _ in 0..200 {
            let state = home.state();
            if until(&state) {
                return state;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{}", home.state());
    };
    let id = "docker:unsloth/Coder-7B-GGUF";
    let early = home.post("local-models/get", json!({ "id": id })).unwrap_err();
    assert!(
        early.to_string().contains("there is no file"),
        "only what was shown is fetched: {early}"
    );
    let of = home.state()["models"][2]["smaller"].clone();
    assert_eq!(of["name"], FULL);
    home.post("local-models/smaller", of).unwrap();
    let state = wait(&|state| state["smaller"]["state"] != "looking");
    let offer = &state["smaller"]["offer"];
    assert_eq!(
        (&offer["id"], &offer["size"]),
        (&json!(id), &json!("4.7 GB")),
        "{state}"
    );
    assert_eq!(offer["about"], "huggingface.co/unsloth/Coder-7B-GGUF, Apache 2.0");
    assert!(lock(&stand.told).is_empty(), "nothing is fetched before a click");

    home.post("local-models/get", json!({ "id": id })).unwrap();
    let state = wait(&|state| state["getting"]["state"] != "loading");
    assert_eq!(state["getting"]["state"], "done", "{state}");
    assert_eq!(
        *lock(&stand.told),
        [json!({ "from": "huggingface.co/unsloth/Coder-7B-GGUF:Q4_K_M" })]
    );
    assert_eq!(
        state["models"][3]["served"],
        "huggingface.co/unsloth/coder-7b-gguf:Q4_K_M"
    );
    assert_eq!(state["smaller"]["offer"]["added"], state["models"][3]["id"]);

    let other = home.post(
        "local-models/smaller",
        json!({ "name": "ai/qwen3", "address": stand.address() }),
    );
    assert!(other.unwrap_err().to_string().contains("published at Hugging Face"));
}

#[test]
fn a_window_is_filled_by_what_the_server_counts() {
    let counts = |tokens: u64| {
        let end = json!({ "choices": [], "usage": { "prompt_tokens": tokens, "completion_tokens": 1 } });
        (
            200,
            words("Hello").replace("data: [DONE]", &format!("data: {end}\n\ndata: [DONE]")),
        )
    };
    let stand = Stand::with(&[counts(10_000), counts(10_200), counts(100), counts(8_000)]);
    let home = Home::of(&stand);
    let request = json!({ "model": "local/one", "input": "word ".repeat(8_000) }).to_string();
    let learnt: Vec<f64> = (0..4)
        .map(|_| {
            home.local
                .answer("local/one", request.as_bytes(), &mut Asker::default());
            (lock(&home.local.tokens)["one"] * 10.0).round() / 10.0
        })
        .collect();
    // 40,000 bytes: a small difference changes nothing, and neither does one that nobody believes.
    assert_eq!(learnt, [3.9, 3.9, 3.9, 4.9]);
}

#[test]
fn a_summary_is_asked_for_twice_at_most() {
    let call = |words: &str| {
        let call = json!({ "choices": [{ "delta": { "content": words, "tool_calls": [{ "index": 0, "id": "a",
            "function": { "name": "exec_command", "arguments": "{}" } }] }, "finish_reason": "tool_calls" }] });
        (200, format!("data: {call}\n\ndata: [DONE]\n\n"))
    };
    let request = json!({ "model": "local/one", "stream": true,
        "tools": [{ "type": "function", "name": "exec_command", "parameters": { "type": "object" } }],
        "input": [{ "role": "user", "content": "fix it" }, { "type": "compaction_trigger" }] });
    let ask = |home: &Home| {
        let mut asker = Asker::default();
        home.local
            .answer("local/one", request.to_string().as_bytes(), &mut asker);
        asker.got
    };
    // Words before a call are no summary, and neither is a call that came as text.
    for no_summary in [
        call(""),
        call("Let me check the tests first."),
        (200, words("<tool_call>{\"name\": \"exec_command\"")),
    ] {
        let stand = Stand::with(&[no_summary, (200, words("It is fixed."))]);
        let got = ask(&Home::of(&stand));
        assert!(
            got.contains("argus-local-1:It is fixed.") && !got.contains("function_call"),
            "{got}"
        );
        let asked = lock(&stand.asked);
        let choices: Vec<&Value> = asked.iter().map(|body| &body["tool_choice"]).collect();
        assert_eq!(choices, [&Value::Null, &json!("none")]);
        assert_eq!(asked[0]["messages"], asked[1]["messages"]);
    }
    // A whole summary stays one when the model goes on behind it.
    let long = "The user wants the login fixed. ".repeat(20);
    for goes_on in [
        call(&long),
        (200, words(&format!("{long}<tool_call>{{\"name\": \"exec_command\""))),
    ] {
        let stand = Stand::with(&[goes_on]);
        let got = ask(&Home::of(&stand));
        assert!(got.contains(&format!("argus-local-1:{}\"", long.trim())), "{got}");
        assert_eq!(lock(&stand.asked).len(), 1);
    }
    // Another server may not know that word: it gets no tools at all.
    let served = crate::settings::Model::at("http://127.0.0.1:1/v1", "x");
    let mut body = json!({ "tools": [1], "messages": [] });
    without_tools(&mut body, &served);
    assert_eq!(body, json!({ "messages": [] }));
    let got = ask(&Home::of(&Stand::with(&[call("I go on.")])));
    assert!(
        got.contains("response.failed") && got.contains("wrote no summary"),
        "{got}"
    );
}

#[test]
fn a_model_that_forgot_its_tools_is_asked_once_more() {
    let request = json!({ "model": "local/one", "stream": true,
        "tools": [{ "type": "function", "name": "exec_command", "parameters": { "type": "object" } }],
        "input": [{ "role": "user", "content": "which branch is it?" }] });
    let ask = |answers: &[&str], request: &Value| {
        let answers: Vec<(u16, String)> = answers.iter().map(|text| (200, words(text))).collect();
        let stand = Stand::with(&answers);
        let (home, mut asker) = (Home::of(&stand), Asker::default());
        home.local
            .answer("local/one", request.to_string().as_bytes(), &mut asker);
        let asked = lock(&stand.asked).clone();
        (asker.got, asked)
    };
    let cannot = "I apologize for any confusion. As a language model AI, I don't have the capability to directly \
                  interact with version control systems like Git or perform actions outside of generating responses \
                  based on the input provided. My primary role is to assist with answering questions.";
    let call = "```json\n{\"name\": \"exec_command\", \"arguments\": {\"cmd\": \"git branch\"}}\n```";

    let (got, asked) = ask(&[cannot, call], &request);
    assert!(
        got.contains(r#""name":"exec_command""#) && got.contains("git branch"),
        "{got}"
    );
    assert!(!got.contains("apologize") && !got.contains("```"), "{got}");
    // The same words of the user, and one note behind them.
    let first = asked[0]["messages"].as_array().unwrap();
    let second = asked[1]["messages"].as_array().unwrap();
    assert_eq!(first.len(), second.len());
    let last = |messages: &[Value]| messages.last().unwrap()["content"].as_str().unwrap().to_string();
    let more = last(second)[last(first).len()..].trim().to_string();
    assert!(last(second).starts_with(&last(first)), "{}", last(second));
    assert!(
        more.contains("You are not only a chat.") && more.contains("Call `exec_command` now"),
        "{more}"
    );
    assert_eq!(asked[0]["tools"], asked[1]["tools"]);

    // It is asked twice and no more, and the person is told whose answer it is.
    let (got, asked) = ask(&[cannot, cannot, call], &request);
    assert_eq!(asked.len(), 2);
    assert!(
        got.contains("apologize") && got.contains("This answer is from local/one."),
        "{got}"
    );
    // Without a tool that looks it has said the truth.
    let mut bare = request.clone();
    bare["tools"] = json!([]);
    let (got, asked) = ask(&[cannot, call], &bare);
    assert_eq!(asked.len(), 1);
    assert!(
        got.contains("apologize") && !got.contains("This answer is from"),
        "{got}"
    );
}

#[test]
fn a_model_that_says_it_cannot_write_code_is_told_that_it_can() {
    // As Argus's own agent asks in a chat that only reads.
    let request = json!({ "model": "local/one", "stream": true,
        "tools": [{ "type": "function", "name": "read_file", "parameters": { "type": "object" } }],
        "input": [{ "role": "user", "content": "Write a function that adds." }] });
    let ask = |answers: &[&str]| {
        let answers: Vec<(u16, String)> = answers.iter().map(|text| (200, words(text))).collect();
        let stand = Stand::with(&answers);
        let (home, mut asker) = (Home::of(&stand), Asker::default());
        home.local
            .answer("local/one", request.to_string().as_bytes(), &mut asker);
        let asked = lock(&stand.asked).clone();
        (asker.got, asked, home.local.spent("local/one").unwrap())
    };
    let cannot = "I am sorry, but I cannot generate or write code. My primary function is to analyze and provide \
                  information based on the existing codebase.";
    let can = "fn add(a: i64, b: i64) -> i64 { a + b }";
    let (got, asked, spent) = ask(&[cannot, can]);
    assert!(got.contains("fn add") && !got.contains("sorry"), "{got}");
    let last = asked[1]["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    let last = last.as_str().unwrap();
    assert!(
        last.starts_with("Write a function that adds.") && last.contains("you can write code of every kind"),
        "{last}"
    );
    assert!(!last.contains("Call "), "{last}");
    assert_eq!(spent.answers, 1, "the person got one");
    let (got, asked, _) = ask(&[cannot, cannot, can]);
    assert_eq!(asked.len(), 2);
    assert!(
        got.contains("sorry") && got.contains("Another model may do this better."),
        "{got}"
    );
}

#[test]
fn docker_is_told_again_when_it_forgot_the_window() {
    let no = json!({ "error": { "type": "exceed_context_size_error", "message": "the request exceeds it" } });
    let stand = Stand::with(&[(400, no.to_string()), (200, words("Hello"))]);
    let home = Home::new("exit 1");
    let address = format!("http://127.0.0.1:{}/engines/v1", stand.port);
    home.post("local-models/add", json!({ "address": address, "served": "ai/x" }))
        .unwrap();
    assert!(home.ask("local/x").got.contains("Hello"));
    assert_eq!(lock(&stand.told).len(), 2);
    let asked = lock(&stand.asked);
    assert!(asked.len() == 2 && asked[0] == asked[1], "nothing was cut for it");
}

#[test]
fn a_file_that_argus_fetched_is_used_and_goes_with_its_model() {
    let text = gguf::tests::small("qwen3", "Fetched");
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let (sum, bytes) = (ring::digest::digest(&ring::digest::SHA256, &text), text.len() as u64);
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let _ = request.respond(tiny_http::Response::from_data(text.clone()));
        }
    });
    let sum: String = sum.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    let offer: &'static get::Offer = Box::leak(Box::new(get::Offer {
        url: format!("http://127.0.0.1:{port}/it").leak(),
        sha256: sum.leak(),
        bytes,
        ..get::MODELS[0]
    }));
    let home = Home::with("exit 1", |local| local.web = outbound::client(|config| config));
    let offered = || {
        let offer = home.call("GET", "local-models/found", Value::Null).unwrap()["offers"][0].clone();
        (offer["id"].clone(), offer["here"].clone(), offer["added"].clone())
    };
    assert_eq!(offered(), (json!("qwen3-4b"), json!(false), Value::Null));
    // llama.blood has no code for Qwen3 14B. Who has it from an older Argus can still remove it.
    let offers = home.call("GET", "local-models/found", Value::Null).unwrap()["offers"].clone();
    let ids: Vec<&str> = offers
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|it| it["id"].as_str())
        .collect();
    assert_eq!(ids, ["qwen3-4b", "qwen3-8b"]);
    assert!(home.post("local-models/get", json!({ "id": "qwen3-14b" })).is_err());
    let large = home.dir.path().join("data/models/Qwen3-14B-Q4_K_M.gguf");
    argus_core::process::private_dir(large.parent().unwrap()).unwrap();
    std::fs::write(&large, gguf::tests::with_heads("qwen3", "Qwen3 14B", 40)).unwrap();
    let added = home.post("local-models/add", json!({ "file": large })).unwrap();
    let id = added["added"].as_str().unwrap();
    home.post(&format!("local-models/model/{id}"), json!({ "remove": true }))
        .unwrap();
    assert!(!large.exists());
    // It can be deleted where it is not in use, where it is, and when only a part of it came.
    let files = || home.call("GET", "local-models/found", Value::Null).unwrap()["files"].clone();
    let delete = |id: &str| home.post("local-models/delete", json!({ "id": id }));
    let part = large.with_file_name("Qwen3-14B-Q4_K_M.gguf.part");
    for is_added in [false, true] {
        std::fs::write(&large, gguf::tests::with_heads("qwen3", "Qwen3 14B", 40)).unwrap();
        if is_added {
            home.post("local-models/add", json!({ "file": large })).unwrap();
        }
        let row = files()[0].clone();
        assert_eq!(
            (&row["name"], &row["delete"]),
            (&json!("Qwen3 14B"), &json!("qwen3-14b"))
        );
        assert_eq!((row["add"].is_null(), row["added"].is_null()), (true, !is_added));
        assert!(row["note"].as_str().unwrap().contains("in groups of 5"), "{row}");
        delete("qwen3-14b").unwrap();
        assert!(!large.exists());
        assert_eq!(home.state()["models"].as_array().unwrap().len(), 2);
    }
    std::fs::write(&part, vec![0; 300_000]).unwrap();
    let row = files()[0].clone();
    assert_eq!(row["note"], "The download was stopped after 0.3 MB of 9 GB.");
    assert_eq!((&row["delete"], &row["add"]), (&json!("qwen3-14b"), &Value::Null));
    delete("qwen3-14b").unwrap();
    assert!(!part.exists() && files().as_array().unwrap().is_empty());
    delete("qwen3-14b").unwrap();
    for other in ["llama-blood", "one", "../one", ""] {
        assert!(
            delete(other).unwrap_err().to_string().contains("did not download"),
            "{other}"
        );
    }
    let getting = get::Getting::of(offer);
    for _ in 0..2 {
        home.local.bring(offer, &getting).unwrap();
    }
    let state = home.state();
    assert_eq!(state["models"].as_array().unwrap().len(), 3, "it is there once");
    let model = &state["models"][2];
    assert_eq!((&model["id"], &model["own"]), (&json!("qwen3-4b"), &json!(true)));
    assert_eq!(model["name"], "Qwen3 4B");
    assert_eq!(offered(), (json!("qwen3-4b"), json!(true), json!("qwen3-4b")));
    let file = home.dir.path().join("data/models/Qwen3-4B-Q4_K_M.gguf");
    assert!(file.is_file());
    home.post("local-models/model/qwen3-4b", json!({ "remove": true }))
        .unwrap();
    assert!(!file.exists());
    // A file of the user stays.
    home.post("local-models/model/two", json!({ "remove": true })).unwrap();
    assert!(home.dir.path().join("two.gguf").exists());
    assert!(home.post("local-models/get", json!({ "id": "../x" })).is_err());
    // So does one that the user put beside those that Argus fetched.
    let mine = home.dir.path().join("data/models/mine.gguf");
    std::fs::write(&mine, gguf::tests::small("qwen3", "Mine")).unwrap();
    assert_eq!(
        (&files()[0]["name"], &files()[0]["delete"]),
        (&json!("mine"), &Value::Null)
    );
    let added = home.post("local-models/add", json!({ "file": mine })).unwrap();
    let id = added["added"].as_str().unwrap();
    let state = home.state();
    let model = state["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"] == id);
    assert_eq!(model.unwrap()["own"], false);
    home.post(&format!("local-models/model/{id}"), json!({ "remove": true }))
        .unwrap();
    assert!(mine.exists());

    // The program that Argus fetched is found without a word of the user.
    let program = home.dir.path().join("data/tools/llama-blood-server");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "").unwrap();
    home.post("local-models", json!({ "program": "" })).unwrap();
    assert_eq!(home.state()["program"]["path"], json!(program));
}

#[test]
fn codex_is_asked_to_read_its_list_again_when_it_lacks_the_model() {
    let home = Home::of(&Stand::saying("Hello"));
    let ask = |instructions: &str| {
        let request = json!({ "model": "local/one", "stream": true, "instructions": instructions, "input": "hello" });
        let mut asker = Asker::default();
        home.local
            .answer("local/one", request.to_string().as_bytes(), &mut asker);
        assert!(asker.got.contains("Hello"));
        asker.renew
    };
    let unknown = "You are a coding agent running in the Codex CLI, a terminal-based coding assistant.";
    assert!(!ask(listed::INSTRUCTIONS));
    assert!(ask(unknown));
    assert!(!ask(unknown), "once is enough");
    // A list went out that has it.
    let other = Home::of(&Stand::saying("Hello"));
    other
        .local
        .in_list(br#"{"models":[{"slug":"gpt-6","visibility":"list","priority":1}]}"#.to_vec());
    let request = json!({ "model": "local/one", "instructions": unknown, "input": "hello" }).to_string();
    let mut asker = Asker::default();
    other.local.answer("local/one", request.as_bytes(), &mut asker);
    assert!(!asker.renew);
}

#[test]
fn a_model_that_is_starting_can_be_stopped() {
    let home = Home::new("exec sleep 60");
    std::thread::scope(|s| {
        let asked = s.spawn(|| home.ask("local/one").got);
        let until = Instant::now() + Duration::from_secs(20);
        while home.server() != "starting" && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let began = Instant::now();
        home.post("local-models/stop", Value::Null).unwrap();
        let got = asked.join().unwrap();
        assert!(got.contains("The server of the model was stopped."), "{got}");
        assert!(began.elapsed() < Duration::from_secs(10));
    });
    assert_eq!(home.server(), "off");
}

#[test]
fn a_server_that_outlived_its_argus_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let begin = || {
        let mut command = Command::new("/bin/sleep");
        process::own_group(command.arg("60"));
        process::spawn(&mut command).unwrap()
    };
    let (mut left, mut other) = (begin(), begin());
    let write = |pid: u32, began: Value| {
        std::fs::write(
            dir.path().join("local-server.json"),
            json!({ "pid": pid, "began": began }).to_string(),
        )
        .unwrap();
        drop(Local::open(dir.path()));
        assert!(!dir.path().join("local-server.json").exists());
    };
    // The number belongs to another program by now: it stays.
    write(other.id(), json!([1, 2]));
    write(left.id(), json!(process::began(left.id())));
    assert!(!left.wait().unwrap().success());
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}
