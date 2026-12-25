//! One conversation per issue, whichever provider answers: Codex, Claude Code
//! and an API, each with a stand-in.

#![cfg(unix)]

mod common;

use anyhow::bail;
use argus_board::{Board, Host};
use argus_core::AppRecord;
use argus_providers::{Answer, Heard, NoAnswer, Tokens};
use common::{default_sigint, until, Bench, ANSWER, CLAUDE_ANSWER, HANG, KEY};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TALK: &str = r##"
cat <<'END'
{"type":"thread.started","thread_id":"thread-1"}
{"type":"turn.started"}
{"type":"item.completed","item":{"id":"i0","type":"reasoning","text":"**Looking**"}}
{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"/bin/zsh -lc 'cargo test'","aggregated_output":"","exit_code":null,"status":"in_progress"}}
{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"/bin/zsh -lc 'cargo test'","aggregated_output":"1 failed\n","exit_code":101,"status":"failed"}}
{"type":"item.started","item":{"id":"i2","type":"mcp_tool_call","server":"local_graph","tool":"search_symbols","arguments":{"query":"due"},"status":"in_progress"}}
{"type":"item.completed","item":{"id":"i3","type":"agent_message","text":"One test fails."}}
{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":9,"reasoning_output_tokens":3}}
END
"##;

/// Claude Code without a sign-in, as it was recorded.
const SIGNED_OUT: &str = r#"
echo '{"type":"system","subtype":"init","session_id":"session-9"}'
echo '{"type":"assistant","session_id":"session-9","error":"authentication_failed","message":{"model":"<synthetic>","content":[{"type":"text","text":"Failed to authenticate: OAuth session expired and could not be refreshed"}]}}'
echo '{"type":"result","subtype":"success","is_error":true,"result":"Failed to authenticate: OAuth session expired and could not be refreshed","session_id":"session-9","usage":{"input_tokens":0,"output_tokens":0}}'
exit 1
"#;

fn run_row(b: &Bench, id: &str) -> Value {
    let items = b.items(id);
    items.into_iter().rfind(|i| i["kind"] == "run").unwrap()
}

#[test]
fn a_run_becomes_rows_of_the_conversation() {
    let b = Bench::new();
    let id = b.issue("Fix");
    b.behave(TALK);
    assert_eq!(b.talk(&id), [""; 0]);
    b.discuss(&id, " Why? ");
    assert_eq!(
        b.talk(&id),
        [
            "user: Why?",
            "run: discuss",
            "reasoning: **Looking**",
            "tool: shell cargo test",
            "tool: search_symbols due",
            "assistant: One test fails."
        ]
    );
    let items = b.items(&id);
    let keys: Vec<&String> = items[3].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["seq", "at", "kind", "text", "tool", "args", "output", "ms", "tokens", "ok", "running"]
    );
    assert_eq!(
        (&items[3]["output"], &items[3]["ok"], &items[3]["running"]),
        (&json!("1 failed\nExit code 101"), &json!(false), &json!(false))
    );
    // The run ended before the call did.
    assert_eq!((&items[4]["ok"], &items[4]["running"]), (&json!(false), &json!(false)));
    let run = &items[1];
    assert_eq!(
        (&run["use"]["provider"], &run["provider"], &run["why"]),
        (&json!("codex"), &json!("Codex"), &json!("The default"))
    );
    assert_eq!(
        run["tokens"],
        json!({ "input": 100, "cached": 60, "output": 9, "reasoning": 3 })
    );
    assert_eq!((&run["ok"], &run["running"]), (&json!(true), &json!(false)));
    assert!(run["at"].as_i64().unwrap() > 1_000_000_000_000 && run["ms"].as_i64().is_some());

    // Codex counts the whole thread: the next run shows its own part.
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":150"#));
    b.run(&id, json!({ "mode": "plan" }));
    b.ended(&id);
    assert_eq!(run_row(&b, &id)["tokens"]["input"], 50);
    let after = |n: &str| b.get(&format!("board/issues/{id}/items?after={n}"));
    let new = after("6");
    assert_eq!(new["issue"]["id"], json!(id));
    let seqs: Vec<i64> = new["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["seq"].as_i64().unwrap())
        .collect();
    // The first run, the call it left open and its answer ended after that row was made.
    assert_eq!(seqs, [2, 5, 6, 7, 8, 9, 10, 11, 12]);
    assert_eq!(new["items"][3]["text"], "Make a plan", "a button has words of its own");
    let path = format!("board/issues/{id}/items?after=x");
    assert!(b.refused("GET", &path, Value::Null).contains("must be a number"));

    // Deleting the issue deletes them.
    b.delete(&format!("board/issues/{id}"));
    let store = b.host.store();
    assert!(store.list_records("issue_item", &id, i64::MIN).unwrap().is_empty());
}

#[test]
fn every_turn_of_a_run_is_counted() {
    let b = Bench::new();
    let id = b.issue("Fix");
    // Codex 0.180 goes on by itself where the model set a goal: the first turn has all that the
    // thread used, the next one only its own part.
    let next = "echo '{\"type\":\"turn.started\"}'\n\
                echo '{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":30,\"output_tokens\":2}}'\n";
    b.behave(&[TALK, next].concat());
    b.discuss(&id, "Why?");
    let both = json!({ "input": 130, "cached": 60, "output": 11, "reasoning": 3 });
    assert_eq!(run_row(&b, &id)["tokens"], both);
    // The run after it begins where both ended.
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":150"#));
    b.discuss(&id, "And now?");
    assert_eq!(run_row(&b, &id)["tokens"]["input"], 20);
}

#[test]
fn a_step_that_ends_is_sent_again() {
    default_sigint();
    let b = Bench::new();
    let id = b.issue("Fix");
    b.behave(
        r#"
echo '{"type":"turn.started"}'
echo '{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"make"}}'
while [ ! -e "$here/go" ]; do sleep 0.02; done
echo '{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"make","aggregated_output":"ok","exit_code":0,"status":"completed"}}'
echo '{"type":"item.started","item":{"id":"i2","type":"command_execution","command":"sleep"}}'
exec sleep 60
"#,
    );
    b.run(&id, json!({ "mode": "discuss", "message": "x" }));
    let rows = |after: i64, n: usize| {
        until("the rows are there", || {
            let answer = b.get(&format!("board/issues/{id}/items?after={after}"));
            let items = answer["items"].as_array().unwrap().clone();
            (items.len() == n).then_some(items)
        })
    };
    let first = rows(0, 3);
    assert_eq!(
        (&first[1]["running"], &first[2]["running"]),
        (&json!(true), &json!(true))
    );
    let stored = |seq: i64| {
        let records = b.host.store().list_records("issue_item", &id, i64::MIN).unwrap();
        records.iter().any(|r| r.seq == seq)
    };
    assert!(stored(1) && !stored(3), "a step is stored when it is done");
    std::fs::write(b.host.dir.join("bin/go"), "").unwrap();
    let next = rows(3, 2);
    assert_eq!((&next[0]["seq"], &next[0]["output"]), (&json!(3), &json!("ok")));
    assert!(stored(3));

    // The daemon goes away without a word, and another one reads what is stored.
    let other = Board::new();
    let host: Arc<dyn Host> = b.host.clone();
    let call = |path: &str| {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let call = argus_board::Call {
            method: "GET",
            path,
            query,
            body: &Value::Null,
            local: true,
        };
        other.handle(&host, &call).unwrap()["items"].as_array().unwrap().clone()
    };
    let items = call(&format!("board/issues/{id}/items"));
    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|i| i["running"] == false), "{items:?}");
    assert_eq!((&items[1]["kind"], &items[1]["ok"]), (&json!("run"), &json!(false)));
    // Who has seen more than was stored hears how the run ended.
    let again = call(&format!("board/issues/{id}/items?after=4"));
    assert_eq!((again.len(), &again[0]["seq"]), (2, &json!(2)));

    b.post(&format!("board/issues/{id}/stop"), json!({}));
    b.ended(&id);
    let run = run_row(&b, &id);
    assert_eq!((&run["ok"], &run["running"]), (&json!(false), &json!(false)));
    assert!(b.items(&id).iter().all(|i| i["running"] == false));
}

