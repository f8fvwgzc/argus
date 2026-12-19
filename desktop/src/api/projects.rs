//! Wire types and paths of the phase-2 project endpoints (DESIGN.md section 4).
//!
//! These endpoints exist only on daemons from v0.1 on. An older daemon answers
//! `400 {"error":"no such endpoint"}` (see [`super::ApiError::is_missing_endpoint`]).
//! All types are tolerant in the same way as [`super::models`].

use super::client::encode_component;
use super::models::wire;

/// Session status values (`CodexSession::status`, `SessionTrace::status`).
pub mod session_status {
    pub const RUNNING: &str = "running";
    pub const WAITING: &str = "waiting";
    pub const STALLED: &str = "stalled";
    pub const IDLE: &str = "idle";
    pub const DONE: &str = "done";
    pub const FAILED: &str = "failed";
    pub const INTERRUPTED: &str = "interrupted";
    pub const ARCHIVED: &str = "archived";
}

/// Rolled-up state of a project: `needs_you` > `finished` > `working` > `idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProjectState {
    NeedsYou,
    Finished,
    Working,
    #[default]
    Idle,
}

impl ProjectState {
    /// Parses the wire value; unknown values read as `Idle`.
    pub fn parse(value: &str) -> Self {
        match value {
            "needs_you" => Self::NeedsYou,
            "finished" => Self::Finished,
            "working" => Self::Working,
            _ => Self::Idle,
        }
    }

    /// Wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs_you",
            Self::Finished => "finished",
            Self::Working => "working",
            Self::Idle => "idle",
        }
    }
}

