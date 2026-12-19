//! Wire types and paths of the issue board (DESIGN.md sections 8 and 11), tolerant like
//! [`super::models`].

use super::client::encode_component;
use super::models::wire;
use super::providers::{Route, Use};
use super::reviewer::ReviewItem;

/// Issue status values, in column order, with the column's name.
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
