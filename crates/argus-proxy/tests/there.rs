//! An agent that works on a repository its own computer does not have. Its program runs here,
//! and every file it reads or changes is at the computer of the member who has them. Two real
//! daemons with a real link; the way of the calls ends in a folder of the test that stands for
//! the other computer, and in the real graph tools of the other daemon. No model runs.

use argus_proxy::server::there::Reach;
use argus_proxy::server::Daemon;
use argus_team::agents::RepoView;
use argus_team::lanes::Sent;
use argus_team::there::{BeginThere, Elsewhere, NoThere, Open, PlaceThere, WorkThere};
use computers::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod computers;

/// Calls both servers of its turn as the post asks, writes the answers down, one file a call,
/// and says something with what it read.
const BODY: &str = r#"
mkdir -p "$here/calls"
call=$(mktemp -d "$here/calls/XXXXXXXX")
cat > "$call/prompt"
printf '%s\n' "$@" > "$call/args"
pwd > "$call/cwd"
ls -A > "$call/ls"
echo $$ > "$call/pid"
prompt=$(cat "$call/prompt")
code=$(printf '%s\n' "$@" | grep -o 'http://[^"]*/code' | head -1)
graph=$(printf '%s\n' "$@" | grep -o 'http://[^"]*/graph' | head -1)
printf '%s' "$code" > "$call/code"
ask() {
    curl -s -m 60 -H 'Content-Type: application/json' -d "$3" "$2" > "$call/$1"
}
tool() {
    ask "$1" "$2" "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$3\",\"arguments\":$4}}"
}
case "$prompt" in
    "Argus workspace turn: work."*"Run the tests."*)
        tool ran "$code" run_command '{"command":"npm test"}' ;;
    "Argus workspace turn: work."*"Take your time."*)
        tool wrote "$code" write_file '{"path":"tax.rs","text":"fn tax() {}\n"}'
        touch "$call/begun"
        sleep 60 ;;
    "Argus workspace turn: work."*)
        tool wrote "$code" write_file '{"path":"tax.rs","text":"fn tax() {}\n"}'
        say 'Count the tax\n\ntax() is in cart-demo tax.rs:1.' ;;
    "Argus workspace turn:"*"Please add the tax."*)
        say 'I add tax() beside total().\n\nWork on: #add-tax in cart-demo' ;;
    "Argus workspace turn:"*"Take your time."*)
        touch "$call/begun"
        sleep 60 ;;
    "Argus workspace turn:"*)
        ask hello "$code" '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}'
        ask code_tools "$code" '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
        ask graph_tools "$graph" '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
        tool read "$code" read_file '{"repo":"cart-demo","path":"cart.rs"}'
        tool missing "$code" read_file '{"path":"no.rs"}'
        tool other "$code" read_file '{"repo":"private","path":"cart.rs"}'
        tool write "$code" write_file '{"path":"a.rs","text":"x"}'
        tool outline "$graph" get_file_outline '{"file":"cart.rs"}'
        tool outside "$graph" get_file_outline '{"file":"/etc/passwd"}'
        tool memory "$graph" recall_memory '{"query":"total"}'
        say "It says: $(grep -o 'fn [a-z]*' "$call/read" | head -1)" ;;
    *)
        say 'Nothing.' ;;
esac
touch "$call/done"
"#;

const CODEX: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
case "$*" in
    --version) echo "codex-cli 0.180.0"; exit ;;
    "login status") echo "Logged in using ChatGPT"; exit ;;
esac
say() {
    echo '{"type":"thread.started","thread_id":"thread-of-the-turn"}'
    echo '{"type":"turn.started"}'
    printf '{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"%s"}}\n' "$1"
    echo '{"type":"turn.completed","usage":{"input_tokens":900,"cached_input_tokens":500,"output_tokens":70}}'
}
"#;

const CLAUDE: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
case "$1" in
    --version) echo "2.1.302 (Claude Code)"; exit ;;
    auth) echo '{"loggedIn": true}'; exit ;;
