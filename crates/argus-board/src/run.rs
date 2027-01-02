//! The runs of the board: the table of what runs, and the right to start one.
//! Run state is in memory; a restart of the daemon ends it.

use crate::follow::Message;
use crate::model::{brief, Mode};
use crate::refine::Refined;
use crate::{lock, Shared};
use anyhow::{bail, Result};
use argus_core::family::{ASKED, CLOSING};
use argus_providers::Use;
use serde::Serialize;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Runs at once, over all projects.
const RUNS_MAX: usize = 4;
/// Of these the turns for a team's workspace (`visit`), beside which nobody sits. One
/// place more stays free of them: a developer who comes back finds one to start in.
const VISITS_MAX: usize = 2;
/// How long the daemon waits for its runs when it ends: launchd gives a job 5 s.
const CLOSE_MAX: Duration = Duration::from_millis(4_500);
/// Longest `last` line, in characters.
const LAST_MAX: usize = 120;

/// Why a run was not started that could have been at another moment. The queue of an
/// issue tells these from a failure: it waits for the developer then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The daemon is ending.
    Closing,
    /// Somebody stopped the run before it had started.
    Stopped,
    /// The issue has a run.
    Busy,
    /// [`RUNS_MAX`] runs go on.
    Full,
    /// A task of the issue is being rewritten already.
    Refining,
    /// No place is left for a turn of a workspace: [`VISITS_MAX`] go on, or the last free
    /// place is the developer's.
    NoPlace,
    /// An agent changes files in the same folder, or the same turn goes on already.
    InUse,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Closing => f.write_str("Argus is stopping, start the run again once it is back"),
            Refused::Stopped => f.write_str("the run was stopped before it started"),
            Refused::Busy => f.write_str("a model already works on this issue, stop that run or wait until it ends"),
            Refused::Full => write!(f, "{RUNS_MAX} runs are active already, stop one or wait until one ends"),
            Refused::Refining => f.write_str("a model rewrites a task of this issue already, wait for it or drop that"),
            Refused::NoPlace => f.write_str("other agents work right now, try again when one of them has ended"),
            Refused::InUse => f.write_str("an agent works in this folder already, stop it or wait until it ends"),
        }
    }
}

impl std::error::Error for Refused {}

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

/// One task that a model rewrites, or has rewritten (`refine`). It is no run of the
/// issue, but while it goes on it is one of the [`RUNS_MAX`].
struct Refining {
    issue: String,
    shown: Refined,
    /// Until its thread has ended.
    going: bool,
    stopper: Option<Stopper>,
    /// Nobody wants its answer any more. It stays in the table until it has ended, so
    /// that a closing daemon waits for its process.
    dropped: bool,
}

/// One turn of an agent for a team's workspace (`visit`). It is no run of an issue, but
/// while it goes on it is one of the [`RUNS_MAX`].
struct Visiting {
    /// Where it may change files, without symbolic links; nowhere when it only reads.
    dirs: Vec<PathBuf>,
    /// Somebody asked for its end.
    stop: bool,
    /// There once it was started.
    stopper: Option<Stopper>,
}

#[derive(Default)]
struct Table {
    /// By issue id.
    entries: HashMap<String, Entry>,
    /// By a number of their own: an issue can have one that was dropped and still ends
    /// beside a new one.
    refines: HashMap<u64, Refining>,
    last_refine: u64,
    /// By the id their caller gave them.
    visits: HashMap<String, Visiting>,
    /// The daemon is ending: no run may start any more.
    closed: bool,
}

impl Table {
    /// How many of the [`RUNS_MAX`] are taken.
    fn busy(&self) -> usize {
        let runs = self.entries.values().filter(|e| e.shown.state == State::Running);
        runs.count() + self.refines.values().filter(|r| r.going).count() + self.visits.len()
    }

