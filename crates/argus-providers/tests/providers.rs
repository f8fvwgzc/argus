//! The providers through their HTTP calls: settings, keys, states and models,
//! with scripts as the CLIs and a local server as the APIs. Neither the user's
//! CLIs nor a real API is ever reached.

// Shell scripts as the CLIs.
#![cfg(unix)]

use argus_projects::Call;
use argus_providers::{Ask, Model, Near, Nearby, ProviderId, Providers, Use, Work};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEY: &str = "sk-test-do-not-show-0123456789";

/// Answers from the files beside it: `version`, `status`, `models`. With a file
/// `wait` it does not answer before that is gone.
const CLI: &str = r#"#!/bin/sh
here="$(cd "$(dirname "$0")" && pwd)/$(basename "$0").d"
printf '%s\n' "$*" >> "$here/calls"
env > "$here/env"
while [ -e "$here/wait" ]; do sleep 0.01; done
case "$*" in
--version) cat "$here/version" ;;
"login status") cat "$here/status" >&2; exec test ! -e "$here/signed-out" ;;
"auth status") cat "$here/status" ;;
"debug models") cat "$here/models" ;;
*) echo "not expected: $*" >&2; exit 9 ;;
esac
"#;

struct Home {
    dir: tempfile::TempDir,
    variables: HashMap<&'static str, String>,
}

