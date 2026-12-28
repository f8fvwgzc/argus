//! The tasks of a plan: read when a plan run is saved, changed by the developer,
//! given to the work, and marked from Codex's own list of steps.

// A shell script as Codex.
#![cfg(unix)]

mod common;

use common::Bench;
use serde_json::{json, Value};

const PLAN: &str = "# Goal\nKeep entries.\n\n## Steps\n1. Look at `Cache::put`\n\n## Tasks\n\
                    1. Keep the entry in `Cache::put`\n   Files: src/cache.rs, src/lib.rs\n\
                    2. Say so in the guide\n\
                    3. Test it\n   Files: tests/cache.rs";

/// A Codex that says `lines` in a turn of `thread-1`.
fn says(lines: &[Value]) -> String {
    let mut all = vec![
        json!({ "type": "thread.started", "thread_id": "thread-1" }),
        json!({ "type": "turn.started" }),
    ];
    all.extend(lines.iter().cloned());
    all.push(json!({ "type": "turn.completed", "usage": {} }));
    let lines: Vec<String> = all.iter().map(Value::to_string).collect();
    // Not `echo`: some shells turn the `\n` in it into a line break.
    format!("cat <<'END'\n{}\nEND\n", lines.join("\n"))
}

fn answer(text: &str) -> Value {
    json!({ "type": "item.completed", "item": { "id": "1", "type": "agent_message", "text": text } })
}

/// Codex's list of steps in an event of `kind`, each step done or not.
fn list(kind: &str, done: &[bool]) -> Value {
    let steps: Vec<Value> = done
        .iter()
        .map(|done| json!({ "text": "A step", "completed": done }))
        .collect();
    json!({ "type": kind, "item": { "id": "item_9", "type": "todo_list", "items": steps } })
}

fn task(title: &str, files: &[&str], done: bool) -> Value {
    json!({ "title": title, "files": files, "done": done })
}

fn marks(issue: &Value) -> Vec<bool> {
    let tasks = issue["tasks"].as_array().unwrap().iter();
    tasks.map(|task| task["done"].as_bool().unwrap()).collect()
}

#[test]
fn a_saved_plan_has_its_tasks() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    b.behave(&says(&[answer(PLAN)]));
    b.run(&id, json!({ "mode": "plan" }));
    let done = b.ended(&id);
    assert_eq!(done["run"]["state"], "idle", "{done}");
    assert_eq!(done["plan"], PLAN, "the plan is kept whole");
    let tasks = json!([
        task("Keep the entry in `Cache::put`", &["src/cache.rs", "src/lib.rs"], false),
        task("Say so in the guide", &[], false),
        task("Test it", &["tests/cache.rs"], false),
    ]);
    assert_eq!(done["tasks"], tasks);
    let keys: Vec<&String> = done["tasks"][0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["title", "files", "done"]);
    // The model was asked for that form, and the proxy knows the prompt as the board's.
    let asked = b.called(1).stdin;
    assert!(asked.contains("under the heading `## Tasks`"), "{asked}");
    assert!(
        asked.contains("`1. <title>`") && asked.contains("`   Files: a/b.rs, c/d.rs`"),
        "{asked}"
    );
    assert!(argus_board::is_board_prompt(&asked));

    // A plan changed by hand has the tasks it names: one whose title stands keeps its
    // mark, one that is worded anew has none, one that is gone is gone. The same plan
    // sent again changes nothing, and tasks sent with a plan win.
    let mut ticked = tasks.clone();
    ticked[0]["done"] = json!(true);
    ticked[1]["done"] = json!(true);
    b.post(&path, json!({ "tasks": ticked }));
    let edited = "# Goal\nKeep entries.\n\n## Tasks\n\
                  1. Keep the entry in `Cache::put`\n   Files: src/cache.rs\n\
                  2. Say so in the guide and in the notes\n\
                  3. Measure it";
    let by_hand = b.post(&path, json!({ "plan": edited }));
    let ticked = json!([
        task("Keep the entry in `Cache::put`", &["src/cache.rs"], true),
        task("Say so in the guide and in the notes", &[], false),
        task("Measure it", &[], false),
    ]);
    assert_eq!(by_hand["tasks"], ticked);
    let sorted = json!([ticked[2].clone(), ticked[0].clone(), ticked[1].clone()]);
    b.post(&path, json!({ "tasks": sorted }));
    assert_eq!(
        b.post(&path, json!({ "plan": edited }))["tasks"],
        sorted,
        "the same plan"
    );
    let both = b.post(&path, json!({ "plan": "# Goal\nKeep them all.", "tasks": ticked }));
    assert_eq!(both["tasks"], ticked, "tasks that come with the plan");
    // A plan without the section has no tasks, also by hand. A run that fails leaves
    // the plan and the tasks.
    assert_eq!(
        b.post(&path, json!({ "plan": "# Goal\nKeep all." }))["tasks"],
        json!([])
    );
    b.post(&path, json!({ "plan": edited }));
    let ticked = b.post(&path, json!({ "tasks": ticked }))["tasks"].clone();
    b.behave("echo '{\"type\":\"turn.started\"}'\necho '{\"type\":\"turn.completed\"}'\n");
    b.run(&id, json!({ "mode": "plan" }));
    let failed = b.ended(&id);
    assert_eq!(failed["run"]["state"], "failed");
    assert_eq!(failed["tasks"], ticked);

    // A new plan has new tasks, none of them done.
    b.behave(&says(&[answer("## Tasks\n1. Start over\n")]));
    b.run(&id, json!({ "mode": "plan" }));
    assert_eq!(b.ended(&id)["tasks"], json!([task("Start over", &[], false)]));
    // A plan without the section has none.
    b.behave(&says(&[answer("# Goal\nKeep entries.\n\n## Steps\n1. Look\n2. Fix\n")]));
    b.run(&id, json!({ "mode": "plan" }));
    let plain = b.ended(&id);
    assert_eq!(plain["plan"], "# Goal\nKeep entries.\n\n## Steps\n1. Look\n2. Fix");
    assert_eq!(plain["tasks"], json!([]));
}

