//! Work on an issue and turns for a workspace by Argus's own agent, with one that stands in for
//! it: what it is told, where it works, and what comes of it.

mod common;

use argus_board::{Host, Item, Kind, OwnVisit, TeamAgent, TeamEvent, VisitEnd};
use argus_providers::{Heard, Model, Near, Nearby, ProviderId, Tokens, Use, WorkEnd, Worked};
use common::*;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn step(id: &str, name: &str, args: &str, output: Option<&str>) -> Heard {
    Heard::Tool {
        id: id.into(),
        name: name.into(),
        args: args.into(),
        output: output.map(String::from),
        ms: output.map(|_| 3),
        ok: true,
    }
}

fn says(id: &str, text: &str) -> Heard {
    Heard::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn answered(thread: &str, answer: &str) -> Worked {
    Worked {
        thread: Some(thread.into()),
        thread_lost: false,
        end: WorkEnd::Answered,
        answer: Some(answer.into()),
        why: None,
        tokens: Tokens {
            input: 900,
            cached: 600,
            output: 20,
            ..Tokens::default()
        },
        requests: 3,
    }
}

/// An issue whose work Argus's own agent does.
fn bench() -> (Bench, String) {
    let b = Bench::new();
    let id = b.issue("Fix the total");
    b.choose(&id, "openai", "gpt-6");
    *b.host.own.lock().unwrap() = Arc::new(|dir, ask, hear| {
        hear(step("c1", "read_file", "a.rs", None));
        hear(step("c1", "read_file", "a.rs", Some("fn a() {}")));
        hear(says("t1", "I chan"));
        hear(says("t1", "I change it."));
        std::fs::write(dir.join("new.rs"), "fn b() {}\n").unwrap();
        hear(step("c2", "write_file", "new.rs", Some("Made new.rs.")));
        hear(says("t2", "Done."));
        answered(ask.thread.as_deref().unwrap_or("a-1"), "Done.")
    });
    (b, id)
}

#[test]
fn the_work_is_done_in_the_worktree_and_goes_on_in_its_conversation() {
    let (b, id) = bench();
    *b.host.brief.lock().unwrap() = Some("<argus_context>\nKnown.\n</argus_context>".into());
    b.run(&id, json!({ "mode": "work" }));
    let done = b.ended(&id);
    assert_eq!(done["run"]["state"], "idle", "{done}");
    let asked = b.host.own_asked.lock().unwrap().clone();
    let (dir, ask) = &asked[0];
    assert!(dir.ends_with(done["worktree"].as_str().unwrap()) && dir.join("new.rs").exists());
    assert_eq!((ask.thread.as_deref(), ask.pick.model.as_str()), (None, "gpt-6"));
    assert!(ask.prompt.contains("Known.") && ask.prompt.contains("Fix the total"));
    assert!(argus_board::is_board_prompt(&ask.prompt));
    let talk = b.talk(&id);
    assert_eq!(
        talk[1..],
        [
            "run: work",
            "tool: read_file a.rs",
            "assistant: I change it.",
            "tool: write_file new.rs",
            "assistant: Done."
        ]
        .map(String::from),
    );
    assert_eq!(b.items(&id)[1]["tokens"]["input"], 900);
    // The team hears of it as of the work of every other agent.
    let events = b.host.team_events.lock().unwrap().clone();
    assert!(events.iter().any(
        |event| matches!(event, TeamEvent::RunEnded { run, files: 1, ok: true, .. }
            if run.agent == Some(TeamAgent::Argus) && run.agent.unwrap().id() == "argus")
    ));

    // Meanwhile the API was asked something. Its answer is not in the conversation of the work.
    *b.host.api.lock().unwrap() = Arc::new(|_, hear| {
        hear(says("m1", "Because of the tax."));
        Ok(argus_providers::Answer {
            text: "Because of the tax.".into(),
            tokens: Tokens::default(),
        })
    });
    b.discuss(&id, "Why was it wrong?");
    b.host.open_threads.lock().unwrap().push("a-1".into());
    b.run(&id, json!({ "mode": "work", "message": "Now the test" }));
    b.ended(&id);
    let asked = b.host.own_asked.lock().unwrap().clone();
    let ask = &asked[1].1;
    assert_eq!(ask.thread.as_deref(), Some("a-1"));
    assert!(
        ask.prompt.contains("Now the test") && ask.prompt.contains("Because of the tax."),
        "{}",
        ask.prompt
    );
    assert!(
        !ask.prompt.contains("Known.") && !ask.prompt.contains("I change it."),
        "{}",
        ask.prompt
    );

    // One that is over is told everything again, its own work too.
    b.host.open_threads.lock().unwrap().clear();
    b.run(&id, json!({ "mode": "work", "message": "And the docs" }));
    b.ended(&id);
    let asked = b.host.own_asked.lock().unwrap().clone();
    let ask = &asked[2].1;
    assert_eq!(ask.thread, None);
    for known in ["Known.", "Because of the tax.", "Done.", "Now the test", "And the docs"] {
        assert!(ask.prompt.contains(known), "{known}: {}", ask.prompt);
    }
}

/// One model on this computer, as the engine has it.
struct Here;

impl Nearby for Here {
    fn models(&self) -> Vec<Near> {
        vec![Near {
            model: Model {
                id: "local/small-coder".into(),
                name: "Small Coder".into(),
                effort: String::new(),
                efforts: Vec::new(),
            },
            window: 12_288,
        }]
    }

    fn address(&self) -> Option<String> {
        Some("http://127.0.0.1:1".into())
    }
}

#[test]
fn a_model_on_this_computer_works_with_argus_own_agent() {
    let b = Bench::new();
    b.host.providers().set_nearby(Here);
    // Codex's own settings name it, and no Codex is there to run.
    let config = b.host.codex_home().join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, "model = \"local/small-coder\"\n").unwrap();
    *b.host.codex.lock().unwrap() = None;
    let id = b.issue("Fix the total");
    assert_eq!(
        b.read(&id)["routes"]["work"]["error"],
        json!(null),
        "{}",
        b.read(&id)["routes"]
    );

    // It tells how the work is done, and does nothing.
    *b.host.own.lock().unwrap() = Arc::new(|_, _, hear| {
        hear(says("t1", "You can fix it with an editor."));
        answered("a-1", "You can fix it with an editor.")
    });
    b.run(&id, json!({ "mode": "work" }));
    let ended = b.ended(&id);
    assert_eq!(ended["run"]["state"], "failed");
    let why = ended["run"]["error"].as_str().unwrap_or_default();
    assert!(why.starts_with("The model answered with words only"), "{ended}");
    let run = |b: &Bench| b.items(&id).into_iter().rfind(|item| item["kind"] == "run").unwrap();
    assert!(run(&b).to_string().contains("Small Coder"), "{}", run(&b));

    // It does it.
    *b.host.own.lock().unwrap() = Arc::new(|dir, _, hear| {
        std::fs::write(dir.join("new.rs"), "fn b() {}\n").unwrap();
        hear(step("c1", "write_file", "new.rs", Some("Made new.rs.")));
        hear(says("t2", "Done."));
        answered("a-1", "Done.")
    });
    b.run(&id, json!({ "mode": "work" }));
    let ended = b.ended(&id);
    assert_eq!(ended["run"]["state"], "idle", "{ended}");
    let asked = b.host.own_asked.lock().unwrap().clone();
    assert!(asked.iter().all(|(_, ask)| ask.pick.model == "local/small-coder"));
    assert_eq!((asked.len(), b.calls()), (2, 0), "Codex was started");

    // Asked about its branch, it has the facts.
    *b.host.api.lock().unwrap() = Arc::new(|_, hear| {
        hear(says("m1", "On its own branch."));
        Ok(argus_providers::Answer {
            text: "On its own branch.".into(),
            tokens: Tokens::default(),
        })
    });
    b.discuss(&id, "Which branch do you push?");
    let (ask, branch) = (
        b.host.asked.lock().unwrap()[0].clone(),
        ended["branch"].as_str().unwrap(),
    );
    assert!(ask.pick.is_local());
    for known in [
        format!("on its branch `{branch}`."),
        "1 file changed and not committed. The branch is not pushed.".to_string(),
    ] {
        assert!(ask.prompt.contains(&known), "{known}: {}", ask.prompt);
    }
}

