//! A question without a change under review, on both APIs.

use super::messages::{self, claude, results, text, thinking, tool_use};
use super::support::*;
use super::*;
use crate::NoAnswer;
use argus_providers::{Answer, ApiAsk, Heard, Tokens, Use};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn question(lab: &Lab, pick: Value) -> ApiAsk {
    ApiAsk {
        pick: Use::read(&pick).unwrap().unwrap(),
        project_id: "p".into(),
        root: lab.host.projects()[0].root.clone(),
        instructions: "You help with a project.".into(),
        prompt: "Who calls total?".into(),
        cache_key: "argus-issue-7".into(),
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn openai() -> Value {
    json!({ "provider": "openai", "model": MODEL, "effort": "high" })
}

fn ask(lab: &Lab, ask: ApiAsk) -> (anyhow::Result<Answer>, Vec<Heard>) {
    let mut heard = Vec::new();
    let answer = crate::ask(lab.host.as_ref(), ask, &mut |h| heard.push(h));
    (answer, heard)
}

/// What was said last of each id, in the order they began.
fn last(heard: &[Heard]) -> Vec<Heard> {
    let id_of = |h: &Heard| match h {
        Heard::Text { id, .. } | Heard::Reasoning { id, .. } | Heard::Tool { id, .. } => id.clone(),
    };
    let mut seen: Vec<Heard> = Vec::new();
    for h in heard {
        match seen.iter_mut().find(|s| id_of(s) == id_of(h)) {
            Some(s) => *s = h.clone(),
            None => seen.push(h.clone()),
        }
    }
    seen
}

/// The same talk on either API: the model looks, notes a fact, and answers.
fn check(lab: &Lab, pick: Value) {
    let (answer, heard) = ask(lab, question(lab, pick));
    let answer = answer.unwrap();
    assert_eq!(answer.text, "`show` in src/api.rs:2.");
    assert_eq!(
        answer.tokens,
        Tokens {
            input: 2000,
            cached: 1600,
            output: 100,
            reasoning: 20
        }
    );
    let seen = last(&heard);
    assert!(
        matches!(&seen[0], Heard::Reasoning { text, .. } if text == "I look."),
        "{seen:#?}"
    );
    let tools: Vec<(&str, &str, &str, bool)> = seen
        .iter()
        .filter_map(|h| match h {
            Heard::Tool {
                name,
                args,
                output: Some(output),
                ms: Some(_),
                ok,
                ..
            } => Some((name.as_str(), args.as_str(), output.as_str(), *ok)),
            _ => None,
        })
        .collect();
    let names: Vec<&str> = tools.iter().map(|t| t.0).collect();
    assert_eq!(names, ["read_file", "search_code", "list_changes", "retain_memory"]);
    assert_eq!(tools[0].1, "src/api.rs");
    assert!(
        tools[0].2.contains("2|    total(items)") && !tools[0].2.contains("<data"),
        "{}",
        tools[0].2
    );
    assert!(tools[1].2.contains("src/api.rs:2|") && tools[0].3 && tools[1].3);
    assert!(!tools[2].3 && tools[2].2.contains("no tool called"), "{}", tools[2].2);
    assert!(tools[3].3, "{}", tools[3].2);
    // Every step is heard when it starts, then when it ends; a text grows.
    let starts = heard
        .iter()
        .filter(|h| {
            matches!(
                h,
                Heard::Tool {
                    output: None,
                    ms: None,
                    ..
                }
            )
        })
        .count();
    assert_eq!(starts, 4);
    let texts: Vec<&str> = heard
        .iter()
        .filter_map(|h| match h {
            Heard::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts.len() >= 2 && texts.windows(2).all(|t| t[1].starts_with(t[0])),
        "{texts:?}"
    );
    let retained = lab.home.retained.lock().unwrap();
    assert_eq!(retained.last().unwrap().1["source"], "chat");
    assert_eq!(lab.records(), "", "a question is kept by whoever asks");
}

fn calls() -> Vec<Value> {
    vec![
        call("read_file", json!({ "path": "src/api.rs" })),
        call("search_code", json!({ "pattern": "total(" })),
        // A tool of a review: it is not offered, so it is not there.
        call("list_changes", json!({})),
        call(
            "retain_memory",
            json!({ "text": "total is called by show", "kind": "world" }),
        ),
    ]
}

/// A project with a graph and a memory that is empty.
fn with_graph(root: &std::path::Path) -> Setup {
    let mut setup = Setup::of(root);
    setup.roots = vec![setup.projects[0].root.clone()];
    setup.graph = Box::new(|_, tool, _| Ok(format!("answer of {tool}")));
    setup
}

#[test]
fn a_question_is_answered_with_tools_on_openai() {
    let repo = change();
    let mut first = vec![think("I look.")];
    first.extend(calls());
    let lab = with_graph(repo.path()).lab(vec![turn(first), turn(vec![say("`show` in src/api.rs:2.")])]);
    check(&lab, openai());
    let got = lab.provider.got();
    let body = got[0].json();
    assert_eq!(body["prompt_cache_key"], "argus-issue-7");
    assert!(body["instructions"]
        .as_str()
        .unwrap()
        .starts_with("You help with a project."));
    assert_eq!(
        body["input"],
        json!([{ "type": "message", "role": "user",
        "content": [{ "type": "input_text", "text": "Who calls total?" }] }])
    );
    assert!(got[1].body.starts_with(got[0].body.strip_suffix("]}").unwrap()));
    assert!(got[1].outputs()[0].contains("<data "));
}

#[test]
fn a_question_is_answered_with_tools_on_anthropic() {
    let repo = change();
    let mut first = vec![thinking("I look.")];
    first.extend(calls().into_iter().map(tool_use));
    let lab = with_graph(repo.path()).lab(vec![
        messages::turn(&first),
        messages::turn(&[text("`show` in src/api.rs:2.")]),
    ]);
    let pick = claude(&lab);
    check(&lab, pick);
    let got = lab.provider.got();
    let system = got[0].json()["system"][0]["text"].as_str().unwrap().to_string();
    assert!(system.starts_with("You help with a project."));
    let failed: Vec<bool> = results(&got[1]).iter().map(|r| r["is_error"] == true).collect();
    assert_eq!(failed, [false, false, true, false]);
}

#[test]
fn every_question_starts_with_the_same_bytes() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![turn(vec![say("One.")]), turn(vec![say("Two.")])]);
    for prompt in ["One?", "Two?"] {
        let question = ApiAsk {
            prompt: prompt.into(),
            ..question(&lab, openai())
        };
        ask(&lab, question).0.unwrap();
    }
    let start = |at: usize| {
        let body = lab.provider.got()[at].body.clone();
        body[..body.find(r#""input":["#).unwrap()].to_string()
    };
    assert_eq!(start(0), start(1));
}

#[test]
fn a_question_sees_what_is_not_committed() {
    let repo = change();
    write(repo.path(), "src/api.rs", "fn other() {\n    total(&[]);\n}\n");
    write(repo.path(), "src/new.rs", "fn new() { total(&[1]); }\n");
    let looks = || {
        vec![
            call("read_file", json!({ "path": "src/api.rs" })),
            call("search_code", json!({ "pattern": "total(" })),
            call("history", json!({ "path": "src/api.rs" })),
        ]
    };
    let script = || vec![turn(looks()), turn(vec![say("Seen.")])];
    let mut setup = with_graph(repo.path());
    setup.projects[0].default_branch = None;
    let lab = setup.lab(script());
    ask(&lab, question(&lab, openai())).0.unwrap();
    let outputs = lab.provider.got()[1].outputs();
    assert!(outputs[0].contains("1|fn other() {"), "{}", outputs[0]);
    assert!(
        outputs[1].contains("src/api.rs:2|") && outputs[1].contains("src/new.rs:1|"),
        "{}",
        outputs[1]
    );
    assert!(
        outputs[2].contains("first") && outputs[2].contains("Uncommitted changes have no history"),
        "{}",
        outputs[2]
    );
    assert_eq!(git(repo.path(), &["status", "--short"]), "M src/api.rs\n?? src/new.rs");

    // Where they cannot be read the model is told, and says so.
    write(repo.path(), ".git/index", "no index");
    lab.provider.add(script());
    ask(&lab, question(&lab, openai())).0.unwrap();
    let got = lab.provider.got();
    let told = got[2].json()["input"][1]["content"][0]["text"].to_string();
    assert!(
        told.contains("[Argus] The files that are not committed cannot be shown") && told.contains("say so"),
        "{told}"
    );
    assert!(got[3].outputs()[0].contains("2|    total(items)"));
    assert_eq!(got[0].json()["input"].as_array().unwrap().len(), 1);
}

#[test]
fn a_question_looks_into_its_own_project_only() {
    let repo = change();
    let other = repository(&[("b.ts", "const secret = '/orders';\n")]);
    let mut setup = with_graph(repo.path());
    setup.projects.push(project_at("other", other.path()));
    let other_root = setup.projects[1].root.clone();
    setup.roots.push(other_root.clone());
    let name = other_root.file_name().unwrap().to_str().unwrap().to_string();
    setup.graph = Box::new(move |root, tool, _| {
        assert_ne!(root, other_root, "{tool}");
        Ok(format!("answer of {tool}"))
    });
    let looks = vec![
        call("search_symbols", json!({ "query": "x", "repository": name })),
        call("past_reviews", json!({ "all_projects": true })),
        call("find_consumers", json!({ "target": "GET /orders" })),
        call("search_symbols", json!({ "query": "x" })),
        call("past_reviews", json!({})),
    ];
    let lab = setup.lab(vec![turn(looks), turn(vec![say("Only here.")])]);
    ask(&lab, question(&lab, openai())).0.unwrap();
    let outputs = lab.provider.got()[1].outputs();
    for output in &outputs[..2] {
        assert!(output.contains("only the project of the question"), "{output}");
    }
    assert!(outputs[2].contains("no tool called `find_consumers`"), "{}", outputs[2]);
    assert!(outputs[3].contains("answer of search_symbols"), "{}", outputs[3]);
    assert!(outputs[4].contains("No earlier review"), "{}", outputs[4]);
}

#[test]
fn a_question_is_told_in_time_that_its_limit_is_near() {
    let repo = change();
    let look = |input: i64| Turn::Items(vec![call("read_file", json!({ "path": "src/api.rs" }))], [input, 0, 10]);
    let lab = Setup::of(repo.path()).lab(vec![look(10_000), look(30_000), turn(vec![say("What I know.")])]);
    lab.post("reviewer", json!({ "max_tokens": 100_000 }));
    let (answer, _) = ask(&lab, question(&lab, openai()));
    assert_eq!(answer.unwrap().text, "What I know.");
    let told = |at: usize| {
        lab.provider.got()[at]
            .body
            .matches("[Argus] You are close to the limit")
            .count()
    };
    assert_eq!((told(0), told(1), told(2)), (0, 0, 1));
}

#[test]
fn a_question_without_an_answer_has_its_price_and_says_what_helps() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![]);
    let claude = claude(&lab);
    let failed = |turns: Vec<Turn>| {
        lab.provider.add(turns);
        let error = ask(&lab, question(&lab, claude.clone())).0.unwrap_err();
        assert_eq!(lab.provider.left(), 0);
        let NoAnswer { why, tokens } = error.downcast::<NoAnswer>().unwrap();
        assert!(
            !why.contains("send a message") && !why.contains("eview a smaller"),
            "{why}"
        );
        (why, tokens.input, tokens.output)
    };
    let look = || messages::turn(&[tool_use(call("read_file", json!({ "path": "src/api.rs" })))]);
    let half = [text("So far")];
    assert_eq!(
        failed(vec![look(), messages::ends(&half, "max_tokens")]),
        (
            "the answer was cut, as it is longer than a model may write at once; ask for less at once".into(),
            2000,
            100
        )
    );
    assert_eq!(
        failed(vec![messages::ends(&half, "model_context_window_exceeded")]),
        (
            "the conversation is larger than the model can read. Ask for less, or pick a model that reads more at once"
                .into(),
            1000,
            50
        )
    );
    let (why, input, _) = failed(vec![look(), messages::ends(&[], "refusal")]);
    assert!(why.contains("declined to answer") && input == 2000, "{why}");
}

#[test]
fn an_empty_answer_is_asked_for_once_more() {
    let repo = change();
    let look = || turn(vec![call("read_file", json!({ "path": "src/api.rs" }))]);
    // Thinking that led to nothing must not go back.
    let nothing = || turn(vec![think("Hm.")]);
    let lab = Setup::of(repo.path()).lab(vec![look(), nothing(), turn(vec![say("Here.")])]);
    let (answer, heard) = ask(&lab, question(&lab, openai()));
    assert_eq!(answer.unwrap().text, "Here.");
    assert!(heard
        .iter()
        .any(|h| matches!(h, Heard::Reasoning { text, .. } if text == "Hm.")));
    let asked = lab.provider.got()[2].json()["input"].clone();
    let last = asked.as_array().unwrap().last().unwrap()["content"][0]["text"].clone();
    assert_eq!(last, "[Argus] Your answer was empty. Answer the user now.");
    assert!(!asked.to_string().contains("opaque=="), "{asked}");

    lab.provider.add(vec![turn(vec![]), turn(vec![])]);
    let error = ask(&lab, question(&lab, openai())).0.unwrap_err();
    assert_eq!(error.to_string(), "the model gave no answer; ask again");
}

#[test]
fn an_answer_that_is_stopped_is_not_read_on() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![]);
    let claude = claude(&lab);
    // A call is written without an end: there is nothing to hear any more.
    let more = "x".repeat(9_000);
    let part = |at: u64, what: Value| event(json!({ "type": "content_block_delta", "index": at, "delta": what }));
    let begun =
        |at: u64, what: Value| event(json!({ "type": "content_block_start", "index": at, "content_block": what }));
    let of_claude = Turn::Endless(
        messages::begin(messages::CLAUDE, [50, 150, 800])
            + &begun(0, text(""))
            + &part(0, json!({ "type": "text_delta", "text": "I look." }))
            + &event(json!({ "type": "content_block_stop", "index": 0 }))
            + &begun(
                1,
                json!({ "type": "tool_use", "id": "t", "name": "read_file", "input": {} }),
            ),
        part(1, json!({ "type": "input_json_delta", "partial_json": more })),
    );
    let of_openai = Turn::Endless(
        event(json!({ "type": "response.output_text.delta", "output_index": 0, "delta": "I look." })),
        event(json!({ "type": "response.function_call_arguments.delta", "output_index": 1, "delta": more })),
    );
    // Only this API says at its start what a request reads.
    for (pick, turn, read) in [(claude, of_claude, 1000), (openai(), of_openai, 0)] {
        lab.provider.add(vec![turn]);
        let question = question(&lab, pick);
        let cancel = question.cancel.clone();
        let answer = crate::ask(lab.host.as_ref(), question, &mut |_| {
            cancel.store(true, Ordering::SeqCst)
        });
        let NoAnswer { why, tokens } = answer.unwrap_err().downcast::<NoAnswer>().unwrap();
        assert_eq!((why.as_str(), tokens.input), ("stopped", read));
        let until = Instant::now() + Duration::from_secs(20);
        while !lab.provider.hung_up() {
            assert!(Instant::now() < until, "the request goes on");
            std::thread::sleep(Duration::from_millis(5));
        }
        lab.provider.forget_hang_up();
    }
}

