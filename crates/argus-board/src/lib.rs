//! The issue board (desktop/DESIGN.md sections 8 and 11): issues and contexts of
//! a project, and the runs that discuss, plan and work on an issue, each by the
//! model its route names. [`Board::handle`] answers the `board…` endpoints.
//!
//! | Part | What it does |
//! |---|---|
//! | `model`, `rows` | what is stored, and the checks on what a caller sends |
//! | `tasks` | the tasks of a plan: read from its last section, written for the work |
//! | `start`, `route` | a run begins: which model, what it is told, where it works; the queue that sends the tasks of an approved plan one by one |
//! | `refine` | one task rewritten by a model after the developer's ideas, outside the conversation |
//! | `prompt`, `quote`, `talk` | what a model is told; the conversation, whoever answers |
//! | `run`, `job`, `steps` | the table of runs; one run, its rows and its result |
//! | `follow`, `cli`, `codex`, `claude`, `permissions`, `events` | a run of a CLI: its process and what it prints |
//! | `ask` | a run over an API that only reads |
//! | `own` | a run of Argus's own agent, which works over an API and changes files |
//! | `chats` | chats with that agent and an open-weight model, which need no Codex |
//! | `visit` | a turn of an agent for a team's workspace, beside which nobody sits: what it can reach, and what came of it |
//! | `walls` | a command of Argus's own agent: what it reaches, and how it ends |
//! | `after` | what the work of an issue has come to: changes, conflicts, pull request, review, recording |
//! | `team` | what a team's workspace gives a turn, and what it is told of the runs |
//!
//! Nothing is logged but ids, modes, durations and exit codes.

mod after;
mod ask;
mod chats;
mod claude;
mod cli;
mod codex;
mod events;
mod follow;
mod ground;
mod job;
mod model;
mod own;
mod permissions;
mod prompt;
mod quote;
mod refine;
mod route;
mod rows;
mod run;
mod start;
mod steps;
mod talk;
mod tasks;
mod team;
mod visit;
mod walls;

use after::Afters;
pub use after::{Recording, Reviewed, Work};
use anyhow::{anyhow, bail, Result};
use argus_memory::forget_episodes;
use argus_projects::checkout;
pub use argus_projects::{Call, ProjectInfo};
use argus_providers::{Answer, ApiAsk, Heard, ProviderId, Providers, Tokens, Use, Worked};
use argus_store::GraphStore;
pub use chats::ChatsAsk;
use chats::Known;
pub use cli::There;
pub use events::step_there;
use model::{default_columns, shown_in, Column, Context, Fields, Issue, Queue, QueueState, Status};
pub use own::{OwnTurn, OwnVisit};
pub use prompt::{is_board_prompt, message_in};
use route::Names;
use rows::{new_id, Rows};
use run::{Runs, Shown};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use talk::Talks;
pub use talk::{Item, Kind};
pub use team::{TeamAgent, TeamAsk, TeamBlock, TeamEvent, TeamRun, TeamTask, FOR_THE_TEAM, TEAM_MAX, TEAM_NOTE_MAX};

pub use visit::closed::closed_paths;
pub use visit::{Unfit, Visit, VisitEnd, Visited};
pub use walls::{end_commands, RanEnd, WallRun, Walls};

