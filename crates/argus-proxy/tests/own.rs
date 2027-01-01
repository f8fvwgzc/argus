//! Argus's own agent through real daemons and sockets: it works on an issue, for a team on its
//! own computer, and for a team at the computer that has the code. Only the model is not real:
//! a small server answers from a script, and keeps every request.

#![cfg(target_os = "macos")]

use computers::*;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod computers;

const KEY: &str = "sk-test-do-not-show-0123456789";

/// No program is used in these tests.
fn bin() -> &'static Path {
    programs(&[("codex", "#!/bin/sh\nexit 1\n"), ("claude", "#!/bin/sh\nexit 1\n")])
}

/// The stand-in for OpenAI's server.
struct Model {
    server: Arc<tiny_http::Server>,
    turns: Arc<Mutex<VecDeque<Vec<Value>>>>,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl Model {
    /// One that `computer` has a key for.
    fn of(computer: &Computer, turns: Vec<Vec<Value>>) -> Model {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let model = Model {
            server: server.clone(),
            turns: Arc::new(Mutex::new(turns.into())),
            bodies: Arc::default(),
        };
        let (script, got) = (model.turns.clone(), model.bodies.clone());
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                got.lock().unwrap().push(serde_json::from_str(&body).unwrap());
                let items = script.lock().unwrap().pop_front();
                let items = items.unwrap_or_else(|| vec![say("Nobody asked for this.")]);
                let mut stream = String::new();
                for (i, item) in items.iter().enumerate() {
                    let done = json!({ "type": "response.output_item.done", "output_index": i, "item": item });
                    stream += &format!("data: {done}\n\n");
                }
                let usage = json!({
                    "input_tokens": 1_000, "input_tokens_details": { "cached_tokens": 900 }, "output_tokens": 50,
                });
                let end = json!({ "type": "response.completed", "response": { "usage": usage } });
                stream += &format!("data: {end}\n\n");
                let _ = request.respond(tiny_http::Response::from_string(stream));
            }
        });
        let base = format!("http://{}/v1", model.server.server_addr());
        let settings = json!({ "api_key": KEY, "base_url": base, "models": [{ "id": "stand-in-model" }] });
        // On a busy Mac the daemon does not always see at once which program asks.
        until("the key in the settings", || {
            let (status, _) = computer.try_post("providers/openai", settings.clone());
            (status == 200).then_some(())
        });
        model
    }

    fn bodies(&self) -> Vec<Value> {
        self.bodies.lock().unwrap().clone()
    }

    /// What the tools gave, by the ids of the calls, as the last request has it.
    fn output(&self, id: &str) -> String {
        let last = self.bodies().pop().unwrap();
        let mut items = last["input"].as_array().unwrap().iter();
        let found = items.find(|item| item["type"] == "function_call_output" && item["call_id"] == id);
        let found = found.unwrap_or_else(|| panic!("no output of {id}: {last:#}"));
        found["output"].as_str().unwrap().to_string()
    }
}

impl Drop for Model {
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

fn picked() -> Value {
    json!({ "provider": "openai", "model": "stand-in-model", "effort": "medium" })
}

/// The names of the tools in a request, in their order.
fn tools(body: &Value) -> Vec<&str> {
    let tools = body["tools"].as_array().unwrap().iter();
    tools.map(|tool| tool["name"].as_str().unwrap()).collect()
}

const FILES: [&str; 4] = ["list_files", "read_file", "search_text", "show_changes"];
const CHANGES: [&str; 4] = ["write_file", "edit_file", "delete_file", "move_file"];

/// What begins every request, up to the first message.
fn start(body: &Value) -> (String, String) {
    (body["instructions"].to_string(), body["tools"].to_string())
}

#[test]
fn an_issue_is_worked_on_with_files_graph_and_a_test() {
    bin();
    let computer = Computer::new(None);
    computer.daemon.add_repo(&computer.repo).unwrap();
    let model = Model::of(
        &computer,
        vec![
            vec![
                call("1", "read_file", json!({ "path": "cart.rs" })),
                call("2", "ask_graph", json!({ "name": "total", "what": "find" })),
            ],
            vec![call(
                "3",
                "edit_file",
                json!({ "path": "cart.rs", "old": "fn total() {}", "new": "fn total() -> u32 { 7 }" }),
            )],
            vec![call(
                "4",
                "run_command",
                json!({ "command": "grep -c u32 cart.rs; echo checked > out.txt; ls" }),
            )],
            vec![say("total() gives 7 now, see cart.rs:1. I ran grep.")],
        ],
    );
    let issue = computer.post(
        "board/issues",
        json!({ "project_id": computer.project(), "title": "Count the cart", "body": "total() shall give 7." }),
    );
    let id = issue["id"].as_str().unwrap();
    let path = format!("board/issues/{id}");
    computer.post(&path, json!({ "use": picked() }));
    computer.post(&format!("{path}/run"), json!({ "mode": "work" }));
    let done = computer.ended(id);
    assert!(done["run"]["error"].is_null(), "{done:#}");
    let worktree = PathBuf::from(done["worktree"].as_str().unwrap());
    assert_ne!(worktree, computer.repo);
    let text = |file: &str| std::fs::read_to_string(worktree.join(file)).unwrap();
    assert_eq!(text("cart.rs"), "fn total() -> u32 { 7 }\n");
    assert_eq!(text("out.txt"), "checked\n");
    assert_eq!(
        std::fs::read_to_string(computer.repo.join("cart.rs")).unwrap(),
        "fn total() {}\n"
    );

    let bodies = model.bodies();
    assert_eq!(bodies.len(), 4);
    let all: Vec<&str> = FILES
        .into_iter()
        .chain(CHANGES)
        .chain(["ask_graph", "run_command"])
        .collect();
    assert_eq!(tools(&bodies[0]), all);
    // Each request begins with the bytes of the one before it.
    for (before, after) in bodies.iter().zip(&bodies[1..]) {
        assert_eq!(start(before), start(after));
        let (before, after) = (before["input"].as_array().unwrap(), after["input"].as_array().unwrap());
        assert_eq!(before[..], after[..before.len()]);
    }
    assert!(model.output("1").contains("1\tfn total() {}"), "{}", model.output("1"));
    assert!(model.output("2").contains("cart.rs"), "{}", model.output("2"));
    let ran = model.output("4");
    assert!(
        ran.starts_with("exit 0 after ") && ran.contains("\n1\n") && ran.contains("out.txt"),
        "{ran}"
    );

    // The steps as the page of the issue shows them.
    let items = computer.get(&format!("{path}/items"))["items"].clone();
    let steps: Vec<(String, bool)> = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "tool")
        .map(|item| (item["tool"].as_str().unwrap().to_string(), item["ok"] != false))
        .collect();
    let named = |name: &str| (name.to_string(), true);
    assert_eq!(
        steps,
        [
            named("read_file"),
            named("search_symbols"),
            named("edit"),
            named("shell")
        ],
        "{items:#}"
    );
    let said = items
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|item| item["kind"] == "assistant");
    assert!(
        said.unwrap()["text"]
            .as_str()
            .unwrap()
            .starts_with("total() gives 7 now"),
        "{items:#}"
    );
}

