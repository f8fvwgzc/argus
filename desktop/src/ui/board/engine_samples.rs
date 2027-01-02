//! The answers of a real engine, read with the app's own types.
//!
//! The samples in `desktop/fixtures/engine/` are what an engine built from this repository
//! answered over HTTP, byte for byte but for two things: the folders are invented ones
//! (`/work/shop`), and the JSON is written on several lines.
//!
//! Those of 0.6.0 were taken in this order: a folder with three services became a project; its
//! board got columns of its own; issues were made with a column, a service and tasks, and one
//! was moved; the board, the conversation of an issue and what came after its run were read; the
//! project was removed again.
//!
//! Those of 0.7.0 (`plan-*`, `refine-*`, `queue-*`) come from an engine that had a script in the
//! place of each model program, which answered at once in the form a model is asked for. A plan
//! run gave an issue its tasks with their details; one task was left out, and another issue got
//! tasks by hand; a model rewrote a task, once well, once not in the form, once the other
//! program; the proposal was accepted and dropped; the plan was approved and its three chosen
//! tasks ran one by one. A second issue was approved with a message, stopped in its second task,
//! continued, failed in its third, continued, and the engine was ended and started again while
//! the fourth ran.
//!
//! Those of 0.10.1 (`place-*`) say where the work on an issue will be done. Four projects were
//! made: over a folder without a repository, one with two repositories in it, a repository, and
//! a folder that was deleted then. The first one was made a repository, the issue of the second
//! one got one of the two, and the third one refused to be made a repository once more.
//!
//! Every type of the wire is tolerant (see [`crate::api::models`]), so "it parses" says little: a key the
//! type does not know is dropped without a word, and a value of another shape becomes the
//! default. [`lost`] is the check that says more: what was read is written again and compared
//! with what the engine sent, key for key.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::card;
use super::conversation::{QueueLine, is_plan_page, queue_line};
use super::data::{cards, shown_in};
use super::ground;
use super::marks::{self, Kind};
use super::panel::{chip_label, chip_state};
use super::plan::{self, Chosen, Mark};
use super::stages::{Stage, stage};
use crate::api::board::{
    self, After, AfterChanges, BoardContext, BoardResponse, ColumnsResponse, Issue, IssueDetail, KINDS, Placed, Refine,
    WorkPlace, default_columns,
};
use crate::api::models::{ErrorBody, Health, from_value};
use crate::api::projects::{Project, ProjectAnswer, ProjectDetail, ProjectRemoved, ProjectsResponse};
use crate::api::reviewer::{ReviewItem, ReviewTokens};
use crate::scope::Scope;

macro_rules! sample {
    ($name:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/engine/", $name, ".json"))
    };
}

/// The places where `kept` does not hold what `sent` holds: a key that is gone, a list of
/// another length, a value that came out as another one. Numbers are compared by their value
/// (`1` is `1.0`). A key that only `kept` has is a field the engine did not send: no loss.
fn lost(sent: &Value, kept: &Value, at: &str, out: &mut Vec<String>) {
    match (sent, kept) {
        (Value::Object(sent), Value::Object(kept)) => {
            for (key, value) in sent {
                let at = format!("{at}.{key}");
                match kept.get(key) {
                    Some(kept) => lost(value, kept, &at, out),
                    None => out.push(format!("{at} is dropped")),
                }
            }
        }
        (Value::Array(sent), Value::Array(kept)) if sent.len() == kept.len() => {
            for (n, (sent, kept)) in sent.iter().zip(kept).enumerate() {
                lost(sent, kept, &format!("{at}[{n}]"), out);
            }
        }
        (Value::Number(sent), Value::Number(kept)) if sent.as_f64() == kept.as_f64() => {}
        (sent, kept) if sent == kept => {}
        (sent, kept) => out.push(format!("{at}: {sent} was read as {kept}")),
    }
}

/// Reads a sample as `T`, and fails with the list of what `T` did not keep of it.
fn read<T: DeserializeOwned + Default + Serialize>(name: &str, text: &str) -> T {
    let sent: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} is not JSON: {e}"));
    let read: T = from_value(&sent);
    let mut gone = Vec::new();
    lost(&sent, &serde_json::to_value(&read).unwrap(), name, &mut gone);
    assert!(
        gone.is_empty(),
        "the app does not keep all of {name}:\n{}",
        gone.join("\n")
    );
    read
}