esac
say() {
    id=0199a213-81c0-7800-8aa1-bbab2a035a53
    echo '{"type":"system","subtype":"init","session_id":"'$id'","mcp_servers":[{"name":"team_code","status":"connected"},{"name":"local_graph","status":"connected"}]}'
    printf '{"type":"assistant","session_id":"%s","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$1"
    printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","usage":{}}\n' "$1"
}
"#;

fn bin() -> &'static Path {
    let (codex, claude) = (format!("{CODEX}{BODY}"), format!("{CLAUDE}{BODY}"));
    programs(&[("codex", &codex), ("claude", &claude)])
}

/// The computer that has the repository, as far as a turn elsewhere sees it.
struct Other {
    folder: PathBuf,
    /// Its real daemon answers the questions to the graph.
    daemon: Arc<Daemon>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    open: Open,
    begun: Vec<(BeginThere, String)>,
    /// The work, the repository and the tool of each call.
    calls: Vec<(String, String, String)>,
    ended: Vec<(String, bool)>,
    over: Option<String>,
    /// With a call of this tool the person there ends the work.
    ends_at: Option<&'static str>,
    /// Commands may run there. Each goes on until the work ends.
    runs: bool,
}

impl Other {
    fn seen<T>(&self, look: impl FnOnce(&mut Seen) -> T) -> T {
        look(&mut self.seen.lock().unwrap())
    }
}

impl Reach for Other {
    fn elsewhere(&self, repo: &RepoView) -> Option<Elsewhere> {
        repo.project_id.is_none().then(|| Elsewhere {
            member: "bat".into(),
            name: "Mac of Bat".into(),
            state: self.seen(|seen| seen.open),
        })
    }

    fn begin(&self, workspace: &str, ask: &BeginThere) -> Result<WorkThere, NoThere> {
        let id = self.seen(|seen| {
            seen.begun.push((ask.clone(), workspace.to_string()));
            format!("secret-{}", seen.begun.len())
        });
        let places = ask.repos.iter().map(|rid| PlaceThere {
            rid: rid.clone(),
            write: ask.write,
            at: match ask.write {
                true => "#add-tax".into(),
                false => "main at 1a2b3c4".into(),
            },
            ..PlaceThere::default()
        });
        Ok(WorkThere {
            id,
            member: "bat".into(),
            name: "Mac of Bat".into(),
            places: places.collect(),
            cut: false,
            runs: ask.write && self.seen(|seen| seen.runs),
        })
    }

    fn call(&self, work: &str, rid: &str, tool: &str, args: &Value) -> Result<String, String> {
        self.seen(|seen| {
            seen.calls.push((work.into(), rid.into(), tool.into()));
            if seen.ends_at == Some(tool) {
                seen.over = Some("Bat stopped it on that computer.".into());
            }
        });
        assert!(args.get("repo").is_none(), "the name is not a part of the call: {args}");
        if let Some(tool) = tool.strip_prefix("graph:") {
            return argus_team::Host::graph_tool(&*self.daemon, &self.folder, tool, args);
        }
        if tool == "run_command" {
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(30)
                && !self.seen(|seen| seen.ended.iter().any(|(ended, _)| ended == work))
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            return Err("The command was stopped.".into());
        }
        let path = self.folder.join(args["path"].as_str().unwrap());
        match tool {
            "read_file" => std::fs::read_to_string(path).map_err(|_| "There is no such file.".to_string()),
            "write_file" => {
                std::fs::write(path, args["text"].as_str().unwrap()).unwrap();
                Ok("Written.".into())
            }
            _ => panic!("{tool}"),
        }
    }

    fn end(&self, work: &str, _message: &str, well: bool) -> Vec<Sent> {
        let rid = self.seen(|seen| {
            seen.ended.push((work.into(), well));
            seen.begun.last().unwrap().0.repos[0].clone()
        });
        let changed = self.folder.join("tax.rs").exists();
        vec![Sent {
            rid,
            commit: (well && changed).then(|| "1a2b3c4d".repeat(5)),
            files: u32::from(changed),
            ..Sent::default()
        }]
    }

