//! Episodic memory (desktop/DESIGN.md section 11): what was done in a project,
//! one record per finished run or review, whichever model did it. The ones
//! that have something in common with new work come back in its brief.

use crate::{date, snippet};
use anyhow::Result;
use argus_core::{stable_id, AppRecord};
use argus_retrieve::budget::{count, Budget};
use argus_store::{tokens, GraphStore};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

const KIND: &str = "episode";
/// Of one project; the oldest go first.
const KEPT: usize = 500;
/// What is kept of a question and of an answer, in characters.
const ASKED: usize = 1_000;
const ANSWER: usize = 2_000;
const FILES: usize = 100;
/// The same in a line of a brief.
const LINE_ASKED: usize = 120;
const LINE_ANSWER: usize = 240;
const LINE_FILES: usize = 5;

/// One finished run or review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Episode {
    pub project_id: String,
    /// The id of the issue or the review it was done for.
    pub of: String,
    pub title: String,
    /// `discuss`, `plan`, `work` or `review`.
    pub work: String,
    /// As the user reads it: `GPT-6-Luna · high`.
    pub model: String,
    pub asked: String,
    /// The answer; only its end is kept, where the result is.
    pub answer: String,
    /// Changed, or under review. Relative to the project.
    pub files: Vec<String>,
    /// The ids of the issue's contexts.
    pub contexts: Vec<String>,
    /// Input and output together.
    pub tokens: u64,
    pub ms: u64,
    pub ok: bool,
    /// When it ended, in unix seconds.
    pub at: i64,
}

/// Keep `episode`, and forget the project's oldest beyond [`KEPT`].
pub fn remember_episode(store: &dyn GraphStore, episode: &Episode) -> Result<()> {
    let mut episode = episode.clone();
    episode.asked = snippet(&episode.asked, "", ASKED);
    episode.answer = end_of(&episode.answer, ANSWER);
    episode.files.truncate(FILES);
    let id = [&episode.project_id, &episode.of, &episode.work, &episode.at.to_string()];
    store.put_records(&[AppRecord {
        kind: KIND.to_string(),
        id: stable_id(&id.map(String::as_str)),
        owner: episode.project_id.clone(),
        seq: episode.at,
        updated_at: episode.at,
        data: serde_json::to_string(&episode)?,
    }])?;
    let all = store.list_records(KIND, &episode.project_id, i64::MIN)?;
    for old in &all[..all.len().saturating_sub(KEPT)] {
        store.delete_record(KIND, &old.id)?;
    }
    Ok(())
}

/// Forget what was done for `of`, an issue or a review the user deleted: no
/// later brief may show what it was about.
pub fn forget_episodes(store: &dyn GraphStore, project_id: &str, of: &str) -> Result<()> {
    for record in store.list_records(KIND, project_id, i64::MIN)? {
        let episode: Option<Episode> = serde_json::from_str(&record.data).ok();
        if episode.is_some_and(|episode| episode.of == of) {
            store.delete_record(KIND, &record.id)?;
        }
    }
    Ok(())
}

/// Give what was done for the issues or reviews `of` to the project `to`, where they are now.
pub fn move_episodes(store: &dyn GraphStore, from: &str, to: &str, of: &HashSet<&str>) -> Result<()> {
    for record in store.list_records(KIND, from, i64::MIN)? {
        let Ok(mut episode) = serde_json::from_str::<Episode>(&record.data) else {
            continue;
        };
        if of.contains(episode.of.as_str()) {
            episode.project_id = to.to_string();
            remember_episode(store, &episode)?;
            store.delete_record(KIND, &record.id)?;
        }
    }
    Ok(())
}

/// The episodes of a project that have something in common with new work, best
/// first, the newest first among equals: 3 for a shared file, 2 for a shared
/// context, 1 for a shared word that few episodes have. Those of `skip`, the
/// issue or review the work is for, are in its conversation already. Nothing
/// comes back when the store cannot be read: work goes on without a memory.
pub fn related_episodes(
    store: &dyn GraphStore,
    project_id: &str,
    text: &str,
    files: &[String],
    contexts: &[String],
    skip: &str,
    limit: usize,
) -> Vec<Episode> {
    let records = store.list_records(KIND, project_id, i64::MIN).unwrap_or_default();
    let episodes: Vec<(Episode, Vec<String>)> = records
        .iter()
        .filter_map(|r| serde_json::from_str::<Episode>(&r.data).ok())
        .map(|e| {
            let words = tokens(&format!("{} {}", e.title, e.asked));
            (e, words)
        })
        .collect();
    let mut spread: HashMap<&str, usize> = HashMap::new();
    for word in episodes.iter().flat_map(|(_, words)| words) {
        *spread.entry(word).or_default() += 1;
    }
    let few = (episodes.len() / 5).max(3);
    let wanted: HashSet<String> = tokens(text).into_iter().collect();
    let shared = |of: &[String], with: &[String]| of.iter().filter(|x| with.contains(x)).count();
    let mut found: Vec<(usize, &Episode)> = episodes
        .iter()
        .filter(|(e, _)| e.of != skip)
        .map(|(e, words)| {
            let rare = words
                .iter()
                .filter(|w| wanted.contains(*w) && spread[w.as_str()] <= few);
            let score = 3 * shared(&e.files, files) + 2 * shared(&e.contexts, contexts) + rare.count();
            (score, e)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    found.sort_by_key(|(score, e)| Reverse((*score, e.at)));
    found.into_iter().take(limit).map(|(_, e)| e.clone()).collect()
}

/// The episodes as lines of a brief, those that fit into the budget.
pub fn episode_lines(episodes: &[Episode], budget_tokens: usize) -> String {
    let mut budget = Budget::new(budget_tokens);
    episodes
        .iter()
        .map(line)
        .filter(|line| budget.take(count(line)))
        .collect()
}

/// `- 2026-12-17, work on "Fix the login" by GPT-6-Luna · high. Files: a.rs. Asked: … Answer: …`
fn line(e: &Episode) -> String {
    let mut line = format!(
        "- {}, {} on \"{}\" by {}",
        date(e.at),
        e.work,
        one_line(&e.title),
        e.model
    );
    if !e.ok {
        line += ", not finished";
    }
    if !e.files.is_empty() {
        let more = e.files.len().saturating_sub(LINE_FILES);
        line += &format!(". Files: {}", e.files[..e.files.len() - more].join(", "));
        if more > 0 {
            line += &format!(" and {more} more");
        }
    }
    for (name, text) in [
        ("Asked", snippet(&one_line(&e.asked), "", LINE_ASKED)),
        ("Answer", end_of(&one_line(&e.answer), LINE_ANSWER)),
    ] {
        if !text.is_empty() {
            line += &format!(". {name}: {text}");
        }
    }
    line + "\n"
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The last `max` characters of `text`.
fn end_of(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.chars().count().saturating_sub(max) {
        0 => text.to_string(),
        cut => format!("... {}", text.chars().skip(cut).collect::<String>().trim_start()),
    }
}
