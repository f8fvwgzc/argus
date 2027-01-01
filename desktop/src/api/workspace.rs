//! Wire types, paths and bodies of what a workspace has besides its people and its chat
//! ([`super::team`]): its repositories, the branches everybody works on, the agent of each
//! member and what a member changes right now.
//!
//! Tolerant like [`super::models`]: a key the engine does not send takes its default, and a kind
//! or a state this version does not know stays a text that the views draw quietly.
//!
//! A repository is known by `r_…`, a branch by `b_…`, a post by `p_…`, a member by the fingerprint
//! of its device. "Agent" beside a member means the agent of that member and not the person.
//! Names, the texts of posts and the contents of files come from other computers: never log them.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::client::encode_component;
use super::models::wire;
use super::projects::{FileDiff, Review};
use super::providers::Use;
use super::reviewer::ReviewItem;
use super::team::{Workspace, workspace_path};

/// What an agent may do by itself for a workspace, chosen by its owner.
pub mod level {
    pub const OFF: &str = "off";
    /// Reads the connected repositories and answers.
    pub const ANSWERS: &str = "answers";
    /// Changes code in branches of the workspace too.
    pub const CHANGES: &str = "changes";
    /// Opens drafts of pull requests too.
    pub const PULLS: &str = "pulls";
}

/// The states of an agent.
pub mod agent {
    pub const OFF: &str = "off";
    pub const READY: &str = "ready";
    pub const WORKING: &str = "working";
    /// Posts wait for it, and something keeps it from starting.
    pub const WAITING: &str = "waiting";
    /// All agents of the workspace are paused.
    pub const PAUSED: &str = "paused";
    /// Its runs of this hour or of today are used up.
    pub const LIMIT: &str = "limit";
    /// Agents answered each other ten times without a person.
    pub const ROUNDS: &str = "rounds";
    /// It cannot run on its computer.
    pub const NOT_READY: &str = "not_ready";
    /// The computer of its owner is away. Only said of another member.
    pub const AWAY: &str = "away";
}

/// The states of a copy of a branch on this computer, and of the copies of others.
pub mod copy {
    pub const SAME: &str = "same";
    /// The branch went on, and the copy could not follow: [`super::WorkCopy::why`].
    pub const BEHIND: &str = "behind";
    /// Files in it that nobody sent.
    pub const CHANGED: &str = "changed";
    /// Commits that are not in the branch yet.
    pub const AHEAD: &str = "ahead";
    /// An agent works in it.
    pub const WORKING: &str = "working";
    /// Its changes do not fit to the branch, and nobody began to fix it.
    pub const CONFLICT: &str = "conflict";
    /// Somebody fixes it: [`super::WorkCopy::by`], [`super::WorkCopy::marked`].
    pub const FIXING: &str = "fixing";
}

/// How it is with the computer on which the agent of this one works: [`Elsewhere::state`].
pub mod elsewhere {
    /// The agent works there.
    pub const OPEN: &str = "open";
    /// Its person did not allow it, or did not decide yet.
    pub const CLOSED: &str = "closed";
    /// Its Argus cannot do that yet.
    pub const OLD: &str = "old";
    /// It is not online.
    pub const AWAY: &str = "away";
}

/// The states of a branch.
pub mod branch {
    pub const OPEN: &str = "open";
    pub const CLOSED: &str = "closed";
}

/// The states of a pull request.
pub mod pull {
    pub const OPEN: &str = "open";
    pub const MERGED: &str = "merged";
    pub const CLOSED: &str = "closed";
}

/// Why a post waits for my agent: [`Waiting::code`].
pub mod waits {
    /// It came while this computer was away, too long ago to start by itself.
    pub const OLD: &str = "old";
    /// The agent only answers, and the post asks for a change of code.
    pub const LEVEL: &str = "level";
    /// A repository is not connected on this computer.
    pub const REPOSITORY: &str = "repository";
    /// Files that nobody sent are in the folder of the agent.
    pub const HELD: &str = "held";
}

