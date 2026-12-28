//! The sheet of one task of a plan, at the right edge of the window ([`theme::SHEET`] wide, no
//! scrim: the list behind it stays usable, and a click on another row shows that task).
//!
//! Its head says which task it is and steps to the one before and after. Two tabs:
//!
//! - **Task.** "Do this task" (chosen for the run, saved at once like the box of its row), and
//!   the title, the files (one on a line) and the detail as fields. A change by hand is saved
//!   with **Save** and taken back with **Discard**; it is never lost silently: what was typed
//!   and not saved is kept per task while another task or nothing is shown, and is there again
//!   when the task is opened.
//!   Under the fields, **Your ideas** and **Refine**: a model rewrites this one task after them.
//!   While it writes, a line says who, and the fields are read only; its answer is shown **with
//!   marks** over the task as it is (`marks.rs`), for title, files and detail, with **Accept**
//!   (the task becomes the proposal), **Reject**, and **Edit first** (the proposal goes into the
//!   fields, to be changed and saved). A refine that failed says why and offers to try again. A
//!   proposal names its task by its place in the list: when the plan changed since it was asked
//!   for and another title stands there, it is shown as **out of date**, without marks, and can
//!   only be dismissed.
//!
//!   **Whose the fields are** ([`news`]). The fields follow the task: when it changes elsewhere,
//!   when a proposal is accepted, and when the engine took a save in a form of its own, they
//!   show the task as it is then. They keep what the user typed in three cases only: it is not
//!   saved yet; a save was not taken (the task is again what it was before it); or another task
//!   took the place, and then the typed words are kept to be read, are not saved over that task,
//!   and the sheet says so. When the task that was shown is gone (the list is shorter now), what
//!   was typed for it is kept as its draft and the last task is shown with its own ([`gone`]).
//!   A proposal is never laid over words that are typed and not saved, and "Edit first" and
//!   "Accept" never replace such words: the fields stay in sight, with a line that says a
//!   proposal waits. A detail that is longer than the engine keeps is not saved: the sheet
//!   counts its characters.
//! - **Whole plan.** The whole answer of the model that wrote the plan, as it is read in a
//!   conversation.
//!
//! **A task that is done, or that the model works on now, is read and not changed**
//! ([`locked`]): its title, files and detail stand as text, and it takes no ideas. The model has
//! the one it works on as it was sent; a change would not reach it. A task that waits for its
//! turn, or was left out, is changed and refined after the approval as before it. A done task
//! whose mark is taken away ("Not done" here, its check or its box in the list) can be changed
//! again. Before the approval "Done already" here gives a task that mark ([`done_already`]), so
//! that a mark taken away by mistake is set again.
//!
//! [`TaskSheet`] is the content of the sheet and holds its fields. The page of the issue keeps
//! one and shows it with [`open`]; it closes itself when its issue is no longer on the screen.
//! Titles, files, details and ideas are the user's and the model's: nothing here logs them.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::text::TextViewState;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::BoardData;
use super::data::TaskChange;
use super::marks::{self, Span};
use super::plan::{self, Mark};
use crate::api::board::{Issue, PlanTask, Refine};
use crate::api::providers::provider_name;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::words;
use crate::ui::providers::Auto;
use crate::ui::widgets::{self, DotState, Tone};
use crate::ui::{icons, overlay, parts};

/// What the sheet shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// One task, to read, change and refine.
    Task,
    /// The whole answer of the model that wrote the plan.
    Plan,
}

/// What was typed for a task and not saved or sent, kept while the task is not shown.
#[derive(Debug, Clone, Default, PartialEq)]
struct Draft {
    /// The task it was typed for.
    of: PlanTask,
    /// Title, files and detail as they stand in the fields; `None`: as the task has them.
    fields: Option<[String; 3]>,
    ideas: String,
    /// The fields were typed for a task that another one took the place of ([`News::Replaced`]).
    replaced: bool,
}

impl Draft {
    /// Nothing was typed: there is nothing to keep.
    fn is_empty(&self) -> bool {
        self.fields.is_none() && self.ideas.trim().is_empty()
    }

    /// It is still for this task: the task says what it said when the draft was typed. A plan
    /// that was written anew has other tasks in the same places; what was typed for the old ones
    /// belongs to none of them. A tick or a choice changes nothing of that.
    fn fits(&self, task: &PlanTask) -> bool {
        same_words(&self.of, task)
    }
}

/// Two tasks say the same: title, files and detail. Their ticks and choices may differ.
fn same_words(a: &PlanTask, b: &PlanTask) -> bool {
    (&a.title, &a.files, &a.detail) == (&b.title, &b.files, &b.detail)
}

/// The longest detail of a task, in characters. The engine cuts a longer one there without a
/// word, so the sheet does not send one.
const DETAIL_MAX: usize = 4_000;

/// The files of the field: one path on a line; empty lines are none, and a path that is named
/// twice counts once, as the engine keeps it.
fn files_of(text: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !files.iter().any(|known| known == line) {
            files.push(line.to_string());
        }
    }
    files
}