    /// Whether a turn for a workspace may change files in `dir`, which has no symbolic links.
    fn is_visited(&self, dir: &Path) -> bool {
        self.visits
            .values()
            .any(|visit| visit.dirs.iter().any(|one| one == dir))
    }

    /// Whether any agent changes files in `dir`, which has no symbolic links.
    fn works_in(&self, dir: &Path) -> bool {
        let works = |e: &Entry| e.shown.state == State::Running && e.shown.mode == Some(Mode::Work);
        let mut entries = self.entries.values();
        entries.any(|e| works(e) && e.dir.as_deref() == Some(dir)) || self.is_visited(dir)
    }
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

    /// Whether a run does the work in `dir` right now, or a turn for a workspace may.
    pub(crate) fn work_in(&self, dir: &Path) -> bool {
        let Ok(dir) = dir.canonicalize() else {
            return false;
        };
        lock(&self.table).works_in(&dir)
    }

    /// The run of `id` works in `dir` from now on. Refused when it changes files and another agent
    /// does so there already.
    pub(crate) fn works_at(&self, id: &str, dir: &Path) -> Result<()> {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let mut table = lock(&self.table);
        if table.closed {
            bail!(Refused::Closing);
        }
        let taken = table.works_in(&dir);
        if let Some(entry) = table.entries.get_mut(id) {
            if taken && entry.shown.mode == Some(Mode::Work) {
                bail!(Refused::InUse);
            }
            entry.dir = Some(dir);
        }
        Ok(())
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
        for refine in table.refines.values().filter(|r| r.going) {
            if let Some(stopper) = &refine.stopper {
                stopper.stop(true);
            }
        }
        table.visits.values_mut().for_each(|visit| visit.stop(true));
        let goes_on = |table: &Table| {
            let runs = table.entries.values().any(|e| e.launching || e.stopper.is_some());
            runs || table.refines.values().any(|r| r.going) || !table.visits.is_empty()
        };
        while goes_on(&table) {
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
            entry.end(stopped, error);
        }
        self.ended.notify_all();
    }

    /// Whether the daemon is ending.
    pub(crate) fn closed(&self) -> bool {
        lock(&self.table).closed
    }

    /// The task of `issue` that a model rewrites or has rewritten.
    pub(crate) fn refine_of(&self, issue: &str) -> Option<Refined> {
        let table = lock(&self.table);
        let mut refines = table.refines.values().filter(|r| !r.dropped);
        refines.find(|r| r.issue == issue).map(|r| r.shown.clone())
    }

    /// A model begins to rewrite a task of `issue`, as `shown` says; the number of that.
    /// One that has ended makes room, one that goes on does not.
    pub(crate) fn refine_begin(&self, issue: &str, shown: Refined) -> Result<u64> {
        let mut table = lock(&self.table);
        if table.closed {
            bail!(Refused::Closing);
        }
        let of_issue = |r: &Refining| r.issue == issue && !r.dropped;
        if table.refines.values().any(|r| of_issue(r) && r.going) {
            bail!(Refused::Refining);
        }
        if table.busy() >= RUNS_MAX {
            bail!(Refused::Full);
        }
        table.refines.retain(|_, r| !of_issue(r));
        table.last_refine += 1;
        let number = table.last_refine;
        let refining = Refining {
            issue: issue.to_string(),
            shown,
            going: true,
            stopper: None,
            dropped: false,
        };
        table.refines.insert(number, refining);
        Ok(number)
    }

    /// The rewriting `number` was started and ends with `stopper`. It is used at once
    /// when nobody wants the answer any more, or the daemon is ending; and it is kept until
    /// the rewriting has ended, so that a daemon that closes later can still hurry it.
    pub(crate) fn refine_started(&self, number: u64, stopper: Stopper) {
        let mut table = lock(&self.table);
        let closing = table.closed;
        match table.refines.get_mut(&number) {
            Some(refine) => {
                if refine.dropped || closing {
                    stopper.stop(closing);
                }
                refine.stopper = Some(stopper);
            }
            None => stopper.stop(closing),
        }
    }