wire! {
    /// A repository in the list of `GET team`.
    pub struct RepoRow {
        pub id: String,
        pub name: String,
        /// `""`, or one of [`KINDS`].
        pub kind: String,
        /// The project of this computer that stands for it; none: it is not connected here.
        pub project_id: Option<String>,
    }

    /// The agent of this computer in the list of `GET team`.
    pub struct AgentRow {
        /// The owner chose what it may do, once.
        pub chosen: bool,
        /// One of [`level`].
        pub level: String,
        /// One of [`agent`].
        pub state: String,
    }

    /// A repository of a workspace.
    pub struct Repo {
        pub id: String,
        pub name: String,
        /// `""`, or one of [`KINDS`].
        pub kind: String,
        /// The one the workspace was made with: it stays.
        pub first: bool,
        /// The project of this computer that stands for it; none: it is not connected here.
        pub project_id: Option<String>,
        /// Its folder on this computer.
        pub path: Option<String>,
        /// Folders of this computer that could stand for it, while it is not connected.
        pub candidates: Vec<Candidate>,
        /// Projects of this computer were not looked at yet: one of them may be it. An engine
        /// that does not say so has looked at all of them, as far as this app knows.
        pub looking: bool,
        /// The members who have it connected, by their fingerprints.
        pub here: Vec<String>,
        /// This member may take it out of the workspace.
        pub can_remove: bool,
        /// It is not connected here: the computer of another member on which the agent of this
        /// one works on it. None: nobody has it connected, or the engine does not know it.
        pub elsewhere: Option<Elsewhere>,
    }

    /// The computer of a member who has a repository that is not connected here. The code stays
    /// there, and the agent of this computer works there.
    pub struct Elsewhere {
        /// The fingerprint of the member, and the name.
        pub member: String,
        pub name: String,
        /// One of [`elsewhere`].
        pub state: String,
    }

    /// Agents of other members on this computer: they have no copy of its repositories and work
    /// here, when its person allows it.
    pub struct Core {
        /// Whether they may. None: its person did not decide, which is as good as no.
        pub open: Option<bool>,
        /// Whether they may run commands here too. None: an engine that cannot do it.
        pub runs: Option<bool>,
        /// Whose agents wait for the decision. Only for the person who made the workspace, and
        /// only until it is made.
        pub asks: Vec<CoreAsk>,
        /// Who works here now.
        pub works: Vec<CoreWork>,
    }

    pub struct CoreAsk {
        pub member: String,
        pub name: String,
    }

    /// An agent of another member at work on this computer.
    pub struct CoreWork {
        pub id: String,
        pub member: String,
        pub name: String,
        pub agent: String,
        /// The id of the branch; none: it only reads.
        pub branch: Option<String>,
        /// The ids of the repositories.
        pub repos: Vec<String>,
        pub since: String,
        /// How many files it changed.
        pub files: i64,
        /// It may change files.
        pub write: bool,
        /// The command that it runs here now.
        pub command: Option<String>,
    }

    /// A project of this computer that is a copy of a repository of the workspace.
    pub struct Candidate {
        pub project_id: String,
        pub name: String,
        pub path: String,
    }

    /// A person of the workspace, or the agent of that person.
    pub struct Who {
        pub member: String,
        pub name: String,
        pub agent: bool,
    }

    /// A branch of the workspace: the same name in one or several repositories.
    pub struct Branch {
        pub id: String,
        pub name: String,
        /// One of [`branch`].
        pub state: String,
        pub made_by: Who,
        pub made_at: String,
        /// When something in it changed last.
        pub at: String,
        pub repos: Vec<BranchRepo>,
    }

    /// A branch in one of its repositories.
    pub struct BranchRepo {
        /// The id of the repository.
        pub repo: String,
        /// Its name, when the workspace has it no more and a copy of the branch is still there.
        pub name: Option<String>,
        /// The repository is connected on this computer.
        pub connected: bool,
        /// Its newest commit; none: nobody began it there.
        pub line: Option<String>,
        pub start: Option<String>,
        /// Files and commits against the place where it left the default branch.
        pub files: i64,
        pub ahead: i64,
        /// Whose computer has to be online before changes come together again.
        pub waits_for: Option<String>,
        /// Why this computer cannot bring the branch up to date there, as a sentence.
        pub trouble: Option<String>,
        /// The copy of this member.
        pub copy: Option<WorkCopy>,
        /// The copy of this member's agent.
        pub agent_copy: Option<WorkCopy>,
        /// The copies of the others that are there now.
        pub others: Vec<OtherCopy>,
        /// The folders in which agents work on the computer of another member, here or there.
        pub guests: Vec<GuestCopy>,
        /// Changes that touch the same lines as the branch.
        pub conflicts: Vec<Conflict>,
        /// Changes that were not taken for another reason.
        pub stuck: Vec<Stuck>,
        pub pull: Option<Pull>,
        /// Whether a pull request can be opened from here; none: it is not connected.
        pub pull_ready: Option<PullReady>,
        /// Commits are being pushed or a pull request is being opened, or that failed.
        pub publishing: Option<Publishing>,
    }

    /// A copy of a branch on this computer: a folder Argus made for it.
    pub struct WorkCopy {
        /// An absolute path on this computer.
        pub worktree: String,
        /// The branch of git in it.
        pub branch: String,
        /// One of [`copy`].
        pub state: String,
        /// Files in it that nobody sent, and that sending would take.
        pub files: i64,
        /// Changed files that Argus never sends, such as `.env`: they wait for nobody.
        pub stays: Vec<LeftOut>,
        pub why: Option<String>,
        /// Files that still have marks of the conflict.
        pub marked: Vec<String>,
        /// `"person" | "agent"`: who fixes it.
        pub by: Option<String>,
    }

    /// A copy on the computer of another member.
    pub struct OtherCopy {
        pub member: String,
        pub name: String,
        pub agent: bool,
        /// `"same" | "changed" | "working"`.
        pub state: String,
        pub files: i64,
    }

    /// The folder of an agent that works on the computer of another member.
    pub struct GuestCopy {
        /// Whose agent it is.
        pub member: String,
        pub name: String,
        pub agent: String,
        /// On whose computer.
        pub on: String,
        pub on_name: String,
        /// One of [`copy`].
        pub state: String,
        pub files: i64,
        /// An absolute path, only on that computer, as all that follows.
        pub worktree: Option<String>,
        /// The branch of git in it.
        pub branch: Option<String>,
        /// As in [`WorkCopy`].
        pub stays: Vec<LeftOut>,
        pub why: Option<String>,
        pub marked: Vec<String>,
        pub by: Option<String>,
    }

    /// Changes of a member that touch the same lines as the branch.
    pub struct Conflict {
        /// Whose changes they are, and who fixes it.
        pub member: String,
        pub name: String,
        pub agent: bool,
        pub files: Vec<String>,
        /// It waits for this member.
        pub mine: bool,
        /// The agent of that member fixes it.
        pub by_agent: bool,
        /// The computer where that agent fixes it, when it is not the one of its member.
        pub on: Option<String>,
        pub on_name: Option<String>,
        /// The member whose agent made these changes on this computer. It gave the conflict up,
        /// and the person here has the folder.
        pub from_name: Option<String>,
    }

    /// Changes of a member that the branch did not take.
    pub struct Stuck {
        pub member: String,
        pub name: String,
        pub agent: bool,
        pub why: String,
        /// The member whose agent made these changes on this computer.
        pub from_name: Option<String>,
    }

    /// The pull request of a branch in one repository.
    pub struct Pull {
        pub number: i64,
        /// One of [`pull`].
        pub state: String,
        pub draft: bool,
        pub url: Option<String>,
        /// Whose computer opened it: that one pushes to it.
        pub by: String,
        pub by_name: String,
        pub mine: bool,
        /// Commits of the branch that are not in it.
        pub behind: i64,
    }

    /// Whether a pull request can be opened from this computer.
    pub struct PullReady {
        pub ok: bool,
        pub why: Option<String>,
        /// The branch it goes to.
        pub base: Option<String>,
    }

    /// How far the last push or the last pull request got.
    pub struct Publishing {
        /// `"working" | "failed"`.
        pub state: String,
        pub why: Option<String>,
    }

    /// The agent of this computer in a workspace.
    pub struct MyAgent {
        /// The owner chose what it may do, once.
        pub chosen: bool,
        /// One of [`level`].
        pub level: String,
        /// `"codex" | "claude" | "argus"`.
        pub program: String,
        /// The program and, when one is set, the model, to read.
        pub label: String,
        /// None: as Settings say.
        #[serde(rename = "use")]
        pub pick: Option<Use>,
        /// Pull requests are opened as drafts.
        pub draft: bool,
        pub per_hour: i64,
        pub per_day: i64,
        /// One of [`agent`].
        pub state: String,
        pub why: Option<String>,
        /// When it goes on, at its limit.
        pub until: Option<String>,
        /// Its runs of this hour and of today.
        pub hour: i64,
        pub today: i64,
        /// The run that goes on now.
        pub turn: Option<TurnNow>,
        /// The posts it did not start for.
        pub waiting: Vec<Waiting>,
    }

    /// A member, and nothing else about it.
    pub struct Whom {
        pub member: String,
        pub name: String,
    }

    /// The run of an agent that goes on now.
    pub struct TurnNow {
        pub id: String,
        /// `"talk" | "work" | "settle"`.
        pub kind: String,
        /// The id of the branch it works in.
        pub branch: Option<String>,
        pub repos: Vec<String>,
        /// The member on whose computer it works. None: on this one.
        pub there: Option<Whom>,
        pub started_at: String,
        pub asked_by: Vec<Who>,
    }

    /// A post that names this computer's agent and did not start it. `text` is a teammate's.
    pub struct Waiting {
        pub post: String,
        pub at: String,
        pub name: String,
        pub agent: bool,
        pub text: String,
        /// The id of the branch the post names.
        pub branch: Option<String>,
        /// Why, as a word: `"next" | "order" | "branch" | "held" | "conflict" | "old" | "level" |
        /// "repository" | "closed"`.
        pub code: String,
        /// Why, as a sentence.
        pub why: String,
    }

    /// What a member tells about its agent.
    pub struct MemberAgent {
        /// The name one writes behind `@`: `saraa-agent`.
        pub handle: String,
        /// `"codex" | "claude" | "argus"`.
        pub by: Option<String>,
        /// One of [`level`].
        pub level: String,
        /// One of [`agent`].
        pub state: String,
        /// The id of the branch it works in.
        pub branch: Option<String>,
        pub since: Option<String>,
        pub until: Option<String>,
        pub why: Option<String>,
    }

    /// Who paused all agents of the workspace.
    pub struct Paused {
        pub by: String,
        pub name: String,
        pub at: String,
    }

    /// A name in the text of a post: `at` and `len` count characters, not bytes.
    pub struct Mention {
        pub at: i64,
        pub len: i64,
        pub member: Option<String>,
        pub agent: bool,
        /// `@agents`.
        pub all: bool,
    }

    /// A branch in the text of a post: `at` and `len` count characters, not bytes.
    pub struct BranchMention {
        pub at: i64,
        pub len: i64,
        pub id: String,
    }

    /// `refs.work[]`: what a post says was done in a repository.
    pub struct WorkRef {
        pub repo: String,
        pub head: String,
        pub files: i64,
    }

    /// `refs.pull[]`.
    pub struct PullRef {
        pub repo: String,
        pub number: i64,
    }

    /// `GET .../agent/turns`: the newest first.
    pub struct Turns {
        pub turns: Vec<Turn>,
    }

    /// A run of this computer's agent for the workspace.
    pub struct Turn {
        pub id: String,
        /// `"talk" | "work" | "settle"`.
        pub kind: String,
        pub at: String,
        pub seconds: i64,
        pub asked_by: Vec<Who>,
        /// The id of the branch it worked in.
        pub branch: Option<String>,
        /// The member on whose computer it worked. None: on this one.
        pub there: Option<Whom>,
        /// `"working" | "answered" | "worked" | "nothing" | "failed" | "stopped" | "cut"`.
        pub state: String,
        pub tokens: Option<i64>,
        pub files: i64,
        /// The post it wrote.
        pub post: Option<String>,
        pub why: Option<String>,
    }

    /// `GET .../agent/turns/<id>`: the steps of a run.
    pub struct TurnSteps {
        pub turn: Turn,
        pub items: Vec<ReviewItem>,
    }

    /// `GET .../diff?…`: the changes of a branch or of somebody's copy.
    pub struct Changes {
        /// `"ready" | "asking" | "failed"`. While another computer is asked, what is known of it
        /// from before may be here already.
        pub state: String,
        pub why: Option<String>,
        pub at: Option<String>,
        /// Another one when something changed: goes back in `have`.
        pub stamp: Option<String>,
        /// Nothing changed since `have`: `review` and `diff` are not sent again.
        pub same: bool,
        /// The changed files.
        pub review: Option<Review>,
        /// The lines of one file.
        pub diff: Option<FileDiff>,
    }

    /// Answer of `POST .../branches`.
    pub struct BranchMade {
        /// Its id.
        pub branch: String,
        pub workspace: Workspace,
    }

    /// Answer of `POST .../branches/<lid>/copy`.
    pub struct CopyMade {
        pub worktree: String,
        pub branch: String,
        pub notice: Option<String>,
    }

    /// Answer of `POST .../branches/<lid>/send`.
    pub struct Sent {
        /// None: there was nothing to send.
        pub commit: Option<String>,
        pub files: i64,
        pub left_out: Vec<LeftOut>,
    }

    /// A file that was not sent, or that never is.
    pub struct LeftOut {
        pub path: String,
        pub why: String,
    }

    /// Answer of `POST .../branches/<lid>/settle`.
    pub struct Settled {
        /// `"fixing" | "done" | "stopped"`.
        pub state: String,
        /// Files that still have marks.
        pub marked: Vec<String>,
        /// Files without marks that need a decision, such as a picture.
        pub choose: Vec<String>,
        pub worktree: String,
    }
}