wire! {
    /// `GET projects`.
    pub struct ProjectsResponse {
        pub scanned_at: i64,
        pub projects: Vec<Project>,
    }

    /// One project (a git common dir, a plain folder, or a gone folder joined by remote URL).
    pub struct Project {
        /// First 16 hex chars of `stable_id(["project", key])`.
        pub id: String,
        pub name: String,
        pub root: String,
        /// `"git" | "folder" | "remote"` (`remote` is inferred).
        pub key_kind: String,
        pub missing: bool,
        pub remote_url: Option<String>,
        pub default_branch: Option<String>,
        pub current_branch: Option<String>,
        pub sessions: i64,
        pub running: i64,
        pub waiting: i64,
        pub worktrees: i64,
        pub dirty_worktrees: i64,
        pub last_activity: i64,
        /// `"needs_you" | "finished" | "working" | "idle"`; see [`Project::state`].
        pub state: String,
        pub graph: Option<ProjectGraph>,
    }

    /// Graph size of a project.
    pub struct ProjectGraph {
        pub files: i64,
        pub symbols: i64,
    }

    /// `GET projects/<id>`.
    pub struct ProjectDetail {
        pub project: Project,
        pub sessions: Vec<CodexSession>,
        pub worktrees: Vec<Worktree>,
        pub branches: Vec<Branch>,
    }

    /// A Codex thread of a project. `title` is prompt text: never log it.
    pub struct CodexSession {
        pub id: String,
        /// Only in `GET sessions`: the project it belongs to.
        pub project_id: String,
        pub project: String,
        pub title: String,
        /// `"desktop" | "cli" | "exec" | "ide" | "other"`.
        pub client: String,
        pub cwd: String,
        pub worktree: Option<String>,
        pub branch: Option<String>,
        pub start_sha: Option<String>,
        pub model: String,
        pub effort: Option<String>,
        pub created_at: i64,
        pub updated_at: i64,
        pub ended_at: i64,
        pub turns: i64,
        /// See [`session_status`].
        pub status: String,
        pub tokens: TokenUse,
        pub context_fill: Option<f64>,
        pub parent_id: Option<String>,
        pub background: bool,
        pub archived: bool,
        pub files_touched: i64,
        pub commits: i64,
    }

    /// Token use of a session or a trace event.
    pub struct TokenUse {
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub reasoning: i64,
        pub total: i64,
    }

    /// A worktree of a project.
    pub struct Worktree {
        pub path: String,
        pub name: String,
        /// `"main" | "codex" | "linked"`.
        pub kind: String,
        pub branch: Option<String>,
        pub head: String,
        pub detached: bool,
        pub locked: bool,
        pub missing: bool,
        pub dirty: i64,
        pub changed_files: Vec<String>,
        pub upstream: Option<String>,
        pub ahead: i64,
        pub behind: i64,
        pub ahead_default: i64,
        pub behind_default: i64,
        pub owner_session: Option<String>,
        pub created_at: i64,
    }

    /// A local or remote branch.
    pub struct Branch {
        pub name: String,
        pub tip: String,
        pub upstream: Option<String>,
        pub last_commit_at: i64,
        pub merged: bool,
        pub checked_out_in: Option<String>,
        pub agent: Option<String>,
        pub remote: bool,
    }

    /// `GET projects/<id>/commits?limit=N`: topological order, newest first.
    pub struct CommitsResponse {
        pub head: String,
        pub commits: Vec<Commit>,
        pub wip: Vec<Wip>,
    }

    /// One commit of the lane graph.
    pub struct Commit {
        pub sha: String,
        pub parents: Vec<String>,
        /// e.g. `"HEAD -> main"`, `"origin/main"`.
        pub refs: Vec<String>,
        pub author: String,
        pub at: i64,
        pub subject: String,
        /// `"codex"` when attributed to an agent.
        pub agent: Option<String>,
        pub session: Option<String>,
    }

    /// A dirty worktree, drawn as a WIP row.
    pub struct Wip {
        pub worktree: String,
        pub branch: Option<String>,
        pub head: String,
        pub dirty: i64,
    }

    /// `GET sessions/<id>/trace`: at most 2000 events, `detail` cut to 4000 chars.
    pub struct SessionTrace {
        pub id: String,
        pub title: String,
        pub cwd: String,
        pub model: String,
        pub status: String,
        pub truncated: bool,
        pub events: Vec<TraceEvent>,
    }

    /// One trace event. `at` is in **milliseconds**.
    pub struct TraceEvent {
        pub at: i64,
        pub turn: i64,
        /// `turn_start | user | assistant | reasoning | plan | exec | patch | mcp | web_search |
        /// compaction | token | error | turn_end`.
        pub kind: String,
        pub title: String,
        pub detail: Option<String>,
        pub duration_ms: Option<i64>,
        pub exit_code: Option<i64>,
        pub files: Option<Vec<String>>,
        pub tokens: Option<TokenUse>,
        /// 0-based position in the session, stable across calls (`?after=<seq>` streams the tail).
        pub seq: i64,
        /// An exec whose command has not finished yet (`exit_code` is then null); it is re-sent
        /// with its final values and the same `seq` when it completes.
        pub running: bool,
    }

    /// `GET sessions`: the sessions of every project, newest first.
    pub struct SessionsResponse {
        pub at: i64,
        /// How many there are; the list stops at 500.
        pub total: i64,
        pub sessions: Vec<CodexSession>,
    }

    /// `GET live`: running and waiting sessions of every project, then those that just finished.
    pub struct LiveResponse {
        pub at: i64,
        pub sessions: Vec<LiveSession>,
    }

    /// A session in Live. `title` is prompt text: never log it.
    pub struct LiveSession {
        pub id: String,
        pub project_id: Option<String>,
        pub project: Option<String>,
        pub title: String,
        pub model: String,
        pub status: String,
        pub started_at: i64,
        pub updated_at: i64,
        pub turns: i64,
        pub tokens: TokenUse,
        pub context_fill: Option<f64>,
    }

    /// `GET usage/series?range=`.
    pub struct UsageSeries {
        pub range: String,
        /// `"hour" | "day"`.
        pub bucket: String,
        pub buckets: Vec<UsageBucket>,
        pub totals: UsageBucket,
        pub by_model: Vec<ModelUse>,
    }

    /// Tokens of one hour or day (`t` is its start), or of the whole range.
    pub struct UsageBucket {
        pub t: i64,
        pub requests: i64,
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub reasoning: i64,
        /// Net tokens Argus removed.
        pub saved: i64,
    }

    /// Tokens of one model in the range.
    pub struct ModelUse {
        pub model: String,
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub reasoning: i64,
    }

    /// `GET projects/<id>/review?worktree=`.
    pub struct Review {
        pub worktree: String,
        pub branch: Option<String>,
        pub base: String,
        pub base_ref: Option<String>,
        pub head: String,
        pub snapshot: Option<String>,
        pub dirty: i64,
        pub commits: Vec<ReviewCommit>,
        pub files: Vec<ReviewFile>,
    }

    /// A commit between base and head.
    pub struct ReviewCommit {
        pub sha: String,
        pub subject: String,
        pub at: i64,
        pub agent: Option<String>,
    }

    /// A changed file of a review.
    pub struct ReviewFile {
        pub path: String,
        pub old_path: Option<String>,
        /// Git status letter: `A`, `M`, `D`, `R`, …
        pub status: String,
        pub additions: i64,
        pub deletions: i64,
        pub generated: bool,
        pub binary: bool,
    }

    /// `GET projects/<id>/review/diff?worktree=&path=`.
    pub struct FileDiff {
        pub path: String,
        pub truncated: bool,
        pub hunks: Vec<Hunk>,
    }

    /// A diff hunk.
    pub struct Hunk {
        pub header: String,
        pub lines: Vec<DiffLine>,
    }

    /// One diff line; `kind` is `"ctx" | "add" | "del"`.
    pub struct DiffLine {
        pub kind: String,
        pub old: Option<i64>,
        pub new: Option<i64>,
        pub text: String,
    }
}