#[test]
fn claude_runs_with_only_what_it_may_do() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let chosen = b.choose(&id, "claude", "claude-opus-5-5");
    let pick = json!({ "provider": "claude", "model": "claude-opus-5-5", "effort": "high" });
    assert_eq!(chosen["use"], pick);
    assert_eq!(chosen["routes"]["plan"]["why"], "Chosen for this issue");
    let done = b.discuss(&id, "Why?");
    assert_eq!(done["run"]["use"], pick);
    assert_eq!(
        (&done["run"]["state"], &done["run"]["last"], &done["session_id"]),
        (&json!("idle"), &json!("Claude agrees."), &Value::Null),
        "{done}"
    );
    let call = b.called(1);
    assert_eq!((call.name.as_str(), &call.cwd), ("claude", &b.repo()));
    let args = call.args.join(" ");
    assert!(
        args.starts_with(
            "-p --output-format stream-json --verbose --model claude-opus-5-5 --effort high --mcp-config {"
        ),
        "{args}"
    );
    assert!(args.contains(&format!("http://127.0.0.1:1/mcp?repo={}", b.repo().display())));
    let rest = format!(
        "--allowedTools mcp__local_graph --setting-sources user --add-dir {} --tools Read,Grep,Glob \
         --permission-mode dontAsk --settings {{\"disableAllHooks\":true}} --strict-mcp-config",
        b.repo().display()
    );
    assert!(args.ends_with(&rest), "{args}");
    assert!(call.stdin.starts_with("Issue #1: Fix\n") && call.stdin.contains("Why?"));
    assert_eq!(b.talk(&id), ["user: Why?", "run: discuss", "assistant: Claude agrees."]);
    let tokens = json!({ "input": 42, "cached": 30, "output": 4, "reasoning": 0 });
    assert_eq!(run_row(&b, &id)["tokens"], tokens);

    b.run(&id, json!({ "mode": "work" }));
    let done = b.ended(&id);
    let call = b.called(2);
    assert_eq!(json!(call.cwd), done["worktree"]);
    let args = call.args.join(" ");
    assert!(args.contains("--resume session-1") && args.contains("--permission-mode acceptEdits"));
    let folder = format!("--setting-sources user --add-dir {}", call.cwd.display());
    assert!(args.contains(&folder), "{args}");
    let settings = call.args.iter().position(|a| a == "--settings").unwrap();
    let settings: Value = serde_json::from_str(&call.args[settings + 1]).unwrap();
    assert_eq!(settings["disableAllHooks"], true);
    assert_eq!(settings["sandbox"]["allowUnsandboxedCommands"], false);
    assert_eq!(
        settings["sandbox"]["filesystem"]["denyWrite"],
        json!([b.repo().join(".git")])
    );
    assert_eq!(run_row(&b, &id)["tokens"], tokens, "Claude counts each run alone");

    let refused = b.refused(
        "POST",
        &format!("board/issues/{id}"),
        json!({ "use": { "provider": "x" } }),
    );
    assert!(refused.contains("a choice names a provider"), "{refused}");
    let back = b.post(&format!("board/issues/{id}"), json!({ "use": null }));
    assert_eq!(
        (&back["use"], &back["routes"]["work"]["provider"]),
        (&Value::Null, &json!("Codex"))
    );
}

