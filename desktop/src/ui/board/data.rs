//! The board's data: `GET board` (every project at once, filtered here, so switching boards needs
//! no request) and every change to an issue or a context.
//!
//! - **Columns.** A board has the columns of its project ([`BoardData::columns`]): asked for with
//!   `GET board?project=<id>` for the project that is shown, on arrival and then once in
//!   [`COLUMNS_EVERY`]; the six kinds for all projects together and for an engine before 0.6.0.
//!   [`shown_in`] is the one rule of which column an issue stands in.
//! - **After the run.** What is known of an issue's work once files were changed
//!   ([`BoardData::after`]), asked for by the rules of `after.rs`.
//!
//! - **Before approval.** Which tasks of a plan go to the run ([`BoardData::choose_task`],
//!   [`BoardData::choose_all_tasks`]), the approval itself ([`BoardData::approve`]: the tasks then
//!   go to the model one by one, and [`BoardData::continue_queue`] goes on after a stop), and
//!   what a model proposes for one task after the user's ideas ([`BoardData::refine`] and what
//!   follows it). A proposal lives in the running engine only; here it is kept per issue as it
//!   arrives with the conversation ([`BoardData::take_refine`]). It names its task by place, so
//!   the title of the task it was asked for is kept beside it: when another title stands at that
//!   place, the proposal is out of date ([`BoardData::refine_out_of_date`]) and is not accepted.
//! - **The tasks are sent as a whole list**, and the engine takes the list as it comes: one that
//!   was made from an older copy would take away a tick the engine set meanwhile. So nothing
//!   outside this file sends a list. A view says what changes ([`TaskChange`]), and the list is
//!   made from the newest issue here at the moment it is sent.
//!
//! A change shows at once and is sent in the background; the daemon's answer replaces the row. A
//! poll that was on its way while something changed is thrown away, so a card never jumps back
//! (`pending.rs`).
//! Titles, texts, plans, tasks and the user's ideas for a task are the user's: never logged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use super::after::{AfterFacts, Ask};
use super::ground::{self, News, Places};
use super::pending::{Pending, not_started};
use super::plan;
use crate::api::board::{
    self, After, BoardContext, BoardResponse, Column, ColumnsResponse, Issue, IssueRun, Placed, PlanTask, Refine,
    Routes, WorkPlace,
};
use crate::api::providers::Use;
use crate::api::{ApiError, Client};
use crate::scope::Scope;
use crate::state::{AppState, RepoTab};
use crate::ui::composer::Unsent;
use crate::ui::projects::data::{Fetch, delete, fetch, fetch_slow, post, post_slow};
use crate::ui::projects::fixtures;
use crate::ui::widgets::{Tone, unix_now};

/// How often the board is asked for while it is shown, and while a model works on an issue.
const EVERY: Duration = Duration::from_secs(4);
const EVERY_RUNNING: Duration = Duration::from_secs(1);
/// While the board is not on the screen and only the sidebar counts its open issues.
const EVERY_COUNT: Duration = Duration::from_secs(15);

/// How often the columns of the shown project's board are asked for: they change only when the
/// user sets them, and what this app saves is kept at once.
const COLUMNS_EVERY: Duration = Duration::from_secs(15);

/// Whether the columns of a project are asked for now: never before, or `since` is long ago.
fn columns_due(since: Option<Duration>) -> bool {
    since.is_none_or(|ago| ago >= COLUMNS_EVERY)
}

/// Whether the columns of a project's board are answered for. `kept`: an answer about this
/// project is here (a call that failed is one too: the six kinds are a board). An engine before
/// 0.6.0 sends no columns with its board and knows no call for a project's own: the six kinds
/// are its answer, at once.
fn columns_answered(kept: bool, engine_has_columns: Option<bool>) -> bool {
    kept || engine_has_columns == Some(false)
}

/// Whether the columns of a project are asked for at once, not at the next turn of the poll:
/// another project was chosen while the board is shown, and nothing is here about its columns.
/// `asked`: the project this was done for last.
fn columns_at_once(chosen: Option<&str>, asked: Option<&str>, kept: bool) -> bool {
    chosen.is_some() && chosen != asked && !kept
}

/// The project whose columns the poll asks for. On Settings > Board it is the project picked on
/// that page, which need not be the chosen one; else the project of the issue whose page is open,
/// else the chosen project.
fn columns_project(
    settings: bool,
    picked: Option<&str>,
    chosen: Option<&str>,
    of_issue: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let picked = picked.filter(|_| settings).map(str::to_string);
    picked.or_else(of_issue).or_else(|| chosen.map(str::to_string))
}

/// Whether what is known of an issue's work after its run is kept: the issue is there and has
/// a worktree. Without one (it got "a new worktree and branch") the pull request and the changes
/// that were found belong to work it has left.
fn after_kept(issues: &[Issue], id: &str) -> bool {
    issues.iter().any(|issue| issue.id == id && issue.has_worktree())
}

/// What is sent for a new issue that goes by its kind, while the columns of its board are not
/// known. The service the board is narrowed to goes with it, as with a column.
fn new_issue_by_kind(project: &str, title: &str, status: &str, service: Option<&str>) -> Value {
    let body = json!({ "project_id": project, "title": title, "status": status });
    match service.filter(|path| !path.is_empty()) {
        Some(_) => board::with(body, board::service_fields(service)),
        None => body,
    }
}

/// The columns of one project's board as the engine has them.
struct Columns {
    list: Arc<Vec<Column>>,
    /// The engine answered: `list` is not just the default.
    known: bool,
    hash: u64,
    asked: Instant,
}

/// How long until the board is asked for again.
fn pace(running: bool, shown: bool) -> Duration {
    match (running, shown) {
        (true, _) => EVERY_RUNNING,
        (false, true) => EVERY,
        (false, false) => EVERY_COUNT,
    }
}

/// The words of a button that was pressed without a message, as the daemon keeps them.
fn words(mode: &str) -> &'static str {
    match mode {
        "work" => "Do the work",
        _ => "Make a plan",
    }
}

/// What is shown as said when a run is started: the user's words, else the words of the button.
/// An approval is shown as the engine will write the first task down, so that the line does not
/// change when the conversation has it: "Task 2: <title>", and with words of the user's an empty
/// line and the words under it.
fn said_for(mode: &str, queue: Option<&Issue>, message: &str) -> SharedString {
    let task = queue.and_then(task_words);
    match (message.trim(), task) {
        ("", Some(task)) => task.into(),
        ("", None) => words(mode).into(),
        (message, Some(task)) => format!("{task}\n\n{message}").into(),
        (message, None) => message.to_string().into(),
    }
}

/// "Task 2: <title>": how the engine writes down the task a queue sends next.
fn task_words(issue: &Issue) -> Option<String> {
    let at = issue.next_task()?;
    Some(format!("Task {}: {}", at + 1, issue.tasks[at].title))
}

/// A refine as it is shown from the click on, until the engine has answered: it runs.
fn refine_started(at: usize) -> Refine {
    Refine {
        task: at as i64,
        state: "running".into(),
        ..Default::default()
    }
}

/// A refine that the engine did not take, with its words: the sheet says why and offers to try
/// again, as it does when the model failed.
fn refine_refused(at: usize, why: String) -> Refine {
    Refine {
        task: at as i64,
        state: "failed".into(),
        error: Some(why),
        ..Default::default()
    }
}

/// The task a rewrite was asked for, as it stood then. A proposal names its task by its place in
/// the list alone; the title says whether that place still holds the task that was meant.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AskedFor {
    at: usize,
    title: String,
}

impl AskedFor {
    /// The task at the place a refine names, as the list has it now. `None` without such a task.
    fn seen(tasks: &[PlanTask], refine: &Refine) -> Option<Self> {
        let at = refine.place()?;
        Some(Self {
            at,
            title: tasks.get(at)?.title.clone(),
        })
    }
}

/// The plan changed since a rewrite was asked for: no task stands at the place the refine
/// names, or the task there has another title than the one it was asked for (a task was
/// removed, added or put elsewhere, the plan was written anew, or the title was changed).
/// Accepting it could change the wrong task. `asked`: what was kept when it was asked for;
/// without that (or when it is of another place) only a missing task says so.
fn out_of_date(tasks: &[PlanTask], refine: &Refine, asked: Option<&AskedFor>) -> bool {
    let Some(task) = refine.place().and_then(|at| tasks.get(at)) else {
        return true;
    };
    asked
        .filter(|asked| Some(asked.at) == refine.place())
        .is_some_and(|asked| asked.title != task.title)
}

/// The tasks of an issue with the proposal in place of its task: what accepting sends. `None`
/// when there is nothing to accept: the proposal is not done, its task is gone, or the plan
/// changed since it was asked for ([`out_of_date`]).
fn accepted(tasks: &[PlanTask], refine: &Refine, asked: Option<&AskedFor>) -> Option<Vec<PlanTask>> {
    let at = refine.place().filter(|_| refine.is_done())?;
    if out_of_date(tasks, refine, asked) {
        return None;
    }
    let mut tasks = tasks.to_vec();
    let task = tasks.get_mut(at)?;
    *task = refine.applied_to(task);
    Some(tasks)
}

/// What an accept takes out of sight until the engine has answered: the proposal, the task it
/// was asked for, and its task as it stood before and as it is shown since. When the engine
/// does not take the tasks, it still has the proposal: all of this is put back.
#[derive(Debug, Clone, PartialEq)]
struct Accepting {
    refine: Refine,
    asked: Option<AskedFor>,
    at: usize,
    before: PlanTask,
    shown: PlanTask,
}