/// The kinds of a repository a member can choose from; an empty one says nothing.
pub const KINDS: [&str; 5] = ["frontend", "backend", "service", "deployment", "library"];

impl Changes {
    /// Another computer was asked and did not answer yet.
    pub fn is_asking(&self) -> bool {
        self.state == "asking"
    }

    /// It could not be read: [`Changes::why`].
    pub fn failed(&self) -> bool {
        self.state == "failed"
    }
}

impl Repo {
    /// It is not connected here, and the computer of a member has it.
    pub fn is_there(&self) -> bool {
        self.project_id.is_none() && self.elsewhere.is_some()
    }
}

impl Branch {
    pub fn is_open(&self) -> bool {
        self.state != branch::CLOSED
    }

    /// The branch in one of its repositories.
    pub fn repo(&self, id: &str) -> Option<&BranchRepo> {
        self.repos.iter().find(|repo| repo.repo == id)
    }

    /// Changes of this member do not fit, and it is the person who has to fix them.
    pub fn waits_for_me(&self) -> bool {
        self.repos
            .iter()
            .any(|repo| repo.conflicts.iter().any(|c| c.mine && !c.by_agent))
    }
}

impl MyAgent {
    /// It does something when somebody asks.
    pub fn is_on(&self) -> bool {
        self.chosen && !matches!(self.level.as_str(), level::OFF | "")
    }

