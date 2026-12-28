//! Wire types and paths of the issue board (DESIGN.md sections 8 and 11), tolerant like
//! [`super::models`].
//!
//! A board has **columns** of the project's own ([`Column`]): each is of one of the six
//! [`KINDS`], and `issue.status` keeps holding the kind, so an older engine and the rules of the
//! providers go on working. An engine before 0.6.0 sends no columns ([`default_columns`] then),
//! no `column`, `service` or `tasks` of an issue, and does not know [`after_path`].

use serde_json::{Value, json};

use super::client::encode_component;
use super::models::wire;
use super::providers::{Route, Use};
use super::reviewer::ReviewItem;

/// The kinds of a column, which are the values of `issue.status`, in the order of the default
/// columns.
pub const KINDS: [&str; 6] = ["backlog", "todo", "in_progress", "hold", "done", "canceled"];

/// The columns of a board that has none of its own, as the engine names and orders them:
/// `(id and kind, name, colour)`.
const DEFAULT_COLUMNS: [(&str, &str, &str); 6] = [
    ("backlog", "Backlog", "grey"),
    ("todo", "Todo", "blue"),
    ("in_progress", "In progress", "navy"),
    ("hold", "On hold", "amber"),
    ("done", "Done", "green"),
    ("canceled", "Canceled", "grey"),
];

/// The six columns of a board without columns of its own: what an engine before 0.6.0 has for
/// every project, and what all projects together are shown in.
pub fn default_columns() -> Vec<Column> {
    let column = |(id, name, color): (&str, &str, &str)| Column {
        id: id.into(),
        name: name.into(),
        kind: id.into(),
        color: color.into(),
    };
    DEFAULT_COLUMNS.into_iter().map(column).collect()
}

/// Issue status values, in column order, with the column's name. The order and the names of the
/// board before 0.6.0: what still draws it goes by these until it goes by [`Column`].
pub const COLUMNS: [(&str, &str); 6] = [
    ("backlog", "Backlog"),
    ("todo", "Todo"),
    ("in_progress", "In progress"),
    ("hold", "Hold"),
    ("canceled", "Canceled"),
    ("done", "Done"),
];

wire! {
    /// `GET board`.
    pub struct BoardResponse {
        pub issues: Vec<Issue>,
        pub contexts: Vec<BoardContext>,
        /// The Codex CLI the engine would start for a run.
        pub codex: BoardCodex,
        /// The columns of the project that was asked for; the six kinds when none was. Empty
        /// from an engine before 0.6.0: read them with [`BoardResponse::columns`].
        pub columns: Vec<Column>,
    }

    /// `board.codex`.
    pub struct BoardCodex {
        /// Where the engine found the program; `None`: it found none on this machine.
        pub path: Option<String>,
    }

    /// A column of a project's board.
    pub struct Column {
        /// Made by the engine; an empty one in a request asks for a new column.
        pub id: String,
        pub name: String,
        /// One of [`KINDS`]: what `issue.status` is for the issues in it.
        pub kind: String,
        /// The name of a colour (`theme::StatusColor`), never a colour value.
        pub color: String,
    }

    /// Answer of `POST board/columns?project=<id>`: the stored list.
    pub struct ColumnsResponse {
        pub columns: Vec<Column>,
    }

    /// A step of an issue's plan. `title` is the user's or the model's text: never log it.
    pub struct PlanTask {
        pub title: String,
        /// The files it is about, relative to the project.
        pub files: Vec<String>,
        pub done: bool,
    }

    /// One issue. `title`, `body` and `plan` are the user's text: never log them.
    pub struct Issue {
        pub id: String,
        pub project_id: String,
        pub number: i64,
        pub title: String,
        pub body: String,
        /// See [`COLUMNS`].
        pub status: String,
        pub position: f64,
        pub contexts: Vec<String>,
        pub branch: Option<String>,
        pub worktree: Option<String>,
        /// The Codex thread: all there is of a conversation from before Argus kept it.
        pub session_id: Option<String>,
        pub plan: String,
        pub created_at: i64,
        pub updated_at: i64,
        pub run: IssueRun,
        /// The model chosen for this issue; `None`: the rules decide.
        #[serde(rename = "use")]
        pub pick: Option<Use>,
        pub routes: Routes,
        /// The id of the column it stands in; empty: the first column of its kind
        /// (`ui::board::data::shown_in` is the rule).
        pub column: String,
        /// The service it is about: a folder relative to the project's root, as
        /// `projects[].services[].path`; empty: none.
        pub service: String,
        /// The steps of its plan, in order.
        pub tasks: Vec<PlanTask>,
    }

    /// What would do each kind of work on an issue now.
    pub struct Routes {
        pub discuss: Route,
        pub plan: Route,
        pub work: Route,
    }

    /// `GET board/issues/<id>/items`: the conversation.
    pub struct IssueDetail {
        pub issue: Issue,
        pub items: Vec<ReviewItem>,
    }

    /// The run of an issue.
    pub struct IssueRun {
        /// `"idle" | "running" | "failed"`.
        pub state: String,
        /// `"discuss" | "plan" | "work"`.
        pub mode: Option<String>,
        pub started_at: i64,
        pub error: Option<String>,
        /// What the model did last, in a few words; empty before it did anything.
        pub last: String,
        /// What runs.
        #[serde(rename = "use")]
        pub pick: Option<Use>,
    }

    /// A named note of a project whose text goes to the model with the issues that link it.
    pub struct BoardContext {
        pub id: String,
        pub project_id: String,
        pub title: String,
        pub body: String,
        pub branch: Option<String>,
        pub worktree: Option<String>,
        pub created_at: i64,
        pub updated_at: i64,
    }
}