/// The title of the field as the engine keeps it: on one line, one space between its words.
fn title_of(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The detail of the field as the engine keeps it: without the space around it.
fn detail_of(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

/// How many characters the detail in the field has, when that is more than a task keeps.
fn too_long(detail: &str) -> Option<usize> {
    Some(detail_of(detail).chars().count()).filter(|count| *count > DETAIL_MAX)
}

/// What the sheet says of a detail of `count` characters that is too long to be saved.
fn too_long_words(count: usize) -> String {
    format!(
        "The detail has {} characters, at most {}.",
        widgets::n(count),
        widgets::n(DETAIL_MAX)
    )
}

/// The files of a task as the field shows them.
fn files_text(files: &[String]) -> String {
    files.join("\n")
}

/// The task with what stands in the fields, in the form the engine keeps a task in: what it
/// answers to a save is then what was sent. Its tick and its choice stay.
fn edited(task: &PlanTask, title: &str, files: &str, detail: &str) -> PlanTask {
    PlanTask {
        title: title_of(title),
        files: files_of(files),
        detail: detail_of(detail),
        ..task.clone()
    }
}

/// The task as the fields would show it and give it back: what is compared with what stands
/// in them, so that a task with a space at its end is not "changed" the moment it is opened.
fn as_fields(task: &PlanTask) -> PlanTask {
    edited(task, &task.title, &files_text(&task.files), &task.detail)
}

/// The plan as it is read in the sheet: with the ends of its lines kept, so that the files of
/// a task stand under it as the model wrote them, not behind its title.
fn as_written(plan: &str) -> String {
    let lines: Vec<&str> = plan.lines().collect();
    let mut text = String::with_capacity(plan.len() + lines.len() * 2);
    for (at, line) in lines.iter().enumerate() {
        text.push_str(line.trim_end());
        let next = lines.get(at + 1).map(|next| next.trim());
        // Two spaces at the end of a line keep its end; not before an empty line, a heading,
        // or the next point of a list, which begin anew by themselves.
        let begins = |next: &str| {
            let number = next.trim_start_matches(|c: char| c.is_ascii_digit());
            next.is_empty()
                || next.starts_with(['#', '-', '*', '`', '|', '>'])
                || (number.len() < next.len() && number.starts_with(['.', ')']))
        };
        if !line.trim().is_empty()
            && !line.trim_start().starts_with(['#', '`', '|'])
            && next.is_some_and(|n| !begins(n))
        {
            text.push_str("  ");
        }
        if at + 1 < lines.len() {
            text.push('\n');
        }
    }
    text
}

/// "Task 2 of 5"; "Plan" for a plan without tasks.
fn head_line(at: usize, all: usize) -> String {
    match all {
        0 => "Plan".into(),
        all => format!("Task {} of {all}", at.min(all - 1) + 1),
    }
}

/// Who rewrites a task: the one the engine names with its answer, else the one the plans of
/// this issue go to. Empty when neither is known.
fn refiner(refine: Option<&Refine>, issue: &Issue) -> String {
    match refine.map(|refine| refine.by.as_str()).filter(|by| !by.is_empty()) {
        Some(by) => provider_name(by).to_string(),
        None => issue.routes.plan.provider.clone(),
    }
}

/// The model that would rewrite a task, as the model picker of the page names it: the model of
/// the route the plans of this issue take, without its level ("GPT-6-Luna"). Its provider when
/// the engine names no model; empty when it names neither.
fn model_named(issue: &Issue) -> String {
    let route = &issue.routes.plan;
    let model = route.label.split(" · ").next().unwrap_or_default().trim();
    if model.is_empty() {
        route.provider.clone()
    } else {
        model.to_string()
    }
}

/// The words of the button that asks for a rewrite: "Refine with GPT-6-Luna".
fn refine_label(again: bool, who: &str) -> String {
    let verb = if again { "Refine again" } else { "Refine" };
    match who {
        "" => verb.to_string(),
        who => format!("{verb} with {who}"),
    }
}

/// The place of another task than the one at `at` that a model rewrites right now. The engine
/// takes one rewrite for an issue at a time: a second one is refused until the first has ended
/// or is stopped. One that has ended (a proposal, or a failure) makes room for the next.
fn rewritten_elsewhere(refine: Option<&Refine>, at: usize) -> Option<usize> {
    let refine = refine.filter(|refine| refine.is_running())?;
    refine.place().filter(|place| *place != at)
}

/// Why a rewrite cannot be asked for now; `None` when the button works. `busy`: the place of
/// another task that is being rewritten ([`rewritten_elsewhere`]).
fn cannot_refine(issue: &Issue, unsaved: bool, ideas: &str, busy: Option<usize>) -> Option<String> {
    if let Some(error) = &issue.routes.plan.error {
        return Some(error.replace('`', ""));
    }
    if let Some(at) = busy {
        return Some(format!(
            "Task {} is being rewritten. Wait for it, or stop it there.",
            at + 1
        ));
    }
    if unsaved {
        return Some("Save or discard your changes first: the model rewrites the task as it is saved.".into());
    }
    ideas
        .trim()
        .is_empty()
        .then(|| "Write your ideas for this task first.".into())
}

/// What the sheet says of a proposal whose task is no longer the one at its place.
const OUT_OF_DATE: &str = "The plan changed since this was asked for.";

/// What the fields say when another task took the place of the one they were typed for.
const REPLACED: &str = "The plan changed while you typed this. Discard it to see the task as it is now.";

/// What the button says that takes the mark of a done task away.
const NOT_DONE: &str = "Take the mark away: the task can be chosen and changed again";

/// What the button says that marks a task as done before the approval.
const MARK_DONE: &str = "Mark this task as done. It goes to no run.";

/// What the sheet says over the fields while a proposal waits under words that are not saved.
const PROPOSAL_WAITS: &str = "A proposal for this task waits. Save or discard your change to see it.";

/// What "Save" last sent, and the task as it stood before that.
#[derive(Debug, Clone, PartialEq)]
struct Saved {
    before: PlanTask,
    sent: PlanTask,
}

/// What the fields do when the task at their place is not the one they were last compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    /// Nothing: only its tick or its choice changed, or it says now what the fields say (the
    /// user's own save shows).
    Same,
    /// They show the task as it is now. They held nothing of the user's: the task was changed
    /// elsewhere, a proposal was accepted, or the engine took a save in a form of its own.
    Fill,
    /// "Save" was not taken: the task is again what it was before it. The fields keep what was
    /// typed, as a change that is not saved.
    Refused,
    /// They hold words typed for a task that said something else: the plan was written anew,
    /// or the list was changed. The words stay to be read and are not saved over this task.
    Replaced,
}

/// What becomes of the fields. `filled`: the task they were last compared with. `task`: the one
/// at the place now. `fields`: `filled` with what stands in the fields. `saved`: what "Save"
/// last sent, while no other news of the task came since.
///
/// A task that says what "Save" last sent is the user's own save, also when more was typed
/// since and an answer to an older save was shown in between: it is never "another task".
///
/// Typed words are for a task with the title, files and detail it had when they were typed, as
/// a draft of a closed task is ([`Draft::fits`]): a title that stayed over another detail is no
/// reason to save the old detail over the new one.
fn news(filled: &PlanTask, task: &PlanTask, fields: &PlanTask, saved: Option<&Saved>) -> News {
    if same_words(filled, task) {
        return News::Same;
    }
    let typed = !same_words(fields, &as_fields(filled));
    let back = saved.is_some_and(|saved| same_words(task, &saved.before));
    let own = saved.is_some_and(|saved| same_words(task, &saved.sent));
    match (typed, back) {
        (true, _) if own || same_words(fields, &as_fields(task)) => News::Same,
        (_, true) => News::Refused,
        (true, false) => News::Replaced,
        (false, false) => News::Fill,
    }
}

/// What "Save" last sent still counts after this news. A task that is again what it was before
/// the save ([`News::Refused`]) may be the answer to an older save of the user's, with the
/// answer to the last one still to come: what was sent is kept, so that this answer is known
/// as the user's own save. Fields that follow the task, or hold words for another one, end it.
fn still_sent(news: News) -> bool {
    matches!(news, News::Same | News::Refused)
}

/// The drafts that are kept, by issue and place of the task.
type Drafts = HashMap<(SharedString, usize), Draft>;

/// Keeps what was typed for the task at a place; a draft that holds nothing takes the one that
/// was kept there away.
fn keep(drafts: &mut Drafts, key: (SharedString, usize), draft: Draft) {
    if draft.is_empty() {
        drafts.remove(&key);
    } else {
        drafts.insert(key, draft);
    }
}

/// What was typed for `task` at this place before, taken out of the drafts; nothing when the
/// draft there was typed for another task ([`Draft::fits`]).
fn kept(drafts: &mut Drafts, key: &(SharedString, usize), task: &PlanTask) -> Draft {
    let draft = drafts.remove(key);
    draft.filter(|draft| draft.fits(task)).unwrap_or_default()
}

/// The task at the open place is gone: the list has only `all` tasks now (one at least).
/// `typed`: that place, and what the fields and the ideas hold for its task. It is kept as the
/// draft of that task at its own place, and is there again if the task comes back. It is not
/// shown under another task, where "Refine" would send the ideas for that one, and it is not
/// written over what was typed for the last task before. Gives the place of the last task,
/// which is shown with its own draft.
fn gone(drafts: &mut Drafts, typed: Option<((SharedString, usize), Draft)>, all: usize) -> usize {
    if let Some((key, typed)) = typed {
        keep(drafts, key, typed);
    }
    all.saturating_sub(1)
}

/// The task that was shown stands at the end of a list that got shorter: a task before it
/// was taken out, and the last task says what the fields were filled from. It is the same
/// task at a lower place, so it keeps what was typed for it.
fn moved_to_end(filled: Option<&PlanTask>, last: &PlanTask) -> bool {
    filled.is_some_and(|filled| same_words(filled, last))
}

/// What "Done already" sends for the task at `at`: the mark of a done task. Only before the
/// approval, and only for a task that is not done: a mark that was taken away there ("Not
/// done", or the check in the list) is set again with it. After the approval the box of the
/// task in the list does that.
fn done_already(issue: &Issue, at: usize) -> Option<TaskChange> {
    matches!(plan::mark(issue, at), Mark::Chosen(_)).then_some(TaskChange::Tick { at, done: true })
}

/// The proposal stands in the place of the fields: there is one with its marks, and the fields
/// hold no words that are typed and not saved. Over such words it waits: "Edit first" would
/// replace them and "Accept" would leave them over another task, both without a word.
fn shows_proposal(now: Refining, marks: bool, typed: bool) -> bool {
    now == Refining::Proposed && marks && !typed
}

/// The fields take no typing: a model rewrites this task now. It rewrites the task as it is
/// saved, and what was typed meanwhile would stand under its proposal.
fn fields_off(now: Refining) -> bool {
    now == Refining::Running
}

/// The task at `at` is read and not changed: it is done, or the model works on it now.
fn locked(issue: &Issue, at: usize) -> bool {
    matches!(plan::mark(issue, at), Mark::Done | Mark::AtWork)
}

/// The page keeps room for the open sheet at its right, so that the list of tasks and the bar
/// at the foot stay in view beside it: in a wide window. In a narrow one the sheet lies over the
/// page.
pub fn keeps_room(open: bool, window: f32) -> bool {
    open && window >= theme::LIST_GIVES_WAY
}

/// What is said in the sheet of one task about the refine of another one, which is at `at`.
/// `out_of_date`: the plan changed since it was asked for.
fn elsewhere(refine: Option<&Refine>, at: usize, out_of_date: bool) -> String {
    let n = at + 1;
    match refine {
        Some(_) if out_of_date => format!("The proposal at task {n} is out of date"),
        Some(refine) if refine.is_running() => format!("Task {n} is being rewritten"),
        Some(refine) if refine.is_failed() => format!("Task {n} was not rewritten"),
        _ => format!("Task {n} has a proposal"),
    }
}

/// What a model does with the task that is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refining {
    /// Nothing, or something for another task.
    No,
    Running,
    /// Its proposal waits.
    Proposed,
    Failed,
    /// The plan changed since the rewrite was asked for: whatever became of it, it is not for
    /// the task that stands here now, and can only be dismissed.
    OutOfDate,
}

/// `all`: how many tasks the plan has. `out_of_date`: the plan changed since the refine was
/// asked for (`BoardData::refine_out_of_date`).
fn refining(refine: Option<&Refine>, at: usize, all: usize, out_of_date: bool) -> Refining {
    let here = |refine: &&Refine| match refine.place() {
        Some(place) if place < all => place == at,
        // No task stands at its place any more: it is of none, and is shown with whichever
        // task is open, so that it can be dismissed.
        _ => out_of_date,
    };
    match refine.filter(here) {
        None => Refining::No,
        Some(_) if out_of_date => Refining::OutOfDate,
        Some(refine) if refine.is_running() => Refining::Running,
        Some(refine) if refine.is_failed() => Refining::Failed,
        Some(_) => Refining::Proposed,
    }
}

/// The marks of a proposal over its task: title, files and detail.
struct Marks {
    of: (PlanTask, Refine),
    title: Vec<Span>,
    files: Vec<Span>,
    detail: Vec<Span>,
}

impl Marks {
    fn new(task: &PlanTask, refine: &Refine) -> Self {
        Self {
            of: (task.clone(), refine.clone()),
            title: marks::diff(&task.title, &refine.title),
            files: marks::diff(&files_text(&task.files), &files_text(&refine.files)),
            detail: marks::diff(&task.detail, &refine.detail),
        }
    }

    fn any(&self) -> bool {
        [&self.title, &self.files, &self.detail]
            .into_iter()
            .any(|spans| marks::changed(spans))
    }
}

/// The content of the sheet.
pub struct TaskSheet {
    state: Entity<AppState>,
    data: Entity<BoardData>,
    issue: Option<SharedString>,
    at: usize,
    tab: Tab,
    /// The sheet is on the screen.
    open: bool,
    title: Entity<InputState>,
    files: Entity<TextareaState>,
    detail: Entity<TextareaState>,
    ideas: Entity<TextareaState>,
    /// The task the fields were last compared with: news of it goes into the fields only while
    /// they still show this.
    filled: Option<PlanTask>,
    /// What "Save" last sent, until other news of the task comes. When the engine does not
    /// take it, the task goes back to what it was: the fields then keep what was typed, as a
    /// change that is not saved ([`news`]).
    saved: Option<Saved>,
    /// Another task took the place of the one the fields were typed for ([`News::Replaced`]):
    /// they are not saved over it.
    replaced: bool,
    drafts: Drafts,
    /// The ideas a rewrite was last asked with, per task: "Try again" sends them again.
    sent: HashMap<(SharedString, usize), String>,
    plan_text: Entity<TextViewState>,
    plan_shown: SharedString,
    marks: Option<Marks>,
    _subscriptions: Vec<Subscription>,
}

