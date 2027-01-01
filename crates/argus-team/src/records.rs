//! What a workspace keeps in the daemon's database, as [`AppRecord`]s: `team_workspace`,
//! `team_member`, `team_post`, `team_draft` and `team_shared`, and what came with a workspace
//! of several repositories: `team_repo`, `team_lane`, `team_rules` and `team_guests`. Every field
//! has a default, so a later version can add one.
//!
//! An earlier version of Argus writes a record back without the fields it does not know, and
//! leaves the records of the later kinds alone, also when its user leaves the workspace.
//! So what must not get lost has a kind of its own, and the records of these kinds belong to
//! one life of a workspace ([`WorkspaceRec::life`]): those of a former life are never found
//! by the next one, and they are deleted when the workspaces are read.

use crate::proto::{WireLane, WireRepo, WireRules};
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
pub const REPO: &str = "team_repo";
pub const LANE: &str = "team_lane";
pub const RULES: &str = "team_rules";
/// The copies of guests. These too belong to a life of a workspace, and they are not among
/// [`OF_A_LIFE`]: each names folders, and it goes when those are gone.
pub const GUESTS: &str = "team_guests";
/// The kinds whose records belong to one life of a workspace. The last three are written by
/// the crate that runs this computer's agent; they end with the workspace like the others.
pub const OF_A_LIFE: [&str; 6] = [REPO, LANE, RULES, "agent_rights", "agent_turn", "agent_talk"];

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
    /// The user lets the others look at the open changes of every worktree. An earlier
    /// version of Argus loses this field, and then nobody may.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub show_open: bool,
    /// The user lets the agents of members work on the repositories that are connected here.
    /// Without a word it was not decided, which is no. An earlier version loses this one too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents_here: Option<bool>,
    /// They may run commands here too, such as tests. Only with `agents_here`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub runs_here: bool,
    /// The user's name as it was typed on this computer. The admin's list can have another one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub my_name: String,
}

impl WorkspaceRec {
    /// This membership: who leaves a workspace and joins it again begins another one. The
    /// records of [`OF_A_LIFE`] have it as their owner and in front of their ids.
    pub fn life(&self) -> String {
        format!("{}@{}", self.id, self.created_at)
    }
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
    /// Which messages its program said it knows, the last time it was here: 0 before the
    /// first time, 1 for an earlier Argus.
    #[serde(skip_serializing_if = "nought")]
    pub version: u32,
}

pub(crate) fn nought(n: &u32) -> bool {
    *n == 0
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
    /// The posts this one answers, as [`post_name`] names them on every computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub re: Option<Vec<String>>,
    /// The branch of the workspace it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// What an agent's turn changed, for each repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Vec<WorkRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull: Option<Vec<PullRef>>,
    /// The repository a fact is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The member a fact is about, when that is not its author.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// One word of the fixed list of a fact's kind: what happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// The name of what a fact is about, for a computer that does not know it any more, and
    /// the one it had before. One plain word each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

/// What a turn of an agent changed in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkRef {
    pub repo: String,
    pub head: String,
    pub files: u32,
}

/// A pull request of one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRef {
    pub repo: String,
    pub number: u64,
}

/// The name of the post `n` of `author` that is the same on every computer. `seq` is not: each
/// computer counts for itself.
pub fn post_name(author: &str, n: u64) -> String {
    format!("p_{}_{n}", &author[..author.len().min(12)])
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
    /// `say`, `note`, `started`, `done`, `shared`, `joined`, `left`, `repo`, `branch`, `pull`,
    /// `conflict` or `agent`.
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

/// Where a repository's remote was when it was connected here: a pull request goes there and
/// nowhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteRec {
    pub name: String,
    /// Without a user name or password.
    pub url: String,
}

/// A repository of a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoRec {
    /// What every member knows of it.
    #[serde(flatten)]
    pub told: WireRepo,
    /// The project here that stands for it. Never sent. Always empty for the first repository
    /// of a workspace: that one's is [`WorkspaceRec::project_id`] alone.
    pub project_id: Option<String>,
    /// Never sent.
    pub remote: Option<RemoteRec>,
    /// `remote` is what was found when the project was connected, or soon after. It is not
    /// looked for again: what somebody writes into the settings of git later changes nothing.
    pub remote_noted: bool,
}

/// A branch of a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaneRec {
    /// What every member knows of it.
    #[serde(flatten)]
    pub told: WireLane,
    /// What only this computer knows of it: its copies. Never sent.
    pub here: crate::lanes::LaneHere,
}

/// The copies in which the agents of other members work here on the branch `lid`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestsRec {
    pub lid: String,
    /// By repository and by the short name of the member ([`crate::rule::Guest`]).
    pub repos: BTreeMap<String, BTreeMap<String, crate::lanes::CopyRec>>,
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

/// The author and the number in what [`post_id`] made.
pub(crate) fn author_and_number(id: &str) -> Option<(&str, u64)> {
    let mut parts = id.rsplitn(3, ':');
    let n = parts.next()?.parse().ok()?;
    Some((parts.next()?, n))
}