#[test]
fn a_run_that_fails_or_is_stopped_says_why() {
    let (b, id) = bench();
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| Worked {
        end: WorkEnd::Failed,
        answer: None,
        why: Some("the key is not valid".into()),
        ..answered("a-1", "")
    });
    b.run(&id, json!({ "mode": "work" }));
    let failed = b.ended(&id);
    assert_eq!(
        (&failed["run"]["state"], &failed["run"]["error"]),
        (&json!("failed"), &json!("the key is not valid"))
    );
    *b.host.own.lock().unwrap() = Arc::new(|_, _, _| panic!("broken"));
    b.run(&id, json!({ "mode": "work" }));
    let failed = b.ended(&id);
    assert_eq!(failed["run"]["error"], "Argus's agent failed unexpectedly. Try again.");
    *b.host.own.lock().unwrap() = Arc::new(|_, ask, _| {
        until("the stop", || ask.cancel.load(Ordering::SeqCst).then_some(()));
        Worked {
            end: WorkEnd::Stopped,
            answer: None,
            why: Some("It was stopped.".into()),
            ..answered("a-1", "")
        }
    });
    b.run(&id, json!({ "mode": "work" }));
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    let stopped = b.ended(&id);
    assert_eq!(
        (&stopped["run"]["state"], &stopped["run"]["error"]),
        (&json!("idle"), &json!(null))
    );
}

