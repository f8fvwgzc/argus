//! A run, as the threads that do it see it: what the model says and does
//! becomes rows of the conversation, and at the end its result is kept.
//! What needs the daemon's database is here; `follow` and `ask` drive it.

use crate::model::{Issue, Mode, Status, Thread, Told, BODY_MAX};
use crate::rows::Rows;
use crate::steps::{in_words, Steps};
use crate::talk::{Ran, Talk};
use crate::{lock, move_to, prompt, tasks, Host, Shared};
use anyhow::Result;
use argus_memory::{remember_episode, Episode};
use argus_projects::checkout;
use argus_providers::{Heard, ProviderId, Tokens};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

/// Longest error, in characters.
const ERROR_MAX: usize = 1_000;

/// What a run is.
pub(crate) struct Task {
    pub issue: String,
    pub talk: Arc<Talk>,
    pub mode: Mode,
    pub ran: Ran,
    /// The developer's words.
    pub asked: String,
    /// Where it works.
    pub dir: PathBuf,
    /// What the developer should know of it. No model is told.
    pub note: Option<String>,
}

/// How a run ended that nobody stopped.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Why it failed, in words for the developer.
    pub error: Option<String>,
    /// The last message of the model.
    pub answer: Option<String>,
    pub tokens: Option<Tokens>,
}

/// One run, shared by its threads.
#[derive(Clone)]
pub(crate) struct Job {
    shared: Arc<Shared>,
    /// Not the host itself: a run must not keep a daemon alive that is being
    /// dropped, which is what ends the runs.
    host: Weak<dyn Host>,
    pub task: Arc<Task>,
    steps: Arc<Mutex<Steps>>,
}

impl Job {
    /// Begin the rows of a run that was just started.
    pub(crate) fn begin(shared: &Arc<Shared>, host: &Arc<dyn Host>, task: Task) -> Job {
        let steps = Steps::begin(&**host, &task);
        Job {
            shared: shared.clone(),
            host: Arc::downgrade(host),
            task: Arc::new(task),
            steps: Arc::new(Mutex::new(steps)),
        }
    }

    pub(crate) fn provider(&self) -> ProviderId {
        self.task.ran.pick.provider
    }

    /// What Argus counted for the thread `id` until now.
    pub(crate) fn counted(&self, id: &str) -> Tokens {
        self.host.upgrade().map(|host| host.counted(id)).unwrap_or_default()
    }

    /// Show `text` as what the model does now.
    pub(crate) fn note(&self, text: &str) {
        self.shared.runs.set_last(&self.task.issue, text);
    }

    /// Add what the model said or did.
    pub(crate) fn hear(&self, heard: Heard) {
        if let Some(words) = in_words(&heard).filter(|words| !words.trim().is_empty()) {
            self.note(&words);
        }
        self.with_steps(|steps, host| steps.hear(host, heard));
    }

    pub(crate) fn with_steps(&self, f: impl FnOnce(&mut Steps, &dyn Host)) {
        if let Some(host) = self.host.upgrade() {
            f(&mut lock(&self.steps), &*host);
        }
    }

