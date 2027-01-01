//! What is kept in the daemon's database, so that a restart forgets nothing: what the user
//! chose, the posts that wait with the conversations, and the turns.
//!
//! The owner of each record is the workspace with the time this computer joined it: what
//! was chosen for a workspace is over when the user leaves it, also when the same workspace
//! is joined again.

use crate::host::{Level, PostRefs, Space};
use crate::words::Code;
use anyhow::Result;
use argus_core::AppRecord;
use argus_providers::Use;
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const RIGHTS: &str = "agent_rights";
const TALK: &str = "agent_talk";
const TURN: &str = "agent_turn";
/// The program that was chosen last on this computer: one record, of no workspace.
const LAST: &str = "agent_use";
const LAST_ID: &str = "last";

/// So many turns are kept at least, and all of the last day: its limit is counted by them.
const TURNS_KEPT: usize = 50;
pub(crate) const DAY: i64 = 86_400;
pub(crate) const HOUR: i64 = 3_600;

/// What the user chose for a workspace. No message of a teammate can change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rights {
    /// The user made a choice at least once.
    pub chosen: bool,
    pub level: Level,
    /// `None`: as in the settings.
    #[serde(rename = "use")]
    pub pick: Option<Use>,
    /// Pull requests of the agent are opened as drafts.
    pub draft: bool,
    pub per_hour: u32,
    pub per_day: u32,
    /// No post up to this one starts the agent: it was the newest when the agent was
    /// switched on.
    pub since: i64,
    /// When that was. A post that was written before and comes later starts nothing either.
    pub on_at: i64,
}

impl Default for Rights {
    fn default() -> Rights {
        Rights {
            chosen: false,
            level: Level::Off,
            pick: None,
            draft: true,
            per_hour: 10,
            per_day: 40,
            since: 0,
            on_at: 0,
        }
    }
}

/// The posts that wait for the agent, and its conversations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Talk {
    /// The newest post that was looked at.
    pub read: i64,
    pub waiting: Vec<Waiting>,
    /// What this agent asked others, and who has not answered yet.
    pub asked: Vec<Asked>,
    /// The conversation of each branch by the branch's id, and the one without a branch
    /// by an empty name.
    pub threads: BTreeMap<String, Thread>,
    /// A post would have started the agent, but the agents answered each other ten times.
    pub rounds: bool,
    /// Turns that settled a conflict, by branch and repository.
    pub settled: BTreeMap<String, Settled>,
}

/// A post that waits for the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Waiting {
    pub post: String,
    pub at: i64,
    /// When it was first seen here.
    pub seen: i64,
    pub author: String,
    pub name: String,
    pub by_agent: bool,
    pub text: String,
    /// Whose agents it names, in that order.
    pub agents: Vec<String>,
    pub all: bool,
    pub branch: Option<String>,
    /// The user wants it answered, however old it is.
    pub go: bool,
    /// The agent said that it goes to work for this post.
    pub work: Option<Follow>,
    /// It was tried, and this was in the way; it is not tried again before `later`.
    pub code: Option<Code>,
    pub why: Option<String>,
    pub later: i64,
}

/// The work that an answer announced with `Work on:`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Follow {
    /// The turn of that answer.
    pub turn: String,
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Asked {
    pub post: String,
    pub members: Vec<String>,
    /// Where the agent worked when it asked.
    pub branch: Option<String>,
}

/// A conversation of the program.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Thread {
    pub id: String,
    /// `codex` or `claude`: a conversation of one is not known to the other.
    pub program: String,
    pub turns: u32,
    /// It was told how to answer, and how to work.
    pub talked: bool,
    pub worked: bool,
    pub ended: i64,
    /// The newest post it was told.
    pub seq: i64,
    /// The member at whose computer it read the code; empty for this one.
    pub there: String,
    /// Tokens that all requests of its last turn read.
    pub read: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settled {
    pub times: u32,
    pub at: i64,
    /// It was handed to the user.
    pub left: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    #[default]
    Talk,
    Work,
    Settle,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Talk => "talk",
            Kind::Work => "work",
            Kind::Settle => "settle",
        }
    }

    /// It may change files.
    pub fn writes(self) -> bool {
        self != Kind::Talk
    }

    pub fn seconds(self) -> u64 {
        match self {
            Kind::Talk => 15 * 60,
            Kind::Work | Kind::Settle => 60 * 60,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    #[default]
    Working,
    Answered,
    /// It changed files, and they are sent.
    Worked,
    /// It had nothing to add.
    Nothing,
    Failed,
    Stopped,
    /// The daemon ended in the middle of it.
    Cut,
}

impl State {
    pub fn id(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Answered => "answered",
            State::Worked => "worked",
            State::Nothing => "nothing",
            State::Failed => "failed",
            State::Stopped => "stopped",
            State::Cut => "cut",
        }
    }
}

