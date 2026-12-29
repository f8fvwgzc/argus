//! What a workspace keeps in the daemon's database, as [`AppRecord`]s of five kinds:
//! `team_workspace`, `team_member`, `team_post`, `team_draft` and `team_shared`. Every
//! field has a default, so a later version can add one.

use anyhow::{Context, Result};
use argus_core::AppRecord;
use argus_store::GraphStore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const WORKSPACE: &str = "team_workspace";
pub const MEMBER: &str = "team_member";
pub const POST: &str = "team_post";
pub const DRAFT: &str = "team_draft";
pub const SHARED: &str = "team_shared";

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

/// What an agent wrote for the team, waiting for the user's click.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftRec {
    pub id: String,
    pub issue: i64,
    pub agent: Option<String>,
    pub text: String,
    pub at: i64,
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

impl SharedRec {
    /// The id every computer of the workspace knows it by: no two owners can have the same.
    pub fn id(&self) -> String {
        shared_id(&self.member, &self.sid)
    }
}

/// The id of the branch `sid` of the owner `member`, the same on every computer.
pub fn shared_id(member: &str, sid: &str) -> String {
    let hash = blake3::hash(format!("{member}:{sid}").as_bytes());
    format!("s_{}", &hash.to_hex()[..16])
}

/// The records of the team in the daemon's database.
pub struct Rows<'a>(pub &'a dyn GraphStore);

fn record<T: Serialize>(kind: &str, id: &str, owner: &str, seq: i64, now: i64, data: &T) -> Result<AppRecord> {
    Ok(AppRecord {
        kind: kind.to_string(),
        id: id.to_string(),
        owner: owner.to_string(),
        seq,
        updated_at: now,
        data: serde_json::to_string(data).context("a team record could not be written")?,
    })
}

fn read<T: DeserializeOwned>(record: &AppRecord) -> Option<T> {
    serde_json::from_str(&record.data).ok()
}

pub fn workspace_record(workspace: &WorkspaceRec, now: i64) -> Result<AppRecord> {
    record(WORKSPACE, &workspace.id, &workspace.project_id, 0, now, workspace)
}

pub fn member_record(workspace: &str, member: &MemberRec, now: i64) -> Result<AppRecord> {
    let id = format!("{workspace}:{}", member.id);
    record(MEMBER, &id, workspace, 0, now, member)
}

/// The record id of the post `n` of `author` in `workspace`.
pub fn post_id(workspace: &str, author: &str, n: u64) -> String {
    format!("{workspace}:{author}:{n}")
}

pub fn post_record(workspace: &str, post: &PostRec, now: i64) -> Result<AppRecord> {
    let id = post_id(workspace, &post.author, post.n);
    record(POST, &id, workspace, post.seq, now, post)
}

pub fn shared_record(workspace: &str, shared: &SharedRec, now: i64) -> Result<AppRecord> {
    let id = format!("{workspace}:{}", shared.id());
    record(SHARED, &id, workspace, shared.shared_at, now, shared)
}

impl Rows<'_> {
    pub fn workspaces(&self) -> Result<Vec<WorkspaceRec>> {
        let records = self.0.list_records(WORKSPACE, "", i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn put(&self, records: &[AppRecord]) -> Result<()> {
        self.0.put_records(records)
    }

    pub fn members(&self, workspace: &str) -> Result<Vec<MemberRec>> {
        let records = self.0.list_records(MEMBER, workspace, i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn delete_member(&self, workspace: &str, member: &str) -> Result<()> {
        self.0.delete_record(MEMBER, &format!("{workspace}:{member}"))
    }

    /// The posts of `workspace` with a `seq` above `after`, in that order.
    pub fn posts(&self, workspace: &str, after: i64) -> Result<Vec<PostRec>> {
        let records = self.0.list_records(POST, workspace, after)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn post(&self, workspace: &str, author: &str, n: u64) -> Result<Option<PostRec>> {
        let found = self.0.get_record(POST, &post_id(workspace, author, n))?;
        Ok(found.as_ref().and_then(read))
    }

    pub fn delete_post(&self, id: &str) -> Result<()> {
        self.0.delete_record(POST, id)
    }

    pub fn drafts(&self, workspace: &str) -> Result<Vec<DraftRec>> {
        let records = self.0.list_records(DRAFT, workspace, i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn put_draft(&self, workspace: &str, draft: &DraftRec, now: i64) -> Result<()> {
        self.put(&[record(DRAFT, &draft.id, workspace, draft.at, now, draft)?])
    }

    pub fn delete_draft(&self, id: &str) -> Result<()> {
        self.0.delete_record(DRAFT, id)
    }

    pub fn shared(&self, workspace: &str) -> Result<Vec<SharedRec>> {
        let records = self.0.list_records(SHARED, workspace, i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn delete_shared(&self, workspace: &str, id: &str) -> Result<()> {
        self.0.delete_record(SHARED, &format!("{workspace}:{id}"))
    }

    /// Remove everything of `workspace`.
    pub fn forget(&self, workspace: &str) -> Result<()> {
        for kind in [MEMBER, POST, DRAFT, SHARED] {
            self.0.delete_records(kind, workspace)?;
        }
        self.0.delete_record(WORKSPACE, workspace)
    }
}
