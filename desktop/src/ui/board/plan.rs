//! The tasks of an issue's plan: the steps the model wrote under `## Tasks`, each with the files
//! it is about and a tick. A tick is the user's, or Codex's own while it works (the engine reads
//! its list of steps); the app sends the whole list with the one tick changed.
//!
//! An engine before 0.6.0 knows no tasks: the list is empty then and nothing here is drawn.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::BoardData;
use crate::api::board::{Issue, PlanTask};
use crate::theme::{self, Palette};
use crate::ui::widgets::wide_tip;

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

/// The tasks as a list with a tick box each: numbered on the page that plans, `dense` in the
/// floating panel. A click on a box saves the tick.
pub fn list(issue: &Issue, data: &Entity<BoardData>, dense: bool, p: &Palette, cx: &App) -> AnyElement {
    let mono = theme::mono(cx);
    let rows = issue.tasks.iter().enumerate().map(|(at, task)| {
        let (data, id, tasks) = (data.clone(), issue.id.clone(), issue.tasks.clone());
        let tick = Checkbox::new(("issue-task", at))
            .checked(task.done)
            .small()
            .on_click(move |done: &bool, _, cx| {
                if let Some(tasks) = ticked(&tasks, at, *done) {
                    data.update(cx, |data, cx| data.set_tasks(&id, tasks, cx));
                }
            });
        let files = files_line(&task.files);
        let title = div()
            .w_full()
            .text_size(if dense { theme::CAPTION } else { theme::MESSAGE })
            .text_color(if task.done { p.dim } else { p.ink })
            .child(task.title.clone());
        let files = (!files.is_empty()).then(|| {
            div()
                .id(("issue-task-files", at))
                .w_full()
                .truncate()
                .font_family(mono.clone())
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .tooltip(wide_tip(task.files.join("\n")))
                .child(files)
        });
        h_flex()
            .w_full()
            .items_start()
            .gap(theme::SM)
            .py(if dense { theme::XS } else { theme::ICON_GAP })
            // The box stands on the first line of the title.
            .child(div().flex_none().pt(px(if dense { 1. } else { 2. })).child(tick))
            .when(!dense, |row| {
                row.child(
                    div()
                        .flex_none()
                        .w(px(18.))
                        .text_size(theme::MESSAGE)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(format!("{}.", at + 1)),
                )
            })
            .child(v_flex().flex_1().min_w_0().gap(px(2.)).child(title).children(files))
    });
    v_flex().w_full().children(rows).into_any_element()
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
            },
            PlanTask {
                title: "Charge it".into(),
                files: vec![
                    "apps/api/src/payments/client.ts".into(),
                    "apps/api/src/errors.ts".into(),
                ],
                done: false,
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
}
