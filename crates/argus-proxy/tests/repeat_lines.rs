//! The rule `repeat_lines`: lines a command prints that stand in an earlier output of the
//! request go out as one line that names the place.
use argus_proxy::notes::Asked;
use argus_proxy::responses::{transform, Seen};
use argus_proxy::rules::{Mode, RuleId};
use argus_proxy::session::{Ledger, Options, Session};
use argus_retrieve::budget::count;
use serde_json::{json, Value};

const HEADER: &str = "Script completed\nWall time 0.1 seconds\nOutput:\n";

/// A script that prints parts of a file. Which ones, the proxy cannot tell.
fn parts(of: &str) -> String {
    format!("for (const part of [{of}]) {{ const r = await tools.exec_command({{cmd: `sed -n '${{part}}p' src/order.rs`, max_output_tokens: 20000}}); text(r.output); }}")
}

/// Lines of a source file, numbered from 1. No two are the same.
fn order(from: usize, to: usize) -> String {
    (from..=to)
        .map(|n| {
            format!(
                "    pub fn price_{n}(&self) -> Money {{ self.lines[{n}].price * self.rate({}) }}\n",
                n % 7
            )
        })
        .collect()
}

fn script(id: &str, text: &str) -> Value {
    json!({ "type": "custom_tool_call", "status": "completed", "call_id": id, "name": "exec", "input": text })
}

fn printed(id: &str, texts: &[&str]) -> Value {
    let texts = [HEADER].into_iter().chain(texts.iter().copied());
    let parts: Vec<Value> = texts
        .map(|text| json!({ "type": "input_text", "text": text }))
        .collect();
    json!({ "type": "custom_tool_call_output", "call_id": id, "output": parts })
}

fn command(id: &str, cmd: &str) -> Value {
    json!({ "type": "function_call", "call_id": id, "name": "exec_command", "arguments": json!({ "cmd": cmd }).to_string() })
}

const SAID: &str =
    "Chunk ID: 1\nWall time: 0.1 seconds\nProcess exited with code 0\nOriginal token count: 9\nOutput:\n";

fn output(id: &str, text: &str) -> Value {
    json!({ "type": "function_call_output", "call_id": id, "output": format!("{SAID}{text}") })
}

fn patch(id: &str) -> [Value; 2] {
    let edit = "*** Begin Patch\n*** Update File: src/order.rs\n@@\n-a\n+b\n*** End Patch";
    [
        json!({ "type": "custom_tool_call", "call_id": id, "name": "apply_patch", "input": edit }),
        json!({ "type": "custom_tool_call_output", "call_id": id, "output": "Done" }),
    ]
}

/// Two scripts, the second of which prints lines 1 to 125 of the first once more.
fn twice() -> [Value; 4] {
    [
        script("a", &parts("'1,160'")),
        printed("a", &[&order(1, 160)]),
        script("b", &parts("'1,125', '300,340'")),
        printed("b", &[&order(1, 125), &order(300, 340)]),
    ]
}

/// As installed, but no whole output is kept in the folder of the user who runs this.
fn options() -> Options {
    Options {
        keep: None,
        ..Options::default()
    }
}

/// The items of a request with these as they go out.
fn send(session: &mut Session, items: &[Value], opts: &Options) -> Vec<Value> {
    request(session, items, opts).0
}

fn request(session: &mut Session, items: &[Value], opts: &Options) -> (Vec<Value>, Seen) {
    let mut input = vec![
        json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "settle the orders" }] }),
    ];
    input.extend(items.iter().cloned());
    let mut body = json!({ "model": "gpt-test", "input": input, "stream": true });
    let seen = transform(&mut body, session, None, opts);
    let mut sent = body["input"].as_array().unwrap().clone();
    sent.remove(0);
    (sent, seen)
}

/// The last of these items as it goes out in a request of its own.
fn last(items: &[Value]) -> Value {
    send(&mut Session::default(), items, &options()).pop().unwrap()
}

