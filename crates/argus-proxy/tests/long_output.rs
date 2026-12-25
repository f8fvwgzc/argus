//! The rule `long_output`: a long output of a command that no other rule reads,
//! or of a script the proxy cannot read, goes out as its start, its end and what
//! looks like an error, and its last line names the file that has all of it.
use argus_proxy::keep::Keep;
use argus_proxy::responses::transform;
use argus_proxy::rules::{Mode, RuleId};
use argus_proxy::session::{Ledger, Options, Session};
use argus_retrieve::budget::count;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const HEADER: &str = "Script completed\nWall time 0.1 seconds\nOutput:\n";

/// A script whose commands the proxy cannot tell: they are in a list.
const LOOP: &str = "for (const cmd of ['./plant build', './plant check']) { const r = await tools.exec_command({cmd, max_output_tokens: 20000}); text(r.output); }";

/// What a build tool says that nothing in Argus reads.
fn build_log(name: &str) -> String {
    let mut log = format!("Loading the plan of {name} from plant.toml\nUsing 8 workers\n");
    for n in 1..=900 {
        log.push_str(&format!("[{n}/900] Packing {name}_{n}.bin from {} parts\n", n % 17 + 2));
        if n == 412 {
            log.push_str(&format!("error: {name}_412 does not fit: 3 parts are left over\n"));
        }
    }
    log + "Packed 899 of 900 panels\nBuild failed: 1 error\n"
}

/// A folder for the files of the outputs, and the settings that use it.
fn options() -> (tempfile::TempDir, Options) {
    let dir = tempfile::tempdir().unwrap();
    let opts = Options {
        keep: Some(Keep::for_proxy_in(dir.path().to_path_buf())),
        ..Options::default()
    };
    (dir, opts)
}

fn script(id: &str, text: &str) -> Value {
    json!({ "type": "custom_tool_call", "status": "completed", "call_id": id, "name": "exec", "input": text })
}

fn printed(id: &str, text: &str) -> Value {
    json!({ "type": "custom_tool_call_output", "call_id": id, "output": [
        { "type": "input_text", "text": HEADER },
        { "type": "input_text", "text": text },
    ] })
}

fn command(id: &str, cmd: &str) -> Value {
    json!({ "type": "function_call", "call_id": id, "name": "exec_command", "arguments": json!({ "cmd": cmd }).to_string() })
}

fn output(id: &str, text: &str) -> Value {
    json!({ "type": "function_call_output", "call_id": id, "output": format!("Chunk ID: 1\nWall time: 0.1 seconds\nProcess exited with code 0\nOriginal token count: 9\nOutput:\n{text}") })
}

fn patch(id: &str) -> [Value; 2] {
    let edit = "*** Begin Patch\n*** Update File: plant.toml\n@@\n-a\n+b\n*** End Patch";
    [
        json!({ "type": "custom_tool_call", "call_id": id, "name": "apply_patch", "input": edit }),
        json!({ "type": "custom_tool_call_output", "call_id": id, "output": "Done" }),
    ]
}

/// The items of a request with these as they go out.
fn send(session: &mut Session, items: &[Value], opts: &Options) -> Vec<Value> {
    let mut input = vec![
        json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "pack the panels" }] }),
    ];
    input.extend(items.iter().cloned());
    let mut body = json!({ "model": "gpt-test", "input": input, "stream": true });
    transform(&mut body, session, None, opts);
    let mut sent = body["input"].as_array().unwrap().clone();
    sent.remove(0);
    sent
}

/// The text of an output item, without what Codex says of it.
fn text_of(item: &Value) -> String {
    let text = match &item["output"] {
        Value::Array(parts) => parts[1]["text"].as_str(),
        text => text.as_str(),
    };
    let text = text.unwrap();
    text.split_once("\nOutput:\n")
        .map_or(text, |(_, text)| text)
        .to_string()
}