impl Project {
    /// Rolled-up state.
    pub fn state(&self) -> ProjectState {
        ProjectState::parse(&self.state)
    }
}

/// `projects`.
pub fn projects_path() -> String {
    "projects".to_string()
}

/// `projects/<id>`, with background threads when `background` is set.
pub fn project_path(id: &str, background: bool) -> String {
    let id = encode_component(id);
    if background {
        format!("projects/{id}?background=1")
    } else {
        format!("projects/{id}")
    }
}

/// `projects/<id>/commits?limit=N`.
pub fn commits_path(id: &str, limit: usize) -> String {
    format!("projects/{}/commits?limit={limit}", encode_component(id))
}

/// `sessions/<id>/trace`.
pub fn trace_path(session_id: &str) -> String {
    format!("sessions/{}/trace", encode_component(session_id))
}

/// `sessions/<id>/trace?after=<seq>`: later events, and earlier ones that changed since.
pub fn trace_after_path(session_id: &str, after: i64) -> String {
    format!("{}?after={after}", trace_path(session_id))
}

/// `sessions`.
pub fn sessions_path() -> &'static str {
    "sessions"
}

/// `live`.
pub fn live_path() -> &'static str {
    "live"
}

/// `usage/series?range=24h|7d|30d|1y` (`1y`: 53 weeks of days).
pub fn usage_series_path(range: &str) -> String {
    format!("usage/series?range={range}")
}

/// `projects/<id>/review?worktree=<abs path>`.
pub fn review_path(id: &str, worktree: &str) -> String {
    format!(
        "projects/{}/review?worktree={}",
        encode_component(id),
        encode_component(worktree)
    )
}

/// `projects/<id>/review/diff?worktree=<abs path>&path=<file>`.
pub fn diff_path(id: &str, worktree: &str, path: &str) -> String {
    format!(
        "projects/{}/review/diff?worktree={}&path={}",
        encode_component(id),
        encode_component(worktree),
        encode_component(path)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;
    use serde_json::json;

    #[test]
    fn parses_the_documented_projects_example() {
        let parsed: ProjectsResponse = from_value(&json!({"scanned_at": 1734400000, "projects": [{
            "id": "a1b2c3d4e5f60718", "name": "repo-a", "root": "/abs/repo-a", "key_kind": "git",
            "missing": false, "remote_url": null, "sessions": 12, "running": 1, "state": "working",
            "graph": {"files": 812, "symbols": 9120}}]}));
        let project = &parsed.projects[0];
        assert_eq!(project.state(), ProjectState::Working);
        assert_eq!(project.graph.as_ref().map(|g| g.symbols), Some(9120));
        assert_eq!(project.remote_url, None);
    }

    #[test]
    fn paths_encode_their_arguments() {
        assert_eq!(
            review_path("ab", "/x y/wt"),
            "projects/ab/review?worktree=%2Fx%20y%2Fwt"
        );
        assert_eq!(trace_path("a/b"), "sessions/a%2Fb/trace");
        assert_eq!(project_path("ab", true), "projects/ab?background=1");
    }
}
