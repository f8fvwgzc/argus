//! Issues, their conversations and contexts as records of the daemon's database.

use crate::model::{default_columns, Column, Context, Issue};
use crate::talk::Item;
use anyhow::{anyhow, Context as _, Result};
use argus_core::AppRecord;
use argus_store::GraphStore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const ISSUE: &str = "issue";
const CONTEXT: &str = "context";
/// One record per project whose `seq` is the last issue number given: the
/// number of a deleted issue must not come back on another one.
const COUNTER: &str = "issue_counter";
/// A row of an issue's conversation; owner: the issue.
const ITEM: &str = "issue_item";
/// The brief an issue's questions to an API start with, under the issue's id.
const BRIEF: &str = "issue_brief";

/// The columns of a project's board, in their order, under the project's id. A project
/// without the record has the six of [`default_columns`].
const COLUMNS: &str = "board_columns";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Columns {
    columns: Vec<Column>,
}

/// The board's records in `store`. A change that reads first is made under the
/// board's write lock; this type takes no lock.
#[derive(Clone, Copy)]
pub(crate) struct Rows<'a>(pub &'a dyn GraphStore);

fn record<T: Serialize>(kind: &str, id: &str, owner: &str, seq: i64, at: i64, data: &T) -> Result<AppRecord> {
    Ok(AppRecord {
        kind: kind.to_string(),
        id: id.to_string(),
        owner: owner.to_string(),
        seq,
        updated_at: at,
        data: serde_json::to_string(data)?,
    })
}

fn issue_record(issue: &Issue) -> Result<AppRecord> {
    let i = issue;
    record(ISSUE, &i.id, &i.project_id, i.number, i.updated_at, i)
}

fn read<T: DeserializeOwned>(r: &AppRecord) -> Result<T> {
    serde_json::from_str(&r.data).with_context(|| format!("the stored {} {} cannot be read", r.kind, r.id))
}

impl Rows<'_> {
    /// The issues of `project`, or ("") of all projects, by number.
    pub(crate) fn issues(&self, project: &str) -> Result<Vec<Issue>> {
        self.0
            .list_records(ISSUE, project, i64::MIN)?
            .iter()
            .map(|r| read(r).map(Issue::with_old_thread))
            .collect()
    }

    pub(crate) fn issue(&self, id: &str) -> Result<Issue> {
        let found = self.0.get_record(ISSUE, id)?;
        read(&found.ok_or_else(|| anyhow!("no such issue: {id}"))?).map(Issue::with_old_thread)
    }

    pub(crate) fn put_issue(&self, issue: &Issue) -> Result<()> {
        self.0.put_records(&[issue_record(issue)?])
    }

    /// Store a new issue under the next number of its project. `others` are
    /// the project's issues.
    pub(crate) fn add_issue(&self, issue: &mut Issue, others: &[Issue]) -> Result<()> {
        let project = issue.project_id.clone();
        let given = self.0.get_record(COUNTER, &project)?.map_or(0, |r| r.seq);
        let used = others.iter().map(|i| i.number).max().unwrap_or(0);
        issue.number = given.max(used) + 1;
        let counter = record(
            COUNTER,
            &project,
            &project,
            issue.number,
            issue.updated_at,
            &serde_json::json!({}),
        )?;
        // One transaction: a number is never taken without its issue, nor given twice.
        self.0.put_records(&[counter, issue_record(issue)?])
    }

    /// Delete an issue and its conversation.
    pub(crate) fn delete_issue(&self, id: &str) -> Result<()> {
        self.0.delete_records(ITEM, id)?;
        self.0.delete_record(BRIEF, id)?;
        self.0.delete_record(ISSUE, id)
    }

    /// The columns of the board of `project`. A record another version wrote and this
    /// one cannot read counts as none: the board must still show.
    pub(crate) fn columns(&self, project: &str) -> Result<Vec<Column>> {
        let stored = self.0.get_record(COLUMNS, project)?;
        let own = stored.and_then(|r| read::<Columns>(&r).ok()).map(|c| c.columns);
        Ok(own
            .filter(|columns| !columns.is_empty())
            .unwrap_or_else(default_columns))
    }

    /// Store the columns of `project` together with the issues `moved` by it.
    pub(crate) fn put_columns(&self, project: &str, columns: &[Column], moved: &[Issue], now: i64) -> Result<()> {
        let columns = Columns {
            columns: columns.to_vec(),
        };
        let mut records = vec![record(COLUMNS, project, project, 0, now, &columns)?];
        for issue in moved {
            records.push(issue_record(issue)?);
        }
        // One transaction: no issue stands in a column that is gone.
        self.0.put_records(&records)
    }

    /// The conversation of an issue, in its order. A row another version wrote
    /// and this one cannot read is left out.
    pub(crate) fn items(&self, issue: &str) -> Result<Vec<Item>> {
        let records = self.0.list_records(ITEM, issue, i64::MIN)?;
        Ok(records.iter().filter_map(|r| read(r).ok()).collect())
    }

    pub(crate) fn put_item(&self, issue: &str, item: &Item, now: i64) -> Result<()> {
        let id = format!("{issue}:{}", item.seq);
        self.0.put_records(&[record(ITEM, &id, issue, item.seq, now, item)?])
    }

    pub(crate) fn brief(&self, issue: &str) -> Result<Option<String>> {
        self.0.get_record(BRIEF, issue)?.as_ref().map(read).transpose()
    }

    pub(crate) fn put_brief(&self, issue: &str, brief: &str, now: i64) -> Result<()> {
        self.0.put_records(&[record(BRIEF, issue, issue, 0, now, &brief)?])
    }

    /// The contexts of `project`, or ("") of all projects, oldest first.
    pub(crate) fn contexts(&self, project: &str) -> Result<Vec<Context>> {
        self.0
            .list_records(CONTEXT, project, i64::MIN)?
            .iter()
            .map(read)
            .collect()
    }

    pub(crate) fn context(&self, id: &str) -> Result<Context> {
        let found = self.0.get_record(CONTEXT, id)?;
        read(&found.ok_or_else(|| anyhow!("no such context: {id}"))?)
    }

    pub(crate) fn add_context(&self, context: &Context) -> Result<()> {
        let last = self.0.list_records(CONTEXT, &context.project_id, i64::MIN)?;
        self.put_context(context, last.last().map_or(1, |r| r.seq + 1))
    }

    /// Store a changed context at its place in the order.
    pub(crate) fn replace_context(&self, context: &Context) -> Result<()> {
        let seq = self.0.get_record(CONTEXT, &context.id)?.map_or(1, |r| r.seq);
        self.put_context(context, seq)
    }

    fn put_context(&self, c: &Context, seq: i64) -> Result<()> {
        self.0
            .put_records(&[record(CONTEXT, &c.id, &c.project_id, seq, c.updated_at, c)?])
    }

    /// Delete a context and its links.
    pub(crate) fn delete_context(&self, context: &Context, now: i64) -> Result<()> {
        let mut changed = Vec::new();
        for mut issue in self.issues(&context.project_id)? {
            if issue.contexts.contains(&context.id) {
                issue.contexts.retain(|id| *id != context.id);
                issue.updated_at = now;
                changed.push(issue_record(&issue)?);
            }
        }
        if !changed.is_empty() {
            self.0.put_records(&changed)?;
        }
        self.0.delete_record(CONTEXT, &context.id)
    }
}

/// A new id: the time, this process and a count make it unique.
pub(crate) fn new_id(kind: &str) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    argus_core::stable_id(&[
        kind,
        &nanos.to_string(),
        &std::process::id().to_string(),
        &count.to_string(),
    ])
}
