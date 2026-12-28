//! The four stages of an issue, as the header of its page names them: Plan, Run, Speed, Review.
//!
//! - **Plan**: the issue has no worktree yet, and its plan is not approved.
//! - **Run**: its plan is approved (its tasks are in a queue) or it has a worktree, and a run
//!   goes on or nothing was changed yet.
//! - **Speed**: no run goes on, files were changed, and there is neither a pull request nor a
//!   review: the moment to look at a flame graph.
//! - **Review**: a pull request or a review exists.
//!
//! An issue whose status is of the kind `done` has all four behind it. An engine before 0.6.0
//! says nothing of what came after the run: such an issue stays at Run once it has a worktree.

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, FontWeight, IntoElement as _, ParentElement as _, Styled as _, div, px};
use gpui_component::h_flex;

use crate::api::board::{After, Issue};
use crate::theme::{self, Palette};
use crate::ui::icons;

/// Where an issue is on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Plan,
    Run,
    Speed,
    Review,
}

impl Stage {
    pub const ALL: [Self; 4] = [Self::Plan, Self::Run, Self::Speed, Self::Review];

    pub fn label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Run => "Run",
            Self::Speed => "Speed",
            Self::Review => "Review",
        }
    }
}

/// How a stage is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Behind it: a tick.
    Done,
    /// Where it is: in ink.
    Now,
    /// Still to come: quiet.
    Later,
}

/// The stage an issue is at. `after`: what the engine knows of its work, if it said anything.
pub fn stage(issue: &Issue, after: Option<&After>) -> Stage {
    if issue.awaits_approval() {
        return Stage::Plan;
    }
    // Approved, and its folder is not made yet: the run is what comes.
    if issue.is_running() || !issue.has_worktree() {
        return Stage::Run;
    }
    match after {
        Some(after) if after.pull_request.is_some() || after.review.is_some() => Stage::Review,
        Some(after) if after.has_changes() => Stage::Speed,
        _ => Stage::Run,
    }
}

/// How each of the four stages is drawn, in the order of [`Stage::ALL`].
pub fn marks(issue: &Issue, after: Option<&After>) -> [Mark; 4] {
    if issue.status == "done" {
        return [Mark::Done; 4];
    }
    let now = stage(issue, after) as usize;
    std::array::from_fn(|at| match at.cmp(&now) {
        std::cmp::Ordering::Less => Mark::Done,
        std::cmp::Ordering::Equal => Mark::Now,
        std::cmp::Ordering::Greater => Mark::Later,
    })
}

