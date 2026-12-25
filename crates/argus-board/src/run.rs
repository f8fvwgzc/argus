//! The runs of the board: the table of what runs, and the right to start one.
//! Run state is in memory; a restart of the daemon ends it.

use crate::follow::Message;
use crate::model::{brief, Mode};
use crate::{lock, Shared};
use anyhow::{bail, Result};
use argus_core::family::{ASKED, CLOSING};
use argus_providers::Use;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Runs at once, over all projects.
const RUNS_MAX: usize = 4;
/// How long the daemon waits for its runs when it ends: launchd gives a job 5 s.
const CLOSE_MAX: Duration = Duration::from_millis(4_500);
/// Longest `last` line, in characters.
const LAST_MAX: usize = 120;
const CLOSED: &str = "Argus is stopping, start the run again once it is back";
const STOPPED: &str = "the run was stopped before it started";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    #[default]
    Idle,
    Running,
    Failed,
}

/// The `run` of an issue, as the API shows it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Shown {
    pub state: State,
    /// Of the current run, or the last one since the daemon started.
    pub mode: Option<Mode>,
    /// Which model does it.
    #[serde(rename = "use")]
    pub pick: Option<Use>,
    pub started_at: i64,
    pub error: Option<String>,
    /// What the model did last, on one line.
    pub last: String,
}

/// How a run that goes on is told to end.
pub(crate) enum Stopper {
    /// To the thread that follows a CLI.
    Process(Sender<Message>),
    /// Looked at by the talk with an API.
    Ask(Arc<AtomicBool>),
}

impl Stopper {
    fn stop(&self, closing: bool) {
        match self {
            Stopper::Process(follower) => {
                let _ = follower.send(Message::Stop(if closing { CLOSING } else { ASKED }));
            }
            Stopper::Ask(cancel) => cancel.store(true, Ordering::SeqCst),
        }
    }
}

#[derive(Default)]
struct Entry {
    shown: Shown,
    stop: bool,
    /// It is being started right now.
    launching: bool,
    /// There once it was started, until it has ended.
    stopper: Option<Stopper>,
    /// Where it was started, without symbolic links.
    dir: Option<PathBuf>,
}

#[derive(Default)]
struct Table {
    /// By issue id.
    entries: HashMap<String, Entry>,
    /// The daemon is ending: no run may start any more.
    closed: bool,
}

/// The runs of all issues.
#[derive(Default)]
pub(crate) struct Runs {
    table: Mutex<Table>,
    /// Told whenever a run has ended, or was not started after all.
    ended: Condvar,
}

impl Runs {
    pub(crate) fn shown(&self, issue: &str) -> Shown {
        lock(&self.table)
            .entries
            .get(issue)
            .map(|e| e.shown.clone())
            .unwrap_or_default()
    }

    /// Every run since the daemon started, by issue id.
    pub(crate) fn all_shown(&self) -> HashMap<String, Shown> {
        let table = lock(&self.table);
        let shown = table.entries.iter().map(|(id, e)| (id.clone(), e.shown.clone()));
        shown.collect()
    }

    pub(crate) fn running(&self, issue: &str) -> bool {
        self.shown(issue).state == State::Running
    }

    /// Whether a run does the work in `dir` right now.
    pub(crate) fn work_in(&self, dir: &Path) -> bool {
        let Ok(dir) = dir.canonicalize() else {
            return false;
        };
        let works = |e: &Entry| e.shown.state == State::Running && e.shown.mode == Some(Mode::Work);
        let table = lock(&self.table);
        let mut entries = table.entries.values();
        entries.any(|e| works(e) && e.dir.as_ref() == Some(&dir))
    }

    /// Forget an issue that was deleted.
    pub(crate) fn forget(&self, issue: &str) {
        lock(&self.table).entries.remove(issue);
    }

    /// Ask the run of `issue` to end. Nothing happens when none runs: it may
    /// have ended while the caller clicked.
    pub(crate) fn stop(&self, issue: &str) {
        if let Some(entry) = lock(&self.table).entries.get_mut(issue) {
            entry.stop(false);
        }
    }

