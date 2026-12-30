//! What the daemon gives a program that works for a team's workspace, and what it does not:
//! its request goes to the model as it was written, its graph tools know every folder of the
//! turn, and the memory of this computer stays closed to it.

use argus_proxy::server::{bind, Config, Daemon};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Desk {
    _dir: tempfile::TempDir,
    root: PathBuf,
    daemon: Arc<Daemon>,
    server: Arc<tiny_http::Server>,
    address: String,
    /// What the provider was sent.
    received: Arc<Mutex<Vec<Vec<u8>>>>,
    agent: ureq::Agent,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.daemon.end_runs();
        self.server.unblock();
    }
}

const CART: &str = "def cart_total(items):\n    \"\"\"The total of a cart in cents.\"\"\"\n    return sum(items) + cart_tax(items)\n\n\ndef cart_tax(items):\n    return len(items)\n";
const PAY: &str = "def pay_order(order):\n    \"\"\"Take the money for an order.\"\"\"\n    return order.amount\n";

impl Desk {
    /// Two repositories with a graph each: `cart-demo` and `pay-demo`.
    fn new() -> Desk {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (name, file, text) in [("cart-demo", "cart.py", CART), ("pay-demo", "pay.py", PAY)] {
            let repo = root.join("work").join(name);
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::write(repo.join(file), text).unwrap();
        }
        let provider = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let upstream = format!("http://{}/v1", provider.server_addr().to_ip().unwrap());
        let received = Arc::new(Mutex::new(Vec::new()));
        let log = received.clone();
        std::thread::spawn(move || {
            for mut request in provider.incoming_requests() {
                let mut body = Vec::new();
                std::io::Read::read_to_end(request.as_reader(), &mut body).unwrap();
                log.lock().unwrap().push(body);
                let _ = request.respond(tiny_http::Response::from_string("{}"));
            }
        });
        // A daemon that was killed in the middle of a turn.
        std::fs::create_dir_all(root.join("data/t/turn-1")).unwrap();
        std::fs::write(root.join("data/t/turn-1/scratch.txt"), "x").unwrap();
        let mut cfg = Config::new(root.join("data"));
        cfg.port = 0;
        cfg.codex_home = Some(root.join("codex"));
        cfg.upstream_api = upstream;
        cfg.workspaces = vec![root.join("work")];
        let daemon = Daemon::open(cfg).unwrap();
        let (server, address) = bind(&daemon).unwrap();
        let server = Arc::new(server);
        let (serving, listening) = (daemon.clone(), server.clone());
        std::thread::spawn(move || {
            for request in listening.incoming_requests() {
                let daemon = serving.clone();
                std::thread::spawn(move || daemon.handle(request));
            }
        });
        let config = ureq::Agent::config_builder().http_status_as_error(false);
        let config = config.timeout_global(Some(Duration::from_secs(60))).build();
        let desk = Desk {
            _dir: dir,
            root,
            daemon,
            server,
            address: format!("http://{address}"),
            received,
            agent: ureq::Agent::new_with_config(config),
        };
        for name in ["cart-demo", "pay-demo"] {
            desk.post("/argus/api/repos", json!({ "path": desk.repo(name) }));
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        while desk.status()["repos"]
            .as_array()
            .unwrap()
            .iter()
            .any(|repo| repo["state"] != "ready")
        {
            assert!(Instant::now() < deadline, "no graph");
            std::thread::sleep(Duration::from_millis(50));
        }
        desk
    }

    fn repo(&self, name: &str) -> PathBuf {
        self.root.join("work").join(name)
    }

    fn status(&self) -> Value {
        let answer = self
            .agent
            .get(format!("{}/argus/api/status", self.address))
            .call()
            .unwrap();
        serde_json::from_slice(&answer.into_body().read_to_vec().unwrap()).unwrap()
    }

    fn post(&self, path: &str, body: Value) -> Value {
        let request = self.agent.post(format!("{}{path}", self.address));
        let request = request
            .header("Content-Type", "application/json")
            .header("Authorization", "Bearer k");
        let answer = request.send(body.to_string()).unwrap();
        let status = answer.status().as_u16();
        let body = answer.into_body().read_to_vec().unwrap();
        assert_eq!(status, 200, "{path}: {}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }

    /// The first request of a conversation of Codex in `cart-demo`, and what the provider got.
    fn send(&self, conversation: &str, asked: &str) -> (Vec<u8>, Vec<u8>) {
        let body = first_request(&self.repo("cart-demo"), conversation, asked);
        self.post("/v1/responses", body.clone());
        let received = self.received.lock().unwrap().last().cloned().unwrap();
        (body.to_string().into_bytes(), received)
    }
}

fn first_request(cwd: &Path, conversation: &str, asked: &str) -> Value {
    let message =
        |text: &str| json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] });
    let place = format!(
        "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
        cwd.display()
    );
    json!({ "model": "gpt-test", "prompt_cache_key": conversation, "input": [message(&place), message(asked)] })
}

/// A teammate's post about code that the graph and the memory know something of.
const ASKED: &str = "cart_total forgets the shipping, please fix it in cart.py";

