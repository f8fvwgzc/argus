//! What a review is: the types of the API (desktop/DESIGN.md section 9), and
//! what the agent keeps beside them.

use crate::claims::{Claims, Tally};
use crate::ProjectInfo;
use argus_providers::{ProviderId, Tokens, Use};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// What is reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Target {
    Pr { number: u64 },
    Branches { base: String, head: String },
    Commits { base: String, head: String },
    Worktree { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RunState {
    Running,
    Idle,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Approve,
    RequestChanges,
    Revert,
    NeedsInfo,
}

impl Verdict {
    /// In words, for the text of a posted review and for past reviews.
    pub(crate) fn words(self) -> &'static str {
        match self {
            Verdict::Approve => "Approve",
            Verdict::RequestChanges => "Changes required",
            Verdict::Revert => "Revert",
            Verdict::NeedsInfo => "More information needed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Skipped {
    pub path: String,
    pub reason: String,
}

/// Where the change stands on its way to the users.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stage {
    /// `pass`, `fail`, `pending` or `none`.
    pub checks: String,
    pub merged: bool,
    /// The environment it runs in.
    pub deployed: Option<String>,
}

impl Default for Stage {
    fn default() -> Stage {
        Stage {
            checks: "none".to_string(),
            merged: false,
            deployed: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FindingKind {
    Bug,
    Regression,
    Security,
    Contract,
    Test,
    Performance,
    Design,
    Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Confidence {
    Verified,
    Likely,
    Guess,
}

/// Which version of the file a line is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    New,
    Old,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FindingState {
    Open,
    Accepted,
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub id: String,
    pub kind: FindingKind,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub file: String,
    pub line: usize,
    pub end_line: usize,
    pub side: Side,
    pub quote: String,
    pub confidence: Confidence,
    pub fix: String,
    pub state: FindingState,
    pub reason: String,
    /// Files, lines and names its texts claim, looked up in the version
    /// (`crate::claims`). `None`: not looked up, as in older records.
    #[serde(default)]
    pub claims: Option<Claims>,
}

/// The name an enum has in the API: `request_changes`, `high`.
pub(crate) fn name_of(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Review {
    pub id: String,
    pub project_id: String,
    pub project: String,
    pub target: Target,
    pub title: String,
    pub state: RunState,
    pub verdict: Option<Verdict>,
    pub summary: String,
    /// The claims of the summary, like [`Finding::claims`].
    #[serde(default)]
    pub claims: Option<Claims>,
    pub base: String,
    pub head: String,
    pub files: usize,
    pub additions: i64,
    pub deletions: i64,
    pub skipped: Vec<Skipped>,
    pub findings: Vec<Finding>,
    pub stage: Stage,
    /// What every review used before there was a choice.
    #[serde(default = "first_provider")]
    pub provider: ProviderId,
    pub model: String,
    /// Not in the records from before the providers: `Session::load` finds it.
    #[serde(default)]
    pub effort: String,
    pub tokens: Tokens,
    pub error: Option<String>,
    pub posted_url: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    pub updated_at: i64,
}

impl Review {
    /// One that has not begun.
    pub(crate) fn new(
        id: String,
        project: &ProjectInfo,
        pick: &Use,
        target: Target,
        title: String,
        now: i64,
    ) -> Review {
        Review {
            id,
            project_id: project.id.clone(),
            project: project.name.clone(),
            target,
            title,
            state: RunState::Idle,
            verdict: None,
            summary: String::new(),
            claims: None,
            base: String::new(),
            head: String::new(),
            files: 0,
            additions: 0,
            deletions: 0,
            skipped: Vec::new(),
            findings: Vec::new(),
            stage: Stage::default(),
            provider: pick.provider,
            model: pick.model.clone(),
            effort: pick.effort.clone(),
            tokens: Tokens::default(),
            error: None,
            posted_url: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// The model, as it can be chosen.
    pub(crate) fn pick(&self) -> Use {
        Use {
            provider: self.provider,
            model: self.model.clone(),
            effort: self.effort.clone(),
        }
    }
}

fn first_provider() -> ProviderId {
    ProviderId::Openai
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ItemKind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Finding,
    Verdict,
    Error,
}

/// One row of the chat, and one step of the trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    /// Counted from 1.
    pub seq: i64,
    /// Unix milliseconds.
    pub at: i64,
    pub kind: ItemKind,
    pub text: String,
    pub tool: Option<String>,
    pub args: Option<String>,
    pub output: Option<String>,
    pub ms: i64,
    pub ok: bool,
    pub running: bool,
    /// What the request that led to this step used; on its first step only.
    #[serde(default)]
    pub tokens: Option<Tokens>,
    /// The claims of an answer in the chat, like [`Finding::claims`].
    #[serde(default)]
    pub claims: Option<Claims>,
}

impl Item {
    pub(crate) fn new(kind: ItemKind, text: impl Into<String>) -> Item {
        Item {
            seq: 0,
            at: crate::text::now_ms(),
            kind,
            text: text.into(),
            tool: None,
            args: None,
            output: None,
            ms: 0,
            ok: true,
            running: false,
            tokens: None,
            claims: None,
        }
    }
}

/// The two versions under review, resolved once at the start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Scope {
    /// The version the diff starts from.
    pub base: String,
    /// The version under review: a commit, or the tree of a worktree's files.
    pub head: String,
    /// The commit of `head`: for the log, the blame, checks and deployments.
    pub head_commit: String,
    /// The commit that brought it to the base branch, when it is merged.
    pub merge_commit: Option<String>,
    /// What the two are called.
    pub base_name: String,
    pub head_name: String,
    /// Uncommitted files in `head`.
    pub uncommitted: usize,
}

/// Which lines of a file's diff the agent was shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Coverage {
    total: usize,
    /// Shown ranges, in order, not overlapping.
    shown: Vec<(usize, usize)>,
}

impl Coverage {
    pub(crate) fn add(&mut self, first: usize, last: usize, total: usize) {
        self.total = total;
        if last >= first {
            self.shown.push((first, last));
        }
        self.shown.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (from, to) in self.shown.drain(..) {
            match merged.last_mut() {
                Some(previous) if from <= previous.1 + 1 => previous.1 = previous.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        self.shown = merged;
    }

    /// The first line not shown yet; `None` when all were.
    pub(crate) fn missing(&self) -> Option<usize> {
        let next = match self.shown.first() {
            Some((1, to)) => to + 1,
            _ => 1,
        };
        (next <= self.total).then_some(next)
    }
}

/// What the agent did so far, as the runtime saw it: the rules of a finding
/// and of the verdict ask this, not the model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ledger {
    /// Changed files by how much of their diff was shown.
    pub diffs: BTreeMap<String, Coverage>,
    /// Added or deleted files that were read as a whole, which shows as much.
    pub whole: BTreeSet<String>,
    /// Files of which some lines were shown, in either version.
    pub opened: BTreeSet<String>,
    /// Looks beyond the diff: the graph, a search, another file.
    pub looks: u32,
    /// The checks were read.
    pub checks: bool,
}

/// What one answered call adds to the [`Ledger`] and to the [`Stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mark {
    Diff {
        path: String,
        first: usize,
        last: usize,
        total: usize,
    },
    Whole(String),
    Opened(String),
    Looked,
    Checks(String),
    Deployed(Option<String>),
}

impl Ledger {
    pub(crate) fn mark(&mut self, mark: &Mark, stage: &mut Stage) {
        match mark {
            Mark::Diff {
                path,
                first,
                last,
                total,
            } => {
                self.diffs.entry(path.clone()).or_default().add(*first, *last, *total);
                self.opened.insert(path.clone());
            }
            Mark::Whole(path) => {
                self.whole.insert(path.clone());
            }
            Mark::Opened(path) => {
                self.opened.insert(path.clone());
            }
            Mark::Looked => self.looks += 1,
            Mark::Checks(state) => {
                self.checks = true;
                stage.checks = state.clone();
            }
            Mark::Deployed(environment) => stage.deployed = environment.clone(),
        }
    }

    /// True when everything that changed in `path` was shown.
    pub(crate) fn read(&self, path: &str) -> bool {
        self.whole.contains(path) || self.diffs.get(path).is_some_and(|c| c.missing().is_none())
    }
}

/// What is stored with a review and not part of the API.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Private {
    pub scope: Scope,
    pub ledger: Ledger,
    /// Marks the data of this conversation; nobody who writes a pull request knows it.
    pub fence: String,
    /// The review reached its verdict once: later runs are conversation.
    pub finished: bool,
    /// Input tokens of the last request.
    pub size: u64,
    /// The oldest tool outputs the provider leaves out (`crate::claude::input`).
    pub cleared: usize,
    /// The model the user chose for this review; `None`: by the rules.
    pub own: Option<Use>,
    /// The model that answered first: its conversation stays with it.
    pub began: Option<Use>,
    /// Fingerprint of the instructions and tools of the last run, and whether
    /// they ever changed under the conversation (`crate::claude::input`).
    pub told: String,
    pub retold: bool,
    /// What the user wrote with the request for the review.
    pub note: String,
    /// What the user did with the findings since the agent last heard of it.
    pub news: Vec<String>,
    /// Fingerprint of what was posted to GitHub.
    pub posted: String,
    /// How the agent tried to disprove each finding, by its id: looked up with
    /// the other texts of the finding, also after one of them changed.
    pub challenges: BTreeMap<String, String>,
    /// The claims of all answers in the chat. The answers are rows of their
    /// own, which a list of reviews does not read.
    pub chat: Tally,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_follow_the_contract() {
        assert_eq!(name_of(Verdict::RequestChanges), "request_changes");
        assert_eq!(name_of(Severity::High), "high");
        let target: Target = serde_json::from_value(json!({ "kind": "pr", "number": 12 })).unwrap();
        assert_eq!(target, Target::Pr { number: 12 });
        assert_eq!(
            serde_json::to_string(&Target::Branches {
                base: "main".into(),
                head: "feat/x".into()
            })
            .unwrap(),
            r#"{"kind":"branches","base":"main","head":"feat/x"}"#
        );
        for bad in [
            json!({ "kind": "pr", "number": -1 }),
            json!({ "kind": "tag" }),
            json!({ "kind": "pr" }),
        ] {
            assert!(serde_json::from_value::<Target>(bad).is_err());
        }
    }

    #[test]
    fn coverage_is_whole_only_when_every_line_was_shown() {
        let mut c = Coverage::default();
        c.add(1, 10, 30);
        assert_eq!(c.missing(), Some(11));
        c.add(21, 30, 30);
        assert_eq!(c.missing(), Some(11));
        c.add(9, 20, 30);
        assert_eq!(c.missing(), None);
        // A file without a text change has no lines to show.
        let mut ledger = Ledger::default();
        assert!(!ledger.read("a"));
        let mark = Mark::Diff {
            path: "a".into(),
            first: 1,
            last: 0,
            total: 0,
        };
        ledger.mark(&mark, &mut Stage::default());
        assert!(ledger.read("a"));
    }
}
