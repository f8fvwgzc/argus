//! The slow part of the notes behind a tool output, worked out beside the
//! requests: the schema of a graph, the functions of some files compared with
//! all others, and what the graph and the files say now of what was found.
//!
//! A request only takes what is ready. It waits for it only as long as a note
//! that it may send can take ([`Options::note_time`]); a request whose note of
//! that kind is not sent (`shadow`) never waits. What it asked for is worked
//! out all the same, and a later request takes it.
//!
//! The daemon keeps one [`Beside`] for each graph, so the requests of all
//! conversations in a folder share what was read. The work goes on a thread of
//! its own for each lane, one piece after the other: the schema in one, the
//! functions in the other, so that a long first reading of all functions does
//! not hold the schema up. A thread ends when its lane is empty.
//!
//! Each piece belongs to the run of the index that the request saw. When the
//! graph is written again while a piece is worked out, that piece is thrown
//! away: what it read can be half of one run and half of the next.
//!
//! [`Options::note_time`]: crate::session::Options::note_time

use argus_core::schema::Schema;
use argus_store::GraphStore;
use std::any::Any;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Answers kept for later requests, the newest last.
const KEPT: usize = 32;
/// How long one piece of work may take beside the requests. The first look at
/// the functions of a project reads all its files; it goes on after this, and
/// the next request asks again.
pub const BESIDE_TIME: Duration = Duration::from_secs(20);

/// Where a piece of work goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Tables,
    Functions,
}

impl Lane {
    fn at(self) -> usize {
        match self {
            Lane::Tables => 0,
            Lane::Functions => 1,
        }
    }
}

/// The work of the notes for one graph, done beside the requests.
pub struct Beside {
    store: Arc<dyn GraphStore>,
    root: PathBuf,
    state: Mutex<State>,
    done: Condvar,
}

impl std::fmt::Debug for Beside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Beside")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

type Value = Arc<dyn Any + Send + Sync>;
type Work = Box<dyn FnOnce(&dyn GraphStore, &Path, Instant) -> Value + Send>;

#[derive(Default)]
struct State {
    /// What was worked out, by key, the newest last.
    ready: VecDeque<Done>,
    /// The newest schema that was read.
    schema: Option<ReadSchema>,
    /// By lane: what waits to be started, and whether its thread runs.
    queued: [VecDeque<Job>; 2],
    working: [bool; 2],
}

impl State {
    /// Something of `lane` is still to come.
    fn is_busy(&self, lane: Lane) -> bool {
        self.working[lane.at()]
    }
}

struct Done {
    key: String,
    value: Value,
    took: Duration,
}

struct Job {
    key: String,
    run: String,
    work: Work,
    /// The key it is being worked on under, once it is.
    started: bool,
}

/// A schema as a request takes it: the run of the index it was read after,
/// what the read gave, how long it took, and when it was there.
#[derive(Clone)]
pub(crate) struct ReadSchema {
    pub run: String,
    pub schema: Arc<Result<Arc<Schema>, String>>,
    pub took: Duration,
    pub done: Instant,
}

/// What the schema read gave.
struct SchemaRead(Result<Arc<Schema>, String>);

/// The value of a piece of work that panicked: no answer for its run.
struct Broke;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The graph is at the finished run `run`: nothing writes into it, and nothing
/// was written since that run.
fn still_at(store: &dyn GraphStore, run: &str) -> bool {
    argus_retrieve::finished_run(store)
        .ok()
        .flatten()
        .is_some_and(|r| r.id == run)
}

impl Beside {
    pub fn new(store: Arc<dyn GraphStore>, root: &Path) -> Arc<Beside> {
        Arc::new(Beside {
            store,
            root: root.to_path_buf(),
            state: Mutex::default(),
            done: Condvar::new(),
        })
    }

