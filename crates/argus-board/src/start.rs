//! A run begins: which model does it, what it is told, and where it works.

use crate::cli::Start;
use crate::job::{Task, Turn, RESTARTED};
use crate::model::{Context, Fields, Issue, Mode, PlanTask, Queue, QueueState, Status, Told};
use crate::prompt::{self, Question};
use crate::route::{route, Names};
use crate::rows::Rows;
use crate::run::{Refused, Slot};
use crate::talk::Ran;
use crate::{ask, follow, lock, move_to, own, tasks, team, Brief, BriefAsk, Call, Host, Shared};
use anyhow::{bail, Result};
use argus_projects::setup::{self, Ground};
use argus_projects::{checkout, ProjectInfo};
use argus_providers::{ApiAsk, ProviderId, Use, WorkAsk};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a run waits for the first index of its project.
pub(crate) const INDEX_WAIT: Duration = Duration::from_secs(15);

/// Since this version of Codex a thread that goes on keeps the model and the level it had
/// last. Before, it went by Codex's settings of now.
const KEEPS_MODEL: (u64, u64) = (0, 178);
/// Since this version a run leaves the settings of a project out until somebody trusts the
/// project. Before, Codex did so by itself with a new thread that may write.
const WAITS_FOR_TRUST: (u64, u64) = (0, 169);
/// The note to a run whose project has settings that do not count.
const LEFT_OUT: &str = "This project has settings of its own for Codex (.codex/config.toml). They do not count \
here until you trust the project: Codex asks when you start `codex` in its folder, and so does a new chat that \
may change files.";

/// Why a queue waits whose next task was not started because the daemon was ending.
const CLOSED_BEFORE: &str = "Argus was stopped before this task began. Continue to go on.";

/// The words of a button that was clicked without a message.
fn words(mode: Mode) -> &'static str {
    match mode {
        Mode::Work => "Do the work",
        _ => "Make a plan",
    }
}

/// The folder a run can work in before one is made for it: the issue's
/// worktree while it is there, else the project's.
pub(crate) fn folder(project: &ProjectInfo, issue: &Issue) -> PathBuf {
    let worktree = issue.worktree.as_ref().map(PathBuf::from);
    worktree
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| project.root.clone())
}

