//! The types of an earlier Argus as they were, word for word: what this program sends and
//! stores has to go through them. They are not changed when the types of today are.

#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A program that works on an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Codex,
    Claude,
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

/// A workspace on this computer. Its record is owned by the project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceRec {
    pub id: String,
    pub name: String,
    pub project_id: String,
    /// This computer's role: `admin`, `participant` or `viewer`.
    pub role: String,
    /// The admin's fingerprint.
    pub admin: String,
    /// This computer's fingerprint when it joined.
    pub me: String,
    /// The first commit of the project's repository.
    pub root: String,
    pub agents_read: bool,
    /// The highest sequence number given out here: to posts and to new overlaps.
    pub last_seq: i64,
    /// For each author, the number of its newest post that is known here.
    pub heads: BTreeMap<String, u64>,
    pub created_at: i64,
    /// The admin took this computer off the list.
    pub removed: bool,
    /// The admin left: the list can no longer change.
    pub closed: bool,
}

/// A member as the admin's list names it, and what this computer saw of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberRec {
    pub id: String,
    pub name: String,
    pub role: String,
    /// Where to dial it, as the admin's list says.
    pub addresses: Vec<String>,
    /// Where it last connected from, as this computer saw it.
    pub seen: Option<String>,
    pub last_seen: Option<i64>,
    /// It said goodbye, and the admin's list has not said so yet.
    pub left: bool,
}

/// What a post points to. Only what is set is written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Refs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<String>,
    /// `codex` or `claude`: the agent of a run a `started` fact tells of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// One post of the channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostRec {
    /// The order it arrived in on this computer.
    pub seq: i64,
    /// The author's fingerprint.
    pub author: String,
    /// The author's own number for it, counted from 1.
    pub n: u64,
    /// Unix seconds, by the author's clock.
    pub at: i64,
    /// `say`, `note`, `started`, `done`, `shared`, `joined` or `left`.
    pub kind: String,
    pub text: String,
    /// `person`, `agent` or `argus`.
    pub by: String,
    /// `codex` or `claude` for an agent.
    pub agent: Option<String>,
    /// The author's name when the post arrived.
    pub name: String,
    pub refs: Refs,
}

/// A branch a teammate's fetch brought here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fetched {
    #[serde(rename = "ref")]
    pub name: String,
    pub head: String,
    pub at: i64,
}

/// A branch its owner shared.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedRec {
    /// The owner's own id for it: 16 hex characters.
    pub sid: String,
    /// The owner's fingerprint.
    pub member: String,
    pub branch: String,
    pub head: String,
    pub files: u32,
    pub shared_at: i64,
    pub fetched: Option<Fetched>,
    /// The worktree it was opened in, on this computer.
    pub worktree: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Hello {
        w: String,
        #[serde(default)]
        heads: BTreeMap<String, u64>,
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

/// The first frame each side sends on its frames stream. A member counts as connected only
/// after this arrived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`VERSION`].
    pub v: u32,
    /// The UDP port the sender's link listens on, so the receiver can dial it later.
    pub port: u16,
}

/// The one frame a guest gets back. No frame at all means: nothing here for you.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum GuestAnswer {
    /// The code was right. The admin has not decided yet: come back.
    Waiting,
    /// The admin admitted this computer. `data` is what the layer above hands the joiner.
    Joined {
        data: serde_json::Value,
    },
    Refused,
    /// The invite id was right and the code was not. `left` more tries before the invite
    /// is void.
    WrongCode {
        left: u32,
    },
}