/// What the board needs of the daemon.
pub trait Host: Send + Sync + 'static {
    /// The daemon's own database.
    fn store(&self) -> &dyn GraphStore;
    fn projects(&self) -> Vec<ProjectInfo>;
    /// Where the worktrees of issues go (`<data dir>/worktrees`).
    fn data_dir(&self) -> PathBuf;
    /// Unix seconds.
    fn now(&self) -> i64;
    /// The Codex CLI, as the board names it; `None` when it is not installed.
    fn codex(&self) -> Option<PathBuf> {
        argus_core::programs::find_codex()
    }
    /// The folder with Codex's settings.
    fn codex_home(&self) -> PathBuf;
    /// The user's home folder, which is closed to a turn for a workspace.
    fn home(&self) -> Option<PathBuf> {
        std::env::home_dir()
    }
    /// The skills of this computer that fit `text`, in the form they stand in behind a message.
    /// `first`: the conversation begins with it. `whole`: the model cannot open their files, so
    /// the best one comes with its text.
    fn skills(&self, _folder: &Path, _text: &str, _first: bool, _whole: bool) -> Option<String> {
        None
    }
    /// Which model does the work, and how to reach it.
    fn providers(&self) -> &Providers;
    /// Keep the project `id` as it is listed now, also when its folder becomes a repository.
    fn keep_project(&self, _id: &str) {}
    /// Somebody notes work for the project `id` now: it is one of theirs from here on, also when
    /// they had removed it.
    fn open_project(&self, id: &str) {
        self.keep_project(id);
    }
    /// The projects the user removed: what was noted for them is not among that of all projects.
    fn removed_projects(&self) -> Vec<String> {
        Vec::new()
    }
    /// The name the user gave the project `id`, "" without one.
    fn project_name_given(&self, _id: &str) -> String {
        String::new()
    }
    /// The project over the folder `root`, made when there is none; `name` is for one that
    /// nobody has named yet.
    fn project_over(&self, root: &Path, _name: &str) -> Result<ProjectInfo> {
        let all = self.projects();
        let found = all.into_iter().find(|p| p.root == root);
        found.ok_or_else(|| anyhow!("{} is no project", root.display()))
    }
    /// Another project has taken the place of `id`: forget what the user stored of it.
    fn retire_project(&self, _id: &str) {}
    /// Look at the folders of the projects anew when they are asked for next.
    fn look_again(&self) {}
    /// Start the index of the project in `root`, unless there is one or the user
    /// does not want it. It goes on beside the caller.
    fn prepare(&self, _root: &Path) {}
    /// Whether the first index of `project` still runs, so that no graph can say
    /// anything about `root`, the folder the work is in.
    fn indexing(&self, _project: &ProjectInfo, _root: &Path) -> bool {
        false
    }
    /// What Argus knows about new work, for the front of a conversation.
    fn brief(&self, ask: &BriefAsk) -> Brief;
    /// Whether Codex is set up to start graph tools itself, as a program. It
    /// cannot be told where this daemon's are then.
    fn codex_starts_graph_tools(&self) -> bool {
        false
    }
    /// Settings for a Codex the board starts, as keys and values of its config:
    /// this daemon's address where Codex's own settings name none, and the
    /// compaction limit where they have none. The board leaves that one out where
    /// Codex goes by one of the project's own.
    fn codex_options(&self) -> Vec<(String, Value)>;
    /// Whether Codex's settings have a model answer its questions in place of the user.
    fn codex_model_reviews(&self) -> bool;
    /// Why Codex's requests do not go through Argus, in one sentence; `None`
    /// when they do.
    fn codex_elsewhere(&self) -> Option<String>;
    /// What Argus counted for the Codex thread `thread` until now, with its compactions and
    /// its agents. Nothing when Codex's requests do not go through Argus.
    fn counted(&self, _thread: &str) -> Tokens {
        Tokens::default()
    }
    /// Where a CLI finds the graph tools; `None` when the daemon cannot be
    /// reached from this machine.
    fn mcp_url(&self) -> Option<String>;
    /// Put one question to a model over an API; returns when it has answered.
    fn ask(&self, ask: ApiAsk, hear: &mut dyn FnMut(Heard)) -> Result<Answer>;
    /// Let Argus's own agent do a turn; returns when it is over. `hear` gets what it says and does.
    fn work(&self, turn: &OwnTurn, hear: &mut dyn FnMut(Heard)) -> Worked;
    /// Whether that agent can go on in the conversation `thread` with the model of `pick`. Else
    /// it is told everything from the beginning, in a new one.
    fn goes_on(&self, thread: &str, pick: &Use) -> bool;
    /// Tokens of the last request in that conversation, when that is known.
    fn size_of(&self, _thread: &str) -> Option<u64> {
        None
    }
    /// The GitHub CLI; `None` when it is not installed.
    fn gh(&self) -> Option<PathBuf> {
        argus_core::programs::find_program("gh")
    }
    /// The newest review of the Reviewer that is about `work`: its pull request,
    /// its worktree or its branch.
    fn review(&self, _work: &Work) -> Option<Reviewed> {
        None
    }
    /// The newest flame-graph recording of the repository of `project`.
    fn recording(&self, _project: &ProjectInfo) -> Option<Recording> {
        None
    }
    /// What the team's workspace of the project has for the turn that is being
    /// built: who is there and what they work on the first time, later what is new
    /// since [`TeamAsk::last_seq`]. `None` without a workspace, when its user does
    /// not want agents to read it, and when there is nothing new.
    ///
    /// Asked once for each turn the user started, a task of an approved plan
    /// included, on the thread that starts the run: it must answer from what it
    /// has, at once. It only reads: a run that is not started after all never
    /// shows the block to a model, and the next turn asks from the same place.
    /// What it answers is kept with the conversation, and an old turn is never
    /// asked for again.
    fn team_block(&self, _ask: &TeamAsk) -> Option<TeamBlock> {
        None
    }
    /// A run started, a task of a plan was done, or a run ended. Called on a
    /// thread of the run, before the run shows as ended: it must not wait for
    /// anything, and must not call the board.
    fn team_event(&self, _event: &TeamEvent) {}
}

