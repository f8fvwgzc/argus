//! What starts a run on an issue's page, and the model that will do it.
//!
//! - **Before the plan is approved** (no folder of its own, no queue): no conversation and no
//!   message box. A bar at the foot has one line for words, the model, "Make plan" or "Plan
//!   again", and the main button: "Approve and start" sends the chosen tasks to the model one by
//!   one. The bar says why when that cannot be.
//! - **After that** the page is the conversation with the box a run is started from: "Ask" and
//!   "Make plan", and "Continue work" once there is a folder to work in. The page turns at the
//!   click that starts the work, before the engine has answered ([`Approval`]); the box comes up
//!   from the bottom edge when the plan has gone up into the head ([`Foot`]).
//! - **The queue** of an approved plan has one slim line over the box ([`QueueLine`]): the task
//!   the model works on, or where the queue stopped or failed and why, with "Continue with task
//!   4". The button names its task, so that it is not taken for "Continue work" of the message
//!   box under it, which sends the words of the box as one more turn of work.
//! - **A plan that is not approved, in an issue whose work was started** (it has a folder of its
//!   own and tasks, and no queue): a plan that was written anew in the conversation, a start the
//!   engine took back after the folder was made, or an issue from before there were queues. The
//!   same line says so, names the first task and has "Approve and start": the approval itself,
//!   sent from where the user stands. "Continue work" of the box stays what it is: the whole
//!   plan in one run.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::issue::{IssueView, cannot_start};
use crate::api::board::{Issue, Routes, WorkPlace};
use crate::theme::{self, Palette};
use crate::ui::chat::{busy_dots, column};
use crate::ui::projects::style;
use crate::ui::providers::{Auto, Picker, blocked};
use crate::ui::widgets::DotState;
use crate::ui::{composer, widgets};

/// The height of the line for words in the bar at the foot of a plan while it holds one line:
/// the model and the buttons beside it are centred in a room of this height.
const BAR_LINE: Pixels = px(36.);

/// What the bar at the foot of a plan offers as its main step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offer {
    /// There is no plan: a model writes one.
    MakePlan,
    /// A plan in words, without a list of tasks: the work starts with the whole of it.
    Start,
    /// A plan with tasks: the chosen ones go to the model one by one.
    Approve,
}

pub(super) fn offer(issue: &Issue) -> Offer {
    match (issue.tasks.is_empty(), issue.plan.trim().is_empty()) {
        (false, _) => Offer::Approve,
        (true, false) => Offer::Start,
        (true, true) => Offer::MakePlan,
    }
}

/// What became of a start of the work that was made with a click in this window, as the board has
/// the issue now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Approval {
    /// The engine has not answered yet: the run is being prepared.
    Waits,
    /// The engine knows it: the issue has a queue, or a folder of its own.
    Stands,
    /// It did not start: the page is the plan again, and the board says why.
    Refused,
}

pub(super) fn approval(issue: &Issue) -> Approval {
    match (issue.awaits_approval(), issue.is_running()) {
        (false, _) => Approval::Stands,
        (true, true) => Approval::Waits,
        (true, false) => Approval::Refused,
    }
}

/// The page of the issue is its plan, with no conversation and no message box: nothing was
/// started on it, neither as the engine has it nor with a click in this window a moment ago
/// (`started_here`).
pub(super) fn is_plan_page(issue: &Issue, started_here: bool) -> bool {
    issue.awaits_approval() && !started_here
}

/// Where the queue of an approved plan stands, for the one line over the message box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum QueueLine {
    /// "Task 2 of 5 · <title>": the model works on it, or it starts by itself.
    AtWork { number: usize, all: usize, title: String },
    /// "Stopped before task 3", with the title of that task. `number`: the task "Continue" sends.
    /// `why`: the engine's reason, when it stopped the queue itself (it was started again, or
    /// was closed while the task ran); empty after a stop of the user's.
    Stopped { number: usize, title: String, why: String },
    /// "Task 3 failed" and why. `next`: the number of the task "Continue" sends, when one is left.
    Failed {
        number: usize,
        why: String,
        next: Option<usize>,
    },
    /// "The plan is not approved", with the task an approval sends first: the issue has a
    /// folder of its own and tasks to do, and no queue.
    NotApproved { number: usize, title: String },
}

/// The words of the button that goes on with a queue: it names the task it sends, "Continue
/// with task 4". Without a task to send (the button is off then) it is "Continue".
pub(super) fn continue_label(next: Option<usize>) -> String {
    match next {
        Some(number) => format!("Continue with task {number}"),
        None => "Continue".into(),
    }
}

