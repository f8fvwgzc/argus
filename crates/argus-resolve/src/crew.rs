//! The calls of a repository, shared among several threads. They are most of the work,
//! and what one of them means does not depend on the others.

use crate::calls::{self, Remembered};
use crate::edges::Output;
use crate::lookup::Resolver;
use crate::typed::{Stated, Typed};
use argus_core::CallSite;
use std::panic::resume_unwind;
use std::sync::mpsc::{sync_channel, Receiver, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

/// So many calls go to a thread at a time. A repository with fewer needs no other
/// thread than the one that reads them.
const BATCH: usize = 4_096;

/// The calls that are read and wait for a thread.
type Waiting = Mutex<Receiver<Vec<CallSite>>>;

/// What one thread remembers and finds.
struct Worker<'r, 'a> {
    typed: Typed<'r, 'a>,
    out: Output,
    remembered: Remembered,
}

impl<'r, 'a> Worker<'r, 'a> {
    fn new(resolver: &'r Resolver<'r, 'a>, stated: &'r Stated<'a>, out: Output) -> Self {
        Worker {
            typed: Typed::new(resolver, stated),
            out,
            remembered: Remembered::default(),
        }
    }

    fn resolve(&mut self, batch: Vec<CallSite>) {
        for call in batch {
            calls::resolve(&self.typed, &call, &mut self.out);
            self.remembered.add(call);
        }
    }

    /// Resolves until all calls are read and none waits.
    fn work(mut self, waiting: &Waiting) -> (Output, Remembered) {
        let next = || waiting.lock().unwrap_or_else(PoisonError::into_inner).recv();
        while let Ok(batch) = next() {
            self.resolve(batch);
        }
        (self.out, self.remembered)
    }
}

/// Resolve every call that `each_call` hands over, on this thread and up to
/// `threads - 1` others. Returns `out` with what was found.
pub(crate) fn resolve<'a, E>(
    resolver: &Resolver<'_, 'a>,
    stated: &Stated<'a>,
    threads: usize,
    each_call: impl FnOnce(&mut dyn FnMut(CallSite)) -> Result<(), E>,
    out: Output,
) -> Result<(Output, Remembered), E> {
    let mut own = Worker::new(resolver, stated, out);
    let (give, waiting) = sync_channel(threads);
    thread::scope(|scope| {
        // Gone at the end of this closure, however it ends, and the others stop then.
        let give = give;
        let mut waiting = Some(waiting);
        let mut others = Vec::new();
        let mut batch = Vec::new();
        each_call(&mut |call| {
            batch.push(call);
            if batch.len() < BATCH {
                return;
            }
            if let Some(waiting) = waiting.take() {
                let waiting: Arc<Waiting> = Arc::new(Mutex::new(waiting));
                for _ in 1..threads {
                    let waiting = Arc::clone(&waiting);
                    let work = move || Worker::new(resolver, stated, Output::default()).work(&waiting);
                    // One that cannot be started is one less.
                    others.extend(thread::Builder::new().spawn_scoped(scope, work));
                }
            }
            let full = std::mem::replace(&mut batch, Vec::with_capacity(BATCH));
            // Resolved here when the others have enough to do, or when there is no other.
            if let Err(TrySendError::Full(full) | TrySendError::Disconnected(full)) = give.try_send(full) {
                own.resolve(full);
            }
        })?;
        drop(give);
        own.resolve(batch);
        for other in others {
            let (out, remembered) = other.join().unwrap_or_else(|panic| resume_unwind(panic));
            own.out.merge(out);
            own.remembered.merge(remembered);
        }
        Ok((own.out, own.remembered))
    })
}
