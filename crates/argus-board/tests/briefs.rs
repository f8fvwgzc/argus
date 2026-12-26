//! What Argus knows about the work, for a project whose index still runs.

#![cfg(unix)]

mod common;

use argus_board::Host;
use argus_providers::{Answer, Heard, Tokens};
use common::{until, Bench};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const EARLIER: &str = "<argus_context>\nEarlier work.\n</argus_context>";
const CODE: &str = "<argus_context>\nThe code.\n</argus_context>";

/// What is known from now on, and whether the code is part of it.
fn knows(b: &Bench, text: &str, code: bool) {
    *b.host.brief.lock().unwrap() = Some(text.into());
    b.host.graph.store(code, Ordering::SeqCst);
}

fn asked(b: &Bench) -> Vec<String> {
    let asked = b.host.briefs_asked.lock().unwrap();
    asked.iter().map(|(text, _)| text.clone()).collect()
}

#[test]
fn an_issue_and_every_run_prepare_the_project() {
    let b = Bench::new();
    let id = b.issue("Fix");
    assert_eq!(*b.host.prepared.lock().unwrap(), [b.repo()]);
    b.discuss(&id, "Why?");
    // Work is elsewhere, but the index is the project's.
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    assert_eq!(*b.host.prepared.lock().unwrap(), [b.repo(), b.repo(), b.repo()]);
    b.refused("POST", "board/issues", json!({ "project_id": "p1", "title": "" }));
    b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "yolo" }));
    assert_eq!(b.host.prepared.lock().unwrap().len(), 3, "nothing began");
}

#[test]
fn a_run_waits_for_the_first_index() {
    let b = Bench::new();
    knows(&b, CODE, true);
    let id = b.issue("Fix");
    b.host.indexing.store(true, Ordering::SeqCst);
    std::thread::scope(|s| {
        let run = s.spawn(|| b.run(&id, json!({ "mode": "discuss", "message": "Why?" })));
        until("it says what it waits for", || {
            (b.read(&id)["run"]["last"] == "Reading the code").then_some(())
        });
        assert_eq!((b.calls(), asked(&b).len()), (0, 0));
        b.host.indexing.store(false, Ordering::SeqCst);
        run.join().unwrap();
    });
    b.ended(&id);
    assert!(b.called(1).stdin.contains("The code."));
}

#[test]
fn stop_ends_the_wait_for_an_index() {
    let b = Bench::new();
    let id = b.issue("Fix");
    b.host.indexing.store(true, Ordering::SeqCst);
    let path = format!("board/issues/{id}");
    std::thread::scope(|s| {
        let run = s.spawn(|| b.refused("POST", &format!("{path}/run"), json!({ "mode": "work" })));
        until("it waits", || {
            (b.read(&id)["run"]["last"] == "Reading the code").then_some(())
        });
        let began = Instant::now();
        b.post(&format!("{path}/stop"), json!({}));
        let error = run.join().unwrap();
        assert!(error.contains("stopped before it started"), "{error}");
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    });
    let issue = b.read(&id);
    assert_eq!(
        (&issue["run"]["state"], &issue["worktree"]),
        (&json!("idle"), &Value::Null)
    );
    assert_eq!((b.calls(), asked(&b).len()), (0, 0));
}

#[test]
fn a_daemon_that_ends_does_not_wait_for_an_index() {
    let b = Bench::new();
    let ids = [b.issue("One"), b.issue("Two")];
    b.host.indexing.store(true, Ordering::SeqCst);
    std::thread::scope(|s| {
        let runs = ids.clone().map(|id| {
            let b = &b;
            s.spawn(move || b.refused("POST", &format!("board/issues/{id}/run"), json!({ "mode": "work" })))
        });
        until("both wait", || {
            let waits = |id: &String| b.read(id)["run"]["last"] == "Reading the code";
            ids.iter().all(waits).then_some(())
        });
        let began = Instant::now();
        b.board.close();
        for run in runs {
            run.join().unwrap();
        }
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    });
    b.host.indexing.store(false, Ordering::SeqCst);
    let again = format!("board/issues/{}/run", ids[0]);
    let error = b.refused("POST", &again, json!({ "mode": "discuss", "message": "Why?" }));
    assert!(error.contains("Argus is stopping"), "{error}");
    assert_eq!(b.calls(), 0, "nothing was started");
}