impl TaskSheet {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("What is to do"));
        let files = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .placeholder("One path on a line")
        });
        let detail = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 14)
                .placeholder("What to do, and how to check it")
        });
        let ideas = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder("What should be different in this task?")
        });
        let plan_text = cx.new(|cx| TextViewState::markdown("", cx));
        // Enter in the title saves the task; ⌘Enter in a field of several lines does what its
        // field is for.
        let typed = |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.save(cx),
            _ => {}
        };
        let typed_area =
            |this: &mut Self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { secondary: true, .. } => this.save(cx),
                _ => {}
            };
        let typed_ideas =
            |this: &mut Self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { secondary: true, .. } => this.refine(false, cx),
                _ => {}
            };
        let subscriptions = vec![
            cx.observe_in(&data, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.subscribe(&title, typed),
            cx.subscribe(&files, typed_area),
            cx.subscribe(&detail, typed_area),
            cx.subscribe(&ideas, typed_ideas),
        ];
        Self {
            state,
            data,
            issue: None,
            at: 0,
            tab: Tab::Task,
            open: false,
            title,
            files,
            detail,
            ideas,
            filled: None,
            saved: None,
            replaced: false,
            drafts: HashMap::new(),
            sent: HashMap::new(),
            plan_text,
            plan_shown: "".into(),
            marks: None,
            _subscriptions: subscriptions,
        }
    }

    fn issue<'a>(&self, cx: &'a App) -> Option<&'a Issue> {
        self.data.read(cx).issue(self.issue.as_ref()?)
    }

    fn key(&self) -> Option<(SharedString, usize)> {
        Some((self.issue.clone()?, self.at))
    }

    /// The task of this issue that is open in the sheet, for its row in the list.
    pub fn shown_task(&self, issue: &str) -> Option<usize> {
        let here = self.open && self.tab == Tab::Task && self.issue.as_deref() == Some(issue);
        here.then_some(self.at)
    }

    /// The sheet is on the screen with this issue.
    pub fn is_open(&self, issue: &str) -> bool {
        self.open && self.issue.as_deref() == Some(issue)
    }

    /// The open sheet holds a change of a task of this issue that is not saved. An approval
    /// would send the task as it is saved, without what was typed: it waits for the user to
    /// save or discard.
    pub fn holds_unsaved(&self, issue: &str, cx: &App) -> bool {
        self.is_open(issue) && self.holds_typed(cx)
    }

    /// The plan of this issue changed since the refine it has was asked for.
    fn out_of_date(&self, issue: &str, cx: &App) -> bool {
        self.data.read(cx).refine_out_of_date(issue)
    }

    /// Takes the sheet away; what was typed in it and not saved is kept for the next time.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.closed(cx);
            window.close_sheet(cx);
        }
    }

    /// What the head of the sheet says, the place of the task, and how many there are.
    fn head(&self, cx: &App) -> (String, usize, usize) {
        let all = self.issue(cx).map_or(0, |issue| issue.tasks.len());
        (head_line(self.at, all), self.at, all)
    }

    /// The task as the fields have it now.
    fn in_fields(&self, task: &PlanTask, cx: &App) -> PlanTask {
        edited(
            task,
            &self.title.read(cx).value(),
            &self.files.read(cx).value(),
            &self.detail.read(cx).value(),
        )
    }

    /// The fields hold something that is not saved.
    fn unsaved(&self, task: &PlanTask, cx: &App) -> bool {
        self.in_fields(task, cx) != as_fields(task)
    }

    fn fill(&mut self, [title, files, detail]: [String; 3], window: &mut Window, cx: &mut Context<Self>) {
        self.title.update(cx, |input, cx| input.set_value(title, window, cx));
        self.files.update(cx, |input, cx| input.set_value(files, window, cx));
        self.detail.update(cx, |input, cx| input.set_value(detail, window, cx));
    }

    fn fill_from(&mut self, task: &PlanTask, window: &mut Window, cx: &mut Context<Self>) {
        let fields = [task.title.clone(), files_text(&task.files), task.detail.clone()];
        self.fill(fields, window, cx);
    }

    /// What the fields and the ideas hold for the task that is shown, as its draft.
    fn typed(&self, cx: &App) -> Option<Draft> {
        let task = self.filled.clone()?;
        let fields = self.unsaved(&task, cx).then(|| {
            [
                self.title.read(cx).value().to_string(),
                self.files.read(cx).value().to_string(),
                self.detail.read(cx).value().to_string(),
            ]
        });
        Some(Draft {
            of: task,
            replaced: self.replaced && fields.is_some(),
            fields,
            ideas: self.ideas.read(cx).value().to_string(),
        })
    }

    /// Keeps what was typed for the task that is shown, for when it is shown again.
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        if let (Some(key), Some(draft)) = (self.key(), self.typed(cx)) {
            keep(&mut self.drafts, key, draft);
        }
    }

    /// Shows a task of an issue, or its whole plan. The sheet itself is on the screen already
    /// (see [`open`]).
    fn show(&mut self, issue: &str, at: usize, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let turned = self.issue.as_deref() != Some(issue) || self.at != at;
        if turned {
            self.keep_draft(cx);
            (self.issue, self.at) = (Some(issue.to_string().into()), at);
            (self.filled, self.saved, self.marks, self.replaced) = (None, None, None, false);
        }
        (self.tab, self.open) = (tab, true);
        self.follow(window, cx);
        cx.notify();
    }

    /// Follows the issue while the sheet is open: closes the sheet when the issue is no longer
    /// on the screen, and takes news of the task into the fields unless something else was
    /// typed there.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        if !window.has_active_sheet(cx) {
            // Something else took the sheet away.
            self.closed(cx);
            return;
        }
        let on_screen = self.state.read(cx).place.open_issue() == self.issue.as_ref();
        let Some(issue) = self.issue(cx).filter(|_| on_screen).cloned() else {
            self.close(window, cx);
            return;
        };
        if self.plan_shown.as_ref() != issue.plan {
            self.plan_shown = issue.plan.clone().into();
            let written = as_written(&issue.plan);
            self.plan_text.update(cx, |text, cx| text.set_text(&written, cx));
        }
        if issue.tasks.is_empty() {
            // No task is left to show the fields for. What was typed is kept as the draft of
            // the task it was typed for, and is there again if that task comes back.
            self.keep_draft(cx);
            (self.at, self.filled, self.saved, self.marks) = (0, None, None, None);
            cx.notify();
            return;
        }
        if self.at >= issue.tasks.len() {
            let last = issue.tasks.len() - 1;
            if moved_to_end(self.filled.as_ref(), &issue.tasks[last]) {
                // A task before it was taken out: the same task, one place lower.
                self.at = last;
            } else {
                // The task that was shown is gone: what was typed for it is kept as its draft,
                // and the last task is shown with what was typed for that one before ([`gone`]).
                let typed = self.key().zip(self.typed(cx));
                self.at = gone(&mut self.drafts, typed, issue.tasks.len());
                (self.filled, self.saved) = (None, None);
            }
        }
        let task = issue.tasks[self.at].clone();
        match self.filled.clone() {
            Some(filled) if filled == task => {}
            // The task changed elsewhere, or was saved: the fields follow unless they hold
            // something of the user's own ([`news`]).
            Some(filled) => {
                let fields = self.in_fields(&filled, cx);
                let news = news(&filled, &task, &fields, self.saved.as_ref());
                match news {
                    News::Same => {}
                    News::Fill => self.fill_from(&task, window, cx),
                    News::Refused => {}
                    News::Replaced => self.replaced = true,
                }
                if !still_sent(news) {
                    self.saved = None;
                }
                self.filled = Some(task.clone());
            }
            None => {
                let draft = self.key().map(|key| kept(&mut self.drafts, &key, &task));
                let draft = draft.unwrap_or_default();
                self.replaced = draft.replaced;
                match draft.fields {
                    Some(fields) => self.fill(fields, window, cx),
                    None => self.fill_from(&task, window, cx),
                }
                self.ideas
                    .update(cx, |input, cx| input.set_value(draft.ideas, window, cx));
                self.filled = Some(task.clone());
            }
        }
        if self.replaced && !self.unsaved(&task, cx) {
            self.replaced = false;
        }
        let (refine, stale) = (self.data.read(cx).refine_of(&issue.id), self.out_of_date(&issue.id, cx));
        let all = issue.tasks.len();
        let proposal = refine.filter(|refine| refining(Some(refine), self.at, all, stale) == Refining::Proposed);
        let fresh = |marks: &Marks| proposal.is_some_and(|refine| marks.of.0 == task && marks.of.1 == *refine);
        if !self.marks.as_ref().is_some_and(fresh) {
            self.marks = proposal.map(|refine| Marks::new(&task, refine));
        }
        cx.notify();
    }

    /// The sheet was closed by its button or by Escape.
    fn closed(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.keep_draft(cx);
        self.filled = None;
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx) else { return };
        let (id, all) = (issue.id.clone(), issue.tasks.len());
        let to = self.at.saturating_add_signed(by);
        if to < all && to != self.at {
            self.show(&id, to, Tab::Task, window, cx);
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx) else { return };
        let Some(task) = issue.tasks.get(self.at) else { return };
        if locked(issue, self.at) || self.replaced {
            return;
        }
        let new = self.in_fields(task, cx);
        if new.title.is_empty() || new == *task || too_long(&new.detail).is_some() {
            return;
        }
        let id = issue.id.clone();
        self.saved = Some(Saved {
            before: task.clone(),
            sent: new.clone(),
        });
        // The words alone are sent: the list they go into is the one the board has then.
        let change = TaskChange::Words {
            at: self.at,
            title: new.title,
            files: new.files,
            detail: new.detail,
        };
        self.data.update(cx, |data, cx| data.change_tasks(&id, change, cx));
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.issue(cx).and_then(|issue| issue.tasks.get(self.at)).cloned();
        if let Some(task) = task {
            (self.saved, self.replaced) = (None, false);
            self.fill_from(&task, window, cx);
            cx.notify();
        }
    }

    /// Asks for a rewrite with the ideas in the field; `again`: with those it was last asked
    /// with when the field is empty.
    fn refine(&mut self, again: bool, cx: &mut Context<Self>) {
        let Some(key) = self.key() else { return };
        // What turns the button off stops the key too.
        let Some(issue) = self.issue(cx) else { return };
        let Some(task) = issue.tasks.get(self.at) else { return };
        let stale = self.out_of_date(&issue.id, cx);
        let now = refining(
            self.data.read(cx).refine_of(&issue.id),
            self.at,
            issue.tasks.len(),
            stale,
        );
        let busy = rewritten_elsewhere(self.data.read(cx).refine_of(&issue.id), self.at);
        let waits = matches!(now, Refining::Running | Refining::OutOfDate) || busy.is_some();
        if waits || locked(issue, self.at) || issue.routes.plan.error.is_some() || self.unsaved(task, cx) {
            return;
        }
        let mut note = self.ideas.read(cx).value().trim().to_string();
        if note.is_empty() && again {
            note = self.sent.get(&key).cloned().unwrap_or_default();
        }
        if note.is_empty() {
            return;
        }
        self.sent.insert(key.clone(), note.clone());
        self.data.update(cx, |data, cx| data.refine(&key.0, key.1, note, cx));
    }

    fn drop_refine(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.issue.clone() {
            self.data.update(cx, |data, cx| data.drop_refine(&id, cx));
        }
    }

    /// The fields of the task that is shown hold words that are typed and not saved. A proposal
    /// is not laid over them, and neither "Accept" nor "Edit first" replaces them.
    fn holds_typed(&self, cx: &App) -> bool {
        let task = self.issue(cx).and_then(|of| Some((of, of.tasks.get(self.at)?)));
        task.is_some_and(|(of, task)| !locked(of, self.at) && self.unsaved(task, cx))
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.key() else { return };
        if self.out_of_date(&key.0, cx) || self.holds_typed(cx) {
            return;
        }
        // The task becomes the proposal: whatever was saved before is not the user's any more.
        self.saved = None;
        self.sent.remove(&key);
        self.ideas.update(cx, |input, cx| input.set_value("", window, cx));
        self.data.update(cx, |data, cx| data.accept_refine(&key.0, cx));
    }

    /// "Edit first": the proposal goes into the fields, where it is changed and saved by hand.
    /// Not over words that are typed there and not saved.
    fn edit_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx) else { return };
        if self.out_of_date(&issue.id, cx) || self.holds_typed(cx) {
            return;
        }
        let refine = self.data.read(cx).refine_of(&issue.id);
        let proposed = issue
            .tasks
            .get(self.at)
            .zip(refine)
            .map(|(task, refine)| refine.applied_to(task));
        if let Some(proposed) = proposed {
            self.saved = None;
            self.fill_from(&proposed, window, cx);
            self.drop_refine(cx);
        }
    }

    // ---------------------------------------------------------------- drawing

    /// The name of a field.
    fn label(text: &'static str, p: &Palette) -> gpui::Div {
        div()
            .text_size(theme::LABEL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.dim)
            .child(text)
    }

    /// A button of the sheet's own size.
    fn button(id: &'static str, label: impl Into<SharedString>) -> Button {
        Button::new(id).label(label.into()).rounded(theme::RADIUS_BUTTON)
    }

    /// "Do this task", or what is true of a task that takes no choice.
    fn choice(&self, issue: &Issue, task: &PlanTask, p: &Palette) -> AnyElement {
        let said = |icon: AnyElement, text: &'static str| {
            h_flex()
                .h(plan::LINE)
                .gap(theme::SM)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(icon)
                .child(text)
                .into_any_element()
        };
        match plan::mark(issue, self.at) {
            Mark::Done => {
                let (data, id) = (self.data.clone(), issue.id.clone());
                let undo = plan::click(issue, self.at).map(|change| {
                    Button::new("task-sheet-not-done")
                        .label("Not done")
                        .ghost()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .tooltip(NOT_DONE)
                        .on_click(move |_, _, cx| {
                            data.update(cx, |data, cx| data.change_tasks(&id, change.clone(), cx));
                        })
                });
                h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(
                        div().flex_1().min_w_0().child(said(
                            icons::dense::check()
                                .size(px(12.))
                                .text_color(p.success)
                                .into_any_element(),
                            "Done",
                        )),
                    )
                    .children(undo)
                    .into_any_element()
            }
            Mark::AtWork => said(
                widgets::state_dot("task-sheet-at-work", DotState::Working, p),
                "The model works on this task now",
            ),
            _ => {
                let (data, id, at) = (self.data.clone(), issue.id.clone(), self.at);
                let done = done_already(issue, self.at).map(|change| {
                    let (data, id) = (self.data.clone(), issue.id.clone());
                    Button::new("task-sheet-done-already")
                        .label("Done already")
                        .ghost()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .tooltip(MARK_DONE)
                        .on_click(move |_, _, cx| {
                            data.update(cx, |data, cx| data.change_tasks(&id, change.clone(), cx));
                        })
                });
                h_flex()
                    .w_full()
                    .h(plan::LINE)
                    .justify_between()
                    .gap(theme::SM)
                    .child(
                        Checkbox::new("task-sheet-chosen")
                            .label("Do this task")
                            .checked(!task.skip)
                            .on_click(move |on: &bool, _, cx| {
                                data.update(cx, |data, cx| data.choose_task(&id, at, *on, cx));
                            }),
                    )
                    .children(done)
                    .into_any_element()
            }
        }
    }

    /// Title, files and detail as fields, and Save and Discard while they hold a change.
    /// `now`: what a model does with this task. While it rewrites the task the fields are read
    /// only, so that its proposal finds nothing typed under it; a proposal that waits under
    /// typed words all the same is named over them.
    fn fields(&self, task: &PlanTask, now: Refining, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mono = theme::mono(cx);
        let field = |name: &'static str, input: AnyElement| {
            v_flex()
                .w_full()
                .gap(theme::XS)
                .child(Self::label(name, p))
                .child(input)
        };
        let unsaved = self.unsaved(task, cx);
        let untitled = self.title.read(cx).value().trim().is_empty();
        let long = too_long(&self.detail.read(cx).value());
        let replaced = self.replaced;
        let save = unsaved.then(|| {
            let said = match (replaced, untitled, long) {
                (true, _, _) => REPLACED.to_string(),
                (false, true, _) => "A task needs a title".to_string(),
                (false, false, Some(count)) => too_long_words(count),
                (false, false, None) => "Not saved".to_string(),
            };
            h_flex()
                .w_full()
                .gap(theme::SM)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::CAPTION)
                        .text_color(p.warn)
                        .child(said),
                )
                .child(
                    Self::button("task-sheet-discard", "Discard")
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
                )
                .child(
                    Self::button("task-sheet-save", "Save")
                        .primary()
                        .disabled(untitled || replaced || long.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
        });
        let waits = (unsaved && now == Refining::Proposed).then(|| widgets::text_banner(Tone::Warn, PROPOSAL_WAITS, p));
        let off = fields_off(now);
        v_flex()
            .w_full()
            .gap(theme::MD)
            .children(waits)
            .child(field("Title", Input::new(&self.title).disabled(off).into_any_element()))
            .child(field(
                "Files",
                div()
                    .w_full()
                    .font_family(mono)
                    .child(Textarea::new(&self.files).disabled(off))
                    .into_any_element(),
            ))
            .child(field(
                "Detail",
                Textarea::new(&self.detail).disabled(off).into_any_element(),
            ))
            .children(save)
            .into_any_element()
    }

    /// Title, files and detail as text, for a task that is not changed now ([`locked`]).
    /// `at_work`: the model works on it now.
    fn read(&self, task: &PlanTask, at_work: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let why = match at_work {
            true => "It was sent as it stands here. Stop the run to change it.",
            false => "A task that is done is not changed. Take its mark away to change it.",
        };
        let mono = theme::mono(cx);
        let part = |name: &'static str, text: String, shown: gpui::Div| {
            let empty = text.trim().is_empty();
            v_flex().w_full().gap(theme::XS).child(Self::label(name, p)).child(
                shown
                    .w_full()
                    .min_w_0()
                    .text_color(if empty { p.dim } else { p.ink })
                    .child(if empty { "None".to_string() } else { text }),
            )
        };
        v_flex()
            .w_full()
            .gap(theme::MD)
            .child(part(
                "Title",
                task.title.clone(),
                div().text_size(theme::BODY).font_weight(FontWeight::MEDIUM),
            ))
            .child(part(
                "Files",
                files_text(&task.files),
                div()
                    .font_family(mono)
                    .text_size(theme::MONO)
                    .line_height(relative(1.6)),
            ))
            .child(part(
                "Detail",
                task.detail.clone(),
                div().text_size(theme::MESSAGE).line_height(relative(1.6)),
            ))
            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(why))
            .into_any_element()
    }

    /// The proposal with its marks over the task as it is, and what to do with it.
    fn proposal(&self, who: &str, marks: &Marks, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mono = theme::mono(cx);
        let legend = [
            Span {
                kind: marks::Kind::Gone,
                text: "goes".into(),
            },
            Span {
                kind: marks::Kind::Same,
                text: "  ".into(),
            },
            Span {
                kind: marks::Kind::New,
                text: "comes".into(),
            },
        ];
        let head = h_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::CAPTION)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .child(match who {
                        "" => "Proposal".to_string(),
                        who => format!("{who} proposes"),
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(marks::text(&legend, p)),
            );
        let part = |name: &'static str, spans: &[Span], shown: gpui::Div| {
            let empty = spans.is_empty();
            v_flex().w_full().gap(theme::XS).child(Self::label(name, p)).child(
                shown
                    .w_full()
                    .min_w_0()
                    .text_color(if empty { p.dim } else { p.ink })
                    .map(|shown| match empty {
                        true => shown.child("None"),
                        false => shown.child(marks::text(spans, p)),
                    }),
            )
        };
        let same = (!marks.any()).then(|| {
            div()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child("The proposal is the task as it is.")
        });
        let actions = h_flex()
            .w_full()
            .justify_end()
            .gap(theme::SM)
            .child(
                Self::button("task-sheet-reject", "Reject")
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.drop_refine(cx))),
            )
            .child(
                Self::button("task-sheet-edit-first", "Edit first")
                    .tooltip("Put the proposal into the fields, to change it before it is saved")
                    .on_click(cx.listener(|this, _, window, cx| this.edit_first(window, cx))),
            )
            .child(
                Self::button("task-sheet-accept", "Accept")
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.accept(window, cx))),
            );
        v_flex()
            .w_full()
            .gap(theme::MD)
            .child(
                v_flex()
                    .w_full()
                    .p(theme::MD)
                    .gap(theme::MD)
                    .rounded(theme::RADIUS_ROW)
                    .border_1()
                    .border_color(p.hairline)
                    .bg(Hsla { a: 0.45, ..p.muted })
                    .child(head)
                    .child(part(
                        "Title",
                        &marks.title,
                        div().text_size(theme::BODY).font_weight(FontWeight::MEDIUM),
                    ))
                    .child(part(
                        "Files",
                        &marks.files,
                        div()
                            .font_family(mono)
                            .text_size(theme::MONO)
                            .line_height(relative(1.6)),
                    ))
                    .child(part(
                        "Detail",
                        &marks.detail,
                        div().text_size(theme::MESSAGE).line_height(relative(1.6)),
                    ))
                    .children(same),
            )
            .child(actions)
            .into_any_element()
    }

    /// "Your ideas" and what asks for a rewrite, or says how one goes.
    fn ideas(&self, issue: &Issue, task: &PlanTask, now: Refining, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let refine = self.data.read(cx).refine_of(&issue.id);
        let who = refiner(refine.filter(|_| now != Refining::No), issue);
        let typed = self.ideas.read(cx).value().to_string();
        let foot = match now {
            Refining::Running => h_flex()
                .w_full()
                .gap(theme::SM)
                .child(widgets::state_dot("task-sheet-refining", DotState::Working, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child(match who.as_str() {
                            "" => "Rewriting this task".to_string(),
                            who => format!("{who} rewrites this task"),
                        }),
                )
                .child(
                    Self::button("task-sheet-refine-stop", "Stop")
                        .icon(icons::dense::stop().size(px(12.)))
                        .on_click(cx.listener(|this, _, _, cx| this.drop_refine(cx))),
                )
                .into_any_element(),
            Refining::Failed => {
                let error = refine.and_then(|refine| refine.error.as_deref()).unwrap_or_default();
                let why = match widgets::readable_error(error).as_str() {
                    "" => "The task was not rewritten.".to_string(),
                    why => format!("The task was not rewritten. {why}"),
                };
                // The ideas of the field, else those it was last asked with.
                let last = self.key().and_then(|key| self.sent.get(&key).cloned());
                let ideas = if typed.trim().is_empty() {
                    last.unwrap_or_default()
                } else {
                    typed.clone()
                };
                let off = cannot_refine(issue, self.unsaved(task, cx), &ideas, None);
                v_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(widgets::text_banner(Tone::Bad, why, p))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(theme::SM)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(theme::LABEL)
                                    .text_color(p.dim)
                                    .children(off.clone()),
                            )
                            .child(
                                Self::button("task-sheet-refine-dismiss", "Dismiss")
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.drop_refine(cx))),
                            )
                            .child(
                                Self::button("task-sheet-refine-again", "Try again")
                                    .disabled(off.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.refine(true, cx))),
                            ),
                    )
                    .into_any_element()
            }
            // One that is out of date is not drawn here: see [`Self::stale`].
            Refining::No | Refining::Proposed | Refining::OutOfDate => {
                let busy = rewritten_elsewhere(refine, self.at);
                let off = cannot_refine(issue, self.unsaved(task, cx), &typed, busy);
                let what = match &off {
                    Some(why) => why.clone(),
                    None => Auto::of(&[("Refine", &issue.routes.plan)]).why.join("\n"),
                };
                // A proposal for another task of this plan waits, or is being written: the
                // engine keeps one. Asking here takes the place of one that has ended; one that
                // is still written must end or be stopped first.
                let other = refine.and_then(Refine::place).filter(|at| *at != self.at);
                let stale = self.out_of_date(&issue.id, cx);
                let other = other.filter(|at| *at < issue.tasks.len()).map(|at| {
                    let id = issue.id.clone();
                    Button::new("task-sheet-refine-other")
                        .label(elsewhere(refine, at, stale))
                        .ghost()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .tooltip(match busy {
                            Some(_) => "Show that task. A rewrite here can be asked for when that one has ended.",
                            None => "Show that task. Asking for a rewrite here takes the place of that proposal.",
                        })
                        .on_click(cx.listener(move |this, _, window, cx| this.show(&id, at, Tab::Task, window, cx)))
                });
                // Why the button is off, when it is not for the empty field over it.
                let said = off
                    .clone()
                    .filter(|_| !typed.trim().is_empty() || busy.is_some() || self.unsaved(task, cx));
                h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .children(other)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .children(said),
                    )
                    .child(
                        Self::button(
                            "task-sheet-refine",
                            refine_label(now == Refining::Proposed, &model_named(issue)),
                        )
                        .map(|b| if now == Refining::Proposed { b } else { b.primary() })
                        .disabled(off.is_some())
                        .when(!what.is_empty(), |b| b.tooltip(widgets::folded(&what)))
                        .on_click(cx.listener(|this, _, _, cx| this.refine(false, cx))),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(Self::label("Your ideas", p))
                    .child(Textarea::new(&self.ideas).disabled(now == Refining::Running)),
            )
            .child(foot)
            .into_any_element()
    }

    /// A refine that is out of date, in place of "Your ideas": that the plan changed,
    /// "Dismiss", which drops it in the engine too and stops one that still runs, and what
    /// was proposed (as plain words: marks over another task would say nothing true).
    fn stale(&self, refine: &Refine, who: &str, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mono = theme::mono(cx);
        let part = |name: &'static str, text: String, shown: gpui::Div| {
            let empty = text.trim().is_empty();
            v_flex().w_full().gap(theme::XS).child(Self::label(name, p)).child(
                shown
                    .w_full()
                    .min_w_0()
                    .text_color(p.dim)
                    .child(if empty { "None".to_string() } else { text }),
            )
        };
        let proposed = refine.is_done().then(|| {
            v_flex()
                .w_full()
                .p(theme::MD)
                .gap(theme::MD)
                .rounded(theme::RADIUS_ROW)
                .border_1()
                .border_color(p.hairline)
                .bg(Hsla { a: 0.45, ..p.muted })
                .child(
                    div()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.dim)
                        .child(match who {
                            "" => "Proposal".to_string(),
                            who => format!("{who} proposed"),
                        }),
                )
                .child(part(
                    "Title",
                    refine.title.clone(),
                    div().text_size(theme::BODY).font_weight(FontWeight::MEDIUM),
                ))
                .child(part(
                    "Files",
                    files_text(&refine.files),
                    div()
                        .font_family(mono)
                        .text_size(theme::MONO)
                        .line_height(relative(1.6)),
                ))
                .child(part(
                    "Detail",
                    refine.detail.clone(),
                    div().text_size(theme::MESSAGE).line_height(relative(1.6)),
                ))
        });
        v_flex()
            .w_full()
            .gap(theme::MD)
            .child(widgets::text_banner(Tone::Warn, OUT_OF_DATE, p))
            // The button stands over what was proposed: it is reached without scrolling.
            .child(
                h_flex().w_full().justify_end().child(
                    Self::button("task-sheet-refine-dismiss", "Dismiss")
                        .on_click(cx.listener(|this, _, _, cx| this.drop_refine(cx))),
                ),
            )
            .children(proposed)
            .into_any_element()
    }

    /// The tab "Task".
    fn task(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(task) = issue.tasks.get(self.at) else {
            return div()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child("This plan has no list of tasks. Its text is under Whole plan.")
                .into_any_element();
        };
        // A copy: what is drawn under the fields needs it after they took the context.
        let refine = self.data.read(cx).refine_of(&issue.id).cloned();
        let refine = refine.as_ref();
        let now = refining(refine, self.at, issue.tasks.len(), self.out_of_date(&issue.id, cx));
        let locked = locked(issue, self.at);
        // A proposal takes the place of the fields, but never of words in them that are typed
        // and not saved: those stay in sight until they are saved or discarded.
        let typed = !locked && self.unsaved(task, cx);
        let body = match &self.marks {
            Some(marks) if shows_proposal(now, true, typed) => self.proposal(&refiner(refine, issue), marks, p, cx),
            _ if locked => self.read(task, plan::mark(issue, self.at) == Mark::AtWork, p, cx),
            _ => self.fields(task, now, p, cx),
        };
        // A task that is read takes no ideas; a proposal from before is still answered. One
        // that is out of date stands in place of the ideas until it is dismissed.
        let under = match (now, refine) {
            (Refining::OutOfDate, Some(refine)) => Some(self.stale(refine, &refiner(Some(refine), issue), p, cx)),
            _ if !locked || now != Refining::No => Some(self.ideas(issue, task, now, p, cx)),
            _ => None,
        };
        let ideas = under.map(|under| {
            v_flex()
                .w_full()
                .gap(theme::LG)
                .child(div().w_full().h(px(1.)).flex_none().bg(p.hairline))
                .child(under)
        });
        v_flex()
            .w_full()
            .gap(theme::LG)
            .child(self.choice(issue, task, p))
            .child(body)
            .children(ideas)
            .into_any_element()
    }
}

