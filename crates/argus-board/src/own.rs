//! Argus's own agent at work: on an issue, and in a turn for a team's workspace. The agent
//! itself is in `argus-agent`, behind [`Host::work`]. It runs in this process, so no program is
//! started here but what it starts itself, in [`crate::Walls`].

use crate::job::{Job, Outcome, Task};
use crate::model::{Mode, Thread, Told};
use crate::run::{Slot, Stopper};
use crate::steps::Steps;
use crate::talk::Ran;
use crate::visit::{tell, Not, VisitEnd, Visited};
use crate::{Board, Host, Item, ProjectInfo, Shared};
use anyhow::Result;
use argus_providers::{Heard, Use, WorkAsk, WorkEnd, Worked};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A run on an issue ends after this time. Its requests and their tokens have limits of their
/// own, so this one is for a run that hangs.
pub(crate) const LIMIT: Duration = Duration::from_secs(3 * 3_600);

/// A turn of Argus's own agent on an issue or in a chat.
pub struct OwnTurn<'a> {
    pub project: &'a ProjectInfo,
    /// Where it works: the worktree of the issue or the chat, or a folder that it only reads.
    pub dir: &'a Path,
    /// It gets the tools that change files.
    pub write: bool,
    pub ask: WorkAsk,
}

/// A turn of Argus's own agent for a team's workspace.
pub struct OwnVisit<'a> {
    /// The caller's id for it, to stop it by. The log names it.
    pub id: String,
    pub pick: Use,
    /// The copies it can change files in; none for a turn that only reads.
    pub write: Vec<PathBuf>,
    /// The conversation to go on in.
    pub thread: Option<String>,
    /// Does it, until the flag is set: what the agent says and does goes to the reader.
    pub work: Work<'a>,
}

pub type Work<'a> = Box<dyn FnOnce(Arc<AtomicBool>, &mut dyn FnMut(Heard)) -> Worked + 'a>;

/// Start the run on a thread of its own. `told` is what its conversation has read of the issue
/// then.
pub(crate) fn start(
    slot: Slot,
    shared: &Arc<Shared>,
    host: &Arc<dyn Host>,
    task: Task,
    project: ProjectInfo,
    ask: WorkAsk,
    told: Told,
) -> Result<()> {
    slot.launch(&task.dir, || Ok(((), Stopper::Ask(ask.cancel.clone()))))?;
    let job = Job::begin(shared, host, task);
    let host = host.clone();
    std::thread::spawn(move || work(&job, &*host, &project, ask, told));
    Ok(())
}

fn work(job: &Job, host: &dyn Host, project: &ProjectInfo, ask: WorkAsk, told: Told) {
    let began = Instant::now();
    let given = ask.thread.clone();
    let turn = OwnTurn {
        project,
        dir: &job.task.dir,
        write: true,
        ask,
    };
    let worked = whole(given, |hear| host.work(&turn, hear), &mut |heard| job.hear(heard));
    let stopped = worked.end == WorkEnd::Stopped;
    eprintln!(
        "argus: issue {}: {} run of Argus's agent {} after {} s, {} requests",
        job.task.issue,
        job.task.mode.name(),
        if stopped { "stopped" } else { "ended" },
        began.elapsed().as_secs(),
        worked.requests,
    );
    if worked.thread_lost {
        job.change_thread("the lost thread", |thread| *thread = Thread::default());
    } else if worked.requests > 0 {
        job.change_thread("the thread", |thread| {
            if thread.id != worked.thread {
                *thread = Thread {
                    id: worked.thread.clone(),
                    ..Thread::default()
                };
            }
        });
        job.has_read(told, true);
    }
    let why = worked.why.or_else(|| {
        worked
            .thread_lost
            .then(|| "the conversation is over, run again".to_string())
    });
    job.finish(
        stopped,
        Outcome {
            error: why.filter(|_| worked.end != WorkEnd::Answered),
            answer: worked.answer,
            tokens: Some(worked.tokens),
        },
    );
}

/// What `turn` came to. A panic in it must not leave a run that never ends.
pub(crate) fn whole(
    thread: Option<String>,
    turn: impl FnOnce(&mut dyn FnMut(Heard)) -> Worked,
    hear: &mut dyn FnMut(Heard),
) -> Worked {
    let worked = catch_unwind(AssertUnwindSafe(|| turn(hear)));
    worked.unwrap_or_else(|_| Worked::failed(thread, "Argus's agent failed unexpectedly. Try again.".to_string()))
}

impl Board {
    /// Let Argus's own agent do a turn for a team's workspace, and wait until it is over. `seen`
    /// gets its rows as [`Board::visit`] gives them, and it takes a place in the same way.
    pub fn visit_own(&self, host: &dyn Host, visit: OwnVisit, seen: &mut dyn FnMut(&Item)) -> Visited {
        let (began, thread) = (Instant::now(), visit.thread.clone());
        let mut visited = self
            .shared
            .visit_own(host, visit, seen)
            .unwrap_or_else(|not| not.visited(thread));
        visited.ms = began.elapsed().as_millis() as u64;
        visited
    }
}

impl Shared {
    fn visit_own(&self, host: &dyn Host, visit: OwnVisit, seen: &mut dyn FnMut(&Item)) -> Result<Visited, Not> {
        let mode = if visit.write.is_empty() {
            Mode::Discuss
        } else {
            Mode::Work
        };
        let write = visit
            .write
            .iter()
            .map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.clone()));
        let place = self.runs.visit(&visit.id, &write.collect::<Vec<_>>())?;
        place.still_wanted()?;
        let cancel = Arc::<AtomicBool>::default();
        place.started(Stopper::Ask(cancel.clone()));
        let (provider, label) = host.providers().describe(&visit.pick);
        let ran = Ran {
            pick: visit.pick,
            label,
            provider: provider.to_string(),
            why: String::new(),
        };
        let (mut steps, mut told, began) = (Steps::apart(mode, ran), 0, Instant::now());
        tell(&steps, &mut told, seen);
        let worked = whole(visit.thread, |hear| (visit.work)(cancel, hear), &mut |heard| {
            // A text that still grows is passed on once it is whole: then a step follows it.
            let is_step = matches!(heard, Heard::Tool { .. });
            steps.hear(host, heard);
            if is_step {
                tell(&steps, &mut told, seen);
            }
        });
        eprintln!(
            "argus: workspace turn {} by Argus's agent ended after {} s, {} requests",
            visit.id,
            began.elapsed().as_secs(),
            worked.requests,
        );
        let end = match worked.end {
            WorkEnd::Answered => VisitEnd::Answered,
            WorkEnd::Failed => VisitEnd::Failed,
            WorkEnd::Stopped => VisitEnd::Stopped,
            WorkEnd::TimedOut => VisitEnd::TimedOut,
        };
        let why = match end {
            VisitEnd::Stopped if self.runs.closed() => Some("Argus itself was stopped during this turn.".to_string()),
            _ => worked.why,
        };
        let error = why.as_deref().filter(|_| end != VisitEnd::Stopped);
        steps.end(host, end == VisitEnd::Answered, Some(worked.tokens), error);
        tell(&steps, &mut told, seen);
        Ok(Visited {
            thread: worked.thread,
            thread_lost: worked.thread_lost,
            answer: worked.answer,
            why,
            end,
            busy: false,
            tokens: Some(worked.tokens),
            ms: 0,
            items: steps.talk().rows(None),
        })
    }
}