/// The file the last line names.
fn file_of(text: &str) -> PathBuf {
    let line = text.lines().last().unwrap();
    let (_, place) = line
        .split_once(" tokens shown, whole output: ")
        .unwrap_or_else(|| panic!("{line}"));
    PathBuf::from(place.split(" (").next().unwrap())
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let folders = std::fs::read_dir(dir).unwrap().flatten();
    folders
        .flat_map(|folder| std::fs::read_dir(folder.path()).unwrap().flatten())
        .map(|file| file.path())
        .collect()
}

/// The session as another engine, or a later version, finds it after a restart.
fn restarted(session: &Session) -> Session {
    let stored = serde_json::to_string(session.ledger()).unwrap();
    let mut again = Session::default();
    again.restore(serde_json::from_str::<Ledger>(&stored).unwrap());
    again
}

#[test]
fn a_long_output_of_a_script_is_cut_and_a_file_has_all_of_it() {
    let (dir, opts) = options();
    let log = build_log("panel");
    let items = [script("s1", LOOP), printed("s1", &log)];
    let mut session = Session::default();
    let sent = send(&mut session, &items, &opts);
    let short = text_of(&sent[1]);
    assert!(
        count(&log) > 10_000 && count(&short) < 2_700,
        "{} tokens",
        count(&short)
    );
    for shown in [
        "Loading the plan of panel from plant.toml\nUsing 8 workers\n[1/900] Packing",
        "\nerror: panel_412 does not fit: 3 parts are left over\nargus: lines ",
        "\nPacked 899 of 900 panels\nBuild failed: 1 error\nargus: ",
    ] {
        assert!(short.contains(shown), "{shown}\n---\n{short}");
    }
    let file = file_of(&short);
    assert!(file.starts_with(dir.path()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), log);
    assert!(short.ends_with(&format!(
        " of {} tokens shown, whole output: {}\n",
        count(&log),
        file.display()
    )));
    // The script and what Codex says of it stay as they were.
    assert_eq!((&sent[0], &sent[1]["output"][0]), (&items[0], &items[1]["output"][0]));
    let stats = session.saved.by_rule["long_output"];
    assert_eq!((stats.items, stats.shadow_items), (1, 0));
    assert_eq!(stats.tokens_before, count(&log) as u64);

    // The same bytes in every later request, whatever the settings say by then.
    let mut off = opts.clone();
    off.rules.set(RuleId::LongOutput, Mode::Off);
    let more = [&items[..], &patch("p1")[..]].concat();
    assert_eq!(send(&mut session, &more, &off)[..2], sent[..]);
    // A file that was cleared away is there again.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(send(&mut session, &more, &opts)[..2], sent[..]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), log);
}

#[test]
fn after_a_restart_the_same_bytes_go_out() {
    let (dir, opts) = options();
    let items = [
        script("s1", LOOP),
        printed("s1", &build_log("panel")),
        command("c1", "./plant pack shelf"),
        output("c1", &build_log("shelf")),
    ];
    let mut session = Session::default();
    let sent = send(&mut session, &items, &opts);
    assert!(sent[1] != items[1] && sent[3] != items[3]);
    assert_eq!(files_in(dir.path()).len(), 2);

    // With the rule off, in a held-out conversation, and when the folder cannot be written.
    let mut off = opts.clone();
    off.rules.set(RuleId::LongOutput, Mode::Off);
    let held_out = Options {
        holdout: true,
        ..opts.clone()
    };
    for later in [&opts, &off, &held_out] {
        assert_eq!(send(&mut restarted(&session), &items, later), sent);
    }
    let folder = files_in(dir.path())[0].parent().unwrap().to_path_buf();
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "in the way").unwrap();
    let mut again = restarted(&session);
    assert_eq!(send(&mut again, &items, &opts), sent);
    // Also in a copy, and in a copy of the restarted one.
    for from in [&session, &again] {
        let mut copy = from.for_copy(items.len() + 1);
        assert_eq!(send(&mut copy, &items, &opts), sent);
        copy.keep_used();
        assert_eq!(send(&mut restarted(&copy), &items, &opts), sent);
    }
    // Counted once.
    assert!(!again.saved.by_rule.contains_key("long_output"));
}