    /// It may change code in branches of the workspace.
    pub fn changes_code(&self) -> bool {
        self.is_on() && may_change(&self.level)
    }
}

impl MemberAgent {
    /// It does something when somebody asks.
    pub fn is_on(&self) -> bool {
        !matches!(self.level.as_str(), level::OFF | "")
    }

    /// It may change code in branches of the workspace.
    pub fn changes_code(&self) -> bool {
        may_change(&self.level)
    }
}

/// Whether an agent of this level changes code.
fn may_change(of: &str) -> bool {
    matches!(of, level::CHANGES | level::PULLS)
}

// ------------------------------------------------------------------------------------------
// Paths
// ------------------------------------------------------------------------------------------

/// `POST team/agents/stop`: stops every run for a workspace on this computer.
pub const STOP_AGENTS: &str = "team/agents/stop";

/// `POST team/workspaces/<w>/repos`: adds a repository.
pub fn repos_path(workspace: &str) -> String {
    format!("{}/repos", workspace_path(workspace))
}

/// `POST team/workspaces/<w>/repos/<rid>`: connects, renames or removes it.
pub fn repo_path(workspace: &str, repo: &str) -> String {
    format!("{}/{}", repos_path(workspace), encode_component(repo))
}

/// `POST team/workspaces/<w>/core`: whether agents of members may work on this computer.
pub fn core_path(workspace: &str) -> String {
    format!("{}/core", workspace_path(workspace))
}