/// What Argus knows about the work, once the first index of its project is
/// there. `late`: the conversation began without it, so what is asked now says
/// best which code matters, and a question does not wait once more.
fn brief(host: &dyn Host, slot: &Slot, project: &ProjectInfo, asked: &Question, late: bool) -> Result<Brief> {
    let issue = asked.issue;
    let root = folder(project, issue);
    let deadline = Instant::now() + INDEX_WAIT;
    let waits = !late || asked.mode != Mode::Discuss;
    while waits && host.indexing(project, &root) && Instant::now() < deadline {
        slot.note("Reading the code");
        slot.still_wanted()?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let message = Some(asked.message).filter(|message| late && !message.is_empty());
    let notes = asked.notes.iter().flat_map(|note| [&note.title, &note.body]);
    let issues_own = [&issue.title, &issue.body].into_iter().chain(notes);
    let texts: Vec<&str> = message.into_iter().chain(issues_own.map(String::as_str)).collect();
    Ok(host.brief(&BriefAsk {
        project,
        root: &root,
        text: &texts.join("\n\n"),
        contexts: &issue.contexts,
        skip: &issue.id,
    }))
}

/// The brief of an issue's questions to an API: the same each time once it is
/// whole, so that the provider has the start of the question in its cache.
fn kept_brief(
    host: &dyn Host,
    slot: &Slot,
    project: &ProjectInfo,
    asked: &Question,
    late: bool,
) -> Result<Option<String>> {
    let rows = Rows(host.store());
    if let Some(kept) = rows.brief(&asked.issue.id)? {
        return Ok(Some(kept));
    }
    let brief = brief(host, slot, project, asked, late)?;
    if let Some(text) = brief.text.as_ref().filter(|_| brief.whole) {
        rows.put_brief(&asked.issue.id, text, host.now())?;
    }
    Ok(brief.text)
}

/// The brief for the thread of a CLI: at its start, and once more when the
/// graph was not ready then. `None` when it needs none any more.
fn thread_brief(
    host: &dyn Host,
    slot: &Slot,
    project: &ProjectInfo,
    asked: &Question,
    told: Option<&Told>,
) -> Result<Option<Brief>> {
    if told.is_some_and(|told| !told.no_code) {
        return Ok(None);
    }
    let mut brief = brief(host, slot, project, asked, told.is_some())?;
    if told.is_some() && !brief.whole {
        // All there is now, it was told at its start.
        brief.text = None;
    }
    Ok(Some(brief))
}

/// Codex's own setting for a thread that goes on, where Codex would keep what the thread had:
/// into `pick` what its settings name now, a model, which brings their level with it, or only
/// a level, which brings their model. Whether that is enough: where they name neither and
/// somebody did for the last run, only a new thread has what Codex takes by itself.
pub(crate) fn own_setting(pick: &mut Use, own: (Option<String>, Option<String>), was_named: bool) -> bool {
    match own {
        (Some(model), _) => pick.model = model,
        (None, Some(effort)) => pick.effort = effort,
        (None, None) => return !was_named,
    }
    true
}

/// The skills that fit what a run is asked: at the beginning of a conversation what the issue
/// says too, and later the developer's words alone.
fn skills(host: &dyn Host, project: &ProjectInfo, asked: &Question, first: bool, whole: bool) -> Option<String> {
    let mut about = vec![asked.message];
    if first {
        about.extend([asked.issue.title.as_str(), asked.issue.body.as_str()]);
    }
    let about = about.join("\n");
    let about = Some(about.trim()).filter(|about| !about.is_empty())?;
    host.skills(&folder(project, asked.issue), about, first, whole)
}

pub(crate) fn check_length(prompt: &str) -> Result<()> {
    let length = prompt.chars().count();
    if length > prompt::PROMPT_MAX {
        bail!(
            "the issue and its contexts have {length} characters, at most {} are possible: \
             shorten or unlink a context",
            prompt::PROMPT_MAX
        );
    }
    Ok(())
}

/// What a run of a CLI is started with beyond its prompt: the address of the graph tools
/// and, for Codex, the settings of the daemon. With them comes what the developer should
/// know of it. `thread`: the one it goes on in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cli_start(
    host: &dyn Host,
    project: &ProjectInfo,
    dir: &Path,
    mode: Mode,
    pick: Use,
    named: bool,
    thread: Option<String>,
    prompt: String,
) -> Result<(Start, Option<String>)> {
    let cli = host.providers().cli(pick.provider)?;
    let codex = pick.provider == ProviderId::Codex;
    let version = codex.then(|| host.providers().version(pick.provider)).flatten();
    let mut tells = !codex || !host.codex_starts_graph_tools();
    let mut options = Vec::new();
    let mut note = None;
    if codex {
        options = host.codex_options();
        // Codex goes by the settings of a project that it trusts.
        let trusts = argus_projects::trusts(&host.codex_home(), dir);
        let waits = version.is_none_or(|version| version >= WAITS_FOR_TRUST);
        let counts = trusts.unwrap_or(!waits && mode == Mode::Work && thread.is_none());
        tells &= !(counts && argus_projects::project_starts_graph_tools(dir));
        if counts && argus_projects::compact_limit(dir).is_some() {
            options.retain(|(key, _)| key != argus_projects::COMPACT_LIMIT);
        }
        // Nobody is there to answer a question, unless a model does. Codex 0.160 sees that
        // itself; 0.180 asks all the same, and each time the answer is no.
        if !host.codex_model_reviews() && !(counts && argus_projects::model_reviews(dir)) {
            options.push(("approval_policy".to_string(), json!("never")));
        }
        let left_out = trusts.is_none() && waits && argus_projects::has_own_settings(dir);
        let left_out = left_out.then(|| LEFT_OUT.to_string());
        note = host.codex_elsewhere().or(left_out);
    }
    let start = Start {
        cli,
        version,
        pick,
        named,
        mode,
        dir: dir.to_path_buf(),
        project: project.root.clone(),
        git: project.git,
        repository: match mode {
            Mode::Work => checkout::repository(dir),
            _ => None,
        },
        thread,
        mcp_url: host.mcp_url().filter(|_| tells),
        options,
        prompt,
        fence: None,
    };
    Ok((start, note))
}

/// Whether somebody names a model or a level for a run of a CLI with `pick` in `dir`: the
/// choice itself, or Codex's own settings.
pub(crate) fn is_named(host: &dyn Host, pick: &Use, dir: &Path) -> bool {
    if pick.is_named() || pick.provider != ProviderId::Codex {
        return pick.is_named();
    }
    let home = host.codex_home();
    let trusted = argus_projects::trusts(&home, dir) == Some(true);
    let own = argus_projects::own_model(&home, trusted.then_some(dir));
    own.0.is_some() || own.1.is_some()
}