impl Accepting {
    /// What is kept of the proposal of an issue with these tasks, when it can be accepted
    /// ([`accepted`]), and the list that is sent.
    fn of(tasks: &[PlanTask], refine: &Refine, asked: Option<&AskedFor>) -> Option<(Self, Vec<PlanTask>)> {
        let new = accepted(tasks, refine, asked)?;
        let at = refine.place()?;
        let kept = Self {
            refine: refine.clone(),
            asked: asked.cloned(),
            at,
            before: tasks.get(at)?.clone(),
            shown: new.get(at)?.clone(),
        };
        Some((kept, new))
    }

    /// The task is shown again as it stood before the accept, unless something else changed
    /// it meanwhile.
    fn take_back(&self, tasks: &mut [PlanTask]) {
        if let Some(task) = tasks.get_mut(self.at).filter(|task| **task == self.shown) {
            *task = self.before.clone();
        }
    }

    /// The proposal is in sight again, with the task it was asked for, unless another one was
    /// asked for meanwhile: that one is the newer.
    fn put_back(self, id: &str, refines: &mut HashMap<String, Refine>, asked: &mut HashMap<String, AskedFor>) {
        if refines.contains_key(id) {
            return;
        }
        refines.insert(id.to_string(), self.refine);
        match self.asked {
            Some(was) => asked.insert(id.to_string(), was),
            None => asked.remove(id),
        };
    }
}

/// One change to the tasks of an issue's plan. It says what changes and carries no list: the
/// list that is sent is made from the newest issue at the moment it is sent ([`TaskChange::on`]),
/// so a tick the engine set meanwhile is never taken away by an older copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskChange {
    /// The task at `at` is done, or not.
    Tick { at: usize, done: bool },
    /// The task at `at` goes with the run, or is left out of it.
    Choose { at: usize, on: bool },
    /// Every task that is not done goes with the run, or every one is left out.
    ChooseAll { on: bool },
    /// The task at `at` gets these words. Its tick and its choice stay as the newest list has them.
    Words {
        at: usize,
        title: String,
        files: Vec<String>,
        detail: String,
    },
}

impl TaskChange {
    /// `tasks` with this change: what is sent as the issue's `tasks`. `None` when nothing
    /// changes, or there is no such task: nothing is sent then.
    pub fn on(&self, tasks: &[PlanTask]) -> Option<Vec<PlanTask>> {
        match self {
            Self::Tick { at, done } => plan::ticked(tasks, *at, *done),
            Self::Choose { at, on } => plan::chosen(tasks, *at, *on),
            Self::ChooseAll { on } => plan::chosen_all(tasks, *on),
            Self::Words {
                at,
                title,
                files,
                detail,
            } => {
                let task = tasks.get(*at)?;
                let new = PlanTask {
                    title: title.clone(),
                    files: files.clone(),
                    detail: detail.clone(),
                    ..task.clone()
                };
                if new.title.trim().is_empty() || new == *task {
                    return None;
                }
                let mut tasks = tasks.to_vec();
                tasks[*at] = new;
                Some(tasks)
            }
        }
    }
}

/// Starts a run. With the sample data a start is answered at once by the samples themselves.
fn post_run(client: &Client, path: &str, body: &Value) -> Result<Issue, ApiError> {
    if fixtures::enabled() {
        return post(client, path, body);
    }
    post_slow(client, path, body)
}