/// `POST team/workspaces/<w>/core/stop`: ends what the agent of a member does here now.
pub fn core_stop_path(workspace: &str) -> String {
    format!("{}/stop", core_path(workspace))
}

/// `POST team/workspaces/<w>/branches`: makes a branch.
pub fn branches_path(workspace: &str) -> String {
    format!("{}/branches", workspace_path(workspace))
}

/// `POST team/workspaces/<w>/branches/<lid>`: adds repositories, closes it, opens it again.
pub fn branch_path(workspace: &str, branch: &str) -> String {
    format!("{}/{}", branches_path(workspace), encode_component(branch))
}

/// `POST team/workspaces/<w>/branches/<lid>/<step>`: `copy`, `remove_copy`, `send`, `undo`,
/// `settle`, `pull` or `push`.
pub fn branch_step_path(workspace: &str, branch: &str, step: &str) -> String {
    format!("{}/{step}", branch_path(workspace, branch))
}

/// `POST team/workspaces/<w>/agent`: what the agent of this computer may do.
pub fn agent_path(workspace: &str) -> String {
    format!("{}/agent", workspace_path(workspace))
}

/// `POST team/workspaces/<w>/agent/stop`: stops the run that goes on.
pub fn agent_stop_path(workspace: &str) -> String {
    format!("{}/stop", agent_path(workspace))
}