#[test]
fn a_turn_for_a_workspace_goes_to_the_model_as_it_was_written() {
    let desk = Desk::new();
    let fact = json!({ "name": "retain_memory", "arguments": {
        "text": "cart_total in cart.py counts in cents, never in a float", "key": "cart.total", "kind": "decision" } });
    let url = format!("/mcp?repo={}", desk.repo("cart-demo").display());
    let kept = desk.post(
        &url,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": fact }),
    );
    assert!(kept.to_string().contains("stored"), "{kept}");

    // The same words from the user: Argus puts them in order, with the code and the fact.
    let (asked, sent) = desk.send("typed", ASKED);
    let sent = String::from_utf8(sent).unwrap();
    assert!(sent.len() > asked.len() + 500, "{sent}");
    assert!(
        sent.contains("def cart_total") && sent.contains("never in a float"),
        "{sent}"
    );

    // For a workspace: every byte is the program's own.
    let turn = format!(
        "Argus workspace turn: you are bat-agent, the coding agent of Bat.\n\n<team-abc>\n- Saraa asks: {ASKED}\n\
         [user_message]\n{ASKED}\n[/user_message]\n</team-abc>\n\nAnswer with facts from the code."
    );
    assert!(argus_mate::is_mate_prompt(&turn));
    let (asked, sent) = desk.send("for-a-workspace", &turn);
    assert_eq!(String::from_utf8(sent).unwrap(), String::from_utf8(asked).unwrap());

    // And so is the next turn of that conversation.
    let mut body = first_request(&desk.repo("cart-demo"), "for-a-workspace", &turn);
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "It is in cart.py." }] }));
    items.push(json!({ "type": "message", "role": "user", "content": [{ "type": "input_text",
        "text": "Argus workspace turn: new posts.\n\n<team-def>\n- Saraa asks: does cart_tax need it too?\n</team-def>" }] }));
    desk.post("/v1/responses", body.clone());
    let sent = desk.received.lock().unwrap().last().cloned().unwrap();
    assert_eq!(String::from_utf8(sent).unwrap(), body.to_string());
}

#[test]
fn what_a_turn_left_is_gone_when_the_daemon_starts_again() {
    let desk = Desk::new();
    assert!(desk.root.join("data").is_dir() && !desk.root.join("data/t").exists());
}

#[test]
fn the_graph_tools_of_a_turn_know_each_of_its_folders_and_no_memory() {
    let desk = Desk::new();
    let (cart, pay) = (desk.repo("cart-demo"), desk.repo("pay-demo"));
    let turn = format!("/mcp?repo={}&also={}&memory=off", cart.display(), pay.display());
    let ask = |url: &str, method: &str, params: Value| {
        desk.post(
            url,
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
        )
    };
    let call = |url: &str, name: &str, arguments: Value| {
        let answer = ask(url, "tools/call", json!({ "name": name, "arguments": arguments }));
        let text = answer["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    };

    // A full path in the other folder is answered from that one's graph.
    let file = |path: PathBuf| json!({ "file": path });
    let outline = call(&turn, "get_file_outline", file(pay.join("pay.py")));
    assert!(outline.contains("pay_order"), "{outline}");
    let outline = call(&turn, "get_file_outline", file(cart.join("cart.py")));
    assert!(outline.contains("cart_total"), "{outline}");
    // A name alone is one of the first folder, and the answer says so: that there is none
    // must not be taken for all of them.
    let note = format!(
        "note: this answer is about {}. To ask about another folder, name a file in it by its absolute path, or \
         search it with grep.\n",
        cart.canonicalize().unwrap().display()
    );
    let outline = call(&turn, "get_file_outline", json!({ "file": "cart.py" }));
    assert!(
        outline.starts_with(&note) && outline.contains("cart_total"),
        "{outline}"
    );
    let found = call(&turn, "search_symbols", json!({ "query": "pay_order" }));
    assert!(
        found.starts_with(&format!("{note}No symbol matches `pay_order`.")),
        "{found}"
    );
    let outline = call(&turn, "get_file_outline", file(cart.join("cart.py")));
    assert!(!outline.contains("note: "), "{outline}");
    // Without the further folder its files are not to be had, as before.
    let one = format!("/mcp?repo={}", cart.display());
    let outline = call(&one, "get_file_outline", file(pay.join("pay.py")));
    assert!(!outline.contains("pay_order"), "{outline}");
    let found = call(&one, "search_symbols", json!({ "query": "pay_order" }));
    assert!(found.starts_with("No symbol matches `pay_order`."), "{found}");

    // The memory: not named, not read, not written.
    let names = |url: &str| {
        let list = ask(url, "tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().unwrap().iter();
        tools
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (all, given) = (names(&one), names(&turn));
    let closed: Vec<&String> = all.iter().filter(|name| !given.contains(name)).collect();
    assert_eq!(closed, ["recall_memory", "retain_memory"], "{given:?}");
    let begins = ask(&turn, "initialize", json!({ "protocolVersion": "2025-06-18" }));
    assert!(!begins.to_string().contains("_memory"), "{begins}");
    let fact = json!({ "text": "pay_order takes cents", "key": "pay.cents", "kind": "decision" });
    for url in [turn.as_str(), &format!("/mcp?repo={}&memory=off", pay.display())] {
        let kept = call(url, "retain_memory", fact.clone());
        assert_eq!(kept, "The memory of this computer is closed here.\n");
        let read = call(url, "local_graph.recall_memory", json!({ "query": "cents" }));
        assert_eq!(read, "The memory of this computer is closed here.\n");
    }
    for repo in [&cart, &pay] {
        let found = call(
            &format!("/mcp?repo={}", repo.display()),
            "recall_memory",
            json!({ "query": "cents" }),
        );
        assert!(!found.contains("takes cents"), "{found}");
    }
}
