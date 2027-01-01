//! What the agent needs from the daemon, and the plain data the two hand each other. This
//! crate knows neither the team's link nor the board: the daemon translates.

use anyhow::Result;
use argus_providers::{Tokens, Use};
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The daemon, as the agent sees it. No lock of this crate is held while one of these is
/// called, so each may take locks of its own.
pub trait Host: Send + Sync + 'static {
    /// The daemon's own database.
    fn store(&self) -> &dyn GraphStore;
    /// The data folder (`~/.argus`). The empty folders of turns that only read are in it.
    fn data_dir(&self) -> PathBuf;
    /// Unix seconds.
    fn now(&self) -> i64;
    /// So many seconds the user's clock is ahead of UTC at that time.
    fn offset(&self, unix: i64) -> i64 {
        crate::time::offset(unix)
    }
    /// The user's home folder: a path below it is not posted as it is.
    fn home(&self) -> Option<PathBuf> {
        std::env::home_dir()
    }

    // ---- once a second, on the worker: from memory only ------------------

    /// The user's switch of the team link is on. While it is off nothing starts: nobody would
    /// read the answer.
    fn is_linked(&self) -> bool {
        true
    }

    /// The workspaces of this computer, those it only reads among them.
    fn spaces(&self) -> Vec<Space>;

    // ---- when there is something new, and by turns -----------------------

    /// Who and what is in the workspace.
    fn view(&self, workspace: &str) -> Option<View>;
    /// The posts of people and agents with a `seq` above `after`, oldest first, those of this
    /// computer among them. No facts of Argus. It may give only the first ones, and is asked
    /// again until there are none. An error: they could not be read now, and are asked for
    /// again in the next round.
    fn posts(&self, workspace: &str, after: i64) -> Result<Vec<Post>>;
    /// What the members and the user are shown of this computer's agent from now on.
    fn told(&self, workspace: &str, told: Told);

    // ---- on a thread of its own: each may take long ----------------------

    /// Whether a turn could run now. `None`: the choice of the settings.
    fn ready(&self, pick: Option<&Use>) -> Result<Ready, NotReady>;
    /// The facts and posts for a turn, between their two marks: every word of a teammate is
    /// inside. Nothing stands above the first mark, as this crate puts its own sentence there.
    fn block(&self, ask: &BlockAsk) -> Option<Block>;
    /// What the graph of the code at a place knows about a question; empty when that is
    /// nothing, or when it takes too long. Only what the code says, and nothing of the user's
    /// memory: the answer goes to the team. `name`: the repository as the workspace calls it.
    fn graph(&self, at: CodeAt, name: &str, question: &str) -> String;
    /// One run of the program. `hear` gets each of its rows, as the board shows them, when it
    /// is made and whenever it changes.
    fn run(&self, run: Run, hear: &mut dyn FnMut(Value)) -> Ran;
    /// End the run of `turn`. Nothing happens when it is over already.
    fn stop(&self, turn: &str);
    /// The open branch of this name, made when there is none, in `repos` too. Gives its id.
    fn make_branch(&self, workspace: &str, name: &str, repos: &[String]) -> anyhow::Result<String>;
    /// The agent's copies of a branch, made when they are not there and moved to where the
    /// branch is. Until [`Host::end_work`] of the same turn nobody else changes them.
    fn begin_work(
        &self,
        turn: &str,
        workspace: &str,
        branch: &str,
        repos: &[String],
        write: bool,
    ) -> Result<Work, NoWork>;
    /// The same at the member who has the repositories, where this computer has none of them:
    /// the files stay there, and the run reaches them by tools.
    fn begin_there(&self, turn: &str, workspace: &str, ask: &ThereAsk) -> Result<WorkThere, NoWork>;
    /// The end of what [`Host::begin_work`] or [`Host::begin_there`] began. `well`: commit what
    /// is new and send it to the members. Otherwise the files stay in the copies as they are, nothing is sent, and
    /// [`Sent::files`] counts what stays there.
    fn end_work(&self, turn: &str, message: &str, well: bool) -> Vec<Sent>;
    /// Push the branch and open a pull request for each of the repositories.
    fn open_pulls(&self, ask: &PullAsk) -> Pulled;
    /// A post by this computer's agent.
    fn post(&self, workspace: &str, text: &str, refs: PostRefs) -> anyhow::Result<Posted>;
    /// Tell the members that a turn ended before it was done. `changes`: it left files in its
    /// copy, which are not sent. `there`: the member at whose computer that copy is, when it is
    /// not this one.
    fn ended_early(&self, workspace: &str, branch: Option<&str>, changes: bool, there: Option<&str>);
    /// The agent settles this conflict no more: it is for the user.
    fn leave_conflict(&self, workspace: &str, branch: &str, repo: &str);
    /// `text` without what looks like a key or a password.
    fn withhold(&self, text: &str) -> String;
}