#[test]
fn another_provider_is_told_what_was_said_meanwhile() {
    let b = Bench::new();
    let id = b.issue("Fix");
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nKnown.\n</argus_context>".into());
    b.post(&format!("board/issues/{id}"), json!({ "body": "It forgets." }));
    b.behave(TALK);
    b.discuss(&id, "Why?");
    b.choose(&id, "claude", "");
    b.discuss(&id, "Sure?");
    let first = b.called(2).stdin;
    assert!(
        first.starts_with("Issue #1: Fix\n\n<argus_context>\nKnown.\n</argus_context>\n\n"),
        "{first}"
    );
    assert!(first.contains(
        "<conversation>\nDeveloper:\nWhy?\n\nCodex (Codex's own setting):\nOne test fails.\n</conversation>"
    ));
    assert!(!first.contains("1 failed"), "not the output of tools");
    assert!(first.ends_with("Message from the developer:\n\nSure?\n"));
    assert_eq!(
        *b.host.briefs_asked.lock().unwrap(),
        [
            ("Fix\n\nIt forgets.".to_string(), b.repo()),
            ("Fix\n\nIt forgets.".to_string(), b.repo())
        ]
    );

    // Its own words it has; then Codex hears what it missed, once.
    b.discuss(&id, "And?");
    assert_eq!(b.called(3).stdin, "Message from the developer:\n\nAnd?\n");
    b.post(&format!("board/issues/{id}"), json!({ "use": null }));
    b.behave(ANSWER);
    b.discuss(&id, "Agreed?");
    let call = b.called(4);
    assert!(call.args.contains(&"resume".to_string()));
    assert!(argus_board::is_board_prompt(&call.stdin));
    assert!(!call.stdin.contains("Known.") && !call.stdin.contains("One test fails."));
    for said in [
        "Developer:\nSure?",
        "Claude (Claude's own setting · high):\nClaude agrees.",
        "Developer:\nAnd?",
    ] {
        assert!(call.stdin.contains(said), "{said} is missing in {}", call.stdin);
    }
    b.discuss(&id, "Good.");
    assert_eq!(b.called(5).stdin, "Message from the developer:\n\nGood.\n");
}