#[test]
fn tasks_are_changed_sorted_and_ticked() {
    let b = Bench::new();
    let made = b.post(
        "board/issues",
        json!({ "project_id": "p1", "title": "One", "tasks": [{ "title": "First" }] }),
    );
    assert_eq!(made["tasks"], json!([task("First", &[], false)]));
    let id = made["id"].as_str().unwrap();
    let path = format!("board/issues/{id}");
    let sent = json!({ "tasks": [
        { "title": " Keep  the\nentry ", "files": ["a.rs", " a.rs ", "", "b.rs"], "done": true, "note": "x" },
        { "title": "Test it", "files": null, "done": null },
        { "title": "First" },
    ] });
    let tasks = json!([
        task("Keep the entry", &["a.rs", "b.rs"], true),
        task("Test it", &[], false),
        task("First", &[], false),
    ]);
    assert_eq!(b.post(&path, sent)["tasks"], tasks);
    assert_eq!(
        b.post(&path, json!({ "title": "Uno" }))["tasks"],
        tasks,
        "other changes keep them"
    );
    assert_eq!(b.read(id)["tasks"], tasks);

    let many: Vec<Value> = (0..101).map(|n| json!({ "title": format!("Task {n}") })).collect();
    let files: Vec<String> = (0..51).map(|n| format!("f{n}.rs")).collect();
    for (body, says) in [
        (
            json!({ "tasks": "First" }),
            "`tasks` must be a list of tasks, each with a title",
        ),
        (
            json!({ "tasks": ["First"] }),
            "`tasks` must be a list of tasks, each with a title",
        ),
        (
            json!({ "tasks": [{ "title": "A" }, {}] }),
            "task 2: `title` must be a text",
        ),
        (json!({ "tasks": [{ "title": 7 }] }), "task 1: `title` must be a text"),
        (
            json!({ "tasks": [{ "title": " \n" }] }),
            "task 1: `title` is empty, say what is to do",
        ),
        (
            json!({ "tasks": [{ "title": "x".repeat(201) }] }),
            "task 1: `title` has 201 characters, at most 200 are allowed",
        ),
        (
            json!({ "tasks": many }),
            "`tasks` has 101 tasks, at most 100 are allowed",
        ),
        (
            json!({ "tasks": [{ "title": "A", "done": "yes" }] }),
            "task 1: `done` must be true or false",
        ),
        (
            json!({ "tasks": [{ "title": "A", "files": "a.rs" }] }),
            "task 1: `files` must be a list of at most 50 paths",
        ),
        (
            json!({ "tasks": [{ "title": "A", "files": [7] }] }),
            "task 1: `files` must be a list of at most 50 paths",
        ),
        (
            json!({ "tasks": [{ "title": "A", "files": files }] }),
            "task 1: `files` must be a list of at most 50 paths",
        ),
    ] {
        let error = b.refused("POST", &path, body.clone());
        assert!(error.contains(says), "{body}: {error}");
    }
    assert_eq!(b.read(id)["tasks"], tasks);
    assert_eq!(b.post(&path, json!({ "tasks": [] }))["tasks"], json!([]));
}