impl Render for TaskSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            return div().into_any_element();
        };
        let view = cx.entity();
        let tabs = parts::text_tabs(
            "task-sheet-tabs",
            vec![("Task".into(), None), ("Whole plan".into(), None)],
            if self.tab == Tab::Task { 0 } else { 1 },
            &p,
            move |ix, _, cx| {
                view.update(cx, |this, cx| {
                    this.tab = if ix == 0 { Tab::Task } else { Tab::Plan };
                    cx.notify();
                })
            },
        );
        let content = match self.tab {
            Tab::Task => self.task(&issue, &p, cx),
            Tab::Plan if issue.plan.is_empty() => div()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child("No plan was written yet.")
                .into_any_element(),
            Tab::Plan => words(&self.plan_text).into_any_element(),
        };
        v_flex()
            .w_full()
            .pb(theme::XL)
            .gap(theme::LG)
            .child(div().w_full().border_b_1().border_color(p.hairline).child(tabs))
            .child(content)
            .into_any_element()
    }
}

/// Shows a task of an issue in the sheet, on `tab`. The sheet comes in from the right edge; one
/// that is open already only changes what it shows.
pub fn open(view: &Entity<TaskSheet>, issue: &str, at: usize, tab: Tab, window: &mut Window, cx: &mut App) {
    if !(view.read(cx).open && window.has_active_sheet(cx)) {
        put_up(view, window, cx);
    }
    view.update(cx, |sheet, cx| sheet.show(issue, at, tab, window, cx));
}

