//! A run begins: which model does it, what it is told, and where it works.

use crate::cli::Start;
use crate::job::Task;
use crate::model::{Context, Fields, Issue, Mode, Status, Told};
use crate::prompt::{self, Question};
use crate::route::{route, Names};
use crate::rows::Rows;
use crate::run::Slot;
use crate::talk::Ran;
use crate::{ask, follow, lock, move_to, project, Board, Brief, BriefAsk, Call, Host};
use anyhow::{bail, Result};
use argus_projects::{checkout, ProjectInfo};
use argus_providers::{ApiAsk, ProviderId, Use};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a run waits for the first index of its project.
const INDEX_WAIT: Duration = Duration::from_secs(15);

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

/// The words of a button that was clicked without a message.
fn words(mode: Mode) -> &'static str {
    match mode {
        Mode::Work => "Do the work",
        _ => "Make a plan",
    }
}

/// The folder a run can work in before one is made for it: the issue's
/// worktree while it is there, else the project's.
fn folder(project: &ProjectInfo, issue: &Issue) -> PathBuf {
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
fn own_setting(pick: &mut Use, own: (Option<String>, Option<String>), was_named: bool) -> bool {
    match own {
        (Some(model), _) => pick.model = model,
        (None, Some(effort)) => pick.effort = effort,
        (None, None) => return !was_named,
    }
    true
}

fn check_length(prompt: &str) -> Result<()> {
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

impl Board {
    /// Start a model on an issue. The answer comes once it runs.
    pub(crate) fn run(&self, host: &Arc<dyn Host>, id: &str, call: &Call) -> Result<Value> {
        if !call.local {
            bail!("a run can only be started on the computer Argus runs on");
        }
        let f = Fields::of(call.body)?;
        let mode = f.mode()?;
        let message = f.long("message")?.unwrap_or_default();
        if mode == Mode::Discuss && message.trim().is_empty() {
            bail!("`message` is required, write what you want to ask");
        }
        let rows = Rows(host.store());
        rows.issue(id)?;
        let slot = Slot::take(&self.shared, id, mode, host.now())?;
        // Read after the slot is taken: from here on the issue cannot be deleted.
        let issue = {
            let _writes = lock(&self.shared.writes);
            rows.issue(id)?
        };
        let project = project(&**host, &issue.project_id)?;
        host.prepare(&project.root);
        let notes: Vec<Context> = issue
            .contexts
            .iter()
            .map(|id| rows.context(id))
            .collect::<Result<_>>()?;
        let route = route(&Names::of(&**host), &issue, mode);
        let (label, provider, why) = (route.label.clone(), route.provider.clone(), route.why.clone());
        let pick = route.usable()?;
        slot.uses(&pick);
        let asked = Question {
            issue: &issue,
            notes: &notes,
            mode,
            message: message.trim(),
            brief: None,
            said: &[],
        };
        let task = Task {
            issue: id.to_string(),
            talk: self.shared.talks.of(&**host, id)?,
            mode,
            asked: match asked.message {
                "" => words(mode).to_string(),
                message => message.to_string(),
            },
            dir: folder(&project, &issue),
            ran: Ran {
                pick,
                label,
                provider,
                why,
            },
            note: None,
        };
        if task.ran.pick.provider.is_cli() {
            self.run_cli(host, slot, &project, asked, task)?;
        } else {
            self.ask_api(host, slot, &project, asked, task)?;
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
        self.answer(&**host, id, || self.shared.change_issue(&**host, id, begin))
    }

    /// Go on in the thread the CLI has of the issue, or begin one.
    fn run_cli(
        &self,
        host: &Arc<dyn Host>,
        slot: Slot,
        project: &ProjectInfo,
        asked: Question,
        mut task: Task,
    ) -> Result<()> {
        // What the Board shows stays in `task`, and what the CLI is told is this one.
        let mut pick = task.ran.pick.clone();
        let cli = host.providers().cli(pick.provider)?;
        let mut thread = asked.issue.threads.get(&pick.provider).cloned().unwrap_or_default();
        let codex = pick.provider == ProviderId::Codex;
        let version = codex.then(|| host.providers().version(pick.provider)).flatten();
        let mut named = pick.is_named();
        if codex && !named {
            let home = host.codex_home();
            let trusted = argus_projects::trusts(&home, &task.dir) == Some(true);
            let own = argus_projects::own_model(&home, trusted.then_some(&*task.dir));
            named = own.0.is_some() || own.1.is_some();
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
        check_length(&prompt.text)?;
        // Last, as it is the only step before the start that changes anything.
        task.dir = self.place(&**host, &slot, project, asked.issue, task.mode)?;
        let mut tells = !codex || !host.codex_starts_graph_tools();
        let mut options = Vec::new();
        if codex {
            options = host.codex_options();
            // Codex goes by the settings of a project that it trusts.
            let trusts = argus_projects::trusts(&host.codex_home(), &task.dir);
            let waits = version.is_none_or(|version| version >= WAITS_FOR_TRUST);
            let counts = trusts.unwrap_or(!waits && task.mode == Mode::Work && thread.id.is_none());
            tells &= !(counts && argus_projects::project_starts_graph_tools(&task.dir));
            if counts && argus_projects::compact_limit(&task.dir).is_some() {
                options.retain(|(key, _)| key != argus_projects::COMPACT_LIMIT);
            }
            // Nobody is there to answer a question, unless a model does. Codex 0.160 sees that
            // itself; 0.180 asks all the same, and each time the answer is no.
            if !host.codex_model_reviews() && !(counts && argus_projects::model_reviews(&task.dir)) {
                options.push(("approval_policy".to_string(), json!("never")));
            }
            let left_out = trusts.is_none() && waits && argus_projects::has_own_settings(&task.dir);
            let left_out = left_out.then(|| LEFT_OUT.to_string());
            task.note = host.codex_elsewhere().or(left_out);
        }
        let start = Start {
            cli,
            version,
            pick,
            named,
            mode: task.mode,
            dir: task.dir.clone(),
            project: project.root.clone(),
            git: project.git,
            repository: match task.mode {
                Mode::Work => checkout::repository(&task.dir),
                _ => None,
            },
            thread: thread.id,
            mcp_url: host.mcp_url().filter(|_| tells),
            options,
            prompt: prompt.text,
        };
        follow::start(slot, &self.shared, host, task, start, prompt.told)
    }

    /// Put the whole talk to an API, which keeps nothing of it.
    fn ask_api(
        &self,
        host: &Arc<dyn Host>,
        slot: Slot,
        project: &ProjectInfo,
        asked: Question,
        mut task: Task,
    ) -> Result<()> {
        let said = task.talk.said(0, None);
        let brief = kept_brief(&**host, &slot, project, &asked, !said.is_empty())?;
        let prompt = prompt::build_whole(&Question {
            brief: brief.as_deref(),
            said: &said,
            ..asked
        });
        check_length(&prompt)?;
        task.dir = self.place(&**host, &slot, project, asked.issue, task.mode)?;
        let question = ApiAsk {
            pick: task.ran.pick.clone(),
            project_id: project.id.clone(),
            root: task.dir.clone(),
            instructions: prompt::INSTRUCTIONS.to_string(),
            prompt,
            cache_key: format!("argus-issue-{}", task.issue),
            cancel: Arc::default(),
        };
        ask::start(slot, &self.shared, host, task, question)
    }

    /// The folder of a run: the issue's worktree, made now for the first work,
    /// or the project's folder for a run that only reads and has no worktree,
    /// as none was made yet or it was removed once the work was merged.
    fn place(&self, host: &dyn Host, slot: &Slot, project: &ProjectInfo, issue: &Issue, mode: Mode) -> Result<PathBuf> {
        if mode == Mode::Work && !project.git {
            // A folder of repositories is not made one: the work belongs to one of them.
            let inside = repositories_in(&project.root);
            if inside.is_empty() {
                bail!(
                    "{} is not a git repository, so there is no worktree to work in: run `git init` there and commit first",
                    project.name
                );
            }
            bail!(
                "{} is not a git repository, so there is no worktree to work in. It holds the {} {}: work on an issue \
                 of the project of one of them",
                project.name,
                if inside.len() == 1 {
                    "repository"
                } else {
                    "repositories"
                },
                inside.join(", ")
            );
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
        self.shared.change_issue(host, &issue.id, |_, issue| {
            issue.branch.clone_from(&made.branch);
            issue.worktree = Some(made.path.to_string_lossy().into_owned());
            issue.updated_at = host.now();
            Ok(())
        })?;
        Ok(made.path)
    }
}

/// The names of the folders directly in `root` that are git repositories, sorted, at
/// most six. Only names are read.
fn repositories_in(root: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().join(".git").exists())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names.truncate(6);
    names
}