    /// The rewriting `number` has ended: `change` puts its result into what is shown,
    /// unless nobody wants it any more.
    pub(crate) fn refine_end(&self, number: u64, change: impl FnOnce(&mut Refined)) {
        let mut table = lock(&self.table);
        match table.refines.get_mut(&number) {
            Some(refine) if !refine.dropped => {
                (refine.going, refine.stopper) = (false, None);
                change(&mut refine.shown);
            }
            _ => drop(table.refines.remove(&number)),
        }
        drop(table);
        self.ended.notify_all();
    }

    /// Nobody wants what a model rewrites or has rewritten for `issue`: it is shown no
    /// more, and one that goes on is ended. It is asked to end once, and keeps the means
    /// to end it until it has: a daemon that closes meanwhile hurries it with them
    /// ([`Runs::close`]), and a second drop must not slow that down again.
    pub(crate) fn refine_drop(&self, issue: &str) {
        let mut table = lock(&self.table);
        let closing = table.closed;
        let wanted = |r: &&mut Refining| r.issue == issue && !r.dropped;
        for refine in table.refines.values_mut().filter(wanted) {
            refine.dropped = true;
            if let Some(stopper) = &refine.stopper {
                stopper.stop(closing);
            }
        }
        table.refines.retain(|_, r| r.going || !r.dropped);
    }

    /// Take a place for the turn `id` of a workspace, which may change files in `dirs`;
    /// they have no symbolic links. No second agent is let into one of them.
    pub(crate) fn visit<'a>(&'a self, id: &'a str, dirs: &[PathBuf]) -> Result<Place<'a>, Refused> {
        let mut table = lock(&self.table);
        if table.closed {
            return Err(Refused::Closing);
        }
        if table.visits.contains_key(id) || dirs.iter().any(|dir| table.works_in(dir)) {
            return Err(Refused::InUse);
        }
        if table.visits.len() >= VISITS_MAX || table.busy() + 1 >= RUNS_MAX {
            return Err(Refused::NoPlace);
        }
        let visit = Visiting {
            dirs: dirs.to_vec(),
            stop: false,
            stopper: None,
        };
        table.visits.insert(id.to_string(), visit);
        Ok(Place { runs: self, id })
    }

    /// Ask the turn `id` of a workspace to end; false when there is none.
    pub(crate) fn visit_stop(&self, id: &str) -> bool {
        let mut table = lock(&self.table);
        let visit = table.visits.get_mut(id);
        visit.map(|visit| visit.stop(false)).is_some()
    }

    /// How many turns of workspaces go on.
    pub(crate) fn visits(&self) -> usize {
        lock(&self.table).visits.len()
    }
}

impl Visiting {
    fn stop(&mut self, closing: bool) {
        // As with a run: asked twice is asked once, unless the daemon closes.
        if closing || !self.stop {
            self.stop = true;
            if let Some(stopper) = &self.stopper {
                stopper.stop(closing);
            }
        }
    }
}

/// The place of a turn of a workspace among the runs, from before it starts until all of
/// it is over: dropped, it is free again.
pub(crate) struct Place<'a> {
    runs: &'a Runs,
    id: &'a str,
}

impl Place<'_> {
    /// An error once the turn was stopped, for what takes time before the start.
    pub(crate) fn still_wanted(&self) -> Result<(), Refused> {
        let table = lock(&self.runs.table);
        if table.closed {
            return Err(Refused::Closing);
        }
        match table.visits.get(self.id).is_some_and(|visit| visit.stop) {
            true => Err(Refused::Stopped),
            false => Ok(()),
        }
    }

    /// The turn was started and ends with `stopper`: at once when somebody asked for that
    /// since the last look at [`Place::still_wanted`].
    pub(crate) fn started(&self, stopper: Stopper) {
        let mut table = lock(&self.runs.table);
        let closing = table.closed;
        if let Some(visit) = table.visits.get_mut(self.id) {
            if visit.stop || closing {
                stopper.stop(closing);
            }
            visit.stopper = Some(stopper);
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.runs.table).visits.remove(self.id);
        self.runs.ended.notify_all();
    }
}

