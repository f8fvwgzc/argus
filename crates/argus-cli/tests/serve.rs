//! The real `argus serve` in a home folder of its own, started as its user starts it.

#![cfg(unix)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Served {
    daemon: Child,
    /// `http://127.0.0.1:<port>/argus/api/`
    api: String,
    root: PathBuf,
    agent: ureq::Agent,
    _dir: tempfile::TempDir,
}

/// A failed test must leave nothing running.
impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// `argus serve` on a free port, where Codex never ran.
fn serve() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let bin = root.join("bin");
    for folder in [&bin, &root.join("home")] {
        std::fs::create_dir(folder).unwrap();
    }
    // It is found at once, so that no shell is asked where Codex is. Nothing here starts it.
    std::os::unix::fs::symlink("/usr/bin/true", bin.join("codex")).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(bin).chain(std::env::split_paths(&path));
    let mut command = Command::new(env!("CARGO_BIN_EXE_argus"));
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if ["ARGUS_", "LGE_", "CODEX_"].iter().any(|p| name.starts_with(p)) {
            command.env_remove(name);
        }
    }
    let mut daemon = command
        .args(["serve", "--host", "127.0.0.1", "--port", "0", "--data-dir"])
        .arg(root.join("data"))
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(daemon.stderr.take().unwrap()).lines();
    let address = loop {
        let line = log.next().expect("the daemon says where it listens").unwrap();
        if let Some((_, rest)) = line.split_once("proxy and page on ") {
            break rest.split_whitespace().next().unwrap().to_string();
        }
    };
    // Read on: a daemon must not fail to write its log.
    std::thread::spawn(move || log.for_each(drop));
    let config = ureq::Agent::config_builder().http_status_as_error(false).proxy(None);
    Served {
        daemon,
        api: format!("{address}/argus/api/"),
        root,
        agent: ureq::Agent::new_with_config(config.build()),
        _dir: dir,
    }
}

fn json_of(mut answer: ureq::http::Response<ureq::Body>) -> Value {
    serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap()
}

impl Served {
    fn get(&self, path: &str) -> Value {
        json_of(self.agent.get(format!("{}{path}", self.api)).call().unwrap())
    }

    fn post(&self, path: &str) -> Value {
        let request = self.agent.post(format!("{}{path}", self.api));
        json_of(request.header("Content-Type", "application/json").send("{}").unwrap())
    }
}

#[test]
fn a_codex_that_comes_after_argus_is_seen_without_a_restart() {
    let served = serve();
    let codex = served.root.join("home/.codex");
    assert_eq!(served.get("status")["codex_home"], Value::Null);
    assert_eq!(served.get("projects")["projects"], json!([]));
    let why = format!(
        "there is no Codex folder at {}: Codex makes it when it first runs. If yours is in another place, \
         set ARGUS_CODEX_HOME to it (in a container, mount it first) and restart Argus",
        codex.display()
    );
    for what in ["import-history", "discover", "compact-whatif"] {
        let answer = match what {
            "compact-whatif" => served.get(what),
            _ => served.post(what),
        };
        assert_eq!(answer, json!({ "error": why }), "{what}");
    }

    // Codex runs for the first time.
    let (day, shop) = (codex.join("sessions/2026/01/01"), served.root.join("shop"));
    for folder in [&day, &shop] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let line = |kind: &str, payload: Value| {
        json!({ "timestamp": "2026-01-01T00:00:00.000Z", "type": kind, "payload": payload }).to_string() + "\n"
    };
    let meta = json!({ "id": "thread-1", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": shop,
                       "originator": "codex_cli_rs", "source": "cli" });
    let used = json!({ "input_tokens": 9000, "cached_input_tokens": 0, "output_tokens": 10,
                       "reasoning_output_tokens": 1 });
    let count = json!({ "type": "token_count", "info": { "total_token_usage": used } });
    let rollout = "rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl";
    std::fs::write(
        day.join(rollout),
        line("session_meta", meta) + &line("event_msg", count),
    )
    .unwrap();

    assert_eq!(served.get("status")["codex_home"], json!(codex));
    // The list is not made anew within a second.
    let deadline = Instant::now() + Duration::from_secs(20);
    let projects = loop {
        let projects = served.get("projects")["projects"].take();
        if projects != json!([]) || Instant::now() > deadline {
            break projects;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(projects[0]["root"], json!(shop), "{projects:#}");
    assert_eq!(served.post("import-history")["imported"], 1);
}