#[test]
fn without_a_file_the_line_says_how_to_have_it_whole() {
    let (dir, opts) = options();
    let nowhere = Options {
        keep: None,
        ..opts.clone()
    };
    let items = [script("s1", LOOP), printed("s1", &build_log("panel"))];
    let mut session = Session::default();
    let sent = send(&mut session, &items, &nowhere);
    assert!(text_of(&sent[1]).ends_with(" tokens shown, whole output: run it again with ARGUS_RAW=1 in front\n"));
    // It stays so, also when there is a place after a restart.
    assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
    assert!(files_in(dir.path()).is_empty());
}

#[test]
fn in_shadow_and_in_a_held_out_conversation_nothing_is_cut_or_written() {
    let (dir, opts) = options();
    let mut shadow = opts.clone();
    shadow.rules.set(RuleId::LongOutput, Mode::Shadow);
    let held_out = Options {
        holdout: true,
        ..opts.clone()
    };
    let items = [
        script("s1", LOOP),
        printed("s1", &build_log("panel")),
        command("c1", "./plant pack shelf"),
        output("c1", &build_log("shelf")),
    ];
    for only_counted in [shadow, held_out] {
        let mut session = Session::default();
        assert_eq!(send(&mut session, &items, &only_counted), items);
        assert!(files_in(dir.path()).is_empty());
        let stats = session.saved.by_rule["long_output"];
        assert_eq!((stats.items, stats.shadow_items), (0, 2));
        assert!(stats.shadow_tokens_after * 4 < stats.shadow_tokens_before);
        // It stays whole when the rule is on again.
        assert_eq!(send(&mut restarted(&session), &items, &opts), items);
    }
}

#[test]
fn with_the_rules_off_there_is_no_file() {
    let (dir, opts) = options();
    let off = Options {
        shorten_outputs: false,
        ..opts
    };
    let items = [script("s1", LOOP), printed("s1", &build_log("panel"))];
    let mut session = Session::default();
    assert_eq!(send(&mut session, &items, &off), items);
    assert!(files_in(dir.path()).is_empty() && session.saved.by_rule.is_empty());
}

#[test]
fn each_result_a_script_prints_as_json_is_cut_by_itself() {
    let (dir, opts) = options();
    // What `text(JSON.stringify(r))` prints of a result.
    let line = |chunk: &str, code: i32, text: &str| {
        let text = serde_json::to_string(text).unwrap();
        format!(
            r#"{{"chunk_id":"{chunk}","wall_time_seconds":0.4,"exit_code":{code},"original_token_count":9,"output":{text}}}"#
        )
    };
    let (panel, door) = (build_log("panel"), build_log("door"));
    let results = [line("a1", 1, &panel), line("b2", 0, "clean\n"), line("c3", 1, &door)];
    let printing = LOOP.replace("text(r.output)", "text(JSON.stringify(r))");
    let items = [script("s1", &printing), printed("s1", &(results.join("\n") + "\n"))];
    let mut session = Session::default();
    let sent = send(&mut session, &items, &opts);
    let after = sent[1]["output"][1]["text"].as_str().unwrap().to_string();
    let after: Vec<&str> = after.lines().collect();
    assert_eq!((after.len(), after[1]), (3, results[1].as_str()));
    for (at, whole) in [(0, &panel), (2, &door)] {
        let result: Value = serde_json::from_str(after[at]).unwrap();
        let short = result["output"].as_str().unwrap();
        assert!(count(short) < 2_700);
        assert_eq!(&std::fs::read_to_string(file_of(short)).unwrap(), whole);
        // Everything around it is as it was.
        assert_eq!(line(if at == 0 { "a1" } else { "c3" }, 1, short), after[at]);
    }
    assert_eq!(files_in(dir.path()).len(), 2);
    assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
    // Once more without a change, it is sent whole.
    let again = [
        &items[..],
        &[script("s2", &printing), printed("s2", &(results.join("\n") + "\n"))][..],
    ]
    .concat();
    let whole = send(&mut session, &again, &opts);
    assert_eq!((&whole[1], &whole[3]), (&sent[1], &again[3]));
    assert_eq!(send(&mut restarted(&session), &again, &opts), whole);
}

