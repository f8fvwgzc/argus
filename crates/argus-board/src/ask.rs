//! A run of a model over an API. It only reads: the loop and its tools are
//! the Reviewer's (`argus-agent`), behind [`Host::ask`].

use crate::job::{Job, Outcome, Task};
use crate::run::{Slot, Stopper};
use crate::{Host, Shared};
use anyhow::{anyhow, Result};
use argus_providers::{ApiAsk, NoAnswer};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// Put the question on a thread of its own.
pub(crate) fn start(slot: Slot, shared: &Arc<Shared>, host: &Arc<dyn Host>, task: Task, ask: ApiAsk) -> Result<()> {
    slot.launch(&task.dir, || Ok(((), Stopper::Ask(ask.cancel.clone()))))?;
    let job = Job::begin(shared, host, task);
    let host = host.clone();
    std::thread::spawn(move || talk(&job, &*host, ask));
    Ok(())
}

fn talk(job: &Job, host: &dyn Host, ask: ApiAsk) {
    let began = Instant::now();
    let cancel = ask.cancel.clone();
    let name = ask.pick.provider.name();
    // A panic in the loop must not leave a run that never ends.
    let answer = catch_unwind(AssertUnwindSafe(|| host.ask(ask, &mut |heard| job.hear(heard))));
    let answer = answer.unwrap_or_else(|_| Err(anyhow!("the talk with the {name} failed unexpectedly, try again")));
    // An answer that was there before the stop arrived counts.
    let stopped = answer.is_err() && cancel.load(Ordering::SeqCst);
    eprintln!(
        "argus: issue {}: {} run of the {name} {} after {} s",
        job.task.issue,
        job.task.mode.name(),
        if stopped { "stopped" } else { "ended" },
        began.elapsed().as_secs(),
    );
    let outcome = match answer {
        Ok(answer) => Outcome {
            error: answer
                .text
                .trim()
                .is_empty()
                .then(|| format!("the {name} gave no answer, ask again")),
            answer: Some(answer.text),
            tokens: Some(answer.tokens),
        },
        Err(error) => Outcome {
            error: Some(format!("{error:#}")),
            answer: None,
            tokens: error.downcast_ref::<NoAnswer>().map(|e| e.tokens),
        },
    };
    job.finish(stopped, outcome);
}
