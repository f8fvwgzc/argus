//! What the workspace layer needs from the daemon, and the plain data the two hand each
//! other. Nothing here knows the board: the daemon translates.

use argus_projects::ProjectInfo;
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The most changed file names one worktree tells the others.
pub const CHANGED_FILES: usize = 200;

/// A command that the agent of another member runs here.
pub struct CommandHere<'a> {
    /// Where it starts.
    pub folder: &'a Path,
    /// What it may change: the folders of this turn.
    pub write: &'a [PathBuf],
    /// As the agent gave them: `command`, and `seconds`.
    pub args: &'a Value,
    pub stop: &'a AtomicBool,
}

/// The daemon, as the workspace layer sees it.
pub trait Host: Send + Sync + 'static {
    /// The daemon's own database.
    fn store(&self) -> &dyn GraphStore;
    /// The data folder (`~/.argus`): `team.json`, `team/` and `worktrees/` are in it.
    fn data_dir(&self) -> PathBuf;
    /// Unix seconds.
    fn now(&self) -> i64;
    /// It is asked on a thread that may wait, outside every lock of this crate.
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
    /// Who works in the checkout `folder` right now, as the beginning of a sentence: `an agent
    /// works there`. `None` when nobody does. It is asked before the files there change,
    /// outside every lock of this crate.
    fn works_in(&self, _folder: &Path) -> Option<String> {
        None
    }
    /// The text of the file `path` of a repository without the secret values in it. It is
    /// asked for every text of a file that is shown to a teammate, outside every lock of this
    /// crate. There is no default: one that is forgotten would show them.
    fn mask(&self, path: &str, text: &str) -> String;
    /// The answer of the graph tool `name` about the repository in `folder`, for the agent of
    /// another member: only about this folder, and nothing of this user's memory. An error is
    /// a sentence for that agent. It is asked on a thread that may wait.
    fn graph_tool(&self, _folder: &Path, _name: &str, _args: &Value) -> Result<String, String> {
        Err("The graph of this repository cannot be asked here.".to_string())
    }
    /// Whether commands can be run on this computer at all in walls that hold them.
    fn runs_commands(&self) -> bool {
        false
    }
    /// Run a command for the agent of another member, in walls: it writes only in `ask.write`, and
    /// reaches neither the other files of this user nor a network. What it printed, or a sentence
    /// for that agent. It is asked on a thread that may wait, and ends soon when `ask.stop` is set.
    fn run_command(&self, _ask: &CommandHere) -> Result<String, String> {
        Err("No command can be run here.".to_string())
    }
    /// Argus removed this folder, in which the agents of members read or worked. What was kept
    /// about it, such as its graph, can go. It is told outside every lock of this crate.
    fn folder_gone(&self, _folder: &Path) {}
    /// The user's GitHub CLI, when it is on this computer.
    fn gh(&self) -> Option<PathBuf> {
        None
    }
    /// The first name of this computer's user as git knows it, to offer it as the name in a
    /// workspace. It is asked on a thread that may wait.
    fn person(&self) -> Option<String> {
        None
    }
}

/// A program that works on an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Codex,
    Claude,
    /// Argus's own one. A computer with an Argus before 0.10 does not know the word and shows
    /// no program.
    Argus,
}

impl Agent {
    /// `codex`, `claude` or `argus`.
    pub fn id(self) -> &'static str {
        match self {
            Agent::Codex => "codex",
            Agent::Claude => "claude",
            Agent::Argus => "argus",
        }
    }

    pub fn parse(text: &str) -> Option<Agent> {
        match text {
            "codex" => Some(Agent::Codex),
            "claude" => Some(Agent::Claude),
            "argus" => Some(Agent::Argus),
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
    /// The branch of the workspace this is a copy of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// Its owner lets the others look at its open changes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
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