    fn over(&self, _work: &str) -> Option<String> {
        self.seen(|seen| seen.over.clone())
    }

    fn tools(&self, write: bool, _repos: &[String]) -> Vec<Value> {
        let tool = |name: &str, reads: bool| {
            json!({ "name": name, "description": name, "inputSchema": { "type": "object" },
                    "annotations": { "readOnlyHint": reads } })
        };
        let mut tools = vec![tool("read_file", true)];
        tools.extend(write.then(|| tool("write_file", false)));
        tools
    }
}

/// Bat has the repository, Saraa has another one that is not in the workspace. Gives both, the
/// path of the calls about it, and what stands for Bat's computer.
fn bat_has_the_code() -> (Computer, Computer, String, Arc<Other>) {
    let (bat, saraa) = (Computer::new(None), Computer::folders(None));
    git(&saraa.repo, &["commit", "-q", "--amend", "-m", "Something else"]);
    let saraa = saraa.serve();
    let id = joined_without_code(&bat, &saraa);
    let folder = bat.root.join("work/of-agents");
    let to = folder.to_str().unwrap();
    git(&bat.repo, &["worktree", "add", "-q", "--detach", to]);
    let other = Arc::new(Other {
        folder,
        daemon: bat.daemon.clone(),
        seen: Mutex::default(),
    });
    saraa.daemon.reach_by(other.clone());
    (bat, saraa, format!("team/workspaces/{id}"), other)
}

fn say(computer: &Computer, space: &str, text: &str) {
    computer.post(&format!("{space}/channel"), json!({ "text": text }));
}

fn level(computer: &Computer, space: &str, body: Value) {
    computer.post(&format!("{space}/agent"), body);
}

/// The posts of agents that a computer shows.
fn of_agents(computer: &Computer, space: &str) -> Vec<Value> {
    let read = computer.get(&format!("{space}/channel"));
    let posts = read["posts"].as_array().unwrap().clone().into_iter();
    posts.filter(|post| post["author"]["kind"] == "agent").collect()
}

fn turns(computer: &Computer, space: &str) -> Vec<Value> {
    computer.get(&format!("{space}/agent/turns"))["turns"]
        .as_array()
        .unwrap()
        .clone()
}

/// The folders of the calls of `computer`'s program that have this file, the newest last.
fn calls_with(computer: &Computer, file: &str) -> Vec<PathBuf> {
    let calls = std::fs::read_dir(bin().join("calls")).into_iter().flatten();
    let calls = calls.map(|entry| entry.unwrap().path()).filter(|call| {
        let cwd = std::fs::read_to_string(call.join("cwd")).unwrap_or_default();
        call.join(file).exists() && Path::new(cwd.trim_end()).starts_with(&computer.root)
    });
    let mut calls: Vec<PathBuf> = calls.collect();
    calls.sort_by_key(|call| call.join(file).metadata().unwrap().modified().unwrap());
    calls
}

fn text(call: &Path, file: &str) -> String {
    std::fs::read_to_string(call.join(file)).unwrap()
}

/// What a tool answered in a call: its text, and whether it is an error.
fn told(call: &Path, file: &str) -> (String, bool) {
    let answer: Value = serde_json::from_str(&text(call, file)).unwrap_or_else(|e| panic!("{file}: {e}"));
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str();
    (
        text.unwrap_or_else(|| panic!("{answer}")).to_string(),
        result["isError"] == true,
    )
}

fn tools_in(call: &Path, file: &str) -> Vec<String> {
    let answer: Value = serde_json::from_str(&text(call, file)).unwrap();
    let tools = answer["result"]["tools"].as_array().unwrap().iter();
    tools.map(|tool| tool["name"].as_str().unwrap().to_string()).collect()
}