#[test]
fn the_check_itself_finds_a_dropped_key_and_a_value_read_as_another() {
    let sent: Value = serde_json::from_str(r#"{"ok":"yes","name":null,"later":{"x":1},"api":7}"#).unwrap();
    let read: Health = from_value(&sent);
    let mut gone = Vec::new();
    lost(&sent, &serde_json::to_value(&read).unwrap(), "health", &mut gone);
    assert_eq!(
        gone,
        [
            "health.ok: \"yes\" was read as false",
            "health.later is dropped",
            "health.api: 7 was read as \"7\""
        ]
    );
}

#[test]
fn nothing_of_this_machine_is_in_the_samples() {
    let all = [
        sample!("health"),
        sample!("project-made"),
        sample!("projects"),
        sample!("project"),
        sample!("project-named"),
        sample!("project-removed"),
        sample!("projects-after"),
        sample!("board-new"),
        sample!("columns-saved"),
        sample!("columns-refused"),
        sample!("issue-made"),
        sample!("issue-moved"),
        sample!("context-made"),
        sample!("board"),
        sample!("board-all"),
        sample!("board-worktree"),
        sample!("issue-items"),
        sample!("after-planned"),
        sample!("after-worktree"),
        sample!("after-unknown"),
        sample!("place-folder"),
        sample!("place-several"),
        sample!("place-ready"),
        sample!("place-gone"),
        sample!("place-made"),
        sample!("place-moved"),
        sample!("place-refused"),
    ];
    for text in all {
        for word in ["/private", "/tmp", "/Users", "/home/", "127.0.0.1", "localhost"] {
            assert!(!text.contains(word), "{word} in a sample");
        }
    }
}

#[test]
fn the_engine_says_who_it_is() {
    let health: Health = read("health", sample!("health"));
    assert!(health.ok);
    assert_eq!(health.name.as_deref(), Some("argus"));
    assert_eq!(health.api.as_deref(), Some("/argus/api"));
}

#[test]
fn a_folder_with_three_services_becomes_a_project_and_is_listed_with_them() {
    let made: ProjectAnswer = read("project-made", sample!("project-made"));
    let project = &made.project;
    assert_eq!((project.name.as_str(), project.root.as_str()), ("Shop", "/work/shop"));
    assert!(project.made && !project.missing);
    // The folder is a git repository: the project is the one of that repository.
    assert_eq!(project.key_kind, "git");
    assert_eq!(project.default_branch.as_deref(), Some("main"));
    let services: Vec<(&str, &str)> = project
        .services
        .iter()
        .map(|s| (s.name.as_str(), s.path.as_str()))
        .collect();
    assert_eq!(
        services,
        [
            ("api", "services/api"),
            ("web", "services/web"),
            ("worker", "services/worker")
        ]
    );
    assert_eq!(project.service_name("services/worker"), "worker");

    let list: ProjectsResponse = read("projects", sample!("projects"));
    assert_eq!(
        list.projects,
        std::slice::from_ref(&made.project),
        "the list has the project as it was answered"
    );
    assert!(list.scanned_at > 0);
}

#[test]
fn the_project_alone_comes_with_its_worktrees_and_branches() {
    let detail: ProjectDetail = read("project", sample!("project"));
    assert!(detail.sessions.is_empty(), "Codex never worked there");
    let kinds: Vec<&str> = detail.worktrees.iter().map(|w| w.kind.as_str()).collect();
    assert_eq!(kinds, ["main", "linked"]);
    let linked = &detail.worktrees[1];
    assert_eq!(linked.path, "/work/shop-faster-search");
    assert_eq!(linked.branch.as_deref(), Some("faster-search"));
    assert_eq!((linked.dirty, linked.ahead_default, linked.behind_default), (1, 1, 1));
    assert_eq!(linked.changed_files, ["services/web/src/page.js"]);
    let branches: Vec<(&str, bool)> = detail.branches.iter().map(|b| (b.name.as_str(), b.merged)).collect();
    assert_eq!(branches, [("faster-search", false), ("main", true)]);
}

#[test]
fn a_name_of_ones_own_and_the_graph_come_with_the_project() {
    let named: ProjectAnswer = read("project-named", sample!("project-named"));
    assert_eq!(named.project.name, "Shop monorepo");
    // The first issue made the engine read the folder: the project has a graph from then on.
    let graph = named.project.graph.as_ref().expect("a graph");
    assert!(graph.files > 0 && graph.symbols > 0);
}

#[test]
fn a_removed_project_can_stay_listed_under_the_name_that_is_found() {
    let removed: ProjectRemoved = read("project-removed", sample!("project-removed"));
    assert!(removed.removed && removed.listed, "Argus has a graph of its folder");
    let list: ProjectsResponse = read("projects-after", sample!("projects-after"));
    let project: &Project = &list.projects[0];
    assert_eq!(project.name, "shop", "the name of the folder again");
    assert!(!project.made, "and it can not be removed a second time");
    assert_eq!(project.services.len(), 3, "its services are found as before");
}

#[test]
fn a_new_board_has_the_six_columns_and_takes_columns_of_its_own() {
    let new: BoardResponse = read("board-new", sample!("board-new"));
    assert!(new.issues.is_empty() && new.contexts.is_empty());
    assert_eq!(new.columns, default_columns());
    assert_eq!(new.codex.path, None, "the lab has no Codex");

    let saved: ColumnsResponse = read("columns-saved", sample!("columns-saved"));
    let columns: Vec<(&str, &str, &str)> = saved
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.kind.as_str(), c.color.as_str()))
        .collect();
    assert_eq!(
        columns,
        [
            ("Ideas", "backlog", "grey"),
            ("Next up", "todo", "teal"),
            ("Doing", "in_progress", "navy"),
            ("In review", "in_progress", "violet"),
            ("Shipped", "done", "green"),
        ]
    );
    // A column that had an id keeps it; a new one gets an id of 16 hex digits.
    assert_eq!(
        (saved.columns[0].id.as_str(), saved.columns[4].id.as_str()),
        ("backlog", "done")
    );
    for made in &saved.columns[1..4] {
        assert!(
            made.id.len() == 16 && made.id.chars().all(|c| c.is_ascii_hexdigit()),
            "{}",
            made.id
        );
    }
    assert!(saved.columns.iter().all(|c| KINDS.contains(&c.kind.as_str())));

    // What the engine refuses comes as words the page can show.
    let refused: ErrorBody = read("columns-refused", sample!("columns-refused"));
    assert!(
        refused.error.starts_with("column 1: `color` must be"),
        "{}",
        refused.error
    );
}