/// A workspace, as the worker asks for it every second.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Space {
    pub id: String,
    /// When this computer made or joined it. A workspace that was left and joined again has
    /// the same id and another time, and what was chosen for the first one is over.
    pub created_at: i64,
    /// The `seq` of its newest post.
    pub last_seq: i64,
    /// This computer is a participant or the admin. A viewer's agent does nothing.
    pub takes_part: bool,
    /// Somebody paused all agents of the workspace.
    pub paused: bool,
}

/// Who and what is in a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub name: String,
    /// This computer's member.
    pub me: String,
    /// The user's name as it was typed on this computer, not as the list of the workspace's
    /// admin has it: it stands in a prompt outside of the marks.
    pub user: String,
    /// The name of this computer's agent: `bat-agent`.
    pub agent: String,
    /// The folders of this computer were looked at since Argus started. Until then every
    /// repository seems not to be here.
    pub looked: bool,
    pub repos: Vec<Repo>,
    pub branches: Vec<Branch>,
    pub members: Vec<Member>,
}

impl View {
    pub fn repo(&self, id: &str) -> Option<&Repo> {
        self.repos.iter().find(|repo| repo.id == id)
    }

    pub fn branch(&self, id: &str) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.id == id)
    }

    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|member| member.id == id)
    }
}

/// A repository of the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repo {
    pub id: String,
    /// One word, and no two of a workspace are alike.
    pub name: String,
    /// The project here that stands for it, and its main folder; `None` when it is not
    /// connected on this computer.
    pub project_id: Option<String>,
    pub root: Option<PathBuf>,
    /// The branch no agent works in: `main`.
    pub default_branch: Option<String>,
    /// The member at whose computer the agent can work on it, when it is not connected here.
    pub elsewhere: Option<Elsewhere>,
}

impl Repo {
    pub fn is_here(&self) -> bool {
        self.project_id.is_some() && self.root.is_some()
    }

    /// The other computer where the agent works on it: it is not here, and its person there
    /// lets the agents of members do that.
    pub fn there(&self) -> Option<&Elsewhere> {
        let elsewhere = self.elsewhere.as_ref().filter(|_| !self.is_here());
        elsewhere.filter(|elsewhere| elsewhere.state == Open::Yes)
    }
}

/// A member who has a repository that is not connected on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Elsewhere {
    pub member: String,
    /// The name people know that computer by.
    pub name: String,
    pub state: Open,
}

/// Whether agents of members can work at a computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Open {
    Yes,
    /// Its person did not allow it, or did not decide yet.
    #[default]
    No,
    /// Its Argus is too old for that.
    Old,
    Away,
}

/// A branch of the workspace, the closed ones too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branch {
    pub id: String,
    pub name: String,
    pub open: bool,
    /// The ids of its repositories.
    pub repos: Vec<String>,
    /// Commits of this computer that do not fit to the newer ones of the team, and that its
    /// agent is to put together with them. Those that are for the user are not among them.
    pub conflicts: Vec<Conflict>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conflict {
    pub repo: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub name: String,
    /// The name of its agent: `saraa-agent`.
    pub agent: String,
    pub online: bool,
    /// What its computer says of its agent; `None` when it says nothing, as an older Argus.
    pub told: Option<Told>,
}

/// A post of a person or an agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Post {
    /// The order it arrived in on this computer.
    pub seq: i64,
    /// The same on every computer: `p_<12 hex>_<n>`.
    pub id: String,
    /// Unix seconds, by the author's clock.
    pub at: i64,
    /// The member it comes from.
    pub author: String,
    pub name: String,
    pub by_agent: bool,
    /// It comes from this computer: from the user or from the user's agent.
    pub mine: bool,
    pub by_viewer: bool,
    pub text: String,
    /// The members whose agents it names, in the order it names them, this computer's among
    /// them. In a post of an agent only the names that count there.
    pub agents: Vec<String>,
    /// It names all agents.
    pub all: bool,
    /// The branches of the workspace it names, in that order.
    pub branches: Vec<String>,
    /// The branch it was written in, for an agent's post.
    pub branch: Option<String>,
    /// The posts it answers.
    pub re: Vec<String>,
    /// 0 for a person's post, 1 more than what it answers for an agent's.
    pub chain: u32,
}

