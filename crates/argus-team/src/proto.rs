//! The messages of a workspace, carried as frames of the link. Every message names its
//! workspace in `w`; who sent it is the certificate of the connection, never a field.
//!
//! | `t` | From | What it says |
//! |---|---|---|
//! | `hello` | any member | The number of the newest post it knows of each author. |
//! | `members` | the admin only | The workspace's name and the whole member list. |
//! | `presence` | any member | Its worktrees and what runs (nothing of a viewer's is kept). |
//! | `post` | participant, admin | One post of its own. |
//! | `want` | any member | "Send me your posts after number `after`." |
//! | `caught` | participant, admin | The answer to `want` ends: "that was all, my newest post is `head`." |
//! | `shares` | participant, admin | The whole list of the branches it shares. |
//! | `bye` | any member | It leaves the workspace. |
//! | `repos` | participant, admin | Every repository of the workspace it knows, and which of them are connected there. |
//! | `lanes` | participant, admin | The branches of the workspace it knows. A long list comes in pieces. |
//! | `heads` | participant, admin | For one repository: where each branch stands there, and what it offers. |
//! | `places` | participant, admin | For one repository: its worktrees, what runs there and its copies of branches. |
//! | `agent` | participant, admin | What its own agent may do here and what it does now. |
//! | `rules` | participant, admin | Whether the agents of the workspace are paused. |
//! | `ended` | participant, admin | A turn of the receiver's agent there is over before its end, and why. |
//!
//! `ended` goes to whoever has a turn there. The six before it go only to a computer whose `hello` said `v` [`LANES`] or more on the connection
//! there is now: an earlier program drops them, and what it cannot say it is not counted on
//! for. For the same reason nobody counts on what a member said in them once its connection
//! ended: it is shown as away with it, and all of it is forgotten when it comes back with an
//! earlier program. They are told when two computers meet, when something changed, and once
//! more every minute, as a frame can be lost.
//!
//! A branch travels on a byte stream of the link: the receiver opens it with [`Fetch`],
//! the owner answers with one [`FetchAnswer`] frame and then the bytes of the bundle. A
//! receiver that said it can wait may get `{"t":"wait"}` frames before that answer.
//!
//! The agent of a member whose computer does not have a repository works at one who has it. Each
//! step of that is a byte stream too ([`CoreAsk`], [`CoreAnswer`]), and only computers that said
//! `v` [`KNOWS`] do it with each other.

use crate::host::{Running, Worktree};
use crate::records::Refs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// A post is much larger than the rest. A message is made, sent and gone: nothing keeps many.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Hello {
        w: String,
        #[serde(default)]
        heads: BTreeMap<String, u64>,
        /// Which messages the program knows: 1 is one that does not say it.
        #[serde(default = "one")]
        v: u32,
    },
    Members {
        w: String,
        name: String,
        members: Vec<WireMember>,
    },
    Presence {
        w: String,
        #[serde(default)]
        worktrees: Vec<Worktree>,
        #[serde(default)]
        running: Vec<Running>,
    },
    Post {
        w: String,
        n: u64,
        at: i64,
        kind: String,
        #[serde(default)]
        text: String,
        by: String,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        refs: Refs,
    },
    Want {
        w: String,
        after: u64,
    },
    Caught {
        w: String,
        head: u64,
    },
    Shares {
        w: String,
        #[serde(default)]
        list: Vec<WireShared>,
    },
    Bye {
        w: String,
    },
    Repos {
        w: String,
        #[serde(default)]
        list: Vec<WireRepo>,
        /// The ids of those that are connected on the sender's computer.
        #[serde(default)]
        here: Vec<String>,
        /// The sender lets the agents of members work on those.
        #[serde(default)]
        agents_here: bool,
    },
    Lanes {
        w: String,
        #[serde(default)]
        list: Vec<WireLane>,
    },
    Heads {
        w: String,
        rid: String,
        #[serde(default)]
        list: Vec<WireHead>,
    },
    Places {
        w: String,
        rid: String,
        #[serde(default)]
        worktrees: Vec<Worktree>,
        #[serde(default)]
        running: Vec<Running>,
        #[serde(default)]
        copies: Vec<WireCopy>,
        /// The copies there in which the agents of other members work.
        #[serde(default)]
        guests: Vec<WireGuest>,
    },
    Agent {
        w: String,
        #[serde(flatten)]
        told: AgentTold,
    },
    Rules {
        w: String,
        #[serde(flatten)]
        rules: WireRules,
    },
    /// The turn of the receiver's agent on the sender's computer is over before its end. Its next
    /// call would hear it too; this is for a program that thinks for long and makes none.
    Ended {
        w: String,
        turn: String,
        /// As in [`CoreAnswer::why`].
        why: String,
    },
}

