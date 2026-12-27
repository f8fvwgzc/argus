//! What changed recently: git commits, merged pull requests included, as
//! facts in the long-term memory. A fact is linked to the files the commit
//! touched, so asking about that code recalls its recent history; the model
//! does not have to run `git log` and read diffs to find out.

use anyhow::Result;
use argus_core::{file_id, memory_kind, AppRecord, MemoryRec};
use argus_store::GraphStore;
use std::collections::HashSet;
use std::path::Path;

/// One commit, as the indexer reads it from git.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Commit {
    pub sha: String,
    /// Unix seconds.
    pub time: i64,
    /// First line of the message.
    pub subject: String,
    /// Paths changed, relative to the repository root.
    pub files: Vec<String>,
    /// True for a merge commit (how a merged pull request usually lands).
    pub merge: bool,
}

/// Files named in one fact at most; the rest are counted.
const MAX_FILES_NAMED: usize = 8;

/// A commit that changes more than this many files under the root is a mass
/// commit (an initial import, a rename of a tree, a formatter run). It says
/// nothing about any one file, so it is stored without links and tagged
/// `mass-commit`; recall also never admits a fact with more links than this.
pub const MASS_FILES: usize = 200;

/// The source of a commit's fact.
pub(crate) const SOURCE: &str = "git";

/// The key a commit's fact is stored under.
pub fn commit_key(sha: &str) -> String {
    format!("commit:{}", &sha[..sha.len().min(12)])
}

/// The id of a commit's fact.
fn fact_id(commit: &Commit) -> String {
    argus_core::stable_id(&["memory", &commit_key(&commit.sha)])
}

fn text_of(c: &Commit) -> String {
    let short = &c.sha[..c.sha.len().min(7)];
    let what = if c.merge { "Merged" } else { "Commit" };
    // A key can stand in a title as it can in code.
    let subject = argus_index::withhold("commit.md", c.subject.trim());
    let mut text = format!("{what} {short} on {}: {subject}", crate::recall::date(c.time));
    if !c.files.is_empty() {
        let named: Vec<&str> = c.files.iter().take(MAX_FILES_NAMED).map(String::as_str).collect();
        text.push_str(&format!(" (changed {}", named.join(", ")));
        if c.files.len() > MAX_FILES_NAMED {
            text.push_str(&format!(" and {} more", c.files.len() - MAX_FILES_NAMED));
        }
        text.push(')');
    }
    text.chars().take(crate::MAX_FACT_CHARS).collect()
}

/// Store the commits that are not in memory yet. `commits` is newest first. Each of them is
/// looked up: the commits of a branch that was merged now can be older than some that are
/// known. The newest is stored last, so what a stopped call left out is stored by the next one.
/// Returns how many were stored.
pub fn ingest_commits(store: &dyn GraphStore, commits: &[Commit], now: i64) -> Result<usize> {
    let ids: Vec<String> = commits.iter().map(fact_id).collect();
    let known: HashSet<String> = store.get_memories(&ids)?.into_iter().map(|fact| fact.id).collect();
    let indexed: HashSet<String> = store.file_hashes()?.into_keys().collect();
    let mut stored = 0;
    for (c, id) in commits.iter().zip(ids).rev() {
        if c.sha.is_empty() || c.subject.trim().is_empty() || known.contains(&id) {
            continue;
        }
        let mut tags = vec!["commit".to_string()];
        if c.merge {
            tags.push("merge".to_string());
        }
        let mass = c.files.len() > MASS_FILES;
        let links: Vec<String> = if mass {
            tags.push("mass-commit".to_string());
            Vec::new()
        } else {
            c.files
                .iter()
                .filter(|f| indexed.contains(*f))
                .map(|f| file_id(f))
                .collect()
        };
        store.put_memory(&MemoryRec {
            id,
            kind: memory_kind::EXPERIENCE.to_string(),
            text: text_of(c),
            key: commit_key(&c.sha),
            tags,
            source: SOURCE.to_string(),
            created_at: now,
            valid_at: c.time,
            invalid_at: 0,
            expired_at: 0,
            proof_count: 1,
            links,
        })?;
        stored += 1;
    }
    Ok(stored)
}

/// Commits read at most each time there is a new one.
pub const HISTORY_DEPTH: usize = 200;

/// The kind of the records that say up to which commit the history of a folder was read. Only for a
/// newest commit that is no fact itself: an empty one, or one that changed nothing in the folder.
const READ_RECORDS: &str = "history";

/// Read the repository's recent history from git and store what is new.
pub fn ingest_repo_history(store: &dyn GraphStore, root: &Path, now: i64) -> Result<usize> {
    let Some(head) = argus_index::git::head_commit(root) else {
        return Ok(0);
    };
    let folder = root.canonicalize()?.to_string_lossy().to_string();
    let is_fact = || store.memories_by_key(&commit_key(&head)).map(|facts| !facts.is_empty());
    let was_read = || {
        let last = store.get_record(READ_RECORDS, &folder).ok().flatten();
        last.is_some_and(|last| last.data == head)
    };
    // Nothing new since the last call: no walk.
    if is_fact()? || was_read() {
        return Ok(0);
    }
    let commits: Vec<Commit> = argus_index::git::recent_commits(root, HISTORY_DEPTH)?
        .into_iter()
        .map(|c| Commit {
            sha: c.sha,
            time: c.time,
            subject: c.subject,
            files: c.files,
            merge: c.merge,
        })
        .collect();
    let stored = ingest_commits(store, &commits, now)?;
    if !is_fact()? {
        let last = AppRecord {
            kind: READ_RECORDS.to_string(),
            id: folder,
            updated_at: now,
            data: head.clone(),
            ..AppRecord::default()
        };
        // Without it the next call only reads the same commits again.
        let _ = store.put_records(&[last]);
    }
    if stored > 0 {
        // Nothing left to recover when the process is stopped after this.
        let _ = store.checkpoint();
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_reads_as_one_short_fact() {
        let c = Commit {
            sha: "381f402ee3c8a1b2".into(),
            time: 1_794_441_600,
            subject: "Reject unknown discount codes  ".into(),
            files: vec!["pricing.py".into(), "tests/test_pricing.py".into()],
            merge: false,
        };
        assert_eq!(
            text_of(&c),
            "Commit 381f402 on 2026-11-12: Reject unknown discount codes (changed pricing.py, tests/test_pricing.py)"
        );
        let many = Commit {
            merge: true,
            files: (0..11).map(|i| format!("f{i}.py")).collect(),
            ..c
        };
        let text = text_of(&many);
        assert!(
            text.starts_with("Merged 381f402 on 2026-11-12:") && text.ends_with("f7.py and 3 more)"),
            "{text}"
        );
        // A key in a title is not remembered.
        let key = ["ghp", "_9hK2mVt9LpW4cZb48XsQ7xR2bN5dF1gT3yU6"].concat();
        let leaked = Commit {
            subject: format!("Rotate the token {key}"),
            ..many
        };
        let text = text_of(&leaked);
        assert!(text.contains("Rotate the token <value not shown>"), "{text}");
        assert_eq!(commit_key("381f402ee3c8a1b2"), "commit:381f402ee3c8");
        assert_eq!(commit_key("abc"), "commit:abc");
    }
}