#[test]
fn a_missing_sign_in_says_what_to_do() {
    let b = Bench::new();
    let id = b.issue("Fix");
    b.choose(&id, "claude", "");
    b.claude_does(SIGNED_OUT);
    let failed = b.discuss(&id, "Why?");
    let says = "Claude is not signed in. Run `claude auth login` in Terminal, then try again.";
    assert_eq!(
        (&failed["run"]["state"], &failed["run"]["error"]),
        (&json!("failed"), &json!(says))
    );
    let error = format!("error: {says}");
    assert_eq!(b.talk(&id), ["user: Why?", "run: discuss", error.as_str()]);
    assert_eq!(run_row(&b, &id)["ok"], false);
    // Nothing reached a model: the next run begins anew, without the question nobody answered.
    b.claude_does(CLAUDE_ANSWER);
    b.discuss(&id, "Why then?");
    let call = b.called(2);
    assert!(!call.args.contains(&"--resume".to_string()));
    assert!(call.stdin.starts_with("Issue #1: Fix") && !call.stdin.contains("Why?"));

    // A session the user deleted.
    b.claude_does("echo 'No conversation found with session ID: session-1' >&2\nexit 1\n");
    let error = b.discuss(&id, "x")["run"]["error"].clone();
    assert_eq!(
        error,
        "the Claude thread of this issue is gone, run again to start a new one"
    );
    b.claude_does(CLAUDE_ANSWER);
    b.discuss(&id, "Again");
    let call = b.called(4);
    assert!(!call.args.contains(&"--resume".to_string()));
    assert!(
        call.stdin
            .contains("Claude (Claude's own setting · high):\nClaude agrees."),
        "what it knew"
    );
}