/// What this program says in the `v` of its `hello`: it knows every message above, and its agents
/// can work at another member and let others work here.
pub const KNOWS: u32 = 3;
/// From this one on a program knows the repositories, the branches and the agents of a workspace.
pub const LANES: u32 = 2;

fn one() -> u32 {
    1
}

impl Msg {
    /// The workspace a message is for.
    pub fn workspace(&self) -> &str {
        match self {
            Msg::Hello { w, .. }
            | Msg::Members { w, .. }
            | Msg::Presence { w, .. }
            | Msg::Post { w, .. }
            | Msg::Want { w, .. }
            | Msg::Caught { w, .. }
            | Msg::Shares { w, .. }
            | Msg::Repos { w, .. }
            | Msg::Lanes { w, .. }
            | Msg::Heads { w, .. }
            | Msg::Places { w, .. }
            | Msg::Agent { w, .. }
            | Msg::Rules { w, .. }
            | Msg::Ended { w, .. }
            | Msg::Bye { w } => w,
        }
    }
}

/// One entry of the admin's member list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireMember {
    pub id: String,
    pub name: String,
    pub role: String,
    pub addresses: Vec<String>,
}

/// One branch its owner shares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireShared {
    pub sid: String,
    pub branch: String,
    pub head: String,
    pub files: u32,
    pub shared_at: i64,
}

/// What a joiner gets from the host once the admin admitted it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Admitted {
    pub w: String,
    pub name: String,
    /// The first commit of the workspace's repository. The joiner's project must have it.
    pub root: String,
    pub members: Vec<WireMember>,
}

/// The first frame of a stream that asks for a shared branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fetch {
    pub t: String,
    pub w: String,
    pub sid: String,
    /// Commits the receiver has, so that they are not sent again.
    pub have: Vec<String>,
    /// The receiver knows `{"t":"wait"}`: while the bundle is written the owner sends that
    /// frame from time to time, before its answer. Without this it gets the answer alone.
    pub wait: bool,
}

/// The owner's answer: the bundle of `bytes` bytes follows when `ok`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FetchAnswer {
    pub ok: bool,
    pub head: String,
    pub bytes: u64,
    pub why: Option<String>,
}

/// One repository of a workspace, as every member tells it. The entry with the higher `ver`
/// holds, and of two with one `ver` the one with the higher `by`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireRepo {
    /// `r_` and 16 hex characters, made from the workspace and the first commit.
    pub rid: String,
    /// One plain word.
    pub name: String,
    /// Empty or one of [`crate::repos::KINDS`].
    pub kind: String,
    /// The first commit: a project with it is a copy of this repository.
    pub root: String,
    pub ver: u64,
    /// Who made this entry the way it is now.
    pub by: String,
    /// Who put the repository into the workspace.
    pub added_by: String,
    pub gone: bool,
    pub at: i64,
}

/// One branch of a workspace, with a counter of its own for each thing that can change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireLane {
    /// `b_` and 16 hex characters, made from the workspace and the name.
    pub lid: String,
    /// For the name and for whether it is open.
    pub ver: u64,
    pub by: String,
    pub name: String,
    pub open: bool,
    pub made_by: String,
    /// The agent of `made_by` made it.
    pub made_agent: bool,
    pub made_at: i64,
    /// When the name or `open` changed last.
    pub at: i64,
    pub repos: Vec<WireLaneRepo>,
}

/// A repository a branch is in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireLaneRepo {
    pub rid: String,
    /// Who puts the commits together, and where the branch began.
    pub k: WireKeeper,
    /// The pull request.
    pub p: Option<WirePull>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireKeeper {
    pub ver: u64,
    pub by: String,
    /// `None`: nobody began the branch in this repository.
    pub keeper: Option<String>,
    pub start: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirePull {
    pub ver: u64,
    pub by: String,
    pub number: u64,
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    /// The commit that was pushed last.
    pub head: String,
    /// Who opened it.
    pub who: String,
}

/// Where a branch stands in one repository on the sender's computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireHead {
    pub lid: String,
    /// Its git can put commits together without a folder.
    pub can: bool,
    pub line: Option<String>,
    /// Member and commit: what the line does not have yet.
    pub open: Vec<(String, String)>,
    pub stuck: Vec<WireStuck>,
    /// Files the line changes and commits it adds, against where it left the default branch.
    pub files: u32,
    pub ahead: u32,
    /// Those of the sender's own `open` commits that the agent of another member made on its
    /// computer: the commit, and the first 16 characters of that member's id. They are empty when
    /// that agent gave a conflict up: it is for the person there then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guests: Vec<(String, String)>,
}

/// A commit that could not be taken into the line, and the one member that has to see to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireStuck {
    pub member: String,
    pub commit: String,
    /// Changed on both sides.
    pub files: Vec<String>,
    /// Refused for another reason than lines that both sides changed.
    pub why: Option<String>,
    /// That member's agent settles it.
    pub agent: bool,
}