#[test]
fn of_an_output_codex_cut_the_file_has_what_was_left() {
    let (_dir, opts) = options();
    let log = build_log("panel");
    let (first, last) = (log.find("[300/900]").unwrap(), log.find("[700/900]").unwrap());
    let left = format!(
        "Warning: truncated output (original token count: 21000)\nTotal output lines: 905\n\n{}\u{2026}9300 tokens truncated\u{2026}{}",
        &log[..first],
        &log[last..]
    );
    let items = [script("s1", LOOP), printed("s1", &left)];
    let short = text_of(&send(&mut Session::default(), &items, &opts)[1]);
    assert!(short.starts_with("Warning: truncated output (original token count: 21000)\nTotal output lines: 905\n"));
    assert!(short.contains("\u{2026}9300 tokens truncated\u{2026}"));
    assert!(short.ends_with(".txt (what Codex left of it)\n"));
    assert_eq!(std::fs::read_to_string(file_of(&short)).unwrap(), left);
}

#[test]
fn a_chain_of_commands_is_one_output() {
    let (_dir, opts) = options();
    let log = build_log("panel");
    let cut = |cmd: &str| {
        let items = [command("c1", cmd), output("c1", &log)];
        send(&mut Session::default(), &items, &opts) != items
    };
    assert!(cut("cd plant && ./plant clean && ./plant build"));
    assert!(cut("./plant build 2>&1 | tee build.log"));
    // One of them prints a file.
    assert!(!cut("./plant clean && cat build.log"));
}

#[test]
fn what_an_older_version_sent_whole_stays_whole() {
    let (_dir, opts) = options();
    let mut before = opts.clone();
    before.rules.set(RuleId::LongOutput, Mode::Off);
    let items = [
        script("s1", LOOP),
        printed("s1", &build_log("panel")),
        command("c1", "./plant pack shelf"),
        output("c1", &build_log("shelf")),
    ];
    let mut session = Session::default();
    assert_eq!(send(&mut session, &items, &before), items);
    let mut after = restarted(&session);
    let more = [&items[..], &[script("s2", LOOP), printed("s2", &build_log("door"))][..]].concat();
    let sent = send(&mut after, &more, &opts);
    assert_eq!(sent[..4], items);
    assert_ne!(sent[5], more[5], "a new one is cut");
}