#[test]
fn a_key_reaches_only_the_process_it_is_for() {
    let b = Bench::new();
    let set = |path: &str, body: Value| {
        let call = argus_board::Call {
            method: "POST",
            path,
            query: "",
            body: &body,
            local: true,
        };
        b.host.providers().handle(&call).unwrap();
    };
    set("providers/claude", json!({ "use_key": true }));
    let id = b.issue("Fix");
    b.choose(&id, "claude", "");
    b.claude_does(
        r#"
printf '%s' "$ANTHROPIC_API_KEY" > "$call/key"
echo '{"type":"assistant","session_id":"s","message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"env"}}]}}'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"ANTHROPIC_API_KEY='"$ANTHROPIC_API_KEY"'"}]}}'
echo "Invalid API key $ANTHROPIC_API_KEY" >&2
exit 1
"#,
    );
    let failed = b.discuss(&id, "x");
    let key = std::fs::read_to_string(b.host.dir.join("bin/calls/1/key")).unwrap();
    assert_eq!(key, KEY);
    assert_eq!(
        failed["run"]["error"],
        "Claude could not use the API key. Check it in Settings > AI providers, then try again."
    );
    assert_eq!(b.items(&id)[2]["output"], "ANTHROPIC_API_KEY=***");
    let records = b.host.store().list_records("issue_item", &id, i64::MIN).unwrap();
    assert!(records.iter().all(|r| !r.data.contains(KEY)));
}

#[test]
fn an_api_gets_the_whole_talk_each_time() {
    let b = Bench::new();
    let id = b.issue("Fix");
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nKnown.\n</argus_context>".into());
    b.discuss(&id, "Why?");
    b.choose(&id, "openai", "gpt-6");
    let answers = AtomicUsize::new(0);
    *b.host.api.lock().unwrap() = Arc::new(move |_, hear| {
        let text = |text: &str| Heard::Text {
            id: "m1".into(),
            text: text.into(),
        };
        let tool = |output: Option<&str>| Heard::Tool {
            id: "c1".into(),
            name: "search_symbols".into(),
            args: "due".into(),
            output: output.map(String::from),
            ms: output.map(|_| 7),
            ok: true,
        };
        hear(tool(None));
        hear(tool(Some("3 found")));
        hear(text("1. Do"));
        let answer = format!("1. Do it ({})", answers.fetch_add(1, Ordering::SeqCst));
        hear(text(&answer));
        Ok(Answer {
            text: answer,
            tokens: Tokens {
                input: 50,
                output: 5,
                ..Tokens::default()
            },
        })
    });
    let done = b.discuss(&id, "Sure?");
    assert_eq!(
        (&done["run"]["state"], &done["run"]["last"]),
        (&json!("idle"), &json!("1. Do it (0)"))
    );
    assert_eq!(
        b.talk(&id)[4..],
        [
            "user: Sure?",
            "run: discuss",
            "tool: search_symbols due",
            "assistant: 1. Do it (0)"
        ]
        .map(String::from)
    );
    assert_eq!(b.items(&id)[6]["ms"], 7);
    assert_eq!(run_row(&b, &id)["tokens"]["input"], 50);

    // Its brief stays as it was, whatever is known by now.
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nMore.\n</argus_context>".into());
    b.run(&id, json!({ "mode": "plan" }));
    let planned = b.ended(&id);
    assert_eq!(
        (&planned["plan"], &planned["status"]),
        (&json!("1. Do it (1)"), &json!("todo"))
    );
    let asked = b.host.asked.lock().unwrap().clone();
    assert_eq!((asked.len(), &asked[0].root), (2, &b.repo()));
    assert_eq!(
        (&asked[0].cache_key, &asked[0].instructions),
        (&asked[1].cache_key, &asked[1].instructions)
    );
    let start = asked[0].prompt.split("\n</conversation>").next().unwrap();
    assert!(
        start.contains("Known.") && start.contains("Developer:\nWhy?"),
        "{start}"
    );
    assert!(asked[1].prompt.starts_with(start), "{}", asked[1].prompt);
    assert!(asked[1].prompt.contains("OpenAI API (gpt-6 · high):\n1. Do it (0)"));
    assert!(asked.iter().all(|a| argus_board::is_board_prompt(&a.prompt)));

    let run = format!("board/issues/{id}/run");
    let error = b.refused("POST", &run, json!({ "mode": "work" }));
    assert!(error.contains("OpenAI API cannot change files"), "{error}");
    assert_eq!(b.read(&id)["run"], planned["run"], "the last run is shown again");

    *b.host.api.lock().unwrap() = Arc::new(|_, _| bail!("no credit left"));
    let failed = b.discuss(&id, "x");
    assert_eq!(failed["run"]["error"], "no credit left");
    assert_eq!(run_row(&b, &id)["tokens"], Value::Null, "it was never asked");
    *b.host.api.lock().unwrap() = Arc::new(|_, _| {
        let tokens = Tokens {
            input: 70,
            ..Tokens::default()
        };
        let why = "the token limit is reached".into();
        Err(NoAnswer { why, tokens }.into())
    });
    let failed = b.discuss(&id, "x");
    assert_eq!(failed["run"]["error"], "the token limit is reached");
    assert_eq!(run_row(&b, &id)["tokens"]["input"], 70, "what it used all the same");
    *b.host.api.lock().unwrap() = Arc::new(|_, _| panic!("broken"));
    let failed = b.discuss(&id, "x");
    assert_eq!(failed["run"]["state"], "failed");
}