    /// It works for this store, not for another one of the same folder.
    pub fn is_of(&self, store: &Arc<dyn GraphStore>) -> bool {
        Arc::ptr_eq(&self.store, store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Waits until no work is queued or running, at most `limit`; whether
    /// that came. For tests, which ask faster than Codex does.
    #[doc(hidden)]
    pub fn settle(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        let mut state = locked(&self.state);
        loop {
            let idle = !state.working.iter().any(|w| *w);
            let left = until.saturating_duration_since(Instant::now());
            if idle || left.is_zero() {
                return idle;
            }
            state = self.done.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Queues `job` unless it is queued or being worked on already, and starts
    /// the thread of its lane when none runs. What waits for another run is of
    /// no use any more and is dropped.
    fn queue(self: &Arc<Self>, state: &mut State, lane: Lane, job: Job) {
        let at = lane.at();
        if state.queued[at].iter().any(|j| j.key == job.key) {
            return;
        }
        state.queued[at].retain(|j| j.started || j.run == job.run);
        state.queued[at].push_back(job);
        if !state.working[at] {
            let beside = self.clone();
            let spawned = std::thread::Builder::new()
                .name("argus-notes".to_string())
                .spawn(move || beside.work(lane));
            state.working[at] = spawned.is_ok();
            if spawned.is_err() {
                state.queued[at].clear();
            }
        }
    }

    /// The thread of a lane: one piece after the other, until none is left.
    /// The piece being worked on stays first in the queue, marked as started,
    /// so that it is not asked for twice.
    fn work(&self, lane: Lane) {
        let at = lane.at();
        loop {
            let (key, run, work) = {
                let mut state = locked(&self.state);
                let Some(job) = state.queued[at].front_mut() else {
                    state.working[at] = false;
                    self.done.notify_all();
                    return;
                };
                job.started = true;
                let work: Work = std::mem::replace(&mut job.work, Box::new(|_, _, _| Arc::new(Broke) as Value));
                (job.key.clone(), job.run.clone(), work)
            };
            let store = self.store.as_ref();
            let started = Instant::now();
            let value = still_at(store, &run)
                .then(|| {
                    let worked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        work(store, &self.root, started + BESIDE_TIME)
                    }));
                    worked.unwrap_or_else(|_| Arc::new(Broke))
                })
                .filter(|_| still_at(store, &run));
            let took = started.elapsed();
            let mut state = locked(&self.state);
            state.queued[at].pop_front();
            match value.map(|value| value.downcast::<SchemaRead>()) {
                Some(Ok(read)) => {
                    state.schema = Some(ReadSchema {
                        run,
                        schema: Arc::new(read.0.clone()),
                        took,
                        done: Instant::now(),
                    });
                }
                Some(Err(value)) => {
                    state.ready.retain(|d| d.key != key);
                    state.ready.push_back(Done { key, value, took });
                    let extra = state.ready.len().saturating_sub(KEPT);
                    state.ready.drain(..extra);
                }
                // Thrown away: the graph was written meanwhile.
                None => {}
            }
            self.done.notify_all();
        }
    }
}

/// Where the slow part of one request's notes is done: beside it, or, without
/// a [`Beside`] (a library user, most tests), on the request's own thread as
/// before, within the request's time.
#[derive(Clone, Copy)]
pub(crate) enum Desk<'a> {
    Here {
        store: &'a dyn GraphStore,
        root: &'a Path,
        until: Instant,
    },
    Beside(&'a Arc<Beside>),
}

impl Desk<'_> {
    /// The newest schema there is for this graph, whatever run it is of; the
    /// reading of the schema of `run` is started when there is none of it yet,
    /// and a request may wait for that one until `until`. `None` while nothing
    /// was read.
    pub(crate) fn schema(
        &self,
        run: &str,
        read: fn(&dyn GraphStore) -> anyhow::Result<Schema>,
        until: Instant,
    ) -> Option<ReadSchema> {
        let reading = move |store: &dyn GraphStore| SchemaRead(read(store).map(Arc::new).map_err(|e| format!("{e:#}")));
        match self {
            Desk::Here { store, .. } => {
                let started = Instant::now();
                let SchemaRead(schema) = reading(*store);
                Some(ReadSchema {
                    run: run.to_string(),
                    schema: Arc::new(schema),
                    took: started.elapsed(),
                    done: Instant::now(),
                })
            }
            Desk::Beside(beside) => {
                let mut state = locked(&beside.state);
                if state.schema.as_ref().is_none_or(|s| s.run != run) {
                    let job = Job {
                        key: format!("schema\0{run}"),
                        run: run.to_string(),
                        work: Box::new(move |store, _, _| Arc::new(reading(store)) as Value),
                        started: false,
                    };
                    beside.queue(&mut state, Lane::Tables, job);
                }
                loop {
                    let is_there = state.schema.as_ref().is_some_and(|s| s.run == run);
                    let left = until.saturating_duration_since(Instant::now());
                    if is_there || left.is_zero() || !state.is_busy(Lane::Tables) {
                        return state.schema.clone();
                    }
                    state = beside
                        .done
                        .wait_timeout(state, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        }
    }

    /// The answer to `key` in the graph at `run`, and how long working it out
    /// took. Beside, it is started when nobody asked for it before, and a
    /// request waits for it until `until`; `None` when it is not there by then,
    /// or when its work broke. `work` gets the time it may take.
    pub(crate) fn answer<T: Any + Send + Sync>(
        &self,
        lane: Lane,
        run: &str,
        key: &str,
        until: Instant,
        work: impl FnOnce(&dyn GraphStore, &Path, Instant) -> T + Send + 'static,
    ) -> Option<(Arc<T>, Duration)> {
        match self {
            Desk::Here { store, root, until } => {
                let started = Instant::now();
                let value = work(*store, root, *until);
                Some((Arc::new(value), started.elapsed()))
            }
            Desk::Beside(beside) => {
                let key = format!("{key}\0{run}");
                let found = |state: &State| {
                    let done = state.ready.iter().rev().find(|d| d.key == key)?;
                    Some((done.value.clone(), done.took))
                };
                let mut state = locked(&beside.state);
                if found(&state).is_none() {
                    let job = Job {
                        key: key.clone(),
                        run: run.to_string(),
                        work: Box::new(move |store, root, until| Arc::new(work(store, root, until)) as Value),
                        started: false,
                    };
                    beside.queue(&mut state, lane, job);
                }
                loop {
                    if let Some((value, took)) = found(&state) {
                        return value.downcast::<T>().ok().map(|value| (value, took));
                    }
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() || !state.is_busy(lane) {
                        return None;
                    }
                    state = beside
                        .done
                        .wait_timeout(state, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            }
        }
    }
}