#[test]
fn what_is_read_in_the_file_stays_whole_and_counts_as_a_way_back() {
    let (_dir, opts) = options();
    let log = build_log("panel");
    let first = [script("s1", LOOP), printed("s1", &log)];
    let short = text_of(&send(&mut Session::default(), &first, &opts)[1]);
    let file = file_of(&short).display().to_string();
    let folder = file.rsplit_once('/').unwrap().0;
    let hits: String = (0..300)
        .map(|n| format!("{file}:{n}: Packing panel_{n}.bin from the shelf\n"))
        .collect();
    for (call, answer) in [
        // All of it, by a script the proxy cannot read, by one it can, and by a command.
        (
            script(
                "c1",
                &format!("for (const f of ['{file}']) text((await tools.exec_command({{cmd: `cat ${{f}}`}})).output)"),
            ),
            printed("c1", &log),
        ),
        (
            script(
                "c1",
                &format!("const r = await tools.exec_command({{cmd: 'sort {file}'}}); text(r.output)"),
            ),
            printed("c1", &log),
        ),
        (command("c1", &format!("sort {file}")), output("c1", &log)),
        // With its name in a variable, by Python, and all such files at once.
        (
            command("c1", &format!("F={file}\nwc -l \"$F\"\nsort \"$F\"")),
            output("c1", &log),
        ),
        (
            command("c1", &format!("python3 - <<'PY'\nprint(open('{file}').read())\nPY")),
            output("c1", &log),
        ),
        (command("c1", &format!("sort {folder}/long-*.txt")), output("c1", &log)),
        // Many lines of it, found by a search.
        (command("c1", &format!("rg -n Packing {file}")), output("c1", &hits)),
    ] {
        let mut session = Session::default();
        let mut items = first.to_vec();
        send(&mut session, &items, &opts);
        items.extend([call.clone(), answer.clone()]);
        let sent = send(&mut session, &items, &opts);
        assert_eq!(sent[3], answer, "{call}");
        assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
        for id in ["c2", "c3"] {
            items.extend([command(id, "git status"), output(id, "clean")]);
        }
        send(&mut session, &items, &opts);
        let stats = session.saved.by_rule["long_output"];
        assert_eq!((stats.items, stats.judged, stats.recovered), (1, 1, 1), "{call}");
    }
    // One that only names the file does not count.
    let mut session = Session::default();
    let mut items = first.to_vec();
    for (id, cmd) in [
        ("c1", format!("ls -l {file}")),
        ("c2", "git status".into()),
        ("c3", "ls".into()),
    ] {
        items.extend([command(id, &cmd), output(id, "x")]);
    }
    send(&mut session, &items, &opts);
    let stats = session.saved.by_rule["long_output"];
    assert_eq!((stats.judged, stats.recovered), (1, 0));
}

#[test]
fn the_same_again_without_a_change_is_sent_whole() {
    let (_dir, opts) = options();
    let log = |n: usize| build_log("panel").replace("8 workers", &format!("{n} workers"));
    for (first, again) in [
        (
            [script("a", LOOP), printed("a", &log(1))],
            [script("b", LOOP), printed("b", &log(2))],
        ),
        (
            [command("a", "./plant build"), output("a", &log(1))],
            [command("b", "./plant build"), output("b", &log(2))],
        ),
    ] {
        let mut session = Session::default();
        let items = [first.to_vec(), again.to_vec()].concat();
        let sent = send(&mut session, &items, &opts);
        assert_ne!(sent[1], items[1]);
        assert_eq!(sent[3], items[3]);
        assert_eq!(send(&mut session, &items, &opts), sent);
        assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
        // It stays whole when a compaction has removed the first.
        assert_eq!(send(&mut session, &again, &opts), again);

        // After an edit it is another output.
        let mut session = Session::default();
        let items = [first.to_vec(), patch("p").to_vec(), again.to_vec()].concat();
        assert_ne!(send(&mut session, &items, &opts)[5], items[5]);
    }
    // The same script with the words that ask for it whole.
    let raw = LOOP.replace("'./plant build'", "'ARGUS_RAW=1 ./plant build'");
    let items = [
        script("a", LOOP),
        printed("a", &log(1)),
        script("b", &raw),
        printed("b", &log(1)),
    ];
    let mut session = Session::default();
    let sent = send(&mut session, &items, &opts);
    assert_ne!(sent[1], items[1]);
    assert_eq!(sent[3], items[3]);
    let more = ["c", "d"]
        .map(|id| [command(id, "git status"), output(id, "clean")])
        .concat();
    send(&mut session, &[&items[..], &more[..]].concat(), &opts);
    let stats = session.saved.by_rule["long_output"];
    assert_eq!((stats.items, stats.judged, stats.recovered), (1, 1, 1));
}