#[test]
fn stop_reaches_every_provider() {
    default_sigint();
    let b = Bench::new();
    let (cli, api) = (b.issue("Claude"), b.issue("API"));
    b.choose(&cli, "claude", "");
    b.choose(&api, "anthropic", "opus-5");
    b.claude_does(&format!(
        "trap 'echo INT > \"$call/signal\"; exit 130' INT\n{}",
        HANG.replace("exec sleep 60", "while :; do sleep 0.05; done")
    ));
    *b.host.api.lock().unwrap() = Arc::new(|ask, _| {
        while !ask.cancel.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let tokens = Tokens {
            input: 70,
            ..Tokens::default()
        };
        let why = "stopped".into();
        Err(NoAnswer { why, tokens }.into())
    });
    for id in [&cli, &api] {
        b.run(id, json!({ "mode": "discuss", "message": "x" }));
    }
    b.called(1);
    std::thread::sleep(Duration::from_millis(100));
    for id in [&cli, &api] {
        let began = Instant::now();
        b.post(&format!("board/issues/{id}/stop"), json!({}));
        let stopped = b.ended(id);
        assert!(began.elapsed() < Duration::from_secs(3), "{:?}", began.elapsed());
        assert_eq!(
            (
                &stopped["run"]["state"],
                &stopped["run"]["error"],
                &stopped["run"]["last"]
            ),
            (&json!("idle"), &Value::Null, &json!("Stopped"))
        );
        assert_eq!(b.talk(id), ["user: x", "run: discuss"]);
        assert_eq!(run_row(&b, id)["ok"], false);
    }
    assert_eq!(run_row(&b, &api)["tokens"]["input"], 70);
    assert!(b.host.dir.join("bin/calls/1/signal").exists());

    // Closing the board ends a talk with an API too.
    b.run(&api, json!({ "mode": "discuss", "message": "y" }));
    b.board.close();
    assert_eq!(b.read(&api)["run"]["last"], "Stopped");
}

