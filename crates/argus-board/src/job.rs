//! A run, as the threads that do it see it: what the model says and does
//! becomes rows of the conversation, and at the end its result is kept.
//! What needs the daemon's database is here; `follow` and `ask` drive it.

use crate::model::{Issue, Mode, Queue, QueueState, Status, Thread, Told, BODY_MAX};
use crate::rows::Rows;
use crate::run::Slot;
use crate::steps::{in_words, Steps};
use crate::talk::{Ran, Talk};
use crate::{lock, move_to, prompt, tasks, team, Host, Shared, TeamBlock, TeamEvent, TeamRun, TeamTask};
use anyhow::Result;
use argus_memory::{remember_episode, Episode};
use argus_projects::checkout;
use argus_providers::{Heard, ProviderId, Tokens};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

/// Longest error, in characters.
const ERROR_MAX: usize = 1_000;

/// Why a run that was to work did not.
const ONLY_WORDS: &str = "The model answered with words only: it ran no command and changed no file, so nothing was \
done. Try again, or choose another model for this issue.";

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
    /// The one task of the issue's queue that it does.
    pub turn: Option<Turn>,
    /// What the team's workspace gave this turn; the prompt has it.
    pub block: Option<TeamBlock>,
    /// The run as the team is told of it.
    pub run: TeamRun,
    /// An open-weight model on this computer does it.
    pub local: bool,
    /// The developer wrote a message for it: it can be a question, which words answer.
    pub typed: bool,
}

/// The task of a queue that a run does: its place in the list, from 0, and its title when
/// the run began, by which it is found again when the developer sorted the list meanwhile.
pub(crate) struct Turn {
    pub place: usize,
    pub title: String,
}

impl Turn {
    /// What stands in the conversation where the developer's words would.
    pub(crate) fn words(&self) -> String {
        format!("Task {}: {}", self.place + 1, self.title)
    }
}