pub fn post_record(workspace: &str, post: &PostRec, now: i64) -> Result<AppRecord> {
    let id = post_id(workspace, &post.author, post.n);
    record(POST, &id, workspace, post.seq, now, post)
}

pub fn shared_record(workspace: &str, shared: &SharedRec, now: i64) -> Result<AppRecord> {
    let id = format!("{workspace}:{}", shared.id());
    record(SHARED, &id, workspace, shared.shared_at, now, shared)
}

/// The record `name` of a kind of [`OF_A_LIFE`], for the workspace's life `life`.
fn of_life<T: Serialize>(kind: &str, life: &str, name: &str, now: i64, data: &T) -> Result<AppRecord> {
    record(kind, &format!("{life}:{name}"), life, 0, now, data)
}

pub fn repo_record(life: &str, repo: &RepoRec, now: i64) -> Result<AppRecord> {
    of_life(REPO, life, &repo.told.rid, now, repo)
}

pub fn lane_record(life: &str, lane: &LaneRec, now: i64) -> Result<AppRecord> {
    of_life(LANE, life, &lane.told.lid, now, lane)
}

/// The copies of guests in `lane`. One without any is written too: it replaces what was there.
pub fn guests_record(life: &str, lane: &LaneRec, now: i64) -> Result<AppRecord> {
    let repos = lane.here.repos.iter().filter(|(_, here)| !here.guests.is_empty());
    let rec = GuestsRec {
        lid: lane.told.lid.clone(),
        repos: repos.map(|(rid, here)| (rid.clone(), here.guests.clone())).collect(),
    };
    of_life(GUESTS, life, &rec.lid, now, &rec)
}

pub fn rules_record(life: &str, rules: &WireRules, now: i64) -> Result<AppRecord> {
    of_life(RULES, life, "rules", now, rules)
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

    pub fn repos(&self, life: &str) -> Result<Vec<RepoRec>> {
        let records = self.0.list_records(REPO, life, i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    pub fn lanes(&self, life: &str) -> Result<Vec<LaneRec>> {
        let records = self.0.list_records(LANE, life, i64::MIN)?;
        Ok(records.iter().filter_map(read).collect())
    }

    /// The copies of guests of every life of a workspace, each with that life.
    pub fn guests(&self) -> Result<Vec<(String, GuestsRec)>> {
        let records = self.0.list_records(GUESTS, "", i64::MIN)?;
        Ok(records
            .iter()
            .filter_map(|one| Some((one.owner.clone(), read(one)?)))
            .collect())
    }

    pub fn put_guests(&self, life: &str, rec: &GuestsRec, now: i64) -> Result<()> {
        self.put(&[of_life(GUESTS, life, &rec.lid, now, rec)?])
    }

    pub fn delete_guests(&self, life: &str, lid: &str) -> Result<()> {
        self.0.delete_record(GUESTS, &format!("{life}:{lid}"))
    }

    pub fn delete_lane(&self, life: &str, lid: &str) -> Result<()> {
        self.0.delete_record(LANE, &format!("{life}:{lid}"))
    }

    pub fn rules(&self, life: &str) -> Result<Option<WireRules>> {
        let records = self.0.list_records(RULES, life, i64::MIN)?;
        Ok(records.iter().find_map(read))
    }

    /// Remove the records of [`OF_A_LIFE`] that belong to no workspace that is there: theirs
    /// was left while an earlier version of Argus ran, which does not know them.
    pub fn sweep(&self) -> Result<()> {
        let workspaces = self.0.list_records(WORKSPACE, "", i64::MIN)?;
        // Of a workspace whose record cannot be read nobody knows which life it is in:
        // everything of it stays.
        let lives: Vec<(String, bool)> = workspaces
            .iter()
            .map(|record| match read::<WorkspaceRec>(record) {
                Some(rec) => (rec.life(), false),
                None => (format!("{}@", record.id), true),
            })
            .collect();
        // `<life>` alone or with more behind it, and not the beginning of a longer time.
        let of = |text: &str, (life, any): &(String, bool)| {
            let rest = text.strip_prefix(life.as_str());
            rest.is_some_and(|rest| *any || !rest.starts_with(|c: char| c.is_ascii_digit()))
        };
        for kind in OF_A_LIFE {
            for record in self.0.list_records(kind, "", i64::MIN)? {
                if !lives.iter().any(|life| of(&record.owner, life) || of(&record.id, life)) {
                    self.0.delete_record(kind, &record.id)?;
                }
            }
        }
        Ok(())
    }

    /// Remove everything of `workspace` and of its life `life`.
    pub fn forget(&self, workspace: &str, life: &str) -> Result<()> {
        for kind in [MEMBER, POST, DRAFT, SHARED] {
            self.0.delete_records(kind, workspace)?;
        }
        for kind in OF_A_LIFE {
            self.0.delete_records(kind, life)?;
        }
        self.0.delete_record(WORKSPACE, workspace)
    }
}