/// What a queue is told that cannot go on by itself: `(state, why)`. A run that was
/// refused only waits for the developer; anything else is a failure of the task.
fn halt(error: &anyhow::Error) -> (QueueState, String) {
    let why = match error.downcast_ref::<Refused>() {
        // The developer's stop came between two tasks.
        Some(Refused::Stopped) => String::new(),
        Some(Refused::Closing) => CLOSED_BEFORE.to_string(),
        Some(refused) => capital(&refused.to_string()),
        None => return (QueueState::Failed, format!("{error:#}")),
    };
    (QueueState::Stopped, why)
}

/// `text` with a capital first letter, as a sentence of its own.
pub(crate) fn capital(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

impl Shared {
    /// Start a model on an issue. The answer comes once it runs.
    ///
    /// With `"queue": true` the plan is approved, or its queue goes on: the first task
    /// that is chosen and not done is the run, and when a task ends well the next one
    /// starts by itself ([`Shared::go_on`]).
    pub(crate) fn run(self: &Arc<Shared>, host: &Arc<dyn Host>, id: &str, call: &Call) -> Result<Value> {
        if !call.local {
            bail!("a run can only be started on the computer Argus runs on");
        }
        let f = Fields::of(call.body)?;
        let mode = f.mode()?;
        let queue = f.flag("queue")?;
        if queue && mode != Mode::Work {
            bail!("`queue` goes with the mode work only: it sends the tasks of the plan one by one");
        }
        let message = f.long("message")?.unwrap_or_default();
        if mode == Mode::Discuss && message.trim().is_empty() {
            bail!("`message` is required, write what you want to ask");
        }
        let rows = Rows(host.store());
        rows.issue(id)?;
        if mode == Mode::Work {
            self.settle(&**host, id)?;
        }
        let slot = Slot::take(self, id, mode, host.now())?;
        // Read after the slot is taken: from here on the issue cannot be deleted.
        let issue = {
            let _writes = lock(&self.writes);
            rows.issue(id)?
        };
        if queue {
            let Some(place) = tasks::next(&issue.tasks) else {
                bail!("no chosen task is left to do: choose a task of the plan, or take the mark off one");
            };
            // Said before the run starts, which may end before this call does. Taken
            // back when nothing was started.
            let before = issue.queue.clone();
            let on = Queue::on(place, &self.engine);
            let issue = self.change_issue(&**host, id, |_, issue| {
                issue.queue = Some(on);
                Ok(())
            })?;
            if let Err(error) = self.start(host, slot, &issue, mode, message.trim(), Some(place)) {
                let back = self.change_issue(&**host, id, |_, issue| {
                    issue.queue = before;
                    Ok(())
                });
                if back.is_err() {
                    eprintln!("argus: issue {id}: its queue could not be stored");
                }
                return Err(error);
            }
        } else {
            // A queue that is still on has no run, or the slot was not free: it waits.
            let stale = |issue: &Issue| issue.queue.as_ref().is_some_and(|queue| queue.state == QueueState::On);
            let issue = match stale(&issue) {
                true => self.change_issue(&**host, id, |_, issue| {
                    if let Some(queue) = issue.queue.as_mut().filter(|queue| queue.state == QueueState::On) {
                        let why = match queue.engine == self.engine {
                            true => "",
                            false => RESTARTED,
                        };
                        *queue = Queue::halted(QueueState::Stopped, queue.at, why);
                    }
                    Ok(())
                })?,
                false => issue,
            };
            self.start(host, slot, &issue, mode, message.trim(), None)?;
        }
        if mode != Mode::Work {
            return self.answer(&**host, id, || rows.issue(id));
        }
        let begin = |rows: &Rows, issue: &mut Issue| {
            if issue.status != Status::InProgress {
                move_to(rows, issue, Status::InProgress)?;
                issue.updated_at = host.now();
            }
            Ok(())
        };
        self.answer(&**host, id, || self.change_issue(&**host, id, begin))
    }

    /// The queue of the issue `id` goes on by itself with the next task that is chosen
    /// and not done, in the run `slot` stands for. The run before it ended well. Where
    /// nothing can be started the queue says why and waits for the developer.
    pub(crate) fn go_on(self: &Arc<Shared>, host: &Arc<dyn Host>, slot: Result<Slot>, id: &str) {
        let started = slot.and_then(|slot| {
            let mut issue = {
                let _writes = lock(&self.writes);
                Rows(host.store()).issue(id)?
            };
            let place = |issue: &Issue| {
                let on = issue.queue.as_ref().filter(|queue| queue.state == QueueState::On);
                let at = on.and_then(|queue| queue.at);
                at.filter(|at| issue.tasks.get(*at).is_some_and(PlanTask::waits))
            };
            if place(&issue).is_none() {
                // The developer changed the list since the run ended.
                issue = self.change_issue(&**host, id, |_, issue| {
                    if let Some(queue) = issue.queue.as_mut().filter(|queue| queue.state == QueueState::On) {
                        match tasks::next(&issue.tasks) {
                            Some(at) => queue.at = Some(at),
                            None => *queue = Queue::halted(QueueState::Done, None, ""),
                        }
                    }
                    Ok(())
                })?;
            }
            match place(&issue) {
                Some(place) => self.start(host, slot, &issue, Mode::Work, "", Some(place)),
                // Nothing is left to do, or the queue is gone.
                None => Ok(()),
            }
        });
        let Err(error) = started else {
            return;
        };
        let (state, why) = halt(&error);
        eprintln!(
            "argus: issue {id}: the next task of its plan was not started, its queue is {}",
            if state == QueueState::Failed {
                "failed"
            } else {
                "stopped"
            }
        );
        let halted = self.change_issue(&**host, id, |_, issue| {
            if let Some(queue) = &mut issue.queue {
                *queue = Queue::halted(state, tasks::next(&issue.tasks), &why);
                queue.follow(&issue.tasks, &self.engine);
                issue.updated_at = host.now();
            }
            Ok(())
        });
        if halted.is_err() {
            eprintln!("argus: issue {id}: its queue could not be stored");
        }
    }

    /// Start the run `slot` stands for on the issue as it is now: who does it, what it is
    /// told, where it works. `only`: the place of the one task of a queue to do in it.
    fn start(
        self: &Arc<Shared>,
        host: &Arc<dyn Host>,
        slot: Slot,
        issue: &Issue,
        mode: Mode,
        message: &str,
        only: Option<usize>,
    ) -> Result<()> {
        let rows = Rows(host.store());
        let issue = &self.as_worked(&**host, issue.clone());
        let project = crate::ground::to_work(&**host, issue)?;
        host.prepare(&project.root);
        let notes: Vec<Context> = issue
            .contexts
            .iter()
            .map(|id| rows.context(id))
            .collect::<Result<_>>()?;
        let route = route(&Names::of(&**host), issue, mode);
        let (label, provider, why) = (route.label.clone(), route.provider.clone(), route.why.clone());
        let pick = route.usable()?;
        slot.uses(&pick);
        let turn = only.and_then(|place| {
            let title = issue.tasks.get(place)?.title.clone();
            Some(Turn { place, title })
        });
        let run = team::run_of(issue, pick.by(), mode, turn.as_ref().map(|turn| turn.place));
        // A talk about the work is told where it stands: that saves the model a look, and a small one
        // from guessing.
        let there = issue.worktree.as_deref().filter(|_| mode == Mode::Discuss);
        let there = there.and_then(|path| checkout::worktree_of(&project, &host.data_dir(), path).ok());
        let standing = there.and_then(|dir| argus_projects::after::standing(&dir, project.default_branch.as_ref()));
        let branch = standing.as_ref().map(prompt::branch_of);
        let asked = Question {
            issue,
            notes: &notes,
            mode,
            message,
            brief: None,
            said: &[],
            only: turn.as_ref().map(|turn| turn.place),
            branch: branch.as_deref(),
        };
        let talk = self.talks.of(&**host, &issue.id)?;
        let local = pick.is_local();
        let task = Task {
            issue: issue.id.clone(),
            // Every run that comes here is one the user started: by a click, or by
            // approving the plan whose next task this is.
            block: team::block(&**host, issue, &talk),
            run,
            talk,
            mode,
            asked: match (&turn, message) {
                (Some(turn), "") => turn.words(),
                (Some(turn), message) => format!("{}\n\n{message}", turn.words()),
                (None, "") => words(mode).to_string(),
                (None, message) => message.to_string(),
            },
            dir: folder(&project, issue),
            ran: Ran {
                pick,
                label,
                provider,
                why,
            },
            note: None,
            turn,
            local,
            typed: !message.trim().is_empty(),
        };
        match (task.ran.pick.by().is_cli(), mode) {
            (true, _) => self.run_cli(host, slot, &project, asked, task),
            (false, Mode::Work) => self.run_own(host, slot, project, asked, task),
            (false, _) => self.ask_api(host, slot, &project, asked, task),
        }
    }

    /// Go on in the thread the CLI has of the issue, or begin one.
    fn run_cli(
        self: &Arc<Shared>,
        host: &Arc<dyn Host>,
        slot: Slot,
        project: &ProjectInfo,
        asked: Question,
        mut task: Task,
    ) -> Result<()> {
        // What the Board shows stays in `task`, and what the CLI is told is this one.
        let mut pick = task.ran.pick.clone();
        // Asked first: without the program nothing below is worth doing.
        host.providers().cli(pick.provider)?;
        let mut thread = asked.issue.threads.get(&pick.provider).cloned().unwrap_or_default();
        let codex = pick.provider == ProviderId::Codex;
        let version = codex.then(|| host.providers().version(pick.provider)).flatten();
        let mut named = pick.is_named();
        if codex && !named {
            let home = host.codex_home();
            let trusted = argus_projects::trusts(&home, &task.dir) == Some(true);
            let own = argus_projects::own_model(&home, trusted.then_some(&*task.dir));
            named = own.0.is_some() || own.1.is_some();
            if let (Some(model), true) = (&own.0, pick.model.is_empty()) {
                // The conversation says who answers, not only that Codex's settings choose.
                let real = argus_providers::Use {
                    model: model.clone(),
                    ..pick.clone()
                };
                task.ran.label = host.providers().describe(&real).1;
                task.local = real.is_local();
            }
            if thread.id.is_some() && version.is_none_or(|version| version >= KEEPS_MODEL) {
                let was_named = thread.named.unwrap_or_else(|| task.talk.chose(pick.provider));
                if !own_setting(&mut pick, own, was_named) {
                    thread = Default::default();
                }
            }
        }
        // What the thread has it is not told again.
        let brief = thread_brief(&**host, &slot, project, &asked, thread.told.as_ref())?;
        let reads = thread.told.is_some();
        let said = task.talk.said(thread.seen, reads.then_some(pick.provider));
        let asked = Question {
            brief: brief.as_ref().and_then(|brief| brief.text.as_deref()),
            said: &said,
            ..asked
        };
        let mut prompt = prompt::build(&asked, &thread);
        prompt.told.no_code = brief.as_ref().is_some_and(|brief| !brief.whole);
        if let Some(block) = &task.block {
            prompt.text = prompt::with_team(&prompt.text, &block.sent);
        } else if let Some(skills) = skills(&**host, project, &asked, !reads, false) {
            prompt.text = prompt::with_skills(&prompt.text, &skills);
        }
        check_length(&prompt.text)?;
        // Last, as it is the only step before the start that changes anything.
        task.dir = self.place(&**host, &slot, project, asked.issue, task.mode)?;
        task.run.branch = self.branch_now(&**host, asked.issue);
        let (start, note) = cli_start(
            &**host,
            project,
            &task.dir,
            task.mode,
            pick,
            named,
            thread.id,
            prompt.text,
        )?;
        task.note = note;
        follow::start(slot, self, host, task, start, prompt.told)
    }

    /// Let Argus's own agent do the work, in the conversation it has of the issue or in a new one.
    fn run_own(
        self: &Arc<Shared>,
        host: &Arc<dyn Host>,
        slot: Slot,
        project: ProjectInfo,
        asked: Question,
        mut task: Task,
    ) -> Result<()> {
        let pick = task.ran.pick.clone();
        // With a model of this computer it has one of its own, and the thread that Codex has of the
        // issue stays Codex's.
        let mut thread = asked.issue.threads.get(&pick.by()).cloned().unwrap_or_default();
        if !thread.id.as_deref().is_some_and(|id| host.goes_on(id, &pick)) {
            thread = Default::default();
        }
        let brief = thread_brief(&**host, &slot, &project, &asked, thread.told.as_ref())?;
        let reads = thread.told.is_some();
        let said = task.talk.said(thread.seen, reads.then_some(pick.by()));
        let asked = Question {
            brief: brief.as_ref().and_then(|brief| brief.text.as_deref()),
            said: &said,
            ..asked
        };
        let mut prompt = prompt::build(&asked, &thread);
        prompt.told.no_code = brief.as_ref().is_some_and(|brief| !brief.whole);
        if let Some(block) = &task.block {
            prompt.text = prompt::with_team(&prompt.text, &block.sent);
        } else if let Some(skills) = skills(&**host, &project, &asked, !reads, true) {
            prompt.text = prompt::with_skills(&prompt.text, &skills);
        }
        check_length(&prompt.text)?;
        task.dir = self.place(&**host, &slot, &project, asked.issue, task.mode)?;
        task.run.branch = self.branch_now(&**host, asked.issue);
        let ask = WorkAsk {
            pick,
            prompt: prompt.text,
            thread: thread.id,
            limit: own::LIMIT,
            cancel: Arc::default(),
        };
        own::start(slot, self, host, task, project, ask, prompt.told)
    }

    /// Put the whole talk to an API, which keeps nothing of it.
    fn ask_api(
        self: &Arc<Shared>,
        host: &Arc<dyn Host>,
        slot: Slot,
        project: &ProjectInfo,
        asked: Question,
        mut task: Task,
    ) -> Result<()> {
        let said = task.talk.said(0, None);
        let brief = kept_brief(&**host, &slot, project, &asked, !said.is_empty())?;
        let skills = skills(&**host, project, &asked, said.is_empty(), true);
        let mut prompt = prompt::build_whole(&Question {
            brief: brief.as_deref(),
            said: &said,
            ..asked
        });
        if let Some(block) = &task.block {
            prompt = prompt::with_team(&prompt, &block.sent);
        } else if let Some(skills) = skills {
            prompt = prompt::with_skills(&prompt, &skills);
        }
        check_length(&prompt)?;
        task.dir = self.place(&**host, &slot, project, asked.issue, task.mode)?;
        task.run.branch = self.branch_now(&**host, asked.issue);
        let question = ApiAsk {
            pick: task.ran.pick.clone(),
            project_id: project.id.clone(),
            root: task.dir.clone(),
            instructions: prompt::INSTRUCTIONS.to_string(),
            prompt,
            cache_key: format!("argus-issue-{}", task.issue),
            cancel: Arc::default(),
        };
        ask::start(slot, self, host, task, question)
    }

    /// The branch of the issue's worktree once [`Shared::place`] has run, which makes
    /// the worktree of a first work run and names its branch.
    fn branch_now(&self, host: &dyn Host, issue: &Issue) -> String {
        if issue.worktree.is_some() {
            return team::branch_of(issue);
        }
        let now = Rows(host.store()).issue(&issue.id);
        now.map(|issue| team::branch_of(&issue)).unwrap_or_default()
    }

    /// The folder of a run: the issue's worktree, made now for the first work,
    /// or the project's folder for a run that only reads and has no worktree,
    /// as none was made yet or it was removed once the work was merged.
    fn place(&self, host: &dyn Host, slot: &Slot, project: &ProjectInfo, issue: &Issue, mode: Mode) -> Result<PathBuf> {
        if mode == Mode::Work && !project.git {
            // The page of the issue says the same before the click, with the buttons.
            match setup::ground(&project.root, host.home().as_deref()) {
                Ground::Plain { inside } if !inside.is_empty() => {
                    let names: Vec<&str> = inside.iter().map(|one| one.name.as_str()).collect();
                    bail!(
                        "{} is not a git repository. It holds the repositories {}: choose the one this issue is for, \
                         on its page",
                        project.name,
                        names.join(", ")
                    );
                }
                Ground::Shut(why) => bail!("nobody can work in {}: {why}", project.name),
                _ => bail!(
                    "{} is not a git repository yet, and work needs one for its branch: make the folder one on the page \
                     of this issue, or choose the folder that has it",
                    project.name
                ),
            }
        }
        let there = folder(project, issue);
        if mode != Mode::Work && there == project.root {
            return Ok(there);
        }
        if let Some(path) = &issue.worktree {
            // Looked at again: the folder may be gone, or be something else by now.
            let found = checkout::worktree_of(project, &host.data_dir(), path)?;
            if mode == Mode::Work && found.canonicalize().ok() == project.root.canonicalize().ok() {
                bail!(
                    "{path} is the main folder of {}, clear the worktree of the issue to get a new one for the work",
                    project.name
                );
            }
            return Ok(found);
        }
        slot.note("Making the worktree");
        let made = checkout::add_worktree(
            project,
            &host.data_dir(),
            &issue.number.to_string(),
            &issue.title,
            &issue.branch,
        )?;
        self.change_issue(host, &issue.id, |_, issue| {
            issue.branch.clone_from(&made.branch);
            issue.worktree = Some(made.path.to_string_lossy().into_owned());
            issue.updated_at = host.now();
            Ok(())
        })?;
        Ok(made.path)
    }
}