#[test]
fn a_long_index_does_not_hold_a_run_up() {
    let b = Bench::new();
    knows(&b, EARLIER, false);
    let id = b.issue("Fix");
    b.host.indexing.store(true, Ordering::SeqCst);
    let began = Instant::now();
    b.run(&id, json!({ "mode": "discuss", "message": "Why?" }));
    let took = began.elapsed();
    // The index never ends here. A busy machine needs some seconds more than the 15.
    assert!(
        took >= Duration::from_secs(15) && took < Duration::from_secs(40),
        "{took:?}"
    );
    b.ended(&id);
    assert!(b.called(1).stdin.contains("Earlier work."));
    // The talk goes on without another wait.
    let began = Instant::now();
    b.discuss(&id, "And?");
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
}

#[test]
fn a_thread_that_began_without_the_code_gets_it_once() {
    let b = Bench::new();
    knows(&b, EARLIER, false);
    let issue = json!({ "project_id": "p1", "title": "Fix", "body": "It forgets." });
    let issue = b.post("board/issues", issue);
    let id = issue["id"].as_str().unwrap();
    b.discuss(id, "Why?");
    assert!(b.called(1).stdin.contains("Earlier work."), "that needs no graph");
    // Still no code: nothing is said twice, and nothing new is known.
    b.discuss(id, "And?");
    assert_eq!(b.called(2).stdin, "Message from the developer:\n\nAnd?\n");

    knows(&b, CODE, true);
    b.discuss(id, "Is warm_cache slow?");
    let told = b.called(3).stdin;
    assert!(told.starts_with(CODE), "{told}");
    assert!(
        told.ends_with("Message from the developer:\n\nIs warm_cache slow?\n"),
        "{told}"
    );
    assert!(argus_board::is_board_prompt(&told), "the proxy leaves it alone");
    assert!(!told.contains("It forgets."), "the thread has the issue");
    b.discuss(id, "Good.");
    assert_eq!(b.called(4).stdin, "Message from the developer:\n\nGood.\n");
    let first = "Fix\n\nIt forgets.";
    let late = |message: &str| format!("{message}\n\n{first}");
    assert_eq!(asked(&b), [first.into(), late("And?"), late("Is warm_cache slow?")]);
}

#[test]
fn a_run_that_never_read_the_code_is_told_again() {
    let b = Bench::new();
    knows(&b, EARLIER, false);
    let id = b.issue("Fix");
    b.discuss(&id, "Why?");
    knows(&b, CODE, true);
    b.behave("exit 1\n");
    b.discuss(&id, "And?");
    b.behave(common::ANSWER);
    b.discuss(&id, "Again");
    assert!(b.called(3).stdin.starts_with(CODE));
    // A thread told before Argus kept this had its brief.
    let store = b.host.store();
    let mut record = store.get_record("issue", &id).unwrap().unwrap();
    assert!(record.data.contains(r#","no_code":false"#), "{}", record.data);
    record.data = record.data.replace(r#","no_code":false"#, "");
    store.put_records(&[record]).unwrap();
    b.discuss(&id, "Good.");
    assert_eq!(b.called(4).stdin, "Message from the developer:\n\nGood.\n");
}

#[test]
fn an_api_keeps_a_brief_only_with_the_code() {
    let b = Bench::new();
    *b.host.api.lock().unwrap() = Arc::new(|_, hear| {
        let (id, text) = ("m1".to_string(), "Because.".to_string());
        hear(Heard::Text { id, text: text.clone() });
        let tokens = Tokens::default();
        Ok(Answer { text, tokens })
    });
    let id = b.issue("Fix");
    b.choose(&id, "openai", "gpt-6");
    b.post(&format!("board/issues/{id}"), json!({ "body": "It forgets." }));
    knows(&b, EARLIER, false);
    b.discuss(&id, "Why?");
    knows(&b, CODE, true);
    b.discuss(&id, "Is it slow?");
    knows(&b, "<argus_context>\nMore.\n</argus_context>", true);
    b.discuss(&id, "And?");
    let prompts = b.host.asked.lock().unwrap().clone();
    let has = |n: usize, text: &str| prompts[n].prompt.contains(text);
    assert!(has(0, "Earlier work."));
    assert!(has(1, "The code.") && !has(1, "Earlier work."));
    assert!(has(2, "The code.") && !has(2, "More."), "the same from now on");
    assert_eq!(asked(&b), ["Fix\n\nIt forgets.", "Is it slow?\n\nFix\n\nIt forgets."]);
}