/// The texts of an output item, without what Codex says of it.
fn texts(item: &Value) -> Vec<&str> {
    match &item["output"] {
        Value::Array(parts) => parts[1..].iter().map(|part| part["text"].as_str().unwrap()).collect(),
        text => vec![text.as_str().unwrap().strip_prefix(SAID).unwrap()],
    }
}

/// The line that stands for `order(from, to)`.
fn place(n: usize, place: &str, from: usize, to: usize) -> String {
    let line = |n| order(n, n).trim()[..60].to_string();
    format!(
        "argus: {n} lines of this output are left out here, because they stand unchanged further up, in {place}: from \"{}...\" to \"{}...\".\n",
        line(from),
        line(to)
    )
}

/// The session as another engine, or a later version, finds it after a restart.
fn restarted(session: &Session) -> Session {
    let stored = serde_json::to_string(session.ledger()).unwrap();
    let mut again = Session::default();
    again.restore(serde_json::from_str::<Ledger>(&stored).unwrap());
    again
}

#[test]
fn lines_of_an_earlier_script_go_out_as_a_place() {
    let items = twice();
    let mut session = Session::default();
    let (sent, seen) = request(&mut session, &items, &options());
    assert_eq!(sent[..3], items[..3]);
    let gone = place(125, "an earlier output", 1, 125);
    assert_eq!(texts(&sent[3]), [&gone, &order(300, 340)]);
    // What Codex says of it, the number of parts and their type are as they were.
    let mut whole = sent[3].clone();
    whole["output"][1]["text"] = json!(order(1, 125));
    assert_eq!(whole, items[3]);

    let stats = &session.saved.by_rule["repeat_lines"];
    let tokens = [&order(1, 125), &gone].map(|text| count(text) as u64);
    assert_eq!((stats.items, stats.shadow_items), (1, 0));
    assert_eq!([stats.tokens_before, stats.tokens_after], tokens);
    assert_eq!(session.saved.outputs_shortened, 1);
    assert_eq!(seen.removed_present, (tokens[0] - tokens[1]) as i64);
}

#[test]
fn the_whole_text_of_an_earlier_script_is_a_place_too() {
    // It went out whole once, and the same text of another script does not.
    let mut items = twice()[..2].to_vec();
    items.extend([script("b", &parts("'1,$'")), printed("b", &[&order(1, 160)])]);
    let mut session = Session::default();
    let sent = send(&mut session, &items, &options());
    assert_eq!(sent[..3], items[..3]);
    assert_eq!(texts(&sent[3]), [place(160, "an earlier output", 1, 160)]);
    for mut again in [restarted(&session), session.for_copy(items.len() + 1), session] {
        assert_eq!(send(&mut again, &items, &options()), sent);
    }
}

#[test]
fn a_file_read_again_after_an_edit_shows_what_is_new() {
    let file = order(1, 200);
    let edited = file.replace("self.lines[90].price", "self.lines[90].net");
    let read = "cat src/order.rs";
    for (first, again) in [(read, read), (read, "sed -n '1,200p' src/order.rs")] {
        let items = [
            &[command("a", first), output("a", &file)][..],
            &patch("p"),
            &[command("b", again), output("b", &edited)],
        ]
        .concat();
        let place = |n, from, to| place(n, "the output of `cat src/order.rs`", from, to);
        let changed = edited.lines().nth(89).unwrap();
        assert_eq!(
            texts(&last(&items)),
            [format!("{}{changed}\n{}", place(89, 1, 89), place(110, 91, 200))]
        );
    }
    // The same by scripts.
    let items = [
        &[script("a", &parts("'1,200'")), printed("a", &[&file])][..],
        &patch("p"),
        &[script("b", &parts("'1,200'")), printed("b", &[&edited])],
    ]
    .concat();
    let sent = last(&items);
    assert_eq!(texts(&sent)[0].lines().count(), 3, "{sent}");
}

