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
//! A change shows at once and is sent in the background; the daemon's answer replaces the row. A
//! poll that was on its way while something changed is thrown away, so a card never jumps back
//! (`pending.rs`).
//! Titles, texts and plans are the user's: never logged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use super::after::{AfterFacts, Ask};
use super::pending::{Pending, not_started};
use crate::api::board::{
    self, After, BoardContext, BoardResponse, Column, ColumnsResponse, Issue, IssueRun, PlanTask, Routes,
};
use crate::api::providers::Use;
use crate::api::{ApiError, Client};
use crate::state::{AppState, RepoTab};
use crate::ui::composer::Unsent;
use crate::ui::projects::data::{Fetch, delete, fetch, fetch_slow, post, post_slow};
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
/// that page, which need not be the chosen one; else the chosen project, else the project of
/// the issue whose page is open.
fn columns_project(
    settings: bool,
    picked: Option<&str>,
    chosen: Option<&str>,
    of_issue: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let picked = picked.filter(|_| settings).map(str::to_string);
    picked.or_else(|| chosen.map(str::to_string)).or_else(of_issue)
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

    /// GitHub is being asked about the pull request of this issue.
    pub fn after_checking(&self, issue: &str) -> bool {
        self.after.is_checking(issue)
    }

    /// Open issues of a project.
    pub fn open_count(&self, project: &str) -> usize {
        self.issues()
            .iter()
            .filter(|i| i.project_id == project && i.is_open())
            .count()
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
                    this.ask_after(cx);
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

    /// The project whose columns are shown, when it is time to ask for them: the chosen one, or
    /// the one of the issue whose page is open. With the hash of the answer that is known.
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

    /// Puts an issue into a column of its project's board (by the column's id), in front of
    /// `before` or at its end. The issue takes the kind of the column as its status.
    pub fn move_to_column(&mut self, id: &str, column: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(id) else { return };
        let columns = self.columns(Some(&issue.project_id));
        let Some(at) = columns.iter().position(|c| c.id == column) else {
            return;
        };
        let there = cards(self.issues(), &columns, at, Some(&issue.project_id));
        let stays = before.is_none() && there.last().is_some_and(|last| last.id == id);
        if before == Some(id) || stays {
            return;
        }
        let others: Vec<(&str, f64)> = there
            .into_iter()
            .filter(|i| i.id != id)
            .map(|i| (i.id.as_str(), i.position))
            .collect();
        let position = position_before(&others, before);
        let column = columns[at].clone();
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
        if before == Some(id) || (stays && before.is_none() && self.is_last(issue)) {
            return;
        }
        let project = issue.project_id.clone();
        let column: Vec<(&str, f64)> = sorted(self.issues(), kind, Some(&project))
            .into_iter()
            .filter(|i| i.id != id)
            .map(|i| (i.id.as_str(), i.position))
            .collect();
        let position = position_before(&column, before);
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

    /// Replaces the steps of an issue's plan: edited, put in another order, or ticked.
    pub fn set_tasks(&mut self, id: &str, tasks: Vec<PlanTask>, cx: &mut Context<Self>) {
        let patch = board::tasks_fields(&tasks);
        self.edit_issue(id, patch, |issue| issue.tasks = tasks, cx);
    }

    /// Ticks the step at `at` of an issue's plan, or takes the tick away.
    pub fn tick_task(&mut self, id: &str, at: usize, done: bool, cx: &mut Context<Self>) {
        let Some(mut tasks) = self.issue(id).map(|issue| issue.tasks.clone()) else {
            return;
        };
        match tasks.get_mut(at) {
            Some(task) if task.done != done => task.done = done,
            _ => return,
        }
        self.set_tasks(id, tasks, cx);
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

    fn is_last(&self, issue: &Issue) -> bool {
        sorted(self.issues(), &issue.status, Some(&issue.project_id))
            .last()
            .is_some_and(|last| last.id == issue.id)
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
        let path = board::run_path(id);
        let mut body = json!({ "mode": mode });
        let said = match message.trim() {
            "" => words(mode).into(),
            message => SharedString::from(message.to_string()),
        };
        let mut unsent = None;
        if !message.is_empty() {
            body["message"] = message.clone().into();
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
                    }
                }
            }
        };
        self.call(move |c| post_slow::<Issue>(c, &path, &body), answered, cx);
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

/// The issues shown in the column at `at` of `columns`, in their order: those of one project on
/// its own board, or (`None`) those of every project by their kind.
pub fn cards<'a>(issues: &'a [Issue], columns: &[Column], at: usize, project: Option<&str>) -> Vec<&'a Issue> {
    let here = |issue: &&Issue| match project {
        Some(project) => issue.project_id == project && shown_in(columns, issue) == at,
        None => shown_by_kind(columns, &issue.status) == at,
    };
    let mut column: Vec<&Issue> = issues.iter().filter(here).collect();
    column.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.number.cmp(&b.number)));
    column
}

/// The issues of a kind in their order, of one project or of all.
pub fn sorted<'a>(issues: &'a [Issue], status: &str, project: Option<&str>) -> Vec<&'a Issue> {
    let mut column: Vec<&Issue> = issues
        .iter()
        .filter(|i| i.status == status && project.is_none_or(|p| i.project_id == p))
        .collect();
    column.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.number.cmp(&b.number)));
    column
}

/// A position in front of `before` (or after the last card) among `column`'s cards.
fn position_before(column: &[(&str, f64)], before: Option<&str>) -> f64 {
    let at = before
        .and_then(|id| column.iter().position(|(other, _)| *other == id))
        .unwrap_or(column.len());
    let after = column.get(at).map(|(_, p)| *p);
    match (at.checked_sub(1).map(|i| column[i].1), after) {
        (Some(previous), Some(next)) => (previous + next) / 2.,
        (Some(previous), None) => previous + 1.,
        (None, Some(next)) => next - 1.,
        (None, None) => 1.,
    }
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
        let ids = |at, project| {
            cards(&issues, &columns, at, project)
                .iter()
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(2, Some("p")), ["c", "a"]);
        assert_eq!(ids(1, Some("p")), ["b"]);
        assert_eq!(ids(0, Some("p")), ["d"], "no column of its kind: the first one");
        // Every issue of the project is in exactly one column.
        let all: usize = (0..columns.len()).map(|at| ids(at, Some("p")).len()).sum();
        assert_eq!(all, 4);

        // All projects together: by kind alone. A column id of one project that happens to be
        // the id of another kind's column does not count.
        let six = board::default_columns();
        let mut odd = placed("f", "q", "in_progress", "todo", 3.);
        odd.number = 9;
        let issues = [issues.to_vec(), vec![odd]].concat();
        let ids = |at| {
            cards(&issues, &six, at, None)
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

    #[test]
    fn a_card_lands_between_its_new_neighbours() {
        let column = [("a", 1.), ("b", 2.), ("c", 5.)];
        assert_eq!(position_before(&column, Some("a")), 0.);
        assert_eq!(position_before(&column, Some("b")), 1.5);
        assert_eq!(position_before(&column, Some("c")), 3.5);
        assert_eq!(position_before(&column, None), 6.);
        assert_eq!(position_before(&column, Some("gone")), 6.);
        assert_eq!(position_before(&[], None), 1.);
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
        let ids = |project| {
            sorted(&issues, "todo", project)
                .iter()
                .map(|i| i.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("p")), ["b", "a"]);
        assert_eq!(ids(None), ["c", "b", "a"]);
    }
}
