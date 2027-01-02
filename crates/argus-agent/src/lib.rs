//! The Reviewer agent (desktop/DESIGN.md section 9): one agent with its own
//! runtime that reviews a pull request, two branches, two commits or a
//! worktree, and then answers questions about it.
//!
//! | Part | What it does |
//! |---|---|
//! | `api` | the HTTP calls: settings, targets, reviews, posting |
//! | `ask` | one question to a model, with the same loop and no change under review |
//! | `runtime`, `steps`, `prepare` | the loop, one turn of it, its start |
//! | `prompt`, `tools` | what the model is told, and what it can do: read |
//! | `findings`, `verdict` | what the runtime checks of what the model says |
//! | `claims` | which files, lines and names the model wrote are not in the version; for the person only |
//! | `llm`, `input` | one request with its retries, and the conversation, whichever API answers |
//! | `openai`, `claude` | the two APIs: how each writes a conversation and streams an answer |
//! | `repeats` | what a change adds, beside the closest things there were, for the model to judge |
//! | `git`, `snapshot`, `github`, `process` | the repository, its files as they are now, the `gh` CLI |
//! | `memory`, `session`, `settings` | past work and facts, one review's state, the token limit |
//! | `work` | the small agent that changes code: another loop over the same two APIs |
//!
//! Which model answers, its address and its key come from `argus-providers`.

mod api;
mod ask;
mod claims;
mod claude;
mod findings;
mod git;
mod github;
mod input;
mod llm;
mod memory;
mod openai;
mod post;
mod prepare;
mod process;
mod prompt;
mod repeats;
mod review;
mod room;
mod runtime;
mod scope;
mod session;
mod settings;
mod snapshot;
mod steps;
#[cfg(test)]
mod tests;
mod text;
mod tools;
mod verdict;
mod work;

use anyhow::Result;
pub use argus_projects::{Call, ProjectInfo};
pub use argus_providers::NoAnswer;
use argus_providers::{Answer, ApiAsk, Heard, Providers};
use argus_store::GraphStore;
pub use repeats::{ChangedFile, Existing, Nearby};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
pub use work::{forget, goes_on, size_of, work, Bench, WorkAsk, WorkEnd, Worked};

/// What the agent needs of the daemon.
pub trait Host: Send + Sync + 'static {
    /// The daemon's own database: reviews and their steps.
    fn store(&self) -> &dyn GraphStore;
    fn projects(&self) -> Vec<ProjectInfo>;
    /// Where the agent's settings are.
    fn data_dir(&self) -> PathBuf;
    /// Which model does the work, and how to reach it.
    fn providers(&self) -> &Providers;
    /// Unix seconds.
    fn now(&self) -> i64;
    /// Call a graph tool (`argus_mcp::tools`) on the graph of the folder `root`.
    fn graph(&self, root: &Path, tool: &str, args: &Value) -> Result<String>;
    /// Every folder that has a graph.
    fn graph_roots(&self) -> Vec<PathBuf>;
    /// What the folder `root` had already that comes closest to the functions and
    /// tables that `files` add. Nothing for a folder without a graph.
    fn nearby(&self, root: &Path, files: &[ChangedFile]) -> Result<Vec<Nearby>> {
        let _ = (root, files);
        Ok(Vec::new())
    }
    /// The GitHub CLI; `None` when it is not installed.
    fn gh(&self) -> Option<PathBuf> {
        argus_core::programs::find_program("gh")
    }
    /// This host as a handle that may outlive the call. [`ask`] needs it to
    /// leave a graph call behind when it is stopped; without it, stopping
    /// waits until that call is over.
    fn shared(&self) -> Option<Arc<dyn Host>> {
        None
    }
}

/// The daemon as a run holds it.
#[derive(Clone)]
pub(crate) enum HostRef<'a> {
    Shared(Arc<dyn Host>),
    Borrowed(&'a dyn Host),
}

impl HostRef<'_> {
    pub(crate) fn get(&self) -> &dyn Host {
        match self {
            HostRef::Shared(host) => host.as_ref(),
            HostRef::Borrowed(host) => *host,
        }
    }
}

/// The Reviewer and its running reviews. One per daemon.
pub struct Reviewer {
    api: api::Api,
}

impl Default for Reviewer {
    fn default() -> Reviewer {
        Reviewer::new()
    }
}

impl Reviewer {
    pub fn new() -> Reviewer {
        Reviewer { api: api::Api::new() }
    }

    /// True when `path` (after `/argus/api/`) is the Reviewer's.
    pub fn handles(path: &str) -> bool {
        ["reviews", "reviewer"]
            .iter()
            .any(|p| path == *p || path.starts_with(&format!("{p}/")))
    }

    /// Answer one call. An error is the caller's (the daemon answers 400).
    pub fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        self.api.handle(host, call)
    }

    /// The newest stored review of the project `project` that is about `work`;
    /// `None` without one, and when the reviews cannot be read.
    pub fn newest(&self, host: &dyn Host, project: &str, work: &About) -> Option<Newest> {
        self.api.newest(host, project, work)
    }
}

/// Work that a review can be about, for [`Reviewer::newest`].
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// The number of its pull request.
    pub pull_request: Option<u64>,
    /// Its worktree.
    pub worktree: Option<&'a Path>,
    /// Its branch; empty without one.
    pub branch: &'a str,
}

/// What [`Reviewer::newest`] says of a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newest {
    pub id: String,
    /// `running`, `idle`, `failed` or `stopped`.
    pub state: &'static str,
    /// Its findings that were not dismissed.
    pub findings: usize,
    /// Unix seconds.
    pub made_at: i64,
}

/// Put one question to a model over an API, with the tools that read the
/// project, and hear what happens until it has answered. Stopped by
/// `ask.cancel`, it is an error. The error of a question that was sent is a
/// [`NoAnswer`].
pub fn ask(host: &dyn Host, ask: ApiAsk, hear: &mut dyn FnMut(Heard)) -> Result<Answer> {
    ask::ask(host, ask, hear)
}