wire! {
    /// `GET board/issues/<id>/after`: what is known of an issue's work once files were changed.
    /// Every part can be missing, and an engine before 0.6.0 does not know the call at all.
    pub struct After {
        /// The worktree against the base; `None`: no worktree, or its folder is gone.
        pub changes: Option<AfterChanges>,
        /// The branch the work is compared with; empty: not known.
        pub base: String,
        /// `None`: not checked. No files: it merges cleanly.
        pub conflicts: Option<AfterConflicts>,
        /// Looked for only when the call asked with `remote=1`; else the last one found, or `None`.
        pub pull_request: Option<AfterPull>,
        /// The newest review of the Reviewer about this work.
        pub review: Option<AfterReview>,
        /// The newest flame-graph recording of the issue's repository.
        pub profile: Option<AfterProfile>,
    }

    /// `after.changes`.
    pub struct AfterChanges {
        pub files: i64,
        pub added: i64,
        pub removed: i64,
    }

    /// `after.conflicts`.
    pub struct AfterConflicts {
        pub checked_at: i64,
        pub files: Vec<String>,
    }

    /// `after.pull_request`.
    pub struct AfterPull {
        pub number: i64,
        pub url: String,
        /// `"open" | "merged" | "closed"`.
        pub state: String,
        /// `"yes" | "no" | "unknown"`.
        pub mergeable: String,
        pub checked_at: i64,
    }

    /// `after.review`.
    pub struct AfterReview {
        pub id: String,
        pub state: String,
        pub findings: i64,
        pub made_at: i64,
    }

    /// `after.profile`.
    pub struct AfterProfile {
        pub id: String,
        pub name: String,
        pub recorded_at: i64,
    }
}

impl BoardResponse {
    /// The columns of the answer; the default six from an engine that sends none.
    pub fn columns(&self) -> Vec<Column> {
        match self.columns.is_empty() {
            true => default_columns(),
            false => self.columns.clone(),
        }
    }
}

impl After {
    /// The work does not merge into the base as it is.
    pub fn has_conflicts(&self) -> bool {
        self.conflicts.as_ref().is_some_and(|c| !c.files.is_empty())
    }

    /// Files were changed in the worktree.
    pub fn has_changes(&self) -> bool {
        self.changes.as_ref().is_some_and(|c| c.files > 0)
    }

    /// The review found something.
    pub fn has_findings(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.findings > 0)
    }
}

impl AfterPull {
    /// It can still be merged or closed.
    pub fn is_open(&self) -> bool {
        self.state == "open"
    }

