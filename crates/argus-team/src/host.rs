//! What the workspace layer needs from the daemon, and the plain data the two hand each
//! other. Nothing here knows the board: the daemon translates.

use argus_projects::ProjectInfo;
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The most changed file names one worktree tells the others.
pub const CHANGED_FILES: usize = 200;

/// The daemon, as the workspace layer sees it.
pub trait Host: Send + Sync + 'static {
    /// The daemon's own database.
    fn store(&self) -> &dyn GraphStore;
    /// The data folder (`~/.argus`): `team.json`, `team/` and `worktrees/` are in it.
    fn data_dir(&self) -> PathBuf;
    /// Unix seconds.
    fn now(&self) -> i64;
    fn projects(&self) -> Vec<ProjectInfo>;
    /// What is true on this computer for `project` right now. It is asked every few
    /// seconds, outside every lock of this crate. [`crate::worktrees_of`] fills the
    /// worktrees; the daemon adds what runs.
    fn presence(&self, project: &ProjectInfo) -> Local;
    /// The branch of the worktree of an issue of the board: `None` when the daemon cannot
    /// say, `Some("")` when the issue has no worktree yet.
    fn issue_branch(&self, _project_id: &str, _issue_id: &str) -> Option<String> {
        None
    }
}

/// A program that works on an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Codex,
    Claude,
}

impl Agent {
    /// `codex` or `claude`.
    pub fn id(self) -> &'static str {
        match self {
            Agent::Codex => "codex",
            Agent::Claude => "claude",
        }
    }

    pub fn parse(text: &str) -> Option<Agent> {
        match text {
            "codex" => Some(Agent::Codex),
            "claude" => Some(Agent::Claude),
            _ => None,
        }
    }
}

/// One checkout of the project on a member's computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Worktree {
    /// The folder's name, never its path.
    pub name: String,
    pub branch: String,
    /// 40 hex characters, or empty before the first commit.
    pub head: String,
    pub dirty: bool,
    /// Relative to the repository, at most [`CHANGED_FILES`].
    pub changed_files: Vec<String>,
    /// How many files are changed, also when not all are named.
    pub changed_count: usize,
}

/// A run of a model on an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub issue: i64,
    pub agent: Agent,
    /// The task of the plan it does, counted from 1; 0 when the plan is not worked task by task.
    #[serde(default)]
    pub task: u32,
    /// How many tasks the plan has; 0 with `task` 0.
    #[serde(default)]
    pub of: u32,
}

/// What is true on one computer for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Local {
    pub worktrees: Vec<Worktree>,
    pub running: Vec<Running>,
}

/// What the board asks when it builds a turn the user started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub project_id: String,
    /// The branch of the issue's worktree; empty while it has none.
    pub branch: String,
    /// [`Block::seq`] of the last block this conversation was told; `None` for the first.
    pub last_seq: Option<i64>,
}

/// What the workspace has for a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The text for the model: every word of a teammate is inside the fence.
    pub sent: String,
    /// The same as plain lines for the person, one for each post or fact.
    pub text: String,
    /// How many posts and facts it has.
    pub count: usize,
    /// Where the workspace's news end with this block.
    pub seq: i64,
}

/// The run an event of the board is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub project_id: String,
    pub issue: i64,
    /// The branch of the issue's worktree; empty while it has none.
    pub branch: String,
    /// `None` for a model that is asked over an API.
    pub agent: Option<Agent>,
    /// The task of the plan the run does and how many the plan has, counted from 1.
    pub task: Option<(u32, u32)>,
}

/// What happened on the board that the workspace tells the others, or keeps as a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEvent {
    /// A model was started on an issue.
    Started { run: Run },
    /// A task of the plan is done. `files`: changed files of the worktree.
    TaskDone { run: Run, files: usize },
    /// A run is over. `note` is what the agent wrote behind `For the team:`; a model wrote
    /// it, so it becomes a draft and is never sent by itself.
    Ended {
        run: Run,
        files: usize,
        ok: bool,
        note: Option<String>,
    },
}