#[test]
fn each_line_of_a_script_that_prints_json_is_looked_at_by_itself() {
    let ran = |text: &str| json!({ "exit_code": 0, "output": text, "wall_time_seconds": 0.1 }).to_string();
    let (one, other) = (ran(&order(1, 100)), ran(&order(200, 230)));
    let all = "const r = await Promise.all(cmds.map(cmd => tools.exec_command({cmd}))); text(r.map(JSON.stringify).join('\\n'))";
    let items = [
        script("a", &parts("'1,160'")),
        printed("a", &[&order(1, 160)]),
        script("b", all),
        printed("b", &[&format!("{one}\n{other}\n")]),
    ];
    let sent = last(&items);
    let lines: Vec<Value> = texts(&sent)[0]
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["output"], place(100, "an earlier output", 1, 100));
    assert_eq!((&lines[0]["exit_code"], lines[1].to_string()), (&json!(0), other));
}

#[test]
fn what_comes_later_of_a_script_or_a_command_is_looked_at_too() {
    let running = "Script running with cell ID 3\nWall time 10 seconds\nOutput:\n";
    let started = "Chunk ID: 1\nWall time: 9 seconds\nProcess running with session ID 7\nOutput:\nstarted\n";
    let call = |name: &str, arguments: Value| json!({ "type": "function_call", "call_id": "w", "name": name, "arguments": arguments.to_string() });
    let gave = |items: &[Value], text: Value| {
        let first = [script("a", &parts("'1,160'")), printed("a", &[&order(1, 160)])];
        let output = json!({ "type": "function_call_output", "call_id": "w", "output": text });
        last(&[&first[..], items, &[output]].concat())
    };
    let gone = place(125, "an earlier output", 1, 125);
    let ran_on = |script_text: &str| {
        [
            script("s", script_text),
            json!({ "type": "custom_tool_call_output", "call_id": "s", "output": [{ "type": "input_text", "text": running }] }),
            call("wait", json!({ "cell_id": "3" })),
        ]
    };
    let rest = json!([{ "type": "input_text", "text": HEADER }, { "type": "input_text", "text": order(1, 125) }]);
    assert_eq!(texts(&gave(&ran_on(&parts("'1,125'")), rest.clone())), [&gone]);
    // A graph tool may have answered there.
    let asks = format!("text(await tools.mcp__local_graph__symbol({{}})); {}", parts("'1,125'"));
    assert_eq!(gave(&ran_on(&asks), rest.clone())["output"], rest);

    let poll = [
        command("s", "./plant watch"),
        json!({ "type": "function_call_output", "call_id": "s", "output": started }),
        call("write_stdin", json!({ "session_id": 7, "chars": "" })),
    ];
    assert_eq!(texts(&gave(&poll, json!(format!("{SAID}{}", order(1, 125))))), [&gone]);
}

#[test]
fn a_shorter_run_goes_out_again() {
    let sent = |text: &str| {
        let items = [
            script("a", &parts("'1,160'")),
            printed("a", &[text]),
            script("b", &parts("'1,30'")),
            printed("b", &[&format!("{text}and more\n")]),
        ];
        last(&items) != items[3]
    };
    assert!(count(&order(1, 19)) > 400);
    assert_eq!([19, 20].map(|n| sent(&order(1, n))), [false, true]);
    let short: String = (0..19).map(|n| format!("part {n}\n")).collect();
    let text = |words: usize| format!("{short}last{}\n", " word".repeat(words));
    let enough = (0..400).find(|n| count(text(*n).trim_end()) == 400).unwrap();
    assert_eq!([enough - 1, enough].map(|n| sent(&text(n))), [false, true]);
}