/// A member's own worktree of a branch of the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireCopy {
    pub lid: String,
    /// The agent's copy and not the person's.
    pub agent: bool,
    /// `same`, `changed` or `working`.
    pub state: String,
    pub files: u32,
    /// The changed files, at most 100. New ones are among them: this is a copy of a branch of the
    /// workspace, and what lies there is on its way to all.
    pub paths: Vec<String>,
}

/// The copy of a branch in which the agent of `member` works on the sender's computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireGuest {
    pub member: String,
    #[serde(flatten)]
    pub copy: WireCopy,
}

/// What a member's own agent may do in the workspace and what it does now. No text its
/// owner reads is in it: `why` is one short word.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentTold {
    /// `off`, `answers`, `changes` or `pulls`.
    pub level: String,
    /// `codex` or `claude`.
    pub by: Option<String>,
    /// `off`, `ready`, `working`, `waiting`, `paused`, `limit`, `rounds` or `not_ready`.
    pub state: String,
    /// The branch it works in.
    pub lid: Option<String>,
    pub since: Option<i64>,
    /// When a limit is over.
    pub until: Option<i64>,
    pub why: Option<String>,
}

/// Whether all agents of the workspace are paused. The higher `ver` holds, then the higher `by`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireRules {
    pub paused: bool,
    pub ver: u64,
    pub by: String,
    pub at: i64,
}

/// The first frame of a stream that asks for commits of a branch of the workspace. The answer
/// is a [`FetchAnswer`]: `head` is the commit that was asked for, or the owner's line when
/// that one has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaneFetch {
    /// `lane`.
    pub t: String,
    pub w: String,
    pub rid: String,
    pub lid: String,
    pub commit: String,
    pub have: Vec<String>,
    pub wait: bool,
}

/// The first frame of a stream that asks what a member changes now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangesAsk {
    /// `changes`.
    pub t: String,
    pub w: String,
    pub rid: String,
    /// `line`, `own` or `agent` with `lid`, `guest` with `lid` and `guest`, or `worktree` with
    /// `worktree`.
    pub of: String,
    /// The member whose agent works in that copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guest: Option<String>,
    pub lid: Option<String>,
    /// The folder's name.
    pub worktree: Option<String>,
    /// One file's lines and not the list of files.
    pub path: Option<String>,
    /// The stamp of the answer the asker has.
    pub have: Option<String>,
    pub wait: bool,
}

/// The answer to [`ChangesAsk`]: one frame. The list of files or the lines of one follow behind
/// it as JSON, up to the end of the stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangesAnswer {
    pub ok: bool,
    /// Nothing changed since the stamp the asker has.
    pub same: bool,
    pub stamp: String,
    pub review: Option<serde_json::Value>,
    pub diff: Option<serde_json::Value>,
    /// One word: why not.
    pub why: Option<String>,
}

/// The first frame of a stream with which the agent of a member works on the receiver's computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoreAsk {
    /// `core`.
    pub t: String,
    pub w: String,
    /// `begin`, `call`, `end` or `leave`. The arguments of a call follow as JSON behind this frame,
    /// and the message of an end as text, each up to the end of the stream. `leave`: the agent does
    /// not settle its conflict in the branch `lid` of the repositories `rids`; it is for the person
    /// there.
    #[serde(rename = "do")]
    pub what: String,
    /// For `begin`: the id of the turn, its branch, the repositories, and whether it writes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub turn: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lid: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rids: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub write: bool,
    /// The asker makes this one up each time its program starts. What the receiver has of the same
    /// member with another one is from a program that ended.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub boot: String,
    /// What a `begin` gave, for the others. An `end` without it names the `turn`: the answer to
    /// its `begin` was lost.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// For `call`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tool: String,
    /// For `end`: the turn ended well.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub well: bool,
}

/// The answer to [`CoreAsk`]: one frame, and before it `{"t":"wait"}` from time to time while the
/// computer works. The text of a call follows behind it up to the end of the stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoreAnswer {
    pub ok: bool,
    /// One word of a fixed list, and a sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The name of the computer's user.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub on: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<WirePlace>,
    /// The last turn there ended early.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// For `begin`: this turn has the tool `run_command` too. An older Argus says nothing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub runs: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<WireSent>,
}

/// A repository a turn has on another computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirePlace {
    pub rid: String,
    pub write: bool,
    /// `#fix-login`, or `main at 1a2b3c4`.
    pub at: String,
    pub moved: bool,
    pub conflict: Vec<String>,
}

/// What a turn sent in one repository of another computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WireSent {
    pub rid: String,
    pub commit: Option<String>,
    pub files: u32,
    pub left_out: Vec<(String, String)>,
    pub marked: Vec<String>,
    pub why: Option<String>,
}