#[test]
fn what_was_asked_for_is_not_cut() {
    let (dir, opts) = options();
    let log = build_log("panel");
    let source: String = (0..400)
        .map(|n| format!("pub fn settle_{n}(order: &Order) -> Money {{\n    order.lines[{n}].price\n}}\n\n"))
        .collect();
    let mcp = json!({ "type": "function_call", "call_id": "c1", "namespace": "mcp__plant__", "name": "log", "arguments": "{}" });
    for (call, answer) in [
        // An MCP server's answer, called by itself and in a script.
        (
            mcp,
            json!({ "type": "function_call_output", "call_id": "c1", "output": log }),
        ),
        (
            script("c1", "text(await tools.mcp__plant__log({}))"),
            printed("c1", &log),
        ),
        // With the words that ask for it.
        (command("c1", "ARGUS_RAW=1 ./plant build"), output("c1", &log)),
        // A command that names a secret: nothing of it is written down.
        (command("c1", "./plant build --token x"), output("c1", &log)),
        (
            script("c1", &LOOP.replace("check", "login --password x")),
            printed("c1", &log),
        ),
        // Files.
        (command("c1", "cat build.log"), output("c1", &log)),
        (command("c1", "cat a.rs b.rs"), output("c1", &source)),
        (script("c1", LOOP), printed("c1", &source)),
    ] {
        let mut session = Session::default();
        let items = [call, answer];
        assert_eq!(send(&mut session, &items, &opts), items);
        assert!(files_in(dir.path()).is_empty(), "{}", items[0]);
    }
}

#[test]
fn what_a_tool_gave_stays_whole_after_a_restart() {
    let (_dir, opts) = options();
    let log = build_log("orders");
    let ran = "for (const cmd of cmds) { const r = await tools.exec_command({cmd}); text(r.output); }";
    let first = [script("a", ran), printed("a", &log)];
    let tool = [
        json!({ "type": "function_call", "call_id": "t", "name": "read_file", "arguments": "{\"path\":\"build.log\"}" }),
        json!({ "type": "function_call_output", "call_id": "t", "output": log }),
    ];
    let mut session = Session::default();
    assert_ne!(send(&mut session, &first, &opts), first);
    // The user goes back to before the command, and a tool that takes none gives the same.
    for mut session in [restarted(&session), session] {
        assert_eq!(send(&mut session, &tool, &opts), tool);
        assert_eq!(send(&mut restarted(&session), &tool, &opts), tool);
    }
}

#[test]
fn what_comes_later_of_a_command_is_judged_by_the_command() {
    let (_dir, opts) = options();
    let log = build_log("panel");
    let started = |cmd: &str| {
        [
            command("c1", cmd),
            json!({ "type": "function_call_output", "call_id": "c1", "output": "Chunk ID: 1\nWall time: 9 seconds\nProcess running with session ID 7\nOutput:\nstarted\n" }),
        ]
    };
    let poll = |id: &str, chars: &str| {
        let arguments = json!({ "session_id": 7, "chars": chars }).to_string();
        [
            json!({ "type": "function_call", "call_id": id, "name": "write_stdin", "arguments": arguments }),
            output(id, &log),
        ]
    };
    let cut = |items: &[Value]| {
        let sent = send(&mut Session::default(), items, &opts);
        sent.last() != items.last()
    };
    assert!(cut(&[started("./plant build"), poll("w1", "")].concat()));
    // It reads a file, it names a secret, a file was asked for in its shell, nobody knows what it is.
    assert!(!cut(&[started("tail -n 2000 -f build.log"), poll("w1", "")].concat()));
    assert!(!cut(&[started("./plant build --token x"), poll("w1", "")].concat()));
    assert!(!cut(&[started("bash"), poll("w1", "cat build.log\n")].concat()));
    assert!(!cut(&poll("w1", "")));

    // A script that ran on, and the `wait` that gives the rest.
    let ran_on = |text: &str| {
        let head = "Script running with cell ID 3\nWall time 10 seconds\nOutput:\n";
        let output = json!({ "type": "custom_tool_call_output", "call_id": "s1", "output": [{ "type": "input_text", "text": head }] });
        [script("s1", text), output]
    };
    let wait = [
        json!({ "type": "function_call", "call_id": "w1", "name": "wait", "arguments": json!({ "cell_id": "3" }).to_string() }),
        json!({ "type": "function_call_output", "call_id": "w1", "output": [
            { "type": "input_text", "text": HEADER },
            { "type": "input_text", "text": log },
        ] }),
    ];
    assert!(cut(&[ran_on(LOOP), wait.clone()].concat()));
    assert!(!cut(
        &[ran_on(&LOOP.replace("./plant check", "cat build.log")), wait].concat()
    ));
}