/// What an agent may do by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    /// Reads and answers in the chat.
    Answers,
    /// Changes code in branches of the workspace too.
    Changes,
    /// Opens pull requests too.
    Pulls,
}

impl Level {
    pub fn id(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Answers => "answers",
            Level::Changes => "changes",
            Level::Pulls => "pulls",
        }
    }

    pub fn parse(text: &str) -> Option<Level> {
        [Level::Off, Level::Answers, Level::Changes, Level::Pulls]
            .into_iter()
            .find(|level| level.id() == text)
    }
}

/// How it stands with an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    #[default]
    Off,
    Ready,
    Working,
    /// Posts wait for something else than a run that is over soon.
    Waiting,
    /// Somebody paused all agents of the workspace.
    Paused,
    /// All runs of this hour or this day are used.
    Limit,
    /// Agents answered each other ten times without a person.
    Rounds,
    /// It cannot run on this computer now.
    NotReady,
}

impl Standing {
    pub fn id(self) -> &'static str {
        match self {
            Standing::Off => "off",
            Standing::Ready => "ready",
            Standing::Working => "working",
            Standing::Waiting => "waiting",
            Standing::Paused => "paused",
            Standing::Limit => "limit",
            Standing::Rounds => "rounds",
            Standing::NotReady => "not_ready",
        }
    }

    pub fn parse(text: &str) -> Option<Standing> {
        use Standing::*;
        [Off, Ready, Working, Waiting, Paused, Limit, Rounds, NotReady]
            .into_iter()
            .find(|standing| standing.id() == text)
    }
}

/// What the members are told of an agent. Words and times only: nothing of the user's screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub level: Level,
    /// `codex` or `claude`; `None` until that is known.
    pub by: Option<String>,
    pub standing: Standing,
    /// The branch it works in.
    pub branch: Option<String>,
    /// Since when it works.
    pub since: Option<i64>,
    /// When it goes on, with [`Standing::Limit`].
    pub until: Option<i64>,
    /// One word of [`crate::Code`], with [`Standing::Waiting`] and [`Standing::NotReady`].
    pub why: Option<String>,
}

/// Where the code is that the graph is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeAt<'a> {
    /// In the user's own folder of a project, by its id.
    Project(&'a str),
    /// In a copy that a branch has on this computer.
    Copy(&'a Path),
    /// At another member's, where this turn began its work, by the id of the repository.
    There { turn: &'a str, repo: &'a str },
}

/// The program that would run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    /// `codex`, `claude`, or `argus` for Argus's own agent.
    pub program: String,
    /// The program and the model in words: `Codex · GPT-6-Luna`.
    pub label: String,
}

/// Why no turn can run on this computer now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotReady {
    /// As in [`Ready`]; empty when it is not known.
    pub program: String,
    pub label: String,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    NotInstalled,
    /// Its version, and the first one that will do.
    TooOld {
        version: String,
        needs: String,
    },
    NotSignedIn,
    /// Less than 1 GB is free.
    DiskFull,
    /// Something else, in a sentence for the user.
    Other(String),
}

/// What the block of a turn has to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockAsk {
    pub workspace: String,
    /// [`Block::seq`] of the last block this conversation was given: only what is newer is
    /// told. `None` for a conversation that begins.
    pub since: Option<i64>,
    /// The posts to answer, by id. They are always in the block, whole, with the mark `>>`.
    pub answer: Vec<String>,
    /// The branch of the turn: it has the mark `*`.
    pub branch: Option<String>,
    /// The folders the turn may read, and those it may change.
    pub read: Vec<Place>,
    pub write: Vec<Place>,
    /// The files with a conflict to settle: repository and path.
    pub settle: Vec<(String, String)>,
    /// What the turn has at another computer in the place of folders, each with the name of
    /// that computer's member.
    pub there: Vec<(String, PlaceThere)>,
}

/// A folder of a repository on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub repo: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub text: String,
    /// The `seq` of the newest post that is told with it.
    pub seq: i64,
}