    /// Change what the provider has of the conversation. A failure is logged
    /// without the issue's text.
    pub(crate) fn change_thread(&self, what: &str, change: impl FnOnce(&mut Thread)) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let provider = self.provider();
        let saved = self.shared.change_issue(&*host, &self.task.issue, |_, issue| {
            change(issue.threads.entry(provider).or_default());
            Ok(())
        });
        if saved.is_err() {
            eprintln!(
                "argus: issue {}: {what} of its run could not be stored",
                self.task.issue
            );
        }
    }

    /// The thread has the prompt now, and with it what was said before. Returns
    /// what the thread had used until here. From now on that is not known, until
    /// the CLI counts again: a run that is cut off never says what it used.
    pub(crate) fn has_read(&self, told: Told, named: bool) -> Option<Tokens> {
        let asked = lock(&self.steps).asked;
        let mut used = None;
        self.change_thread("the prompt", |thread| {
            thread.told = Some(told);
            thread.seen = asked;
            thread.named = Some(named);
            used = thread.used.take();
        });
        used
    }

    /// Codex's own list of steps says which tasks are done, by their place in it. That
    /// holds only while it has one step for each task, which is what a work run is asked
    /// for. A mark is set and never taken away: what the developer ticked stays.
    pub(crate) fn mark_tasks(&self, done: &[bool]) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        if self.task.mode != Mode::Work || !done.contains(&true) {
            return;
        }
        let _writes = lock(&self.shared.writes);
        let rows = Rows(host.store());
        let Ok(mut issue) = rows.issue(&self.task.issue) else {
            return;
        };
        let before = prompt::tasks_hash(&issue.tasks);
        let news = issue.tasks.iter().zip(done).any(|(task, done)| *done && !task.done);
        if issue.tasks.len() != done.len() || !news {
            return;
        }
        for (task, done) in issue.tasks.iter_mut().zip(done) {
            task.done |= *done;
        }
        // The thread set these marks itself, so it is not told of them.
        let thread = issue.threads.get_mut(&self.provider());
        if let Some(told) = thread.and_then(|thread| thread.told.as_mut()) {
            if told.work_tasks == before {
                told.work_tasks = prompt::tasks_hash(&issue.tasks);
            }
        }
        issue.updated_at = host.now();
        if rows.put_issue(&issue).is_err() {
            eprintln!(
                "argus: issue {}: the marks of its tasks could not be stored",
                self.task.issue
            );
        }
    }

    /// Keep what the run gave, then show that it is over: whoever sees it ended
    /// finds its result.
    pub(crate) fn finish(&self, stopped: bool, mut outcome: Outcome) {
        // Held until the run is marked as ended: when this is the last holder of
        // the daemon, dropping it waits for the runs.
        let host = self.host.upgrade();
        if stopped {
            outcome.error = None;
        }
        if let Some(host) = &host {
            if !stopped && outcome.error.is_none() && self.task.mode == Mode::Plan {
                outcome.error = self.save_plan(&**host, outcome.answer.as_deref()).err();
            }
            outcome.error = outcome.error.map(|e| e.chars().take(ERROR_MAX).collect());
            let ok = !stopped && outcome.error.is_none();
            let ms = lock(&self.steps).end(&**host, ok, outcome.tokens, outcome.error.as_deref());
            if !stopped && self.remember(&**host, &outcome, ms).is_err() {
                eprintln!("argus: issue {}: its run could not be remembered", self.task.issue);
            }
        }
        self.shared.runs.end(&self.task.issue, stopped, outcome.error);
        drop(host);
    }

    /// The answer of a plan run is the issue's plan, and an issue with a plan is
    /// ready to be worked on.
    fn save_plan(&self, host: &dyn Host, answer: Option<&str>) -> Result<(), String> {
        let plan: String = answer.unwrap_or("").trim().chars().take(BODY_MAX).collect();
        if plan.is_empty() {
            return Err(format!("{} ended without a plan, ask again", self.provider().name()));
        }
        let save = |rows: &Rows, issue: &mut Issue| {
            issue.plan.clone_from(&plan);
            let thread = issue.threads.get_mut(&self.provider());
            if let Some(told) = thread.and_then(|thread| thread.told.as_mut()) {
                told.plan = prompt::hash(&plan);
            }
            // The developer's marks went with the old plan.
            issue.tasks = tasks::parse(&plan);
            if issue.status == Status::Backlog {
                move_to(rows, issue, Status::Todo)?;
            }
            issue.updated_at = host.now();
            Ok(())
        };
        match self.shared.change_issue(host, &self.task.issue, save) {
            Ok(_) => Ok(()),
            Err(_) => Err("the plan could not be stored, ask again".to_string()),
        }
    }

    /// Keep the run for the briefs of later work, unless it did nothing.
    fn remember(&self, host: &dyn Host, outcome: &Outcome, ms: u64) -> Result<()> {
        let files = match self.task.mode {
            Mode::Work => checkout::changed_files(&self.task.dir),
            _ => Vec::new(),
        };
        if outcome.answer.is_none() && files.is_empty() {
            return Ok(());
        }
        let issue = Rows(host.store()).issue(&self.task.issue)?;
        let episode = Episode {
            project_id: issue.project_id,
            of: issue.id,
            title: issue.title,
            work: self.task.mode.name().to_string(),
            model: self.task.ran.label.clone(),
            asked: self.task.asked.clone(),
            answer: outcome.answer.clone().unwrap_or_default(),
            files,
            contexts: issue.contexts,
            tokens: outcome.tokens.unwrap_or_default().total(),
            ms,
            ok: outcome.error.is_none(),
            at: host.now(),
        };
        remember_episode(host.store(), &episode)
    }
}