impl Home {
    fn new() -> Home {
        Home {
            dir: tempfile::tempdir().unwrap(),
            variables: HashMap::new(),
        }
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    /// Install a stand-in for a CLI.
    fn install(&self, name: &str, files: &[(&str, &str)]) {
        let beside = self.bin().join(format!("{name}.d"));
        std::fs::create_dir_all(&beside).unwrap();
        // Through another process: this one must not hold it open for writing
        // while another test forks (Linux refuses to run it then).
        let mut sh = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
            .arg(self.bin().join(name))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(CLI.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
        files.iter().for_each(|(file, text)| self.write(name, file, text));
    }

    fn write(&self, cli: &str, file: &str, text: &str) {
        std::fs::write(self.bin().join(format!("{cli}.d")).join(file), text).unwrap();
    }

    fn read(&self, cli: &str, file: &str) -> String {
        std::fs::read_to_string(self.bin().join(format!("{cli}.d")).join(file)).unwrap()
    }

    fn open(&self) -> Open {
        let (bin, variables) = (self.bin(), self.variables.clone());
        Open(Providers::with(
            self.data(),
            move |name| Some(bin.join(name)).filter(|p| p.exists()),
            move |name| variables.get(name).cloned(),
        ))
    }
}

struct Open(Providers);

impl Open {
    /// One call; its answer must not hold the key.
    fn call(&self, method: &str, path: &str, body: &Value, local: bool) -> Result<Value, String> {
        assert!(Providers::handles(path));
        let call = Call {
            method,
            path,
            query: "",
            body,
            local,
        };
        let answer = self.0.handle(&call).map_err(|e| format!("{e:#}"));
        assert!(!format!("{answer:?}").contains(KEY), "{method} {path} shows the key");
        answer
    }

    fn get(&self, path: &str) -> Value {
        self.call("GET", path, &Value::Null, true).unwrap()
    }

    fn post(&self, path: &str, body: Value) -> Value {
        self.call("POST", path, &body, true)
            .unwrap_or_else(|e| panic!("{path} {body}: {e}"))
    }

    fn refused(&self, path: &str, body: Value) -> String {
        let answer = self.call("POST", path, &body, true);
        answer.expect_err(&format!("{path} {body} was taken"))
    }

    fn provider(&self, id: &str) -> Value {
        let all = self.get("providers");
        let mut all = all["providers"].as_array().unwrap().iter();
        all.find(|p| p["id"] == id).unwrap().clone()
    }

    /// The provider once nothing is being looked at any more.
    fn looked_at(&self, id: &str) -> Value {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let provider = self.provider(id);
            if provider["state"] != "checking" {
                return provider;
            }
            assert!(Instant::now() < until, "still checking: {provider}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A local server that gives the next answer and keeps the request: address,
/// key and path.
struct Server {
    server: Arc<tiny_http::Server>,
    answers: Arc<Mutex<Vec<(u16, String)>>>,
    got: Arc<Mutex<Vec<(String, String)>>>,
}

impl Server {
    fn new() -> Server {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let answers: Arc<Mutex<Vec<(u16, String)>>> = Arc::default();
        let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let (listening, script, seen) = (server.clone(), answers.clone(), got.clone());
        std::thread::spawn(move || {
            for request in listening.incoming_requests() {
                let key = request.headers().iter().find(|h| h.field.equiv("Authorization"));
                let key = key.map(|h| h.value.to_string()).unwrap_or_default();
                seen.lock().unwrap().push((request.url().to_string(), key));
                let (status, body) = script.lock().unwrap().pop().unwrap_or((500, String::new()));
                let json = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let response = tiny_http::Response::from_string(body).with_status_code(status);
                let _ = request.respond(response.with_header(json));
            }
        });
        Server { server, answers, got }
    }

    fn url(&self) -> String {
        format!("http://{}", self.server.server_addr())
    }

    fn next(&self, status: u16, body: Value) {
        self.answers.lock().unwrap().push((status, body.to_string()));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

fn ask(work: Work) -> Ask<'static> {
    Ask {
        work,
        project: "p1",
        repository: "",
        contexts: &[],
        status: None,
        own: None,
        name: &|_| None,
    }
}

#[test]
fn the_default_goes_with_the_models() {
    let home = Home::new();
    let open = home.open();
    let luna = json!({ "id": "gpt-6-luna", "effort": "high" });
    let all = open.post("providers/codex", json!({ "models": [luna] }));
    let pick = json!({ "provider": "codex", "model": "gpt-6-luna", "effort": "high" });
    assert_eq!(all["default"], pick);
    assert_eq!(home.open().get("providers")["default"], pick);
    // What the user chooses always wins.
    let own = json!({ "provider": "codex", "model": "", "effort": "" });
    assert_eq!(open.post("providers", json!({ "default": own }))["default"], own);
    assert_eq!(open.post("providers/codex", json!({ "enabled": true }))["default"], own);
}

/// An answer of the Messages API's list of models.
fn claude_models() -> Value {
    let no = json!({ "supported": false });
    let yes = json!({ "supported": true });
    let model = |id: &str, name: &str, capabilities: Value| {
        json!({
            "type": "model", "id": id, "display_name": name, "created_at": "2026-06-01T00:00:00Z",
            "lifecycle": "active", "line": null, "deprecated_at": null, "retires_at": null,
            "max_input_tokens": 1_000_000, "max_tokens": 64_000, "capabilities": capabilities,
        })
    };
    let opus = json!({
        "batch": yes, "citations": yes, "code_execution": yes, "image_input": yes, "pdf_input": yes,
        "structured_outputs": yes, "context_management": { "supported": false },
        "effort": { "supported": true, "low": yes, "medium": yes, "high": yes, "xhigh": no, "max": yes },
        "thinking": { "supported": true, "types": { "adaptive": yes, "enabled": no } },
    });
    json!({
        "data": [model("claude-opus-5-5", "Claude Opus 5.5", opus), model("claude-x", "Claude X", Value::Null)],
        "has_more": false, "first_id": "claude-opus-5-5", "last_id": "claude-x",
    })
}

#[test]
fn the_first_answer_has_the_shape_of_the_contract() {
    let home = Home::new();
    let open = home.open();
    let all = open.get("providers");
    assert_eq!(keys(&all), ["providers", "default", "rules", "here"]);
    assert_eq!(
        all["default"],
        json!({ "provider": "codex", "model": "", "effort": "" })
    );
    assert_eq!(all["rules"], json!([]));
    assert_eq!(all["here"], Value::Null, "no model of this computer is set up");
    assert_eq!(
        all["providers"][0],
        json!({
            "id": "codex", "name": "Codex", "kind": "cli", "can": ["discuss", "plan", "work"], "enabled": true,
            "state": "not_installed", "detail": "Codex is not installed. Install it, then check again.",
            "path": null, "version": null, "key": null, "use_key": false, "base_url": null, "models": [],
        })
    );
    assert_eq!(
        all["providers"][2],
        json!({
            "id": "openai", "name": "OpenAI API", "kind": "api", "can": ["discuss", "plan", "work", "review"],
            "enabled": true, "state": "no_key", "detail": "No API key yet. Add one to use it.",
            "path": null, "version": null, "key": null, "use_key": false,
            "base_url": "https://api.openai.com/v1", "models": [],
        })
    );
    let names: Vec<&Value> = (0..4).map(|i| &all["providers"][i]["name"]).collect();
    assert_eq!(names, ["Codex", "Claude", "OpenAI API", "Anthropic API"]);
    assert_eq!(all["providers"][3]["base_url"], "https://api.anthropic.com");
    assert!(open.call("GET", "providers/other", &Value::Null, true).is_err());
    assert!(open.refused("providers/other", json!({})).contains("no such provider"));
    assert!(!Providers::handles("provider") && !Providers::handles("providersx"));

    // Once it is installed it is found, without a click on "Check again".
    home.install("codex", &[("version", "codex-cli 1.0.0"), ("status", "Logged in")]);
    assert_eq!(open.looked_at("codex")["detail"], "Signed in");
}

#[test]
fn a_cli_is_looked_at_in_the_background() {
    let home = Home::new();
    home.install(
        "codex",
        &[
            ("version", "codex-cli 0.160.0\n"),
            ("status", "Logged in using ChatGPT\n"),
            ("wait", ""),
        ],
    );
    let status = json!({
        "loggedIn": true, "authMethod": "claude.ai", "email": "ada@example.com", "orgName": "ada@example.com's",
    });
    home.install(
        "claude",
        &[("version", "2.1.302 (Claude Code)"), ("status", &status.to_string())],
    );
    let open = home.open();
    // No answer waits for the process, and a CLI that is there can be used at once.
    let codex = open.provider("codex");
    assert_eq!((&codex["state"], &codex["version"]), (&json!("checking"), &Value::Null));
    assert_eq!(codex["path"], json!(home.bin().join("codex")));
    let route = open.0.route(&ask(Work::Plan));
    assert_eq!((route.error, route.why.as_str()), (None, "The default"));

    std::fs::remove_file(home.bin().join("codex.d/wait")).unwrap();
    let codex = open.looked_at("codex");
    assert_eq!(
        (&codex["state"], &codex["detail"], &codex["version"]),
        (&json!("ready"), &json!("Signed in with ChatGPT"), &json!("0.160.0"))
    );
    let claude = open.looked_at("claude");
    assert_eq!(
        (&claude["state"], &claude["detail"], &claude["version"]),
        (
            &json!("ready"),
            &json!("Signed in with a Claude account"),
            &json!("2.1.302")
        )
    );
    assert!(!open.get("providers").to_string().contains("ada@example.com"));
    // Nothing of a Claude Code session this test may run in.
    let env = home.read("claude", "env");
    assert!(
        !env.contains("CLAUDE_CODE_") && !env.lines().any(|l| l.starts_with("CLAUDECODE=")),
        "{env}"
    );
    let path = env.lines().find(|l| l.starts_with("PATH=")).unwrap();
    assert!(path.starts_with(&format!("PATH={}", home.bin().display())), "{path}");

    // What was seen holds until it is looked at again.
    home.write("codex", "status", "Not logged in\n");
    home.write("codex", "signed-out", "");
    assert_eq!(open.provider("codex")["state"], "ready");
    assert_eq!(home.read("codex", "calls").lines().count(), 2);
    open.post("providers/codex/check", Value::Null);
    let codex = open.looked_at("codex");
    assert_eq!(codex["state"], "not_signed_in");
    assert!(codex["detail"].as_str().unwrap().contains("`codex login`"), "{codex}");
    let error = open.0.route(&ask(Work::Plan)).usable().unwrap_err().to_string();
    assert!(error.contains("Codex is not signed in"), "{error}");
}

#[test]
fn a_key_in_codex_counts_in_the_words_of_each_version() {
    for (version, status) in [
        ("codex-cli 0.160.0", "Logged in using an API key - sk-proj-***ABCDE\n"),
        (
            "codex-cli 0.180.0",
            "API key configured - sk-proj-***ABCDE\nAuthentication is checked when you send a request.\n",
        ),
    ] {
        let home = Home::new();
        home.install("codex", &[("version", version), ("status", status)]);
        let open = home.open();
        let codex = open.looked_at("codex");
        assert_eq!(
            (&codex["state"], &codex["detail"]),
            (&json!("ready"), &json!("Signed in with an API key")),
            "{version}"
        );
        assert!(!codex.to_string().contains("ABCDE"), "{codex}");
        assert!(open.0.route(&ask(Work::Plan)).usable().is_ok(), "{version}");
    }
}

#[test]
fn a_sign_in_that_codex_cannot_read_is_given_anew() {
    let home = Home::new();
    let status = "Error checking login status: failed to deserialize CLI auth from file: EOF while parsing\n";
    let files = [("version", "codex-cli 0.180.0"), ("status", status), ("signed-out", "")];
    home.install("codex", &files);
    let codex = home.open().looked_at("codex");
    let detail = "Codex cannot read its own sign-in. Run `codex login` in Terminal, then check again.";
    assert_eq!((&codex["state"], &codex["detail"]), (&json!("failed"), &json!(detail)));
}

#[test]
fn a_version_is_known_before_the_first_look_is_over() {
    let home = Home::new();
    let open = home.open();
    assert_eq!(open.0.version(ProviderId::Codex), None, "not installed");
    home.install(
        "codex",
        &[("version", "codex-cli 0.180.0"), ("status", "Logged in using ChatGPT")],
    );
    assert_eq!(open.0.version(ProviderId::Codex), Some((0, 180)));
    open.looked_at("codex");
    let asked = home.read("codex", "calls").lines().count();
    assert_eq!(open.0.version(ProviderId::Codex), Some((0, 180)));
    assert_eq!(
        home.read("codex", "calls").lines().count(),
        asked,
        "nobody is asked again"
    );
    assert_eq!(open.0.version(ProviderId::Openai), None, "no program");
}

#[test]
fn a_cli_that_was_updated_is_looked_at_again_at_once() {
    let home = Home::new();
    let install = |version: &str| {
        let status = ("status", "Logged in using ChatGPT\n");
        home.install("codex", &[("version", version), status]);
    };
    install("codex-cli 0.160.0\n");
    let open = home.open();
    assert_eq!(open.looked_at("codex")["version"], "0.160.0");
    // The same file: what was seen holds.
    home.write("codex", "version", "codex-cli 0.170.0\n");
    assert_eq!(open.provider("codex")["version"], "0.160.0");
    // An update puts another one there.
    std::fs::remove_file(home.bin().join("codex")).unwrap();
    install("codex-cli 0.180.0\n");
    assert_eq!(open.provider("codex")["state"], "checking");
    assert_eq!(open.looked_at("codex")["version"], "0.180.0");
    assert_eq!(open.0.version(ProviderId::Codex), Some((0, 180)));
}

#[test]
fn a_cli_that_does_not_answer_failed() {
    let home = Home::new();
    home.install("codex", &[("version", "")]);
    home.install("claude", &[("version", "1.0.3"), ("status", "Usage: claude [prompt]")]);
    let open = home.open();
    let codex = open.looked_at("codex");
    assert_eq!((&codex["state"], &codex["version"]), (&json!("failed"), &Value::Null));
    assert!(codex["detail"].as_str().unwrap().contains("does not start"), "{codex}");
    let claude = open.looked_at("claude");
    assert_eq!(
        (&claude["state"], &claude["version"]),
        (&json!("failed"), &json!("1.0.3"))
    );
    home.write("claude", "status", r#"{"loggedIn":false,"authMethod":"none"}"#);
    open.post("providers/claude/check", Value::Null);
    let claude = open.looked_at("claude");
    assert_eq!(claude["state"], "not_signed_in");
    assert!(
        claude["detail"].as_str().unwrap().contains("`claude auth login`"),
        "{claude}"
    );
}

#[test]
fn a_cli_runs_with_the_key_when_the_user_wants_it() {
    let mut home = Home::new();
    home.variables.insert("ANTHROPIC_API_KEY", KEY.to_string());
    let files = [
        ("version", "codex-cli 1.0.0"),
        ("status", "Not logged in"),
        ("signed-out", ""),
    ];
    home.install("codex", &files);
    home.install("claude", &[("version", "2.0.0"), ("status", r#"{"loggedIn":false}"#)]);
    let open = home.open();
    assert!(open.0.cli(ProviderId::Codex).unwrap().key.is_none());
    open.post("providers/codex", json!({ "use_key": true }));
    assert_eq!(open.looked_at("codex")["state"], "no_key");
    let error = open.0.cli(ProviderId::Codex).unwrap_err().to_string();
    assert_eq!(error, "Codex has no API key. Add one in Settings > AI providers.");

    open.post("providers/codex", json!({ "api_key": format!(" {KEY}\n") }));
    let codex = open.looked_at("codex");
    assert_eq!(
        (&codex["state"], &codex["key"], &codex["detail"]),
        (&json!("ready"), &json!("file"), &json!("Uses the saved API key"))
    );
    let cli = open.0.cli(ProviderId::Codex).unwrap();
    assert_eq!(cli.program, home.bin().join("codex"));
    let (variable, key) = cli.key.unwrap();
    assert_eq!((variable, key.expose()), ("CODEX_API_KEY", KEY));
    // It is the key of the OpenAI API, shared.
    assert_eq!(open.provider("openai")["key"], "file");

    open.looked_at("claude");
    open.post("providers/claude", json!({ "use_key": true }));
    let claude = open.looked_at("claude");
    assert_eq!(
        (&claude["state"], &claude["key"], &claude["detail"]),
        (
            &json!("ready"),
            &json!("env"),
            &json!("Uses the key in ANTHROPIC_API_KEY")
        )
    );
    assert_eq!(
        open.0.cli(ProviderId::Claude).unwrap().key.unwrap().0,
        "ANTHROPIC_API_KEY"
    );
    assert!(open.0.cli(ProviderId::Openai).is_err() && open.0.api(ProviderId::Codex).is_err());
}

#[test]
fn a_key_stays_with_its_host() {
    let mut home = Home::new();
    home.variables.insert("OPENAI_API_KEY", "sk-env-0123456789".to_string());
    home.install("codex", &[("version", "codex-cli 1.0.0"), ("status", "Logged in")]);
    let secrets = home.data().join("secrets.json");
    let open = home.open();
    assert_eq!(open.provider("openai")["key"], "env");
    open.post("providers/openai", json!({ "api_key": KEY }));
    open.post("providers/anthropic", json!({ "api_key": KEY }));
    assert_eq!(open.provider("openai")["key"], "file");

    // Another path on the same host keeps it; another host does not, nor does
    // it get the variable's key for OpenAI.
    open.post("providers/openai", json!({ "base_url": "https://api.openai.com/v2/" }));
    assert_eq!(
        open.0.api(ProviderId::Openai).unwrap().base_url,
        "https://api.openai.com/v2"
    );
    assert_eq!(open.provider("openai")["key"], "file");
    open.post("providers/openai", json!({ "base_url": "https://example.com/v1" }));
    let moved = open.provider("openai");
    assert_eq!((&moved["key"], &moved["state"]), (&Value::Null, &json!("no_key")));
    let file: Value = serde_json::from_slice(&std::fs::read(&secrets).unwrap()).unwrap();
    let mut left = keys(&file);
    left.sort_unstable();
    assert_eq!(left, ["anthropic_api_key", "anthropic_api_key_for"]);
    // A key for that host is not Codex's: it talks to OpenAI.
    open.post("providers/openai", json!({ "api_key": KEY }));
    assert_eq!(open.provider("openai")["key"], "file");
    assert_eq!(open.provider("codex")["key"], "env");
    assert!(open
        .refused("providers/codex", json!({ "api_key": KEY }))
        .contains("another address"));

    // A new key that comes with the new host is kept, also after a restart.
    open.post(
        "providers/openai",
        json!({ "base_url": "https://api.openai.com/v1", "api_key": KEY }),
    );
    let open = home.open();
    assert_eq!(open.0.api(ProviderId::Openai).unwrap().key.expose(), KEY);
    open.post("providers/openai", json!({ "api_key": "" }));
    open.post("providers/anthropic", json!({ "api_key": "" }));
    assert_eq!(open.provider("openai")["key"], "env");
    assert!(!secrets.exists());
    let left = std::fs::read_dir(home.data()).unwrap().count();
    assert_eq!(left, 1, "only providers.json, no temporary file");
}

#[test]
fn an_api_is_asked_only_on_check() {
    let home = Home::new();
    let open = home.open();
    let openai = Server::new();
    open.post(
        "providers/openai",
        json!({ "api_key": KEY, "base_url": format!("{}/v1", openai.url()) }),
    );
    let before = open.provider("openai");
    assert_eq!(
        (&before["state"], &before["detail"]),
        (&json!("ready"), &json!("Uses the saved API key"))
    );
    assert!(openai.got.lock().unwrap().is_empty());

    openai.next(200, json!({ "data": [{ "id": "gpt-6" }] }));
    open.post("providers/openai/check", Value::Null);
    let works = open.looked_at("openai");
    assert_eq!(
        (&works["state"], &works["detail"]),
        (&json!("ready"), &json!("Connected, the API key works"))
    );
    assert_eq!(
        openai.got.lock().unwrap()[0],
        ("/v1/models".to_string(), format!("Bearer {KEY}"))
    );

    let refused = json!({ "error": { "message": format!("Incorrect API key provided: {KEY}.") } });
    openai.next(401, refused);
    open.post("providers/openai/check", Value::Null);
    let failed = open.looked_at("openai");
    assert_eq!(
        (&failed["state"], &failed["detail"]),
        (
            &json!("failed"),
            &json!("The provider refused the API key (401): Incorrect API key provided: ***.")
        )
    );
    // Another key was not seen to fail.
    open.post("providers/openai", json!({ "api_key": format!("{KEY}x") }));
    assert_eq!(open.provider("openai")["state"], "ready");

    // The official client, with the key, at the address given.
    let anthropic = Server::new();
    open.post(
        "providers/anthropic",
        json!({ "api_key": KEY, "base_url": format!("{}/v1/", anthropic.url()) }),
    );
    anthropic.next(200, claude_models());
    open.post("providers/anthropic/check", Value::Null);
    let works = open.looked_at("anthropic");
    assert_eq!(works["state"], "ready", "{works}");
    let (path, key) = anthropic.got.lock().unwrap()[0].clone();
    assert!(path.starts_with("/v1/models"), "{path}");
    assert_eq!(key, format!("Bearer {KEY}"));
    let error = json!({ "type": "error", "error": { "type": "authentication_error", "message": "invalid key" } });
    anthropic.next(401, error);
    open.post("providers/anthropic/check", Value::Null);
    assert_eq!(
        open.looked_at("anthropic")["detail"],
        "The provider refused the API key (401): invalid key."
    );
    // Without a key there is nothing to ask.
    open.post("providers/anthropic", json!({ "api_key": "" }));
    open.post("providers/anthropic/check", Value::Null);
    assert_eq!(open.provider("anthropic")["state"], "no_key");
}

#[test]
fn an_api_that_is_not_there_failed() {
    let home = Home::new();
    let open = home.open();
    // Over TLS: both clients have to set up their cryptography.
    let nobody = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    for id in ["openai", "anthropic"] {
        let path = format!("providers/{id}");
        open.post(
            &path,
            json!({ "api_key": KEY, "base_url": format!("https://{nobody}") }),
        );
        open.post(&format!("{path}/check"), Value::Null);
        let provider = open.looked_at(id);
        assert_eq!(
            (&provider["state"], &provider["detail"]),
            (
                &json!("failed"),
                &json!(
                    "The provider cannot be reached: nothing answers at its address. Check the address, or try again later."
                )
            )
        );
    }
}

#[test]
fn the_models_that_can_be_picked() {
    let home = Home::new();
    let level = |effort: &str| json!({ "effort": effort, "description": "x" });
    let model = |slug: &str, name: &str, visibility: &str| {
        json!({
            "slug": slug, "display_name": name, "default_reasoning_level": "medium", "visibility": visibility,
            "supported_reasoning_levels": [level("low"), level("medium"), level("max")],
        })
    };
    let models = json!({ "models": [
        model("gpt-reserve", "GPT-Reserve", "hide"), model("gpt-6-luna", "GPT-6-Luna", "list"),
    ] });
    home.install("codex", &[("models", &models.to_string())]);
    let open = home.open();
    assert_eq!(
        open.get("providers/codex/models"),
        json!({ "models": [{
            "id": "gpt-6-luna", "name": "GPT-6-Luna", "effort": "medium", "efforts": ["low", "medium", "max"],
        }] })
    );
    // The list holds until it is asked to look again.
    home.write("codex", "models", "error: unrecognized subcommand");
    assert!(open.call("GET", "providers/codex/models", &Value::Null, true).is_ok());
    open.post("providers/codex/check", Value::Null);
    let error = open
        .call("GET", "providers/codex/models", &Value::Null, true)
        .unwrap_err();
    assert!(error.contains("Codex gave no list of models"), "{error}");

    let levels = json!(["low", "medium", "high", "xhigh", "max"]);
    let claude = open.get("providers/claude/models");
    let ids = |answer: &Value| -> Vec<String> {
        let models = answer["models"].as_array().unwrap().iter();
        models.map(|m| m["id"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(ids(&claude), ["opus", "sonnet", "haiku", "fable"]);
    assert_eq!(
        claude["models"][0],
        json!({ "id": "opus", "name": "Opus", "effort": "medium", "efforts": levels })
    );
    let error = open
        .call("GET", "providers/anthropic/models", &Value::Null, true)
        .unwrap_err();
    assert!(error.contains("Anthropic API has no API key"), "{error}");

    let server = Server::new();
    let key = json!({ "api_key": KEY, "base_url": server.url() });
    open.post("providers/anthropic", key.clone());
    server.next(200, claude_models());
    assert_eq!(
        open.get("providers/anthropic/models")["models"],
        json!([
            { "id": "claude-opus-5-5", "name": "Claude Opus 5.5", "effort": "medium",
              "efforts": ["low", "medium", "high", "max"] },
            { "id": "claude-x", "name": "Claude X", "effort": "medium", "efforts": levels },
        ])
    );
    // Claude Code can run every model the API has.
    server.next(200, claude_models());
    let claude = ids(&open.get("providers/claude/models"));
    assert_eq!(claude[4..], ["claude-opus-5-5", "claude-x"]);

    open.post("providers/openai", key);
    let list = [
        "a-model",
        "gpt-6",
        "gpt-6-audio",
        "text-embedding-3",
        "gpt-6",
        "gpt-6.1",
    ];
    let data: Vec<Value> = list.iter().map(|id| json!({ "id": id })).collect();
    server.next(200, json!({ "data": data }));
    let openai = open.get("providers/openai/models");
    assert_eq!(ids(&openai), ["gpt-6.1", "gpt-6", "a-model"]);
    assert_eq!(openai["models"][0]["effort"], "medium");
}

#[test]
fn choices_are_kept_and_decide_the_route() {
    let home = Home::new();
    home.install("codex", &[("version", "codex-cli 1.0.0"), ("status", "Logged in")]);
    let open = home.open();
    let luna = json!({ "id": "gpt-6-luna", "name": " GPT-6-Luna ", "effort": "high", "efforts": ["high"] });
    open.post("providers/codex", json!({ "models": [luna, { "id": "other" }] }));
    let pick = json!({ "provider": "codex", "model": "gpt-6-luna", "effort": "high" });
    let rule = json!({ "project": "p1", "context": null, "status": null, "work": "plan", "use": pick });
    let other = json!({ "id": "r1", "work": "discuss", "use": { "provider": "codex", "model": "other" } });
    let all = open.post("providers", json!({ "default": null, "rules": [rule, other] }));
    assert_eq!(all["default"], Value::Null);
    assert_eq!(
        keys(&all["rules"][0]),
        ["id", "project", "context", "status", "work", "use"]
    );
    assert_eq!(
        (&all["rules"][0]["id"], &all["rules"][1]["id"]),
        (&json!("r2"), &json!("r1"))
    );

    // The same after a restart.
    let open = home.open();
    assert_eq!(open.get("providers")["rules"], all["rules"]);
    assert_eq!(open.get("providers")["default"], Value::Null);
    assert_eq!(open.provider("codex")["models"][1]["name"], "other");
    let name = |id: &str| (id == "p1").then(|| "repo-a".to_string());
    let route = open.0.route(&Ask {
        name: &name,
        ..ask(Work::Plan)
    });
    assert_eq!(
        serde_json::to_string(&route).unwrap(),
        "{\"use\":{\"provider\":\"codex\",\"model\":\"gpt-6-luna\",\"effort\":\"high\"},\"provider\":\"Codex\",\
         \"label\":\"GPT-6-Luna · high\",\"why\":\"Rule: plans in repo-a\",\"error\":null}"
    );
    let typed = Use {
        provider: ProviderId::Claude,
        model: "fable".to_string(),
        effort: "low".to_string(),
    };
    assert_eq!(open.0.describe(&typed), ("Claude", "Fable · low".to_string()));
}

#[test]
fn a_refused_value_changes_nothing() {
    let home = Home::new();
    let open = home.open();
    let before = open.get("providers");
    let good = json!({ "provider": "codex", "model": "m", "effort": "low" });
    for (path, body) in [
        ("providers", json!(["default"])),
        ("providers", json!({ "colour": "white" })),
        ("providers", json!({ "default": "codex" })),
        ("providers", json!({ "default": { "provider": "other" } })),
        // An API has no setting of its own for the model.
        ("providers", json!({ "default": { "provider": "openai" } })),
        (
            "providers",
            json!({ "default": { "provider": "codex", "model": "--yolo" } }),
        ),
        (
            "providers",
            json!({ "default": { "provider": "codex", "model": "two words" } }),
        ),
        (
            "providers",
            json!({ "default": { "provider": "codex", "effort": "Very High" } }),
        ),
        (
            "providers",
            json!({ "default": good, "rules": [{ "work": "cook", "use": good }] }),
        ),
        (
            "providers",
            json!({ "default": good, "rules": [{ "work": "review", "use": good }] }),
        ),
        (
            "providers",
            json!({ "default": good, "rules": [{ "status": "open", "use": good }] }),
        ),
        (
            "providers",
            json!({ "default": good, "rules": [{ "project": "", "use": good }] }),
        ),
        ("providers", json!({ "default": good, "rules": [{ "work": "plan" }] })),
        (
            "providers/codex",
            json!({ "enabled": false, "base_url": "https://example.com" }),
        ),
        ("providers/openai", json!({ "enabled": false, "use_key": true })),
        (
            "providers/openai",
            json!({ "enabled": false, "base_url": "http://example.com" }),
        ),
        ("providers/openai", json!({ "enabled": false, "api_key": "a b" })),
        ("providers/openai", json!({ "enabled": false, "api_key": 7 })),
        ("providers/openai", json!({ "enabled": "no" })),
        (
            "providers/openai",
            json!({ "enabled": false, "models": [{ "id": "" }] }),
        ),
        (
            "providers/openai",
            json!({ "enabled": false, "models": [{ "id": "m" }, { "id": "m" }] }),
        ),
        (
            "providers/openai",
            json!({ "enabled": false, "models": [{ "id": "m", "effort": "\"" }] }),
        ),
    ] {
        open.refused(path, body);
    }
    assert_eq!(open.get("providers"), before);
    assert!(!home.data().exists(), "nothing was written");

    // A page on another machine may look, and nothing more.
    assert!(open.call("GET", "providers", &Value::Null, false).is_ok());
    for (method, path) in [
        ("POST", "providers"),
        ("POST", "providers/codex"),
        ("POST", "providers/codex/check"),
        // It starts Codex, or asks with the user's key.
        ("GET", "providers/codex/models"),
        ("GET", "providers/openai/models"),
    ] {
        let error = open.call(method, path, &json!({}), false).unwrap_err();
        assert!(error.contains("the machine Argus runs on"), "{error}");
    }
}

#[test]
fn callers_at_the_same_time_share_one_look_for_models() {
    let home = Home::new();
    home.install("codex", &[("models", r#"{"models":[]}"#), ("wait", "")]);
    let open = home.open();
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| open.get("providers/codex/models")))
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::remove_file(home.bin().join("codex.d/wait")).unwrap();
        for call in calls {
            assert_eq!(call.join().unwrap(), json!({ "models": [] }));
        }
    });
    assert_eq!(home.read("codex", "calls"), "debug models\n");
}

#[test]
fn codex_without_a_sign_in_can_have_a_provider_of_its_own() {
    let mut home = Home::new();
    let files = [
        ("version", "codex-cli 1.0.0"),
        ("status", "Not logged in"),
        ("signed-out", ""),
    ];
    home.install("codex", &files);
    let user = home.dir.path().to_string_lossy().to_string();
    home.variables.insert("HOME", user);
    assert_eq!(home.open().looked_at("codex")["state"], "not_signed_in");

    let config = "model_provider = \"azure\"\n[model_providers.azure]\nenv_key = \"AZURE_KEY\"\n";
    write_file(&home.dir.path().join(".codex"), "config.toml", config);
    let open = home.open();
    let codex = open.looked_at("codex");
    assert_eq!(
        (&codex["state"], &codex["detail"]),
        (
            &json!("ready"),
            &json!("Uses the model provider azure of Codex's own settings")
        )
    );
    assert_eq!(open.0.route(&ask(Work::Work)).error, None);
}

#[test]
fn a_key_in_the_environment_is_used_only_when_the_user_says_so() {
    let mut home = Home::new();
    let files = [
        ("version", "codex-cli 1.0.0"),
        ("status", "Not logged in"),
        ("signed-out", ""),
    ];
    home.install("codex", &files);
    home.variables.insert("CODEX_API_KEY", KEY.to_string());
    home.variables
        .insert("OPENAI_API_KEY", "sk-of-the-api-0123456789".to_string());
    let open = home.open();
    // A run with the sign-in does not get the key, so it does not count.
    let codex = open.looked_at("codex");
    assert_eq!(
        (&codex["state"], &codex["key"]),
        (&json!("not_signed_in"), &json!("env"))
    );
    assert!(open.0.cli(ProviderId::Codex).unwrap().key.is_none());

    open.post("providers/codex", json!({ "use_key": true }));
    let codex = open.looked_at("codex");
    assert_eq!(
        (&codex["state"], &codex["detail"]),
        (&json!("ready"), &json!("Uses the key in CODEX_API_KEY"))
    );
    let (variable, key) = open.0.cli(ProviderId::Codex).unwrap().key.unwrap();
    assert_eq!((variable, key.expose()), ("CODEX_API_KEY", KEY));
}

fn write_file(dir: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), text).unwrap();
}

#[test]
fn the_first_start_takes_over_the_reviewers_settings() {
    let home = Home::new();
    let old = json!({
        "model": "gpt-5", "effort": "xhigh", "base_url": "https://example.com/v1", "max_tokens": 5_000_000,
    });
    write_file(&home.data(), "reviewer.json", &old.to_string());
    write_file(
        &home.data(),
        "secrets.json",
        &json!({ "openai_api_key": KEY }).to_string(),
    );
    let pick = json!({ "provider": "openai", "model": "gpt-5", "effort": "xhigh" });
    let check = |open: &Open| {
        let all = open.get("providers");
        let openai = &all["providers"][2];
        assert_eq!(
            (&openai["base_url"], &openai["key"], &openai["models"][0]["id"]),
            (&json!("https://example.com/v1"), &json!("file"), &json!("gpt-5"))
        );
        let rule =
            json!({ "id": "r1", "project": null, "context": null, "status": null, "work": "review", "use": pick });
        assert_eq!(all["rules"], json!([rule]));
        assert_eq!(all["default"]["provider"], "codex");
        let route = open.0.route(&ask(Work::Review));
        assert_eq!(
            (route.label.as_str(), route.why.as_str()),
            ("gpt-5 · xhigh", "Rule: code reviews")
        );
    };
    check(&home.open());
    // Once only: what the Reviewer writes there later is its own.
    write_file(&home.data(), "reviewer.json", r#"{"max_tokens":20000}"#);
    check(&home.open());

    // An address alone makes no rule; a damaged file is kept aside.
    let home = Home::new();
    write_file(
        &home.data(),
        "reviewer.json",
        r#"{"model":"","base_url":"https://example.com/v1"}"#,
    );
    let all = home.open().get("providers");
    assert_eq!(
        (&all["rules"], &all["providers"][2]["models"]),
        (&json!([]), &json!([]))
    );
    assert_eq!(all["providers"][2]["base_url"], "https://example.com/v1");
    write_file(&home.data(), "providers.json", "{ not json");
    assert_eq!(home.open().get("providers")["default"]["provider"], "codex");
    let aside = std::fs::read_to_string(home.data().join("providers.json.unreadable")).unwrap();
    assert_eq!(aside, "{ not json");
}

#[test]
fn a_key_never_goes_to_another_host_when_the_settings_are_lost() {
    let gateway = json!({ "base_url": "https://gateway.example/v1", "api_key": KEY });
    let home = Home::new();
    home.open().post("providers/openai", gateway);
    write_file(&home.data(), "providers.json", "{ not json");
    let open = home.open();
    let openai = open.provider("openai");
    assert_eq!(
        (&openai["base_url"], &openai["key"], &openai["state"]),
        (&json!("https://api.openai.com/v1"), &Value::Null, &json!("no_key"))
    );
    let detail = openai["detail"].as_str().unwrap();
    assert!(detail.contains("is for another address"), "{detail}");
    assert!(open.0.api(ProviderId::Openai).is_err());
    let error = open.get("providers")["settings_error"].as_str().unwrap().to_string();
    assert!(
        error.contains("providers.json could not be read") && error.contains("providers.json.unreadable"),
        "{error}"
    );
    // With its address it is used again, and what was saved is no longer damaged.
    let all = open.post("providers/openai", json!({ "base_url": "https://gateway.example/v1" }));
    assert_eq!(keys(&all), ["providers", "default", "rules", "here"]);
    assert_eq!(home.open().0.api(ProviderId::Openai).unwrap().key.expose(), KEY);

    // A key from before addresses were kept: nobody knows its host, not even
    // after the next change of the settings.
    let home = Home::new();
    let old = json!({ "openai_api_key": KEY }).to_string();
    write_file(&home.data(), "secrets.json", &old);
    write_file(&home.data(), "providers.json", "{ not json");
    home.open().post("providers", json!({ "default": null }));
    assert!(home.open().0.api(ProviderId::Openai).is_err());
}

#[test]
fn a_file_that_cannot_be_read_is_not_written_over() {
    let home = Home::new();
    // A folder in its place cannot be read or copied, for root neither.
    std::fs::create_dir_all(home.data().join("providers.json/kept")).unwrap();
    let error = home.open().refused("providers", json!({ "default": null }));
    assert!(
        error.contains("nothing was saved") && error.contains("providers.json could not be read"),
        "{error}"
    );
    assert!(home.data().join("providers.json/kept").exists());

    let home = Home::new();
    let damaged = format!(r#"{{"openai_api_key":"{KEY}", "anthropic_api_key":"{KEY}",}}"#);
    write_file(&home.data(), "secrets.json", &damaged);
    let open = home.open();
    let error = open.get("providers")["settings_error"].as_str().unwrap().to_string();
    assert!(error.contains("secrets.json is damaged"), "{error}");
    for key in [KEY, ""] {
        let error = open.refused("providers/openai", json!({ "api_key": key }));
        assert!(error.contains("secrets.json is damaged"), "{error}");
    }
    let left = std::fs::read_to_string(home.data().join("secrets.json")).unwrap();
    assert_eq!(left, damaged, "the other key is still in it");
}

#[test]
fn an_address_that_cannot_be_saved_leaves_the_key() {
    let home = Home::new();
    let open = home.open();
    open.post("providers/openai", json!({ "api_key": KEY }));
    let settings = home.data().join("providers.json");
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir_all(settings.join("in-the-way")).unwrap();
    let error = open.refused("providers/openai", json!({ "base_url": "https://example.com/v1" }));
    assert!(error.contains("the AI providers could not be saved"), "{error}");
    assert_eq!(open.0.api(ProviderId::Openai).unwrap().key.expose(), KEY);
    let file = std::fs::read_to_string(home.data().join("secrets.json")).unwrap();
    assert!(file.contains(KEY), "the key is still stored");
}

/// One model on this computer, as the daemon knows it.
struct Here;

impl Nearby for Here {
    fn models(&self) -> Vec<Near> {
        vec![Near {
            model: Model {
                id: "local/qwen".into(),
                name: "Qwen".into(),
                effort: "medium".into(),
                efforts: vec!["low".into(), "medium".into()],
            },
            window: 12_288,
        }]
    }

    fn address(&self) -> Option<String> {
        Some("http://127.0.0.1:8787".into())
    }
}

#[test]
fn a_model_of_this_computer_needs_no_program_and_no_key() {
    let home = Home::new();
    let open = home.open();
    let pick = Use {
        provider: ProviderId::Codex,
        model: "local/qwen".into(),
        effort: "low".into(),
    };
    let to = |work| {
        let own = Some(&pick);
        open.0.route(&Ask { own, ..ask(work) })
    };
    let missing = to(Work::Discuss).error.unwrap();
    assert!(missing.contains("not set up on this computer"), "{missing}");

    open.0.set_nearby(Here);
    // Codex is not installed, and no key is there. It reviews as well, which Codex does not.
    for work in [Work::Discuss, Work::Plan, Work::Work, Work::Review] {
        let route = to(work);
        assert_eq!((route.error, route.pick.as_ref()), (None, Some(&pick)));
        assert_eq!(
            (route.provider.as_str(), route.label.as_str()),
            ("Argus agent", "Qwen · low")
        );
    }
    assert_eq!(pick.by(), ProviderId::Openai);
    let api = open.0.api_for(&pick).unwrap();
    assert_eq!(
        (api.base_url.as_str(), api.window),
        ("http://127.0.0.1:8787/v1", Some(12_288))
    );
    let here = &open.get("providers")["here"];
    assert_eq!(
        (&here["id"], &here["models"][0]["id"]),
        (&json!("local"), &json!("local/qwen"))
    );

    // Nobody chose one: it is not taken by itself, and said that it is there.
    let none = open.0.route(&ask(Work::Plan));
    assert!(none.pick.as_ref().is_none_or(|pick| !pick.is_local()), "{none:?}");

    // Codex as it is set up, with this model in its settings: it is not Codex that works then,
    // and need not be installed.
    let past = |set: Option<&str>| {
        let set = set.map(String::from);
        open.0.route_past_codex(&ask(Work::Work), || set)
    };
    let own = past(Some("local/qwen"));
    assert_eq!(own.error, None);
    assert_eq!((own.provider.as_str(), own.label.as_str()), ("Argus agent", "Qwen"));
    assert!(own.pick.unwrap().is_local());
    for set in [None, Some("gpt-6-luna"), Some("local/gone")] {
        assert_eq!(past(set).provider, none.provider, "{set:?}");
    }
}
