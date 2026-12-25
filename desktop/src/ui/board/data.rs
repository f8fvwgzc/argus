//! The board's data: `GET board` (every project at once, filtered here, so switching boards needs
//! no request) and every change to an issue or a context.
//!
//! A change shows at once and is sent in the background; the daemon's answer replaces the row. A
//! poll that was on its way while something changed is thrown away, so a card never jumps back
//! (`pending.rs`).
//! Titles, texts and plans are the user's: never logged.

use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use super::pending::{Pending, not_started};
use crate::api::board::{self, BoardContext, BoardResponse, Issue, IssueRun, Routes};
use crate::api::providers::Use;
use crate::api::{ApiError, Client};
use crate::state::{AppState, Section};
use crate::ui::composer::Unsent;
use crate::ui::projects::data::{Fetch, delete, fetch, post, post_slow};
use crate::ui::widgets::{Tone, unix_now};

/// How often the board is asked for while it is shown, and while a model works on an issue.
const EVERY: Duration = Duration::from_secs(4);
const EVERY_RUNNING: Duration = Duration::from_secs(1);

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

    /// Asks while the board is shown or a model works on an issue, in a visible window.
    fn wanted(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        state.main_window_visible && (state.place.section == Section::Board || self.any_running())
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.wanted(cx) {
            self.poll = None;
        } else if self.poll.is_none() {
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
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { fetch::<BoardResponse>(&client, board::board_path(), previous) })
                    .await;
                let next = weak.update(cx, |this, cx| {
                    this.apply(answer, changes, cx);
                    if !this.wanted(cx) {
                        this.poll = None;
                        return None;
                    }
                    Some(if this.any_running() { EVERY_RUNNING } else { EVERY })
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

    /// Creates an issue; `open` shows its page once it exists.
    pub fn create_issue(&mut self, project: &str, title: String, status: &str, open: bool, cx: &mut Context<Self>) {
        let body = json!({ "project_id": project, "title": title, "status": status });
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

    /// Puts an issue into a column, in front of `before` or at its end.
    pub fn move_issue(&mut self, id: &str, status: &str, before: Option<&str>, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(id) else { return };
        if before == Some(id) || (issue.status == status && before.is_none() && self.is_last(issue)) {
            return;
        }
        let project = issue.project_id.clone();
        let column: Vec<(&str, f64)> = sorted(self.issues(), status, Some(&project))
            .into_iter()
            .filter(|i| i.id != id)
            .map(|i| (i.id.as_str(), i.position))
            .collect();
        let position = position_before(&column, before);
        let status = status.to_string();
        self.edit_issue(
            id,
            json!({ "status": status, "position": position }),
            |issue| {
                issue.status = status.clone();
                issue.position = position;
            },
            cx,
        );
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

/// The issues of a column in their order, of one project or of all.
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
