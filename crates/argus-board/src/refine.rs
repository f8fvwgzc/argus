//! One task of a plan, rewritten by a model after the developer's ideas.
//!
//! It is a side question: the model that the route for a plan names is asked once, and
//! what it answers is a proposal that waits for the developer. Nothing of the issue
//! changes, no row of its conversation is written, and no thread of the issue is entered
//! or kept: an API is asked through [`Host::ask`], a CLI in a read-only run with a thread
//! of its own. The proposal lives in the table of runs (`run`), in memory only, so it is
//! gone when the daemon ends; while a model writes it, it is one of the runs the daemon
//! allows at once. The issue's title, its text, the tasks and the ideas are never logged.

use crate::model::{Fields, Mode};
use crate::prompt;
use crate::route::{route, Names};
use crate::rows::Rows;
use crate::run::Stopper;
use crate::start::{check_length, cli_start, folder, is_named};
use crate::{follow, tasks, Call, Host, Shared};
use anyhow::{anyhow, bail, Result};
use argus_providers::ApiAsk;
use serde::Serialize;
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Longest error of a proposal, in characters.
const ERROR_MAX: usize = 1_000;
/// What to do about an answer that cannot be used.
const AGAIN: &str = "Try again, or say your ideas in other words.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    Done,
    Failed,
}

/// The `refine` of an issue, as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refined {
    /// The place of the task in the list, from 0.
    pub task: usize,
    pub state: State,
    /// The proposal; empty until it is done.
    pub title: String,
    pub files: Vec<String>,
    pub detail: String,
    /// Why there is none, in words for the developer.
    pub error: Option<String>,
    /// Who answers.
    pub by: &'static str,
}

/// The right to end a rewriting that was begun: dropped before the model was asked, it is
/// taken out of the table again.
struct Begun<'a> {
    shared: &'a Shared,
    issue: &'a str,
    number: u64,
    asked: bool,
}

impl Drop for Begun<'_> {
    fn drop(&mut self) {
        if !self.asked {
            self.shared.runs.refine_end(self.number, |_| {});
            self.shared.runs.refine_drop(self.issue);
        }
    }
}

impl Shared {
    /// Ask a model to rewrite one task of the issue `id`. The answer is the `refine` of
    /// the issue while the model works; `GET …/items` shows it from then on.
    pub(crate) fn refine(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, call: &Call) -> Result<Value> {
        if !call.local {
            bail!("a model can only be asked on the computer Argus runs on");
        }
        let f = Fields::of(call.body)?;
        let place = f.place("task")?;
        let ideas = f.long("note")?.unwrap_or_default();
        let issue = Rows(host.store()).issue(id)?;
        let Some(was) = issue.tasks.get(place).cloned() else {
            bail!(
                "the plan of this issue has no task {}, it has {}",
                place + 1,
                issue.tasks.len()
            );
        };
        let project = crate::ground::to_work(&**host, &issue)?;
        let issue = self.as_worked(&**host, issue);
        let pick = route(&Names::of(&**host), &issue, Mode::Plan).usable()?;
        let prompt = prompt::refine(&issue, place, &ideas).ok_or_else(|| anyhow!("no such task"))?;
        check_length(&prompt)?;
        let dir = folder(&project, &issue);
        let shown = Refined {
            task: place,
            state: State::Running,
            title: String::new(),
            files: Vec::new(),
            detail: String::new(),
            error: None,
            by: match pick.is_local() {
                true => "local",
                false => pick.provider.id(),
            },
        };
        let number = self.runs.refine_begin(id, shown.clone())?;
        let mut begun = Begun {
            shared: self,
            issue: id,
            number,
            asked: false,
        };
        let (name, cli) = (pick.who(), pick.by().is_cli());
        let what = format!("issue {id}: the rewriting of a task");
        // What the model said, or why it said nothing; `None` when it was stopped.
        let answer: Box<dyn FnOnce() -> Option<Result<String, String>> + Send> = if cli {
            let named = is_named(&**host, &pick, &dir);
            // A run that plans only reads. Its thread is a new one and stays the CLI's.
            let (start, _) = cli_start(&**host, &project, &dir, Mode::Plan, pick, named, None, prompt)?;
            let (quiet, stop) = follow::start_quiet(start)?;
            self.runs.refine_started(number, Stopper::Process(stop));
            Box::new(move || quiet.answer(&what))
        } else {
            let cancel = Arc::new(AtomicBool::new(false));
            let ask = ApiAsk {
                pick,
                project_id: project.id.clone(),
                root: dir,
                instructions: prompt::REFINE_INSTRUCTIONS.to_string(),
                prompt,
                cache_key: format!("argus-refine-{id}"),
                cancel: cancel.clone(),
            };
            self.runs.refine_started(number, Stopper::Ask(cancel.clone()));
            let host = host.clone();
            Box::new(move || {
                let began = Instant::now();
                // A panic in the loop must not leave a rewriting that never ends.
                let answer = catch_unwind(AssertUnwindSafe(|| host.ask(ask, &mut |_| {})));
                let stopped = !matches!(answer, Ok(Ok(_))) && cancel.load(Ordering::SeqCst);
                eprintln!(
                    "argus: {what} by the {name} {} after {} s",
                    if stopped { "stopped" } else { "ended" },
                    began.elapsed().as_secs(),
                );
                match answer {
                    _ if stopped => None,
                    Ok(Ok(answer)) => Some(Ok(answer.text)),
                    Ok(Err(error)) => Some(Err(format!("{error:#}"))),
                    Err(_) => Some(Err(format!("the talk with the {name} failed unexpectedly, try again"))),
                }
            })
        };
        begun.asked = true;
        let shared = self.clone();
        // An API is asked through the daemon, which must not end while this is the last
        // one to hold it and still counts as going on: see `Job::finish`.
        let daemon = (!cli).then(|| host.clone());
        std::thread::spawn(move || {
            let proposal = answer().map(|answer| {
                let unusable = || format!("{name} did not answer in the form asked for. {AGAIN}");
                answer.and_then(|answer| tasks::rewritten(&answer, &was).ok_or_else(unusable))
            });
            shared.runs.refine_end(number, |shown| match proposal {
                Some(Ok(task)) => {
                    shown.state = State::Done;
                    (shown.title, shown.files, shown.detail) = (task.title, task.files, task.detail);
                }
                Some(Err(error)) => {
                    shown.state = State::Failed;
                    shown.error = Some(error.chars().take(ERROR_MAX).collect());
                }
                // Stopped by the end of the daemon: nobody dropped it, so it says so.
                None => {
                    shown.state = State::Failed;
                    shown.error = Some("It was stopped before the answer came. Try again.".to_string());
                }
            });
            drop(daemon);
        });
        Ok(json!(shown))
    }
}
