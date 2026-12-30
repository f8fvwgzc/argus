//! A daemon whose team link was never switched on sends what Argus 0.7.0 sent, byte for
//! byte: the prompts of the board to Codex and how Codex is called, the answers of the two
//! graph tools the team can add a line to, and a request on its way to the provider.
//!
//! `recorded/without-a-team-0.7.0.txt` was written by this same file, run against the
//! code of 0.7.0 (`RECORD_TO=<file>` writes instead of comparing). Only the temporary
//! folder and the daemon's port are masked. A change that is meant to alter one of these
//! texts needs a new recording; any other difference is a mistake.
//!
//! The same holds where a workspace was made, and where the agent may do everything in it,
//! as soon as the link is off again.

use argus_proxy::server::{bind, Config, Daemon};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RECORDED: &str = include_str!("recorded/without-a-team-0.7.0.txt");

/// Keeps how it was called and every prompt, in the order they came.
const CODEX: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
case "$*" in
    --version) echo "codex-cli 0.160.0"; exit ;;
    "login status") echo "Logged in using ChatGPT"; exit ;;
esac
prompt=$(cat)
{ printf '=== codex %s\n' "$*"; printf '%s\n' "$prompt"; } >> "$here/told"
echo '{"type":"thread.started","thread_id":"recorded-thread"}'
echo '{"type":"turn.started"}'
case "$*" in *workspace-write*) echo 'fn rounding() {}' > rounding.rs ;; esac
echo '{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"The answer."}}'
echo '{"type":"turn.completed","usage":{}}'
"#;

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

fn git(dir: &Path, args: &[&str]) {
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
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
}

