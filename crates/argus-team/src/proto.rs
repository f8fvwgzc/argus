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
//!
//! A branch travels on a byte stream of the link: the receiver opens it with [`Fetch`],
//! the owner answers with one [`FetchAnswer`] frame and then the bytes of the bundle.

use crate::host::{Running, Worktree};
use crate::records::Refs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
