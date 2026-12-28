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

/// What is stored of an issue.
fn stored(b: &Bench, id: &str) -> Value {
    use argus_board::Host;
    let record = b.host.store().get_record("issue", id).unwrap().unwrap();
    serde_json::from_str(&record.data).unwrap()
}

#[test]
fn a_task_keeps_its_detail_and_whether_it_is_left_out() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    // A task as 0.6.0 sent and stored it stays as it was, key for key.
    let old = b.post(&path, json!({ "tasks": [task("Keep the entry", &["a.rs"], true)] }));
    assert_eq!(old["tasks"], json!([task("Keep the entry", &["a.rs"], true)]));
    for kept in [&old["tasks"][0], &stored(&b, &id)["tasks"][0]] {
        let keys: Vec<&String> = kept.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["title", "files", "done"]);
    }
    assert_eq!(
        stored(&b, &id)["tasks"].to_string(),
        r#"[{"title":"Keep the entry","files":["a.rs"],"done":true}]"#
    );
    // What says nothing is not written either.
    let empty = json!({ "title": "Keep the entry", "detail": " \n ", "skip": false });
    let plain = b.post(&path, json!({ "tasks": [empty] }));
    assert_eq!(plain["tasks"], json!([task("Keep the entry", &[], false)]));
    let nothing = json!({ "title": "Keep the entry", "detail": null, "skip": null });
    assert_eq!(b.post(&path, json!({ "tasks": [nothing] }))["tasks"], plain["tasks"]);

    // A detail keeps its lines, and a task that is left out says so.
    let sent = json!({ "tasks": [
        { "title": "Keep the entry", "files": ["a.rs"], "detail": "\n  Change `put`.\r\n\r\n  Check: `cargo test`.  \n", "skip": true },
        { "title": "Test it", "done": true, "skip": true, "detail": "Twice." },
    ] });
    let tasks = json!([
        { "title": "Keep the entry", "files": ["a.rs"], "done": false,
          "detail": "Change `put`.\n\n  Check: `cargo test`.", "skip": true },
        { "title": "Test it", "files": [], "done": true, "detail": "Twice.", "skip": true },
    ]);
    let kept = b.post(&path, sent);
    assert_eq!(kept["tasks"], tasks);
    let keys: Vec<&String> = kept["tasks"][0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["title", "files", "done", "detail", "skip"]);
    assert_eq!(stored(&b, &id)["tasks"], tasks);
    assert_eq!(b.read(&id)["tasks"], tasks);
    assert_eq!(
        b.post(&path, json!({ "title": "Uno" }))["tasks"],
        tasks,
        "other changes keep them"
    );
    let items = b.get(&format!("{path}/items"));
    assert_eq!(items["issue"]["tasks"], tasks);

    // A detail has at most 4,000 characters, counted as it is kept: without the space
    // around it. One of that length is kept whole. A longer one is refused with a sentence,
    // as a title is: nothing the developer typed is cut without a word.
    let most = format!("{}é", "ä".repeat(3_999));
    let whole = b.post(
        &path,
        json!({ "tasks": [{ "title": "Long", "detail": format!("  {most}\r\n") }] }),
    );
    assert_eq!(whole["tasks"][0]["detail"], most);
    let longer = json!({ "tasks": [{ "title": "Short" }, { "title": "Long", "detail": format!("{most} and more") }] });
    assert_eq!(
        b.refused("POST", &path, longer),
        "task 2: `detail` has 4009 characters, at most 4000 are allowed"
    );
    for (body, says) in [
        (
            json!({ "tasks": [{ "title": "A", "detail": 7 }] }),
            "task 1: `detail` must be a text",
        ),
        (
            json!({ "tasks": [{ "title": "A" }, { "title": "B", "detail": ["x"] }] }),
            "task 2: `detail` must be a text",
        ),
        (
            json!({ "tasks": [{ "title": "A", "skip": "yes" }] }),
            "task 1: `skip` must be true or false",
        ),
        (
            json!({ "tasks": [{ "title": "A", "skip": 1 }] }),
            "task 1: `skip` must be true or false",
        ),
    ] {
        let error = b.refused("POST", &path, body.clone());
        assert!(error.contains(says), "{body}: {error}");
    }
    assert_eq!(b.read(&id)["tasks"], whole["tasks"]);
}