fn say_in(computer: &Computer, space: &str, text: &str) {
    computer.post(&format!("{space}/channel"), json!({ "text": text }));
}

/// The posts of agents that a computer shows.
fn of_agents(computer: &Computer, space: &str) -> Vec<Value> {
    let read = computer.get(&format!("{space}/channel"));
    let posts = read["posts"].as_array().unwrap().clone().into_iter();
    posts.filter(|post| post["author"]["kind"] == "agent").collect()
}

fn answer(computer: &Computer, space: &str, count: usize) -> Value {
    until("the answer of the agent", || {
        let posts = of_agents(computer, space);
        (posts.len() >= count).then(|| posts[count - 1].clone())
    })
}

#[test]
fn a_teammate_gets_an_answer_and_a_change_without_any_program() {
    bin();
    let (bat, saraa, id) = two_in_a_workspace("participant");
    let space = format!("team/workspaces/{id}");
    let model = Model::of(
        &saraa,
        vec![
            vec![call("1", "read_file", json!({ "path": "cart.rs" }))],
            vec![say(
                "It is empty, see cart-demo cart.rs:1.\n\nWork on: #add-tax in cart-demo",
            )],
            vec![call(
                "2",
                "write_file",
                json!({ "path": "tax.rs", "text": "fn tax() {}\n" }),
            )],
            vec![call("3", "run_command", json!({ "command": "test -f tax.rs && pwd" }))],
            vec![say(
                "Count the tax\n\ntax() is in cart-demo tax.rs:1. `test -f tax.rs` passed.",
            )],
        ],
    );
    saraa.post(
        &format!("{space}/agent"),
        json!({ "level": "changes", "use": picked() }),
    );
    let mine = until("the program of the agent", || {
        let mine = saraa.get(&space)["agent"].clone();
        mine["program"].is_string().then_some(mine)
    });
    assert_eq!(
        (&mine["program"], &mine["label"], &mine["state"]),
        (
            &json!("argus"),
            &json!("Argus agent · stand-in-model · medium"),
            &json!("ready")
        ),
        "{mine:#}"
    );
    say_in(&bat, &space, "@saraa-agent Please add the tax.");
    // Its first answer names the branch, the next one is about the change.
    let post = answer(&bat, &space, 2);
    assert!(
        post["text"]
            .as_str()
            .unwrap()
            .contains("tax() is in cart-demo tax.rs:1"),
        "{post:#}"
    );
    assert_eq!(post["author"]["agent"], "argus", "{post:#}");

    let bodies = model.bodies();
    assert_eq!(bodies.len(), 5);
    let reads: Vec<&str> = FILES.into_iter().chain(["ask_graph"]).collect();
    assert_eq!(tools(&bodies[0]), reads);
    let all: Vec<&str> = FILES
        .into_iter()
        .chain(CHANGES)
        .chain(["ask_graph", "run_command"])
        .collect();
    assert_eq!(tools(&bodies[2]), all);
    let first = bodies[0]["input"][0].to_string();
    assert!(
        first.contains("Argus workspace turn: answer.") && !first.contains("local_graph"),
        "{first}"
    );
    assert!(model.output("3").starts_with("exit 0 after "), "{}", model.output("3"));

    // The change is a commit of the branch, and its message names no program of others.
    let log = until("the branch at the teammate's", || {
        let log = git(&bat.repo, &["log", "--all", "--format=%B", "-n", "20"]);
        log.contains("Count the tax").then_some(log)
    });
    assert!(
        log.contains("Made by Saraa's agent (Argus agent)") && !log.contains("Co-authored-by"),
        "{log}"
    );
}