/// One run of the program.
#[derive(Debug, Clone, Default)]
pub struct Run {
    /// The id of its turn, for [`Host::stop`].
    pub turn: String,
    pub workspace: String,
    /// `None`: the choice of the settings.
    pub pick: Option<Use>,
    /// Where it runs. For a run that changes files the first one of `write`.
    pub folder: PathBuf,
    /// The repository the graph tools answer for.
    pub graph: Option<PathBuf>,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
    /// It works by tools on what [`Host::begin_there`] of its turn began, and on nothing of
    /// this computer: `folder` is empty.
    pub there: bool,
    /// The conversation to go on in.
    pub thread: Option<String>,
    pub prompt: String,
    /// It is stopped after so many seconds.
    pub seconds: u64,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum End {
    Answered,
    #[default]
    Failed,
    Stopped,
    TimedOut,
    /// Nothing of it ran.
    NotStarted,
}

#[derive(Debug, Clone, Default)]
pub struct Ran {
    pub end: End,
    /// Its last message. There exactly when it is [`End::Answered`].
    pub answer: Option<String>,
    /// Why there is no answer, for the user of this computer.
    pub why: Option<String>,
    pub thread: Option<String>,
    /// The conversation it was to go on in is gone: the same run has to begin a new one.
    pub thread_lost: bool,
    /// Nothing is wrong with it, the same run can go in a moment.
    pub busy: bool,
    pub tokens: Option<Tokens>,
}

/// The copies of a turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Work {
    /// In the order of the repositories that were asked for.
    pub copies: Vec<Copied>,
    /// The last turn there ended early, and its changes are still in the copies.
    pub cut: bool,
}

/// The agent's copy of a branch in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    pub repo: String,
    pub path: PathBuf,
    /// Commits of others came since the agent's last turn there.
    pub moved: bool,
    /// Files with marks of a conflict that this turn has to settle.
    pub conflict: Vec<String>,
}

/// What a turn wants to work on at another computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThereAsk {
    /// `None`: it reads what the default branch has.
    pub branch: Option<String>,
    /// All of them are at the same member.
    pub repos: Vec<String>,
    pub write: bool,
    /// It is over after so many seconds at the latest.
    pub seconds: u64,
}

/// What a turn has at another computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkThere {
    /// The member's name.
    pub name: String,
    pub places: Vec<PlaceThere>,
    /// The last turn there ended early, and its changes are still in its folder there.
    pub cut: bool,
    /// The person there lets it run commands.
    pub runs: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaceThere {
    pub repo: String,
    pub write: bool,
    /// `#fix-login`, or `main at 1a2b3c4`.
    pub at: String,
    pub moved: bool,
    pub conflict: Vec<String>,
}

/// Why the copies of a branch cannot be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoWork {
    /// Somebody else works in the repository. It can go in a moment.
    Busy,
    /// The agent's copy has files that nobody sent and that no turn of its own left there.
    Held,
    /// A conflict in it is for the user to settle.
    Conflict,
    /// The branch was closed.
    Closed,
    /// The person of the other computer does not allow it, or did not decide yet.
    NotOpen,
    /// The other computer is not connected.
    Away,
    /// The other computer has an older Argus.
    Old,
    /// The person of the other computer ended it.
    Stopped,
    /// Something else, in a sentence for the user.
    Failed(String),
}

/// What became of the changes in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sent {
    pub repo: String,
    /// `None`: there was nothing to commit, or it could not be.
    pub commit: Option<String>,
    pub files: usize,
    /// Path and reason of what is not in the commit.
    pub left_out: Vec<(String, String)>,
    /// Files that still have the marks of a conflict: then nothing was committed.
    pub marked: Vec<String>,
    /// Why it could not be committed, for the user.
    pub why: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullAsk {
    pub workspace: String,
    pub branch: String,
    pub repos: Vec<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pulled {
    /// Repository and number.
    pub opened: Vec<(String, u64)>,
    /// Repository, and why there is none, for the user.
    pub failed: Vec<(String, String)>,
}

/// What a post of the agent points to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostRefs {
    /// `codex` or `claude`.
    pub by: String,
    /// The posts it answers, at most [`crate::RE_MAX`].
    pub re: Vec<String>,
    pub branch: Option<String>,
    pub work: Vec<WorkRef>,
    /// Repository and number of each pull request.
    pub pulls: Vec<(String, u64)>,
}

/// A commit of a turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkRef {
    pub repo: String,
    pub head: String,
    pub files: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Posted {
    pub seq: i64,
    pub id: String,
}