#[test]
fn codex_marks_the_tasks_it_has_done() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    let tasks = json!([
        task("Keep the entry", &["src/cache.rs"], false),
        task("Test it", &[], false),
        task("Say so", &[], false),
    ]);
    b.post(&path, json!({ "plan": "1. Do it", "tasks": tasks }));

    // In a talk Codex's list says nothing about the tasks.
    b.behave(&says(&[list("item.started", &[true, true, true]), answer("So.")]));
    b.discuss(&id, "How?");
    assert_eq!(marks(&b.read(&id)), [false, false, false]);

    // At work it has a step for each task: what it marks as done is done.
    b.behave(&says(&[
        list("item.started", &[false, false, false]),
        list("item.updated", &[true, false, false]),
        answer("Two are done."),
        list("item.completed", &[true, true, false]),
    ]));
    b.run(&id, json!({ "mode": "work" }));
    let worked = b.ended(&id);
    assert_eq!(worked["run"]["state"], "idle", "{worked}");
    assert_eq!(marks(&worked), [true, true, false]);
    assert_eq!(worked["tasks"][0], task("Keep the entry", &["src/cache.rs"], true));
    let told = b.called(2).stdin;
    let written = "<tasks>\n1. Keep the entry\n   Files: src/cache.rs\n2. Test it\n3. Say so\n</tasks>\n\n\
                   These are the tasks of the plan as the developer has them now.";
    assert!(told.contains(written), "{told}");
    assert!(told.contains("<plan>\n1. Do it\n</plan>") && argus_board::is_board_prompt(&told));

    // It goes on with a new list: a mark is never taken away, and it is not told again
    // of the marks it set itself.
    b.behave(&says(&[list("item.started", &[false, false, false]), answer("On it.")]));
    b.run(&id, json!({ "mode": "work", "message": "Go on" }));
    assert_eq!(marks(&b.ended(&id)), [true, true, false]);
    assert!(!b.called(3).stdin.contains("<tasks>"), "{}", b.called(3).stdin);

    // The developer takes a mark back and puts the open ones first: the work hears of it.
    // A list of another length says nothing about these tasks.
    let sorted = json!([
        task("Say so", &[], false),
        task("Test it", &[], false),
        task("Keep the entry", &["src/cache.rs"], true),
    ]);
    b.post(&path, json!({ "tasks": sorted }));
    b.behave(&says(&[list("item.started", &[true, true]), answer("Hm.")]));
    b.run(&id, json!({ "mode": "work" }));
    assert_eq!(b.ended(&id)["tasks"], sorted);
    let told = b.called(4).stdin;
    let written = "<tasks>\n1. Say so\n2. Test it\n3. Keep the entry (done)\n   Files: src/cache.rs\n</tasks>";
    assert!(told.contains(written), "{told}");
    assert!(!told.contains("<plan>"), "the thread has the plan: {told}");

    // What the developer ticked stays when Codex says nothing of it.
    b.behave(&says(&[
        list("item.started", &[false, true, false]),
        answer("One more."),
    ]));
    b.run(&id, json!({ "mode": "work" }));
    assert_eq!(marks(&b.ended(&id)), [false, true, true]);
    assert!(!b.called(5).stdin.contains("<tasks>"));
}