/// One run of the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Turn {
    pub id: String,
    pub kind: Kind,
    pub at: i64,
    pub ended: Option<i64>,
    pub posts: Vec<String>,
    pub asked_by: Vec<Asker>,
    pub branch: Option<String>,
    pub repos: Vec<String>,
    /// The member at whose computer it works; `None`: on this one.
    pub there: Option<Core>,
    /// Those of them in which its changes were committed.
    pub changed: Vec<String>,
    pub state: State,
    /// It is one of the runs of the hour and the day. The work that follows an answer is
    /// counted with it.
    pub counts: bool,
    pub tokens: u64,
    pub files: usize,
    /// The post of its answer.
    pub post: Option<String>,
    /// For the user.
    pub why: Option<String>,
    /// The turn whose answer announced this work.
    pub follows: Option<String>,
    /// `codex` or `claude`.
    pub program: String,
    /// Its answer, until it is in the chat.
    pub pending: Option<Pending>,
}

impl Default for Turn {
    fn default() -> Turn {
        Turn {
            id: String::new(),
            kind: Kind::Talk,
            at: 0,
            ended: None,
            posts: Vec::new(),
            asked_by: Vec::new(),
            branch: None,
            repos: Vec::new(),
            there: None,
            changed: Vec::new(),
            state: State::Working,
            counts: true,
            tokens: 0,
            files: 0,
            post: None,
            why: None,
            follows: None,
            program: String::new(),
            pending: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Asker {
    pub member: String,
    pub name: String,
    pub agent: bool,
}

/// The member at whose computer a turn works.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Core {
    pub member: String,
    pub name: String,
}

/// An answer that is not in the chat yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Pending {
    pub text: String,
    pub refs: PostRefs,
    /// The newest post before it: when it is in the chat, it is behind this one.
    pub read: i64,
    pub tries: u32,
    pub later: i64,
}

/// The name of a workspace's records.
pub(crate) fn owner(space: &Space) -> String {
    format!("{}@{}", space.id, space.created_at)
}

/// All records of one workspace.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Kept {
    pub rights: Rights,
    pub talk: Talk,
    /// The oldest first.
    pub turns: Vec<Turn>,
}

fn record<T: Serialize>(kind: &str, id: &str, owner: &str, seq: i64, now: i64, data: &T) -> Result<AppRecord> {
    Ok(AppRecord {
        kind: kind.to_string(),
        id: id.to_string(),
        owner: owner.to_string(),
        seq,
        updated_at: now,
        data: serde_json::to_string(data)?,
    })
}

pub(crate) fn of_rights(owner: &str, rights: &Rights, now: i64) -> Result<AppRecord> {
    record(RIGHTS, owner, owner, 1, now, rights)
}

pub(crate) fn of_talk(owner: &str, talk: &Talk, now: i64) -> Result<AppRecord> {
    record(TALK, owner, owner, 1, now, talk)
}

pub(crate) fn of_turn(owner: &str, turn: &Turn, now: i64) -> Result<AppRecord> {
    record(TURN, &turn.id, owner, turn.at.max(0), now, turn)
}