/// Issues and contexts of every project.
pub struct BoardData {
    state: Entity<AppState>,
    pub board: Option<Arc<BoardResponse>>,
    pub error: Option<SharedString>,
    hash: u64,
    pending: Pending,
    /// The columns of every project's board that was asked for, by project id.
    columns: HashMap<String, Columns>,
    /// The six kinds: the columns of all projects together, and of a board nobody answered for.
    kinds: Arc<Vec<Column>>,
    /// What is known of the work of an issue after its run.
    after: AfterFacts,
    /// Where the work on the open issue will be done, while it has no worktree.
    places: Places,
    /// The issue whose folder is being set up or changed.
    placing: Option<String>,
    /// The issue whose work did not start, and the message that said why.
    refused: Option<(String, Instant)>,
    /// The open issue and the project it was in.
    open_in: Option<(SharedString, String)>,
    /// What a model proposes for one task of an issue, or still writes, by issue id.
    refines: HashMap<String, Refine>,
    /// The task each of them was asked for, as it stood then.
    asked: HashMap<String, AskedFor>,
    /// The board was on the screen the last time the place changed.
    shown: bool,
    /// The chosen project the poll was started anew for, to get its columns at once.
    columns_asked: Option<SharedString>,
    /// The project Settings > Board shows the statuses of.
    columns_page: Option<String>,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Unsent> for BoardData {}

impl BoardData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.follow(cx))];
        let mut data = Self {
            state,
            board: None,
            error: None,
            hash: 0,
            pending: Pending::default(),
            columns: HashMap::new(),
            kinds: Arc::new(board::default_columns()),
            after: AfterFacts::default(),
            places: Places::default(),
            placing: None,
            refused: None,
            open_in: None,
            refines: HashMap::new(),
            asked: HashMap::new(),
            shown: false,
            columns_asked: None,
            columns_page: None,
            poll: None,
            _subscriptions: subscriptions,
        };
        data.follow(cx);
        data
    }

    // ---------------------------------------------------------------- reads

    pub fn issues(&self) -> &[Issue] {
        self.board.as_ref().map_or(&[], |b| &b.issues)
    }

    pub fn contexts(&self) -> &[BoardContext] {
        self.board.as_ref().map_or(&[], |b| &b.contexts)
    }

    pub fn issue(&self, id: &str) -> Option<&Issue> {
        self.issues().iter().find(|i| i.id == id)
    }

    pub fn context(&self, id: &str) -> Option<&BoardContext> {
        self.contexts().iter().find(|c| c.id == id)
    }

    /// The columns of a project's board, in order; the six kinds for all projects together
    /// (`None`) and until the engine has answered for the project. Never empty.
    pub fn columns(&self, project: Option<&str>) -> Arc<Vec<Column>> {
        let own = project.and_then(|id| self.columns.get(id));
        own.map_or_else(|| self.kinds.clone(), |columns| columns.list.clone())
    }

    /// The engine has said which columns the board of this project has.
    pub fn columns_known(&self, project: &str) -> bool {
        self.columns.get(project).is_some_and(|columns| columns.known)
    }

    /// The board of this project can be drawn with its columns: the engine was asked for them
    /// and the answer is here, or it is an engine that has none to give ([`columns_answered`]).
    pub fn columns_answered(&self, project: &str) -> bool {
        columns_answered(self.columns.contains_key(project), self.engine_has_columns())
    }

    /// Whether the engine knows columns of a project's own: an engine before 0.6.0 sends none
    /// with its board, and cannot store any. `None`: it has not answered yet.
    pub fn engine_has_columns(&self) -> Option<bool> {
        self.board.as_ref().map(|board| !board.columns.is_empty())
    }

    /// The column an issue stands in on the board of its project.
    pub fn column_of(&self, issue: &Issue) -> Column {
        let columns = self.columns(Some(&issue.project_id));
        columns[shown_in(&columns, issue)].clone()
    }

    /// What is known of the work of an issue after its run: changes, conflicts, pull request,
    /// review, recording. `None`: not asked yet, or the engine is one before 0.6.0, which cannot
    /// say; that is no error.
    pub fn after(&self, issue: &str) -> Option<&Arc<After>> {
        self.after.of(issue)
    }

    /// Where the work on an issue will be done, and what is missing for that. `None`: it has a
    /// worktree already and the folder of its repository is there, nothing is known yet, or the
    /// engine is one before 0.10.1.
    pub fn work_place(&self, issue: &Issue) -> Option<&WorkPlace> {
        let place = self.places.of(&issue.id)?.as_ref();
        ground::tells(place, issue.has_worktree()).then_some(place)
    }

    /// The folder of this issue is being set up, or the issue goes to another one.
    pub fn is_placing(&self, issue: &str) -> bool {
        self.placing.as_deref() == Some(issue)
    }

    /// GitHub is being asked about the pull request of this issue.
    pub fn after_checking(&self, issue: &str) -> bool {
        self.after.is_checking(issue)
    }

    /// What a model proposes for one task of this issue after the user's ideas, or still
    /// writes, or failed to write. `None`: nothing was asked for, or it was accepted or dropped.
    pub fn refine_of(&self, issue: &str) -> Option<&Refine> {
        self.refines.get(issue)
    }

    /// A model writes a proposal for a task of this issue: the conversation is asked again
    /// until it is here.
    pub fn refining(&self, issue: &str) -> bool {
        self.refine_of(issue).is_some_and(Refine::is_running)
    }

    /// The plan of this issue changed since its refine was asked for: the task it names by
    /// place is gone, or another title stands there. Such a proposal is shown as out of date
    /// and can only be dismissed.
    pub fn refine_out_of_date(&self, issue: &str) -> bool {
        let refine = self.issue(issue).zip(self.refine_of(issue));
        refine.is_some_and(|(of, refine)| out_of_date(&of.tasks, refine, self.asked.get(issue)))
    }

    /// A model works on an issue.
    pub fn any_running(&self) -> bool {
        self.issues().iter().any(Issue::is_running)
    }

    /// Raised by every change: for [`BoardData::news`].
    pub fn changes(&self) -> u64 {
        self.pending.changes()
    }

    // ---------------------------------------------------------------- polling

    /// Asks while the board is shown, while the sidebar of Projects counts its open issues, or
    /// while a model works on an issue, in a visible window.
    fn wanted(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        Self::shown(state) || state.shows_project_rows() || (state.main_window_visible && self.any_running())
    }

    /// The board, an issue of it, or the page that sets its columns is on the screen.
    fn shown(state: &AppState) -> bool {
        state.shows_board() || state.shows_board_settings()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (shown, issue) = (Self::shown(state), state.shows_issue().cloned());
        // The user arrives: the count of the sidebar may be a quarter of a minute old. The page
        // of an issue opens: what came after its run is asked for at once.
        let comes = shown && !std::mem::replace(&mut self.shown, shown);
        // Another project is chosen whose columns nobody asked for yet: its board waits for
        // them, so they are asked for now and not when the timer of the poll ends.
        let chosen = state.chosen_project().filter(|_| shown).cloned();
        let kept = chosen.as_ref().is_some_and(|id| self.columns.contains_key(id.as_str()));
        let fresh = columns_at_once(chosen.as_deref(), self.columns_asked.as_deref(), kept);
        // Changes is where a pull request is made: the issue's page asks GitHub when it is back.
        let at_changes = state.shows_repo_tab(RepoTab::Changes);
        if fresh {
            self.columns_asked = chosen;
        }
        if at_changes {
            self.after.saw_changes(Instant::now());
        }
        let comes = self.after.page(issue.as_deref()) || comes || fresh;
        self.stay_with_issue(cx);
        if !self.wanted(cx) {
            self.poll = None;
        } else if self.poll.is_none() || comes {
            self.start_poll(cx);
        }
    }

    /// Asks again now, if it is asked for at all.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.wanted(cx) {
            self.start_poll(cx);
        }
    }

    fn start_poll(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((previous, changes)) = weak.read_with(cx, |this, _| (this.hash, this.changes())) else {
                    return;
                };
                let asked = client.clone();
                let answer = cx
                    .background_spawn(async move { fetch::<BoardResponse>(&asked, board::board_path(), previous) })
                    .await;
                let columns = weak.update(cx, |this, cx| {
                    this.apply(answer, changes, cx);
                    this.stay_with_issue(cx);
                    this.ask_after(cx);
                    this.ask_place(cx);
                    this.columns_wanted(cx)
                });
                let Ok(columns) = columns else { return };
                if let Some((project, previous)) = columns {
                    let (client, path) = (client.clone(), board::board_of_path(&project));
                    let answer = cx
                        .background_spawn(async move { fetch::<ColumnsResponse>(&client, &path, previous) })
                        .await;
                    let applied = weak.update(cx, |this, cx| this.apply_columns(&project, answer, changes, cx));
                    if applied.is_err() {
                        return;
                    }
                }
                let next = weak.update(cx, |this, cx| {
                    if !this.wanted(cx) {
                        this.poll = None;
                        return None;
                    }
                    Some(pace(this.any_running(), Self::shown(this.state.read(cx))))
                });
                let Ok(Some(wait)) = next else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn apply(&mut self, answer: Result<Fetch<BoardResponse>, ApiError>, changes: u64, cx: &mut Context<Self>) {
        if self.pending.is_stale(changes) {
            return;
        }
        match answer {
            Ok(Fetch::Changed(mut board, hash)) => {
                if self.pending.is_preparing() {
                    self.pending.keep_runs(Arc::make_mut(&mut board), self.issues());
                }
                (self.board, self.hash, self.error) = (Some(board), hash, None);
                let issues = self.board.as_ref().map(|board| &board.issues);
                self.after
                    .keep(|id| issues.is_some_and(|issues| after_kept(issues, id)));
                cx.notify();
            }
            Ok(Fetch::Unchanged) => {
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
            Err(error) => {
                let text: SharedString = error.to_string().into();
                if self.error.as_ref() != Some(&text) {
                    self.error = Some(text);
                    cx.notify();
                }
            }
        }
    }

    /// The project whose columns are shown, when it is time to ask for them: the one of the issue
    /// whose page is open, or the chosen one. With the hash of the answer that is known.
    fn columns_wanted(&self, cx: &Context<Self>) -> Option<(String, u64)> {
        let state = self.state.read(cx);
        if !Self::shown(state) {
            return None;
        }
        let of_issue = || Some(self.issue(state.shows_issue()?)?.project_id.clone());
        let project = columns_project(
            state.shows_board_settings(),
            self.columns_page.as_deref(),
            state.chosen_project().map(|id| &**id),
            of_issue,
        )?;
        let kept = self.columns.get(&project);
        columns_due(kept.map(|columns| columns.asked.elapsed())).then(|| (project, kept.map_or(0, |c| c.hash)))
    }

    /// Takes the columns of a project's board. An error is none to show: the board's own poll
    /// tells when the engine is gone, and the six kinds are a board too.
    fn apply_columns(
        &mut self,
        project: &str,
        answer: Result<Fetch<ColumnsResponse>, ApiError>,
        changes: u64,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_stale(changes) {
            return;
        }
        match answer {
            Ok(Fetch::Changed(answer, hash)) => self.keep_columns(project, answer.columns.clone(), hash, cx),
            Ok(Fetch::Unchanged) | Err(_) => match self.columns.get_mut(project) {
                Some(columns) => columns.asked = Instant::now(),
                None => {
                    let columns = Columns {
                        list: self.kinds.clone(),
                        known: false,
                        hash: 0,
                        asked: Instant::now(),
                    };
                    self.columns.insert(project.to_string(), columns);
                    // The board that waited for this answer is drawn with the six kinds now.
                    cx.notify();
                }
            },
        }
    }

    /// Keeps the columns the engine has for a project; none (an engine before 0.6.0) are the six
    /// kinds.
    fn keep_columns(&mut self, project: &str, list: Vec<Column>, hash: u64, cx: &mut Context<Self>) {
        let list = match list.is_empty() {
            true => self.kinds.clone(),
            false => Arc::new(list),
        };
        let changed = self
            .columns
            .get(project)
            .is_none_or(|old| !old.known || old.list != list);
        let columns = Columns {
            list,
            known: true,
            hash,
            asked: Instant::now(),
        };
        self.columns.insert(project.to_string(), columns);
        if changed {
            cx.notify();
        }
    }

    /// Settings > Board shows the statuses of this project: the poll asks for its columns while
    /// that page is on the screen, also when another project, or none, is chosen in the sidebar.
    pub fn columns_page(&mut self, project: Option<&str>) {
        self.columns_page = project.map(str::to_string);
    }

    /// Asks for the columns of a project's board now, whatever is shown: for a page that sets
    /// them before the board was ever opened.
    pub fn ask_columns(&mut self, project: &str, cx: &mut Context<Self>) {
        let (client, changes) = (self.state.read(cx).client(), self.changes());
        let (path, project) = (board::board_of_path(project), project.to_string());
        let task = cx.background_spawn(async move { fetch::<ColumnsResponse>(&client, &path, 0) });
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| this.apply_columns(&project, answer, changes, cx))
                .ok();
        })
        .detach();
    }

    /// Asks what is known of an issue's work after its run, when the rules of `after.rs` say so:
    /// about the issue whose page is open, or one the user wants checked again.
    fn ask_after(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let open = state.shows_issue().and_then(|id| self.issue(id));
        let has_worktree = open.is_some_and(Issue::has_worktree);
        let client = state.client();
        let Some((issue, ask, previous)) = self.after.next(has_worktree, Instant::now()) else {
            return;
        };
        let path = board::after_path(&issue, ask == Ask::Remote);
        // With GitHub the engine waits for the user's `gh`, up to 20 seconds and a little more.
        let task = cx.background_spawn(async move {
            match ask {
                Ask::Remote => fetch_slow::<After>(&client, &path, previous),
                Ask::Local => fetch::<After>(&client, &path, previous),
            }
        });
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                if this.after.answered(&issue, answer, Instant::now()) {
                    cx.notify();
                }
                // A click that came meanwhile waited for this answer.
                if this.after.has_demands() {
                    this.ask_after(cx);
                }
            })
            .ok();
        })
        .detach();
        if ask == Ask::Remote {
            cx.notify();
        }
    }

    /// Asks where the work on the open issue will be done, while it has no worktree. With one it
    /// is asked only when the folder of the project is not there.
    fn ask_place(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let open = state.shows_issue().and_then(|id| self.issue(id));
        let wanted = |i: &&Issue| !i.has_worktree() || state.project(i.works_in()).is_none_or(|p| p.missing);
        let Some(issue) = open.filter(wanted).map(|i| i.id.clone()) else {
            return;
        };
        let client = state.client();
        let Some(previous) = self.places.next(&issue, Instant::now()) else {
            return;
        };
        let path = board::place_path(&issue);
        let task = cx.background_spawn(async move { fetch::<WorkPlace>(&client, &path, previous) });
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                match this.places.answered(&issue, answer, Instant::now()) {
                    News::Nothing => {}
                    News::Changed => cx.notify(),
                    News::Found(place) => {
                        this.found(&issue, format!("Found the repository {place}."), Tone::Ok, cx);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// There is a repository for an issue now: says so, in the place of the message that there
    /// is none.
    fn found(&mut self, issue: &str, text: String, tone: Tone, cx: &mut Context<Self>) {
        let refused = self.refused.take_if(|(id, _)| id == issue);
        self.state.update(cx, |state, cx| {
            if let Some((_, at)) = refused {
                state.take_back(at, cx);
            }
            state.say(text, tone, cx);
            state.refresh(cx);
        });
    }

    /// Sets up the folder of an issue, or takes another one for it, as `body` says.
    pub fn take_place(&mut self, id: &str, body: Value, cx: &mut Context<Self>) {
        if self.placing.is_some() {
            return;
        }
        self.placing = Some(id.to_string());
        let (path, id) = (board::place_path(id), id.to_string());
        let answered = move |this: &mut Self, answer: Result<Placed, ApiError>, cx: &mut Context<Self>| {
            this.placing = None;
            match answer {
                Ok(placed) => {
                    this.places = Places::default();
                    this.put_issue(placed.issue);
                    this.stay_with_issue(cx);
                    // A file that is not in the commit may be missed: that stays to be read.
                    let tone = if placed.left_out > 0 { Tone::Warn } else { Tone::Ok };
                    this.found(&id, placed.text, tone, cx);
                }
                Err(error) => this.say(error.to_string(), cx),
            }
        };
        // Many files take a while to go into a first commit.
        self.call(move |c| post_slow(c, &path, &body), answered, cx);
    }

    /// The open issue went to another project, the one of its repository: the page goes with it.
    fn stay_with_issue(&mut self, cx: &mut Context<Self>) {
        let open = self.state.read(cx).shows_issue().cloned();
        let now = open.and_then(|id| Some((id.clone(), self.issue(&id)?.project_id.clone())));
        let before = std::mem::replace(&mut self.open_in, now);
        if let (Some((was, from)), Some((is, to))) = (before, &self.open_in)
            && was == *is
            && from != *to
        {
            let to = SharedString::from(to.clone());
            self.state
                .update(cx, |state, cx| state.issue_went(&was, &from, &to, cx));
        }
    }

    /// Asks again what is known of an issue's work, GitHub included: the user's "Check again".
    pub fn check_after(&mut self, issue: &str, cx: &mut Context<Self>) {
        self.after.demand(issue);
        self.ask_after(cx);
        cx.notify();
    }

    /// Takes the issue that came with its conversation, asked for at `changes`.
    pub fn news(&mut self, issue: Issue, changes: u64, cx: &mut Context<Self>) {
        if self.pending.is_stale(changes) || self.issue(&issue.id).is_none_or(|old| *old == issue) {
            return;
        }
        self.put_issue(issue);
        self.hash = 0;
        cx.notify();
    }

    /// Takes what came with the conversation of an issue about a proposal for one of its tasks,
    /// asked for at `changes`: the proposal, or `None` when the engine has none.
    pub fn take_refine(&mut self, issue: &str, refine: Option<Refine>, changes: u64, cx: &mut Context<Self>) {
        let kept = self.refines.get(issue);
        // What failed stays until the user drops it or asks again: an engine that refused the
        // request, or was started again, has nothing to say about it.
        let failed = kept.is_some_and(Refine::is_failed) && refine.is_none();
        if self.pending.is_stale(changes) || failed || kept == refine.as_ref() {
            return;
        }
        match refine {
            Some(refine) => {
                // One that was not asked for in this window (the app was started again, or
                // another window asked): the task that stands at its place when it is first
                // seen is taken as the one it was asked for.
                let known = self.asked.get(issue).map(|asked| asked.at);
                if known != refine.place() || known.is_none() {
                    let seen = self.issue(issue).and_then(|of| AskedFor::seen(&of.tasks, &refine));
                    match seen {
                        Some(seen) => self.asked.insert(issue.to_string(), seen),
                        None => self.asked.remove(issue),
                    };
                }
                self.refines.insert(issue.to_string(), refine);
            }
            None => {
                self.refines.remove(issue);
                self.asked.remove(issue);
            }
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- changes

    /// Sends a change. `done` gets the answer; an error is shown and the board is asked for again.
    fn send<T: Send + 'static>(
        &mut self,
        call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.pending.sent();
        let answered = |this: &mut Self, answer: Result<T, ApiError>, cx: &mut Context<Self>| {
            this.pending.answered();
            match answer {
                Ok(answer) => done(this, answer, cx),
                Err(error) => this.say(error.to_string(), cx),
            }
        };
        self.call(call, answered, cx);
    }

    /// Calls the daemon, and asks for the board again after the answer: whatever the daemon has
    /// then replaces what was shown on trust.
    fn call<T: Send + 'static>(
        &mut self,
        call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
        answered: impl FnOnce(&mut Self, Result<T, ApiError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.hash = 0;
                answered(this, answer, cx);
                this.start_poll(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn say(&self, why: String, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
    }

    /// Changes the shown board in place.
    fn edit(&mut self, change: impl FnOnce(&mut BoardResponse)) {
        if let Some(board) = &mut self.board {
            change(Arc::make_mut(board));
        }
    }

    fn put_issue(&mut self, mut issue: Issue) {
        let id = issue.id.clone();
        self.pending.keep_run(&mut issue, self.issue(&id));
        self.edit(|board| match board.issues.iter_mut().find(|i| i.id == issue.id) {
            Some(old) => *old = issue,
            None => board.issues.push(issue),
        });
    }

    /// Creates an issue of a kind, for one of the project's services (its path) or for none;
    /// `open` shows its page once it exists.
    pub fn create_issue(
        &mut self,
        project: &str,
        title: String,
        status: &str,
        service: Option<&str>,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        self.send_new(new_issue_by_kind(project, &title, status, service), open, cx);
    }

    /// Creates an issue in a column of its project's board, for one of the project's services
    /// (its path) or for none; `open` shows its page once it exists.
    pub fn create_issue_in(
        &mut self,
        project: &str,
        title: String,
        column: &Column,
        service: Option<&str>,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let body = json!({ "project_id": project, "title": title });
        let body = board::with(body, board::column_fields(column));
        let body = match service.filter(|path| !path.is_empty()) {
            Some(_) => board::with(body, board::service_fields(service)),
            None => body,
        };
        self.send_new(body, open, cx);
    }

    fn send_new(&mut self, body: Value, open: bool, cx: &mut Context<Self>) {
        self.send(
            move |c| post::<Issue>(c, board::issues_path(), &body),
            move |this, issue, cx| {
                let id: SharedString = issue.id.clone().into();
                this.put_issue(issue);
                if open {
                    this.state.update(cx, |s, cx| s.go(|place| place.issue = Some(id), cx));
                }
            },
            cx,
        );
    }

    /// Changes fields of an issue: `shown` edits the row at once, `patch` is what is sent.
    pub fn edit_issue(&mut self, id: &str, patch: Value, shown: impl FnOnce(&mut Issue), cx: &mut Context<Self>) {
        self.edit(|board| {
            if let Some(issue) = board.issues.iter_mut().find(|i| i.id == id) {
                shown(issue);
                issue.updated_at = unix_now();
            }
        });
        let path = board::issue_path(id);
        self.send(
            move |c| post::<Issue>(c, &path, &patch),
            |this, issue, _| this.put_issue(issue),
            cx,
        );
    }

    /// Gives cards their new places behind one that is put in front of them.
    fn make_room(&mut self, behind: Vec<(String, f64)>, cx: &mut Context<Self>) {
        for (id, position) in behind {
            let place = json!({ "position": position });
            self.edit_issue(&id, place, |issue| issue.position = position, cx);
        }
    }

    /// Puts an issue into a column of its project's board (by the column's id), in front of
    /// `before` or at its end. The issue takes the kind of the column as its status.
    pub fn move_to_column(&mut self, id: &str, column: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(id) else { return };
        let columns = self.columns(Some(&issue.project_id));
        let Some(at) = columns.iter().position(|c| c.id == column) else {
            return;
        };
        let there = cards(self.issues(), &columns, at, &self.board_of(issue, cx));
        let stays = before.is_none() && there.last().is_some_and(|last| last.id == id);
        if before == Some(id) || stays {
            return;
        }
        let others: Vec<(&str, f64)> = there
            .into_iter()
            .filter(|i| i.id != id)
            .map(|i| (i.id.as_str(), i.position))
            .collect();
        let (position, behind) = place_before(&others, before);
        let column = columns[at].clone();
        self.make_room(behind, cx);
        self.edit_issue(
            id,
            board::with(board::column_fields(&column), json!({ "position": position })),
            |issue| {
                (issue.column, issue.status) = (column.id.clone(), column.kind.clone());
                issue.position = position;
            },
            cx,
        );
    }

    /// Puts an issue among those of a kind, in front of `before` or at their end: the move of
    /// the board of all projects, which has the six kinds as its columns. An issue that changes
    /// its kind leaves the column it had on its project's board and stands in the first one of
    /// the new kind there; one that only changes its place keeps its column.
    pub fn move_to_kind(&mut self, id: &str, kind: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(id) else { return };
        let stays = issue.status == kind;
        let there = sorted(self.issues(), kind, &self.board_of(issue, cx));
        let is_last = there.last().is_some_and(|last| last.id == id);
        if before == Some(id) || (stays && before.is_none() && is_last) {
            return;
        }
        let column: Vec<(&str, f64)> = there
            .into_iter()
            .filter(|i| i.id != id)
            .map(|i| (i.id.as_str(), i.position))
            .collect();
        let (position, behind) = place_before(&column, before);
        self.make_room(behind, cx);
        let place = json!({ "position": position });
        let kind = kind.to_string();
        self.edit_issue(
            id,
            // A status that is sent takes the issue out of its column, also when it is the one
            // it has: only the place is sent then.
            if stays {
                place
            } else {
                board::with(board::kind_fields(&kind), place)
            },
            |issue| {
                if !stays {
                    issue.status = kind.clone();
                    issue.column.clear();
                }
                issue.position = position;
            },
            cx,
        );
    }

    /// Says which service of its project an issue is about, by the service's path; `None`: none.
    pub fn set_service(&mut self, id: &str, service: Option<&str>, cx: &mut Context<Self>) {
        let service = service.filter(|path| !path.is_empty());
        let shown = service.unwrap_or_default().to_string();
        self.edit_issue(id, board::service_fields(service), |issue| issue.service = shown, cx);
    }

    /// Sends the tasks of an issue's plan with one change, made from the issue as it is here at
    /// this moment: the newest the engine told. Nothing is sent when the change changes nothing.
    pub fn change_tasks(&mut self, id: &str, change: TaskChange, cx: &mut Context<Self>) {
        let tasks = self.issue(id).and_then(|issue| change.on(&issue.tasks));
        if let Some(tasks) = tasks {
            self.set_tasks(id, tasks, cx);
        }
    }

    /// Replaces the steps of an issue's plan. Not for a view: a list a view kept may be older
    /// than what the engine has ([`Self::change_tasks`]).
    fn set_tasks(&mut self, id: &str, tasks: Vec<PlanTask>, cx: &mut Context<Self>) {
        let patch = board::tasks_fields(&tasks);
        self.edit_issue(id, patch, |issue| issue.tasks = tasks, cx);
    }

    /// Ticks the step at `at` of an issue's plan, or takes the tick away.
    pub fn tick_task(&mut self, id: &str, at: usize, done: bool, cx: &mut Context<Self>) {
        self.change_tasks(id, TaskChange::Tick { at, done }, cx);
    }

    /// Chooses the task at `at` of an issue's plan for the run, or leaves it out of it.
    pub fn choose_task(&mut self, id: &str, at: usize, chosen: bool, cx: &mut Context<Self>) {
        self.change_tasks(id, TaskChange::Choose { at, on: chosen }, cx);
    }

    /// Chooses every task of an issue's plan that is not done for the run, or leaves all out.
    pub fn choose_all_tasks(&mut self, id: &str, chosen: bool, cx: &mut Context<Self>) {
        self.change_tasks(id, TaskChange::ChooseAll { on: chosen }, cx);
    }

    /// Asks a model to rewrite the task at `at` of an issue after the user's ideas. It is shown
    /// as running at once; the proposal arrives with the conversation ([`Self::take_refine`]).
    /// One that the engine does not take is shown as failed, with its words. Nothing of the
    /// issue changes before the user accepts.
    pub fn refine(&mut self, id: &str, at: usize, note: String, cx: &mut Context<Self>) {
        let Some(title) = self
            .issue(id)
            .and_then(|issue| Some(issue.tasks.get(at)?.title.clone()))
        else {
            return;
        };
        self.asked.insert(id.to_string(), AskedFor { at, title });
        self.refines.insert(id.to_string(), refine_started(at));
        let (path, body) = (board::refine_path(id), board::refine_body(at, &note));
        let id = id.to_string();
        self.pending.sent();
        let answered = move |this: &mut Self, answer: Result<Refine, ApiError>, _: &mut Context<Self>| {
            this.pending.answered();
            // Dropped meanwhile: the answer is of something the user no longer waits for.
            if !this.refines.contains_key(&id) {
                return;
            }
            let refine = answer.unwrap_or_else(|error| refine_refused(at, error.to_string()));
            this.refines.insert(id, refine);
        };
        self.call(move |c| post::<Refine>(c, &path, &body), answered, cx);
    }

    /// Drops what a model proposed for a task of this issue, and stops it while it writes.
    pub fn drop_refine(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.refines.remove(id).is_none() {
            return;
        }
        self.asked.remove(id);
        let path = board::refine_path(id);
        self.pending.sent();
        // Whatever the engine says (`{"deleted": true}`, also when it had none): the user is
        // done with it, and an engine that was started again has none to drop.
        let answered = |this: &mut Self, _: Result<Value, ApiError>, _: &mut Context<Self>| this.pending.answered();
        self.call(move |c| delete(c, &path), answered, cx);
    }

    /// Accepts what a model proposed: the task becomes the proposal (its tick and its choice
    /// stay), and then the proposal is dropped, in that order. Both show at once. When the
    /// engine does not take the tasks, it says why and still has the proposal: the proposal is
    /// in sight again at once and the task is shown as it stood before, so the user can accept
    /// once more or reject it. The list is made from the issue as it is here now, and nothing
    /// is sent for a proposal that is out of date ([`Self::refine_out_of_date`]).
    pub fn accept_refine(&mut self, id: &str, cx: &mut Context<Self>) {
        let accepting = self
            .issue(id)
            .zip(self.refine_of(id))
            .and_then(|(issue, refine)| Accepting::of(&issue.tasks, refine, self.asked.get(id)));
        let Some((kept, tasks)) = accepting else { return };
        self.refines.remove(id);
        self.asked.remove(id);
        let patch = board::tasks_fields(&tasks);
        self.edit(|board| {
            if let Some(issue) = board.issues.iter_mut().find(|i| i.id == id) {
                issue.tasks = tasks;
                issue.updated_at = unix_now();
            }
        });
        let (issue, refine, id) = (board::issue_path(id), board::refine_path(id), id.to_string());
        self.pending.sent();
        let answered = move |this: &mut Self, answer: Result<Issue, ApiError>, cx: &mut Context<Self>| {
            this.pending.answered();
            match answer {
                Ok(issue) => this.put_issue(issue),
                Err(error) => {
                    this.edit(|board| {
                        if let Some(issue) = board.issues.iter_mut().find(|i| i.id == id) {
                            kept.take_back(&mut issue.tasks);
                        }
                    });
                    kept.put_back(&id, &mut this.refines, &mut this.asked);
                    this.say(error.to_string(), cx);
                }
            }
        };
        self.call(
            move |c| {
                let saved = post::<Issue>(c, &issue, &patch)?;
                // The task is saved: an engine that has no proposal any more is no problem.
                delete(c, &refine).ok();
                Ok(saved)
            },
            answered,
            cx,
        );
    }

    /// Replaces the columns of a project's board with this list, in order (a column without an id
    /// is a new one), and tells how it went: an error has the engine's words and belongs to the
    /// page the columns are set on. The engine's list is shown once it has answered; issues of a
    /// column that is gone stand in the first column of their kind.
    pub fn save_columns(
        &mut self,
        project: &str,
        columns: Vec<Column>,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (path, body) = (board::columns_path(project), board::columns_body(&columns));
        let project = project.to_string();
        let (tell, told) = oneshot::channel();
        self.pending.sent();
        let answered = move |this: &mut Self, answer: Result<ColumnsResponse, ApiError>, cx: &mut Context<Self>| {
            this.pending.answered();
            let saved = answer.map(|stored| this.keep_columns(&project, stored.columns, 0, cx));
            tell.send(saved.map_err(|error| error.to_string())).ok();
        };
        self.call(move |c| post::<ColumnsResponse>(c, &path, &body), answered, cx);
        told
    }

    /// The whole board an issue stands on: that of the open project which is or holds its own.
    fn board_of(&self, issue: &Issue, cx: &App) -> Scope {
        let known = self.state.read(cx).known();
        let holder = known.holder(&issue.project_id);
        known.scope(Some(holder.map_or(&issue.project_id, |holder| &holder.id)), None, None)
    }

    /// Deletes an issue; its worktree and branch stay.
    pub fn delete_issue(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit(|board| board.issues.retain(|i| i.id != id));
        let path = board::issue_path(id);
        self.send(move |c| delete(c, &path), |_, _, _| {}, cx);
    }

    /// Chooses the model of an issue; `None`: the rules decide. Its routes tell of the choice
    /// before until the daemon has answered: they go.
    pub fn choose(&mut self, id: &str, pick: Option<Use>, cx: &mut Context<Self>) {
        let shown = |issue: &mut Issue| (issue.pick, issue.routes) = (pick.clone(), Routes::default());
        self.edit_issue(id, json!({ "use": pick }), shown, cx);
    }

    /// Starts a run on an issue. The daemon answers once the model runs; until then the polls say
    /// what is being prepared. A message that was not sent goes back to its box.
    pub fn run(&mut self, id: &str, mode: &'static str, message: String, cx: &mut Context<Self>) {
        self.start(id, mode, false, message, cx);
    }

    /// Approves the plan of an issue and starts its work: the chosen tasks go to the model one
    /// by one, the next when the turn before ended well. The request is a run with `queue`; it
    /// is shown at once as a run that starts, as [`Self::run`] is. `message`: words of the
    /// user's that go with it, or none.
    pub fn approve(&mut self, id: &str, message: String, cx: &mut Context<Self>) {
        self.start(id, "work", true, message, cx);
    }

    /// Goes on with a queue that was stopped or failed: the next chosen task that is not done.
    pub fn continue_queue(&mut self, id: &str, cx: &mut Context<Self>) {
        self.start(id, "work", true, String::new(), cx);
    }

    fn start(&mut self, id: &str, mode: &'static str, queue: bool, message: String, cx: &mut Context<Self>) {
        let path = board::run_path(id);
        let body = board::run_body(mode, queue, &message);
        let said = said_for(mode, self.issue(id).filter(|_| queue), &message);
        let mut unsent = None;
        if !message.is_empty() {
            unsent = Some(Unsent {
                to: Some(id.to_string().into()),
                text: message,
            });
        }
        let run = IssueRun {
            state: "running".into(),
            mode: Some(mode.into()),
            started_at: unix_now(),
            ..Default::default()
        };
        let before = self.show_run(id, run);
        self.pending.run_sent(id, before, said);
        let id = id.to_string();
        let answered = move |this: &mut Self, answer, cx: &mut Context<Self>| {
            let before = this.pending.run_answered(&id);
            match answer {
                Ok(issue) => this.put_issue(issue),
                Err(error) => {
                    // Now, not with the next poll: the daemon may be gone.
                    this.show_run(&id, before);
                    if let Some(unsent) = unsent {
                        cx.emit(unsent);
                    }
                    if let Some(why) = not_started(&error) {
                        this.say(why, cx);
                        let said = this.state.read(cx).message.as_ref().map(|m| m.at);
                        this.refused = said.map(|at| (id.clone(), at));
                    }
                }
            }
        };
        self.call(move |c| post_run(c, &path, &body), answered, cx);
        self.start_poll(cx);
    }

    /// What the user said to start the run that is being prepared on an issue.
    pub fn said(&self, id: &str) -> Option<&SharedString> {
        self.pending.said(id)
    }

    /// Shows this run on an issue, and gives the one that was shown.
    fn show_run(&mut self, id: &str, run: IssueRun) -> IssueRun {
        let mut before = IssueRun::default();
        self.edit(|board| {
            if let Some(issue) = board.issues.iter_mut().find(|i| i.id == id) {
                before = std::mem::replace(&mut issue.run, run);
            }
        });
        before
    }

    /// Stops the run.
    pub fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        let path = board::stop_path(id);
        self.send(
            move |c| post::<Issue>(c, &path, &json!({})),
            |this, issue, _| this.put_issue(issue),
            cx,
        );
    }

    /// Creates a context, or changes the one with this id, and tells how it went: the text is still in
    /// its dialog, and an error belongs there.
    pub fn save_context(
        &mut self,
        id: Option<&str>,
        fields: Value,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), String>> {
        let path = id.map_or_else(|| board::contexts_path().to_string(), board::context_path);
        let (tell, told) = oneshot::channel();
        self.pending.sent();
        let answered = |this: &mut Self, answer: Result<BoardContext, ApiError>, _: &mut Context<Self>| {
            this.pending.answered();
            let saved = answer.map(|context| {
                this.edit(|board| match board.contexts.iter_mut().find(|c| c.id == context.id) {
                    Some(old) => *old = context,
                    None => board.contexts.push(context),
                });
            });
            tell.send(saved.map_err(|error| error.to_string())).ok();
        };
        self.call(move |c| post::<BoardContext>(c, &path, &fields), answered, cx);
        told
    }

    /// Deletes a context and its links.
    pub fn delete_context(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit(|board| {
            board.contexts.retain(|c| c.id != id);
            for issue in &mut board.issues {
                issue.contexts.retain(|c| c != id);
            }
        });
        let path = board::context_path(id);
        self.send(move |c| delete(c, &path), |_, _, _| {}, cx);
    }
}

/// The column an issue is shown in on the board of its project, as a place in `columns`: the
/// column with the id the issue holds; else the first column of the issue's kind (its status);
/// else the first column. The engine orders its issues by the same rule.
pub fn shown_in(columns: &[Column], issue: &Issue) -> usize {
    let own = || {
        columns
            .iter()
            .position(|c| !issue.column.is_empty() && c.id == issue.column)
    };
    own().unwrap_or_else(|| shown_by_kind(columns, &issue.status))
}

/// The column the issues of a kind are shown in when no column of their own counts: the first
/// one of that kind, else the first. The whole rule on the board of all projects, where a column
/// id of one project means nothing.
pub fn shown_by_kind(columns: &[Column], kind: &str) -> usize {
    columns.iter().position(|c| c.kind == kind).unwrap_or(0)
}

/// The issues shown in the column at `at` of `columns`, in their order. On the board of a project
/// its own issues stand in the columns they hold. One of a repository in its folder has the
/// columns of another board, as all have on the board of all projects: those stand by their kind.
pub fn cards<'a>(issues: &'a [Issue], columns: &[Column], at: usize, scope: &Scope) -> Vec<&'a Issue> {
    let place = |issue: &Issue| match !scope.is_all() && scope.owns(&issue.project_id) {
        true => shown_in(columns, issue),
        false => shown_by_kind(columns, &issue.status),
    };
    let here = |issue: &&Issue| scope.shows(issue) && place(issue) == at;
    let mut column: Vec<&Issue> = issues.iter().filter(here).collect();
    column.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.number.cmp(&b.number)));
    column
}

