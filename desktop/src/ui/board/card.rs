//! A card of the board: a small badge (a dot in the colour of its status, and the service it is
//! about or its number), the title in two lines at most, a thin bar while a model works on it,
//! and one line of small grey facts. No dates, nobody's picture, no estimate: there is one user.
//!
//! What a card says is worked out here in plain functions ([`badge`], [`facts`], [`progress`]);
//! `columns.rs` puts the cards into their columns and gives them their clicks and drops.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, Styled as _, div, px, relative,
};
use gpui_component::{h_flex, v_flex};

use crate::api::board::{After, Issue};
use crate::api::projects::Project;
use crate::theme::{self, Palette};

/// One round of the bar that moves while a run has no tasks to count.
const MOVING: Duration = Duration::from_millis(1600);
/// How much of the track the moving bar covers.
const MOVING_SHARE: f32 = 0.35;

/// The words of a card's badge: the name of the service the issue is about, as its project names
/// it; `#12`, its number, when it is about none.
pub fn badge(issue: &Issue, project: Option<&Project>) -> String {
    match issue.service.as_str() {
        "" => format!("#{}", issue.number),
        path => project.map_or(path, |project| project.service_name(path)).to_string(),
    }
}

/// The small grey facts of a card, in order, only those the data has: how far its plan is, the
/// pull request once the engine was asked about it (`after`), and the name of its project on the
/// board of all projects.
pub fn facts(issue: &Issue, after: Option<&After>, project: Option<&str>) -> Vec<String> {
    let mut facts = Vec::new();
    let failed = issue.run.state == "failed";
    if failed {
        facts.push("run failed".to_string());
    }
    let (done, all) = issue.tasks_done();
    let has_text = !issue.plan.trim().is_empty();
    match (all, issue.has_worktree()) {
        // An issue that is done or canceled without a plan needs none any more, and a run that
        // failed is said before a plan that is missing.
        (0, _) if !has_text && (failed || !issue.is_open()) => {}
        (0, _) if !has_text => facts.push("no plan yet".into()),
        (0, _) => facts.push("plan, no tasks".into()),
        // Planned: the tasks wait. Started: the work goes through them.
        (_, false) => facts.push(format!("plan {done}/{all}")),
        (_, true) => facts.push(format!("task {done} of {all}")),
    }
    match after.and_then(|after| after.pull_request.as_ref()) {
        Some(pull) if pull.is_open() => facts.push("pull request open".into()),
        Some(pull) if pull.state == "merged" => facts.push("pull request merged".into()),
        _ => {}
    }
    facts.extend(project.filter(|name| !name.is_empty()).map(str::to_string));
    facts
}

/// The bar of a card while a model works on the issue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// This share of the tasks is done, from 0 to 1.
    Share(f32),
    /// It has no tasks to count: the bar moves.
    Moving,
}

/// The bar of an issue; none while no run goes on.
pub fn progress(issue: &Issue) -> Option<Progress> {
    if !issue.is_running() {
        return None;
    }
    Some(match issue.tasks_done() {
        (_, 0) => Progress::Moving,
        (done, all) => Progress::Share(done as f32 / all as f32),
    })
}

/// What a card shows.
pub struct Look {
    /// The colour of the status the card stands in.
    pub dot: Hsla,
    pub badge: SharedString,
    pub title: SharedString,
    /// Its status is done or canceled: the title steps back.
    pub quiet: bool,
    pub progress: Option<Progress>,
    /// The run failed: the facts begin with a red dot.
    pub failed: bool,
    pub facts: SharedString,
}

impl Look {
    /// What the card of `issue` shows in a column of the colour `dot`. `project` is the issue's
    /// own; `with_project` adds its name to the facts (the board of all projects).
    pub fn of(issue: &Issue, dot: Hsla, project: Option<&Project>, after: Option<&After>, with_project: bool) -> Self {
        let name = project.filter(|_| with_project).map(|project| project.name.as_str());
        Self {
            dot,
            badge: badge(issue, project).into(),
            title: issue.title.clone().into(),
            quiet: !issue.is_open(),
            progress: progress(issue),
            failed: issue.run.state == "failed",
            facts: facts(issue, after, name).join(" · ").into(),
        }
    }
}

/// The box of a card: white on the grey of its column, a shadow only under the mouse.
pub fn card_box(id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
    let strong = p.line_strong;
    v_flex()
        .id(id)
        .flex_none()
        .w_full()
        .gap(theme::ICON_GAP)
        .p(px(10.))
        .rounded(theme::RADIUS_BOARD_CARD)
        .border_1()
        .border_color(p.hairline)
        .bg(p.surface)
        .text_size(theme::MESSAGE)
        .cursor_pointer()
        .hover(move |s| s.border_color(strong).shadow_sm())
}

/// The badge of a card: a dot and a word or two.
pub fn badge_box(dot: Hsla, words: impl Into<SharedString>, p: &Palette) -> Div {
    h_flex()
        .flex_none()
        .max_w_full()
        .h(px(20.))
        .px(theme::ICON_GAP)
        .gap(px(5.))
        .rounded(theme::RADIUS_BADGE)
        .border_1()
        .border_color(p.hairline)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.dim)
        .font_features(theme::tabular())
        .child(status_dot(dot))
        .child(div().min_w_0().truncate().child(words.into()))
}