#[test]
fn a_plan_edited_by_hand_keeps_what_the_list_alone_changed() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    let plan = "# Goal\nKeep entries.\n\n## Tasks\n\
                1. Keep the entry\n   Files: src/cache.rs\n   Change `put`.\n\
                2. Test it\n   Files: tests/cache.rs\n   Run the tests.\n\
                3. Say so\n   In the guide.";
    let planned = b.post(&path, json!({ "plan": plan }));
    let read = json!([
        { "title": "Keep the entry", "files": ["src/cache.rs"], "done": false, "detail": "Change `put`." },
        { "title": "Test it", "files": ["tests/cache.rs"], "done": false, "detail": "Run the tests." },
        { "title": "Say so", "files": [], "done": false, "detail": "In the guide." },
    ]);
    assert_eq!(planned["tasks"], read);

    // As the app does it: a proposal for the second task is accepted (another title,
    // other files, another detail) and the task is ticked, the first task gets another
    // file by hand, and the third is left out. Only `tasks` is sent, so the text of the
    // plan keeps its old wording.
    let mine = json!([
        { "title": "Keep the entry", "files": ["src/cache.rs", "src/store.rs"], "done": false,
          "detail": "Change `put`." },
        { "title": "Test the cache with two entries", "files": ["tests/two.rs"], "done": true,
          "detail": "Add a test that puts two entries." },
        { "title": "Say so", "files": [], "done": false, "detail": "In the guide.", "skip": true },
    ]);
    let changed = b.post(&path, json!({ "tasks": mine }));
    assert_eq!((&changed["tasks"], &changed["plan"]), (&mine, &json!(plan)));

    // "Edit" on the plan sends the text alone. One word of the goal is another one: the
    // tasks stay as they are, all of them.
    let goal = plan.replace("Keep entries.", "Keep all entries.");
    let edited = b.post(&path, json!({ "plan": goal }));
    assert_eq!(edited["tasks"], mine);
    assert_eq!(edited["plan"], goal);
    assert_eq!(b.read(&id)["tasks"], mine);
    // A task more in the text: what the text did not change stays as well.
    let more = format!("{goal}\n4. Measure it\n   Twice.");
    let edited = b.post(&path, json!({ "plan": more }));
    let mut longer = mine.clone();
    let added = json!({ "title": "Measure it", "files": [], "done": false, "detail": "Twice." });
    longer.as_array_mut().unwrap().push(added);
    assert_eq!(edited["tasks"], longer);
    // Where the text itself says another thing of a task, that is the newer hand.
    let other = more.replace("   Files: src/cache.rs\n", "   Files: src/cache.rs, src/lib.rs\n");
    let edited = b.post(&path, json!({ "plan": other }));
    longer[0]["files"] = json!(["src/cache.rs", "src/lib.rs"]);
    assert_eq!(edited["tasks"], longer);
}

#[test]
fn a_numbered_line_under_a_task_is_its_detail_and_no_task() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    // The lines under a task as a model may well write them: a numbered list, set in like
    // the line of files, and a command with a `#` line above it.
    let plan = "# Goal\nKeep entries.\n\n## Tasks\n\
                1. Keep the entry\n   Files: src/cache.rs\n   1. Change `put`.\n   2. Check with:\n   \
                # from the folder of the crate\n   cargo test cache\n\
                2. Test it\n\t1) With two entries.\n\
                3. Say so";
    b.behave(&says(&[answer(plan)]));
    b.run(&id, json!({ "mode": "plan" }));
    let planned = b.ended(&id);
    assert_eq!(planned["run"]["state"], "idle", "{planned}");
    assert_eq!(
        planned["tasks"],
        json!([
            { "title": "Keep the entry", "files": ["src/cache.rs"], "done": false,
              "detail": "1. Change `put`.\n2. Check with:\n# from the folder of the crate\ncargo test cache" },
            { "title": "Test it", "files": [], "done": false, "detail": "1) With two entries." },
            { "title": "Say so", "files": [], "done": false },
        ])
    );
    // Approved, each task is one run: no line of a detail is sent as a task of its own.
    b.behave(common::ANSWER);
    b.run(&id, json!({ "mode": "work", "queue": true }));
    let done = common::until("the queue is done", || {
        let issue = b.read(&id);
        (issue["queue"]["state"] == "done" && issue["run"]["state"] != "running").then_some(issue)
    });
    assert_eq!((marks(&done), b.calls()), (vec![true, true, true], 4));
}

