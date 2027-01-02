//! The agent as a whole: scripted answers of a stand-in provider, tools over a few files in
//! memory, and a real database.

use super::*;
use crate::tests::messages::{self, claude, tool_use, CLAUDE};
use crate::tests::support::{call, repository, say, think, turn, Got, Lab, Setup, Turn, MODEL};
use argus_providers::{Near, Nearby, ProviderId, Use};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

/// Files in memory. `run_command` takes as long as its `ms` says.
#[derive(Default)]
struct Files {
    files: Mutex<BTreeMap<String, String>>,
    calls: Mutex<Vec<String>>,
    busy: AtomicUsize,
    most: AtomicUsize,
}

impl Files {
    fn of(files: &[(&str, String)]) -> Files {
        let files = files.iter().map(|(path, text)| (path.to_string(), text.clone()));
        Files {
            files: Mutex::new(files.collect()),
            ..Files::default()
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

fn numbered(path: &str, text: &str, from: usize, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let rows = all.iter().enumerate().skip(from - 1).take(lines);
    let rows: String = rows.map(|(at, line)| format!("{}\t{line}\n", at + 1)).collect();
    format!("{path}, {} lines:\n{rows}", all.len())
}

impl Bench for Files {
    fn tools(&self) -> Vec<Value> {
        let names = ["read_file", "search_text", "edit_file", "run_command"];
        let tool = |name| json!({ "name": name, "description": "A tool.", "inputSchema": { "type": "object" } });
        names.map(tool).to_vec()
    }

    fn call(&self, tool: &str, args: &Value, stop: &AtomicBool) -> Result<String, String> {
        let busy = self.busy.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(busy, Ordering::SeqCst);
        self.calls.lock().unwrap().push(format!("{tool} {args}"));
        std::thread::sleep(Duration::from_millis(20));
        let word = |name: &str| args[name].as_str().unwrap_or("").to_string();
        let answer = match tool {
            "read_file" => match self.files.lock().unwrap().get(&word("path")) {
                Some(text) => {
                    let from = args["from"].as_u64().unwrap_or(1) as usize;
                    let lines = args["lines"].as_u64().unwrap_or(2_000) as usize;
                    Ok(numbered(&word("path"), text, from, lines))
                }
                None => Err(format!("There is no file {}.", word("path"))),
            },
            "edit_file" => {
                let mut files = self.files.lock().unwrap();
                let text = files.get_mut(&word("path")).unwrap();
                *text = text.replace(&word("old"), &word("new"));
                Ok("Changed.".to_string())
            }
            "run_command" => {
                let until = Instant::now() + Duration::from_millis(args["ms"].as_u64().unwrap_or(0));
                while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                match stop.load(Ordering::SeqCst) {
                    true => Err("The command was stopped.".to_string()),
                    false => Ok("test result: ok".to_string()),
                }
            }
            "search_text" => panic!("a fault in a tool"),
            _ => unreachable!("{tool}"),
        };
        self.busy.fetch_sub(1, Ordering::SeqCst);
        answer
    }

    fn changes(&self, tool: &str) -> bool {
        matches!(tool, "edit_file" | "run_command")
    }

    fn shown(&self, tool: &str, args: &Value) -> (String, String) {
        (tool.to_string(), args["path"].as_str().unwrap_or("").to_string())
    }
}

fn long(name: &str) -> String {
    (1..=80)
        .map(|n| format!("let {name}_{n} = compute({n}, \"some words\");\n"))
        .collect()
}

fn files() -> Files {
    Files::of(&[("src/a.rs", long("a")), ("src/b.rs", long("b"))])
}

/// The two providers, each with its stand-in: what it is called, and how it says things.
#[derive(Clone, Copy, PartialEq)]
enum Api {
    Openai,
    Anthropic,
}

const BOTH: [Api; 2] = [Api::Openai, Api::Anthropic];

impl Api {
    /// An answer with a thought, a text where there is one, and calls.
    fn turn(self, text: &str, calls: Vec<Value>) -> Turn {
        match self {
            Api::Openai => {
                let said = (!text.is_empty()).then(|| say(text));
                turn([think("Thinking.")].into_iter().chain(said).chain(calls).collect())
            }
            Api::Anthropic => {
                let said = (!text.is_empty()).then(|| messages::text(text));
                let calls = calls.into_iter().map(tool_use);
                let blocks: Vec<Value> = [messages::thinking("Thinking.")]
                    .into_iter()
                    .chain(said)
                    .chain(calls)
                    .collect();
                messages::turn(&blocks)
            }
        }
    }

    fn pick(self, lab: &Lab) -> Use {
        let (provider, model) = match self {
            Api::Openai => (ProviderId::Openai, MODEL),
            Api::Anthropic => {
                claude(lab);
                (ProviderId::Anthropic, CLAUDE)
            }
        };
        Use {
            provider,
            model: model.to_string(),
            effort: "high".to_string(),
        }
    }

    /// The outputs of tools in a request, in order.
    fn outputs(self, got: &Got) -> Vec<String> {
        match self {
            Api::Openai => got.outputs(),
            Api::Anthropic => {
                let results = messages::results(got).into_iter();
                results
                    .map(|result| result["content"].as_str().unwrap().to_string())
                    .collect()
            }
        }
    }

    /// The conversation in a request.
    fn history(self, got: &Got) -> Vec<Value> {
        match self {
            Api::Openai => got.json()["input"].as_array().unwrap().clone(),
            Api::Anthropic => messages::history(got),
        }
    }
}

struct Run {
    lab: Lab,
    pick: Use,
}

impl Run {
    fn new(api: Api, turns: Vec<Turn>) -> Run {
        let repo = repository(&[("README.md", "Hello\n")]);
        let lab = Setup::of(repo.path()).lab(turns);
        let pick = api.pick(&lab);
        Run { lab, pick }
    }

    fn ask(&self, prompt: &str, thread: Option<&str>) -> WorkAsk {
        WorkAsk {
            pick: self.pick.clone(),
            prompt: prompt.to_string(),
            thread: thread.map(str::to_string),
            limit: Duration::from_secs(600),
            cancel: Arc::default(),
        }
    }

    fn work(&self, ask: WorkAsk, bench: &Files) -> (Worked, Vec<Heard>) {
        let mut heard = Vec::new();
        let worked = work(&*self.lab.host, ask, bench, &mut |one| heard.push(one));
        (worked, heard)
    }

    fn does(&self, prompt: &str, thread: Option<&str>, bench: &Files) -> Worked {
        self.work(self.ask(prompt, thread), bench).0
    }

    /// The conversation as if its last request were `seconds` ago and had read `size` tokens.
    fn ages(&self, thread: &str, seconds: i64, size: u64) {
        let store = self.lab.host.store();
        let mut record = store.get_record("work", thread).unwrap().unwrap();
        let mut about: Value = serde_json::from_str(&record.data).unwrap();
        about["last_at"] = (about["last_at"].as_i64().unwrap() - seconds).into();
        about["size"] = size.into();
        record.data = about.to_string();
        store.put_records(&[record]).unwrap();
    }
}

fn read(path: &str) -> Value {
    call("read_file", json!({ "path": path }))
}

#[test]
fn a_task_is_done_call_by_call_and_every_request_begins_with_the_one_before() {
    for api in BOTH {
        let edit = json!({ "path": "src/a.rs", "old": "let a_7 = compute(7,", "new": "let a_7 = compute(8," });
        let run = Run::new(
            api,
            vec![
                api.turn("I read the two files.", vec![read("src/a.rs"), read("src/b.rs")]),
                api.turn("", vec![call("edit_file", edit), call("run_command", json!({}))]),
                api.turn("Done: src/a.rs:7.", Vec::new()),
            ],
        );
        let bench = files();
        let (worked, heard) = run.work(run.ask("Change line 7.", None), &bench);
        assert_eq!((worked.end, worked.why), (WorkEnd::Answered, None));
        assert_eq!(worked.answer.as_deref(), Some("Done: src/a.rs:7."));
        assert_eq!((worked.requests, worked.tokens.total()), (3, 3 * 1_050));
        assert!(bench.files.lock().unwrap()["src/a.rs"].contains("let a_7 = compute(8,"));
        // The two reads ran beside each other, the change and the command did not.
        assert_eq!(bench.most.load(Ordering::SeqCst), 2);
        let names: Vec<String> = bench
            .calls()
            .iter()
            .map(|call| call.split(' ').next().unwrap().into())
            .collect();
        assert_eq!(names, ["read_file", "read_file", "edit_file", "run_command"]);

        let got = run.lab.provider.got();
        assert_eq!(got.len(), 3);
        for pair in got.windows(2) {
            let (before, after) = (api.history(&pair[0]), api.history(&pair[1]));
            assert_eq!(json!(after[..before.len()]).to_string(), json!(before).to_string());
            let (one, two) = (pair[0].json(), pair[1].json());
            for part in ["system", "instructions", "tools", "prompt_cache_key", "model"] {
                assert_eq!(one[part].to_string(), two[part].to_string(), "{part}");
            }
        }
        let outputs = api.outputs(&got[2]);
        assert_eq!(outputs.len(), 4);
        assert!(outputs[0].starts_with("src/a.rs, 80 lines:\n1\tlet a_1") && outputs[1].starts_with("src/b.rs"));
        assert_eq!(outputs[3], "test result: ok");

        // What the people see: each step when it begins and when it has ended, and the texts.
        let steps: Vec<&Heard> = heard.iter().filter(|one| matches!(one, Heard::Tool { .. })).collect();
        assert_eq!(steps.len(), 8);
        assert!(matches!(steps[0], Heard::Tool { id, name, args, output: None, .. }
            if id == "c1" && name == "read_file" && args == "src/a.rs"));
        assert!(matches!(steps[7], Heard::Tool { id, output: Some(out), ok: true, .. }
            if id == "c4" && out == "test result: ok"));
        let said = |wanted: &str| {
            let is = |one: &Heard| matches!(one, Heard::Text { text, .. } if text == wanted);
            heard.iter().any(is)
        };
        assert!(said("I read the two files.") && said("Done: src/a.rs:7."));
        assert!(heard
            .iter()
            .any(|one| matches!(one, Heard::Reasoning { text, .. } if text == "Thinking.")));
    }
}

#[test]
fn the_cache_is_marked_at_the_end_of_this_request_and_of_the_one_before() {
    let api = Api::Anthropic;
    let calls: Vec<Value> = (0..12).map(|_| read("src/a.rs")).collect();
    let run = Run::new(
        api,
        vec![
            api.turn("", calls),
            api.turn("Read.", Vec::new()),
            api.turn("Yes.", Vec::new()),
        ],
    );
    let first = run.does("Read it.", None, &files());
    run.does("And now?", first.thread.as_deref(), &files());
    let marks = |got: &Got| -> Vec<usize> {
        let body = got.json();
        assert!(body["system"][0].get("cache_control").is_some());
        let messages = body["messages"].as_array().unwrap().clone();
        let marked = |message: &Value| {
            let blocks = message["content"].as_array().unwrap();
            let marked = blocks
                .iter()
                .filter(|block| block.get("cache_control").is_some())
                .count();
            assert!(marked == 0 || blocks.last().unwrap().get("cache_control").is_some());
            marked == 1
        };
        (0..messages.len()).filter(|at| marked(&messages[*at])).collect()
    };
    let got = run.lab.provider.got();
    assert_eq!(marks(&got[0]), [0]);
    assert_eq!(marks(&got[1]), [0, 2]);
    assert_eq!(marks(&got[2]), [2, 4]);
    // The other API finds what it has by itself, in the place the key leads to.
    let run = Run::new(Api::Openai, vec![Api::Openai.turn("Yes.", Vec::new())]);
    let worked = run.does("Read it.", None, &files());
    assert_eq!(
        run.lab.provider.got()[0].json()["prompt_cache_key"],
        json!(worked.thread.unwrap())
    );
}

#[test]
fn what_the_model_has_is_not_given_to_it_again() {
    for api in BOTH {
        let part = call("read_file", json!({ "path": "src/a.rs", "from": 10, "lines": 30 }));
        let edit = json!({ "path": "src/a.rs", "old": "a_12 =", "new": "a_12 : u8 =" });
        let run = Run::new(
            api,
            vec![
                api.turn("", vec![read("src/a.rs")]),
                api.turn("", vec![part.clone()]),
                api.turn("", vec![call("edit_file", edit)]),
                api.turn("", vec![part]),
                api.turn("Done.", Vec::new()),
                api.turn("", vec![read("src/b.rs"), read("src/a.rs")]),
                api.turn("Done again.", Vec::new()),
            ],
        );
        let bench = files();
        let worked = run.does("Look.", None, &bench);
        let got = run.lab.provider.got();
        let outputs = api.outputs(got.last().unwrap());
        assert_eq!(
            outputs[1],
            "[Argus] You have lines 10 to 39 of src/a.rs above already, and they have not changed."
        );
        // After the edit they are not the same any more.
        assert!(outputs[3].contains("12\tlet a_12 : u8 ="), "{}", outputs[3]);
        // The next turn of the conversation knows it too. It had all lines of this file, those
        // after the edit from a later look.
        run.does("Look again.", worked.thread.as_deref(), &bench);
        let outputs = api.outputs(run.lab.provider.got().last().unwrap());
        assert!(outputs[4].starts_with("src/b.rs, 80 lines"));
        assert!(
            outputs[5].starts_with("[Argus] You have lines 1 to 80 of src/a.rs"),
            "{}",
            outputs[5]
        );
    }
}

#[test]
fn a_conversation_goes_on_while_the_provider_has_it_and_is_over_after_that() {
    for api in BOTH {
        let answers = (0..4).map(|n| api.turn(&format!("Answer {n}."), Vec::new())).collect();
        let run = Run::new(api, answers);
        let bench = files();
        let first = run.does("One.", None, &bench);
        let thread = first.thread.clone().unwrap();
        run.ages(&thread, 200, 90_000);
        let second = run.does("Two.", Some(&thread), &bench);
        assert_eq!((second.thread.as_ref(), second.thread_lost), (Some(&thread), false));
        let history = api.history(run.lab.provider.got().last().unwrap());
        let text = json!(history).to_string();
        assert!(text.contains("One.") && text.contains("Answer 0.") && text.contains("Two."));
        // A small one goes on however long it has been.
        run.ages(&thread, 5_000, 9_000);
        assert!(!run.does("Three.", Some(&thread), &bench).thread_lost);
        // A large one is over once the cache has most likely dropped it.
        run.ages(&thread, 5_000, 90_000);
        let asked = run.lab.provider.got().len();
        let (over, heard) = run.work(run.ask("Four.", Some(&thread)), &bench);
        assert!(over.thread_lost && over.thread.is_none() && heard.is_empty());
        assert_eq!((over.end, over.requests), (WorkEnd::Failed, 0));
        assert_eq!(run.lab.provider.got().len(), asked);
        // Nothing of it is left behind, and it stays over.
        assert!(!run.lab.home.store().get_record("work", &thread).unwrap().is_some());
        assert!(run
            .lab
            .home
            .store()
            .list_records("work_item", &thread, i64::MIN)
            .unwrap()
            .is_empty());
        assert!(run.does("Five.", Some(&thread), &bench).thread_lost);
        assert!(run.does("Five.", Some("a-0000000000000000"), &bench).thread_lost);
        // One that is told from the beginning has another name.
        let anew = run.does("Four, from the beginning.", None, &bench);
        assert!(anew.thread.is_some_and(|new| new != thread));
    }
}

#[test]
fn another_provider_begins_anew_and_another_model_of_the_same_goes_on_while_it_is_small() {
    let run = Run::new(
        Api::Openai,
        (0..3).map(|_| Api::Openai.turn("Yes.", Vec::new())).collect(),
    );
    let bench = files();
    let thread = run.does("One.", None, &bench).thread.unwrap();
    let mut other = run.ask("Two.", Some(&thread));
    other.pick.model = "another-model".into();
    assert!(!run.work(other.clone(), &bench).0.thread_lost);
    run.ages(&thread, 0, 90_000);
    other.pick.model = MODEL.into();
    assert!(run.work(other, &bench).0.thread_lost);
    let thread = run.does("One.", None, &bench).thread.unwrap();
    let mut other = run.ask("Two.", Some(&thread));
    other.pick = Api::Anthropic.pick(&run.lab);
    assert!(run.work(other, &bench).0.thread_lost);
}

#[test]
fn a_turn_ends_when_it_is_stopped_and_when_its_time_is_over() {
    for api in BOTH {
        let slow = || vec![call("run_command", json!({ "ms": 30_000 })), read("src/a.rs")];
        let run = Run::new(
            api,
            vec![api.turn("", slow()), api.turn("", slow()), api.turn("On.", Vec::new())],
        );
        let bench = files();
        let ask = run.ask("Run it.", None);
        let cancel = ask.cancel.clone();
        let since = Instant::now();
        let stops = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            cancel.store(true, Ordering::SeqCst);
        });
        let (stopped, _) = run.work(ask, &bench);
        stops.join().unwrap();
        assert_eq!(
            (stopped.end, stopped.why.as_deref()),
            (WorkEnd::Stopped, Some("It was stopped."))
        );
        assert!(since.elapsed() < Duration::from_secs(10));
        assert_eq!(bench.calls().len(), 1, "the read did not begin");

        let mut ask = run.ask("Run it again.", stopped.thread.as_deref());
        ask.limit = Duration::from_millis(600);
        let (late, _) = run.work(ask, &bench);
        assert_eq!(
            (late.end, late.why.as_deref()),
            (WorkEnd::TimedOut, Some("It took too long."))
        );
        // The conversation is whole: each call has an answer, and it goes on.
        let on = run.does("Go on.", late.thread.as_deref(), &bench);
        assert_eq!(on.answer.as_deref(), Some("On."));
        let outputs = api.outputs(run.lab.provider.got().last().unwrap());
        assert_eq!(outputs.len(), 4);
        assert_eq!(outputs[0], "Error: The command was stopped.");
        assert_eq!(outputs[1], "Error: It was stopped before this call began.");
    }
}

#[test]
fn a_call_that_fails_tells_the_model_why() {
    for api in BOTH {
        let mut wrong = vec![
            read("src/none.rs"),
            call("delete_everything", json!({})),
            call("search_text", json!({ "text": "a" })),
            read("src/a.rs"),
        ];
        if api == Api::Openai {
            let mut half = read("src/a.rs");
            half["arguments"] = "{\"path\": \"src/a".into();
            wrong.push(half);
        }
        let run = Run::new(api, vec![api.turn("", wrong), api.turn("Done.", Vec::new())]);
        let worked = run.does("Look.", None, &files());
        assert_eq!(worked.answer.as_deref(), Some("Done."));
        let outputs = api.outputs(&run.lab.provider.got()[1]);
        assert_eq!(outputs[0], "Error: There is no file src/none.rs.");
        assert_eq!(outputs[1], "Error: There is no tool called `delete_everything`.");
        assert_eq!(outputs[2], "Error: The tool failed unexpectedly.");
        assert!(outputs[3].starts_with("src/a.rs, 80 lines"));
        if api == Api::Openai {
            assert!(outputs[4].starts_with("Error: the arguments are not JSON"));
        }
    }
}

#[test]
fn old_outputs_go_all_at_once_when_a_request_has_grown_long() {
    for api in BOTH {
        let big = |name: &str| long(name).repeat(14);
        let bench = Files::of(&["a", "b", "c", "d"].map(|name| (name, big(name))));
        let long_turn = |calls: Vec<Value>| match api {
            Api::Openai => Turn::Items(calls, [130_000, 100_000, 50]),
            Api::Anthropic => {
                let calls: Vec<Value> = calls.into_iter().map(tool_use).collect();
                let usage = json!({ "output_tokens": 50 });
                let end = messages::end(json!({ "stop_reason": "tool_use" }), usage);
                Turn::Stream(messages::begin(CLAUDE, [0, 30_000, 100_000]) + &messages::blocks_of(&calls) + &end)
            }
        };
        let run = Run::new(
            api,
            vec![
                api.turn("", vec![read("a"), read("b")]),
                api.turn("", vec![read("c")]),
                long_turn(vec![read("d")]),
                api.turn("", vec![read("b"), read("c")]),
                api.turn("Done.", Vec::new()),
            ],
        );
        let worked = run.does("Look.", None, &bench);
        assert_eq!(worked.answer.as_deref(), Some("Done."));
        let got = run.lab.provider.got();
        // What the model had not read yet when the request was long is there, and so is as
        // much before it as stays.
        match api {
            Api::Openai => {
                let outputs = api.outputs(&got[3]);
                let starts = [
                    "[Argus] This output was cut",
                    "[Argus] This output was cut",
                    "c, 1120 ",
                    "d, 1120 ",
                ];
                for (output, start) in outputs.iter().zip(starts) {
                    assert!(output.starts_with(start), "{}", &output[..60]);
                }
            }
            Api::Anthropic => {
                let edit = &got[3].json()["context_management"]["edits"][0];
                assert_eq!(edit["keep"], json!({ "type": "tool_uses", "value": 2 }));
                assert!(got[2].json().get("context_management").is_none());
            }
        }
        // What is gone is given again when it is asked for, what is there is not.
        let outputs = api.outputs(&got[4]);
        assert!(outputs[4].starts_with("b, 1120 lines"), "{}", &outputs[4][..60]);
        assert!(
            outputs[5].starts_with("[Argus] You have lines 1 to 1120 of c"),
            "{}",
            &outputs[5][..60]
        );
    }
}

/// A model on this computer with a small window, which answers where the lab's provider does.
struct Here(String);

impl Nearby for Here {
    fn models(&self) -> Vec<Near> {
        vec![Near {
            model: argus_providers::Model {
                id: "local/small".into(),
                name: "Small".into(),
                effort: String::new(),
                efforts: Vec::new(),
            },
            window: 12_288,
        }]
    }