#[test]
fn a_failure_that_no_parser_reads_is_shown_beside_one_that_is_read() {
    let (_dir, opts) = options();
    let read = "src/app.ts(41,9): error TS2322: Type 'string' is not assignable to type 'number'.\n";
    let unread = "CONFLICT (content): Merge conflict in src/refund.py\n";
    let log = build_log("panel")
        .replace("error: panel_412 does not fit: 3 parts are left over\n", read)
        .replace("[700/900]", &format!("{unread}[700/900]"));
    let odd =
        format!("also printed, unlike the rest:\nLoading the plan of panel from plant.toml\nUsing 8 workers\n{unread}");
    let check = 1 << RuleId::ALL.iter().position(|rule| *rule == RuleId::Check).unwrap();
    for items in [
        [script("a", LOOP), printed("a", &log)],
        [command("a", "./ci.sh"), output("a", &log)],
    ] {
        let mut session = Session::default();
        let sent = send(&mut session, &items, &opts);
        let short = text_of(&sent[1]);
        assert!(
            short.contains("41: TS2322: Type 'string'") && short.contains(&odd),
            "{short}"
        );
        assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
        // What a version before 0.5.0 made of it comes again, without these lines.
        let mut stored = session.ledger().clone();
        stored.outputs.values_mut().for_each(|rules| *rules = check);
        let mut older = Session::default();
        older.restore(stored);
        let before = send(&mut older, &items, &opts);
        assert_eq!(text_of(&before[1]), short.replace(&odd, ""));
        assert_eq!(send(&mut restarted(&older), &items, &opts), before);
    }
}

#[test]
fn a_rule_that_reads_the_output_comes_first() {
    let (dir, opts) = options();
    let mut run = String::from(
        "============================= test session starts ==============================\ncollected 700 items\n\n",
    );
    for i in 0..700 {
        run.push_str(&format!(
            "tests/test_orders.py::test_case_number_{i} PASSED [{:3}%]\n",
            i / 7
        ));
    }
    run.push_str("\n============================= 700 passed in 9.87s ==============================\n");
    let search: String = (0..80)
        .flat_map(|f| {
            (0..8).map(move |l| {
                format!(
                    "src/svc_{f}/orders.ts:{}:    const order = createOrder(payload);\n",
                    l * 9 + 4
                )
            })
        })
        .collect();
    for (text, rule) in [(run, "check"), (search, "search_cap")] {
        for items in [
            [script("a", LOOP), printed("a", &text)],
            [command("a", "./plant build"), output("a", &text)],
        ] {
            let mut session = Session::default();
            send(&mut session, &items, &opts);
            let by_rule: Vec<&str> = session.saved.by_rule.keys().map(String::as_str).collect();
            // A search is known by its command only, or by the numbers of its lines out of a script.
            if rule == "check" || items[0]["type"] == "custom_tool_call" {
                assert_eq!(by_rule, [rule]);
            } else {
                assert!(by_rule.is_empty(), "{by_rule:?}");
            }
        }
    }
    assert!(files_in(dir.path()).is_empty());
}