/// What Argus knows about new work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Brief {
    /// `None` when that is nothing.
    pub text: Option<String>,
    /// The graph was ready, so the code and the facts were looked up.
    pub whole: bool,
}

/// The work a brief is for.
pub struct BriefAsk<'a> {
    pub project: &'a ProjectInfo,
    /// The folder the work is in: the project's, or the issue's worktree.
    pub root: &'a Path,
    /// Title and text of the issue and its contexts; first of all what is asked
    /// now, when the conversation had begun without a whole brief.
    pub text: &'a str,
    /// The ids of the contexts.
    pub contexts: &'a [String],
    /// The issue: what was done for it is in its conversation already.
    pub skip: &'a str,
}

/// The board and its runs. One per daemon; dropping it ends the runs.
#[derive(Default)]
pub struct Board {
    shared: Arc<Shared>,
}

/// What the board shares with the threads of its runs.
struct Shared {
    /// Held while records are read and written back. It is taken before the
    /// lock of `runs`, never the other way round, and never while a process is
    /// started or waited for.
    writes: Mutex<()>,
    runs: Runs,
    talks: Talks,
    afters: Afters,
    known: Known,
    /// Names this board among all that ever wrote to the database: a queue says which
    /// one runs it.
    engine: String,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared {
            writes: Mutex::default(),
            runs: Runs::default(),
            talks: Talks::default(),
            afters: Afters::default(),
            known: Known::default(),
            engine: new_id("engine"),
        }
    }
}

/// A poisoned lock only means another thread panicked; the data is still whole.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The position behind the last issue of a kind, which is behind the last one of each
/// of its columns. `issues`: of all projects, as the board of a folder has those of the
/// projects in it too.
fn end_of(issues: &[Issue], kind: Status) -> f64 {
    issues
        .iter()
        .filter(|i| i.status == kind)
        .map(|i| i.position)
        .fold(0.0, f64::max)
        + 1.0
}

/// Move an issue to the end of `kind`, as Argus does by itself when work starts or a plan
/// is saved. It leaves a column of its own only when that one is of another kind.
fn move_to(rows: &Rows, issue: &mut Issue, kind: Status) -> Result<()> {
    if !issue.column.is_empty() {
        let columns = rows.columns(&issue.project_id)?;
        if !columns.iter().any(|c| c.id == issue.column && c.kind == kind) {
            issue.column.clear();
        }
    }
    issue.status = kind;
    issue.position = end_of(&rows.issues("")?, kind);
    Ok(())
}

/// The column `id` of a project, for an issue that is put into it.
/// The column an issue without one of its own stood in under `before`, when `after`
/// still has that column and would show the issue in another one. An issue that stood
/// in the first column only because no column had its status is left to that rule.
fn stays_in<'a>(before: &[Column], after: &'a [Column], issue: &Issue) -> Option<&'a Column> {
    let was = before.get(shown_in(before, issue))?;
    if was.kind != issue.status {
        return None;
    }
    let at = after.iter().position(|c| c.id == was.id)?;
    (shown_in(after, issue) != at).then(|| &after[at])
}

