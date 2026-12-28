//! The tasks of an issue's plan: the steps the model wrote under `## Tasks`, each with the files
//! it is about, what to do, and two marks.
//!
//! - **Before the plan is approved** ([`Issue::awaits_approval`]) the box of a task says whether
//!   it is **chosen** for the run (`skip` is not set). The head of the list has one box for all
//!   of them ([`Chosen`]: all, some, none) and counts them ([`chosen_line`]). A task that is done
//!   already (marked so in its sheet, ticked by hand before 0.7.0, or done by work the issue has
//!   left) has a green check in place of the box and goes to no run; a click on the check takes
//!   the mark away, and the task is one like the others again: chosen, changed and refined.
//! - **After approval** the box says whether the task is **done**. A tick is the user's, or the
//!   model's own while it works (the engine reads its list of steps, and ticks the task of a
//!   queue when its turn ended well). The task a queue works on has a dot that pulses in place
//!   of its box and takes no tick; a task that was left out is dim and has no box.
//!
//! The app sends the whole list with the one mark changed ([`click`] says what a click on a
//! mark changes). A click on a row (not on its box) opens the task in the sheet at the right
//! (`task_sheet.rs`).
//!
//! **One centre line.** Box, number and title of a row stand in a line of a fixed height and
//! are centred in it, so the box is level with the words whatever the font does. Before 0.7.0
//! the box hung from the top of the row with a guessed offset and sat two pixels high.
//!
//! An engine before 0.6.0 knows no tasks: the list is empty then and nothing here is drawn.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::BoardData;
use super::data::TaskChange;
use crate::api::board::{Issue, PlanTask, Refine};
use crate::theme::{self, Palette};
use crate::ui::icons;
use crate::ui::widgets::{self, DotState, Tone, wide_tip};

/// The tasks with the tick of the one at `at` set to `done`: what is sent as the issue's `tasks`.
/// `None` when nothing changes (it is ticked so already, or there is no such task): nothing is
/// sent then.
pub fn ticked(tasks: &[PlanTask], at: usize, done: bool) -> Option<Vec<PlanTask>> {
    if tasks.get(at)?.done == done {
        return None;
    }
    let mut tasks = tasks.to_vec();
    tasks[at].done = done;
    Some(tasks)
}

/// "3 of 7": how many tasks are done. `None` for a plan without tasks.
pub fn count((done, all): (usize, usize)) -> Option<String> {
    (all > 0).then(|| format!("{done} of {all}"))
}

/// The part of the tasks that is done, from 0 to 1.
pub fn share((done, all): (usize, usize)) -> f32 {
    if all == 0 {
        0.
    } else {
        done.min(all) as f32 / all as f32
    }
}

/// The files of a task on one line.
pub fn files_line(files: &[String]) -> String {
    files.join(", ")
}

/// A thin bar of how much is done.
pub fn bar(share: f32, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .h(px(3.))
        .rounded_full()
        .bg(p.muted)
        .child(
            div()
                .h_full()
                .w(relative(share.clamp(0., 1.)))
                .rounded_full()
                .bg(theme::gradient(90., p.navy_grad)),
        )
        .into_any_element()
}

/// The tasks with the one at `at` chosen for the run, or left out of it: what is sent as the
/// issue's `tasks`. `None` when nothing changes (it is so already, there is no such task, or the
/// task is done and goes to no run): nothing is sent then.
pub fn chosen(tasks: &[PlanTask], at: usize, on: bool) -> Option<Vec<PlanTask>> {
    let task = tasks.get(at)?;
    if task.done || task.skip != on {
        return None;
    }
    let mut tasks = tasks.to_vec();
    tasks[at].skip = !on;
    Some(tasks)
}

/// The tasks with every one that is not done chosen for the run, or every one left out. `None`
/// when nothing changes.
pub fn chosen_all(tasks: &[PlanTask], on: bool) -> Option<Vec<PlanTask>> {
    let mut all = tasks.to_vec();
    for task in all.iter_mut().filter(|task| !task.done) {
        task.skip = !on;
    }
    (all != tasks).then_some(all)
}