#[test]
fn an_issue_is_made_with_a_column_a_service_and_tasks_and_moves_with_its_column() {
    let columns = read::<ColumnsResponse>("columns-saved", sample!("columns-saved")).columns;
    let made: Issue = read("issue-made", sample!("issue-made"));
    assert_eq!(
        (made.number, made.status.as_str()),
        (1, "todo"),
        "the kind of its column"
    );
    assert_eq!(columns[shown_in(&columns, &made)].name, "Next up");
    assert_eq!(made.service, "services/api");
    assert_eq!(made.tasks_done(), (0, 3));
    assert_eq!(
        made.tasks[1].files,
        ["services/api/src/search.js", "config/limits.toml"]
    );
    assert!(!made.has_worktree() && !made.is_running() && made.is_open());
    assert_eq!(
        made.branch.as_deref(),
        Some(""),
        "no branch yet: an empty text, not null"
    );
    // Nothing can run in the lab, and each kind of work says why.
    assert!(
        made.routes
            .plan
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("No model is set up yet"))
    );
    assert!(made.routes.work.error.is_some() && made.routes.work.pick.is_none());

    let moved: Issue = read("issue-moved", sample!("issue-moved"));
    assert_eq!(moved.id, made.id);
    assert_eq!(moved.status, "in_progress");
    assert_eq!(columns[shown_in(&columns, &moved)].name, "Doing");
    assert_eq!(moved.position, 2.0, "behind the issue that stood there");
}

#[test]
fn the_board_of_the_project_puts_every_issue_into_one_of_its_columns() {
    let board: BoardResponse = read("board", sample!("board"));
    let columns = board.columns();
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Ideas", "Next up", "Doing", "In review", "Shipped"]);
    let project = board.issues[0].project_id.clone();
    let shown: Vec<Vec<i64>> = (0..columns.len())
        .map(|at| {
            cards(&board.issues, &columns, at, &Scope::of(&project))
                .iter()
                .map(|i| i.number)
                .collect()
        })
        .collect();
    // Number 2 is on hold, and this board has no column of that kind: it stands in the first.
    assert_eq!(shown, [vec![2], vec![1], vec![3], vec![], vec![]]);
    let held = board.issues.iter().find(|i| i.number == 2).unwrap();
    assert_eq!((held.status.as_str(), held.column.as_str()), ("hold", ""));
    // The engine sends the issues in the order of the columns they are shown in.
    let order: Vec<usize> = board.issues.iter().map(|i| shown_in(&columns, i)).collect();
    assert!(order.is_sorted(), "{order:?}");

    let planned = board.issues.iter().find(|i| i.number == 1).unwrap();
    assert_eq!(planned.tasks_done(), (1, 3), "one task was ticked");
    assert!(planned.plan.contains("## Tasks"));
    assert_eq!(planned.contexts, std::slice::from_ref(&board.contexts[0].id));
    assert_eq!(card::facts(planned, None, None), ["plan 1/3"]);
    assert_eq!(card::facts(held, None, None), ["no plan yet"]);
    let context: BoardContext = read("context-made", sample!("context-made"));
    assert_eq!(board.contexts, [context]);
}

#[test]
fn all_projects_together_have_the_six_columns_of_the_kinds() {
    let all: BoardResponse = read("board-all", sample!("board-all"));
    let columns = all.columns();
    assert_eq!(columns, default_columns());
    let shown: Vec<Vec<i64>> = (0..columns.len())
        .map(|at| {
            cards(&all.issues, &columns, at, &Scope::default())
                .iter()
                .map(|i| i.number)
                .collect()
        })
        .collect();
    assert_eq!(
        shown,
        [vec![], vec![1], vec![3], vec![2], vec![], vec![]],
        "by kind alone"
    );
}

#[test]
fn the_conversation_of_an_issue_that_nobody_talked_in_is_empty() {
    let detail: IssueDetail = read("issue-items", sample!("issue-items"));
    assert!(detail.items.is_empty());
    assert_eq!(detail.issue.number, 1);
    assert_eq!(stage(&detail.issue, None), Stage::Plan);
}

#[test]
fn after_the_run_nothing_is_known_of_an_issue_without_a_worktree() {
    let after: After = read("after-planned", sample!("after-planned"));
    // Only the branch it would be compared with: the answer is 200, not an error.
    assert_eq!(after.base, "main");
    assert_eq!(
        After {
            base: String::new(),
            ..after.clone()
        },
        After::default()
    );
    assert!(!after.has_changes() && !after.has_conflicts() && !after.has_findings());

    // An issue that is not there is refused with 400 and these words.
    let unknown: ErrorBody = read("after-unknown", sample!("after-unknown"));
    assert!(unknown.error.starts_with("no such issue: "), "{}", unknown.error);
}