/// Puts the sheet on the screen with `view` as what it shows.
fn put_up(view: &Entity<TaskSheet>, window: &mut Window, cx: &mut App) {
    let view = view.clone();
    window.open_sheet(cx, move |sheet, _, cx| {
        let (label, at, all) = view.read(cx).head(cx);
        let step = |id: &'static str, by: isize, off: bool| {
            let view = view.clone();
            let (icon, words) = match by {
                1 => (icons::chevron_right(), "Next task"),
                _ => (icons::chevron_left(), "Previous task"),
            };
            parts::icon_button(id, icon.size(px(14.)), words)
                .disabled(off)
                .on_click(move |_, window, cx| view.update(cx, |sheet, cx| sheet.step(by, window, cx)))
        };
        let head = h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme::XS)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_features(theme::tabular())
                    .child(overlay::sheet_title(label)),
            )
            .when(all > 1, |head| {
                head.child(step("task-sheet-previous", -1, at == 0))
                    .child(step("task-sheet-next", 1, at + 1 >= all))
            });
        let closed = view.clone();
        // The one shape of a sheet: no scrim, so the list of tasks behind it stays usable.
        overlay::sheet(sheet, overlay::Side::Standard, cx)
            .title(head)
            .on_close(move |_, _, cx| closed.update(cx, |sheet, cx| sheet.closed(cx)))
            .child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> PlanTask {
        PlanTask {
            title: "Say who presses what and where".into(),
            files: vec!["docs/release.md".into(), "docs/roles.md".into()],
            detail: "Name the role for each step.\nCheck: every step has one.".into(),
            done: false,
            skip: true,
        }
    }

    #[test]
    fn the_fields_give_the_task_back_as_it_was_and_keep_its_marks() {
        let task = task();
        // What the fields show of a task is that task.
        assert_eq!(files_text(&task.files), "docs/release.md\ndocs/roles.md");
        assert_eq!(as_fields(&task), task);
        assert_eq!(edited(&task, &task.title, &files_text(&task.files), &task.detail), task);
        // A change of each field; the choice and the tick are not the fields' to change.
        let new = edited(
            &task,
            "  Say who signs off ",
            "docs/release.md\n\n  docs/sign-off.md  \n",
            "One line.\n",
        );
        assert_eq!(new.title, "Say who signs off");
        assert_eq!(new.files, ["docs/release.md", "docs/sign-off.md"]);
        assert_eq!(new.detail, "One line.");
        assert!(new.skip && !new.done);
        assert_ne!(new, task);
        // A task that came with spaces at its ends is not changed by being opened.
        let padded = PlanTask {
            title: " Tests ".into(),
            detail: "Run them.\n".into(),
            ..Default::default()
        };
        assert_eq!(
            edited(&padded, &padded.title, &files_text(&padded.files), &padded.detail),
            as_fields(&padded)
        );
        assert_eq!(files_of(""), [] as [&str; 0]);
        assert_eq!(files_of(" \n\n"), [] as [&str; 0]);
    }

    #[test]
    fn the_fields_give_a_task_in_the_form_the_engine_keeps_it_in() {
        // The engine puts a title on one line with one space between its words, keeps a path
        // once, and takes the space around a detail away. What is sent has that form already,
        // so its answer is what was sent and the fields have nothing to follow.
        let new = edited(
            &task(),
            " Say  who\tsigns\n off ",
            "docs/a.md\n docs/b.md \ndocs/a.md\n",
            "\r\n One line.\r\nTwo. \n",
        );
        assert_eq!(new.title, "Say who signs off");
        assert_eq!(new.files, ["docs/a.md", "docs/b.md"]);
        assert_eq!(new.detail, "One line.\nTwo.");

        // A detail is at most 4,000 characters: the engine cuts a longer one without a word, so
        // the sheet counts it and does not send it.
        assert_eq!(too_long(""), None);
        assert_eq!(too_long(&"x".repeat(DETAIL_MAX)), None);
        assert_eq!(too_long(&"x".repeat(DETAIL_MAX + 1)), Some(4_001));
        // Characters count, not bytes, and not the space around the text.
        assert_eq!(too_long(&"ü".repeat(DETAIL_MAX)), None);
        assert_eq!(too_long(&format!("  {}\n\n", "修".repeat(DETAIL_MAX))), None);
        assert_eq!(too_long(&"修".repeat(4_512)), Some(4_512));
        assert_eq!(too_long_words(4_512), "The detail has 4,512 characters, at most 4,000.");
    }

    #[test]
    fn the_fields_follow_a_save_the_engine_took_and_keep_one_it_refused() {
        let before = task();
        let sent = PlanTask {
            detail: "Name the role for each step.".into(),
            ..before.clone()
        };
        let saved = Saved {
            before: before.clone(),
            sent: sent.clone(),
        };
        // "Save": the task shows what was sent at once. The fields say that already.
        assert_eq!(news(&before, &sent, &sent, Some(&saved)), News::Same);

        // The engine took it in a form of its own (it cut the detail): the fields show that.
        let tidied = PlanTask {
            detail: "Name the role".into(),
            ..sent.clone()
        };
        assert_eq!(news(&sent, &tidied, &sent, Some(&saved)), News::Fill);
        // The engine took it as it was sent, and later a proposal was accepted, or a model
        // wrote the plan again: the fields show the task as it is then, not the save of before.
        let proposal = PlanTask {
            title: "Say who signs off and where".into(),
            detail: "Check: every step has an owner.".into(),
            ..sent.clone()
        };
        assert_eq!(news(&sent, &proposal, &sent, Some(&saved)), News::Fill);
        assert_eq!(news(&sent, &proposal, &sent, None), News::Fill);

        // The engine did not take it: the task is again what it was before. Only then do the
        // fields keep what was typed, also when more was typed since.
        assert_eq!(news(&sent, &before, &sent, Some(&saved)), News::Refused);
        let more = PlanTask {
            detail: "Name the role for each step. And a stand-in.".into(),
            ..sent.clone()
        };
        assert_eq!(news(&sent, &before, &more, Some(&saved)), News::Refused);
        // Without a save of the user's, a task that changes under clean fields is followed.
        assert_eq!(news(&sent, &before, &sent, None), News::Fill);

        // A tick or a choice is not the fields' matter: nothing happens, and the save still counts.
        let ticked = PlanTask {
            done: true,
            skip: false,
            ..sent.clone()
        };
        assert_eq!(news(&sent, &ticked, &sent, Some(&saved)), News::Same);
        assert_eq!(news(&sent, &ticked, &more, Some(&saved)), News::Same);
    }

    #[test]
    fn a_proposal_is_never_laid_over_words_that_are_typed_and_not_saved() {
        // The proposal takes the place of clean fields.
        assert!(shows_proposal(Refining::Proposed, true, false));
        // Over typed words it waits: the fields stay, with Save and Discard, and neither "Edit
        // first" nor "Accept" is there to replace them.
        assert!(!shows_proposal(Refining::Proposed, true, true));
        assert_eq!(
            PROPOSAL_WAITS,
            "A proposal for this task waits. Save or discard your change to see it."
        );
        // No proposal, or one whose marks are not made yet: the fields.
        assert!(!shows_proposal(Refining::Proposed, false, false));
        for now in [Refining::No, Refining::Running, Refining::Failed, Refining::OutOfDate] {
            assert!(!shows_proposal(now, true, false), "{now:?}");
        }
        // While the model rewrites the task nothing is typed into the fields, so its proposal
        // finds them clean.
        assert!(fields_off(Refining::Running));
        for now in [Refining::No, Refining::Proposed, Refining::Failed, Refining::OutOfDate] {
            assert!(!fields_off(now), "{now:?}");
        }
    }

    #[test]
    fn the_whole_plan_keeps_the_ends_of_its_lines() {
        let plan = "### Goal\nA page.\nIt says how.\n\n## Tasks\n1. List the steps\n   Files: docs/release.md\n2. Link it\n   Files: README.md\n\n- a\n- b";
        assert_eq!(
            as_written(plan),
            "### Goal\nA page.  \nIt says how.\n\n## Tasks\n1. List the steps  \n   Files: docs/release.md\n2. Link it  \n   Files: README.md\n\n- a\n- b"
        );
        assert_eq!(as_written(""), "");
        assert_eq!(as_written("One line"), "One line");
    }

    #[test]
    fn a_draft_is_kept_for_the_task_it_was_typed_for() {
        let task = task();
        assert!(Draft::default().is_empty());
        let draft = Draft {
            of: task.clone(),
            fields: None,
            ideas: "Name a stand-in".into(),
            replaced: false,
        };
        assert!(!draft.is_empty() && draft.fits(&task));
        let spaces = Draft {
            ideas: " \n".into(),
            ..draft.clone()
        };
        assert!(spaces.is_empty(), "spaces are no ideas");
        // A tick or a choice is not what the draft was about.
        let ticked = PlanTask {
            done: true,
            skip: false,
            ..task.clone()
        };
        assert!(draft.fits(&ticked));
        // Another task stands in its place: the plan was written anew.
        let other = PlanTask {
            title: "Name the checks".into(),
            ..task.clone()
        };
        assert!(!draft.fits(&other));
        let moved = PlanTask {
            files: vec!["docs/release.md".into()],
            ..task
        };
        assert!(!draft.fits(&moved));
    }

    #[test]
    fn the_head_counts_the_task_from_one() {
        assert_eq!(head_line(0, 5), "Task 1 of 5");
        assert_eq!(head_line(4, 5), "Task 5 of 5");
        assert_eq!(head_line(9, 5), "Task 5 of 5", "a task that is gone: the last one");
        assert_eq!(head_line(0, 0), "Plan", "a plan without a list of tasks");
    }

    #[test]
    fn the_button_names_who_rewrites_and_says_why_it_cannot() {
        let mut issue = Issue::default();
        assert_eq!(
            refine_label(false, &model_named(&issue)),
            "Refine",
            "an engine that names none"
        );
        issue.routes.plan.provider = "Codex".into();
        assert_eq!(refine_label(false, &model_named(&issue)), "Refine with Codex");
        // The model as the picker of the page names it: without its level.
        issue.routes.plan.label = "GPT-6-Luna · xhigh".into();
        assert_eq!(refine_label(false, &model_named(&issue)), "Refine with GPT-6-Luna");
        assert_eq!(refine_label(true, &model_named(&issue)), "Refine again with GPT-6-Luna");
        assert_eq!(refiner(None, &issue), "Codex", "who writes is named by its provider");
        // The engine says with its answer who it is: that one counts.
        let by = Refine {
            by: "claude".into(),
            ..Default::default()
        };
        assert_eq!(refiner(Some(&by), &issue), "Claude");
        assert_eq!(refiner(Some(&Refine::default()), &issue), "Codex");

        assert_eq!(cannot_refine(&issue, false, "Name the owner", None), None);
        assert_eq!(
            cannot_refine(&issue, false, "  ", None).as_deref(),
            Some("Write your ideas for this task first.")
        );
        assert!(
            cannot_refine(&issue, true, "Name the owner", None)
                .unwrap()
                .starts_with("Save or discard your changes first")
        );
        // Another task is being rewritten: the engine takes one rewrite for an issue at a time.
        let refine = |task: i64, state: &str| Refine {
            task,
            state: state.into(),
            ..Default::default()
        };
        assert_eq!(rewritten_elsewhere(Some(&refine(2, "running")), 0), Some(2));
        assert_eq!(
            cannot_refine(&issue, false, "Name the owner", Some(2)).as_deref(),
            Some("Task 3 is being rewritten. Wait for it, or stop it there.")
        );
        // The one of this task, and one that has ended, stand in nobody's way.
        assert_eq!(rewritten_elsewhere(Some(&refine(0, "running")), 0), None);
        assert_eq!(rewritten_elsewhere(Some(&refine(2, "done")), 0), None);
        assert_eq!(rewritten_elsewhere(Some(&refine(2, "failed")), 0), None);
        assert_eq!(rewritten_elsewhere(None, 0), None);
        issue.routes.plan.error = Some("Codex is not signed in. Run `codex login` in Terminal.".into());
        assert_eq!(
            cannot_refine(&issue, false, "Name the owner", None).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
    }

    #[test]
    fn the_page_keeps_room_for_the_sheet_in_a_wide_window() {
        assert!(keeps_room(true, 1320.));
        assert!(
            !keeps_room(true, 1040.),
            "in a narrow window the sheet lies over the page"
        );
        assert!(!keeps_room(false, 1320.));
    }

    #[test]
    fn a_refine_counts_for_the_task_it_names() {
        let refine = |task: i64, state: &str| Refine {
            task,
            state: state.into(),
            ..Default::default()
        };
        assert_eq!(refining(None, 1, 3, false), Refining::No);
        assert_eq!(refining(Some(&refine(1, "running")), 1, 3, false), Refining::Running);
        assert_eq!(refining(Some(&refine(1, "done")), 1, 3, false), Refining::Proposed);
        assert_eq!(refining(Some(&refine(1, "failed")), 1, 3, false), Refining::Failed);
        assert_eq!(
            refining(Some(&refine(2, "done")), 1, 3, false),
            Refining::No,
            "of another task"
        );
        assert_eq!(refining(Some(&refine(-1, "done")), 0, 3, false), Refining::No);
        // In the sheet of another task it is one line that leads to it.
        assert_eq!(
            elsewhere(Some(&refine(1, "running")), 1, false),
            "Task 2 is being rewritten"
        );
        assert_eq!(elsewhere(Some(&refine(1, "done")), 1, false), "Task 2 has a proposal");
        assert_eq!(
            elsewhere(Some(&refine(1, "failed")), 1, false),
            "Task 2 was not rewritten"
        );
    }

    #[test]
    fn a_refine_whose_plan_changed_is_out_of_date_whatever_became_of_it() {
        let refine = |task: i64, state: &str| Refine {
            task,
            state: state.into(),
            ..Default::default()
        };
        // Another title stands at its place: no marks, no accept, only "Dismiss".
        for state in ["running", "done", "failed"] {
            assert_eq!(
                refining(Some(&refine(1, state)), 1, 3, true),
                Refining::OutOfDate,
                "{state}"
            );
            // The sheet of another task only leads to it.
            assert_eq!(refining(Some(&refine(1, state)), 0, 3, true), Refining::No);
            assert_eq!(
                elsewhere(Some(&refine(1, state)), 1, true),
                "The proposal at task 2 is out of date"
            );
        }
        // Its task is gone (the list is shorter now), or its place is no place: it is shown
        // with whichever task is open, so that it can be dismissed.
        assert_eq!(refining(Some(&refine(4, "done")), 0, 3, true), Refining::OutOfDate);
        assert_eq!(refining(Some(&refine(4, "done")), 2, 3, true), Refining::OutOfDate);
        assert_eq!(refining(Some(&refine(-1, "done")), 0, 3, true), Refining::OutOfDate);
        assert_eq!(OUT_OF_DATE, "The plan changed since this was asked for.");
    }

    #[test]
    fn typed_words_are_not_saved_over_a_task_that_took_the_place() {
        let typed_for = task();
        // What the user typed for it, not saved.
        let typed = PlanTask {
            detail: "Name the role and a stand-in.".into(),
            ..typed_for.clone()
        };
        // The same task with another tick or choice: it is still the one.
        let ticked = PlanTask {
            done: true,
            skip: false,
            ..typed_for.clone()
        };
        assert_eq!(news(&typed_for, &ticked, &typed, None), News::Same);
        // Another title stands there: the plan was written anew, or the list changed.
        let other = PlanTask {
            title: "Name the checks".into(),
            ..typed_for.clone()
        };
        assert_eq!(news(&typed_for, &other, &typed, None), News::Replaced);
        // A plan that was written again may keep the title and say something else under it:
        // the detail that was typed over the old one is not saved over the new one.
        let rewritten = PlanTask {
            detail: "List the roles in docs/roles.md.\nCheck: the page names all of them.".into(),
            ..typed_for.clone()
        };
        assert_eq!(news(&typed_for, &rewritten, &typed, None), News::Replaced);
        let moved = PlanTask {
            files: vec!["docs/release.md".into()],
            ..typed_for.clone()
        };
        assert_eq!(news(&typed_for, &moved, &typed, None), News::Replaced);
        // Fields that hold nothing of the user's follow in each of these cases.
        for task in [&other, &rewritten, &moved] {
            assert_eq!(news(&typed_for, task, &typed_for, None), News::Fill);
        }
        // The user's own "Save" gave the task what the fields say: it is the task that was saved.
        let saved = Saved {
            before: typed_for.clone(),
            sent: typed.clone(),
        };
        assert_eq!(news(&typed_for, &typed, &typed, Some(&saved)), News::Same);
        // The engine did not take the save and the task goes back: still the same task.
        assert_eq!(news(&typed, &typed_for, &typed, Some(&saved)), News::Refused);
        // Saved once, more was typed, and then another task took the place.
        let more = PlanTask {
            detail: "Name the role, a stand-in and a date.".into(),
            ..typed.clone()
        };
        assert_eq!(news(&typed, &other, &more, Some(&saved)), News::Replaced);
        assert_eq!(news(&typed, &rewritten, &more, Some(&saved)), News::Replaced);

        // A task that says nothing of what the fields were typed for, as the last task of a
        // list does that was written anew.
        let last = PlanTask {
            title: "Link the page".into(),
            ..Default::default()
        };
        assert_eq!(news(&typed_for, &last, &typed, None), News::Replaced);
        assert_eq!(news(&typed_for, &last, &typed_for, None), News::Fill);
        assert_eq!(
            REPLACED,
            "The plan changed while you typed this. Discard it to see the task as it is now."
        );
    }

    #[test]
    fn a_second_save_before_the_answer_to_the_first_is_the_users_own() {
        // What `follow` does with each piece of news: where the fields stand afterwards.
        fn step(
            filled: &mut PlanTask,
            task: &PlanTask,
            fields: &PlanTask,
            saved: &mut Option<Saved>,
            replaced: &mut bool,
        ) -> News {
            let news = news(filled, task, fields, saved.as_ref());
            if news == News::Replaced {
                *replaced = true;
            }
            if !still_sent(news) {
                *saved = None;
            }
            *filled = task.clone();
            news
        }
        let worded = |detail: &str| PlanTask {
            detail: detail.into(),
            ..task()
        };
        let (first, second, third) = (worded("One."), worded("One. Two."), worded("One. Two. Three."));
        let (mut filled, mut replaced) = (task(), false);

        // "Save" with the first words: the task shows them at once.
        let mut saved = Some(Saved {
            before: filled.clone(),
            sent: first.clone(),
        });
        assert_eq!(step(&mut filled, &first, &first, &mut saved, &mut replaced), News::Same);
        // More is typed and saved before the engine answered the first save.
        saved = Some(Saved {
            before: first.clone(),
            sent: second.clone(),
        });
        assert_eq!(
            step(&mut filled, &second, &second, &mut saved, &mut replaced),
            News::Same
        );
        // More is typed again. The answer to the first save comes: the task is what it was
        // before the second one. What was sent last is not forgotten: its answer is on its way.
        assert_eq!(
            step(&mut filled, &first, &third, &mut saved, &mut replaced),
            News::Refused
        );
        assert_eq!(saved.as_ref().map(|saved| &saved.sent), Some(&second));
        // The answer to the second save: the user's own save, not another task. The fields keep
        // what was typed since, as a change that can be saved.
        assert_eq!(
            step(&mut filled, &second, &third, &mut saved, &mut replaced),
            News::Same
        );
        assert!(!replaced && saved.is_some());
        assert_ne!(third, as_fields(&filled), "the words typed since are not saved yet");

        // A save that was truly not taken is followed by no answer; another task that takes the
        // place afterwards is still another task.
        let other = PlanTask {
            title: "Name the checks".into(),
            ..task()
        };
        assert_eq!(news(&first, &other, &third, saved.as_ref()), News::Replaced);
        // What was sent stops counting when the fields follow the task or hold words for
        // another one.
        assert!(still_sent(News::Same) && still_sent(News::Refused));
        assert!(!still_sent(News::Fill) && !still_sent(News::Replaced));
    }

    #[test]
    fn what_was_typed_for_a_task_that_is_gone_is_kept_as_its_draft() {
        let issue: SharedString = "i1".into();
        let (gone_task, last) = (
            task(),
            PlanTask {
                title: "Link the page".into(),
                ..Default::default()
            },
        );
        // Ideas that were typed for the last task before, while it was not shown.
        let of_last = Draft {
            of: last.clone(),
            ideas: "Link it from the first page too".into(),
            ..Default::default()
        };
        let mut drafts = Drafts::new();
        keep(&mut drafts, (issue.clone(), 1), of_last.clone());
        // The fourth task is open with ideas and a changed detail. The plan is written anew
        // with two tasks: the last one is shown.
        let typed = Draft {
            of: gone_task.clone(),
            fields: Some([gone_task.title.clone(), String::new(), "Name a stand-in.".into()]),
            ideas: "Name a stand-in".into(),
            replaced: false,
        };
        let at = gone(&mut drafts, Some(((issue.clone(), 3), typed.clone())), 2);
        assert_eq!(at, 1);
        // What was typed for the task that is gone waits at its own place, and is there again
        // when that task comes back.
        assert_eq!(drafts.get(&(issue.clone(), 3)), Some(&typed));
        // The last task is shown with what was typed for it: not with the ideas of the other
        // one, which "Refine" would send for it, and its own draft is not written over.
        assert_eq!(kept(&mut drafts, &(issue.clone(), 1), &last), of_last);
        assert_eq!(kept(&mut drafts, &(issue.clone(), 3), &gone_task), typed);
        assert!(drafts.is_empty());

        // A task before the open one was taken out: the last task says what the fields were
        // filled from, so it is the same task and keeps what was typed. Another last task, or
        // fields that were never filled, do not.
        assert!(moved_to_end(
            Some(&gone_task),
            &PlanTask {
                done: true,
                ..gone_task.clone()
            }
        ));
        assert!(!moved_to_end(Some(&gone_task), &last));
        assert!(!moved_to_end(None, &last));

        // Nothing was typed for the task that is gone: nothing is kept, and the last task has
        // the fields and ideas of a task that is opened.
        assert_eq!(gone(&mut drafts, Some(((issue.clone(), 3), Draft::default())), 2), 1);
        assert_eq!(gone(&mut drafts, None, 1), 0);
        assert!(drafts.is_empty());
        assert_eq!(kept(&mut drafts, &(issue.clone(), 1), &last), Draft::default());
        // A draft at the place of the last task that was typed for another task is not its own.
        keep(&mut drafts, (issue.clone(), 1), typed);
        assert_eq!(kept(&mut drafts, &(issue, 1), &last), Draft::default());
    }

    #[test]
    fn a_task_is_marked_as_done_in_the_sheet_before_the_approval() {
        let mut issue = Issue {
            tasks: vec![
                PlanTask { done: true, ..task() },
                PlanTask { skip: false, ..task() },
                task(),
            ],
            ..Default::default()
        };
        assert!(issue.awaits_approval());
        // A task that is done has "Not done"; one that is not, chosen or left out, has "Done
        // already".
        assert_eq!(done_already(&issue, 0), None);
        assert_eq!(done_already(&issue, 1), Some(TaskChange::Tick { at: 1, done: true }));
        assert_eq!(done_already(&issue, 2), Some(TaskChange::Tick { at: 2, done: true }));
        assert_eq!(done_already(&issue, 9), None, "no such task");
        // A mark that was taken away is set again, and nothing else of the list changes.
        let before = issue.tasks.clone();
        issue.tasks = plan::click(&issue, 0).unwrap().on(&issue.tasks).unwrap();
        assert_eq!(plan::mark(&issue, 0), Mark::Chosen(false));
        issue.tasks = done_already(&issue, 0).unwrap().on(&issue.tasks).unwrap();
        assert_eq!(issue.tasks, before);
        assert_eq!(plan::mark(&issue, 0), Mark::Done);
        assert!(locked(&issue, 0) && done_already(&issue, 0).is_none());
        // After the approval the box of the task in the list says whether it is done.
        issue.queue = Some(crate::api::board::Queue {
            state: "stopped".into(),
            at: Some(1),
            ..Default::default()
        });
        for at in 0..3 {
            assert_eq!(done_already(&issue, at), None, "task {at}");
        }
        assert_eq!(MARK_DONE, "Mark this task as done. It goes to no run.");
    }

    #[test]
    fn the_marks_of_a_proposal_cover_title_files_and_detail() {
        let task = task();
        let refine = Refine {
            task: 1,
            state: "done".into(),
            title: "Say who signs off and where".into(),
            files: vec!["docs/release.md".into(), "docs/sign-off.md".into()],
            detail: "Name the role for each step.\nCheck: every step has an owner.".into(),
            by: "codex".into(),
            ..Default::default()
        };
        let marks = Marks::new(&task, &refine);
        assert!(marks.any());
        for (spans, before, after) in [
            (&marks.title, task.title.clone(), refine.title.clone()),
            (&marks.files, files_text(&task.files), files_text(&refine.files)),
            (&marks.detail, task.detail.clone(), refine.detail.clone()),
        ] {
            assert_eq!(marks::without(spans, marks::Kind::New), before);
            assert_eq!(marks::without(spans, marks::Kind::Gone), after);
            assert!(marks::changed(spans));
        }
        // A proposal that is the task: nothing is marked.
        let same = Refine {
            title: task.title.clone(),
            files: task.files.clone(),
            detail: task.detail.clone(),
            ..refine
        };
        assert!(!Marks::new(&task, &same).any());
    }

    #[test]
    fn a_task_that_is_done_or_at_work_is_read_and_not_changed() {
        let mut issue = Issue {
            tasks: vec![
                PlanTask { done: true, ..task() },
                PlanTask { skip: false, ..task() },
                task(),
            ],
            ..Default::default()
        };
        // Before the approval: only what is done is closed.
        assert!(locked(&issue, 0));
        assert!(!locked(&issue, 1));
        assert!(!locked(&issue, 2), "a task that is left out can be changed and chosen");
        // Its mark is taken away ("Not done", or its check in the list): it is changed again.
        let mut undone = issue.clone();
        undone.tasks = plan::click(&issue, 0).unwrap().on(&issue.tasks).unwrap();
        assert!(!undone.tasks[0].done && !locked(&undone, 0));
        assert_eq!(undone.tasks[1..], issue.tasks[1..]);
        // The queue works on the second one.
        issue.queue = Some(crate::api::board::Queue {
            state: "on".into(),
            at: Some(1),
            ..Default::default()
        });
        assert!(locked(&issue, 1));
        assert!(!locked(&issue, 2));
        // Stopped: it can be changed before it is sent again.
        issue.queue.as_mut().unwrap().state = "stopped".into();
        assert!(!locked(&issue, 1));
    }
}