/// How many of the tasks that can go to a run are chosen: what the one box over the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chosen {
    All,
    Some,
    None,
}

impl Chosen {
    /// Of the tasks that are not done; `None` (the variant) when there is none of them.
    pub fn of(tasks: &[PlanTask]) -> Self {
        let open = tasks.iter().filter(|task| !task.done).count();
        match tasks.iter().filter(|task| task.is_chosen()).count() {
            0 => Self::None,
            chosen if chosen == open => Self::All,
            _ => Self::Some,
        }
    }

    /// What a click on the box asks for: all of them, unless all are chosen already.
    pub fn click(self) -> bool {
        self != Self::All
    }
}

/// "3 of 5 chosen", and how many are done when some are: "3 of 5 chosen, 1 done". `None` for a
/// plan without tasks.
pub fn chosen_line(tasks: &[PlanTask]) -> Option<String> {
    let all = tasks.len();
    let chosen = tasks.iter().filter(|task| task.is_chosen()).count();
    let done = tasks.iter().filter(|task| task.done).count();
    (all > 0).then(|| match done {
        0 => format!("{chosen} of {all} chosen"),
        done => format!("{chosen} of {all} chosen, {done} done"),
    })
}

/// What stands in front of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Before approval: a box that says whether the task goes with the run.
    Chosen(bool),
    /// It is done. Before approval a check and no box: a done task goes to no run; a click on
    /// the check takes the mark away. After it a ticked box, which the user may untick.
    Done,
    /// The queue works on it now: a dot that pulses, and no box to tick.
    AtWork,
    /// After approval: it was left out of the run.
    LeftOut,
    /// After approval: its turn has not come; an empty box, which the user may tick.
    Waiting,
}

/// The mark of the task at `at`.
pub fn mark(issue: &Issue, at: usize) -> Mark {
    let Some(task) = issue.tasks.get(at) else {
        return Mark::Waiting;
    };
    if issue.awaits_approval() {
        return match task.done {
            true => Mark::Done,
            false => Mark::Chosen(!task.skip),
        };
    }
    match (issue.task_at_work() == Some(at), task.done, task.skip) {
        (true, _, _) => Mark::AtWork,
        (false, true, _) => Mark::Done,
        (false, false, true) => Mark::LeftOut,
        (false, false, false) => Mark::Waiting,
    }
}

/// What a click on the mark of the task at `at` changes; `None` for a mark that takes no click
/// (the task the model works on, and one that was left out of a run that goes on).
///
/// A task that is done can always be made one that is not: after the approval by its ticked
/// box, before it by its check. Without that a task ticked before the approval could neither be
/// chosen nor changed, and a plan with every task ticked could not be started at all.
pub fn click(issue: &Issue, at: usize) -> Option<TaskChange> {
    issue.tasks.get(at)?;
    match mark(issue, at) {
        Mark::Chosen(on) => Some(TaskChange::Choose { at, on: !on }),
        Mark::Done => Some(TaskChange::Tick { at, done: false }),
        Mark::Waiting => Some(TaskChange::Tick { at, done: true }),
        Mark::AtWork | Mark::LeftOut => None,
    }
}

/// What the check of a task says that was done before the approval.
pub const DONE_ALREADY: &str = "Done already: it goes to no run. Click to take the mark away.";

/// The height of the line that holds box, number and title of a row on the page, and of the
/// head of the list: all of them are centred in it.
pub const LINE: Pixels = px(30.);
/// The same in the dense list of the panel, where a title may take more than one line: the
/// height of one line of it, and of the holder of the box beside the first one.
const DENSE_LINE: Pixels = px(20.);
/// The room of a box: wider than the box, so that a click that misses it by a little does not
/// open the task.
pub const BOX: Pixels = px(18.);
/// The room of the number of a task.
const NUMBER: Pixels = px(22.);
/// The sides of a row inside the list: the hover ground reaches this far past the box.
pub const ROW_SIDE: Pixels = theme::SM;

/// What the row of a task says when the proposal at its place is out of date.
pub const OUT_OF_DATE: &str = "Out of date";