/// Read what is kept of a workspace, and forget what is left of its earlier times. A record
/// that cannot be read is as if it was not there: then the agent is off.
pub(crate) fn load(store: &dyn GraphStore, space: &Space) -> Result<Kept> {
    let owner = owner(space);
    forget_others(store, &space.id, &owner)?;
    let read = |kind: &str| store.get_record(kind, &owner);
    let rights = read(RIGHTS)?.and_then(|r| serde_json::from_str(&r.data).ok());
    let talk = read(TALK)?.and_then(|r| serde_json::from_str(&r.data).ok());
    let turns = store.list_records(TURN, &owner, -1)?;
    let mut kept = Kept {
        rights: rights.unwrap_or_default(),
        talk: talk.unwrap_or_default(),
        turns: turns
            .iter()
            .filter_map(|r| serde_json::from_str(&r.data).ok())
            .collect(),
    };
    // They come by the second they began in. Of two from one second, that which ended first is
    // the older one.
    kept.turns.sort_by_key(|turn| (turn.at, turn.ended.unwrap_or(i64::MAX)));
    // A choice without the place in the chat from which on it counts would answer everything
    // that was ever written.
    kept.talk.read = kept.talk.read.max(kept.rights.since);
    Ok(kept)
}

/// The program the user chose last, in whichever workspace, as [`Rights::pick`] has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Last {
    #[serde(rename = "use")]
    pick: Option<Use>,
}

pub(crate) fn of_last(pick: &Option<Use>, now: i64) -> Result<AppRecord> {
    let last = Last { pick: pick.clone() };
    record(LAST, LAST_ID, LAST_ID, 1, now, &last)
}

/// Read which program was chosen last. The first time it is what the newest choice of a
/// workspace says, and it is written down: that choice goes when the workspace is left.
pub(crate) fn last(store: &dyn GraphStore, now: i64) -> Result<Option<Use>> {
    if let Some(record) = store.get_record(LAST, LAST_ID)? {
        let last: Last = serde_json::from_str(&record.data).unwrap_or_default();
        return Ok(last.pick);
    }
    let mut chosen = store.list_records(RIGHTS, "", -1)?;
    chosen.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    let pick = |record: &AppRecord| serde_json::from_str::<Rights>(&record.data).ok()?.pick;
    let pick = chosen.iter().find_map(pick);
    if pick.is_some() {
        store.put_records(&[of_last(&pick, now)?])?;
    }
    Ok(pick)
}

/// Delete all records of a workspace, whenever it was joined.
pub(crate) fn forget_all(store: &dyn GraphStore, workspace: &str) -> Result<()> {
    forget_others(store, workspace, "")
}

fn forget_others(store: &dyn GraphStore, workspace: &str, owner: &str) -> Result<()> {
    let of_workspace = |other: &str| other.rsplit_once('@').is_some_and(|(id, _)| id == workspace);
    let mut others: Vec<String> = Vec::new();
    for kind in [RIGHTS, TALK] {
        for record in store.list_records(kind, "", -1)? {
            if of_workspace(&record.owner) && record.owner != owner && !others.contains(&record.owner) {
                others.push(record.owner);
            }
        }
    }
    others.iter().try_for_each(|other| forget(store, other))
}

/// Delete all records of a workspace. Those that name it go last: what is left of an
/// interrupted deletion is found by them.
fn forget(store: &dyn GraphStore, owner: &str) -> Result<()> {
    [TURN, TALK, RIGHTS]
        .iter()
        .try_for_each(|kind| store.delete_records(kind, owner))
}

pub(crate) fn delete_turn(store: &dyn GraphStore, turn: &str) -> Result<()> {
    store.delete_record(TURN, turn)
}