#[test]
fn a_plan_gives_its_tasks_their_details() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    // As a model writes it: the line of files first or in between, a list or plain lines.
    let plan = "# Goal\nKeep entries.\n\n## Tasks\n\
                1. Keep the entry in `Cache::put`\n   Files: src/cache.rs\n   - Change `put` so that it keeps the entry.\n   \
                - Check: `cargo test cache` passes.\n\
                2. Say so in the guide\n   One paragraph under Caching.\n   Files: docs/guide.md\n   Check: the guide \
                names the limit.\n\
                3. Test it\n\nThat is the whole plan.";
    b.behave(&says(&[answer(plan)]));
    b.run(&id, json!({ "mode": "plan" }));
    let planned = b.ended(&id);
    let tasks = json!([
        { "title": "Keep the entry in `Cache::put`", "files": ["src/cache.rs"], "done": false,
          "detail": "- Change `put` so that it keeps the entry.\n- Check: `cargo test cache` passes." },
        { "title": "Say so in the guide", "files": ["docs/guide.md"], "done": false,
          "detail": "One paragraph under Caching.\nCheck: the guide names the limit." },
        { "title": "Test it", "files": [], "done": false },
    ]);
    assert_eq!(planned["tasks"], tasks);
    assert_eq!(planned["plan"], plan, "the plan is kept whole");
    // The model was asked for these lines.
    let asked = b.called(1).stdin;
    assert!(
        asked.contains("Under each task then two to five short lines, set in like the line of files"),
        "{asked}"
    );
    assert!(argus_board::is_board_prompt(&asked));

    // The developer writes a detail anew, leaves a task out and ticks one. A plan changed
    // by hand keeps all of that for a task whose title stands, as long as the plan says of
    // it what it said before.
    let mut mine = tasks.clone();
    mine[0]["detail"] = json!("Mine: keep it in `put`.");
    mine[0]["done"] = json!(true);
    mine[1]["skip"] = json!(true);
    mine[2]["detail"] = json!("With two entries.");
    b.post(&path, json!({ "tasks": mine }));
    let by_hand = b.post(
        &path,
        json!({ "plan": plan.replace("Keep entries.", "Keep all entries.") }),
    );
    assert_eq!(by_hand["tasks"], mine);
    // Where the plan gives a task other lines than before, those are the newer ones.
    let rewritten = by_hand["plan"].as_str().unwrap().replace(
        "   One paragraph under Caching.\n",
        "   Two paragraphs under Caching.\n",
    );
    let rewritten = rewritten.replace("3. Test it\n", "3. Test it\n   In `tests/cache.rs`.\n");
    let by_hand = b.post(&path, json!({ "plan": rewritten }));
    let mut newer = mine.clone();
    newer[1]["detail"] = json!("Two paragraphs under Caching.\nCheck: the guide names the limit.");
    newer[2]["detail"] = json!("In `tests/cache.rs`.");
    assert_eq!(by_hand["tasks"], newer);
    assert_eq!(by_hand["tasks"][1]["skip"], true);
    assert_eq!(by_hand["tasks"][0]["done"], true);
    // A task that is worded anew is a new one: the detail of the plan, no mark.
    let reworded = rewritten.replace("2. Say so in the guide", "2. Say so in the guide and the notes");
    let by_hand = b.post(&path, json!({ "plan": reworded }));
    assert_eq!(
        by_hand["tasks"][1],
        json!({
            "title": "Say so in the guide and the notes", "files": ["docs/guide.md"], "done": false,
            "detail": "Two paragraphs under Caching.\nCheck: the guide names the limit.",
        })
    );

    // The work on all tasks at once is given the details, and told what is left out.
    let mut tasks = by_hand["tasks"].clone();
    tasks[1]["skip"] = json!(true);
    b.post(&path, json!({ "plan": "1. Do it", "tasks": tasks }));
    b.behave(common::ANSWER);
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    let told = b.called(2).stdin;
    let written =
        "<tasks>\n1. Keep the entry in `Cache::put` (done)\n   Files: src/cache.rs\n   Mine: keep it in `put`.\n\
                   2. Say so in the guide and the notes (left out)\n   Files: docs/guide.md\n   Two paragraphs under \
                   Caching.\n   Check: the guide names the limit.\n\
                   3. Test it\n   In `tests/cache.rs`.\n</tasks>\n\n\
                   These are the tasks of the plan as the developer has them now.";
    assert!(told.contains(written), "{told}");
    assert!(
        told.ends_with("Do not do a task marked as left out: the developer chose that.\n"),
        "{told}"
    );
}