/// The longest title that is never cut in a row of the page, in characters. The narrowest row
/// is the one of the first window size with the sheet open beside it and the widest pill at
/// its right: about 310 px for the title, which is 46 of its 13 px letters at their usual
/// width. Some room is left for wide letters.
const NEVER_CUT: usize = 40;

/// The title of a task may be cut where its row ends: it is long enough for that, so its row
/// shows the whole of it in a tip. A length rule, not a measure: a title a little over the
/// length may still fit and has a tip it does not need.
pub fn may_be_cut(title: &str) -> bool {
    title.chars().count() > NEVER_CUT
}

/// What a click on a row does with the place of its task.
pub type Open = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The one box over the list: every task that is not done is chosen, some are, or none is. A
/// click chooses all, or leaves all out when all are chosen.
pub fn select_all(issue: &Issue, data: &Entity<BoardData>) -> AnyElement {
    let state = Chosen::of(&issue.tasks);
    let (data, id) = (data.clone(), issue.id.clone());
    let nothing = issue.tasks.iter().all(|task| task.done);
    let words = match state {
        Chosen::All => "Leave every task out",
        _ => "Choose every task",
    };
    let tick = Checkbox::new("issue-tasks-all")
        .checked(state == Chosen::All)
        .indeterminate(state == Chosen::Some)
        .small()
        .disabled(nothing)
        .on_click(move |_: &bool, _, cx| {
            data.update(cx, |data, cx| data.choose_all_tasks(&id, state.click(), cx));
        });
    h_flex()
        .id("issue-tasks-all-room")
        .flex_none()
        .w(BOX)
        .h(LINE)
        .justify_center()
        .when(!nothing, |room| room.tooltip(wide_tip(words)))
        .child(tick)
        .into_any_element()
}

/// The list of the tasks of an issue.
pub struct List<'a> {
    pub issue: &'a Issue,
    pub data: &'a Entity<BoardData>,
    /// The list of the floating panel: no numbers, smaller words, titles in as many lines as
    /// they take.
    pub dense: bool,
    /// A click on a row opens its task.
    pub open: Option<Open>,
    /// The task that is open in the sheet: its row has the ground of a chosen row.
    pub shown: Option<usize>,
    /// What a model proposes for one of the tasks, or still writes: its row says so.
    pub refine: Option<&'a Refine>,
    /// The plan changed since that was asked for (`BoardData::refine_out_of_date`): the row at
    /// its place says so, since the task there is not the one that was meant.
    pub out_of_date: bool,
}