#[test]
fn only_what_is_shown_further_up_is_a_place() {
    // A build log that `long_output` cuts in the first output.
    let log: String = (0..900)
        .map(|n| {
            format!(
                "[{n}/900] Packing order_{n}.bin from {} parts, {} left over\n",
                n % 17,
                n % 5
            )
        })
        .collect();
    let build = |shelf: usize| {
        format!("for (const cmd of ['./plant build --shelf {shelf}']) {{ const r = await tools.exec_command({{cmd}}); text(r.output); }}")
    };
    let middle: String = log.lines().skip(300).take(40).map(|line| format!("{line}\n")).collect();
    let items = [
        script("a", &build(1)),
        printed("a", &[&log]),
        script("b", &build(2)),
        printed("b", &[&middle]),
    ];
    let sent = send(&mut Session::default(), &items, &options());
    assert_ne!(sent[1], items[1]);
    assert_eq!(sent[3], items[3]);

    // The second output has a place itself: what it still shows is one for the third.
    let mut items = twice().to_vec();
    items.extend([
        script("c", &parts("'1,340'")),
        printed("c", &[&order(1, 125), &order(300, 340)]),
    ]);
    let sent = send(&mut Session::default(), &items, &options());
    let expected = [(125, 1, 125), (41, 300, 340)].map(|(n, from, to)| place(n, "an earlier output", from, to));
    assert_eq!(texts(&sent[5]), expected);
    // It is the place where they stand, not the one that names it.
    let read = |id: &str, cmd: &str, to| [command(id, cmd), output(id, &order(1, to))];
    let reads = [
        read("a", "cat src/order.rs", 160),
        read("b", "head -n 125 src/order.rs", 125),
        read("c", "head -n 100 src/order.rs", 100),
    ];
    let sent = last(&reads.concat());
    assert_eq!(texts(&sent), [place(100, "the output of `cat src/order.rs`", 1, 100)]);
    // Without the first, nothing shows the lines the second one named a place for.
    let mut session = Session::default();
    send(&mut session, &items, &options());
    let without = send(&mut session, &items[2..], &options());
    assert_eq!(without[1], items[3]);
    assert_eq!(texts(&without[3]), expected);
}

#[test]
fn every_request_sends_the_same_bytes() {
    let file = order(1, 200);
    let edited = file.replace("self.lines[90].price", "self.lines[90].net");
    let mut items = twice().to_vec();
    items.extend([command("c", "cat src/order.rs"), output("c", &file)]);
    items.extend(patch("p"));
    items.extend([command("d", "cat src/order.rs"), output("d", &edited)]);
    // What one engine sends, one item more in each request.
    let opts = options();
    let mut session = Session::default();
    let mut sent = Vec::new();
    for end in 1..=items.len() {
        let now = send(&mut session, &items[..end], &opts);
        assert_eq!(now[..end - 1], sent);
        sent = now;
    }
    let changed = (0..items.len()).filter(|at| sent[*at] != items[*at]);
    assert_eq!(changed.collect::<Vec<_>>(), [3, 5, 9]);
    let stats = session.saved.by_rule["repeat_lines"];
    assert_eq!(stats.items, 3);

    // Whatever the settings say by then, and in the request for a compaction's summary.
    let mut off = opts.clone();
    off.rules.set(RuleId::RepeatLines, Mode::Off);
    let summary = Options {
        asked: Asked::Summary,
        inject_context: false,
        ..opts.clone()
    };
    let ask = json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Write a summary of the work so far." }] });
    let asked = [&items[..], &[ask]].concat();
    for opts in [
        &off,
        &Options {
            holdout: true,
            ..opts.clone()
        },
        &Options {
            shorten_outputs: false,
            ..opts.clone()
        },
    ] {
        assert_eq!(send(&mut session, &items, opts), sent);
        assert_eq!(send(&mut restarted(&session), &items, opts), sent);
    }
    assert_eq!(send(&mut session, &asked, &summary)[..items.len()], sent);
    assert_eq!(send(&mut restarted(&session), &asked, &summary)[..items.len()], sent);
    // In a copy, and in a copy of one that was restarted. Counted once.
    let mut again = restarted(&session);
    assert_eq!(send(&mut again, &items, &opts), sent);
    assert_eq!(again.new_changes(), 0);
    assert!(!again.saved.by_rule.contains_key("repeat_lines"));
    for from in [&session, &again] {
        let mut copy = from.for_copy(items.len() + 1);
        assert_eq!(send(&mut copy, &items, &opts), sent);
        copy.keep_used();
        assert_eq!(send(&mut copy, &items, &opts), sent);
        assert_eq!(send(&mut restarted(&copy), &items, &opts), sent);
        assert!(!copy.saved.by_rule.contains_key("repeat_lines"));
    }
    assert_eq!(session.saved.by_rule["repeat_lines"], stats);
}