    /// GitHub says it cannot be merged as it is.
    pub fn is_blocked(&self) -> bool {
        self.is_open() && self.mergeable == "no"
    }
}

impl Routes {
    /// The route of a kind of work.
    pub fn of(&self, work: &str) -> &Route {
        match work {
            "plan" => &self.plan,
            "work" => &self.work,
            _ => &self.discuss,
        }
    }
}

impl Issue {
    /// A model is working on it.
    pub fn is_running(&self) -> bool {
        self.run.state == "running"
    }

    /// Still to be done (neither done nor canceled).
    pub fn is_open(&self) -> bool {
        !matches!(self.status.as_str(), "done" | "canceled")
    }

    /// Work on it has started: it has a folder of its own. Before that it is planned.
    pub fn has_worktree(&self) -> bool {
        self.worktree.as_deref().is_some_and(|path| !path.is_empty())
    }

    /// How many steps of its plan are done, and how many there are.
    pub fn tasks_done(&self) -> (usize, usize) {
        (self.tasks.iter().filter(|t| t.done).count(), self.tasks.len())
    }
}

/// Body of `POST board/columns?project=<id>`: the whole list, in order. A column without an id
/// is a new one.
pub fn columns_body(columns: &[Column]) -> Value {
    json!({ "columns": columns })
}

/// The fields of an issue that put it into a column of its project's board. The kind goes with
/// it as `status`: the engine takes the column's kind anyway, and an engine before 0.6.0, which
/// does not know columns, moves by it.
pub fn column_fields(column: &Column) -> Value {
    json!({ "column": column.id, "status": column.kind })
}

/// The fields of an issue that put it among the issues of a kind, in no column of its own: for
/// the board of all projects. `status` without `column` takes it out of its column.
pub fn kind_fields(kind: &str) -> Value {
    json!({ "status": kind })
}

/// The field that sets the service of an issue; `None` clears it.
pub fn service_fields(service: Option<&str>) -> Value {
    json!({ "service": service.unwrap_or_default() })
}

/// The field that replaces the steps of an issue's plan: the whole list.
pub fn tasks_fields(tasks: &[PlanTask]) -> Value {
    json!({ "tasks": tasks })
}

/// Adds the fields of `more` to `fields`.
pub fn with(mut fields: Value, more: Value) -> Value {
    if let (Some(fields), Value::Object(more)) = (fields.as_object_mut(), more) {
        fields.extend(more);
    }
    fields
}

/// `board?project=<id>`: the issues and contexts of one project, and the columns of its board.
pub fn board_of_path(project: &str) -> String {
    format!("board?project={}", encode_component(project))
}

/// `board/columns?project=<id>`, for `POST`.
pub fn columns_path(project: &str) -> String {
    format!("board/columns?project={}", encode_component(project))
}

/// `board/issues/<id>/after`; with `remote` the engine also asks GitHub for the pull request.
pub fn after_path(id: &str, remote: bool) -> String {
    let path = format!("{}/after", issue_path(id));
    if remote { path + "?remote=1" } else { path }
}

/// `board` (every project; the app filters, so switching boards needs no request).
pub fn board_path() -> &'static str {
    "board"
}

/// `board/issues`.
pub fn issues_path() -> &'static str {
    "board/issues"
}

/// `board/issues/<id>`.
pub fn issue_path(id: &str) -> String {
    format!("board/issues/{}", encode_component(id))
}

/// `board/issues/<id>/items`, only those after `seq` when it is given.
pub fn items_path(id: &str, after: Option<i64>) -> String {
    let path = format!("{}/items", issue_path(id));
    match after {
        Some(seq) => format!("{path}?after={seq}"),
        None => path,
    }
}

/// `board/issues/<id>/run`.
pub fn run_path(id: &str) -> String {
    format!("{}/run", issue_path(id))
}

/// `board/issues/<id>/stop`.
pub fn stop_path(id: &str) -> String {
    format!("{}/stop", issue_path(id))
}

/// `board/contexts`.
pub fn contexts_path() -> &'static str {
    "board/contexts"
}