/// The line of the queue; `None` for a queue that is done, for an issue without a queue that
/// has nothing to approve, and while a run goes on that is not the queue's (the line of that
/// run says what it does). `started_here`: the plan was approved in this window and the engine
/// has not answered yet.
pub(super) fn queue_line(issue: &Issue, started_here: bool) -> Option<QueueLine> {
    let all = issue.tasks.len();
    let title = |at: usize| issue.tasks[at].title.clone();
    let Some(queue) = &issue.queue else {
        let at = issue.next_task()?;
        if issue.is_running() {
            // Approved a moment ago: the first chosen task is the one that starts.
            return started_here.then(|| QueueLine::AtWork {
                number: at + 1,
                all,
                title: title(at),
            });
        }
        // Its work was started and its plan has no approval: the tasks wait for one. Before
        // the work is started the page is the plan, with the approval in the bar at its foot.
        let waits = issue.is_open() && issue.has_worktree();
        return waits.then(|| QueueLine::NotApproved {
            number: at + 1,
            title: title(at),
        });
    };
    if queue.is_on() {
        let at = issue.task_at_work()?;
        return Some(QueueLine::AtWork {
            number: at + 1,
            all,
            title: title(at),
        });
    }
    if !queue.can_continue() || issue.is_running() {
        return None;
    }
    let next = issue.next_task();
    if queue.is_failed() {
        // The task that failed is the one the queue stands at.
        let at = queue.at.and_then(|at| usize::try_from(at).ok()).filter(|at| *at < all);
        // An engine that gives no reason with the queue has it with the run that failed.
        let why = match queue.why.trim() {
            "" => issue.run.error.as_deref().unwrap_or_default(),
            why => why,
        };
        return Some(QueueLine::Failed {
            number: at.or(next)? + 1,
            why: widgets::readable_error(why),
            next: next.map(|at| at + 1),
        });
    }
    let at = next?;
    Some(QueueLine::Stopped {
        number: at + 1,
        title: title(at),
        why: widgets::readable_error(&queue.why),
    })
}

/// What the line over the message box says of a plan that has no approval, in an issue whose
/// work was started.
pub(super) const NOT_APPROVED: &str = "The plan is not approved";

/// What the buttons of the line say when the mouse rests on them and they work.
const SENDS_ONE_BY_ONE: &str = "Send this task to the model, then the chosen tasks after it one by one";

/// How the foot of the conversation (the message box and the line over it) is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Foot {
    /// Not yet: the plan is on its way up into the head.
    Hidden,
    /// It comes up from the bottom edge: this share of its way is behind it, 0 to 1. `moves`:
    /// false with "Reduce motion", where it only fades in at its place.
    Rising { share: f32, moves: bool },
    /// As ever.
    There,
}

/// How far under its place the message box begins to come up.
const RISE: f32 = 96.;

/// How far under its place the foot stands, and how much of it shows, at a share of its way.
pub(super) fn risen(share: f32, moves: bool) -> (Pixels, f32) {
    let share = share.clamp(0., 1.);
    let way = theme::ease_enter()(share);
    let down = if moves { px(RISE * (1. - way)) } else { px(0.) };
    // It is there before it has arrived: the last half of the way it is full.
    (down, (share * 2.).min(1.))
}

/// What the bar says while the open sheet of a task holds a change that is not saved.
pub(super) const SAVE_FIRST: &str = "Save or discard the change in the open task first.";

/// Why the plan cannot be approved now; `None` when "Approve and start" works. `unsaved`: the
/// open sheet of a task holds a change that is not saved (`TaskSheet::holds_unsaved`): the
/// approval would send the task as it is saved, and what was typed would not go with it.
/// `place`: see [`cannot_start`].
pub(super) fn cannot_approve(issue: &Issue, place: Option<&WorkPlace>, unsaved: bool) -> Option<String> {
    if let Some(why) = cannot_start(issue, place) {
        return Some(why);
    }
    if unsaved {
        return Some(SAVE_FIRST.into());
    }
    if issue.next_task().is_some() {
        return None;
    }
    let why = match issue.tasks.iter().all(|task| task.done) {
        // The mark of a done task can be taken off before the approval: it then runs again.
        true => "Every task is done. Take the mark off a task to run it again.",
        false => "No task is chosen. Tick the tasks the model should do.",
    };
    Some(why.into())
}

/// What the Enter key in the line of the bar starts: the plan, while there is none. With a plan
/// it starts nothing: the work is started with a click, never by a key that was meant for a
/// new line.
pub(super) fn enter_before_approval(issue: &Issue) -> Option<&'static str> {
    (offer(issue) == Offer::MakePlan).then_some("plan")
}

/// What a run does that goes on before the approval, for the line in the card "Plan": who does
/// what, and its last step.
pub(super) fn doing(issue: &Issue) -> (String, String) {
    let mode = issue.run.mode.as_deref().unwrap_or_default();
    let who = issue.routes.of(mode).provider.as_str();
    let what = match (mode, who) {
        ("plan", "") => "Writing the plan".to_string(),
        ("plan", who) => format!("{who} writes the plan"),
        ("work", "") => "Starting the work".to_string(),
        ("work", who) => format!("{who} starts the work"),
        (_, "") => "Answering".to_string(),
        (_, who) => format!("{who} answers"),
    };
    (what, issue.run.last.clone())
}

/// Why the last run before the approval ended without what it was for; `None` while one goes on
/// and after one that ended well.
pub(super) fn run_failed(issue: &Issue) -> Option<String> {
    let error = issue.run.error.as_deref().filter(|_| !issue.is_running())?;
    let what = match issue.run.mode.as_deref() {
        Some("plan") => "The plan was not written.",
        Some("work") => "The work did not start.",
        _ => "There was no answer.",
    };
    Some(format!("{what} {}", widgets::readable_error(error)).trim().to_string())
}

/// Why nothing can run on this issue; `None` when at least one button works.
fn nothing_runs(routes: &Routes) -> Option<String> {
    let all = [&routes.discuss, &routes.plan, &routes.work];
    let all: Option<Vec<&String>> = all.into_iter().map(|route| route.error.as_ref()).collect();
    Some(all?.first()?.replace('`', ""))
}

/// The name of the button that starts the work, or goes on with it.
fn work_name(issue: &Issue) -> &'static str {
    if issue.has_worktree() { "Continue work" } else { "Start" }
}