fn visit<'a>(
    id: &str,
    work: impl FnOnce(Arc<std::sync::atomic::AtomicBool>, &mut dyn FnMut(Heard)) -> Worked + 'a,
) -> OwnVisit<'a> {
    OwnVisit {
        id: id.into(),
        pick: Use {
            provider: ProviderId::Anthropic,
            model: "opus".into(),
            effort: String::new(),
        },
        write: Vec::new(),
        thread: Some("a-7".into()),
        work: Box::new(work),
    }
}

#[test]
fn a_turn_for_a_workspace_is_told_step_by_step() {
    let b = Bench::new();
    let seen = Mutex::new(Vec::<String>::new());
    let mut see = |item: &Item| seen.lock().unwrap().push(format!("{:?} {}", item.kind, item.text));
    let does = |_, hear: &mut dyn FnMut(Heard)| {
        hear(says("t1", "Let me"));
        hear(says("t1", "Let me look."));
        hear(step("c1", "read_file", "a.rs", None));
        hear(step("c1", "read_file", "a.rs", Some("x")));
        answered("a-7", "It is in a.rs.")
    };
    let visited = b.board.visit_own(&*b.host, visit("t_1", does), &mut see);
    assert_eq!(
        (visited.end, visited.answer.as_deref()),
        (VisitEnd::Answered, Some("It is in a.rs."))
    );
    assert_eq!(
        (visited.thread.as_deref(), visited.tokens.unwrap().input),
        (Some("a-7"), 900)
    );
    assert!(visited.items.iter().any(|item| item.kind == Kind::Tool));
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().any(|row| row.ends_with("Let me look.")) && !seen.iter().any(|row| row.ends_with("Let me")));

    // It takes a place, is stopped by its id, and a panic in it ends it.
    let stopped = std::thread::scope(|scope| {
        scope.spawn(|| until("it runs", || b.board.stop_visit("t_2").then_some(())));
        let waits = |cancel: Arc<std::sync::atomic::AtomicBool>, _: &mut dyn FnMut(Heard)| {
            until("the stop", || cancel.load(Ordering::SeqCst).then_some(()));
            std::thread::sleep(Duration::from_millis(20));
            Worked {
                end: WorkEnd::Stopped,
                answer: None,
                why: Some("It was stopped.".into()),
                ..answered("a-7", "")
            }
        };
        b.board.visit_own(&*b.host, visit("t_2", waits), &mut |_| {})
    });
    assert_eq!(
        (stopped.end, stopped.why.as_deref()),
        (VisitEnd::Stopped, Some("It was stopped."))
    );
    let broken = b
        .board
        .visit_own(&*b.host, visit("t_3", |_, _| panic!("broken")), &mut |_| {});
    assert_eq!((broken.end, broken.thread.as_deref()), (VisitEnd::Failed, Some("a-7")));
    assert_eq!(b.board.visits(), 0);
}