fn read(response: ureq::http::Response<ureq::Body>) -> (u16, Value) {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

// The only test of this file: it changes PATH, which is the whole process's.
#[test]
fn a_daemon_without_a_team_sends_what_0_7_0_sent() {
    for has_team in [false, true] {
        let record = sent(has_team);
        if let Some(file) = std::env::var_os("RECORD_TO") {
            std::fs::write(&file, &record).unwrap();
            return;
        }
        if record != RECORDED {
            let (now, then): (Vec<&str>, Vec<&str>) = (record.lines().collect(), RECORDED.lines().collect());
            let at = (0..now.len().max(then.len()))
                .find(|n| now.get(*n) != then.get(*n))
                .unwrap_or(0);
            panic!(
                "with a team that is switched off: {has_team}. Line {} differs from what 0.7.0 sent.\n  0.7.0: {:?}\n  \
                 now:   {:?}\n\nall of it now:\n{record}",
                at + 1,
                then.get(at),
                now.get(at)
            );
        }
    }
}

/// Everything a daemon sent, on a computer of its own. `has_team`: with a workspace for the
/// project, and an agent in it that may do everything, but with the link switched off.
fn sent(has_team: bool) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, bin, day) = (
        root.join("work/cart-demo"),
        root.join("bin"),
        root.join("codex/sessions/2026/01/01"),
    );
    for folder in [&repo, &bin, &day] {
        std::fs::create_dir_all(folder).unwrap();
    }
    git(&repo, &["init", "-q", "-b", "main"]);
    let cart = "fn total(items: &[u32]) -> u32 {\n    items.iter().sum::<u32>() + tax(items)\n}\n\nfn tax(items: &[u32]) -> u32 {\n    items.len() as u32\n}\n";
    std::fs::write(repo.join("cart.rs"), cart).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add the cart"]);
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
    write_program(&bin.join("codex"), CODEX);
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(bin.clone()).chain(std::env::split_paths(&path));
    std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());

    // A provider that keeps what it is sent.
    let provider = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let upstream = format!("http://{}/v1", provider.server_addr().to_ip().unwrap());
    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for mut request in provider.incoming_requests() {
            let body = serde_json::from_reader(request.as_reader()).unwrap_or(Value::Null);
            log.lock().unwrap().push(body);
            let _ = request.respond(tiny_http::Response::from_string("{}"));
        }
    });

    let data = root.join("data");
    let mut cfg = Config::new(data.clone());
    cfg.port = 0;
    cfg.codex_home = Some(root.join("codex"));
    cfg.upstream_api = upstream;
    // Else it links to no address of this computer itself.
    cfg.team.link.lab = has_team;
    let daemon = Daemon::open(cfg).unwrap();
    let (server, addr) = bind(&daemon).unwrap();
    let serving = daemon.clone();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let daemon = serving.clone();
            std::thread::spawn(move || daemon.handle(request));
        }
    });
    let config = ureq::Agent::config_builder().http_status_as_error(false);
    let agent = ureq::Agent::new_with_config(config.timeout_global(Some(Duration::from_secs(60))).build());
    let base = format!("http://{addr}/argus/api/");
    let get = |path: &str| {
        let (status, body) = read(agent.get(format!("{base}{path}")).call().unwrap());
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    };
    let post = |path: &str, body: Value| {
        let request = agent
            .post(format!("{base}{path}"))
            .header("Content-Type", "application/json");
        let (status, answer) = read(request.send(body.to_string()).unwrap());
        assert_eq!(status, 200, "POST {path}: {answer}");
        answer
    };
    let ended = |id: &str| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let board = get("board");
            let issue = board["issues"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["id"] == id)
                .cloned()
                .unwrap();
            if issue["run"]["state"] != "running" {
                assert_eq!(issue["run"]["state"], "idle", "{issue}");
                return;
            }
            assert!(Instant::now() < deadline, "the run does not end: {issue}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let tool = |name: &str, arguments: Value| {
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": name, "arguments": arguments } });
        let url = format!("http://{addr}/mcp?repo={}", repo.display());
        let request = agent.post(url).header("Content-Type", "application/json");
        let (_, answer) = read(request.send(call.to_string()).unwrap());
        let text = answer["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    };

    // The board: a question, a second one in the same thread, then the work.
    let project = get("projects")["projects"][0]["id"].as_str().unwrap().to_string();
    let issue = post(
        "board/issues",
        json!({ "project_id": project, "title": "Count the tax", "body": "The total leaves the tax out." }),
    );
    let id = issue["id"].as_str().unwrap();
    if has_team {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        post(
            "team",
            json!({ "on": true, "address": "127.0.0.1", "port": port, "device_name": "Bat" }),
        );
        let made = post("team/workspaces", json!({ "project_id": project, "name": "cart-demo" }));
        let space = format!("team/workspaces/{}", made["workspace"]["id"].as_str().unwrap());
        post(
            &format!("{space}/channel"),
            json!({ "text": "@bat-agent Is the tax in the total?" }),
        );
        post(&format!("{space}/agent"), json!({ "level": "pulls" }));
        post("team", json!({ "on": false }));
        assert_eq!(get(&space)["agent"]["level"], "pulls");
    }
    let run = format!("board/issues/{id}/run");
    for body in [
        json!({ "mode": "discuss", "message": "Where is the total counted?" }),
        json!({ "mode": "discuss", "message": "And who calls tax?" }),
        json!({ "mode": "work" }),
    ] {
        post(&run, body);
        ended(id);
    }
    let mut record = std::fs::read_to_string(bin.join("told")).unwrap();

    // The two graph tools whose answers the team can add a line to.
    for (name, arguments) in [
        ("get_file_outline", json!({ "file": "cart.rs" })),
        ("analyze_change_impact", json!({ "target": "cart.rs" })),
        ("analyze_change_impact", json!({ "target": "tax" })),
    ] {
        let answer = tool(name, arguments.clone());
        record.push_str(&format!("=== tool {name} {arguments}\n{answer}\n"));
    }

    // A request of Codex on its way to the provider, with what Argus puts into it.
    let message =
        |text: &str| json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] });
    let body = json!({ "model": "gpt-test", "prompt_cache_key": "typed-thread", "input": [
        message(&format!("<environment_context>\n  <cwd>{}</cwd>\n</environment_context>", repo.display())),
        message("The total leaves the tax out of the cart."),
    ] });
    let request = agent
        .post(format!("http://{addr}/v1/responses"))
        .header("Content-Type", "application/json")
        .header("Authorization", "Bearer test");
    request.send(body.to_string()).unwrap();
    let forwarded = received.lock().unwrap().last().cloned().unwrap();
    record.push_str(&format!(
        "=== request to the provider\n{}\n",
        serde_json::to_string_pretty(&forwarded).unwrap()
    ));

    // Nothing of the team was made on the way.
    assert_eq!(data.join("team").exists() || data.join("team.json").exists(), has_team);
    if let Some(team) = get("status").get("team").filter(|_| !has_team) {
        assert_eq!(
            team,
            &json!({ "on": false, "online": 0, "joins": 0, "needs": 0, "working": 0, "named": {} })
        );
    }

    daemon.end_runs();
    record
        .replace(root.to_str().unwrap(), "<root>")
        .replace(&addr.to_string(), "<daemon>")
}