#[test]
fn after_a_compaction_the_lines_are_there_again() {
    let items = twice();
    let mut session = Session::default();
    let opts = options();
    assert_ne!(send(&mut session, &items, &opts)[3], items[3]);
    // Codex keeps the last call only, or the same text is printed for the first time again.
    let printed_again = [script("c", &parts("'1,125'")), printed("c", &[&order(1, 125)])];
    for after in [&items[2..], &printed_again] {
        assert_eq!(send(&mut session, after, &opts), after);
        assert_eq!(send(&mut restarted(&session), after, &opts), after);
    }
    // Behind it, a second copy has a place again.
    let more = [&printed_again[..], &items[2..]].concat();
    let sent = send(&mut session, &more, &opts);
    assert_eq!(texts(&sent[3])[0], place(125, "an earlier output", 1, 125));
    assert_eq!(send(&mut restarted(&session), &more, &opts), sent);
}

#[test]
fn what_an_older_version_sent_whole_stays_whole() {
    let items = twice();
    let mut before = options();
    before.rules.set(RuleId::RepeatLines, Mode::Off);
    let mut session = Session::default();
    assert_eq!(send(&mut session, &items, &before), items);
    // A new output is one for the rule, and what was sent before is its place.
    let more = [
        &items[..],
        &[script("c", &parts("'5,150'")), printed("c", &[&order(5, 150)])],
    ]
    .concat();
    for mut session in [restarted(&session), session] {
        let sent = send(&mut session, &more, &options());
        assert_eq!(sent[..4], items);
        assert_eq!(texts(&sent[5]), [place(146, "an earlier output", 5, 150)]);
    }
}

#[test]
fn asked_for_again_it_goes_out_whole() {
    let opts = options();
    let first = [command("a", "cat src/order.rs"), output("a", &order(1, 160))];
    let read = |id: &str, cmd: &str| [command(id, cmd), output(id, &order(1, 125))];
    let head = "head -n 125 src/order.rs";
    let more = [
        command("y", "git status"),
        output("y", "clean"),
        command("z", "git log -1"),
        output("z", "one"),
    ];
    for [once, again] in [
        [read("b", head), read("c", head)],
        [read("b", head), read("c", &format!("ARGUS_RAW=1 {head}"))],
        [
            [script("b", &parts("'1,125'")), printed("b", &[&order(1, 125)])],
            [script("c", &parts("'1,125'")), printed("c", &[&order(1, 125)])],
        ],
    ] {
        let mut session = Session::default();
        let items = [&first[..], &once, &again].concat();
        let sent = send(&mut session, &items, &opts);
        assert_ne!(sent[3], items[3]);
        assert_eq!(sent[5], items[5]);
        assert_eq!(send(&mut restarted(&session), &items, &opts), sent);
        send(&mut session, &[&items[..], &more].concat(), &opts);
        let stats = &session.saved.by_rule["repeat_lines"];
        assert_eq!((stats.items, stats.judged, stats.recovered), (1, 1, 1), "{}", items[4]);

        // After an edit it is another output, and nobody missed anything.
        let mut session = Session::default();
        let items = [&first[..], &once, &patch("p"), &again, &more].concat();
        let sent = send(&mut session, &items, &opts);
        let raw = items[6].to_string().contains("ARGUS_RAW");
        assert_eq!(sent[7] == items[7], raw);
        let stats = &session.saved.by_rule["repeat_lines"];
        assert_eq!(stats.recovered, u64::from(raw));
    }
    // Asked for whole at once.
    for again in [
        read("b", "ARGUS_RAW=1 head -n 125 src/order.rs"),
        [
            script("b", &parts("'1,125'").replace("`sed", "`ARGUS_RAW=1 sed")),
            printed("b", &[&order(1, 125)]),
        ],
    ] {
        assert_eq!(last(&[&first[..], &again].concat()), again[1]);
    }
    // The lines that were left out are read by another command.
    let mut session = Session::default();
    let lines = [
        command("c", "sed -n '40,60p' src/order.rs"),
        output("c", &order(40, 60)),
    ];
    send(
        &mut session,
        &[&first[..], &read("b", head), &lines, &more].concat(),
        &opts,
    );
    assert_eq!(session.saved.by_rule["repeat_lines"].recovered, 1);
}