/// The issues of a kind in their order, of what is looked at.
pub fn sorted<'a>(issues: &'a [Issue], status: &str, scope: &Scope) -> Vec<&'a Issue> {
    let here = |issue: &&Issue| issue.status == status && scope.shows(issue);
    let mut column: Vec<&Issue> = issues.iter().filter(here).collect();
    column.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.number.cmp(&b.number)));
    column
}

/// Where a card goes in front of `before` (or after the last card) among `column`'s cards, and
/// the new places of cards behind it. Issues of two projects can stand at the same place, with
/// nothing between them: then those from `before` on make room.
fn place_before(column: &[(&str, f64)], before: Option<&str>) -> (f64, Vec<(String, f64)>) {
    let at = before
        .and_then(|id| column.iter().position(|(other, _)| *other == id))
        .unwrap_or(column.len());
    let after = column.get(at).map(|(_, p)| *p);
    let previous = match (at.checked_sub(1).map(|i| column[i].1), after) {
        (Some(previous), Some(next)) if previous < next => return ((previous + next) / 2., Vec::new()),
        (Some(previous), Some(_)) => previous,
        (Some(previous), None) => return (previous + 1., Vec::new()),
        (None, Some(next)) => return (next - 1., Vec::new()),
        (None, None) => return (1., Vec::new()),
    };
    let same = column[at..].iter().take_while(|(_, p)| *p <= previous).count();
    let end = column.get(at + same).map_or(previous + 1., |(_, p)| *p);
    let step = (end - previous) / (same + 2) as f64;
    let behind = column[at..at + same].iter().enumerate();
    let behind = behind.map(|(i, (id, _))| (id.to_string(), previous + step * (i + 2) as f64));
    (previous + step, behind.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_board_is_asked_for_seldom_while_only_the_sidebar_counts_it() {
        assert_eq!(pace(false, true), EVERY);
        assert_eq!(pace(false, false), EVERY_COUNT);
        // A run is followed closely wherever the user is.
        assert_eq!(pace(true, true), EVERY_RUNNING);
        assert_eq!(pace(true, false), EVERY_RUNNING);
        assert!(EVERY_RUNNING < EVERY && EVERY < EVERY_COUNT);
    }

    fn column(id: &str, kind: &str) -> Column {
        Column {
            id: id.into(),
            name: id.to_uppercase(),
            kind: kind.into(),
            color: "grey".into(),
        }
    }

    fn placed(id: &str, project: &str, status: &str, column: &str, position: f64) -> Issue {
        Issue {
            id: id.into(),
            project_id: project.into(),
            status: status.into(),
            column: column.into(),
            position,
            ..Default::default()
        }
    }

    #[test]
    fn an_issue_stands_in_its_column_else_in_the_first_of_its_kind_else_in_the_first() {
        // Five columns of a project's own, two of them of the kind in_progress.
        let columns = [
            column("ideas", "backlog"),
            column("ready", "todo"),
            column("building", "in_progress"),
            column("review", "in_progress"),
            column("shipped", "done"),
        ];
        let at = |status: &str, own: &str| shown_in(&columns, &placed("i", "p", status, own, 0.));
        // The column it holds, also the second one of its kind.
        assert_eq!(at("in_progress", "review"), 3);
        assert_eq!(at("in_progress", "building"), 2);
        // The id wins over the kind (the engine keeps the two alike; an odd record may not).
        assert_eq!(at("todo", "shipped"), 4);
        // No column of its own, or one that is gone: the first column of its kind.
        assert_eq!(at("in_progress", ""), 2);
        assert_eq!(at("in_progress", "gone"), 2);
        assert_eq!(at("done", ""), 4);
        // No column of its kind either: the first column.
        assert_eq!(at("hold", ""), 0);
        assert_eq!(at("canceled", "gone"), 0);
        assert_eq!(at("", ""), 0);
        // A column without an id (not saved yet) is nobody's own column.
        let unsaved = [column("", "todo"), column("", "done")];
        assert_eq!(shown_in(&unsaved, &placed("i", "p", "done", "", 0.)), 1);
        // The default six: every kind has its column, as an older engine shows them.
        let six = board::default_columns();
        for (place, kind) in board::KINDS.iter().enumerate() {
            assert_eq!(shown_in(&six, &placed("i", "p", kind, "", 0.)), place);
            assert_eq!(shown_by_kind(&six, kind), place);
        }
        assert_eq!(shown_by_kind(&six, "later"), 0, "a kind of a later engine");
    }

    #[test]
    fn the_cards_of_a_column_are_those_the_rule_puts_there() {
        let columns = [
            column("ideas", "backlog"),
            column("building", "in_progress"),
            column("review", "in_progress"),
        ];
        let issues = [
            placed("a", "p", "in_progress", "review", 2.),
            placed("b", "p", "in_progress", "", 1.),
            placed("c", "p", "in_progress", "review", 1.),
            placed("d", "p", "done", "", 1.),
            placed("e", "q", "in_progress", "review", 0.),
        ];
        let of_p = Scope::of("p");
        let ids = |at| {
            cards(&issues, &columns, at, &of_p)
                .iter()
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(2), ["c", "a"]);
        assert_eq!(ids(1), ["b"]);
        assert_eq!(ids(0), ["d"], "no column of its kind: the first one");
        // Every issue of the project is in exactly one column.
        let all: usize = (0..columns.len()).map(|at| ids(at).len()).sum();
        assert_eq!(all, 4);

        // All projects together: by kind alone. A column id of one project that happens to be
        // the id of another kind's column does not count.
        let six = board::default_columns();
        let mut odd = placed("f", "q", "in_progress", "todo", 3.);
        odd.number = 9;
        let issues = [issues.to_vec(), vec![odd]].concat();
        let ids = |at| {
            cards(&issues, &six, at, &Scope::default())
                .iter()
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(2), ["e", "b", "c", "a", "f"]);
        assert_eq!(ids(1), [] as [&str; 0]);
        assert_eq!(ids(4), ["d"]);
    }

    #[test]
    fn a_board_waits_for_the_columns_of_its_project_but_not_with_an_older_engine() {
        // The board is here, the columns of the project are not: nothing to draw them with yet.
        assert!(!columns_answered(false, Some(true)));
        assert!(!columns_answered(false, None), "the board itself has not answered");
        // The answer came (the project's own, the six kinds, or an error).
        assert!(columns_answered(true, Some(true)));
        // 0.5.5 sends no columns with its board: the six kinds, without waiting.
        assert!(columns_answered(false, Some(false)));
        assert!(columns_answered(true, Some(false)));
    }

    #[test]
    fn the_columns_of_a_newly_chosen_project_are_asked_for_at_once() {
        // Another project is chosen and nothing is here about its columns: now.
        assert!(columns_at_once(Some("b"), Some("a"), false));
        assert!(columns_at_once(Some("b"), None, false));
        // Once per choice: the same project does not start the poll again and again.
        assert!(!columns_at_once(Some("b"), Some("b"), false));
        // Its columns are here, or all projects are shown: the poll's own pace.
        assert!(!columns_at_once(Some("b"), Some("a"), true));
        assert!(!columns_at_once(None, Some("a"), false));
    }

    #[test]
    fn the_poll_asks_for_the_columns_of_the_project_that_settings_show() {
        let none = || None;
        // Settings > Board with a project picked there: that one, whatever the sidebar has.
        assert_eq!(columns_project(true, Some("b"), None, none), Some("b".into()));
        assert_eq!(columns_project(true, Some("b"), Some("a"), none), Some("b".into()));
        // Away from that page its pick does not count.
        assert_eq!(columns_project(false, Some("b"), Some("a"), none), Some("a".into()));
        assert_eq!(columns_project(false, Some("b"), None, none), None);
        // The board of all projects with an issue open: the project of the issue.
        assert_eq!(
            columns_project(false, None, None, || Some("c".into())),
            Some("c".into())
        );
        assert_eq!(columns_project(true, None, Some("a"), none), Some("a".into()));
        // An issue of a repository in the chosen folder has the columns of its own board.
        assert_eq!(
            columns_project(false, None, Some("a"), || Some("c".into())),
            Some("c".into())
        );
    }

    #[test]
    fn what_is_known_of_work_goes_with_the_worktree() {
        let mut issue = placed("i1", "a", "in_progress", "", 1.0);
        issue.worktree = Some("/w/a-1".into());
        assert!(after_kept(std::slice::from_ref(&issue), "i1"));
        assert!(!after_kept(std::slice::from_ref(&issue), "i2"), "an issue that is gone");
        // "Use a new worktree and branch": the pull request of the old branch is not its any more.
        issue.worktree = None;
        assert!(!after_kept(&[issue], "i1"));
    }

    #[test]
    fn a_new_issue_by_kind_takes_the_service_of_the_board() {
        let plain = json!({ "project_id": "a", "title": "Fix it", "status": "todo" });
        assert_eq!(new_issue_by_kind("a", "Fix it", "todo", None), plain);
        assert_eq!(new_issue_by_kind("a", "Fix it", "todo", Some("")), plain);
        assert_eq!(
            new_issue_by_kind("a", "Fix it", "todo", Some("services/api")),
            json!({ "project_id": "a", "title": "Fix it", "status": "todo", "service": "services/api" })
        );
    }

    #[test]
    fn the_columns_of_a_board_are_asked_for_on_arrival_and_then_seldom() {
        assert!(columns_due(None), "never asked");
        assert!(!columns_due(Some(Duration::from_secs(4))), "the next poll of the board");
        assert!(columns_due(Some(COLUMNS_EVERY)));
        assert!(COLUMNS_EVERY > EVERY, "not with every poll");
    }

    fn task(title: &str, done: bool, skip: bool) -> PlanTask {
        PlanTask {
            title: title.into(),
            done,
            skip,
            ..Default::default()
        }
    }

    #[test]
    fn an_approval_is_shown_as_the_first_task_the_engine_will_send() {
        let issue = Issue {
            tasks: vec![
                task("Read the card", true, false),
                task("Tests", false, true),
                task("Charge it", false, false),
            ],
            ..Default::default()
        };
        // The first one that is chosen and not done, with its place counted from one.
        assert_eq!(said_for("work", Some(&issue), "").as_ref(), "Task 3: Charge it");
        assert_eq!(said_for("work", Some(&issue), "  ").as_ref(), "Task 3: Charge it");
        // With words of the user's: the task, an empty line, the words, as the engine writes it.
        assert_eq!(
            said_for("work", Some(&issue), " Mind the tests\n").as_ref(),
            "Task 3: Charge it\n\nMind the tests"
        );
        // No task is left and there are words: the words alone.
        assert_eq!(
            said_for("work", Some(&Issue::default()), "Mind the tests").as_ref(),
            "Mind the tests"
        );
        // No task is left (the engine refuses then): the words of the button.
        assert_eq!(said_for("work", Some(&Issue::default()), "").as_ref(), "Do the work");
        // A run that is no approval is shown as before.
        assert_eq!(said_for("work", None, "").as_ref(), "Do the work");
        assert_eq!(said_for("plan", None, "").as_ref(), "Make a plan");
        assert_eq!(said_for("plan", None, "Keep it small").as_ref(), "Keep it small");
        // What is sent: the run request, with the queue for an approval and for going on.
        assert_eq!(
            board::run_body("work", true, ""),
            json!({ "mode": "work", "queue": true })
        );
        assert_eq!(board::run_body("work", false, ""), json!({ "mode": "work" }));
    }

    #[test]
    fn a_refine_runs_from_the_click_on_and_an_accepted_one_becomes_the_task() {
        let started = refine_started(2);
        assert!(started.is_running() && started.place() == Some(2));
        assert!(started.title.is_empty() && started.error.is_none());
        // The engine did not take it: shown as failed, with its words.
        let refused = refine_refused(2, "no such task".into());
        assert!(refused.is_failed() && refused.place() == Some(2));
        assert_eq!(refused.error.as_deref(), Some("no such task"));

        let tasks = vec![task("Read the card", true, false), task("Charge it", false, true)];
        let proposal = Refine {
            task: 1,
            state: "done".into(),
            title: "Charge it once".into(),
            files: vec!["src/charge.rs".into()],
            detail: "Check: the second try is refused.".into(),
            by: "codex".into(),
            ..Default::default()
        };
        let after = accepted(&tasks, &proposal, None).unwrap();
        assert_eq!(after[0], tasks[0], "the others are as they were");
        assert_eq!(
            board::tasks_fields(&after[1..]),
            json!({ "tasks": [{ "title": "Charge it once", "files": ["src/charge.rs"], "done": false,
                "detail": "Check: the second try is refused.", "skip": true }] }),
            "the proposal's words, the task's own choice"
        );
        // Nothing to accept: it still runs, it failed, or its task is gone.
        assert_eq!(accepted(&tasks, &started, None), None);
        assert_eq!(accepted(&tasks, &refused, None), None);
        let gone = Refine {
            task: 5,
            ..proposal.clone()
        };
        assert_eq!(accepted(&tasks, &gone, None), None);
        let odd = Refine { task: -1, ..proposal };
        assert_eq!(accepted(&tasks, &odd, None), None);
    }

    #[test]
    fn an_accept_the_engine_does_not_take_leaves_the_proposal_in_sight() {
        let tasks = vec![task("Read the card", true, false), task("Charge it", false, true)];
        let proposal = Refine {
            task: 1,
            state: "done".into(),
            title: "Charge it once".into(),
            files: vec!["src/charge.rs".into()],
            detail: "Check: the second try is refused.".into(),
            by: "codex".into(),
            ..Default::default()
        };
        let asked = AskedFor::seen(&tasks, &proposal);
        let (kept, sent) = Accepting::of(&tasks, &proposal, asked.as_ref()).unwrap();
        assert_eq!(Some(&sent), accepted(&tasks, &proposal, asked.as_ref()).as_ref());
        assert_eq!((kept.at, &kept.before, &kept.shown), (1, &tasks[1], &sent[1]));
        // The accept shows at once: the task is the proposal, and the proposal is out of sight.
        let mut shown = sent.clone();
        let (mut refines, mut asks) = (HashMap::new(), HashMap::new());

        // The engine did not take the tasks. It still has the proposal: the task is shown as
        // it stood before, and the proposal is there again with the task it was asked for.
        kept.take_back(&mut shown);
        assert_eq!(shown, tasks);
        kept.clone().put_back("a", &mut refines, &mut asks);
        assert_eq!(refines.get("a"), Some(&proposal));
        assert_eq!(asks.get("a"), asked.as_ref());
        // It can be accepted once more: the same list would be sent.
        assert_eq!(
            Accepting::of(&shown, &refines["a"], asks.get("a")).map(|(_, list)| list),
            Some(sent.clone())
        );

        // Something else changed the task meanwhile: that is not taken back.
        let mut changed = sent.clone();
        changed[1].title = "Charge it twice".into();
        kept.take_back(&mut changed);
        assert_eq!(changed[1].title, "Charge it twice");
        // The mark of another task was changed meanwhile: that stays as it is.
        let mut marked = sent.clone();
        marked[0].done = false;
        kept.take_back(&mut marked);
        assert_eq!((marked[0].done, &marked[1]), (false, &tasks[1]));
        // Another rewrite was asked for meanwhile: the newer one stays.
        let newer = refine_started(0);
        let mut refines = HashMap::from([("a".to_string(), newer.clone())]);
        let mut asks = HashMap::new();
        kept.put_back("a", &mut refines, &mut asks);
        assert_eq!(refines.get("a"), Some(&newer));
        assert!(asks.is_empty());

        // Nothing is kept of what cannot be accepted.
        assert_eq!(Accepting::of(&tasks, &refine_started(1), None), None);
        assert_eq!(Accepting::of(&tasks[..1], &proposal, None), None);
    }

    #[test]
    fn a_proposal_is_out_of_date_when_another_title_stands_at_its_place() {
        let tasks = vec![
            task("Read the card", false, false),
            task("Charge it", false, false),
            task("Tests", false, false),
        ];
        let proposal = Refine {
            task: 1,
            state: "done".into(),
            title: "Charge it once".into(),
            ..Default::default()
        };
        // Asked for the second task, "Charge it".
        let asked = AskedFor::seen(&tasks, &proposal).unwrap();
        assert_eq!((asked.at, asked.title.as_str()), (1, "Charge it"));
        assert!(!out_of_date(&tasks, &proposal, Some(&asked)));
        assert!(accepted(&tasks, &proposal, Some(&asked)).is_some());
        // A tick, a choice, other files or another detail of that task change nothing of it.
        let mut marked = tasks.clone();
        (marked[1].skip, marked[1].detail) = (true, "Refuse the second try.".into());
        assert!(!out_of_date(&marked, &proposal, Some(&asked)));

        // The first task was removed: "Tests" stands at the place now.
        let removed = tasks[1..].to_vec();
        assert!(out_of_date(&removed, &proposal, Some(&asked)));
        assert_eq!(
            accepted(&removed, &proposal, Some(&asked)),
            None,
            "it would change the wrong task"
        );
        // A task was put in front, or the list was put in another order.
        let added = [vec![task("Plan it", false, false)], tasks.clone()].concat();
        assert!(out_of_date(&added, &proposal, Some(&asked)));
        let sorted = vec![tasks[1].clone(), tasks[0].clone(), tasks[2].clone()];
        assert!(out_of_date(&sorted, &proposal, Some(&asked)));
        // The plan was written anew, or the title at the place was changed by hand.
        let mut renamed = tasks.clone();
        renamed[1].title = "Charge the saved card".into();
        assert!(out_of_date(&renamed, &proposal, Some(&asked)));
        assert_eq!(accepted(&renamed, &proposal, Some(&asked)), None);
        // The list is shorter than the place: no task is there at all, whatever was kept.
        assert!(out_of_date(&tasks[..1], &proposal, Some(&asked)));
        assert!(out_of_date(&tasks[..1], &proposal, None));
        assert_eq!(AskedFor::seen(&tasks[..1], &proposal), None);
        // It holds while the model still writes, and for one that failed.
        let running = refine_started(1);
        assert!(out_of_date(&renamed, &running, Some(&asked)));
        assert!(!out_of_date(&tasks, &running, Some(&asked)));

        // Nothing was kept (the proposal came from the engine first), or what was kept is of
        // another place: the title cannot say anything.
        assert!(!out_of_date(&renamed, &proposal, None));
        let other = AskedFor {
            at: 2,
            title: "Tests".into(),
        };
        assert!(!out_of_date(&renamed, &proposal, Some(&other)));
    }

    #[test]
    fn a_change_of_the_tasks_is_made_from_the_newest_list_and_changes_one_thing() {
        // What a view drew a moment ago.
        let drawn = vec![
            task("Read the card", false, false),
            task("Charge it", false, false),
            task("Tests", false, true),
        ];
        // Meanwhile the engine ticked the first task: its turn of the queue ended well.
        let mut newest = drawn.clone();
        newest[0].done = true;

        let words = TaskChange::Words {
            at: 1,
            title: "Charge it once".into(),
            files: vec!["src/charge.rs".into()],
            detail: "Check: the second try is refused.".into(),
        };
        let changes = [
            TaskChange::Tick { at: 2, done: true },
            TaskChange::Choose { at: 2, on: true },
            TaskChange::Choose { at: 1, on: false },
            TaskChange::ChooseAll { on: false },
            words.clone(),
        ];
        for change in &changes {
            let sent = change.on(&newest).unwrap();
            assert!(sent[0].done, "the engine's tick is kept: {change:?}");
            assert_eq!(sent[0], newest[0], "{change:?}");
            // The list of the older copy would have taken the tick away.
            let stale = change.on(&drawn).unwrap();
            assert!(!stale[0].done);
            assert_ne!(sent, stale, "{change:?}");
        }
        // Each one changes the one thing it means.
        let ticked = changes[0].on(&newest).unwrap();
        assert_eq!((ticked[2].done, &ticked[..2]), (true, &newest[..2]));
        let left_out = changes[2].on(&newest).unwrap();
        assert!(left_out[1].skip && left_out[2] == newest[2]);
        let none = changes[3].on(&newest).unwrap();
        assert_eq!(none.iter().map(|t| t.skip).collect::<Vec<_>>(), [false, true, true]);
        // New words keep the tick and the choice the newest list has for that task.
        let mut chosen_since = newest.clone();
        chosen_since[1].skip = true;
        let saved = words.on(&chosen_since).unwrap();
        assert_eq!(saved[1].title, "Charge it once");
        assert!(saved[1].skip && !saved[1].done, "the choice made meanwhile stays");
        assert_eq!((&saved[0], &saved[2]), (&chosen_since[0], &chosen_since[2]));

        // Nothing changes: nothing is sent.
        assert_eq!(TaskChange::Tick { at: 0, done: true }.on(&newest), None);
        assert_eq!(TaskChange::Choose { at: 0, on: false }.on(&newest), None, "it is done");
        assert_eq!(TaskChange::Tick { at: 9, done: true }.on(&newest), None, "no such task");
        let same = TaskChange::Words {
            at: 1,
            title: "Charge it".into(),
            files: Vec::new(),
            detail: String::new(),
        };
        assert_eq!(same.on(&newest), None);
        let untitled = TaskChange::Words {
            at: 1,
            title: " ".into(),
            files: Vec::new(),
            detail: String::new(),
        };
        assert_eq!(untitled.on(&newest), None, "a task needs a title");
        // An accepted proposal is put into the newest list too.
        let proposal = Refine {
            task: 1,
            state: "done".into(),
            title: "Charge it once".into(),
            ..Default::default()
        };
        assert!(accepted(&newest, &proposal, None).unwrap()[0].done);
    }

    #[test]
    fn a_card_lands_between_its_new_neighbours() {
        let column = [("a", 1.), ("b", 2.), ("c", 5.)];
        let alone = |position| (position, Vec::new());
        assert_eq!(place_before(&column, Some("a")), alone(0.));
        assert_eq!(place_before(&column, Some("b")), alone(1.5));
        assert_eq!(place_before(&column, Some("c")), alone(3.5));
        assert_eq!(place_before(&column, None), alone(6.));
        assert_eq!(place_before(&column, Some("gone")), alone(6.));
        assert_eq!(place_before(&[], None), alone(1.));
    }

    #[test]
    fn a_card_lands_between_two_that_stand_at_one_place() {
        // Two projects on one board, and each has counted from 1.
        let column = [("a", 1.), ("b", 2.), ("c", 2.), ("d", 2.), ("e", 3.)];
        let to = |id: &str, position: f64| (id.to_string(), position);
        assert_eq!(
            place_before(&column, Some("c")),
            (2.25, vec![to("c", 2.5), to("d", 2.75)])
        );
        assert_eq!(place_before(&column[..3], Some("c")).1, vec![to("c", 2. + 2. / 3.)]);
        assert_eq!(place_before(&column, Some("b")), (1.5, Vec::new()));
    }

    #[test]
    fn columns_hold_one_project_in_order() {
        let issue = |id: &str, project: &str, status: &str, position: f64| Issue {
            id: id.into(),
            project_id: project.into(),
            status: status.into(),
            position,
            ..Default::default()
        };
        let issues = [
            issue("a", "p", "todo", 2.),
            issue("b", "p", "todo", 1.),
            issue("c", "q", "todo", 0.),
            issue("d", "p", "done", 0.),
        ];
        let ids = |scope: &Scope| {
            sorted(&issues, "todo", scope)
                .iter()
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&Scope::of("p")), ["b", "a"]);
        assert_eq!(ids(&Scope::default()), ["c", "b", "a"]);
    }
}
