//! The answers of a real engine of 0.6.0, read with the app's own types.
//!
//! The samples in `desktop/fixtures/engine/` are what an engine built from this repository
//! answered over HTTP, byte for byte but for two things: the folders are invented ones
//! (`/work/shop`), and the JSON is written on several lines. They were taken in this order: a
//! folder with three services became a project; its board got columns of its own; issues were
//! made with a column, a service and tasks, and one was moved; the board, the conversation of an
//! issue and what came after its run were read; the project was removed again.
//!
//! Every type of the wire is tolerant (see [`crate::api::models`]), so "it parses" says little: a key the
//! type does not know is dropped without a word, and a value of another shape becomes the
//! default. [`lost`] is the check that says more: what was read is written again and compared
//! with what the engine sent, key for key.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::card;
use super::data::{cards, shown_in};
use super::stages::{Stage, stage};
use crate::api::board::{
    After, AfterChanges, BoardContext, BoardResponse, ColumnsResponse, Issue, IssueDetail, KINDS, default_columns,
};
use crate::api::models::{ErrorBody, Health, from_value};
use crate::api::projects::{Project, ProjectAnswer, ProjectDetail, ProjectRemoved, ProjectsResponse};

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
            cards(&board.issues, &columns, at, Some(&project))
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
            cards(&all.issues, &columns, at, None)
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