/// `board/contexts/<id>`.
pub fn context_path(id: &str) -> String {
    format!("board/contexts/{}", encode_component(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;

    /// `GET board?project=<id>` as the engine of 0.6.0 serves it, key for key.
    const BOARD: &str = r#"{"issues":[{"id":"00aa11bb22cc33dd","project_id":"p1","number":1,"title":"Fix the cache","body":"…","status":"todo","position":1.0,"contexts":[],"branch":"","worktree":null,"session_id":null,"plan":"…","created_at":1000,"updated_at":1000,"run":{"state":"idle","mode":null,"use":null,"started_at":0,"error":null,"last":""},"use":null,"routes":{"discuss":{},"plan":{},"work":{}},"column":"","service":"","tasks":[{"title":"Keep the entry","files":["src/cache.rs","src/lib.rs"],"done":false}]}],"contexts":[],"codex":{"path":null},"columns":[{"id":"backlog","name":"Backlog","kind":"backlog","color":"grey"},{"id":"todo","name":"Todo","kind":"todo","color":"blue"},{"id":"in_progress","name":"In progress","kind":"in_progress","color":"navy"},{"id":"hold","name":"On hold","kind":"hold","color":"amber"},{"id":"done","name":"Done","kind":"done","color":"green"},{"id":"canceled","name":"Canceled","kind":"canceled","color":"grey"}]}"#;

    /// `GET board/issues/<id>/after`, key for key.
    const AFTER: &str = r#"{"changes":{"files":3,"added":41,"removed":7},
 "base":"main",
 "conflicts":{"checked_at":1798400000,"files":["src/a.rs"]},
 "pull_request":{"number":12,"url":"https://github.com/o/r/pull/12","state":"open","mergeable":"no","checked_at":1798400000},
 "review":{"id":"r1","state":"done","findings":4,"made_at":1798400000},
 "profile":{"id":"p1","name":"checkout","recorded_at":1798400000}}"#;

    fn parsed<T: serde::de::DeserializeOwned + Default>(text: &str) -> T {
        from_value(&serde_json::from_str(text).unwrap())
    }

    #[test]
    fn the_board_of_the_engine_parses_with_its_columns_and_the_new_keys_of_an_issue() {
        let board: BoardResponse = parsed(BOARD);
        assert_eq!(board.columns, default_columns(), "the engine's default six are ours");
        assert_eq!(board.columns(), default_columns());
        let issue = &board.issues[0];
        assert_eq!((issue.column.as_str(), issue.service.as_str()), ("", ""));
        assert_eq!(
            issue.tasks,
            [PlanTask {
                title: "Keep the entry".into(),
                files: vec!["src/cache.rs".into(), "src/lib.rs".into()],
                done: false,
            }]
        );
        assert_eq!(issue.tasks_done(), (0, 1));
        assert!(!issue.has_worktree());
        let kinds: Vec<&str> = board.columns.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, KINDS);
    }

    #[test]
    fn columns_of_a_projects_own_parse_as_they_are_stored() {
        let stored: ColumnsResponse = parsed(
            r#"{"columns":[{"id":"todo","name":"Next up","kind":"todo","color":"teal"},{"id":"0123456789abcdef","name":"Doing","kind":"in_progress","color":"navy"},{"id":"fedcba9876543210","name":"Review","kind":"in_progress","color":"grey"}]}"#,
        );
        let names: Vec<&str> = stored.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Next up", "Doing", "Review"]);
        assert_eq!(stored.columns[1].kind, "in_progress");
        assert_eq!(stored.columns[0].color, "teal");
    }

    #[test]
    fn the_answer_of_an_older_engine_has_the_default_six_and_issues_without_the_new_keys() {
        let board: BoardResponse = parsed(
            r#"{"issues":[{"id":"a","project_id":"p1","number":1,"title":"T","status":"hold","position":2.5,
                "worktree":"/work/wt","run":{"state":"idle"}}],"contexts":[],"codex":{"path":"/bin/codex"}}"#,
        );
        assert!(board.columns.is_empty(), "the key is missing");
        let columns = board.columns();
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Backlog", "Todo", "In progress", "On hold", "Done", "Canceled"]);
        assert!(columns.iter().all(|c| c.id == c.kind));
        let issue = &board.issues[0];
        assert_eq!((issue.column.as_str(), issue.service.as_str()), ("", ""));
        assert!(issue.tasks.is_empty() && issue.has_worktree());
        assert_eq!(issue.tasks_done(), (0, 0));
    }

    #[test]
    fn what_is_known_after_the_run_parses_whole_and_in_parts() {
        let after: After = parsed(AFTER);
        assert_eq!(
            after.changes,
            Some(AfterChanges {
                files: 3,
                added: 41,
                removed: 7
            })
        );
        assert_eq!(after.base, "main");
        assert!(after.has_changes() && after.has_conflicts() && after.has_findings());
        let pull = after.pull_request.as_ref().unwrap();
        assert_eq!((pull.number, pull.mergeable.as_str()), (12, "no"));
        assert!(pull.is_open() && pull.is_blocked());
        assert_eq!(after.review.as_ref().map(|r| r.findings), Some(4));
        assert_eq!(after.profile.as_ref().map(|p| p.recorded_at), Some(1798400000));

        // Nothing is known: every part is null, and a part can be missing altogether.
        let nothing: After =
            parsed(r#"{"changes":null,"base":"","conflicts":null,"pull_request":null,"review":null,"profile":null}"#);
        assert_eq!(nothing, After::default());
        assert_eq!(parsed::<After>("{}"), After::default());
        assert!(!nothing.has_changes() && !nothing.has_conflicts() && !nothing.has_findings());

        // It merges cleanly, the pull request is merged, and keys of a later engine are ignored.
        let clean: After = parsed(
            r#"{"changes":{"files":1},"base":"main","conflicts":{"checked_at":5,"files":[]},"later":{"x":1},
                "pull_request":{"number":3,"state":"merged","mergeable":"unknown","draft":true}}"#,
        );
        assert!(clean.has_changes() && !clean.has_conflicts());
        let pull = clean.pull_request.unwrap();
        assert!(!pull.is_open() && !pull.is_blocked());
    }

    #[test]
    fn a_move_sends_the_kind_beside_the_column() {
        let doing = Column {
            id: "0123456789abcdef".into(),
            name: "Doing".into(),
            kind: "in_progress".into(),
            color: "navy".into(),
        };
        assert_eq!(
            with(column_fields(&doing), json!({ "position": 2.5 })),
            json!({ "column": "0123456789abcdef", "status": "in_progress", "position": 2.5 })
        );
        // All projects: by kind alone, which takes the issue out of a column of its own.
        assert_eq!(kind_fields("done"), json!({ "status": "done" }));
        assert_eq!(service_fields(Some("apps/api")), json!({ "service": "apps/api" }));
        assert_eq!(service_fields(None), json!({ "service": "" }));
        let tasks = [PlanTask {
            title: "Keep the entry".into(),
            files: vec!["src/cache.rs".into()],
            done: true,
        }];
        assert_eq!(
            tasks_fields(&tasks),
            json!({ "tasks": [{ "title": "Keep the entry", "files": ["src/cache.rs"], "done": true }] })
        );
        // A new column has no id yet: the engine makes one.
        let new = Column {
            name: "Review".into(),
            kind: "in_progress".into(),
            color: "violet".into(),
            ..Default::default()
        };
        assert_eq!(
            columns_body(&[doing.clone(), new]),
            json!({ "columns": [
                { "id": "0123456789abcdef", "name": "Doing", "kind": "in_progress", "color": "navy" },
                { "id": "", "name": "Review", "kind": "in_progress", "color": "violet" },
            ] })
        );
    }

    #[test]
    fn the_new_paths_encode_their_arguments() {
        assert_eq!(board_of_path("a b"), "board?project=a%20b");
        assert_eq!(columns_path("p/1"), "board/columns?project=p%2F1");
        assert_eq!(after_path("i1", false), "board/issues/i1/after");
        assert_eq!(after_path("i/1", true), "board/issues/i%2F1/after?remote=1");
    }
}