#[test]
fn the_page_says_what_the_folder_of_an_issue_is_missing() {
    let folder: WorkPlace = read("place-folder", sample!("place-folder"));
    let several: WorkPlace = read("place-several", sample!("place-several"));
    let gone: WorkPlace = read("place-gone", sample!("place-gone"));
    let card = |place: &WorkPlace| ground::needs(place).expect("a card");
    assert_eq!(card(&folder).title, "This project has no git repository yet");
    assert_eq!(card(&folder).set_up, Some("Make this folder a repository"));
    assert_eq!(card(&several).title, "Which repository is this issue for?");
    assert_eq!(card(&several).set_up, None);
    let inside: Vec<String> = card(&several).inside.into_iter().map(|one| one.name).collect();
    assert_eq!(inside, ["api", "web"]);
    assert_eq!(card(&gone).title, "The folder of this project is gone");
    assert!(card(&gone).text.contains("/work/moved"), "{}", card(&gone).text);

    let ready: WorkPlace = read("place-ready", sample!("place-ready"));
    assert!(ground::needs(&ready).is_none());
    let names = [ready.on.as_str(), ready.branch.as_str(), ready.from.as_str()];
    assert_eq!(names, ["main", "argus/1-show-the-total", "main"]);

    let made: Placed = read("place-made", sample!("place-made"));
    assert!(
        made.text.starts_with("Notes is a git repository now, with 2 files"),
        "{}",
        made.text
    );
    // The file with the password: the message stays until it is read.
    assert!(
        made.left_out == 1 && made.text.contains("Left out: .env"),
        "{}",
        made.text
    );
    let moved: Placed = read("place-moved", sample!("place-moved"));
    assert_eq!((moved.issue.title.as_str(), moved.left_out), ("Two services", 0));
    assert_eq!(moved.text, "This issue is in api now.");
    let refused: ErrorBody = read("place-refused", sample!("place-refused"));
    assert_eq!(refused.error, "shop is a git repository with commits already");
}

#[test]
fn a_worktree_that_does_not_merge_into_main_names_its_files() {
    let board: BoardResponse = read("board-worktree", sample!("board-worktree"));
    let issue = board
        .issues
        .iter()
        .find(|i| i.has_worktree())
        .expect("the issue with a worktree");
    assert_eq!(issue.worktree.as_deref(), Some("/work/shop-faster-search"));
    let after: After = read("after-worktree", sample!("after-worktree"));
    assert_eq!(
        after.changes,
        Some(AfterChanges {
            files: 3,
            added: 5,
            removed: 4
        }),
        "committed and not committed work together"
    );
    assert!(after.has_conflicts());
    let conflicts = after.conflicts.as_ref().unwrap();
    assert_eq!(conflicts.files, ["config/limits.toml"]);
    assert!(conflicts.checked_at > 0);
    assert!(after.pull_request.is_none() && after.review.is_none() && after.profile.is_none());
    // Files are changed, nothing runs, no pull request and no review: the flame graph is next.
    assert_eq!(stage(issue, Some(&after)), Stage::Speed);
    assert_eq!(stage(issue, None), Stage::Run, "until the engine has said so");
    assert_eq!(card::facts(issue, Some(&after), None), ["task 1 of 2"]);
}

// --- 0.7.0: details and choices of tasks, a task rewritten by a model, the queue of a plan ---

/// Every sample of 0.7.0.
const OF_0_7_0: [&str; 21] = [
    sample!("plan-items"),
    sample!("plan-task-left-out"),
    sample!("plan-tasks-by-hand"),
    sample!("plan-tasks-refused"),
    sample!("refine-started"),
    sample!("refine-items-running"),
    sample!("refine-refused"),
    sample!("refine-items-done"),
    sample!("refine-deleted"),
    sample!("refine-items-accepted"),
    sample!("refine-items-failed"),
    sample!("refine-items-other-cli"),
    sample!("queue-approved"),
    sample!("queue-refused-running"),
    sample!("queue-items-on"),
    sample!("queue-items-done"),
    sample!("queue-refused-nothing-left"),
    sample!("queue-items-stopped"),
    sample!("queue-board"),
    sample!("queue-items-failed"),
    sample!("queue-items-restarted"),
];

#[test]
fn nothing_of_this_machine_is_in_the_samples_of_0_7_0() {
    for text in OF_0_7_0 {
        for word in ["/private", "/tmp", "/Users", "/home/", "127.0.0.1", "localhost"] {
            assert!(!text.contains(word), "{word} in a sample");
        }
    }
}

/// Reads a conversation like [`read`], and lets the one known difference pass: a row that counts
/// no tokens says `"tokens": null`, and the app reads that as a count of zeros. Every other place
/// must be kept, and the rows that pass must be exactly those the engine sent without a count.
fn read_talk(name: &str, text: &str) -> IssueDetail {
    let sent: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} is not JSON: {e}"));
    let read: IssueDetail = from_value(&sent);
    let mut gone = Vec::new();
    lost(&sent, &serde_json::to_value(&read).unwrap(), name, &mut gone);
    let (zeros, other): (Vec<String>, Vec<String>) = gone
        .into_iter()
        .partition(|place| place.contains("].tokens: null was read as {"));
    assert!(
        other.is_empty(),
        "the app does not keep all of {name}:\n{}",
        other.join("\n")
    );
    let rows = sent["items"].as_array().expect("rows");
    let without = rows.iter().filter(|row| row["tokens"].is_null()).count();
    assert_eq!(zeros.len(), without, "{name}: {zeros:?}");
    for row in read.items.iter().zip(rows).filter(|(_, sent)| sent["tokens"].is_null()) {
        assert_eq!(row.0.tokens, ReviewTokens::default(), "{name}");
    }
    read
}