    fn address(&self) -> Option<String> {
        Some(self.0.clone())
    }
}

#[test]
fn a_small_window_is_never_filled_by_what_was_read_and_no_limit_of_tokens_ends_it() {
    let big = |name: &str| long(name).repeat(3);
    let bench = Files::of(&["a", "b", "c", "d"].map(|name| (name, big(name))));
    let read_at = |name: &str, size: i64| Turn::Items(vec![read(name)], [size, 0, 50]);
    let turns = vec![
        read_at("a", 2_000),
        read_at("b", 5_000),
        read_at("c", 8_000),
        read_at("d", 9_000),
        Api::Openai.turn("Done.", Vec::new()),
    ];
    let mut run = Run::new(Api::Openai, turns);
    let address = run.lab.provider.base_url.strip_suffix("/v1").unwrap().to_string();
    run.lab.host.providers().set_nearby(Here(address));
    run.pick = Use {
        provider: ProviderId::Codex,
        model: "local/small".into(),
        effort: String::new(),
    };
    // A limit that a provider's model would reach with the third request.
    run.lab.post("reviewer", json!({ "max_tokens": 10_000 }));
    let worked = run.does("Look.", None, &bench);
    assert_eq!((worked.answer.as_deref(), worked.why.as_deref()), (Some("Done."), None));
    let got = run.lab.provider.got();
    assert_eq!(got.len(), 5);
    for (n, one) in got.iter().enumerate() {
        assert_eq!(one.json()["model"], "local/small");
        let outputs = one.outputs();
        // An output that is longer than its part of the window says so.
        if let Some(last) = outputs.last() {
            assert!(last.contains("characters more are left out."), "{n}: {last}");
        }
        let size: usize = outputs.iter().map(String::len).sum();
        assert!(size < 3 * 12_288 * 3 / 4, "request {n} has {size} bytes of outputs");
    }
    let last = got[4].outputs();
    assert!(last[0].starts_with("[Argus] This output was cut"), "{}", &last[0][..60]);
    assert!(last[3].starts_with("d, "), "{}", &last[3][..60]);
}

#[test]
fn the_model_hears_in_time_that_a_limit_is_near_and_the_turn_ends_at_it() {
    for api in BOTH {
        let turns = (0..40).map(|_| api.turn("", vec![read("src/none.rs")])).collect();
        let run = Run::new(api, turns);
        run.lab.post("reviewer", json!({ "max_tokens": 20_000 }));
        let worked = run.does("Look.", None, &files());
        assert_eq!(worked.end, WorkEnd::Failed);
        assert!(worked.why.unwrap().contains("the limit of 20000 tokens"));
        // Each request takes 1,050 of them.
        assert_eq!(worked.requests, 19);
        let history = json!(api.history(run.lab.provider.got().last().unwrap())).to_string();
        assert_eq!(history.matches("You are close to the limit").count(), 1);
    }
}

#[test]
fn a_model_that_says_nothing_is_asked_once_more() {
    for api in BOTH {
        let run = Run::new(api, vec![api.turn("", Vec::new()), api.turn("Yes.", Vec::new())]);
        assert_eq!(run.does("Look.", None, &files()).answer.as_deref(), Some("Yes."));
        let run = Run::new(api, vec![api.turn("", Vec::new()), api.turn("  ", Vec::new())]);
        let worked = run.does("Look.", None, &files());
        assert_eq!(worked.why.as_deref(), Some("The model gave no answer."));
    }
}

#[test]
fn without_a_key_nothing_is_asked_and_the_reason_never_shows_one() {
    let run = Run::new(
        Api::Openai,
        vec![Turn::Status(401, Vec::new(), "{\"error\":{\"message\":\"no\"}}".into())],
    );
    let mut ask = run.ask("Look.", None);
    ask.pick.provider = ProviderId::Anthropic;
    let (worked, _) = run.work(ask, &files());
    assert_eq!(
        (worked.end, worked.requests, worked.thread_lost),
        (WorkEnd::Failed, 0, false)
    );
    assert!(worked.why.is_some());
    let worked = run.does("Look.", None, &files());
    assert_eq!(worked.end, WorkEnd::Failed);
    assert!(!worked.why.unwrap().contains(crate::tests::support::KEY));
}