    /// End every run, let no other start, and return once they are over: at
    /// once without any, after [`CLOSE_MAX`] at the latest.
    pub(crate) fn close(&self) {
        let deadline = Instant::now() + CLOSE_MAX;
        let mut table = lock(&self.table);
        table.closed = true;
        table.entries.values_mut().for_each(|e| e.stop(true));
        while table.entries.values().any(|e| e.launching || e.stopper.is_some()) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            table = match self.ended.wait_timeout(table, left) {
                Ok((table, _)) => table,
                Err(e) => e.into_inner().0,
            };
        }
    }

    pub(crate) fn set_last(&self, issue: &str, text: &str) {
        if let Some(entry) = lock(&self.table).entries.get_mut(issue) {
            if !entry.stop && entry.shown.state == State::Running {
                entry.shown.last = brief(text, LAST_MAX);
            }
        }
    }

    /// The run of `issue` is over, with an error or well; `stopped` when it was
    /// ended before it was done.
    pub(crate) fn end(&self, issue: &str, stopped: bool, error: Option<String>) {
        if let Some(entry) = lock(&self.table).entries.get_mut(issue) {
            entry.shown.state = match error {
                Some(_) => State::Failed,
                None => State::Idle,
            };
            entry.shown.error = error;
            if stopped {
                entry.shown.last = "Stopped".to_string();
            } else if entry.stop {
                // It ended by itself just before the request to stop arrived.
                entry.shown.last = "Ended".to_string();
            }
            entry.stopper = None;
            entry.stop = false;
        }
        self.ended.notify_all();
    }
}

impl Entry {
    fn stop(&mut self, closing: bool) {
        // Asked twice is asked once, but a stop under way has to hurry when the
        // daemon closes.
        if self.shown.state == State::Running && (closing || !self.stop) {
            self.stop = true;
            self.shown.last = "Stopping".to_string();
            if let Some(stopper) = &self.stopper {
                stopper.stop(closing);
            }
        }
    }
}

/// The right to run one issue. Dropped before the run is started, the issue
/// shows its earlier run again.
pub(crate) struct Slot {
    shared: Arc<Shared>,
    issue: String,
    before: Option<Entry>,
    started: bool,
}

impl Slot {
    /// Take the issue for a run. It shows as running from here on, so a second
    /// click cannot start a second one.
    pub(crate) fn take(shared: &Arc<Shared>, issue: &str, mode: Mode, now: i64) -> Result<Slot> {
        let mut table = lock(&shared.runs.table);
        if table.closed {
            bail!("{CLOSED}");
        }
        let busy = |e: &&Entry| e.shown.state == State::Running;
        if table.entries.get(issue).filter(busy).is_some() {
            bail!("a model already works on this issue, stop that run or wait until it ends");
        }
        if table.entries.values().filter(busy).count() >= RUNS_MAX {
            bail!("{RUNS_MAX} runs are active already, stop one or wait until one ends");
        }
        let entry = Entry {
            shown: Shown {
                state: State::Running,
                mode: Some(mode),
                started_at: now,
                last: "Starting".to_string(),
                ..Shown::default()
            },
            ..Entry::default()
        };
        let before = table.entries.insert(issue.to_string(), entry);
        Ok(Slot {
            shared: shared.clone(),
            issue: issue.to_string(),
            before,
            started: false,
        })
    }

    pub(crate) fn note(&self, text: &str) {
        self.shared.runs.set_last(&self.issue, text);
    }

    /// An error once the run was stopped, for what takes time before the start.
    pub(crate) fn still_wanted(&self) -> Result<()> {
        let table = lock(&self.shared.runs.table);
        if table.entries.get(&self.issue).is_some_and(|entry| entry.stop) {
            bail!("{STOPPED}");
        }
        Ok(())
    }

    /// Show which model does it.
    pub(crate) fn uses(&self, pick: &Use) {
        if let Some(entry) = lock(&self.shared.runs.table).entries.get_mut(&self.issue) {
            entry.shown.pick = Some(pick.clone());
        }
    }

    /// Start the run, which works in `dir`, with `start`, which gives what it
    /// made and how to end it. With an error nothing was started, and the slot is
    /// given back.
    pub(crate) fn launch<T>(mut self, dir: &Path, start: impl FnOnce() -> Result<(T, Stopper)>) -> Result<T> {
        let dir = dir.canonicalize().ok();
        // Said before it happens, as the lock is not held meanwhile: a daemon
        // that closes now waits for this run and ends it.
        {
            let mut table = lock(&self.shared.runs.table);
            if table.closed {
                bail!("{CLOSED}");
            }
            if let Some(entry) = table.entries.get_mut(&self.issue) {
                // Making a worktree can take minutes.
                if entry.stop {
                    bail!("{STOPPED}");
                }
                entry.launching = true;
                entry.dir = dir;
            }
        }
        let (made, stopper) = start()?;
        let mut table = lock(&self.shared.runs.table);
        let closing = table.closed;
        if let Some(entry) = table.entries.get_mut(&self.issue) {
            if entry.stop {
                stopper.stop(closing);
            }
            entry.launching = false;
            entry.stopper = Some(stopper);
        }
        drop(table);
        self.started = true;
        Ok(made)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.started {
            return;
        }
        let mut table = lock(&self.shared.runs.table);
        match self.before.take() {
            Some(entry) => table.entries.insert(self.issue.clone(), entry),
            None => table.entries.remove(&self.issue),
        };
        self.shared.runs.ended.notify_all();
    }
}