/// What the developer said in a conversation, row by row.
fn asked(items: &[ReviewItem]) -> Vec<&str> {
    let rows = items.iter().filter(|row| row.kind == "user");
    rows.map(|row| row.text.as_str()).collect()
}

/// The mark in front of each task, in order.
fn marks_of(issue: &Issue) -> Vec<Mark> {
    (0..issue.tasks.len()).map(|at| plan::mark(issue, at)).collect()
}

/// The keys of the task at `at` as the engine wrote them.
fn keys_of_task(sent: &Value, at: usize) -> Vec<&str> {
    let task = sent["tasks"][at].as_object().expect("a task");
    task.keys().map(String::as_str).collect()
}

#[test]
fn a_plan_run_gives_each_task_the_lines_under_it_as_its_detail() {
    let planned: IssueDetail = read_talk("plan-items", sample!("plan-items"));
    let issue = &planned.issue;
    assert!(issue.plan.starts_with("# Goal\n") && issue.plan.contains("\n## Tasks\n1. Measure the search call\n"));
    let titles: Vec<&str> = issue.tasks.iter().map(|task| task.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Measure the search call",
            "Keep the last answers",
            "Show the time on the page",
            "Say so in the guide"
        ]
    );
    assert_eq!(
        issue.tasks[0].detail,
        "Write down the time of each call in `search`.\nCheck: the log has one line for each call."
    );
    assert_eq!(
        issue.tasks[1].files,
        ["services/api/src/search.js", "config/limits.toml"],
        "the line of files is no part of the detail"
    );
    // A task that changes no file has its detail all the same.
    assert!(issue.tasks[3].files.is_empty());
    assert_eq!(
        issue.tasks[3].detail,
        "One paragraph in the guide of the repository.\nCheck: the guide names the limit."
    );
    assert!(issue.tasks.iter().all(|task| !task.done && !task.skip));
    // Nothing is approved: no queue, no folder of its own, and the page is the plan.
    assert!(issue.queue.is_none() && planned.refine.is_none());
    assert!(issue.awaits_approval() && is_plan_page(issue, false) && !issue.is_running());
    assert_eq!(stage(issue, None), Stage::Plan);
    assert_eq!(plan::chosen_line(&issue.tasks).as_deref(), Some("4 of 4 chosen"));
    assert_eq!(Chosen::of(&issue.tasks), Chosen::All);
    assert_eq!(issue.next_task(), Some(0));
    // The conversation of the plan run is there, though the page of a plan does not show it.
    let kinds: Vec<&str> = planned.items.iter().map(|row| row.kind.as_str()).collect();
    assert_eq!(kinds, ["user", "run", "tool", "assistant", "assistant"]);
    assert_eq!(asked(&planned.items), ["Make a plan"]);
    // The last answer is the plan; the plan is kept without the line break at its end.
    assert_eq!(planned.items[4].text.trim_end(), issue.plan);
    assert!(planned.items[4].text.ends_with('\n'));
}

#[test]
fn a_task_that_is_left_out_says_so_and_a_plain_one_is_written_as_in_0_6_0() {
    // The app sent the whole list with the mark on the last task; the engine answers the issue.
    let chosen: Issue = read("plan-task-left-out", sample!("plan-task-left-out"));
    assert!(chosen.tasks[3].skip && !chosen.tasks[3].is_chosen() && !chosen.tasks[3].detail.is_empty());
    assert_eq!(chosen.tasks_chosen(), (3, 4));
    assert_eq!(plan::chosen_line(&chosen.tasks).as_deref(), Some("3 of 4 chosen"));
    assert_eq!(Chosen::of(&chosen.tasks), Chosen::Some);
    assert_eq!(
        marks_of(&chosen),
        [
            Mark::Chosen(true),
            Mark::Chosen(true),
            Mark::Chosen(true),
            Mark::Chosen(false)
        ]
    );
    assert!(chosen.queue.is_none(), "choosing approves nothing");

    // Four tasks made by hand: a plain one, one with a detail, one left out, and one that was
    // sent with an empty detail and `"skip": false`.
    let text = sample!("plan-tasks-by-hand");
    let sent: Value = serde_json::from_str(text).unwrap();
    let made: Issue = read("plan-tasks-by-hand", text);
    assert_eq!(keys_of_task(&sent, 0), ["title", "files", "done"], "as in 0.6.0");
    assert_eq!(keys_of_task(&sent, 1), ["title", "files", "done", "detail"]);
    assert_eq!(keys_of_task(&sent, 2), ["title", "files", "done", "detail", "skip"]);
    assert_eq!(
        keys_of_task(&sent, 3),
        ["title", "files", "done"],
        "an empty detail and a mark that is not set are not written"
    );
    assert_eq!(
        made.tasks[1].detail,
        "Keep the number of tries with the job.\nCheck: a job is tried three times at most."
    );
    assert!(made.tasks[2].skip && made.tasks[3].done && !made.tasks[3].skip);
    assert_eq!(made.tasks_done(), (1, 4));
    assert_eq!(
        made.tasks_chosen(),
        (2, 4),
        "neither the one left out nor the one that is done"
    );
    assert_eq!(plan::chosen_line(&made.tasks).as_deref(), Some("2 of 4 chosen, 1 done"));
    // What the app sends when the list changes is the list as the engine wrote it, key for key.
    assert_eq!(board::tasks_fields(&made.tasks)["tasks"], sent["tasks"]);

    let refused: ErrorBody = read("plan-tasks-refused", sample!("plan-tasks-refused"));
    assert_eq!(refused.error, "task 1: `detail` must be a text");
}