#[test]
fn it_works_on_code_that_is_at_the_computer_of_the_host() {
    bin();
    let (bat, saraa) = (Computer::new(None), Computer::folders(None));
    git(&saraa.repo, &["commit", "-q", "--amend", "-m", "Something else"]);
    let saraa = saraa.serve();
    let space = format!("team/workspaces/{}", joined_without_code(&bat, &saraa));
    bat.daemon.add_repo(&bat.repo).unwrap();
    bat.post(&format!("{space}/core"), json!({ "open": true }));
    let model = Model::of(
        &saraa,
        vec![
            vec![
                call("1", "ask_graph", json!({ "name": "total", "what": "find" })),
                call("2", "read_file", json!({ "path": "cart.rs" })),
            ],
            vec![say(
                "It gives nothing, see cart-demo cart.rs:1.\n\nWork on: #cart-total in cart-demo",
            )],
            vec![call(
                "3",
                "edit_file",
                json!({ "path": "cart.rs", "old": "{}", "new": "-> u32 { 7 }" }),
            )],
            vec![call("4", "show_changes", json!({}))],
            vec![say(
                "Give the total\n\ntotal() gives 7, see cart-demo cart.rs:1. No test ran.",
            )],
            vec![say("I run the check.\n\nWork on: #cart-total in cart-demo")],
            vec![call(
                "5",
                "run_command",
                json!({ "command": "grep -c u32 cart.rs; echo checked > out.txt; pwd; ls" }),
            )],
            vec![say("Check the total\n\ngrep finds the type in cart-demo cart.rs:1.")],
        ],
    );
    saraa.post(
        &format!("{space}/agent"),
        json!({ "level": "changes", "use": picked() }),
    );
    until("the open computer of Bat", || {
        (saraa.get(&space)["repos"][0]["elsewhere"]["state"] == "open").then_some(())
    });
    say_in(&bat, &space, "@saraa-agent Let total() in cart.rs give 7.");
    let post = answer(&bat, &space, 2);
    assert!(post["text"].as_str().unwrap().contains("total() gives 7"), "{post:#}");

    let bodies = model.bodies();
    assert_eq!(bodies.len(), 5, "{:#}", bodies.last().unwrap());
    let all: Vec<&str> = FILES.into_iter().chain(CHANGES).chain(["ask_graph"]).collect();
    assert_eq!(tools(&bodies[2]), all);
    // It begins with what the graph at Bat's knows, and is told that nothing can be run there.
    let told = bodies[2]["input"].to_string();
    assert!(told.contains("What Argus knows about the code of cart-demo"), "{told}");
    assert!(
        told.contains("You can run nothing there") && !told.contains("team_code"),
        "{told}"
    );
    assert!(
        model.output("4").contains("+fn total() -> u32 { 7 }"),
        "{}",
        model.output("4")
    );
    let log = until("the commit at Bat's", || {
        let log = git(&bat.repo, &["log", "--all", "--format=%B", "-n", "20"]);
        log.contains("Give the total").then_some(log)
    });
    assert!(log.contains("Saraa's agent (Argus agent)"), "{log}");

    // Bat allows commands too. The same conversation has the tool from then on, and is told.
    bat.post(&format!("{space}/core"), json!({ "runs": true }));
    say_in(&bat, &space, "@saraa-agent Run the check.");
    let post = answer(&bat, &space, 4);
    assert!(
        post["text"].as_str().unwrap().contains("grep finds the type"),
        "{post:#}"
    );
    let bodies = model.bodies();
    assert_eq!(bodies.len(), 8, "{:#}", bodies.last().unwrap());
    let all: Vec<&str> = all.into_iter().chain(["run_command"]).collect();
    assert_eq!(tools(&bodies[6]), all);
    let told = bodies[6]["input"].to_string();
    assert!(
        told.contains("run those of what you touched with `run_command`"),
        "{told}"
    );
    let ran = model.output("5");
    assert!(
        ran.starts_with("exit 0 after ") && ran.contains("\n1\n") && ran.contains("out.txt"),
        "{ran}"
    );
    assert!(
        !ran.contains(bat.data.to_str().unwrap()) && !ran.contains(bat.repo.to_str().unwrap()),
        "{ran}"
    );
    until("what the command made, in the branch", || {
        let log = git(&bat.repo, &["log", "--all", "--format=%s", "--name-only", "-n", "20"]);
        (log.contains("Check the total") && log.contains("out.txt")).then_some(())
    });
    assert!(!bat.repo.join("out.txt").exists());
}