/// Take the turns out of `turns` that are neither of the last day nor of the last fifty.
/// Gives their ids.
pub(crate) fn outdated(turns: &mut Vec<Turn>, now: i64) -> Vec<String> {
    let over = turns.len().saturating_sub(TURNS_KEPT);
    let old = turns
        .iter()
        .take(over)
        .take_while(|turn| turn.at < now - DAY && turn.state != State::Working)
        .count();
    turns.drain(..old).map(|turn| turn.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_store::Store;
    use serde_json::json;

    fn space(created_at: i64) -> Space {
        Space {
            id: "w_1".into(),
            created_at,
            ..Space::default()
        }
    }

    #[test]
    fn a_post_that_waited_for_another_agent_is_read() {
        // What 0.9.0 kept while the agents of one post waited for each other.
        let old = json!({
            "read": 9,
            "waiting": [{
                "post": "p_1", "at": 5, "seen": 6, "author": "m_dorj", "name": "Dorj",
                "text": "@saraa-agent @bat-agent who knows it?", "agents": ["m_saraa", "m_bat"],
                "answered": {"m_saraa": 7}, "code": "order",
                "why": "It starts after Saraa's agent, which was named first.",
            }],
        });
        let talk: Talk = serde_json::from_value(old).unwrap();
        assert_eq!((talk.read, talk.waiting[0].code), (9, Some(Code::Order)));
        assert_eq!(talk.waiting[0].agents, ["m_saraa", "m_bat"]);
        // And it reads what is kept now: every field of its own has a value when it is missing.
        let new = serde_json::to_value(&talk).unwrap();
        assert!(new["waiting"][0].get("answered").is_none());
    }

    #[test]
    fn what_was_chosen_is_over_with_the_workspace_it_was_chosen_for() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        let rights = Rights {
            chosen: true,
            level: Level::Pulls,
            since: 7,
            ..Rights::default()
        };
        let turn = Turn {
            id: "t_1".into(),
            at: 5,
            ..Turn::default()
        };
        // It began in the same second as the other one and had ended before that did.
        let before = Turn {
            id: "t_2".into(),
            ended: Some(5),
            ..turn.clone()
        };
        let (first, other) = (owner(&space(100)), "w_10@100");
        let records = [
            of_turn(&first, &before, 1).unwrap(),
            of_rights(&first, &rights, 1).unwrap(),
            of_talk(&first, &Talk::default(), 1).unwrap(),
            of_turn(&first, &turn, 1).unwrap(),
            of_rights(other, &rights, 1).unwrap(),
        ];
        store.put_records(&records).unwrap();
        let kept = load(&store, &space(100)).unwrap();
        assert_eq!((kept.rights.clone(), kept.turns), (rights, vec![before, turn]));
        // The place in the chat holds also when the talk itself was not stored.
        assert_eq!(kept.talk.read, 7);
        // Joined again: nothing of the first time counts, and nothing of it stays.
        assert_eq!(load(&store, &space(200)).unwrap(), Kept::default());
        assert_eq!(load(&store, &space(100)).unwrap(), Kept::default());
        // Another workspace with a name that begins alike keeps its own.
        assert!(store.get_record(RIGHTS, other).unwrap().is_some());
    }

    #[test]
    fn a_choice_that_cannot_be_read_is_no_choice() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        let owner = owner(&space(1));
        let mut record = of_rights(&owner, &Rights::default(), 1).unwrap();
        for data in ["{", r#"{"level": "everything"}"#, "[]"] {
            record.data = data.into();
            store.put_records(std::slice::from_ref(&record)).unwrap();
            assert_eq!(load(&store, &space(1)).unwrap().rights, Rights::default(), "{data}");
        }
        // What a newer Argus wrote is read as far as it is known.
        record.data = json!({"chosen": true, "level": "answers", "new": 1}).to_string();
        store.put_records(&[record]).unwrap();
        let rights = load(&store, &space(1)).unwrap().rights;
        assert_eq!(
            (rights.level, rights.draft, rights.per_hour, rights.per_day),
            (Level::Answers, true, 10, 40)
        );
    }

    #[test]
    fn the_turns_of_a_day_are_kept_and_the_last_fifty() {
        let turn = |n: i64, at: i64| Turn {
            id: format!("t_{n}"),
            at,
            state: State::Answered,
            ..Turn::default()
        };
        let now = 10 * DAY;
        let mut turns: Vec<Turn> = (0..60).map(|n| turn(n, n)).collect();
        assert_eq!(outdated(&mut turns, now).len(), 10);
        assert_eq!((turns.len(), turns[0].id.as_str()), (TURNS_KEPT, "t_10"));
        // Those of today are all there, or the limit of the day could be passed.
        let mut turns: Vec<Turn> = (0..80).map(|n| turn(n, now - 100 + n)).collect();
        assert!(outdated(&mut turns, now).is_empty());
        assert_eq!(turns.len(), 80);
    }
}