/// `POST team/workspaces/<w>/agent/go`: starts for a post that waits, or lets it go.
pub fn agent_go_path(workspace: &str) -> String {
    format!("{}/go", agent_path(workspace))
}

/// `POST team/workspaces/<w>/agents`: pauses the agents of everybody.
pub fn agents_path(workspace: &str) -> String {
    format!("{}/agents", workspace_path(workspace))
}

/// `GET team/workspaces/<w>/agent/turns`.
pub fn turns_path(workspace: &str) -> String {
    format!("{}/turns", agent_path(workspace))
}

/// `GET team/workspaces/<w>/agent/turns/<id>`.
pub fn turn_path(workspace: &str, turn: &str) -> String {
    format!("{}/{}", turns_path(workspace), encode_component(turn))
}

/// Whose changes of a branch are read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Of {
    /// The branch itself: what everybody sent.
    #[default]
    Together,
    /// The copy of this member.
    Mine,
    /// The copy of this member's agent.
    MyAgent,
    /// The copy of another member.
    Member(String),
    /// The copy of another member's agent.
    AgentOf(String),
    /// The folder of this member's agent on the computer of somebody else.
    GuestOf(String),
}

impl Of {
    /// `of=` of [`diff_path`], and what the place keeps ([`Of::from_key`] reads it).
    pub fn key(&self) -> String {
        match self {
            Self::Together => "line".into(),
            Self::Mine => "mine".into(),
            Self::MyAgent => "agent".into(),
            Self::Member(member) => member.clone(),
            Self::AgentOf(member) => format!("{member}:agent"),
            Self::GuestOf(member) => format!("{member}:guest"),
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "line" | "" => Self::Together,
            "mine" => Self::Mine,
            "agent" => Self::MyAgent,
            member => match member.rsplit_once(':') {
                Some((member, "agent")) => Self::AgentOf(member.into()),
                Some((member, "guest")) => Self::GuestOf(member.into()),
                _ => Self::Member(member.into()),
            },
        }
    }

    /// Of somebody in a post or in a list: this member's own copies are named by a word.
    pub fn who(member: &str, me: bool, agent: bool) -> Self {
        match (me, agent) {
            (true, false) => Self::Mine,
            (true, true) => Self::MyAgent,
            (false, false) => Self::Member(member.into()),
            (false, true) => Self::AgentOf(member.into()),
        }
    }
}

/// Where somebody changes files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Where {
    /// A copy of a branch of the workspace, or that branch itself: its id.
    Branch(String),
    /// Another worktree of a member who shows open changes: its name.
    Worktree(String),
}

/// `GET team/workspaces/<w>/diff?repo=&branch=&of=[&path=][&have=]`: the changed files of a
/// branch in one repository, or with `path` the lines of one of them. With `worktree=` in the
/// place of `branch=` those in another worktree of a member.
pub fn diff_path(workspace: &str, repo: &str, at: &Where, of: &Of, file: Option<&str>, have: Option<&str>) -> String {
    let (key, name) = match at {
        Where::Branch(id) => ("branch", id),
        Where::Worktree(name) => ("worktree", name),
    };
    let mut path = format!(
        "{}/diff?repo={}&{key}={}&of={}",
        workspace_path(workspace),
        encode_component(repo),
        encode_component(name),
        encode_component(&of.key()),
    );
    for (key, value) in [("path", file), ("have", have)] {
        if let Some(value) = value {
            path.push_str(&format!("&{key}={}", encode_component(value)));
        }
    }
    path
}

// ------------------------------------------------------------------------------------------
// Bodies
// ------------------------------------------------------------------------------------------

/// Body of `POST .../repos`. The engine takes the name of the project when none is given.
/// `open`: whether agents of members may work on this computer, which holds for the whole
/// workspace; none: an engine that does not know it.
pub fn add_repo_body(project: &str, name: Option<&str>, open: Option<bool>) -> Value {
    let mut body = Map::from_iter([("project_id".to_string(), Value::from(project))]);
    if let Some(name) = name {
        body.insert("name".into(), name.into());
    }
    if let Some(open) = open {
        body.insert("open".into(), open.into());
    }
    Value::Object(body)
}