/// What an address says to a message with these headers.
fn asked(computer: &Computer, url: &str, headers: &[(&str, &str)], body: &str) -> u16 {
    let mut request = computer.agent.post(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    read(request.send(body).unwrap()).0
}

const JSON: (&str, &str) = ("Content-Type", "application/json");
const LIST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

/// A question goes to the code at the other computer and its answer into the chat.
fn a_question(provider: &str) {
    let (bat, saraa, space, other) = bat_has_the_code();
    let fact = json!({ "text": "total in cart.rs is owned by Tomo", "key": "cart.total", "kind": "decision" });
    assert!(bat.tool(&bat.repo, "retain_memory", fact).contains("stored"));
    level(
        &saraa,
        &space,
        json!({ "level": "answers", "use": { "provider": provider } }),
    );

    // As long as Bat did not open it nothing starts, and Saraa reads why.
    say(&bat, &space, "@saraa-agent What is in the cart?");
    let agent = until("the agent says why it waits", || {
        let agent = saraa.get(&space)["agent"].clone();
        (agent["waiting"][0]["code"] == "core_closed").then_some(agent)
    });
    assert!(calls_with(&saraa, "cwd").is_empty(), "{agent}");

    other.seen(|seen| seen.open = Open::Yes);
    let answer = until("the answer arrives", || of_agents(&bat, &space).pop());
    assert_eq!(answer["text"], "It says: fn total", "{answer}");

    let call = calls_with(&saraa, "done").pop().unwrap();
    let prompt = text(&call, "prompt");
    let (own, _) = prompt.split_once("<team-").expect("a block");
    assert!(
        own.contains("`team_code`") && !own.contains("What is in the cart?"),
        "{own}"
    );
    assert!(
        !prompt.contains("secret-1"),
        "the id of the work is not for the program"
    );
    assert_eq!(text(&call, "ls"), "", "its own folder is empty");
    let args = text(&call, "args");
    assert!(
        !args.contains("/mcp?repo=") && !args.contains("work/cart-demo"),
        "{args}"
    );

    // Both servers, the tools of a turn that only reads, and no memory.
    assert!(text(&call, "hello").contains("The files of cart-demo, on another member's computer"));
    assert_eq!(tools_in(&call, "code_tools"), ["read_file"]);
    let graph = tools_in(&call, "graph_tools");
    assert!(
        graph.len() == 8 && !graph.iter().any(|tool| tool.contains("memory")),
        "{graph:?}"
    );
    assert_eq!(told(&call, "read"), ("fn total() {}\n".into(), false));
    // What cannot be done is an answer with a reason.
    assert_eq!(told(&call, "missing"), ("There is no such file.".into(), true));
    for (file, said) in [
        (
            "other",
            "There is no such repository here. The repositories of this turn are cart-demo.",
        ),
        ("write", "There is no such tool in this turn. There are read_file."),
        ("memory", "The memory of this computer is closed here."),
    ] {
        assert_eq!(told(&call, file), (said.to_string(), true));
    }
    let (outside, refused) = told(&call, "outside");
    assert!(
        refused && outside.starts_with("Only this repository can be asked."),
        "{outside}"
    );
    let (outline, failed) = told(&call, "outline");
    assert!(
        !failed && outline.contains("total") && !outline.contains("Tomo"),
        "{outline}"
    );
    assert!(!outline.contains(bat.root.to_str().unwrap()), "{outline}");

    let turn = until("the turn is over", || {
        turns(&saraa, &space).pop().filter(|turn| turn["state"] != "working")
    });
    assert_eq!(
        (&turn["state"], &turn["there"]["name"]),
        (&json!("answered"), &json!("Mac of Bat")),
        "{turn}"
    );
    let (begun, calls, ended) = other.seen(|seen| (seen.begun.clone(), seen.calls.clone(), seen.ended.clone()));
    assert_eq!((begun[0].0.write, begun[0].0.lane.as_ref()), (false, None));
    assert!(calls
        .iter()
        .all(|(work, rid, _)| work == "secret-1" && *rid == begun[0].0.repos[0]));
    let tools: Vec<&str> = calls.iter().map(|(_, _, tool)| tool.as_str()).collect();
    assert_eq!(
        tools,
        [
            // What the graph there knows of the question, before the program starts.
            "graph:search_code_context",
            "read_file",
            "read_file",
            "graph:get_file_outline",
            "graph:get_file_outline"
        ]
    );
    assert_eq!(ended.len(), 1);
    // The addresses went with the run.
    assert_eq!(asked(&saraa, &text(&call, "code"), &[JSON], LIST), 404);
}

#[test]
fn codex_answers_from_code_that_is_at_another_computer() {
    a_question("codex");
}

#[test]
fn claude_answers_from_code_that_is_at_another_computer() {
    a_question("claude");
}

#[test]
fn work_at_another_computer_is_told_in_the_chat() {
    let (bat, saraa, space, other) = bat_has_the_code();
    other.seen(|seen| seen.open = Open::Yes);
    level(&saraa, &space, json!({ "level": "changes" }));
    say(&bat, &space, "@saraa-agent Please add the tax.");
    let done = until("the work is told", || {
        let posts = of_agents(&bat, &space).into_iter();
        posts
            .into_iter()
            .find(|post| post["refs"]["work"][0]["head"].is_string())
    });
    assert!(done["text"].as_str().unwrap().starts_with("Count the tax\n"), "{done}");
    assert_eq!(done["refs"]["work"][0]["files"], 1, "{done}");
    assert_eq!(
        std::fs::read_to_string(other.folder.join("tax.rs")).unwrap(),
        "fn tax() {}\n"
    );
    let (begun, ended) = other.seen(|seen| (seen.begun.clone(), seen.ended.clone()));
    assert_eq!(begun.len(), 2, "the question and the work");
    assert!(begun[1].0.write && begun[1].0.lane.is_some(), "{begun:?}");
    assert_eq!(ended.last().unwrap(), &("secret-2".to_string(), true));
    // On her computer nothing was made for it.
    assert_eq!(git(&saraa.repo, &["status", "--porcelain", "--branch"]), "## main");
    assert!(!saraa.data.join("worktrees").exists());
    // The work goes on in the conversation of the question, with addresses of its own.
    let calls = calls_with(&saraa, "done");
    let (first, second) = (&calls[calls.len() - 2], &calls[calls.len() - 1]);
    assert!(
        text(second, "args").contains("thread-of-the-turn"),
        "{}",
        text(second, "args")
    );
    assert_ne!(text(first, "code"), text(second, "code"));
    assert!(
        text(second, "args").contains(&text(second, "code")) && !text(second, "args").contains(&text(first, "code"))
    );
}

#[test]
fn the_addresses_are_of_one_run_and_not_for_a_browser() {
    let (bat, saraa, space, other) = bat_has_the_code();
    other.seen(|seen| seen.open = Open::Yes);
    level(&saraa, &space, json!({ "level": "answers" }));
    say(&bat, &space, "@saraa-agent Look at the cart. Take your time.");
    let call = until("the program runs", || calls_with(&saraa, "begun").pop());
    let code = text(&call, "code");
    let graph = code.replace("/code", "/graph");
    let key = code.rsplit('/').nth(1).unwrap().to_string();
    assert!(
        key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{code}"
    );

    assert_eq!(asked(&saraa, &code, &[JSON], LIST), 200);
    assert_eq!(asked(&saraa, &graph, &[JSON], LIST), 200);
    for headers in [
        &[JSON, ("Origin", "https://example.com")][..],
        &[JSON, ("Sec-Fetch-Site", "cross-site")],
        &[JSON, ("Host", "argus.example.com")],
        &[("Content-Type", "text/plain")],
    ] {
        assert_eq!(asked(&saraa, &code, headers, LIST), 403, "{headers:?}");
    }
    let wrong = [
        code.replace(&key, &"0".repeat(32)),
        code.replace(&key, ""),
        code.replace("/code", "/files"),
        code.replace("/code", ""),
    ];
    for url in &wrong {
        assert_eq!(asked(&saraa, url, &[JSON], LIST), 404, "{url}");
    }
    assert_eq!(saraa.agent.get(&code).call().unwrap().status(), 405);
    assert_eq!(asked(&saraa, &code, &[JSON], "{"), 400);

    // Bat ends it over there: the program ends, the addresses are gone, and Saraa reads why.
    other.seen(|seen| seen.over = Some("Bat ended the work on that computer.".into()));
    let turn = until("the turn is over", || {
        turns(&saraa, &space)
            .into_iter()
            .find(|turn| turn["state"] == "stopped")
    });
    assert!(
        turn["why"]
            .as_str()
            .unwrap()
            .contains("Bat ended the work on that computer."),
        "{turn}"
    );
    assert_eq!(asked(&saraa, &code, &[JSON], LIST), 404);
    let pid = text(&call, "pid");
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "the program ended");
    assert_eq!(other.seen(|seen| seen.ended.clone()), [("secret-1".to_string(), false)]);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(of_agents(&bat, &space), [] as [Value; 0]);
}