fn column_of(rows: &Rows, project_id: &str, id: &str) -> Result<Column> {
    let columns = rows.columns(project_id)?;
    let found = columns.into_iter().find(|c| c.id == id);
    found.ok_or_else(|| anyhow!("no such column: {id}"))
}

impl Shared {
    /// Read the issue `id`, change it and store it, as one step.
    fn change_issue(
        &self,
        host: &dyn Host,
        id: &str,
        change: impl FnOnce(&Rows, &mut Issue) -> Result<()>,
    ) -> Result<Issue> {
        let _writes = lock(&self.writes);
        let rows = Rows(host.store());
        let mut issue = rows.issue(id)?;
        change(&rows, &mut issue)?;
        rows.put_issue(&issue)?;
        Ok(issue)
    }

    /// The issue `id` as `read` gives it, with its run. The run is looked at
    /// first: what a run stores is stored before it shows as ended, so an ended
    /// run never comes with an issue that lacks its result.
    fn answer(&self, host: &dyn Host, id: &str, read: impl FnOnce() -> Result<Issue>) -> Result<Value> {
        let run = self.runs.shown(id);
        Ok(issue_json(&Names::of(host), &read()?, &run, &self.engine))
    }
}

/// The queue of an issue as the API shows it. One that is on for another engine was cut
/// off: runs are in memory, so nothing of it goes on, and it shows as stopped. So does one
/// of this engine whose issue has no run (`running`): its run ended and could not store
/// that, and the developer must be able to go on.
fn queue_json(queue: &Queue, engine: &str, running: bool) -> Value {
    let on = queue.state == QueueState::On;
    let (state, why) = match on {
        true if queue.engine != engine => (QueueState::Stopped, job::RESTARTED),
        true if !running => (QueueState::Stopped, ""),
        _ => (queue.state, queue.why.as_str()),
    };
    json!({ "state": state, "at": queue.at, "why": why })
}

fn project(host: &dyn Host, id: &str) -> Result<ProjectInfo> {
    host.projects()
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| anyhow!("no such project: {id}"))
}

/// The worktree a caller sent, as the project knows it.
fn checked_worktree(host: &dyn Host, project_id: &str, sent: Option<&str>) -> Result<Option<String>> {
    let Some(path) = sent else {
        return Ok(None);
    };
    let found = checkout::worktree_of(&project(host, project_id)?, &host.data_dir(), path)?;
    Ok(Some(found.to_string_lossy().into_owned()))
}

/// Refuse contexts that do not exist or are another project's.
fn check_contexts(rows: &Rows, project_id: &str, ids: &[String]) -> Result<()> {
    for id in ids {
        if rows.context(id)?.project_id != project_id {
            bail!("the context {id} belongs to another project");
        }
    }
    Ok(())
}

/// `session_id` is Codex's thread: the app shows its trace for an issue from
/// before the conversation was kept.
///
/// `queue` is there once the plan was approved, and absent before: an issue without one
/// has the keys of 0.6.0. `engine` names the board that answers.
fn issue_json(names: &Names, issue: &Issue, run: &Shown, engine: &str) -> Value {
    let codex = issue.threads.get(&ProviderId::Codex).and_then(|t| t.id.as_ref());
    let mut shown = json!({
        "id": issue.id, "project_id": issue.project_id, "number": issue.number, "title": issue.title,
        "body": issue.body, "status": issue.status, "position": issue.position, "contexts": issue.contexts,
        "branch": issue.branch, "worktree": issue.worktree, "session_id": codex, "plan": issue.plan,
        "created_at": issue.created_at, "updated_at": issue.updated_at, "run": run,
        "use": issue.pick, "routes": route::all(names, issue),
        "column": issue.column, "service": issue.service, "tasks": issue.tasks,
        "repository": issue.repository,
    });
    if let Some(queue) = &issue.queue {
        shown["queue"] = queue_json(queue, engine, run.state == run::State::Running);
    }
    shown
}

fn context_json(c: &Context) -> Value {
    json!({
        "id": c.id, "project_id": c.project_id, "title": c.title, "body": c.body, "branch": c.branch,
        "worktree": c.worktree, "created_at": c.created_at, "updated_at": c.updated_at,
    })
}

impl Board {
    pub fn new() -> Board {
        Board::default()
    }