#[test]
fn a_model_rewrites_one_task_beside_the_issue_and_the_proposal_comes_with_the_conversation() {
    // The answer of the request: it runs, and names who answers.
    let started: Refine = read("refine-started", sample!("refine-started"));
    assert!(started.is_running() && !started.is_done() && !started.is_failed());
    assert_eq!((started.place(), started.by.as_str()), (Some(1), "codex"));
    assert!(started.title.is_empty() && started.files.is_empty() && started.detail.is_empty());
    assert_eq!(started.error, None);

    // While it runs the conversation carries the same, and a second one is refused.
    let running: IssueDetail = read_talk("refine-items-running", sample!("refine-items-running"));
    assert_eq!(running.refine.as_ref(), Some(&started));
    let refused: ErrorBody = read("refine-refused", sample!("refine-refused"));
    assert_eq!(
        refused.error,
        "a model rewrites a task of this issue already, wait for it or drop that"
    );

    // The proposal: title, files and detail of the one task.
    let done: IssueDetail = read_talk("refine-items-done", sample!("refine-items-done"));
    let proposal = done.refine.as_ref().expect("a proposal");
    assert!(proposal.is_done() && proposal.error.is_none());
    assert_eq!((proposal.place(), proposal.by.as_str()), (Some(1), "codex"));
    assert_eq!(proposal.title, "Keep the last answers for five minutes");
    assert_eq!(proposal.files, ["services/api/src/search.js", "config/limits.toml"]);
    assert_eq!(
        proposal.detail,
        "Keep the last twenty answers for five minutes.\nRead the time from `config/limits.toml`.\n\
         Check: a second call with the same words is answered from them."
    );
    // Nothing of the issue changed, and nothing was said in its conversation.
    assert_eq!(done.issue, running.issue);
    assert_eq!(done.items, running.items);
    let task = &done.issue.tasks[1];
    assert_eq!(task.title, "Keep the last answers");
    // The marks of the sheet: what goes and what comes, and the rest stays as it is.
    let title = marks::diff(&task.title, &proposal.title);
    assert!(marks::changed(&title));
    assert_eq!(marks::without(&title, Kind::Gone), proposal.title);
    assert_eq!(marks::without(&title, Kind::New), task.title);
    let detail = marks::diff(&task.detail, &proposal.detail);
    assert_eq!(marks::without(&detail, Kind::Gone), proposal.detail);
    assert_eq!(marks::without(&detail, Kind::New), task.detail);
    let files = marks::diff(&plan::files_line(&task.files), &plan::files_line(&proposal.files));
    assert!(!marks::changed(&files), "the files stay");

    // Accepted: the app sent the tasks with the proposal, then dropped it.
    let accepted = proposal.applied_to(task);
    assert!(!accepted.done && !accepted.skip);
    let dropped: Value = serde_json::from_str(sample!("refine-deleted")).unwrap();
    assert_eq!(dropped, serde_json::json!({ "deleted": true }));
    let after: IssueDetail = read_talk("refine-items-accepted", sample!("refine-items-accepted"));
    assert_eq!(after.refine, None, "the key is absent again");
    assert_eq!(after.issue.tasks[1], accepted);
    assert_eq!(after.issue.tasks[0], done.issue.tasks[0]);
    assert!(after.issue.tasks[3].skip, "the choice of the other tasks stays");
    assert!(after.issue.awaits_approval());
}

#[test]
fn a_proposal_that_was_not_written_says_why_and_the_other_program_is_named() {
    let failed: IssueDetail = read_talk("refine-items-failed", sample!("refine-items-failed"));
    let refine = failed.refine.as_ref().expect("a refine");
    assert!(refine.is_failed() && !refine.is_done() && !refine.is_running());
    assert_eq!(refine.place(), Some(0));
    assert_eq!(
        refine.error.as_deref(),
        Some("Codex did not answer in the form asked for. Try again, or say your ideas in other words.")
    );
    assert!(refine.title.is_empty() && refine.files.is_empty() && refine.detail.is_empty());

    let other: IssueDetail = read_talk("refine-items-other-cli", sample!("refine-items-other-cli"));
    let refine = other.refine.as_ref().expect("a refine");
    assert!(refine.is_done());
    assert_eq!((refine.by.as_str(), refine.place()), ("claude", Some(0)));
    assert_eq!(refine.title, "Try a failed job three times");
    assert_eq!(
        other.issue.pick.as_ref().map(|pick| pick.provider.as_str()),
        Some("claude")
    );
    // The task was a plain one: the proposal gives it a detail, its tick and its choice stay.
    let task = &other.issue.tasks[0];
    assert!(task.detail.is_empty());
    let accepted = refine.applied_to(task);
    assert_eq!(
        accepted.detail,
        "Wait one second before each new try.\nCheck: a job that fails twice ends well."
    );
    assert_eq!((accepted.done, accepted.skip), (task.done, task.skip));
    assert!(other.items.is_empty(), "a refine is no part of the conversation");
}