impl Entry {
    fn end(&mut self, stopped: bool, error: Option<String>) {
        self.shown.state = match error {
            Some(_) => State::Failed,
            None => State::Idle,
        };
        self.shown.error = error;
        if stopped {
            self.shown.last = "Stopped".to_string();
        } else if self.stop {
            // It ended by itself just before the request to stop arrived.
            self.shown.last = "Ended".to_string();
        }
        self.stopper = None;
        self.stop = false;
    }

    /// One that runs since `now`.
    fn running(mode: Mode, now: i64) -> Entry {
        Entry {
            shown: Shown {
                state: State::Running,
                mode: Some(mode),
                started_at: now,
                last: "Starting".to_string(),
                ..Shown::default()
            },
            ..Entry::default()
        }
    }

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
            bail!(Refused::Closing);
        }
        let busy = |e: &&Entry| e.shown.state == State::Running;
        if table.entries.get(issue).filter(busy).is_some() {
            bail!(Refused::Busy);
        }
        if table.busy() >= RUNS_MAX {
            bail!(Refused::Full);
        }
        let before = table.entries.insert(issue.to_string(), Entry::running(mode, now));
        Ok(Slot {
            shared: shared.clone(),
            issue: issue.to_string(),
            before,
            started: false,
        })
    }

    /// The work run of `issue` has ended well, and the issue is taken at once for the
    /// next one: it never shows as idle between the tasks of its queue, and no other run
    /// takes its place among the [`RUNS_MAX`]. Refused, with the run shown as ended, when
    /// the daemon is ending or the developer asked for a stop that came too late for the
    /// run.
    pub(crate) fn pass_on(shared: &Arc<Shared>, issue: &str, now: i64) -> Result<Slot> {
        let mut table = lock(&shared.runs.table);
        let closed = table.closed;
        let asked = table.entries.get(issue).is_some_and(|entry| entry.stop);
        if let Some(entry) = table.entries.get_mut(issue) {
            entry.end(false, None);
        }
        shared.runs.ended.notify_all();
        if closed {
            bail!(Refused::Closing);
        }
        if asked {
            bail!(Refused::Stopped);
        }
        if table.busy() >= RUNS_MAX {
            bail!(Refused::Full);
        }
        let before = table.entries.insert(issue.to_string(), Entry::running(Mode::Work, now));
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
            bail!(Refused::Stopped);
        }
        Ok(())
    }

    /// Show which model does it.
    pub(crate) fn uses(&self, pick: &Use) {
        if let Some(entry) = lock(&self.shared.runs.table).entries.get_mut(&self.issue) {
            entry.shown.pick = Some(pick.clone());
        }
    }

    /// Start the run before it is known where it works, which [`Runs::works_at`] says then. It
    /// ends with `stopper`, and shows as running until [`Runs::end`].
    pub(crate) fn begin(mut self, stopper: Stopper) {
        let mut table = lock(&self.shared.runs.table);
        let closing = table.closed;
        if let Some(entry) = table.entries.get_mut(&self.issue) {
            if entry.stop || closing {
                stopper.stop(closing);
            }
            entry.stopper = Some(stopper);
        }
        drop(table);
        self.started = true;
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
                bail!(Refused::Closing);
            }
            let taken = dir.as_deref().is_some_and(|dir| table.is_visited(dir));
            if let Some(entry) = table.entries.get_mut(&self.issue) {
                if taken && entry.shown.mode == Some(Mode::Work) {
                    bail!(Refused::InUse);
                }
                // Making a worktree can take minutes.
                if entry.stop {
                    bail!(Refused::Stopped);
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