#[test]
fn a_finished_run_is_remembered_for_other_work() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    b.behave(&format!("echo x > 'new file.rs'\necho y >> a.rs\n{ANSWER}"));
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    let related = |skip: &str| argus_memory::related_episodes(b.host.store(), "p1", "", &["a.rs".into()], &[], skip, 4);
    let episode = related("").remove(0);
    assert_eq!(
        (episode.of.as_str(), episode.title.as_str(), episode.work.as_str()),
        (id.as_str(), "Fix the cache", "work")
    );
    assert_eq!(episode.files, ["a.rs", "new file.rs"]);
    assert_eq!(
        (episode.asked.as_str(), episode.answer.as_str(), episode.ok),
        ("Do the work", "All good.", true)
    );
    assert_eq!(episode.model, "Codex's own setting");
    assert!(related(&id).is_empty());
    // One that never reached a model is nothing to remember.
    let other = b.issue("Other");
    b.behave("echo 'Not logged in' >&2\nexit 1\n");
    b.discuss(&other, "x");
    let kept = || b.host.store().list_records("episode", "p1", i64::MIN).unwrap().len();
    assert_eq!(kept(), 1);
    // Neither is what the user deleted; the runs of other issues stay.
    b.behave(ANSWER);
    b.discuss(&other, "Why?");
    assert_eq!(kept(), 2);
    b.delete(&format!("board/issues/{id}"));
    assert!(related("").is_empty());
    assert_eq!(kept(), 1);
}

#[test]
fn an_issue_from_before_goes_on_in_codexs_thread() {
    let b = Bench::new();
    let id = b.issue("Old");
    let store = b.host.store();
    let record = store.get_record("issue", &id).unwrap().unwrap();
    let mut data: Value = serde_json::from_str(&record.data).unwrap();
    let old = data.as_object_mut().unwrap();
    old.remove("threads");
    old.remove("use");
    old.insert("session_id".into(), json!("thread-old"));
    old.insert("told".into(), json!({ "mode": "discuss", "title": "x", "body": "x" }));
    let data = data.to_string();
    store.put_records(&[AppRecord { data, ..record }]).unwrap();
    assert_eq!(b.read(&id)["session_id"], "thread-old");
    assert_eq!(b.items(&id), [Value::Null; 0]);
    b.behave(&TALK.replace("thread-1", "thread-old"));
    let done = b.discuss(&id, "Go on");
    assert_eq!(done["session_id"], "thread-old");
    let call = b.called(1);
    assert!(call.args.ends_with(&["resume".into(), "thread-old".into(), "-".into()]));
    assert!(!call.stdin.contains("Issue #1"), "{}", call.stdin);
    // What the thread had used before is not known, so neither is this run's part.
    assert_eq!(run_row(&b, &id)["tokens"], Value::Null);
    b.discuss(&id, "And?");
    assert_eq!(run_row(&b, &id)["tokens"]["input"], 0);
}

#[test]
fn a_question_without_an_answer_is_a_failure() {
    let b = Bench::new();
    let id = b.issue("Fix");
    b.choose(&id, "claude", "");
    b.discuss(&id, "Why?");
    // What Claude Code does with a command it has no use for here: it ends well, and no model was asked.
    b.claude_does(
        r#"echo '{"type":"result","subtype":"success","is_error":false,"result":"Unknown command: /login"}'"#,
    );
    let silent = b.discuss(&id, "/login returns 500, why?");
    // So it does not get to see one.
    assert_eq!(
        b.called(2).stdin,
        "Message from the developer:\n\n/login returns 500, why?\n"
    );
    assert_eq!(
        (&silent["run"]["state"], &silent["run"]["error"]),
        (&json!("failed"), &json!("Claude ended without an answer, ask again"))
    );
    // Work can end without a word: its changes are there.
    b.run(&id, json!({ "mode": "work" }));
    assert_eq!(b.ended(&id)["run"]["state"], "idle");
}