#[test]
fn an_approved_plan_sends_its_chosen_tasks_one_by_one() {
    // The answer of the approval: the queue is on at the first chosen task, and a run goes on.
    let approved: Issue = read("queue-approved", sample!("queue-approved"));
    let queue = approved.queue.as_ref().expect("a queue");
    assert!(queue.is_on() && !queue.can_continue() && !queue.is_failed());
    assert_eq!((queue.at, queue.why.as_str()), (Some(0), ""));
    assert!(approved.is_running() && approved.has_worktree() && !approved.awaits_approval());
    assert_eq!(approved.run.mode.as_deref(), Some("work"));
    assert_eq!(approved.status, "in_progress");
    assert_eq!(
        approved.worktree.as_deref(),
        Some("/data/worktrees/Shop/1-search-answers-in-half-the-time")
    );
    assert_eq!(approved.task_at_work(), Some(0));
    assert!(!is_plan_page(&approved, false));
    assert_eq!(stage(&approved, None), Stage::Run);
    assert_eq!(
        queue_line(&approved, false),
        Some(QueueLine::AtWork {
            number: 1,
            all: 4,
            title: "Measure the search call".into()
        })
    );
    assert_eq!(
        marks_of(&approved),
        [Mark::AtWork, Mark::Waiting, Mark::Waiting, Mark::LeftOut]
    );
    assert_eq!(chip_label(approved.tasks_done()), "Plan · 0 of 4");
    assert_eq!(chip_state(&approved).map(|state| state.1), None);
    // While it runs the same request is refused.
    let refused: ErrorBody = read("queue-refused-running", sample!("queue-refused-running"));
    assert_eq!(
        refused.error,
        "a model already works on this issue, stop that run or wait until it ends"
    );

    // The first task ended well: it is ticked, the queue stands at the second, the run goes on.
    let on: IssueDetail = read_talk("queue-items-on", sample!("queue-items-on"));
    let issue = &on.issue;
    assert_eq!(issue.queue.as_ref().and_then(|queue| queue.at), Some(1));
    assert!(issue.is_running() && issue.queue.as_ref().is_some_and(board::Queue::is_on));
    assert_eq!(issue.tasks_done(), (1, 4));
    assert_eq!(
        marks_of(issue),
        [Mark::Done, Mark::AtWork, Mark::Waiting, Mark::LeftOut]
    );
    assert_eq!(
        queue_line(issue, false),
        Some(QueueLine::AtWork {
            number: 2,
            all: 4,
            title: "Keep the last answers for five minutes".into()
        })
    );
    assert_eq!(
        asked(&on.items),
        [
            "Make a plan",
            "Task 1: Measure the search call",
            "Task 2: Keep the last answers for five minutes"
        ]
    );
    assert_eq!(chip_label(issue.tasks_done()), "Plan · 1 of 4");

    // The end: every chosen task is ticked, the one left out is not, and `at` names no task.
    let done: IssueDetail = read_talk("queue-items-done", sample!("queue-items-done"));
    let issue = &done.issue;
    let queue = issue.queue.as_ref().expect("a queue");
    assert_eq!((queue.state.as_str(), queue.at, queue.why.as_str()), ("done", None, ""));
    assert!(!queue.is_on() && !queue.can_continue() && !queue.is_failed());
    assert!(!issue.is_running() && issue.run.error.is_none());
    assert_eq!(issue.tasks_done(), (3, 4));
    assert!(issue.tasks[3].skip && !issue.tasks[3].done);
    assert_eq!(marks_of(issue), [Mark::Done, Mark::Done, Mark::Done, Mark::LeftOut]);
    assert_eq!((issue.task_at_work(), issue.next_task()), (None, None));
    assert_eq!(queue_line(issue, false), None, "nothing to say over the message box");
    assert_eq!(chip_state(issue).map(|state| state.1), Some("Done"));
    assert_eq!(
        asked(&done.items),
        [
            "Make a plan",
            "Task 1: Measure the search call",
            "Task 2: Keep the last answers for five minutes",
            "Task 3: Show the time on the page"
        ],
        "the task that was left out was never sent"
    );
    // Each task is a run of its own: its row, what the model did, and its answer.
    let kinds: Vec<&str> = done.items[5..].iter().map(|row| row.kind.as_str()).collect();
    assert_eq!(kinds, ["user", "run", "tool", "assistant"].repeat(3));
    // With nothing left the request is refused, in words the page can show.
    let nothing: ErrorBody = read("queue-refused-nothing-left", sample!("queue-refused-nothing-left"));
    assert_eq!(
        nothing.error,
        "no chosen task is left to do: choose a task of the plan, or take the mark off one"
    );
}

