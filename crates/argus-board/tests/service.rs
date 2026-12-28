//! The folder of the project an issue is about: a plan and the work are told it
//! once, in a prompt that the proxy still knows as the Board's.

// A shell script as Codex.
#![cfg(unix)]

mod common;

use argus_board::is_board_prompt;
use common::Bench;
use serde_json::json;

const API: &str = "This issue is about the folder `apps/api` of the project.";
const WEB: &str = "This issue is about the folder `apps/web` of the project.";

#[test]
fn codex_is_told_the_folder_of_an_issue_once() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    b.post(&path, json!({ "service": "apps/api" }));

    // A talk does not name it.
    b.discuss(&id, "Why?");
    let talk = b.called(1).stdin;
    assert!(!talk.contains("This issue is"), "{talk}");

    // The plan does, once, in one line of its own.
    b.run(&id, json!({ "mode": "plan" }));
    b.ended(&id);
    let plan = b.called(2).stdin;
    assert_eq!(plan.matches("apps/api").count(), 1, "{plan}");
    assert_eq!(plan.lines().filter(|line| *line == API).count(), 1, "{plan}");

    // The thread knows it: the work, and what the developer says next, do not repeat it.
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    b.run(&id, json!({ "mode": "work", "message": "Go on" }));
    b.ended(&id);
    b.discuss(&id, "And now?");
    for n in 3..=5 {
        let next = b.called(n);
        assert!(!next.stdin.contains("This issue is"), "{}", next.stdin);
        assert!(next.args.contains(&"resume".to_string()), "{:?}", next.args);
    }

    // Another folder is said once more, with the rules of that run.
    b.post(&path, json!({ "service": "apps/web" }));
    b.discuss(&id, "Where?");
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    b.run(&id, json!({ "mode": "plan" }));
    b.ended(&id);
    let (talk, work, plan) = (b.called(6).stdin, b.called(7).stdin, b.called(8).stdin);
    assert!(!talk.contains("This issue is"), "{talk}");
    assert_eq!(work.lines().filter(|line| *line == WEB).count(), 1, "{work}");
    assert!(!plan.contains("This issue is"), "{plan}");

    // Every prompt of the conversation is one the proxy leaves as it is, the first
    // one above all: Codex sends it again with every request.
    for n in 1..=8 {
        let told = b.called(n).stdin;
        assert!(is_board_prompt(&told), "{n}: {told}");
    }
    assert_eq!(b.calls(), 8);

    // An issue without a folder is asked as before.
    let plain = b.issue("Another");
    b.run(&plain, json!({ "mode": "plan" }));
    b.ended(&plain);
    b.run(&plain, json!({ "mode": "work" }));
    b.ended(&plain);
    for n in 9..=10 {
        assert!(!b.called(n).stdin.contains("This issue is"));
    }
}

#[test]
fn claude_is_told_the_folder_as_well() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    b.post(&format!("board/issues/{id}"), json!({ "service": "apps/api" }));
    b.choose(&id, "claude", "sonnet");
    b.run(&id, json!({ "mode": "plan" }));
    b.ended(&id);
    b.run(&id, json!({ "mode": "plan", "message": "Shorter" }));
    b.ended(&id);
    let (first, second) = (b.called(1), b.called(2));
    assert_eq!(first.name, "claude");
    assert_eq!(
        first.stdin.lines().filter(|line| *line == API).count(),
        1,
        "{}",
        first.stdin
    );
    assert!(!second.stdin.contains("This issue is"), "{}", second.stdin);
    assert!(is_board_prompt(&first.stdin) && is_board_prompt(&second.stdin));
}