/// The stages in one line, with a short line between two of them.
pub fn row(marks: [Mark; 4], p: &Palette) -> AnyElement {
    let stage = |stage: Stage, mark: Mark| {
        let tick = (mark == Mark::Done).then(|| icons::dense::check().size(px(11.)).flex_none());
        h_flex()
            .flex_none()
            .gap(px(3.))
            .text_color(if mark == Mark::Now { p.ink } else { p.dim })
            .when(mark == Mark::Now, |s| s.font_weight(FontWeight::SEMIBOLD))
            .children(tick)
            .child(stage.label())
    };
    let between = || div().flex_none().w(px(10.)).h(px(1.)).bg(p.line_strong);
    let mut row = h_flex().flex_none().gap(theme::ICON_GAP).text_size(theme::CAPTION);
    for (at, (name, mark)) in Stage::ALL.into_iter().zip(marks).enumerate() {
        if at > 0 {
            row = row.child(between());
        }
        row = row.child(stage(name, mark));
    }
    row.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::{AfterChanges, AfterPull, AfterReview};

    fn issue(worktree: bool, running: bool) -> Issue {
        let mut issue = Issue {
            worktree: worktree.then(|| "/w/shop-7".to_string()),
            status: "in_progress".into(),
            ..Default::default()
        };
        if running {
            issue.run.state = "running".into();
        }
        issue
    }

    fn changed(files: i64) -> After {
        After {
            changes: Some(AfterChanges {
                files,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn an_issue_is_planned_until_it_has_a_worktree() {
        assert_eq!(stage(&issue(false, false), None), Stage::Plan);
        // A question or a plan that is being written does not start the work.
        assert_eq!(stage(&issue(false, true), None), Stage::Plan);
        // Whatever the engine still knows of a worktree that was let go.
        assert_eq!(stage(&issue(false, false), Some(&changed(3))), Stage::Plan);
        // An empty path is no worktree.
        let mut empty = issue(false, false);
        empty.worktree = Some(String::new());
        assert_eq!(stage(&empty, None), Stage::Plan);
    }

    #[test]
    fn an_approved_plan_is_at_run_before_it_has_a_worktree() {
        let mut approved = issue(false, true);
        approved.queue = Some(crate::api::board::Queue {
            state: "on".into(),
            at: Some(0),
            why: String::new(),
        });
        assert_eq!(stage(&approved, None), Stage::Run);
        assert_eq!(
            marks(&approved, None),
            [Mark::Done, Mark::Now, Mark::Later, Mark::Later]
        );
        // Also between two tasks, and when the queue stopped before the folder was made.
        approved.run.state = "idle".into();
        assert_eq!(stage(&approved, Some(&changed(2))), Stage::Run);
    }

    #[test]
    fn it_runs_while_a_run_goes_on_or_nothing_was_changed() {
        assert_eq!(stage(&issue(true, true), None), Stage::Run);
        assert_eq!(stage(&issue(true, false), Some(&changed(0))), Stage::Run);
        assert_eq!(stage(&issue(true, false), Some(&After::default())), Stage::Run);
        // A run goes on: also with changes, a pull request and a review from before.
        let mut all = changed(4);
        all.pull_request = Some(AfterPull::default());
        all.review = Some(AfterReview::default());
        assert_eq!(stage(&issue(true, true), Some(&all)), Stage::Run);
    }

    #[test]
    fn an_older_engine_that_says_nothing_of_the_work_leaves_it_at_run() {
        assert_eq!(stage(&issue(true, false), None), Stage::Run);
        assert_eq!(
            marks(&issue(true, false), None),
            [Mark::Done, Mark::Now, Mark::Later, Mark::Later]
        );
    }

    #[test]
    fn changed_files_without_pull_request_or_review_are_the_moment_for_speed() {
        assert_eq!(stage(&issue(true, false), Some(&changed(4))), Stage::Speed);
        assert_eq!(
            marks(&issue(true, false), Some(&changed(4))),
            [Mark::Done, Mark::Done, Mark::Now, Mark::Later]
        );
    }

    #[test]
    fn a_pull_request_or_a_review_is_the_review() {
        let mut pull = changed(4);
        pull.pull_request = Some(AfterPull::default());
        assert_eq!(stage(&issue(true, false), Some(&pull)), Stage::Review);
        let mut review = changed(4);
        review.review = Some(AfterReview::default());
        assert_eq!(stage(&issue(true, false), Some(&review)), Stage::Review);
        // Also when the folder is gone and nothing can be counted any more.
        let only = After {
            pull_request: Some(AfterPull::default()),
            ..Default::default()
        };
        assert_eq!(stage(&issue(true, false), Some(&only)), Stage::Review);
        assert_eq!(
            marks(&issue(true, false), Some(&only)),
            [Mark::Done, Mark::Done, Mark::Done, Mark::Now]
        );
    }

    #[test]
    fn a_done_issue_has_all_four_behind_it() {
        for worktree in [false, true] {
            let mut done = issue(worktree, false);
            done.status = "done".into();
            assert_eq!(marks(&done, None), [Mark::Done; 4]);
            assert_eq!(marks(&done, Some(&changed(2))), [Mark::Done; 4]);
        }
        // Canceled is not done: it shows where it stopped.
        let mut canceled = issue(false, false);
        canceled.status = "canceled".into();
        assert_eq!(
            marks(&canceled, None),
            [Mark::Now, Mark::Later, Mark::Later, Mark::Later]
        );
    }

    #[test]
    fn the_stages_are_named_in_their_order() {
        let names: Vec<&str> = Stage::ALL.into_iter().map(Stage::label).collect();
        assert_eq!(names, ["Plan", "Run", "Speed", "Review"]);
    }
}