#[test]
fn a_queue_that_stopped_or_failed_waits_for_continue() {
    // Approved with words of the user: they stand under the line of the first task. Stopped by
    // the user while the second task ran.
    let stopped: IssueDetail = read_talk("queue-items-stopped", sample!("queue-items-stopped"));
    let issue = &stopped.issue;
    let queue = issue.queue.as_ref().expect("a queue");
    assert_eq!(
        (queue.state.as_str(), queue.at, queue.why.as_str()),
        ("stopped", Some(1), "")
    );
    assert!(queue.can_continue() && !queue.is_failed() && !queue.is_on());
    assert!(!issue.is_running() && issue.run.error.is_none());
    assert_eq!(
        asked(&stopped.items),
        [
            "Task 1: Read the tax rate\n\nMind the tests of the API service.",
            "Task 2: Work out the price with tax"
        ]
    );
    assert_eq!(issue.tasks_done(), (1, 4));
    assert_eq!((issue.task_at_work(), issue.next_task()), (None, Some(1)));
    assert_eq!(
        queue_line(issue, false),
        Some(QueueLine::Stopped {
            number: 2,
            title: "Work out the price with tax".into(),
            why: String::new()
        })
    );
    assert_eq!(chip_state(issue).map(|state| state.1), Some("Stopped"));
    assert_eq!(
        marks_of(issue),
        [Mark::Done, Mark::Waiting, Mark::Waiting, Mark::Waiting]
    );

    // Continued: the second task ran again and ended well, the third failed.
    let failed: IssueDetail = read_talk("queue-items-failed", sample!("queue-items-failed"));
    let issue = &failed.issue;
    let queue = issue.queue.as_ref().expect("a queue");
    assert_eq!(
        (queue.state.as_str(), queue.at, queue.why.as_str()),
        ("failed", Some(2), "The lab model ended early.")
    );
    assert!(queue.is_failed() && queue.can_continue());
    assert_eq!(issue.run.state, "failed");
    assert_eq!(issue.run.error.as_deref(), Some("The lab model ended early."));
    assert_eq!(issue.tasks_done(), (2, 4));
    assert_eq!(
        queue_line(issue, false),
        Some(QueueLine::Failed {
            number: 3,
            why: "The lab model ended early.".into(),
            next: Some(3)
        })
    );
    assert_eq!(chip_state(issue).map(|state| state.1), Some("Failed"));
    // A task that is sent again has its row again.
    assert_eq!(
        asked(&failed.items)[1..],
        [
            "Task 2: Work out the price with tax",
            "Task 2: Work out the price with tax",
            "Task 3: Show both prices"
        ]
    );
    let last = failed.items.last().expect("rows");
    assert_eq!(
        (last.kind.as_str(), last.text.as_str()),
        ("error", "The lab model ended early.")
    );

    // The engine was ended while the fourth task ran, and started again: the queue is stopped,
    // and the engine says why. The line over the message box shows that sentence.
    let restarted: IssueDetail = read_talk("queue-items-restarted", sample!("queue-items-restarted"));
    let issue = &restarted.issue;
    let queue = issue.queue.as_ref().expect("a queue");
    assert_eq!((queue.state.as_str(), queue.at), ("stopped", Some(3)));
    assert_eq!(
        queue.why,
        "Argus was restarted while this task ran. Continue to go on with it."
    );
    assert!(queue.can_continue() && !issue.is_running());
    assert_eq!((issue.run.state.as_str(), issue.run.mode.as_deref()), ("idle", None));
    assert_eq!(issue.tasks_done(), (3, 4));
    assert_eq!(
        queue_line(issue, false),
        Some(QueueLine::Stopped {
            number: 4,
            title: "Say so in the guide".into(),
            why: "Argus was restarted while this task ran. Continue to go on with it.".into()
        })
    );
}

#[test]
fn the_board_carries_the_queue_of_each_issue_that_has_one() {
    let board: BoardResponse = read("queue-board", sample!("queue-board"));
    assert_eq!(board.codex.path.as_deref(), Some("/usr/local/bin/codex"));
    let of = |number: i64| {
        board
            .issues
            .iter()
            .find(|issue| issue.number == number)
            .expect("the issue")
    };
    let states: Vec<(i64, Option<&str>)> = board
        .issues
        .iter()
        .map(|issue| (issue.number, issue.queue.as_ref().map(|queue| queue.state.as_str())))
        .collect();
    assert_eq!(states, [(2, None), (3, None), (1, Some("done")), (4, Some("stopped"))]);
    // Without a queue and a folder of its own an issue waits for approval, with a plan or not.
    assert!(of(2).awaits_approval() && of(3).awaits_approval());
    assert!(!of(1).awaits_approval() && !of(4).awaits_approval());
    assert_eq!(
        of(1).tasks_done(),
        (4, 4),
        "the last task was chosen after the end, and done"
    );
    assert_eq!(of(1).queue.as_ref().and_then(|queue| queue.at), None);
    assert_eq!(of(4).queue.as_ref().and_then(|queue| queue.at), Some(1));
    assert_eq!(stage(of(4), None), Stage::Run);
}