#[test]
fn a_change_of_a_turn_that_was_stopped_is_not_sent() {
    let (bat, saraa, space, other) = bat_has_the_code();
    other.seen(|seen| seen.open = Open::Yes);
    level(&saraa, &space, json!({ "level": "changes" }));
    say(&bat, &space, "@saraa-agent Please add the tax. Take your time.");
    until("the program changed something", || calls_with(&saraa, "begun").pop());
    saraa.post(&format!("{space}/agent/stop"), json!({}));
    let turn = until("the turn is over", || {
        turns(&saraa, &space)
            .into_iter()
            .find(|turn| turn["state"] == "stopped")
    });
    assert_eq!(turn["why"], "You stopped it.", "{turn}");
    assert_eq!(
        other.seen(|seen| seen.ended.last().cloned()),
        Some(("secret-2".to_string(), false))
    );
    let sent = of_agents(&bat, &space);
    assert!(sent.iter().all(|post| post["refs"]["work"][0].is_null()), "{sent:?}");
}

/// It runs at the other computer until that one hears that the turn is over.
#[test]
fn a_stop_does_not_wait_for_a_command_at_the_other_computer() {
    let (bat, saraa, space, other) = bat_has_the_code();
    other.seen(|seen| (seen.open, seen.runs) = (Open::Yes, true));
    level(&saraa, &space, json!({ "level": "changes" }));
    say(&bat, &space, "@saraa-agent Please add the tax. Run the tests.");
    let call = until("the command runs", || {
        other.seen(|seen| seen.calls.iter().find(|call| call.2 == "run_command").cloned())
    });
    let asked = Instant::now();
    saraa.post(&format!("{space}/agent/stop"), json!({}));
    until("the other computer knows it", || {
        other.seen(|seen| seen.ended.iter().find(|(work, _)| *work == call.0).cloned())
    });
    assert!(asked.elapsed() < Duration::from_secs(15), "{:?}", asked.elapsed());
}