    /// True when `path` (after `/argus/api/`) is the board's.
    pub fn handles(path: &str) -> bool {
        path == "board" || path.starts_with("board/")
    }

    /// End every run and let no other start, for a daemon about to exit.
    /// Returns once they are over: at once without any, and within 5 s, which
    /// is what launchd gives a job it stops.
    pub fn close(&self) {
        self.shared.runs.close();
    }

    /// Bring home the issues and contexts of projects that are listed under another id now.
    /// `formerly` leads from the ids they had to those they have. How many issues went.
    pub fn gather(&self, host: &dyn Host, formerly: &HashMap<String, String>) -> Result<usize> {
        self.shared.gather_chats(host, formerly)?;
        self.shared.gather(host, formerly)
    }

    /// Whether a model works on an issue or in a chat of one of `projects` right now.
    pub fn works_for(&self, host: &dyn Host, projects: &[String]) -> Result<bool> {
        let issues = Rows(host.store()).issues("")?;
        let mut of_them = issues.iter().filter(|i| projects.contains(&i.project_id));
        Ok(of_them.any(|i| self.shared.runs.running(&i.id)) || self.shared.chats_work_for(host, projects)?)
    }

    /// Whether a run changes files in the worktree `dir` right now. One that plans
    /// or answers only reads there.
    pub fn works_in(&self, dir: &Path) -> bool {
        self.shared.runs.work_in(dir)
    }