/// The dot of a status, 6 px.
pub fn status_dot(color: Hsla) -> Div {
    div().flex_none().size(px(6.)).rounded_full().bg(color)
}

/// The thin bar of a run: as much of it filled as tasks are done, or a part that moves.
pub fn progress_bar(id: impl Into<ElementId>, progress: Progress, p: &Palette) -> AnyElement {
    let track = div()
        .relative()
        .w_full()
        .h(px(3.))
        .rounded_full()
        .overflow_hidden()
        .bg(p.muted);
    let fill = div()
        .absolute()
        .top_0()
        .bottom_0()
        .rounded_full()
        .bg(theme::gradient(90., p.navy_grad));
    match progress {
        Progress::Share(share) => track
            .child(fill.left_0().w(relative(share.clamp(0., 1.))))
            .into_any_element(),
        Progress::Moving => track
            .child(
                fill.w(relative(MOVING_SHARE))
                    .with_animation(id, Animation::new(MOVING).repeat(), |fill, t| {
                        fill.left(relative(moving_left(t)))
                    }),
            )
            .into_any_element(),
    }
}

/// Where the moving bar begins at `t` of its round, as a share of the track. The round starts in
/// the middle of the track: with "Reduce motion" on the bar stands still there, where it is seen.
fn moving_left(t: f32) -> f32 {
    let t = (t + 0.5).rem_euclid(1.);
    t * (1. + MOVING_SHARE) - MOVING_SHARE
}