#[test]
fn a_project_without_git_reads_only_its_graph() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "secret.txt", "not committed anywhere\n");
    let mut setup = with_graph(dir.path());
    setup.projects[0].git = false;
    let reads = vec![
        call("read_file", json!({ "path": "secret.txt" })),
        call("search_code", json!({ "pattern": "committed" })),
        call("history", json!({ "path": "secret.txt" })),
        call("search_symbols", json!({ "query": "x" })),
    ];
    let lab = setup.lab(vec![turn(reads), turn(vec![say("Only the graph.")])]);
    ask(&lab, question(&lab, openai())).0.unwrap();
    let outputs = lab.provider.got()[1].outputs();
    for output in &outputs[..3] {
        assert!(output.contains("no commit to read files from"), "{output}");
    }
    assert!(outputs[3].contains("answer of search_symbols"), "{}", outputs[3]);
    assert!(outputs[3].contains("as it was last indexed") && !outputs[3].contains("under review"));
}

#[test]
fn stopping_is_prompt_during_a_request_and_during_a_graph_call() {
    let repo = change();
    for pick in ["openai", "anthropic"] {
        for slow_graph in [false, true] {
            let mut setup = with_graph(repo.path());
            setup.graph = Box::new(|_, _, _| {
                std::thread::sleep(Duration::from_secs(5));
                Ok("late".into())
            });
            let look = call("search_symbols", json!({ "query": "total" }));
            let lab = setup.lab(vec![match (slow_graph, pick) {
                (false, _) => Turn::Silent,
                (true, "openai") => turn(vec![look]),
                (true, _) => messages::turn(&[tool_use(look)]),
            }]);
            let claude = claude(&lab);
            let question = question(&lab, if pick == "openai" { openai() } else { claude });
            let cancel = question.cancel.clone();
            let (answer, since) = std::thread::scope(|scope| {
                let asked = scope.spawn(|| ask(&lab, question).0);
                let until = Instant::now() + Duration::from_secs(20);
                while lab.provider.got().is_empty() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                // Long enough for the graph call to begin.
                std::thread::sleep(Duration::from_millis(200));
                let since = Instant::now();
                cancel.store(true, Ordering::SeqCst);
                (asked.join().unwrap(), since)
            });
            assert!(
                since.elapsed() < Duration::from_secs(1),
                "{pick}, {slow_graph}: {:?}",
                since.elapsed()
            );
            assert_eq!(answer.unwrap_err().to_string(), "stopped");
        }
    }
}

#[test]
fn what_cannot_be_asked_is_said() {
    let repo = change();
    let lab = Setup::of(repo.path()).lab(vec![Turn::Items(
        vec![call("read_file", json!({ "path": "src/api.rs" }))],
        [90_000, 0, 10],
    )]);
    let unknown = ApiAsk {
        project_id: "q".into(),
        ..question(&lab, openai())
    };
    let error = |ask_for: ApiAsk| ask(&lab, ask_for).0.unwrap_err().to_string();
    assert!(error(unknown).contains("no such project"));
    let no_key = json!({ "provider": "anthropic", "model": "claude-opus-5-5" });
    assert!(error(question(&lab, no_key)).contains("has no API key"));
    assert!(error(question(&lab, json!({ "provider": "codex" }))).contains("is not an API"));
    assert!(lab.provider.got().is_empty());
    lab.post("reviewer", json!({ "max_tokens": 100_000 }));
    let limit = error(question(&lab, openai()));
    assert!(
        limit.contains("the limit of 100000 tokens is reached") && limit.ends_with("then ask again"),
        "{limit}"
    );
}