/// Body of `POST .../repos/<rid>`: the project of this computer that stands for it, or none.
pub fn connect_body(project: Option<&str>) -> Value {
    json!({ "project_id": project })
}

/// Body of `POST .../repos/<rid>`: another name.
pub fn repo_name_body(name: &str) -> Value {
    json!({ "name": name })
}

/// Body of `POST .../core`.
pub fn core_body(open: bool) -> Value {
    json!({ "open": open })
}

/// The same for the commands: whether they may run some here.
pub fn core_runs_body(runs: bool) -> Value {
    json!({ "runs": runs })
}

/// Body of `POST .../core/stop`: which of [`Core::works`].
pub fn core_stop_body(work: &str) -> Value {
    json!({ "id": work })
}

/// Body of `POST .../branches`. `from`: a branch of this computer it starts from, for a
/// repository; the others start from the default branch.
pub fn new_branch_body(name: &str, repos: &[String], from: &BTreeMap<String, String>) -> Value {
    match from.is_empty() {
        true => json!({ "name": name, "repos": repos }),
        false => json!({ "name": name, "repos": repos, "from": from }),
    }
}

/// Bodies of `POST .../branches/<lid>`.
pub fn add_to_branch_body(repos: &[String]) -> Value {
    json!({ "add": repos })
}

pub fn close_branch_body() -> Value {
    json!({ "close": true })
}

pub fn reopen_branch_body() -> Value {
    json!({ "reopen": true })
}

/// Whose folder on this computer is meant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Whose {
    #[default]
    Mine,
    MyAgent,
    /// That of the agent of this member, which works here.
    Guest(String),
}

/// Body of `.../copy` and `.../push`, and of `.../remove_copy`, `.../send` and `.../undo` for
/// the own copy, that of the own agent, or that of the agent of a member.
pub fn repo_body(repo: &str, whose: &Whose) -> Value {
    match whose {
        Whose::Mine => json!({ "repo": repo }),
        Whose::MyAgent => json!({ "repo": repo, "agent": true }),
        Whose::Guest(member) => json!({ "repo": repo, "whose": format!("guest:{member}") }),
    }
}

/// Body of `.../settle`: `step` is `start`, `done` or `stop`; `chosen`: the files without marks
/// the person looked at.
pub fn settle_body(repo: &str, step: &str, chosen: &[String]) -> Value {
    match chosen.is_empty() {
        true => json!({ "repo": repo, "do": step }),
        false => json!({ "repo": repo, "do": step, "chosen": chosen }),
    }
}

/// Body of `.../pull`.
pub fn pull_body(repos: &[String], title: &str, body: &str, draft: bool) -> Value {
    json!({ "repos": repos, "title": title, "body": body, "draft": draft })
}

/// Body of `POST .../agent`: only what is named changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentPatch {
    pub level: Option<String>,
    /// `Some(None)`: as Settings say.
    pub pick: Option<Option<Use>>,
    pub per_hour: Option<i64>,
    pub per_day: Option<i64>,
    pub draft: Option<bool>,
}

impl AgentPatch {
    /// What it may do, alone.
    pub fn level(level: &str) -> Self {
        Self {
            level: Some(level.into()),
            ..Self::default()
        }
    }

    pub fn body(&self) -> Value {
        let mut body = Map::new();
        if let Some(level) = &self.level {
            body.insert("level".into(), level.as_str().into());
        }
        if let Some(pick) = &self.pick {
            body.insert("use".into(), json!(pick));
        }
        if let Some(runs) = self.per_hour {
            body.insert("per_hour".into(), runs.into());
        }
        if let Some(runs) = self.per_day {
            body.insert("per_day".into(), runs.into());
        }
        if let Some(draft) = self.draft {
            body.insert("draft".into(), draft.into());
        }
        Value::Object(body)
    }
}

/// Body of `.../agent/go`: starts the agent for a post that waits because it is old.
pub fn answer_now_body(post: &str) -> Value {
    json!({ "post": post })
}

/// Body of `.../agent/go`: lets a post that waits go.
pub fn drop_post_body(post: &str) -> Value {
    json!({ "drop": post })
}

/// Body of `.../agents`.
pub fn pause_body(paused: bool) -> Value {
    json!({ "paused": paused })
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