    /// Answer one call. An error is the caller's (the daemon answers 400).
    pub fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        match (call.method, &path[1..]) {
            ("GET", []) => self.list(&**host, call.param("project").as_deref().unwrap_or("")),
            ("POST", ["issues"]) => self.create_issue(&**host, call.body),
            ("POST", ["issues", id]) => self.update_issue(&**host, id, call.body),
            ("DELETE", ["issues", id]) => self.delete_issue(&**host, id),
            ("POST", ["issues", id, "run"]) => self.shared.run(host, id, call),
            ("POST", ["issues", id, "refine"]) => self.shared.refine(host, id, call),
            ("DELETE", ["issues", id, "refine"]) => {
                Rows(host.store()).issue(id)?;
                self.shared.runs.refine_drop(id);
                Ok(json!({ "deleted": true }))
            }
            ("GET", ["issues", id, "place"]) => self.shared.place_of(&**host, id),
            ("POST", ["issues", id, "place"]) => {
                call.only_local()?;
                self.shared.settle_by_hand(host, id, call.body)
            }
            ("POST", ["issues", id, "stop"]) => {
                self.shared.runs.stop(id);
                self.answer(&**host, id, || Rows(host.store()).issue(id))
            }
            ("GET", ["issues", id, "items"]) => self.items(&**host, id, call.param("after")),
            ("GET", ["issues", id, "after"]) => {
                // GitHub is asked for the user alone, not for a caller on another machine.
                let remote = call.param("remote").is_some_and(|v| v != "0" && v != "false");
                let at_work = |dir: &Path| self.shared.runs.work_in(dir);
                self.shared.afters.of(&**host, id, remote && call.local, &at_work)
            }
            // The app has no PUT of its own: a POST replaces the list as well.
            ("PUT" | "POST", ["columns"]) => {
                self.put_columns(&**host, call.param("project").as_deref().unwrap_or(""), call.body)
            }
            ("POST", ["contexts"]) => self.create_context(&**host, call.body),
            ("POST", ["contexts", id]) => self.update_context(&**host, id, call.body),
            ("DELETE", ["contexts", id]) => self.delete_context(&**host, id),
            _ => bail!("no such endpoint"),
        }
    }

    fn answer(&self, host: &dyn Host, id: &str, read: impl FnOnce() -> Result<Issue>) -> Result<Value> {
        self.shared.answer(host, id, read)
    }

    /// The issue and the rows of its conversation after `after`, with those
    /// before it that changed since; and, while there is one, the task of it that a
    /// model rewrites or has rewritten, as `refine`.
    fn items(&self, host: &dyn Host, id: &str, after: Option<String>) -> Result<Value> {
        let after = after.map(|n| n.parse::<i64>()).transpose();
        let after = after.map_err(|_| anyhow!("`after` must be a number"))?;
        let issue = self.answer(host, id, || Rows(host.store()).issue(id))?;
        let talk = self.shared.talks.of(host, id)?;
        let items: Vec<Value> = talk.rows(after).iter().map(talk::shown).collect();
        let mut answer = json!({ "issue": issue, "items": items });
        if let Some(refine) = self.shared.runs.refine_of(id) {
            answer["refine"] = json!(refine);
        }
        Ok(answer)
    }

    /// The issues and contexts of one project or ("") of all, issues in the
    /// order of the board, and the columns of that project's board. All projects
    /// together have the six columns of the kinds.
    fn list(&self, host: &dyn Host, project_id: &str) -> Result<Value> {
        // The runs first, as in `answer`.
        let runs = self.shared.runs.all_shown();
        let rows = Rows(host.store());
        let (mut issues, mut contexts) = (rows.issues(project_id)?, rows.contexts(project_id)?);
        if project_id.is_empty() && !(issues.is_empty() && contexts.is_empty()) {
            let removed = host.removed_projects();
            issues.retain(|issue| !removed.contains(&issue.project_id));
            contexts.retain(|context| !removed.contains(&context.project_id));
        }
        let columns = match project_id {
            "" => default_columns(),
            project_id => rows.columns(project_id)?,
        };
        // Asked often while a model works: the projects are looked at only when
        // there is nothing to show.
        if !project_id.is_empty() && issues.is_empty() && contexts.is_empty() {
            project(host, project_id)?;
        }
        let at = |i: &Issue| shown_in(&columns, i);
        issues.sort_by(|a, b| {
            (&a.project_id, at(a))
                .cmp(&(&b.project_id, at(b)))
                .then(a.position.total_cmp(&b.position))
                .then(a.number.cmp(&b.number))
        });
        let (none, names) = (Shown::default(), Names::of(host));
        let engine = &self.shared.engine;
        let shown = |i: &Issue| issue_json(&names, i, runs.get(&i.id).unwrap_or(&none), engine);
        Ok(json!({
            "issues": issues.iter().map(shown).collect::<Vec<_>>(),
            "contexts": contexts.iter().map(context_json).collect::<Vec<_>>(),
            "codex": { "path": host.codex() },
            "columns": columns,
        }))
    }

    /// Replace the columns of a project's board. An issue of a column that is gone
    /// keeps its status and stands in the first column of it from then on; one whose
    /// column is of another kind now has that kind as its status.
    fn put_columns(&self, host: &dyn Host, project_id: &str, body: &Value) -> Result<Value> {
        if project_id.is_empty() {
            bail!("`project` is required: columns belong to the board of one project");
        }
        let project = project(host, project_id)?;
        let f = Fields::of(body)?;
        let _writes = lock(&self.shared.writes);
        let rows = Rows(host.store());
        let before = rows.columns(&project.id)?;
        let mut columns = f.columns(&before)?;
        for column in columns.iter_mut().filter(|c| c.id.is_empty()) {
            column.id = new_id("column");
        }
        let now = host.now();
        let mut moved = Vec::new();
        for mut issue in rows.issues(&project.id)? {
            match columns.iter().find(|c| c.id == issue.column) {
                // An issue without a column of its own stands where its status puts it.
                // When the new list would show it elsewhere and the column it stood in
                // is still there, that column becomes its own and it stays.
                _ if issue.column.is_empty() => match stays_in(&before, &columns, &issue) {
                    Some(column) => (issue.status, issue.column) = (column.kind, column.id.clone()),
                    None => continue,
                },
                Some(column) if column.kind == issue.status => continue,
                Some(column) => issue.status = column.kind,
                None => issue.column.clear(),
            }
            issue.updated_at = now;
            moved.push(issue);
        }
        rows.put_columns(&project.id, &columns, &moved, now)?;
        Ok(json!({ "columns": columns }))
    }

    fn create_issue(&self, host: &dyn Host, body: &Value) -> Result<Value> {
        let f = Fields::of(body)?;
        let project = project(
            host,
            f.project_id()?.ok_or_else(|| anyhow!("`project_id` is required"))?,
        )?;
        let now = host.now();
        let column = f.column()?.unwrap_or("");
        let mut issue = Issue {
            id: new_id("issue"),
            title: f.new_title()?,
            body: f.long("body")?.unwrap_or_default(),
            status: f.status()?.unwrap_or_default(),
            service: f.service()?.unwrap_or_default(),
            tasks: f.tasks()?.unwrap_or_default(),
            contexts: f.contexts()?.unwrap_or_default(),
            branch: f.branch()?.unwrap_or_default(),
            worktree: checked_worktree(host, &project.id, f.worktree()?.flatten())?,
            project_id: project.id,
            created_at: now,
            updated_at: now,
            ..Issue::default()
        };
        {
            let _writes = lock(&self.shared.writes);
            let rows = Rows(host.store());
            check_contexts(&rows, &issue.project_id, &issue.contexts)?;
            if !column.is_empty() {
                // The column says the status, whatever was sent beside it.
                issue.status = column_of(&rows, &issue.project_id, column)?.kind;
                issue.column = column.to_string();
            }
            let others = rows.issues(&issue.project_id)?;
            issue.position = end_of(&rows.issues("")?, issue.status);
            rows.add_issue(&mut issue, &others)?;
        }
        host.open_project(&issue.project_id);
        // Its first run finds the graph ready then, or almost.
        host.prepare(&project.root);
        // Without the lock: the name of a project can take git a while.
        Ok(issue_json(
            &Names::of(host),
            &issue,
            &Shown::default(),
            &self.shared.engine,
        ))
    }

    fn update_issue(&self, host: &dyn Host, id: &str, body: &Value) -> Result<Value> {
        let f = Fields::of(body)?;
        let before = Rows(host.store()).issue(id)?;
        let (works_in, project_id) = (before.works_in().to_string(), before.project_id);
        f.stays_in(&project_id)?;
        let (title, text, plan) = (f.title()?, f.long("body")?, f.long("plan")?);
        let (status, position, contexts) = (f.status()?, f.position()?, f.contexts()?);
        let (branch, pick) = (f.branch()?, f.pick()?);
        let (column, service, tasks) = (f.column()?, f.service()?, f.tasks()?);
        let worktree = match f.worktree()? {
            Some(sent) => Some(checked_worktree(host, &works_in, sent)?),
            None => None,
        };
        let change = |rows: &Rows, issue: &mut Issue| {
            if let Some(contexts) = contexts {
                check_contexts(rows, &project_id, &contexts)?;
                issue.contexts = contexts;
            }
            // A column says the status, whatever was sent beside it. A status alone is
            // what an app from before the columns sends: the issue goes to the first
            // column of it.
            let place = match column {
                Some("") => Some((status.unwrap_or(issue.status), String::new())),
                Some(id) => Some((column_of(rows, &project_id, id)?.kind, id.to_string())),
                None => status.map(|status| (status, String::new())),
            };
            if let Some((status, column)) = place {
                let moved = status != issue.status || column != issue.column;
                (issue.status, issue.column) = (status, column);
                if moved && position.is_none() {
                    issue.position = end_of(&rows.issues("")?, status);
                }
            }
            if let Some(position) = position {
                issue.position = position;
            }
            if let Some(title) = title {
                issue.title = title;
            }
            if let Some(text) = text {
                issue.body = text;
            }
            let mut listed = tasks.is_some();
            let listed_before = issue.queue.is_some().then(|| issue.tasks.clone());
            if let Some(plan) = plan {
                // The tasks are the ones the plan names: a plan changed by hand is read
                // again, unless the tasks come with it.
                if tasks.is_none() && plan != issue.plan {
                    issue.tasks = tasks::read_again(&plan, &issue.plan, &issue.tasks);
                    listed = true;
                }
                issue.plan = plan;
            }
            if let Some(branch) = branch {
                issue.branch = branch;
            }
            if let Some(worktree) = worktree {
                issue.worktree = worktree;
            }
            if let Some(pick) = pick {
                issue.pick = pick;
            }
            if let Some(service) = service {
                // It may be a part of another repository in the folder: the one it is in is
                // looked for when work starts.
                if service != issue.service && issue.worktree.is_none() {
                    issue.repository.clear();
                }
                issue.service = service;
            }
            if let Some(tasks) = tasks {
                issue.tasks = tasks;
            }
            if let (true, Some(queue)) = (listed, &mut issue.queue) {
                let listed_before = listed_before.unwrap_or_default();
                // The run of a task finds its task again by the title: a task that is
                // worded anew or taken away while it is worked on would not be ticked at
                // the end, and would be sent a second time.
                let runs = queue.state == QueueState::On && queue.engine == self.shared.engine;
                let at_work = queue.at.filter(|_| runs && self.shared.runs.running(id));
                if let Some((at, task)) = at_work.and_then(|at| Some((at, listed_before.get(at)?))) {
                    if !issue.tasks.iter().any(|now| now.title == task.title) {
                        bail!(
                            "task {} is being worked on: change its title when it has ended, or stop the run first",
                            at + 1
                        );
                    }
                }
                // A queue that waits points at the next task of the list as it is now,
                // and one that runs at its task, wherever that stands now.
                queue.keep_at(&listed_before, &issue.tasks);
                queue.follow(&issue.tasks, &self.shared.engine);
            }
            issue.updated_at = host.now();
            Ok(())
        };
        self.answer(host, id, || {
            let issue = self.shared.change_issue(host, id, change)?;
            let now = issue.works_in();
            if now != works_in {
                self.shared
                    .moved(host, std::slice::from_ref(&issue), &works_in, now, false);
            }
            Ok(issue)
        })
    }

    /// Delete an issue, its conversation and what was remembered of its runs. Its
    /// worktree, branch and the threads of the CLIs stay.
    fn delete_issue(&self, host: &dyn Host, id: &str) -> Result<Value> {
        let _writes = lock(&self.shared.writes);
        let rows = Rows(host.store());
        let issue = rows.issue(id)?;
        if self.shared.runs.running(id) {
            bail!("a model works on this issue, stop the run first");
        }
        for project in HashSet::from([issue.works_in(), &issue.project_id]) {
            forget_episodes(host.store(), project, id)?;
        }
        rows.delete_issue(id)?;
        self.shared.runs.forget(id);
        self.shared.runs.refine_drop(id);
        self.shared.talks.forget(id);
        self.shared.afters.forget(id);
        Ok(json!({ "deleted": true }))
    }

    fn create_context(&self, host: &dyn Host, body: &Value) -> Result<Value> {
        let f = Fields::of(body)?;
        let project = project(
            host,
            f.project_id()?.ok_or_else(|| anyhow!("`project_id` is required"))?,
        )?;
        let now = host.now();
        let context = Context {
            id: new_id("context"),
            title: f.new_title()?,
            body: f.long("body")?.unwrap_or_default(),
            branch: f.branch()?.unwrap_or_default(),
            worktree: checked_worktree(host, &project.id, f.worktree()?.flatten())?,
            project_id: project.id,
            created_at: now,
            updated_at: now,
        };
        {
            let _writes = lock(&self.shared.writes);
            Rows(host.store()).add_context(&context)?;
        }
        host.open_project(&context.project_id);
        Ok(context_json(&context))
    }

    fn update_context(&self, host: &dyn Host, id: &str, body: &Value) -> Result<Value> {
        let f = Fields::of(body)?;
        let rows = Rows(host.store());
        let project_id = rows.context(id)?.project_id;
        f.stays_in(&project_id)?;
        let (title, text, branch) = (f.title()?, f.long("body")?, f.branch()?);
        let worktree = match f.worktree()? {
            Some(sent) => Some(checked_worktree(host, &project_id, sent)?),
            None => None,
        };
        let _writes = lock(&self.shared.writes);
        let mut c = rows.context(id)?;
        c.title = title.unwrap_or(c.title);
        c.body = text.unwrap_or(c.body);
        c.branch = branch.unwrap_or(c.branch);
        c.worktree = worktree.unwrap_or(c.worktree);
        c.updated_at = host.now();
        rows.replace_context(&c)?;
        Ok(context_json(&c))
    }

    /// Delete a context, also from the issues that link it.
    fn delete_context(&self, host: &dyn Host, id: &str) -> Result<Value> {
        let _writes = lock(&self.shared.writes);
        let rows = Rows(host.store());
        rows.delete_context(&rows.context(id)?, host.now())?;
        Ok(json!({ "deleted": true }))
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.close();
    }
}