/// What the Enter key in the message box starts: a question that only reads, or the work when
/// a link of the panel filled the box with a request to change files ("Ask Codex to fix the
/// conflicts", "Ask Codex to fix the findings") and there is a worktree to change them in.
pub(super) fn enter_mode(for_work: bool, has_worktree: bool) -> &'static str {
    if for_work && has_worktree { "work" } else { "discuss" }
}

/// What the buttons may change, and what Enter sends when it is not a question.
fn may_change(issue: &Issue, for_work: bool) -> String {
    if nothing_runs(&issue.routes).is_none()
        && let Some(error) = &issue.routes.work.error
    {
        return format!("Read only. {}", error.replace('`', ""));
    }
    match issue.worktree.as_deref() {
        Some(folder) if for_work => format!(
            "Enter sends this as work: it can edit files in {}",
            style::base_name(folder)
        ),
        Some(folder) => format!("Ask: read only. Work: can edit files in {}", style::base_name(folder)),
        // A finished issue waits for no first start: what can be done here reads only.
        None if !issue.is_open() => "Read only".into(),
        None => "Read only until you start the work".into(),
    }
}

impl IssueView {
    /// Where the work on an issue will be done, as far as it is known.
    fn work_place<'a>(&self, issue: &Issue, cx: &'a Context<Self>) -> Option<&'a WorkPlace> {
        self.data.read(cx).work_place(issue)
    }

    /// Starts a run with what is in the message box.
    pub(super) fn send(&mut self, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let message = composer::text(&self.message, cx);
        let route = issue.routes.of(mode);
        let blocked = mode == "work" && cannot_start(&issue, self.work_place(&issue, cx)).is_some();
        if blocked || issue.is_running() || route.error.is_some() || (mode == "discuss" && message.is_empty()) {
            return;
        }
        self.leave(cx);
        composer::clear(&self.message, window, cx);
        self.for_work = false;
        // The work starts from the plan: the page is the conversation from this click on.
        if mode == "work" && self.is_plan(&issue) {
            self.sheet.update(cx, |sheet, cx| sheet.close(window, cx));
            self.take_off(&issue, cx);
        }
        self.data.update(cx, |data, cx| data.run(&issue.id, mode, message, cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
    }

    /// Goes on with a queue that was stopped or failed: the next chosen task that is not done.
    fn continue_queue(&mut self, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        if cannot_start(&issue, self.work_place(&issue, cx)).is_some() {
            return;
        }
        self.data.update(cx, |data, cx| data.continue_queue(&issue.id, cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
    }

    /// Approves the plan of an issue whose work was started already, from the line over the
    /// message box: the same request as [`Self::approve`], without words (the message box
    /// under the line keeps what is written in it) and without the way up into the head: the
    /// page is the conversation already.
    fn approve_here(&mut self, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let unsaved = self.sheet.read(cx).holds_unsaved(&issue.id, cx);
        let line = queue_line(&issue, self.started_here(&issue));
        let blocked = cannot_approve(&issue, self.work_place(&issue, cx), unsaved);
        if !matches!(line, Some(QueueLine::NotApproved { .. })) || blocked.is_some() {
            return;
        }
        self.leave(cx);
        self.data
            .update(cx, |data, cx| data.approve(&issue.id, String::new(), cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
    }

    /// Approves the plan: the chosen tasks go to the model one by one, with what stands in the
    /// line of the bar. The page is the conversation from this click on, and the plan goes up
    /// into the head (`issue.rs`, [`IssueView::take_off`]).
    pub(super) fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let unsaved = self.sheet.read(cx).holds_unsaved(&issue.id, cx);
        if cannot_approve(&issue, self.work_place(&issue, cx), unsaved).is_some() {
            return;
        }
        let message = composer::text(&self.message, cx);
        self.leave(cx);
        composer::clear(&self.message, window, cx);
        self.for_work = false;
        // The work begins: the sheet of a task gives the page back.
        self.sheet.update(cx, |sheet, cx| sheet.close(window, cx));
        self.take_off(&issue, cx);
        self.data.update(cx, |data, cx| data.approve(&issue.id, message, cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
    }

    /// The bar at the foot of a plan that waits for approval: one line for words, the model,
    /// and what makes the plan or starts the work.
    pub(super) fn action_bar(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let running = issue.is_running();
        let offer = offer(issue);
        // What this card says needs no line in the bar.
        let ground = self.ground_card(issue, p, cx);
        let plan_off = running || issue.routes.plan.error.is_some();
        let plan_why = Auto::of(&[("Make plan", &issue.routes.plan)]).why.join("\n");
        let plan = |primary: bool| {
            Button::new("issue-make-plan")
                .label(if offer == Offer::MakePlan {
                    "Make plan"
                } else {
                    "Plan again"
                })
                .rounded(theme::RADIUS_BUTTON)
                .when(primary, |b| b.primary())
                .disabled(plan_off)
                .when(!plan_why.is_empty(), |b| b.tooltip(widgets::folded(&plan_why)))
                .on_click(cx.listener(|this, _, window, cx| this.send("plan", window, cx)))
                .into_any_element()
        };
        // Why the main button is off, said in the bar: a button that is off shows no tip.
        let place = self.work_place(issue, cx);
        let blocked_work = match offer {
            Offer::Approve => cannot_approve(issue, place, self.sheet.read(cx).holds_unsaved(&issue.id, cx)),
            _ => cannot_start(issue, place),
        };
        let work_why = match &blocked_work {
            Some(why) => why.clone(),
            None => Auto::of(&[("Start", &issue.routes.work)]).why.join("\n"),
        };
        let work = |id: &'static str, label: &'static str, primary: bool| {
            let approves = offer == Offer::Approve;
            Button::new(id)
                .label(label)
                .rounded(theme::RADIUS_BUTTON)
                .map(|b| if primary { b.primary() } else { b.ghost() })
                .disabled(blocked_work.is_some())
                .when(!work_why.is_empty(), |b| b.tooltip(widgets::folded(&work_why)))
                .on_click(cx.listener(move |this, _, window, cx| match approves {
                    true => this.approve(window, cx),
                    false => this.send("work", window, cx),
                }))
                .into_any_element()
        };
        // An issue that is done waits for nothing: its buttons do not call.
        let calls = issue.is_open();
        let buttons = match offer {
            Offer::MakePlan => vec![work("issue-start", "Start without a plan", false), plan(calls)],
            Offer::Start => vec![plan(false), work("issue-start", "Start", calls)],
            Offer::Approve => vec![plan(false), work("issue-approve", "Approve and start", calls)],
        };
        let said = match (offer, blocked_work.as_ref().filter(|_| !running && ground.is_none())) {
            (Offer::MakePlan, _) => None,
            (_, why) => why.cloned(),
        };
        let nothing = nothing_runs(&issue.routes);
        let line = div()
            .flex_1()
            .min_w_0()
            .px(theme::MD)
            .rounded(theme::RADIUS_BUTTON)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.surface)
            .child(composer::text_area(&self.message));
        let bar = v_flex()
            .w_full()
            // With one line of words it is as high as every bar.
            .py((theme::TITLEBAR - BAR_LINE) / 2.)
            .gap(theme::SM)
            .children(ground)
            .children(nothing.map(|why| blocked("issue-providers", why, &self.state, p)))
            .children(said.map(|why| div().w_full().text_size(theme::CAPTION).text_color(p.dim).child(why)))
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .gap(theme::SM)
                    .child(line)
                    // Beside one line of words everything is centred on it; beside more, the model
                    // and the buttons stay at the last line.
                    .child(h_flex().flex_none().h(BAR_LINE).child(self.picker(issue, p, cx)))
                    .children(
                        buttons
                            .into_iter()
                            .map(|button| h_flex().flex_none().h(BAR_LINE).child(button)),
                    ),
            );
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(p.hairline)
            .bg(p.window)
            .child(column(bar))
            .into_any_element()
    }

    /// The model of this issue, for every kind of work on it.
    fn picker(&self, issue: &Issue, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (data, id, routes) = (self.data.clone(), issue.id.clone(), &issue.routes);
        Picker {
            id: "issue-model".into(),
            providers: self.providers.read(cx).list(),
            works: &["discuss", "plan", "work"],
            chosen: issue.pick.as_ref(),
            auto: Some(match issue.pick {
                Some(_) => Auto::by_rules(),
                None => Auto::of(&[
                    ("Ask", &routes.discuss),
                    ("Make plan", &routes.plan),
                    (work_name(issue), &routes.work),
                ]),
            }),
            anchor: Anchor::BottomLeft,
        }
        .build(p, move |pick, _, cx| {
            data.update(cx, |data, cx| data.choose(&id, pick, cx))
        })
    }

    /// How long the run of the issue goes on, for the line over the message box.
    fn run_time(issue: &Issue, p: &Palette) -> Option<gpui::Div> {
        let seconds = widgets::unix_now() - issue.run.started_at;
        let time = (issue.run.started_at > 0 && seconds > 0).then(|| style::duration(seconds * 1000))?;
        Some(
            div()
                .flex_none()
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(time),
        )
    }

    /// The one line of the queue over the message box: the task the model works on with its
    /// last step, or where the queue stopped or failed, with "Continue".
    fn queue_row(&self, issue: &Issue, line: QueueLine, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let strong = |text: String| {
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .font_features(theme::tabular())
                .text_color(p.ink)
                .child(text)
        };
        // Words that are cut where the line ends: all of them are in the tip.
        let cut = |id: &'static str, text: String| {
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .text_color(p.dim)
                .tooltip(widgets::wide_tip(text.clone()))
                .child(text)
        };
        let dot = |id: &'static str, state: DotState| {
            h_flex()
                .flex_none()
                .w(px(14.))
                .justify_center()
                .child(widgets::state_dot(id, state, p))
        };
        let go_on = |next: Option<usize>, cx: &mut Context<Self>| {
            let blocked = match next {
                Some(_) => cannot_start(issue, self.work_place(issue, cx)),
                None => Some("No task is left: every task is done or left out.".to_string()),
            };
            let what = match &blocked {
                Some(why) => why.clone(),
                None => SENDS_ONE_BY_ONE.to_string(),
            };
            Button::new("issue-queue-continue")
                .label(continue_label(next))
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(blocked.is_some())
                .tooltip(widgets::folded(&what))
                .on_click(cx.listener(|this, _, _, cx| this.continue_queue(cx)))
        };
        let row = h_flex()
            .w_full()
            .min_h(theme::BUTTON_SMALL)
            .pb(theme::SM)
            .gap(theme::SM)
            .text_size(theme::LABEL);
        let row = match line {
            QueueLine::AtWork { number, all, title } => {
                let last = issue.run.last.clone();
                row.child(dot("issue-queue-dot", DotState::Working))
                    .child(strong(format!("Task {number} of {all}")))
                    .child(
                        cut("issue-queue-title", title)
                            .flex_shrink_0()
                            .max_w(gpui::relative(0.5))
                            .text_color(p.ink),
                    )
                    .child(match last.is_empty() {
                        true => div().flex_1().into_any_element(),
                        false => cut("issue-queue-last", last).flex_1().into_any_element(),
                    })
                    .children(Self::run_time(issue, p))
            }
            // After a stop of the user's: the title of the task that comes next. When the
            // engine stopped the queue itself, its reason is what the user needs to read: the
            // title is in the list of the plan and in the tip of the line.
            QueueLine::Stopped { number, title, why } => row
                .child(dot("issue-queue-dot", DotState::NeedsYou))
                .child(strong(format!("Stopped before task {number}")))
                .child(match why.is_empty() {
                    true => cut("issue-queue-title", title).flex_1(),
                    false => div()
                        .id("issue-queue-why")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.dim)
                        .tooltip(widgets::wide_tip(format!("{why}\nTask {number}: {title}")))
                        .child(why),
                })
                .child(go_on(Some(number), cx)),
            QueueLine::Failed { number, why, next } => row
                .child(dot("issue-queue-dot", DotState::Down))
                .child(strong(format!("Task {number} failed")).text_color(p.bad))
                .child(cut("issue-queue-why", why).flex_1())
                .child(go_on(next, cx)),
            // The task an approval sends first; when it cannot be approved now, why, in its
            // place: a button that is off shows no tip.
            QueueLine::NotApproved { number, title } => {
                let unsaved = self.sheet.read(cx).holds_unsaved(&issue.id, cx);
                let blocked = cannot_approve(issue, self.work_place(issue, cx), unsaved);
                let task = format!("Task {number}: {title}");
                let says = match &blocked {
                    Some(why) => div()
                        .id("issue-queue-why")
                        .min_w_0()
                        .truncate()
                        .text_color(p.dim)
                        .tooltip(widgets::wide_tip(format!("{why}\n{task}")))
                        .child(why.clone()),
                    None => cut("issue-queue-title", task),
                };
                row.child(dot("issue-queue-dot", DotState::NeedsYou))
                    .child(strong(NOT_APPROVED.to_string()))
                    .child(says.flex_1())
                    .child(
                        Button::new("issue-queue-approve")
                            .label("Approve and start")
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .disabled(blocked.is_some())
                            .tooltip(widgets::folded(blocked.as_deref().unwrap_or(SENDS_ONE_BY_ONE)))
                            .on_click(cx.listener(|this, _, _, cx| this.approve_here(cx))),
                    )
            }
        };
        column(row).into_any_element()
    }

    /// What the model does now, or why it stopped; for an approved plan, where its queue stands.
    fn status(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(line) = queue_line(issue, self.started_here(issue)) {
            return Some(self.queue_row(issue, line, p, cx));
        }
        let row = h_flex().pb(theme::SM).gap(theme::SM).text_size(theme::LABEL);
        let row = if issue.is_running() {
            let doing = match (issue.run.last.as_str(), issue.run.mode.as_deref()) {
                ("", Some("plan")) => "Making a plan",
                ("", Some("work")) => "Working",
                ("", _) => "Thinking",
                (last, _) => last,
            };
            row.text_color(p.dim)
                .child(busy_dots("issue-busy", p))
                .child(div().min_w_0().truncate().child(doing.to_string()))
                .children(Self::run_time(issue, p))
        } else {
            let error = issue.run.error.as_deref()?;
            if self.talk.read(cx).ends_with_error() {
                return None;
            }
            row.text_color(p.bad)
                .child(div().min_w_0().child(widgets::readable_error(error)))
        };
        Some(column(row).into_any_element())
    }

    /// What was said, what the model does now, and the message box: the page of an issue whose
    /// work was started. `foot_room`: what the foot (all but what was said) keeps free at its
    /// right for the open panel ([`super::panel::foot_room`]). `shown`: whether the foot is
    /// there, or still comes up after an approval.
    pub(super) fn conversation(
        &self,
        issue: &Issue,
        foot_room: Pixels,
        shown: Foot,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let empty = composer::text(&self.message, cx).is_empty();
        let nothing = nothing_runs(&issue.routes);
        let button = |id: &'static str, label: &'static str, mode: &'static str, off: bool| {
            let route = issue.routes.of(mode);
            let what = Auto::of(&[(label, route)]).why.join("\n");
            Button::new(id)
                .label(label)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(off || route.error.is_some())
                .when(!what.is_empty(), |b| b.tooltip(widgets::folded(&what)))
                .map(|b| match mode {
                    "work" => b.primary(),
                    "discuss" => b.ghost(),
                    _ => b,
                })
                .on_click(cx.listener(move |this, _, window, cx| this.send(mode, window, cx)))
                .into_any_element()
        };
        let actions: Vec<AnyElement> = if issue.is_running() {
            let (data, id) = (self.data.clone(), issue.id.clone());
            let stop = composer::stop_button("issue-stop", move |cx| data.update(cx, |data, cx| data.stop(&id, cx)));
            vec![stop.into_any_element()]
        } else {
            let mut buttons = vec![
                button("issue-ask", "Ask", "discuss", empty),
                button("issue-make-plan", "Make plan", "plan", false),
            ];
            // Without a folder of its own the work goes on through the queue, in the line over
            // the box.
            if issue.has_worktree() {
                buttons.push(button("issue-work", work_name(issue), "work", false));
            }
            buttons
        };
        let foot = v_flex()
            .flex_1()
            .min_w_0()
            .children(
                self.ground_card(issue, p, cx)
                    .map(|card| column(div().pb(theme::SM).child(card))),
            )
            .children(self.status(issue, p, cx))
            .children(nothing.map(|why| {
                column(
                    div()
                        .pb(theme::SM)
                        .child(blocked("issue-providers", why, &self.state, p)),
                )
            }))
            .child(composer::composer(
                &self.message,
                Some(may_change(issue, self.for_work && !empty).into()),
                vec![self.picker(issue, p, cx)],
                actions,
                p,
            ));
        // The open panel may lie over what was said, never over the box and its buttons.
        let foot = h_flex()
            .flex_none()
            .w_full()
            .items_start()
            .child(foot)
            .when(foot_room > px(0.), |row| row.child(div().flex_none().w(foot_room)));
        let foot = match shown {
            Foot::Hidden => None,
            Foot::There => Some(foot),
            // It has its room at once and is drawn under it, past the edge of the window, so
            // what was said does not move while the box comes up.
            Foot::Rising { share, moves } => {
                let (down, opacity) = risen(share, moves);
                Some(foot.relative().top(down).opacity(opacity))
            }
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(div().flex_1().min_h_0().child(self.talk.clone()))
            .children(foot)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::PlanTask;

    fn task(done: bool, skip: bool) -> PlanTask {
        PlanTask {
            title: "A task".into(),
            done,
            skip,
            ..Default::default()
        }
    }

    #[test]
    fn the_bar_offers_what_the_plan_allows_and_says_why_it_cannot_be_approved() {
        let mut issue = Issue::default();
        // No plan: a model writes one; Enter in the line asks for it.
        assert_eq!(offer(&issue), Offer::MakePlan);
        assert_eq!(enter_before_approval(&issue), Some("plan"));
        // A plan in words alone: the work starts with the whole of it, by a click only.
        issue.plan = "Do it in two steps.".into();
        assert_eq!(offer(&issue), Offer::Start);
        assert_eq!(enter_before_approval(&issue), None);
        // Tasks: they are approved.
        issue.tasks = vec![task(true, false), task(false, false), task(false, true)];
        assert_eq!(offer(&issue), Offer::Approve);
        assert_eq!(enter_before_approval(&issue), None, "no key starts the work");
        assert_eq!(cannot_approve(&issue, None, false), None, "one task is chosen");

        issue.tasks[1].skip = true;
        assert_eq!(
            cannot_approve(&issue, None, false).as_deref(),
            Some("No task is chosen. Tick the tasks the model should do.")
        );
        issue.tasks = vec![task(true, false), task(true, true)];
        assert_eq!(
            cannot_approve(&issue, None, false).as_deref(),
            Some("Every task is done. Take the mark off a task to run it again.")
        );

        // What stops every start comes first.
        issue.tasks = vec![task(false, false)];
        issue.routes.work.error = Some("Codex is not signed in. Run `codex login` in Terminal.".into());
        assert_eq!(
            cannot_approve(&issue, None, false).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        issue.routes.work.error = None;
        issue.run.state = "running".into();
        assert_eq!(
            cannot_approve(&issue, None, false).as_deref(),
            Some("It is answering. Wait for the answer, or stop it.")
        );
    }

    #[test]
    fn a_plan_is_not_approved_over_a_change_that_is_not_saved() {
        let mut issue = Issue {
            tasks: vec![task(false, false), task(false, false)],
            ..Default::default()
        };
        assert_eq!(cannot_approve(&issue, None, false), None);
        // The open sheet holds typed words that are not saved: the approval would send the
        // task without them. The button is off, and the bar and its tip say what to do.
        assert_eq!(
            cannot_approve(&issue, None, true).as_deref(),
            Some("Save or discard the change in the open task first.")
        );
        // It is said before "no task is chosen": the change may be what the user came for.
        issue.tasks = vec![task(false, true)];
        assert_eq!(cannot_approve(&issue, None, true).as_deref(), Some(SAVE_FIRST));
        // What stops every start is said first, and saving does not help against it.
        issue.run.state = "running".into();
        assert_eq!(
            cannot_approve(&issue, None, true).as_deref(),
            Some("It is answering. Wait for the answer, or stop it.")
        );
    }

    #[test]
    fn the_plan_card_says_who_writes_and_why_a_run_failed() {
        let mut issue = Issue::default();
        issue.run.state = "running".into();
        issue.run.mode = Some("plan".into());
        assert_eq!(
            doing(&issue),
            ("Writing the plan".into(), String::new()),
            "an older engine names no one"
        );
        issue.routes.plan.provider = "Codex".into();
        issue.run.last = "Read apps/web/src/cart.tsx".into();
        assert_eq!(
            doing(&issue),
            ("Codex writes the plan".into(), "Read apps/web/src/cart.tsx".into())
        );
        issue.run.mode = Some("work".into());
        issue.routes.work.provider = "Claude".into();
        assert_eq!(doing(&issue).0, "Claude starts the work");
        issue.run.mode = Some("discuss".into());
        assert_eq!(doing(&issue).0, "Answering");
        assert_eq!(run_failed(&issue), None, "it goes on");

        issue.run.state = "failed".into();
        issue.run.mode = Some("plan".into());
        assert_eq!(run_failed(&issue), None, "no reason is known");
        issue.run.error = Some("The model gave no answer in 300 seconds.".into());
        assert_eq!(
            run_failed(&issue).as_deref(),
            Some("The plan was not written. The model gave no answer in 300 seconds.")
        );
        issue.run.mode = Some("work".into());
        assert!(run_failed(&issue).unwrap().starts_with("The work did not start. "));
        // The next run takes the old reason away.
        issue.run.state = "running".into();
        assert_eq!(run_failed(&issue), None);
    }

    #[test]
    fn the_composer_says_what_may_change_and_what_is_missing() {
        let mut issue = Issue::default();
        assert_eq!(nothing_runs(&issue.routes), None, "an older daemon says nothing");
        assert_eq!(may_change(&issue, false), "Read only until you start the work");
        // Done or canceled without a folder: nothing is waited for.
        for status in ["done", "canceled"] {
            issue.status = status.into();
            assert_eq!(may_change(&issue, false), "Read only");
        }
        issue.status = "todo".into();
        issue.worktree = Some("/src/repo-a-fix".into());
        assert_eq!(
            may_change(&issue, false),
            "Ask: read only. Work: can edit files in repo-a-fix"
        );
        // A link of the panel filled the box: Enter is work then, and the line says so.
        assert_eq!(
            may_change(&issue, true),
            "Enter sends this as work: it can edit files in repo-a-fix"
        );
        assert_eq!(enter_mode(true, true), "work");
        assert_eq!(enter_mode(false, true), "discuss", "what the user typed is a question");
        assert_eq!(enter_mode(true, false), "discuss", "no worktree, nothing to change");

        issue.routes.work.error = Some("OpenAI API cannot change files. Choose another model.".into());
        assert_eq!(nothing_runs(&issue.routes), None);
        assert_eq!(
            may_change(&issue, false),
            "Read only. OpenAI API cannot change files. Choose another model."
        );

        let error = Some("Codex is not signed in. Run `codex login` in Terminal.".to_string());
        issue.routes.discuss.error = error.clone();
        issue.routes.plan.error = error;
        assert_eq!(
            nothing_runs(&issue.routes).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        assert_eq!(
            may_change(&issue, false),
            "Ask: read only. Work: can edit files in repo-a-fix"
        );
    }

    fn queue(state: &str, at: Option<i64>, why: &str) -> Option<crate::api::board::Queue> {
        Some(crate::api::board::Queue {
            state: state.into(),
            at,
            why: why.into(),
        })
    }

    #[test]
    fn the_page_turns_at_the_click_and_comes_back_when_the_engine_refuses() {
        let mut issue = Issue {
            tasks: vec![task(false, false)],
            ..Default::default()
        };
        // Nothing was started: the page is the plan.
        assert!(is_plan_page(&issue, false));
        // The click in this window: the conversation, before the engine has answered.
        assert!(!is_plan_page(&issue, true));
        issue.run.state = "running".into();
        assert_eq!(approval(&issue), Approval::Waits);
        // The engine took it: the queue is there, and the page needs the click no longer.
        issue.queue = queue("on", Some(0), "");
        assert_eq!(approval(&issue), Approval::Stands);
        assert!(
            !is_plan_page(&issue, false),
            "an approved issue opens as a conversation"
        );
        // The engine refused it: nothing runs and nothing was approved.
        issue.queue = None;
        issue.run.state = "failed".into();
        assert_eq!(approval(&issue), Approval::Refused);
        // An issue that was started the old way has a folder and no queue.
        issue.worktree = Some("worktrees/repo-a-fix".into());
        assert_eq!(approval(&issue), Approval::Stands);
        assert!(!is_plan_page(&issue, false));
    }

    #[test]
    fn the_line_of_the_queue_says_where_it_stands() {
        let named = |title: &str, done: bool, skip: bool| PlanTask {
            title: title.into(),
            done,
            skip,
            ..Default::default()
        };
        let mut issue = Issue {
            tasks: vec![
                named("Read it", true, false),
                named("Left out", false, true),
                named("Change it", false, false),
                named("Test it", false, false),
            ],
            ..Default::default()
        };
        // No queue and no folder of its own: no line. The page is the plan, and its bar approves.
        assert_eq!(queue_line(&issue, false), None);
        issue.run.state = "running".into();
        assert_eq!(queue_line(&issue, false), None, "a run of the old way is no queue");
        // Approved a moment ago in this window: the first chosen task is the one that starts.
        let at_work = Some(QueueLine::AtWork {
            number: 3,
            all: 4,
            title: "Change it".into(),
        });
        assert_eq!(queue_line(&issue, true), at_work);
        // The engine answered: the same line, from what it says.
        issue.queue = queue("on", Some(2), "");
        assert_eq!(queue_line(&issue, false), at_work);
        issue.queue = queue("on", Some(9), "");
        assert_eq!(queue_line(&issue, false), None, "a place that names no task");

        // Stopped: the task "Continue" would send. While a run still ends, the line of that run.
        issue.queue = queue("stopped", Some(2), "");
        assert_eq!(queue_line(&issue, false), None);
        issue.run.state = "idle".into();
        assert_eq!(
            queue_line(&issue, false),
            Some(QueueLine::Stopped {
                number: 3,
                title: "Change it".into(),
                why: String::new(),
            })
        );
        // The engine stopped it itself and says why: the line has its sentence.
        let restarted = "Argus was restarted while this task ran. Continue to go on with it.";
        issue.queue = queue("stopped", Some(2), restarted);
        assert_eq!(
            queue_line(&issue, false),
            Some(QueueLine::Stopped {
                number: 3,
                title: "Change it".into(),
                why: restarted.into(),
            })
        );

        // Failed: the task the queue stands at, and why.
        issue.queue = queue("failed", Some(3), "The tests failed twice.");
        assert_eq!(
            queue_line(&issue, false),
            Some(QueueLine::Failed {
                number: 4,
                why: "The tests failed twice.".into(),
                // The first chosen task that is not done: the one the engine sends next.
                next: Some(3),
            })
        );
        // The queue gives no reason: the one of the run that failed.
        issue.queue = queue("failed", Some(3), " ");
        issue.run.error = Some("The model gave no answer in 300 seconds.".into());
        assert!(matches!(
            queue_line(&issue, false),
            Some(QueueLine::Failed { why, .. }) if why == "The model gave no answer in 300 seconds."
        ));
        issue.run.error = None;
        // Without a place, the next chosen task is the one that failed, and "Continue" sends it.
        issue.queue = queue("failed", None, "It broke.");
        assert!(matches!(
            queue_line(&issue, false),
            Some(QueueLine::Failed {
                number: 3,
                next: Some(3),
                ..
            })
        ));
        // No task is left for "Continue".
        issue.queue = queue("failed", Some(3), "It broke.");
        issue.tasks[2].done = true;
        issue.tasks[3].skip = true;
        assert!(matches!(
            queue_line(&issue, false),
            Some(QueueLine::Failed {
                number: 4,
                next: None,
                ..
            })
        ));
        issue.queue = queue("stopped", None, "");
        assert_eq!(queue_line(&issue, false), None, "stopped with nothing left");

        // Done: nothing.
        issue.queue = queue("done", None, "");
        assert_eq!(queue_line(&issue, false), None);
    }

    #[test]
    fn a_plan_without_approval_is_approved_from_the_line_once_the_work_was_started() {
        let named = |title: &str, done: bool, skip: bool| PlanTask {
            title: title.into(),
            done,
            skip,
            ..Default::default()
        };
        // A folder of its own, tasks and no queue: a new plan was written in the conversation,
        // the engine took a start back after the folder was made, or the issue is from before
        // there were queues.
        let mut issue = Issue {
            tasks: vec![
                named("Read it", true, false),
                named("Left out", false, true),
                named("Change it", false, false),
            ],
            worktree: Some("/work/shop-12".into()),
            ..Default::default()
        };
        assert!(!is_plan_page(&issue, false), "the page is the conversation");
        let waits = Some(QueueLine::NotApproved {
            number: 3,
            title: "Change it".into(),
        });
        assert_eq!(
            queue_line(&issue, false),
            waits,
            "the first task that is chosen and not done"
        );
        // The button is off for the reasons of the plan page, and works otherwise.
        assert_eq!(cannot_approve(&issue, None, false), None);
        assert_eq!(cannot_approve(&issue, None, true).as_deref(), Some(SAVE_FIRST));
        issue.routes.work.error = Some("Codex is not signed in. Run `codex login` in Terminal.".into());
        assert_eq!(queue_line(&issue, false), waits, "the line stays and says why");
        assert!(cannot_approve(&issue, None, false).is_some());
        issue.routes.work.error = None;

        // A run goes on: the line of that run. No line when it was the approval, a moment ago,
        // of another window; the task that starts when it was this one.
        issue.run.state = "running".into();
        assert_eq!(queue_line(&issue, false), None);
        assert!(matches!(
            queue_line(&issue, true),
            Some(QueueLine::AtWork { number: 3, .. })
        ));
        issue.run.state = "idle".into();

        // Nothing is left to approve: no line. "Continue work" of the message box stays.
        issue.tasks[2].done = true;
        assert_eq!(queue_line(&issue, false), None);
        issue.tasks[2].done = false;
        // An issue that is done or canceled waits for nothing.
        issue.status = "done".into();
        assert_eq!(queue_line(&issue, false), None);
        issue.status = "todo".into();
        // Without a folder of its own the page is the plan: its bar approves, not a line.
        issue.worktree = None;
        assert_eq!(queue_line(&issue, false), None);
        // An approved plan has the line of its queue, never this one.
        issue.worktree = Some("/work/shop-12".into());
        issue.queue = queue("stopped", Some(2), "");
        assert!(matches!(queue_line(&issue, false), Some(QueueLine::Stopped { .. })));
        issue.queue = queue("done", None, "");
        assert_eq!(queue_line(&issue, false), None);
        // The words of the line are its own, not the ones of a queue that was stopped.
        assert_eq!(NOT_APPROVED, "The plan is not approved");
    }

    #[test]
    fn the_button_of_the_queue_names_the_task_it_sends() {
        assert_eq!(continue_label(Some(4)), "Continue with task 4");
        assert_eq!(continue_label(None), "Continue", "nothing is left: the button is off");
        // The message box keeps its own word for one more turn of work with the user's words.
        let mut issue = Issue::default();
        assert_eq!(work_name(&issue), "Start");
        issue.worktree = Some("/src/repo-a-fix".into());
        assert_eq!(work_name(&issue), "Continue work");
        assert_ne!(continue_label(Some(1)), work_name(&issue));
    }

    #[test]
    fn the_message_box_comes_up_from_under_its_place() {
        // It begins under its place, unseen.
        assert_eq!(risen(0., true), (px(RISE), 0.));
        // On the way it is nearer and shows more.
        let (down, shows) = risen(0.25, true);
        assert!(down > px(0.) && down < px(RISE));
        assert!((shows - 0.5).abs() < 1e-6);
        // It is full before it has arrived, and stands at its place at the end.
        assert_eq!(risen(0.5, true).1, 1.);
        assert_eq!(risen(1., true), (px(0.), 1.));
        assert_eq!(risen(7., true), (px(0.), 1.), "a share past the end is the end");
        // Reduce motion: it does not move, it only shows.
        assert_eq!(risen(0., false), (px(0.), 0.));
        assert_eq!(risen(0.25, false).0, px(0.));
    }
}