#[test]
fn what_a_failed_run_used_is_not_counted_for_the_next() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let used = |input: i64| {
        b.behave(&TALK.replace(r#""input_tokens":100"#, &format!(r#""input_tokens":{input}"#)));
        b.discuss(&id, "x");
        run_row(&b, &id)["tokens"]["input"].clone()
    };
    assert_eq!(used(100), 100);
    // It works for a while, and ends before Codex has counted.
    b.behave("echo '{\"type\":\"turn.started\"}'\nexit 1\n");
    b.discuss(&id, "x");
    assert_eq!(run_row(&b, &id)["tokens"], Value::Null);
    assert_eq!(used(520), Value::Null, "how much of it is its own is not known");
    assert_eq!(used(540), 20);
}

#[test]
fn a_run_shows_what_argus_counted_for_it() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let of = |input: u64| Tokens {
        input,
        cached: input / 2,
        output: 9,
        reasoning: 3,
    };
    let counts = |counts: &[Tokens]| *b.host.counted.lock().unwrap() = counts.to_vec();
    let input = || run_row(&b, &id)["tokens"]["input"].clone();
    // Codex says 100: the summary of a compaction and an agent are missing there.
    counts(&[of(180)]);
    b.behave(TALK);
    b.discuss(&id, "Why?");
    let whole = json!({ "input": 180, "cached": 90, "output": 9, "reasoning": 3 });
    assert_eq!(run_row(&b, &id)["tokens"], whole);
    // The next run has its own part, once the last answer is counted too.
    let mut late = of(400);
    late.output = 18;
    counts(&[of(180), of(200), late]);
    b.behave(
        &TALK
            .replace(r#""input_tokens":100"#, r#""input_tokens":250"#)
            .replace(r#""output_tokens":9"#, r#""output_tokens":18"#),
    );
    b.discuss(&id, "And now?");
    assert_eq!(input(), 220);
    // One that fails or is stopped has a number as well.
    counts(&[late, of(450)]);
    b.behave(
        "echo '{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}'\necho '{\"type\":\"turn.started\"}'\nexit 1\n",
    );
    b.discuss(&id, "x");
    assert_eq!(input(), 50);
    // Somebody went on in the terminal: Codex counts that for the next run.
    let went_on = of(600);
    counts(&[went_on, of(640)]);
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":500"#));
    b.discuss(&id, "x");
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":690"#));
    counts(&[went_on, of(640)]);
    b.discuss(&id, "x");
    assert_eq!(input(), 40);
    // Codex's requests go elsewhere now: its own count is all there is.
    b.behave("echo '{\"type\":\"turn.started\"}'\nexit 1\n");
    counts(&[late]);
    b.discuss(&id, "x");
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":700"#));
    b.discuss(&id, "x");
    assert_eq!(input(), Value::Null, "how much of it is its own is not known");
    b.behave(&TALK.replace(r#""input_tokens":100"#, r#""input_tokens":730"#));
    b.discuss(&id, "x");
    assert_eq!(input(), 30);
}

#[test]
fn a_number_lost_with_a_daemon_is_never_given_again() {
    let mut b = Bench::new();
    let id = b.issue("Fix");
    b.discuss(&id, "Why?");
    let rows = b.items(&id).len() as i64;
    // As a daemon that was killed leaves it: the run still goes on.
    let store = b.host.store();
    let records = store.list_records("issue_item", &id, i64::MIN).unwrap();
    let mut run = records.into_iter().find(|r| r.seq == 2).unwrap();
    run.data = run.data.replace(r#""running":false"#, r#""running":true"#);
    store.put_records(&[run]).unwrap();
    // The next one shows how it ended, and is gone too before anything new is said.
    b.board = Board::new();
    let items = b.items(&id);
    assert_eq!((&items[1]["running"], &items[1]["ok"]), (&json!(false), &json!(false)));
    let last = items.last().unwrap();
    assert_eq!(
        (&last["kind"], &last["text"], &last["ok"]),
        (
            &json!("error"),
            &json!("Argus ended during this run. Start it again to go on."),
            &json!(false)
        )
    );
    b.board = Board::new();
    assert_eq!(b.items(&id), items, "said once");
    b.discuss(&id, "Again");
    // The app may hold rows after the last stored one: it must get this one all the same.
    let new = b.get(&format!("board/issues/{id}/items?after={}", rows + 500));
    let asked = new["items"].as_array().unwrap().iter();
    assert_eq!(asked.filter(|i| i["text"] == "Again").count(), 1, "{new}");
}