/// Why a queue waits whose task was cut off by the end of the daemon, and the same for
/// one that another engine left on (said by `lib`, which sees it).
pub(crate) const CLOSED_IN_TASK: &str = "Argus was stopped while this task ran. Continue to go on with it.";
pub(crate) const RESTARTED: &str = "Argus was restarted while this task ran. Continue to go on with it.";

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
        host.team_event(&TeamEvent::RunStarted { run: task.run.clone() });
        Job {
            shared: shared.clone(),
            host: Arc::downgrade(host),
            task: Arc::new(task),
            steps: Arc::new(Mutex::new(steps)),
        }
    }

    /// In whose way it is done; the conversation is kept by it.
    pub(crate) fn provider(&self) -> ProviderId {
        self.task.ran.pick.by()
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
    /// holds only while it has one step for each task, which is what a work run on all
    /// tasks is asked for. A mark is set and never taken away: what the developer ticked
    /// stays.
    ///
    /// A run that does one task of the issue's queue is not asked for that: its list is of
    /// the steps inside its task, and as many steps as the plan has tasks would mark the
    /// wrong ones. The end of such a run marks its task. A run without a task of its own
    /// marks what it did also when the issue has a queue, and a queue that waits follows.
    pub(crate) fn mark_tasks(&self, done: &[bool]) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        if self.task.mode != Mode::Work || self.task.turn.is_some() || !done.contains(&true) {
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
        // The queue does not run beside a run like this one (`Shared::run` halts one that
        // is on): it stands at the next task that is left, or is done.
        if let Some(queue) = &mut issue.queue {
            queue.follow(&issue.tasks, &self.shared.engine);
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
    /// finds its result. A run that did a task of the issue's queue and ended well is
    /// followed by the next task at once.
    pub(crate) fn finish(&self, stopped: bool, mut outcome: Outcome) {
        // Held until the run is marked as ended: when this is the last holder of
        // the daemon, dropping it waits for the runs.
        let host = self.host.upgrade();
        if stopped {
            outcome.error = None;
        }
        let mut goes_on = false;
        if let Some(host) = &host {
            if !stopped && outcome.error.is_none() && self.task.mode == Mode::Plan {
                outcome.error = self.save_plan(&**host, outcome.answer.as_deref()).err();
            }
            // Nobody looks at the files of a run that was stopped: the daemon may be ending.
            let files = match self.task.mode {
                Mode::Work if !stopped => checkout::changed_files(&self.task.dir),
                _ => Vec::new(),
            };
            // A small model at times tells how the work is done instead of doing it. Of a large one
            // such an answer is right: what it was asked is there already.
            let works = self.task.mode == Mode::Work && self.task.local && !self.task.typed;
            if !stopped && outcome.error.is_none() && works && lock(&self.steps).used == 0 {
                outcome.error = Some(ONLY_WORDS.to_string());
            }
            outcome.error = outcome.error.map(|e| e.chars().take(ERROR_MAX).collect());
            let ok = !stopped && outcome.error.is_none();
            let ms = lock(&self.steps).end(&**host, ok, outcome.tokens, outcome.error.as_deref());
            let changed = files.len();
            if !stopped && self.remember(&**host, &outcome, ms, files).is_err() {
                eprintln!("argus: issue {}: its run could not be remembered", self.task.issue);
            }
            if let Some(turn) = &self.task.turn {
                let done;
                (goes_on, done) = self.task_ended(&**host, turn, stopped, outcome.error.as_deref());
                if let Some(task) = done {
                    let run = TeamRun {
                        task: Some(task),
                        ..self.task.run.clone()
                    };
                    host.team_event(&TeamEvent::TaskDone { run, files: changed });
                }
            }
            // Before the next task starts, and before the run shows as ended.
            let answer = outcome.answer.as_deref().filter(|_| ok);
            host.team_event(&TeamEvent::RunEnded {
                run: self.task.run.clone(),
                files: changed,
                ok,
                note: answer.and_then(team::note_in),
            });
        }
        match &host {
            Some(host) if goes_on => {
                let slot = Slot::pass_on(&self.shared, &self.task.issue, host.now());
                self.shared.go_on(host, slot, &self.task.issue);
            }
            _ => self.shared.runs.end(&self.task.issue, stopped, outcome.error),
        }
        drop(host);
    }

    /// The run of a task of the issue's queue is over. One that ended well marks its
    /// task as done, and the queue stands at the next task that is chosen and not done, or
    /// is done; else the queue says why it waits. Returns whether a next task is to start,
    /// and the task that got its mark, where it stands in the list.
    fn task_ended(&self, host: &dyn Host, turn: &Turn, stopped: bool, error: Option<&str>) -> (bool, Option<TeamTask>) {
        let ok = !stopped && error.is_none();
        let closing = self.shared.runs.closed();
        let provider = self.provider();
        let mut goes_on = false;
        let mut done = None;
        let changed = self.shared.change_issue(host, &self.task.issue, |_, issue| {
            // The task itself, where it stands now.
            let same = |at: &usize| issue.tasks.get(*at).is_some_and(|task| task.title == turn.title);
            let open = || {
                issue
                    .tasks
                    .iter()
                    .position(|task| !task.done && task.title == turn.title)
            };
            let at = Some(turn.place).filter(same).or_else(open);
            if let (true, Some(at)) = (ok, at) {
                // What the thread has is the short list of a run that goes task by task.
                let before = prompt::turns_hash(&issue.tasks);
                issue.tasks[at].done = true;
                done = Some(TeamTask {
                    n: at + 1,
                    of: issue.tasks.len(),
                });
                // The thread did the task itself, so it is not told of the mark.
                let thread = issue.threads.get_mut(&provider);
                if let Some(told) = thread.and_then(|thread| thread.told.as_mut()) {
                    if told.work_tasks == before {
                        told.work_tasks = prompt::turns_hash(&issue.tasks);
                    }
                }
            }
            let next = tasks::next(&issue.tasks);
            if let Some(queue) = &mut issue.queue {
                *queue = match (ok, error, next) {
                    (true, _, Some(next)) => Queue::on(next, &self.shared.engine),
                    (true, _, None) => Queue::halted(QueueState::Done, None, ""),
                    (false, Some(error), _) => Queue::halted(QueueState::Failed, at.or(next), error),
                    (false, None, _) if closing => Queue::halted(QueueState::Stopped, at.or(next), CLOSED_IN_TASK),
                    (false, None, _) => Queue::halted(QueueState::Stopped, at.or(next), ""),
                };
                goes_on = queue.state == QueueState::On;
            }
            issue.updated_at = host.now();
            Ok(())
        });
        if changed.is_err() {
            eprintln!(
                "argus: issue {}: the end of a task of its plan could not be stored",
                self.task.issue
            );
        }
        match changed {
            Ok(_) => (goes_on, done),
            Err(_) => (false, None),
        }
    }

    /// The answer of a plan run is the issue's plan, and an issue with a plan is
    /// ready to be worked on.
    fn save_plan(&self, host: &dyn Host, answer: Option<&str>) -> Result<(), String> {
        let plan: String = answer.unwrap_or("").trim().chars().take(BODY_MAX).collect();
        if plan.is_empty() {
            return Err(format!("{} ended without a plan, ask again", self.task.ran.pick.who()));
        }
        let save = |rows: &Rows, issue: &mut Issue| {
            issue.plan.clone_from(&plan);
            let thread = issue.threads.get_mut(&self.provider());
            if let Some(told) = thread.and_then(|thread| thread.told.as_mut()) {
                told.plan = prompt::hash(&plan);
            }
            // The developer's marks went with the old plan, and so did its approval.
            issue.tasks = tasks::parse(&plan);
            issue.queue = None;
            if issue.status == Status::Backlog {
                move_to(rows, issue, Status::Todo)?;
            }
            issue.updated_at = host.now();
            Ok(())
        };
        match self.shared.change_issue(host, &self.task.issue, save) {
            Ok(_) => {
                // A task that was being rewritten was one of the old plan.
                self.shared.runs.refine_drop(&self.task.issue);
                Ok(())
            }
            Err(_) => Err("the plan could not be stored, ask again".to_string()),
        }
    }

    /// Keep the run for the briefs of later work, unless it did nothing.
    /// `files`: what differs from the last commit where it worked.
    fn remember(&self, host: &dyn Host, outcome: &Outcome, ms: u64, files: Vec<String>) -> Result<()> {
        if outcome.answer.is_none() && files.is_empty() {
            return Ok(());
        }
        let issue = Rows(host.store()).issue(&self.task.issue)?;
        let episode = Episode {
            project_id: issue.works_in().to_string(),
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