#[test]
fn one_part_asked_for_again_leaves_the_other_as_it_was() {
    let found: String = (0..150)
        .map(|n| {
            format!(
                "src/module_{:02}/handlers.py:{}:        result_{n} = self.store.load(payload, {n})\n",
                n / 8,
                n * 3 + 1
            )
        })
        .collect();
    let first = [script("a", &parts("'1,160'")), printed("a", &[&order(1, 160)])];
    let all = "for (const cmd of cmds) { const r = await tools.exec_command({cmd}); text(r.output); }";
    let both = |id: &str| [script(id, all), printed(id, &[&found, &order(1, 125)])];
    let items = [&first[..], &both("b"), &both("c")].concat();
    let mut session = Session::default();
    let opts = options();
    let sent = send(&mut session, &items, &opts);
    // The search is short both times. The lines were left out, and the same script asks for them.
    let capped = texts(&sent[3])[0].to_string();
    assert!(capped.len() < found.len() / 2, "{capped}");
    assert_eq!(texts(&sent[3])[1], place(125, "an earlier output", 1, 125));
    assert_eq!(texts(&sent[5]), [&capped, &order(1, 125)]);
    for mut again in [restarted(&session), session] {
        assert_eq!(send(&mut again, &items, &opts), sent);
        assert_eq!(send(&mut again, &items, &opts), sent);
    }
}

#[test]
fn a_tool_that_gives_the_lines_first_does_not_make_them_whole_for_a_command() {
    let first = [script("a", &parts("'1,160'")), printed("a", &[&order(1, 160)])];
    let read = |id: &str, of: &str| [script(id, &parts(of)), printed(id, &[&order(1, 125)])];
    let tool = [
        json!({ "type": "function_call", "call_id": "t", "name": "read_file", "arguments": "{\"path\":\"src/order.rs\"}" }),
        json!({ "type": "function_call_output", "call_id": "t", "output": order(1, 125) }),
    ];
    let mut session = Session::default();
    let opts = options();
    send(&mut session, &[&first[..], &read("b", "'1,125'")].concat(), &opts);
    // The user goes back to an earlier message, and the work takes another way.
    let items = [&first[..], &tool, &read("c", "'1,60', '61,125'")].concat();
    let sent = send(&mut session, &items, &opts);
    assert_eq!(sent[..5], items[..5]);
    assert_eq!(texts(&sent[5]), [place(125, "an earlier output", 1, 125)]);
    for mut again in [restarted(&session), session] {
        assert_eq!(send(&mut again, &items, &opts), sent);
    }
}

#[test]
fn held_out_off_or_in_shadow_nothing_changes() {
    let items = twice();
    let with = |mode| {
        let mut opts = options();
        opts.rules.set(RuleId::RepeatLines, mode);
        opts
    };
    let held_out = Options {
        holdout: true,
        ..options()
    };
    for (opts, counted) in [(with(Mode::Off), 0), (with(Mode::Shadow), 1), (held_out, 1)] {
        let mut session = Session::default();
        assert_eq!(send(&mut session, &items, &opts), items);
        assert_eq!(session.new_changes(), 0);
        let stats = session.saved.by_rule.get("repeat_lines").cloned().unwrap_or_default();
        assert_eq!((stats.items, stats.shadow_items), (0, counted));
        // It stays as it was sent when the rule is on.
        assert_eq!(send(&mut session, &items, &options()), items);
        assert_eq!(send(&mut restarted(&session), &items, &options()), items);
    }
}

#[test]
fn what_no_command_printed_stays_whole() {
    let first = [script("a", &parts("'1,160'")), printed("a", &[&order(1, 160)])];
    let tool = |name: &str| {
        [
            json!({ "type": "function_call", "call_id": "t", "name": name, "arguments": "{}" }),
            json!({ "type": "function_call_output", "call_id": "t", "output": order(1, 125) }),
        ]
    };
    let mut in_a_server = tool("evidence_pack");
    in_a_server[0]["namespace"] = json!("mcp__local_graph__");
    let mut edits = patch("t");
    edits[1]["output"] = json!(order(1, 125));
    for again in [
        in_a_server,
        tool("read_file"),
        edits,
        [
            script("t", "text(await tools.mcp__local_graph__evidence_pack({}))"),
            printed("t", &[&order(1, 125)]),
        ],
    ] {
        assert_eq!(last(&[&first[..], &again].concat()), again[1]);
        // Nor is it a place for what commands print later.
        assert_eq!(last(&[&again[..], &first].concat()), first[1]);
    }
}