/// The card of an issue. The caller gives it its click, its drag and its drop.
pub fn issue_card(id: impl Into<ElementId>, bar: impl Into<ElementId>, look: Look, p: &Palette) -> Stateful<Div> {
    let Look {
        dot,
        badge,
        title,
        quiet,
        progress,
        failed,
        facts,
    } = look;
    card_box(id, p)
        .child(h_flex().w_full().min_w_0().child(badge_box(dot, badge, p)))
        .child(
            div()
                .w_full()
                .line_clamp(2)
                .text_ellipsis()
                .line_height(relative(1.35))
                .font_weight(FontWeight::MEDIUM)
                .when(quiet, |s| s.text_color(p.dim).font_weight(FontWeight::NORMAL))
                .child(title),
        )
        .children(progress.map(|progress| div().w_full().py(px(2.)).child(progress_bar(bar, progress, p))))
        .when(!facts.is_empty(), |s| {
            s.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(theme::ICON_GAP)
                    .when(failed, |s| s.child(status_dot(p.bad)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .child(facts),
                    ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::{AfterPull, IssueRun, PlanTask};
    use crate::api::projects::Service;

    fn tasks(done: usize, all: usize) -> Vec<PlanTask> {
        (0..all)
            .map(|at| PlanTask {
                title: format!("Step {at}"),
                done: at < done,
                ..Default::default()
            })
            .collect()
    }

    fn running() -> IssueRun {
        IssueRun {
            state: "running".into(),
            ..Default::default()
        }
    }

    fn pull(state: &str) -> After {
        After {
            pull_request: Some(AfterPull {
                number: 57,
                state: state.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn the_badge_names_the_service_or_the_number() {
        let project = Project {
            services: vec![
                Service {
                    name: "api".into(),
                    path: "apps/api".into(),
                },
                Service {
                    name: "web".into(),
                    path: "apps/web".into(),
                },
            ],
            ..Default::default()
        };
        let mut issue = Issue {
            number: 12,
            ..Default::default()
        };
        assert_eq!(badge(&issue, Some(&project)), "#12", "about no service");
        assert_eq!(badge(&issue, None), "#12");
        issue.service = "apps/api".into();
        assert_eq!(badge(&issue, Some(&project)), "api", "the name, not the path");
        // A folder that is gone, or a project that is not listed: the path it holds.
        issue.service = "apps/old".into();
        assert_eq!(badge(&issue, Some(&project)), "apps/old");
        assert_eq!(badge(&issue, None), "apps/old");
    }

    #[test]
    fn the_facts_say_how_far_the_plan_is() {
        let mut issue = Issue {
            status: "backlog".into(),
            ..Default::default()
        };
        assert_eq!(facts(&issue, None, None), ["no plan yet"]);
        issue.plan = "  \n".into();
        assert_eq!(facts(&issue, None, None), ["no plan yet"], "spaces are no plan");
        issue.plan = "First the entry, then the test.".into();
        assert_eq!(facts(&issue, None, None), ["plan, no tasks"]);
        issue.tasks = tasks(0, 6);
        assert_eq!(facts(&issue, None, None), ["plan 0/6"]);
        // Tasks without a plan text are a plan too.
        issue.plan.clear();
        assert_eq!(facts(&issue, None, None), ["plan 0/6"]);
        // Work has started: it has a folder of its own.
        issue.worktree = Some("/work/wt".into());
        issue.tasks = tasks(3, 7);
        assert_eq!(facts(&issue, None, None), ["task 3 of 7"]);
        issue.tasks = tasks(4, 4);
        assert_eq!(facts(&issue, None, None), ["task 4 of 4"]);
        // Started without tasks.
        issue.tasks.clear();
        assert_eq!(facts(&issue, None, None), ["no plan yet"]);
    }

    #[test]
    fn the_pull_request_is_said_only_when_it_is_known() {
        let issue = Issue {
            status: "in_progress".into(),
            worktree: Some("/work/wt".into()),
            tasks: tasks(4, 4),
            ..Default::default()
        };
        assert_eq!(facts(&issue, None, None), ["task 4 of 4"], "nobody asked");
        assert_eq!(
            facts(&issue, Some(&After::default()), None),
            ["task 4 of 4"],
            "asked: there is none"
        );
        assert_eq!(
            facts(&issue, Some(&pull("open")), None),
            ["task 4 of 4", "pull request open"]
        );
        assert_eq!(
            facts(&issue, Some(&pull("merged")), None),
            ["task 4 of 4", "pull request merged"]
        );
        assert_eq!(facts(&issue, Some(&pull("closed")), None), ["task 4 of 4"]);
    }

    #[test]
    fn the_project_comes_last_and_a_failed_run_first() {
        let mut issue = Issue {
            status: "todo".into(),
            tasks: tasks(0, 2),
            ..Default::default()
        };
        assert_eq!(
            facts(&issue, Some(&pull("open")), Some("shop-mono")),
            ["plan 0/2", "pull request open", "shop-mono"]
        );
        assert_eq!(facts(&issue, None, Some("")), ["plan 0/2"], "a project without a name");
        issue.run.state = "failed".into();
        assert_eq!(
            facts(&issue, None, Some("shop-mono")),
            ["run failed", "plan 0/2", "shop-mono"]
        );
        // Without any plan the failure is all there is to say: the line stays short.
        issue.tasks.clear();
        assert_eq!(facts(&issue, None, Some("shop-mono")), ["run failed", "shop-mono"]);
        issue.plan = "First this.".into();
        assert_eq!(facts(&issue, None, None), ["run failed", "plan, no tasks"]);
    }

    #[test]
    fn the_moving_bar_stands_in_the_track_when_it_does_not_move() {
        // With "Reduce motion" on a repeating animation stays at its start.
        let left = moving_left(0.);
        assert!(left > 0. && left + MOVING_SHARE < 1., "{left}");
        // Over a round it comes in from the left edge and leaves at the right one.
        assert!((moving_left(0.5) + MOVING_SHARE).abs() < 1e-6);
        assert!(moving_left(0.4999) > 0.99);
    }

    #[test]
    fn a_closed_issue_without_a_plan_says_nothing_of_plans() {
        let mut issue = Issue {
            status: "done".into(),
            ..Default::default()
        };
        assert!(facts(&issue, None, None).is_empty());
        assert_eq!(facts(&issue, None, Some("argus-demo")), ["argus-demo"]);
        issue.status = "canceled".into();
        assert!(facts(&issue, None, None).is_empty());
        // What it had is still said.
        issue.tasks = tasks(2, 2);
        assert_eq!(facts(&issue, None, None), ["plan 2/2"]);
    }

    #[test]
    fn the_bar_shows_only_while_a_run_goes_on() {
        let mut issue = Issue {
            tasks: tasks(3, 7),
            ..Default::default()
        };
        assert_eq!(progress(&issue), None, "no run");
        issue.run = running();
        assert_eq!(progress(&issue), Some(Progress::Share(3. / 7.)));
        issue.tasks = tasks(0, 5);
        assert_eq!(progress(&issue), Some(Progress::Share(0.)));
        issue.tasks = tasks(2, 2);
        assert_eq!(progress(&issue), Some(Progress::Share(1.)));
        // No tasks to count: it moves.
        issue.tasks.clear();
        assert_eq!(progress(&issue), Some(Progress::Moving));
        issue.run.state = "failed".into();
        assert_eq!(progress(&issue), None);
    }

    #[test]
    fn a_card_takes_its_words_from_the_issue() {
        let project = Project {
            name: "shop-mono".into(),
            services: vec![Service {
                name: "api".into(),
                path: "apps/api".into(),
            }],
            ..Default::default()
        };
        let issue = Issue {
            number: 7,
            title: "Charge the saved card at checkout".into(),
            status: "in_progress".into(),
            service: "apps/api".into(),
            worktree: Some("/work/wt".into()),
            tasks: tasks(3, 7),
            run: running(),
            ..Default::default()
        };
        let dot = Palette::light().status_named("navy");
        let look = Look::of(&issue, dot, Some(&project), None, false);
        assert_eq!(look.badge.as_ref(), "api");
        assert_eq!(look.facts.as_ref(), "task 3 of 7");
        assert!(!look.quiet && !look.failed);
        assert_eq!(look.progress, Some(Progress::Share(3. / 7.)));
        // All projects together: the project is named.
        let look = Look::of(&issue, dot, Some(&project), Some(&pull("open")), true);
        assert_eq!(look.facts.as_ref(), "task 3 of 7 · pull request open · shop-mono");
    }
}