impl List<'_> {
    /// The box, the check or the dot in front of the task at `at`, in its room.
    fn mark(&self, at: usize, room: Pixels, p: &Palette) -> AnyElement {
        let holder = h_flex()
            .id(("issue-task-mark", at))
            .flex_none()
            .w(BOX)
            .h(room)
            .justify_center()
            // A click here is for the box, never for the row.
            .on_click(|_, _, cx| cx.stop_propagation());
        // The change is made from the list the board has at the click, not from the one this
        // row was drawn with: the engine may have ticked another task since.
        let send = |change: Option<TaskChange>| {
            let (data, id) = (self.data.clone(), self.issue.id.clone());
            move |cx: &mut App| {
                if let Some(change) = change.clone() {
                    data.update(cx, |data, cx| data.change_tasks(&id, change, cx));
                }
            }
        };
        let change = click(self.issue, at);
        let tick = |checked: bool| {
            let send = send(change.clone());
            Checkbox::new(("issue-task", at))
                .checked(checked)
                .small()
                .on_click(move |_: &bool, _, cx| send(cx))
        };
        match mark(self.issue, at) {
            Mark::Chosen(on) => holder
                .tooltip(wide_tip(if on {
                    "It goes to the model with the run"
                } else {
                    "Left out of the run"
                }))
                .child(tick(on)),
            // The check stays a check, so that it is not read as "chosen"; it takes a click.
            Mark::Done if self.issue.awaits_approval() => {
                let send = send(change.clone());
                let soft = Hsla { a: 0.14, ..p.success };
                holder.tooltip(wide_tip(DONE_ALREADY)).child(
                    h_flex()
                        .id(("issue-task-done", at))
                        .size(BOX)
                        .justify_center()
                        .rounded(theme::RADIUS_BADGE)
                        .cursor_pointer()
                        .hover(move |s| s.bg(soft))
                        .on_click(move |_, _, cx| send(cx))
                        .child(icons::dense::check().size(px(12.)).text_color(p.success)),
                )
            }
            Mark::Done | Mark::Waiting => holder.child(tick(self.issue.tasks[at].done)),
            Mark::AtWork => holder
                .tooltip(wide_tip("The model works on this task now"))
                .child(widgets::state_dot(("issue-task-at-work", at), DotState::Working, p)),
            Mark::LeftOut => holder
                .tooltip(wide_tip("Left out of the run"))
                .child(div().w(px(8.)).h(px(1.5)).rounded_full().bg(Hsla { a: 0.6, ..p.dim })),
        }
        .into_any_element()
    }

    /// What a model does with the task at `at`, at the right of its row.
    fn refine_note(&self, at: usize, p: &Palette) -> Option<AnyElement> {
        let refine = self.refine.filter(|refine| refine.place() == Some(at))?;
        if self.out_of_date {
            return Some(widgets::pill(OUT_OF_DATE, Tone::Warn, p));
        }
        Some(match refine.state.as_str() {
            "running" => h_flex()
                .flex_none()
                .gap(theme::ICON_GAP)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(widgets::state_dot(("issue-task-refine", at), DotState::Working, p))
                .child("Rewriting")
                .into_any_element(),
            "failed" => widgets::pill("Not rewritten", Tone::Bad, p),
            _ => widgets::pill("Proposal", Tone::Ok, p),
        })
    }

    /// The rows.
    pub fn build(self, p: &Palette, cx: &App) -> AnyElement {
        let mono = theme::mono(cx);
        let dense = self.dense;
        let line = if dense { DENSE_LINE } else { LINE };
        let size = if dense { theme::CAPTION } else { theme::MESSAGE };
        // What stands under the title begins where the title begins.
        let under = BOX + theme::SM + if dense { px(0.) } else { NUMBER + theme::SM };
        let (hover, active) = (p.list_hover, p.list_active);
        let rows = self.issue.tasks.iter().enumerate().map(|(at, task)| {
            let state = mark(self.issue, at);
            let quiet = matches!(state, Mark::Done | Mark::LeftOut | Mark::Chosen(false));
            let left_out = matches!(state, Mark::LeftOut | Mark::Chosen(false));
            let files = files_line(&task.files);
            let title = div()
                .id(("issue-task-title", at))
                .flex_1()
                .min_w_0()
                .text_size(size)
                .line_height(DENSE_LINE)
                .text_color(if quiet { p.dim } else { p.ink })
                // On the page a title is one line: the whole of a long one is in the tip, and in
                // the sheet. A short one is never cut and has no tip that only says it again.
                .when(!dense, |title| title.truncate())
                .when(!dense && may_be_cut(&task.title), |title| {
                    title.tooltip(wide_tip(task.title.clone()))
                })
                .child(task.title.clone());
            let files = (!files.is_empty()).then(|| {
                div()
                    .id(("issue-task-files", at))
                    .w_full()
                    .pl(under)
                    .pb(theme::XS)
                    .truncate()
                    .font_family(mono.clone())
                    .text_size(theme::LABEL)
                    .line_height(px(16.))
                    .text_color(p.dim)
                    .when(left_out, |files| files.opacity(0.6))
                    .tooltip(wide_tip(task.files.join("\n")))
                    .child(files)
            });
            let number = (!dense).then(|| {
                div()
                    .flex_none()
                    .w(NUMBER)
                    .text_size(size)
                    .line_height(DENSE_LINE)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(format!("{}.", at + 1))
            });
            let opens = self.open.is_some();
            let head = h_flex()
                .w_full()
                .gap(theme::SM)
                .map(|head| if dense { head.min_h(line) } else { head.h(line) })
                // One line on the page, so everything is centred in it. In the panel a title may
                // wrap: the box is centred beside its first line, which is as high as its room.
                .when(dense, |head| head.items_start().py(px(2.)))
                .child(self.mark(at, if dense { DENSE_LINE } else { line }, p))
                .children(number)
                .child(title)
                .children(self.refine_note(at, p))
                .when(opens && !dense, |head| {
                    head.child(
                        div()
                            .flex_none()
                            .text_color(Hsla { a: 0.7, ..p.dim })
                            .child(icons::dense::chevron_right().size(px(11.))),
                    )
                });
            let open = self.open.clone();
            v_flex()
                .id(("issue-task-row", at))
                .w_full()
                // The room at the sides is for the ground of a row that is clicked; a list that
                // opens nothing has its boxes at its edge.
                .when(!dense || opens, |row| row.px(ROW_SIDE))
                .rounded(theme::RADIUS_ROW)
                .when(self.shown == Some(at), |row| row.bg(active))
                .when_some(open, |row, open| {
                    row.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, window, cx| open(at, window, cx))
                })
                .child(head)
                .children(files)
        });
        v_flex().w_full().children(rows).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::board::tasks_fields;

    fn tasks() -> Vec<PlanTask> {
        vec![
            PlanTask {
                title: "Read the saved card".into(),
                files: vec!["apps/api/src/payments/saved_card.ts".into()],
                done: true,
                ..Default::default()
            },
            PlanTask {
                title: "Charge it".into(),
                files: vec![
                    "apps/api/src/payments/client.ts".into(),
                    "apps/api/src/errors.ts".into(),
                ],
                done: false,
                ..Default::default()
            },
            PlanTask {
                title: "Tests".into(),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn a_tick_sends_the_whole_list_with_one_task_changed() {
        let ticked_second = ticked(&tasks(), 1, true).unwrap();
        assert_eq!(
            tasks_fields(&ticked_second),
            json!({ "tasks": [
                { "title": "Read the saved card", "files": ["apps/api/src/payments/saved_card.ts"], "done": true },
                { "title": "Charge it", "files": ["apps/api/src/payments/client.ts", "apps/api/src/errors.ts"], "done": true },
                { "title": "Tests", "files": [], "done": false },
            ] })
        );
        // A tick is taken away the same way.
        let unticked = ticked(&tasks(), 0, false).unwrap();
        let done: Vec<bool> = unticked.iter().map(|task| task.done).collect();
        assert_eq!(done, [false, false, false]);
        assert_eq!(unticked[0].title, "Read the saved card", "nothing else of it changes");
        assert_eq!(unticked[1..], tasks()[1..]);
    }

    #[test]
    fn a_tick_that_changes_nothing_sends_nothing() {
        assert_eq!(ticked(&tasks(), 0, true), None, "it is ticked already");
        assert_eq!(ticked(&tasks(), 1, false), None);
        assert_eq!(ticked(&tasks(), 3, true), None, "no such task");
        assert_eq!(ticked(&[], 0, true), None, "an engine without tasks");
    }

    #[test]
    fn the_tasks_are_counted_as_done_of_all() {
        let issue = Issue {
            tasks: tasks(),
            ..Default::default()
        };
        assert_eq!(count(issue.tasks_done()).as_deref(), Some("1 of 3"));
        assert_eq!(count((3, 7)).as_deref(), Some("3 of 7"));
        assert_eq!(count((0, 5)).as_deref(), Some("0 of 5"));
        assert_eq!(count((4, 4)).as_deref(), Some("4 of 4"));
        assert_eq!(count((0, 0)), None, "a plan without tasks, or an older engine");
        assert_eq!(count(Issue::default().tasks_done()), None);
    }

    #[test]
    fn the_bar_is_the_share_that_is_done() {
        assert_eq!(share((0, 0)), 0.);
        assert_eq!(share((0, 4)), 0.);
        assert_eq!(share((1, 4)), 0.25);
        assert_eq!(share((4, 4)), 1.);
        assert_eq!(share((5, 4)), 1., "never more than all");
    }

    #[test]
    fn the_files_of_a_task_stand_on_one_line() {
        assert_eq!(files_line(&[]), "");
        assert_eq!(
            files_line(&tasks()[1].files),
            "apps/api/src/payments/client.ts, apps/api/src/errors.ts"
        );
    }

    #[test]
    fn a_box_before_approval_chooses_the_task_for_the_run() {
        // The second task is left out: the whole list goes, with `skip` on that one alone.
        let left = chosen(&tasks(), 1, false).unwrap();
        assert_eq!(
            tasks_fields(&left),
            json!({ "tasks": [
                { "title": "Read the saved card", "files": ["apps/api/src/payments/saved_card.ts"], "done": true },
                { "title": "Charge it", "files": ["apps/api/src/payments/client.ts", "apps/api/src/errors.ts"], "done": false, "skip": true },
                { "title": "Tests", "files": [], "done": false },
            ] })
        );
        // Chosen again, the key is gone: an older engine sees the list it always saw.
        let again = chosen(&left, 1, true).unwrap();
        assert_eq!(again, tasks());
        // Nothing changes: nothing is sent.
        assert_eq!(chosen(&tasks(), 1, true), None, "it is chosen already");
        assert_eq!(chosen(&left, 1, false), None);
        assert_eq!(chosen(&tasks(), 0, false), None, "a done task goes to no run anyway");
        assert_eq!(chosen(&tasks(), 3, false), None, "no such task");
        assert_eq!(chosen(&[], 0, true), None);
    }

    #[test]
    fn the_box_over_the_list_chooses_all_or_none_and_shows_all_some_or_none() {
        let all = tasks();
        assert_eq!(Chosen::of(&all), Chosen::All, "the done one does not count");
        assert_eq!(chosen_line(&all).as_deref(), Some("2 of 3 chosen, 1 done"));
        assert!(!Chosen::All.click(), "a click on a full box leaves all out");
        let none = chosen_all(&all, false).unwrap();
        assert_eq!(
            none.iter().map(|task| task.skip).collect::<Vec<_>>(),
            [false, true, true]
        );
        assert_eq!(Chosen::of(&none), Chosen::None);
        assert_eq!(chosen_line(&none).as_deref(), Some("0 of 3 chosen, 1 done"));
        assert!(Chosen::None.click());
        let some = chosen(&none, 2, true).unwrap();
        assert_eq!(Chosen::of(&some), Chosen::Some);
        assert!(Chosen::Some.click(), "a click on a half box chooses all");
        assert_eq!(chosen_all(&some, true).unwrap(), all);
        // Nothing changes: nothing is sent.
        assert_eq!(chosen_all(&all, true), None);
        assert_eq!(chosen_all(&none, false), None);
        assert_eq!(chosen_all(&[], true), None);
        // Without a done task the line is the count alone; without tasks there is none.
        assert_eq!(chosen_line(&all[1..]).as_deref(), Some("2 of 2 chosen"));
        assert_eq!(chosen_line(&[]), None);
        // Every task is done: nothing can be chosen.
        let done: Vec<PlanTask> = all
            .iter()
            .cloned()
            .map(|task| PlanTask { done: true, ..task })
            .collect();
        assert_eq!(Chosen::of(&done), Chosen::None);
        assert_eq!(chosen_all(&done, false), None);
    }

    #[test]
    fn the_mark_of_a_task_is_its_choice_before_approval_and_its_state_after() {
        use crate::api::board::Queue;
        let mut issue = Issue {
            tasks: tasks(),
            ..Default::default()
        };
        issue.tasks[2].skip = true;
        let marks = |issue: &Issue| (0..3).map(|at| mark(issue, at)).collect::<Vec<_>>();
        assert_eq!(marks(&issue), [Mark::Done, Mark::Chosen(true), Mark::Chosen(false)]);
        // Approved: the queue works on the second task.
        issue.queue = Some(Queue {
            state: "on".into(),
            at: Some(1),
            why: String::new(),
        });
        assert_eq!(marks(&issue), [Mark::Done, Mark::AtWork, Mark::LeftOut]);
        // It stopped before that task: nothing runs, the task waits and can be ticked by hand.
        issue.queue.as_mut().unwrap().state = "stopped".into();
        assert_eq!(marks(&issue), [Mark::Done, Mark::Waiting, Mark::LeftOut]);
        // Work that was started without a queue: done or not, as before 0.7.0.
        issue.queue = None;
        issue.worktree = Some("/work/wt".into());
        issue.tasks[2].skip = false;
        assert_eq!(marks(&issue), [Mark::Done, Mark::Waiting, Mark::Waiting]);
        assert_eq!(mark(&issue, 9), Mark::Waiting, "no such task");
    }

    #[test]
    fn a_task_that_was_done_before_the_approval_can_be_made_one_that_is_not() {
        // An issue that was not started, with its first task ticked (as 0.6.0 let the user do).
        let mut issue = Issue {
            tasks: tasks(),
            ..Default::default()
        };
        assert!(issue.awaits_approval());
        assert_eq!(mark(&issue, 0), Mark::Done);
        // A click on its check takes the mark away, and nothing else of the list changes.
        let change = click(&issue, 0).expect("the check of a done task takes a click");
        assert_eq!(change, TaskChange::Tick { at: 0, done: false });
        let after = change.on(&issue.tasks).unwrap();
        assert_eq!(after[1..], issue.tasks[1..]);
        issue.tasks = after;
        // It is a task like the others now: chosen, with a box that leaves it out again.
        assert_eq!(mark(&issue, 0), Mark::Chosen(true));
        assert_eq!(click(&issue, 0), Some(TaskChange::Choose { at: 0, on: false }));
        assert_eq!(chosen_line(&issue.tasks).as_deref(), Some("3 of 3 chosen"));
        assert_eq!(issue.next_task(), Some(0), "it is the first one an approval sends");

        // Every task is done: nothing could be approved. One click, and a task is left to do.
        for task in &mut issue.tasks {
            task.done = true;
        }
        assert_eq!(issue.next_task(), None);
        let change = click(&issue, 2).unwrap();
        issue.tasks = change.on(&issue.tasks).unwrap();
        assert_eq!(issue.next_task(), Some(2));
        // A task that was left out and then done keeps that it was left out: its box is empty.
        issue.tasks[1].skip = true;
        issue.tasks = click(&issue, 1).unwrap().on(&issue.tasks).unwrap();
        assert_eq!(mark(&issue, 1), Mark::Chosen(false));
        assert_eq!(
            DONE_ALREADY,
            "Done already: it goes to no run. Click to take the mark away."
        );

        // The other marks do what their boxes did before.
        assert_eq!(click(&issue, 1), Some(TaskChange::Choose { at: 1, on: true }));
        issue.queue = Some(crate::api::board::Queue {
            state: "on".into(),
            at: Some(2),
            ..Default::default()
        });
        assert_eq!(click(&issue, 0), Some(TaskChange::Tick { at: 0, done: false }), "done");
        assert_eq!(click(&issue, 1), None, "left out of a run that goes on");
        assert_eq!(click(&issue, 2), None, "the model works on it");
        issue.queue.as_mut().unwrap().state = "stopped".into();
        assert_eq!(
            click(&issue, 2),
            Some(TaskChange::Tick { at: 2, done: true }),
            "waiting"
        );
        assert_eq!(click(&issue, 9), None, "no such task");
    }

    #[test]
    fn only_a_title_that_may_be_cut_has_a_tip() {
        assert!(!may_be_cut("Tests"));
        assert!(!may_be_cut("Charge the saved card at checkout"));
        assert!(!may_be_cut(&"x".repeat(NEVER_CUT)));
        assert!(may_be_cut(&"x".repeat(NEVER_CUT + 1)));
        // Letters count, not bytes.
        assert!(!may_be_cut(&"ü".repeat(NEVER_CUT)));
    }

    #[test]
    fn box_number_and_title_share_one_line() {
        // The line is higher than everything that is centred in it: the box of the library
        // (0.875 of 14), a line of the title, and the room of the box.
        assert!(LINE > DENSE_LINE && DENSE_LINE >= px(14. * 0.875));
        assert!(BOX >= px(14. * 0.875) && BOX < LINE);
        // The title's own line has room for 13 px letters with what hangs under them.
        assert!(DENSE_LINE >= theme::MESSAGE * 1.4);
    }
}