#[test]
fn a_refused_request_goes_out_whole_once_more() {
    let items = twice();
    let mut session = Session::default();
    let opts = options();
    send(&mut session, &items[..2], &opts);
    assert_ne!(send(&mut session, &items, &opts), items);
    assert_eq!(session.new_changes(), 1);
    session.revert_new();
    let (sent, seen) = request(&mut session, &items, &opts);
    assert_eq!((sent, seen.removed_present), (items.to_vec(), 0));
    assert_eq!(session.new_changes(), 0);
    assert!(!session.saved.by_rule.contains_key("repeat_lines"));
    assert_eq!(send(&mut restarted(&session), &items, &opts), items);
}

#[test]
fn a_refusal_leaves_the_same_text_further_up_as_it_went_out_before() {
    let read = |id: &str, of: &str| [script(id, &parts(of)), printed(id, &[&order(1, 125)])];
    let first = [script("a", &parts("'1,160'")), printed("a", &[&order(1, 160)])];
    let items = [&first[..], &read("b", "'1,125'"), &read("c", "'1,60', '61,125'")].concat();
    let mut session = Session::default();
    let opts = options();
    let before = send(&mut session, &items[..4], &opts);
    let gone = place(125, "an earlier output", 1, 125);
    assert_eq!(texts(&before[3]), [&gone]);
    assert_eq!(texts(&send(&mut session, &items, &opts)[5]), [&gone]);
    assert_eq!(session.new_changes(), 1);
    session.revert_new();
    let sent = send(&mut session, &items, &opts);
    assert_eq!((&sent[..4], &sent[5]), (&before[..], &items[5]));
    assert_eq!(session.new_changes(), 0);
    assert_eq!(session.saved.by_rule["repeat_lines"].items, 1);
    // From then on, also after a restart and in a copy.
    let mut copy = session.for_copy(items.len() + 1);
    assert_eq!(send(&mut copy, &items, &opts), sent);
    copy.keep_used();
    for mut later in [restarted(&copy), copy, restarted(&session), session] {
        assert_eq!(send(&mut later, &items, &opts), sent);
    }
}

#[test]
fn a_copy_knows_what_stays_whole_for_a_tool_that_takes_no_command() {
    let run: String = (0..900)
        .map(|n| format!("\x1b[32m[{n}/900]\x1b[0m Packing order_{n}.bin from {} parts\n", n % 17))
        .collect();
    let build = "for (const cmd of ['./plant build']) { const r = await tools.exec_command({cmd}); text(r.output); }";
    let of_a_script = [script("a", build), printed("a", &[&run])];
    let of_a_tool = [
        json!({ "type": "function_call", "call_id": "t", "name": "read_file", "arguments": "{\"path\":\"build.log\"}" }),
        json!({ "type": "function_call_output", "call_id": "t", "output": run }),
    ];
    let mut session = Session::default();
    let opts = options();
    let cut = send(&mut session, &of_a_script, &opts).pop().unwrap();
    assert!(texts(&cut)[0].contains(" left out ("), "{cut}");
    // A compaction takes the script, and the tool gives the same text.
    assert_eq!(send(&mut session, &of_a_tool, &opts), of_a_tool);
    for from in [restarted(&session), session] {
        let mut copy = from.for_copy(of_a_tool.len() + 1);
        assert_eq!(send(&mut copy, &of_a_tool, &opts), of_a_tool);
        copy.keep_used();
        assert_eq!(send(&mut copy, &of_a_tool, &opts), of_a_tool);
        assert_eq!(send(&mut restarted(&copy), &of_a_tool, &opts), of_a_tool);
    }
}