/// The program has its answer before its turn is stopped: nobody reads it all the same.
#[test]
fn an_answer_from_work_that_was_ended_there_is_not_told() {
    let (bat, saraa, space, other) = bat_has_the_code();
    other.seen(|seen| (seen.open, seen.ends_at) = (Open::Yes, Some("graph:get_file_outline")));
    level(&saraa, &space, json!({ "level": "answers" }));
    say(&bat, &space, "@saraa-agent What is in the cart?");
    let turn = until("the turn is over", || {
        turns(&saraa, &space)
            .into_iter()
            .find(|turn| turn["state"] != "working")
    });
    assert_eq!(
        (&turn["state"], &turn["why"]),
        (&json!("stopped"), &json!("Bat stopped it on that computer.")),
        "{turn}"
    );
    let told = of_agents(&bat, &space);
    let told = told.iter().filter_map(|post| post["text"].as_str());
    assert!(
        told.clone().all(|text| !text.contains("It says")),
        "{:?}",
        told.collect::<Vec<_>>()
    );
}

/// The graph tools as the daemon that has the code answers them to another member's agent.
#[test]
fn a_question_of_a_guest_stays_in_the_folder_it_was_given() {
    let bat = Computer::new(None);
    let ask = |folder: &Path, tool: &str, args: Value| argus_team::Host::graph_tool(&*bat.daemon, folder, tool, &args);
    // Another project of Bat, and a second folder of the shared one with work nobody shared.
    let private = bat.root.join("work/private");
    std::fs::create_dir_all(&private).unwrap();
    git(&private, &["init", "-q", "-b", "main"]);
    std::fs::write(private.join("plan.rs"), "fn buy_the_shop() {}\n").unwrap();
    git(&private, &["add", "."]);
    git(&private, &["commit", "-q", "-m", "Plan"]);
    std::fs::write(bat.repo.join("draft.rs"), "fn not_shared_yet() {}\n").unwrap();
    for (folder, file) in [(&private, "plan.rs"), (&bat.repo, "draft.rs")] {
        bat.daemon.add_repo(folder).unwrap();
        until("the user's own graph is ready", || {
            let outline = bat.tool(folder, "get_file_outline", json!({ "file": file }));
            outline.contains("fn ").then_some(())
        });
    }
    let guest = bat.root.join("work/of-agents");
    git(
        &bat.repo,
        &["worktree", "add", "-q", "--detach", guest.to_str().unwrap()],
    );

    let found = until("its own graph is ready", || {
        ask(&guest, "search_symbols", json!({ "query": "total" })).ok()
    });
    assert!(found.contains("total") && found.contains("cart.rs"), "{found}");
    // Nothing of the others, however it is asked.
    for name in ["not_shared_yet", "buy_the_shop"] {
        for (tool, key) in [
            ("search_symbols", "query"),
            ("search_code_context", "question"),
            ("find_dependencies", "target"),
            ("trace_execution_flow", "symbol"),
            ("get_relevant_source", "symbols"),
        ] {
            let answer = ask(&guest, tool, json!({ key: name }));
            let text = answer.unwrap_or_else(|why| why);
            assert!(!text.contains("fn ") && !text.contains(".rs"), "{tool}: {text}");
        }
    }
    let refused = "Only this repository can be asked.";
    for place in [
        bat.repo.join("draft.rs"),
        private.join("plan.rs"),
        guest.join("../private/plan.rs"),
        guest.join("../cart-demo/draft.rs"),
        "../cart-demo/draft.rs".into(),
        "/etc/hosts".into(),
    ] {
        for args in [
            json!({ "file": place }),
            json!({ "arguments": { "file": place } }),
            json!({ "arguments": json!({ "file": place }).to_string() }),
        ] {
            let why = ask(&guest, "get_file_outline", args.clone()).unwrap_err();
            assert!(why.starts_with(refused), "{args}: {why}");
        }
        let why = ask(&guest, "get_relevant_source", json!({ "symbols": ["total", place] })).unwrap_err();
        assert!(why.starts_with(refused), "{why}");
    }
    let own = ask(&guest, "get_file_outline", json!({ "file": guest.join("cart.rs") })).unwrap();
    assert!(
        own.contains("total") && !own.contains(bat.root.to_str().unwrap()),
        "{own}"
    );
    for tool in ["recall_memory", "retain_memory", "local_graph.retain_memory"] {
        assert!(ask(&guest, tool, json!({ "query": "total", "text": "x" })).is_err());
    }
    // A folder that is no repository of its own is not answered from the one around it.
    let inner = guest.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    assert_eq!(
        ask(&inner, "search_symbols", json!({ "query": "total" })).unwrap_err(),
        "This repository has no graph. Use search_text and read_file."
    );
}
