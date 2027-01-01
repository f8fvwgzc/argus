//! The page of one issue. It has three phases:
//!
//! - **Before the plan is approved** (no folder of its own, no queue): one reading column with
//!   the title, the text, the card "Plan" and the card "What Codex gets" (contexts, service,
//!   branch, folder). No conversation and no message box: the page is the plan. The card "Plan"
//!   lists the tasks with a box each that says whether the task goes with the run, and one box
//!   for all; a click on a task opens it in the sheet at the right (`task_sheet.rs`), where it is
//!   changed by hand or rewritten by a model after the user's ideas. While a model writes the
//!   plan, a slim line in the card says so and stops it; a run that failed says why. The bar at
//!   the foot (`conversation.rs`) makes the plan and approves it.
//! - **The approval**: a click on "Approve and start" turns the page into the conversation at
//!   once, before the engine has answered. The card "Plan" and the card "What Codex gets" go up
//!   into a chip in the header as one box that gets smaller and fades (`ui/motion.rs`), once;
//!   when it has arrived the message box comes up from the bottom edge. This plays only for a
//!   start that was made with a click in this window: an issue that is opened in its work, and
//!   every later poll, shows the page as it is. With "Reduce motion" nothing moves. A start the
//!   engine refuses gives the plan back. What moves is kept in [`Moves`] and does not outlive
//!   its moment: it is forgotten when the page is left.
//! - **Approved or worked on** (it has a queue, or a folder of its own): the page is the
//!   conversation with the message box, as a chat. The plan and what the issue is live behind
//!   the chip "Plan · 2 of 5" in the header: a click opens the floating panel at the right, which
//!   grows out of the chip and goes back into it (`panel.rs`).
//!
//! The header is the same in all: back to the board, the number and the project, the four
//! stages (`stages.rs`), and the chip once there is one.
//!
//! Title, text and plan are edited in place and saved when the field loses focus. "Make plan"
//! reads only; "Approve and start" and "Continue work" let the model edit files in the issue's
//! own worktree. Nothing is committed, pushed or posted from this page.

use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextViewState;
use gpui_component::{Sizable as _, h_flex, v_flex};
use serde_json::{Value, json};

use super::conversation::{
    Approval, Foot, approval, doing, enter_before_approval, enter_mode, is_plan_page, run_failed,
};
use super::stages::{self, Mark};
use super::task_sheet::{self, Tab, TaskSheet};
use super::{BoardData, context, ground, panel, place, plan, talk::TalkView};
use crate::api::board::{After, Issue, WorkPlace};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::{column, words};
use crate::ui::composer::{Drafts, Unsent};
use crate::ui::motion::{self, Leaving, Pin, Route, Seen};
use crate::ui::projects::data::ProjectData;
use crate::ui::projects::style;
use crate::ui::providers::ProviderData;
use crate::ui::team::{IssueOverlap, TeamData};
use crate::ui::widgets::{DotState, Tone};
use crate::ui::{composer, icons, overlay, parts, reader, widgets};

/// What the line of the bar at the foot of a plan invites to write.
const WORDS_FOR_PLAN: &str = "Words for the model";
/// What the message box of a conversation invites to write.
const WORDS_FOR_TALK: &str = "Ask about this issue";

/// A field that is being edited and what it was when the edit began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Title,
    Body,
    Plan,
}

/// Why the work on an issue cannot start now; `None` when "Start" works. `place`: where it will
/// be done, as far as it is known.
pub(super) fn cannot_start(issue: &Issue, place: Option<&WorkPlace>) -> Option<String> {
    if issue.is_running() {
        return Some("It is answering. Wait for the answer, or stop it.".into());
    }
    if let Some(needs) = place.and_then(ground::needs) {
        return Some(needs.title.into());
    }
    issue.routes.work.error.as_ref().map(|error| error.replace('`', ""))
}

/// The part of the cards of a plan that is in view, and how much of their top is hidden over it:
/// where the box begins that carries them up into the head. `cards`: where they are laid out,
/// `view`: the part of the page they scroll in. `None` when nothing of them is in view.
pub(super) fn in_view(cards: Bounds<Pixels>, view: Bounds<Pixels>) -> Option<(Bounds<Pixels>, Pixels)> {
    let part = cards.intersect(&view);
    let some = part.size.width > px(0.) && part.size.height > px(0.);
    some.then(|| (part, part.top() - cards.top()))
}

/// The plan on its way up into the head after the click that approved it.
struct Flight {
    /// The issue as it stood at the click: the cards are drawn from it, so that they look on
    /// their way as they looked on the page.
    issue: Issue,
    /// The part of the cards that was in view.
    from: Bounds<Pixels>,
    /// How much of their top was hidden over it.
    hidden: Pixels,
}

/// What follows the way up of the plan (the message box comes up, the panel grows out of the
/// chip) plays only when that way ended at most this long ago: the page was drawn until its
/// end. A page that was not drawn meanwhile shows itself as it is.
const LANDS_WITHIN: Duration = theme::MOTION_MOVE;

/// What moves on the page for a moment after a click: the plan on its way up into the head, the
/// message box that comes up after it, the panel on its way out of the chip or back into it.
///
/// **Nothing of it outlives its moment.** Each part is set at a click and ends by its own
/// length. All of it is forgotten when another issue is opened, when a start is refused and
/// when the page is left ([`Moves::forget`]); and what follows the way up plays only when the
/// page was drawn until that way ended ([`Moves::land`]). So a later visit of the page never
/// plays the way in of an approval again.
#[derive(Default)]
pub(super) struct Moves {
    /// The plan goes up into the head.
    flight: Option<Flight>,
    going_up: Option<Leaving>,
    /// The message box comes up from the bottom edge.
    rising: Option<Leaving>,
    /// The panel grows out of the chip: since the click that opened it.
    panel_coming: Option<Leaving>,
    /// The panel goes back into the chip: it is drawn until its way has ended.
    panel_leaving: Option<Leaving>,
}

impl Moves {
    /// Nothing moves any more.
    fn forget(&mut self) {
        *self = Self::default();
    }

    /// The plan was approved with a click at `now`: it goes up into the head (`flight`: the
    /// part of it that was in view), or, with nothing of it in view, the message box comes up
    /// at once.
    fn take_off(&mut self, flight: Option<Flight>, now: Instant, reduce: bool) {
        self.forget();
        match flight {
            Some(_) => self.going_up = Some(Leaving::at(theme::MOTION_MOVE, now, reduce)),
            None => self.rising = Some(Leaving::at(theme::MOTION_IN, now, reduce)),
        }
        self.flight = flight;
    }

    /// The plan is on its way up at `now`.
    fn flies(&self, now: Instant) -> bool {
        self.going_up.is_some_and(|up| !up.is_over(now))
    }

    /// The way up `up` has ended: the plan is in the head. The message box comes up and the
    /// panel, where it is open, grows out of the chip; but only when that end is this moment.
    /// When it is longer ago than [`LANDS_WITHIN`] (the page was left or hidden meanwhile),
    /// nothing plays: the page is as it is.
    fn land(&mut self, up: Leaving, now: Instant, reduce: bool) {
        self.forget();
        if up.over_for(now) <= LANDS_WITHIN {
            self.rising = Some(Leaving::at(theme::MOTION_IN, now, reduce));
            self.panel_coming = Some(Leaving::at(theme::MOTION_IN, now, reduce));
        }
    }

    /// A click on the chip at `now` opens the panel or hides it (`was_open`): it grows out of
    /// the chip, or goes back into it. Not while the plan is on its way up: the panel is not
    /// drawn then, so it has nothing to go back from, and it comes by itself when the plan has
    /// landed and it is open then.
    pub(super) fn turn_panel(&mut self, was_open: bool, now: Instant, reduce: bool) {
        (self.panel_coming, self.panel_leaving) = match (self.flies(now), was_open) {
            (true, _) => (None, None),
            (false, true) => (None, Some(Leaving::at(theme::MOTION_OUT, now, reduce))),
            (false, false) => (Some(Leaving::at(theme::MOTION_IN, now, reduce)), None),
        };
    }
}

/// What news of the place means for the page of an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// Another issue is open than the one the fields belong to.
    Another,
    /// The same issue: only what is not being edited follows.
    Same,
    /// No issue is open (the board, or another page of the app): the page is left.
    Left,
}

fn turn(open: Option<&SharedString>, shown: Option<&SharedString>) -> Turn {
    match open {
        None => Turn::Left,
        Some(_) if open != shown => Turn::Another,
        Some(_) => Turn::Same,
    }
}

/// The page of the open issue.
pub struct IssueView {
    pub(super) state: Entity<AppState>,
    pub(super) data: Entity<BoardData>,
    pub(super) providers: Entity<ProviderData>,
    /// The chosen project's repository data: its list of worktrees names their branches.
    project: Entity<ProjectData>,
    /// The issue the fields belong to.
    pub(super) shown: Option<SharedString>,
    pub(super) title: Entity<InputState>,
    pub(super) body: Entity<TextareaState>,
    plan: Entity<TextareaState>,
    pub(super) plan_text: Entity<TextViewState>,
    plan_shown: SharedString,
    editing_plan: bool,
    /// The plan's text is unfolded under its tasks.
    pub(super) plan_open: bool,
    /// The panel shows the field of the title in place of its words.
    pub(super) editing_title: bool,
    /// The panel shows the text of the issue.
    pub(super) text_open: bool,
    /// The user hid the panel, or opened it; `None`: as the width of the window says.
    pub(super) panel_choice: Option<bool>,
    /// The issue whose work was started with a click in this window, until the engine says so
    /// itself or refuses: its page is the conversation already.
    started: Option<SharedString>,
    /// What moves for a moment: the plan on its way up, the message box, the panel.
    pub(super) moves: Moves,
    /// Where things were drawn last: the page (what moves is laid out in it), the chip in the
    /// header, the cards of the plan with the part of the page they scroll in, and the region
    /// under the header the panel floats in.
    pub(super) stage: Seen,
    pub(super) chip: Seen,
    cards: Seen,
    plan_view: Seen,
    pub(super) area: Seen,
    pub(super) message: Entity<TextareaState>,
    /// What was written to other issues.
    drafts: Drafts,
    pub(super) talk: Entity<TalkView>,
    /// The sheet one task of the plan is read, changed and refined in.
    pub(super) sheet: Entity<TaskSheet>,
    /// The files of the issue that a teammate changes too.
    overlap: Entity<IssueOverlap>,
    /// The line of the bar invites to words for the plan, not to a question.
    for_plan: Option<bool>,
    /// The findings of a review on their way into the message box.
    pub(super) filling: Option<Task<()>>,
    /// A link of the panel filled the message box with a request to change files: Enter sends
    /// it as work, not as a question that only reads.
    pub(super) for_work: bool,
    _subscriptions: Vec<Subscription>,
}

impl IssueView {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<BoardData>,
        providers: Entity<ProviderData>,
        project: Entity<ProjectData>,
        team: Entity<TeamData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let overlap = cx.new(|cx| IssueOverlap::new(state.clone(), team, cx));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 16)
                .placeholder("What should change, and how to check it")
        });
        let plan = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 24).placeholder("The plan"));
        let message = composer::input("Ask about this issue", window, cx);
        let talk = cx.new(|cx| TalkView::new(state.clone(), data.clone(), cx));
        let plan_text = cx.new(|cx| TextViewState::markdown("", cx));
        let sheet = cx.new(|cx| TaskSheet::new(state.clone(), data.clone(), window, cx));
        let saved = |field: Field| {
            move |this: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { secondary: true, .. }) {
                    this.save(field, cx);
                }
            }
        };
        let (save_title, save_body, save_plan) = (saved(Field::Title), saved(Field::Body), saved(Field::Plan));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&data, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe(&providers, |_, _, cx| cx.notify()),
            // Another task is open in the sheet: its row has another ground.
            cx.observe(&sheet, |_, _, cx| cx.notify()),
            // The list of worktrees arrives: the row "Branch" may name one.
            cx.observe(&project, |_, _, cx| cx.notify()),
            // A teammate changes a file of this issue, or no longer does.
            cx.observe(&overlap, |_, _, cx| cx.notify()),
            cx.subscribe_in(&data, window, |this, _, unsent: &Unsent, window, cx| {
                if this.shown == unsent.to {
                    unsent.give_back(&this.message, window, cx);
                } else if let Some(issue) = unsent.to.clone() {
                    this.drafts.keep(issue, &unsent.text);
                }
            }),
            cx.subscribe(&title, move |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save(Field::Title, cx);
                }
                save_title(this, event, cx);
            }),
            cx.subscribe(&body, move |this, _, event: &InputEvent, cx| save_body(this, event, cx)),
            cx.subscribe(&plan, move |this, _, event: &InputEvent, cx| save_plan(this, event, cx)),
            cx.subscribe_in(
                &message,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        let Some(issue) = this.issue(cx) else { return };
                        let mode = match this.is_plan(issue) {
                            true => enter_before_approval(issue),
                            false => Some(enter_mode(this.for_work, issue.has_worktree())),
                        };
                        if let Some(mode) = mode {
                            this.send(mode, window, cx)
                        }
                    }
                    InputEvent::Change => {
                        // An emptied box is no request of a link any more.
                        this.for_work = this.for_work && !composer::text(&this.message, cx).is_empty();
                        cx.notify()
                    }
                    _ => {}
                },
            ),
        ];
        let mut view = Self {
            state,
            data,
            providers,
            project,
            shown: None,
            title,
            body,
            plan,
            plan_text,
            plan_shown: "".into(),
            editing_plan: false,
            plan_open: false,
            editing_title: false,
            text_open: false,
            panel_choice: None,
            started: None,
            moves: Moves::default(),
            stage: Seen::new(),
            chip: Seen::new(),
            cards: Seen::new(),
            plan_view: Seen::new(),
            area: Seen::new(),
            message,
            drafts: Drafts::default(),
            talk,
            sheet,
            overlap,
            for_plan: None,
            filling: None,
            for_work: false,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    pub(super) fn issue<'a>(&self, cx: &'a App) -> Option<&'a Issue> {
        self.data.read(cx).issue(self.shown.as_ref()?)
    }

    /// The branch the issue's worktree is on, as the list of worktrees of its project has it.
    /// `None`: the list is of another project or not here yet, the worktree is not in it, or it
    /// is on no branch.
    pub(super) fn worktree_branch(&self, issue: &Issue, cx: &App) -> Option<String> {
        let project = self.project.read(cx);
        if project.project_id.as_deref() != Some(issue.project_id.as_str()) {
            return None;
        }
        let folder = issue.worktree.as_deref().filter(|path| !path.is_empty())?;
        project.worktree(folder)?.branch.clone().filter(|name| !name.is_empty())
    }

    /// Follows the open issue: another one fills the fields; news of the same one only the parts
    /// that are not being edited.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = &self.state.read(cx).place;
        let open = place.issue.clone().filter(|_| place.is_board());
        let turn = turn(open.as_ref(), self.shown.as_ref());
        if turn == Turn::Another {
            self.leave(cx);
            let before = std::mem::replace(&mut self.shown, open.clone());
            self.editing_plan = false;
            self.plan_open = false;
            self.editing_title = false;
            self.text_open = false;
            self.panel_choice = None;
            self.started = None;
            self.moves.forget();
            // Another page: where the things of the one before stood says nothing of it.
            for seen in [&self.chip, &self.cards, &self.plan_view, &self.area] {
                seen.forget();
            }
            self.filling = None;
            self.for_work = false;
            self.drafts.switch(&self.message, (before, open.as_ref()), window, cx);
            self.fill(true, window, cx);
        } else if turn == Turn::Same {
            self.fill(false, window, cx);
        } else {
            // The page is left: what moved on it is over. The same issue opened again later
            // shows its page as it is.
            self.moves.forget();
        }
        // What became of a start that was made here: the engine knows it now, or it refused and
        // the page is the plan again.
        let begun = self.issue(cx).filter(|issue| self.started_here(issue)).map(approval);
        match begun {
            Some(Approval::Stands) => self.started = None,
            Some(Approval::Refused) => {
                self.started = None;
                self.moves.forget();
            }
            Some(Approval::Waits) | None => {}
        }
        self.talk.update(cx, |talk, cx| talk.show(open, cx));
        // Before the work and while it runs: what is done or canceled overlaps with nobody.
        let watched = self
            .issue(cx)
            .filter(|issue| issue.is_open())
            .map(|issue| (SharedString::from(issue.id.clone()), issue.project_id.clone()));
        self.overlap.update(cx, |overlap, cx| overlap.watch(watched, cx));
        // The one box for words says what they are for.
        let for_plan = self.issue(cx).map(|issue| self.is_plan(issue));
        if for_plan.is_some() && for_plan != self.for_plan {
            self.for_plan = for_plan;
            let words = if for_plan == Some(true) {
                WORDS_FOR_PLAN
            } else {
                WORDS_FOR_TALK
            };
            self.message
                .update(cx, |input, cx| input.set_placeholder(words, window, cx));
        }
        cx.notify();
    }

    /// The work of this issue was started with a click in this window, and the engine has not
    /// said so itself yet.
    pub(super) fn started_here(&self, issue: &Issue) -> bool {
        self.started.as_deref() == Some(issue.id.as_str())
    }

    /// The page of this issue is its plan: no conversation and no message box.
    pub(super) fn is_plan(&self, issue: &Issue) -> bool {
        is_plan_page(issue, self.started_here(issue))
    }

    /// The work was started from the plan with a click: the page is the conversation from now
    /// on, and the cards of the plan go up into the head, once. `issue`: as it stands at the
    /// click, before the run is shown on it.
    pub(super) fn take_off(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        self.started = Some(issue.id.clone().into());
        self.panel_choice = None;
        let seen = self.cards.get().zip(self.plan_view.get());
        let flight = seen
            .and_then(|(cards, view)| in_view(cards, view))
            .map(|(from, hidden)| Flight {
                issue: issue.clone(),
                from,
                hidden,
            });
        self.moves
            .take_off(flight, cx.background_executor().now(), cx.reduce_motion());
        cx.notify();
    }

    /// Opens a task of the plan of the issue that is shown in the sheet at the right, or the
    /// whole plan ([`Tab::Plan`]).
    pub(super) fn open_task(&self, at: usize, tab: Tab, window: &mut Window, cx: &mut App) {
        if let Some(id) = &self.shown {
            task_sheet::open(&self.sheet, id, at, tab, window, cx);
        }
    }

    /// Puts the issue's texts into the fields; those with the focus only when `all`.
    fn fill(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let put = |text: &str, focused: bool, now: SharedString| (all || !focused) && now.as_ref() != text;
        let title = self.title.read(cx);
        if put(&issue.title, title.focus_handle(cx).is_focused(window), title.value()) {
            self.title
                .update(cx, |input, cx| input.set_value(issue.title.clone(), window, cx));
        }
        let body = self.body.read(cx);
        if put(&issue.body, body.focus_handle(cx).is_focused(window), body.value()) {
            self.body
                .update(cx, |input, cx| input.set_value(issue.body.clone(), window, cx));
        }
        if self.plan_shown.as_ref() != issue.plan {
            self.plan_shown = issue.plan.clone().into();
            self.plan_text.update(cx, |text, cx| text.set_text(&issue.plan, cx));
        }
        if (all || !self.editing_plan) && self.plan.read(cx).value().as_ref() != issue.plan {
            self.plan
                .update(cx, |input, cx| input.set_value(issue.plan.clone(), window, cx));
        }
    }

    /// Saves what was typed before another issue takes the fields.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        for field in [Field::Title, Field::Body, Field::Plan] {
            self.save(field, cx);
        }
    }

    fn save(&mut self, field: Field, cx: &mut Context<Self>) {
        if field == Field::Title && self.editing_title {
            self.editing_title = false;
            cx.notify();
        }
        let Some(issue) = self.issue(cx).cloned() else { return };
        let (name, old, new) = match field {
            Field::Title => ("title", issue.title, self.title.read(cx).value().trim().to_string()),
            Field::Body => ("body", issue.body, self.body.read(cx).value().to_string()),
            Field::Plan if !self.editing_plan => return,
            Field::Plan => {
                self.editing_plan = false;
                cx.notify();
                ("plan", issue.plan, self.plan.read(cx).value().to_string())
            }
        };
        if new == old || (field == Field::Title && new.is_empty()) {
            return;
        }
        let shown = new.clone();
        self.edit(
            &issue.id,
            json!({ name: new }),
            move |issue| match field {
                Field::Title => issue.title = shown,
                Field::Body => issue.body = shown,
                Field::Plan => issue.plan = shown,
            },
            cx,
        );
    }

    fn edit(&self, id: &str, patch: Value, shown: impl FnOnce(&mut Issue), cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.edit_issue(id, patch, shown, cx));
    }

    /// Asks before the issue is deleted: the one small question of the app, whose red button
    /// says what goes and is not pressed by Return.
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown.clone() else { return };
        let view = cx.entity().downgrade();
        overlay::Question::new("Delete this issue?")
            .text("Its worktree and its branch stay.")
            .deletes("Delete issue")
            .ask(window, cx, move |_, cx| {
                view.update(cx, |this, cx| {
                    this.shown = None;
                    this.data.update(cx, |data, cx| data.delete_issue(&id, cx));
                    this.state.update(cx, |s, cx| s.go(|place| place.issue = None, cx));
                })
                .ok();
            });
    }

    // ---------------------------------------------------------------- what both phases show

    /// The menu of the column the issue stands in: the columns of its project's board, or the
    /// six kinds when the board has none of its own. As a drop on the board, a choice sends the
    /// column only once the engine has told the columns of that board; until then the six kinds
    /// are shown, and the kind alone is sent.
    pub(super) fn status_button(&self, issue: &Issue, p: &Palette, cx: &App) -> AnyElement {
        let board = self.data.read(cx);
        let (columns, now) = (board.columns(Some(&issue.project_id)), board.column_of(issue));
        let own = board.columns_known(&issue.project_id);
        let (data, id, p) = (self.data.clone(), issue.id.clone(), *p);
        // The chip of the status as a card of the board has it, with a mark that it opens a
        // menu. The button around it only takes the click: it has no ground and no border.
        let chip = parts::status_chip(p.status_tone_named(&now.color), now.name.clone(), &p)
            .child(icons::dense::chevron_down().size(px(10.)).text_color(p.dim).flex_none());
        Button::new("issue-status")
            .child(chip)
            .ghost()
            .small()
            .h(theme::CHIP)
            .px_0()
            .rounded(theme::RADIUS_BADGE)
            .dropdown_menu(move |menu, _, _| {
                columns.iter().fold(menu, |menu, column| {
                    let (data, id, to) = (data.clone(), id.clone(), column.clone());
                    let (name, color) = (column.name.clone(), p.status_named(&column.color));
                    let row = PopupMenuItem::element(move |_, _| {
                        h_flex().gap(theme::SM).child(parts::dot(color)).child(name.clone())
                    });
                    menu.item(row.checked(column.id == now.id).on_click(move |_, _, cx| {
                        data.update(cx, |data, cx| match own {
                            true => data.move_to_column(&id, &to.id, None, cx),
                            false => data.move_to_kind(&id, &to.kind, None, cx),
                        })
                    }))
                })
            })
            .into_any_element()
    }

    /// The menu of the service the issue is about: the services of its project, and "None". No
    /// menu for a project without services, unless the issue names one from before.
    pub(super) fn service_button(&self, issue: &Issue, cx: &App) -> Option<AnyElement> {
        let project = self.state.read(cx).project(&issue.project_id);
        let services = project.map(|project| project.services.clone()).unwrap_or_default();
        if services.is_empty() && issue.service.is_empty() {
            return None;
        }
        let name = match (issue.service.as_str(), project) {
            ("", _) => "None".to_string(),
            (path, Some(project)) => project.service_name(path).to_string(),
            (path, None) => path.to_string(),
        };
        let (data, id, now) = (self.data.clone(), issue.id.clone(), issue.service.clone());
        let button = Button::new("issue-service")
            .label(name)
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                let set = |path: Option<String>| {
                    let (data, id) = (data.clone(), id.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        data.update(cx, |data, cx| data.set_service(&id, path.as_deref(), cx));
                    }
                };
                let menu = menu.item(PopupMenuItem::new("None").checked(now.is_empty()).on_click(set(None)));
                let menu = if services.is_empty() { menu } else { menu.separator() };
                services.iter().fold(menu, |menu, service| {
                    let lines = [SharedString::from(service.path.clone())];
                    let row = match service.name == service.path {
                        true => PopupMenuItem::new(service.name.clone()),
                        false => PopupMenuItem::element({
                            let (name, lines) = (service.name.clone(), lines.clone());
                            move |_, cx| {
                                let p = theme::palette(cx);
                                v_flex()
                                    .child(name.clone())
                                    .child(div().text_size(theme::LABEL).text_color(p.dim).child(lines[0].clone()))
                            }
                        }),
                    };
                    menu.item(
                        row.checked(service.path == now)
                            .on_click(set(Some(service.path.clone()))),
                    )
                })
            });
        Some(button.into_any_element())
    }

    /// The contexts that go to the model with this issue: each opens on a click and is taken
    /// away with its cross; the plus links another one or writes a new one.
    pub(super) fn contexts(&self, issue: &Issue, p: &Palette, cx: &App) -> AnyElement {
        let data = self.data.read(cx);
        let linked = issue.contexts.iter().filter_map(|id| data.context(id)).cloned();
        let (hover, entity, dim, ink) = (p.fill_hover, self.data.clone(), p.dim, p.ink);
        let chips = linked.map(|c| {
            let (opens, removes) = (entity.clone(), entity.clone());
            let (issue_id, context) = (issue.id.clone(), c.id.clone());
            let left: Vec<String> = issue.contexts.iter().filter(|id| **id != c.id).cloned().collect();
            let remove = div()
                .id(SharedString::from(format!("issue-context-remove-{}", c.id)))
                .flex_none()
                .p(px(2.))
                .rounded(theme::RADIUS_BADGE)
                .text_color(dim)
                .hover(move |s| s.text_color(ink))
                .tooltip(widgets::wide_tip("Take this context away from the issue"))
                .child(icons::dense::close().size(px(10.)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let (shown, patch) = (left.clone(), json!({ "contexts": left }));
                    removes.update(cx, |data, cx| {
                        data.edit_issue(&issue_id, patch, |issue| issue.contexts = shown, cx)
                    });
                });
            h_flex()
                .id(SharedString::from(format!("issue-context-{context}")))
                .max_w_full()
                .h(px(22.))
                .pl(theme::ICON_GAP)
                .pr(px(3.))
                .gap(theme::XS)
                .rounded(theme::RADIUS_BADGE)
                .bg(p.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(theme::LABEL)
                .child(icons::dense::note().size(px(12.)).text_color(p.dim))
                .child(div().min_w_0().truncate().child(c.title.clone()))
                .child(remove)
                .on_click(move |_, window, cx| context::open(&opens, &c.project_id, Some(&c), window, cx))
        });
        let all: Vec<(String, String, bool)> = data
            .contexts()
            .iter()
            .filter(|c| c.project_id == issue.project_id)
            .map(|c| (c.id.clone(), c.title.clone(), issue.contexts.contains(&c.id)))
            .collect();
        let (data, id, project, links) = (
            self.data.clone(),
            issue.id.clone(),
            issue.project_id.clone(),
            issue.contexts.clone(),
        );
        let link = Button::new("issue-link-context")
            .icon(icons::plus().size(px(13.)))
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip("Add a context")
            .dropdown_menu(move |menu, _, _| {
                let menu = all.iter().fold(menu, |menu, (context, title, on)| {
                    let mut next = links.clone();
                    if *on {
                        next.retain(|c| c != context);
                    } else {
                        next.push(context.clone());
                    }
                    let (data, id) = (data.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(title.clone())
                            .checked(*on)
                            .on_click(move |_, _, cx| {
                                let (shown, patch) = (next.clone(), json!({ "contexts": next }));
                                data.update(cx, |data, cx| data.edit_issue(&id, patch, |i| i.contexts = shown, cx));
                            }),
                    )
                });
                let (data, project) = (data.clone(), project.clone());
                menu.when(!all.is_empty(), |menu| menu.separator())
                    .item(PopupMenuItem::new("New context…").on_click(move |_, window, cx| {
                        context::open(&data, &project, None, window, cx);
                    }))
            });
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(theme::XS)
            .children(chips)
            .child(link)
            .into_any_element()
    }

    /// The plan as it is read, or the field it is written in.
    pub(super) fn plan_words(&self) -> AnyElement {
        if self.editing_plan {
            Textarea::new(&self.plan).into_any_element()
        } else {
            words(&self.plan_text).into_any_element()
        }
    }

    /// "Edit" and then "Save" of the plan's text.
    fn edit_plan_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("issue-plan-edit")
            .label(if self.editing_plan { "Save" } else { "Edit" })
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.editing_plan {
                    this.save(Field::Plan, cx);
                } else {
                    this.editing_plan = true;
                    this.plan.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    // ---------------------------------------------------------------- header

    /// The strip over the page: back to the board, the number and the project, the stages, and
    /// the chip of the plan once the work was started (`chip`, see `panel.rs`).
    fn header(
        &self,
        issue: &Issue,
        marks: [Mark; 4],
        chip: Option<AnyElement>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = parts::head_button("issue-back")
            .label("Board")
            .icon(parts::head_icon(icons::chevron_left()))
            .ghost()
            .on_click({
                let state = self.state.clone();
                move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.issue = None, cx))
            });
        let mut lead = vec![
            back.into_any_element(),
            div()
                .flex_none()
                .font_features(theme::tabular())
                .child(format!("#{}", issue.number))
                .into_any_element(),
        ];
        if let Some(project) = self.state.read(cx).project(&issue.project_id) {
            let (id, name) = (project.id.clone().into(), project.name.clone().into());
            lead.push(reader::project_badge(id, name, &self.state, p));
        }
        parts::moves_window(h_flex())
            .id("issue-header")
            .flex_none()
            .w_full()
            .h(theme::TITLEBAR)
            .px(theme::LG)
            .gap(theme::MD)
            .bg(theme::gradient(180., p.page_grad))
            .border_b_1()
            .border_color(p.hairline)
            .child(parts::details_corner(theme::LG))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(theme::SM)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .children(lead),
            )
            .child(stages::row(marks, p))
            .children(chip)
            .child(
                parts::icon_button("issue-delete", icons::trash(), "Delete the issue")
                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------------- planned

    /// A card of the planning column: what leads its head, its name, what stands at its right;
    /// its rows follow.
    fn card(lead: Option<AnyElement>, name: &'static str, right: Vec<AnyElement>, p: &Palette) -> gpui::Div {
        widgets::pane(p).w_full().child(
            h_flex()
                .w_full()
                .h(px(40.))
                .pl(theme::LG)
                .pr(theme::SM)
                .gap(theme::SM)
                .children(lead)
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(name),
                )
                .children(right),
        )
    }

    /// The slim line of the card "Plan" while a model writes the plan (or the work starts):
    /// who does what, its last step, for how long, and "Stop".
    fn plan_run(&self, issue: &Issue, p: &Palette) -> AnyElement {
        let (what, last) = doing(issue);
        let seconds = widgets::unix_now() - issue.run.started_at;
        let time = (issue.run.started_at > 0 && seconds > 0).then(|| style::duration(seconds * 1000));
        let (data, id) = (self.data.clone(), issue.id.clone());
        let stop = composer::stop_button("issue-stop", move |cx| data.update(cx, |data, cx| data.stop(&id, cx)));
        h_flex()
            .w_full()
            .h(px(40.))
            .pl(theme::LG)
            .pr(theme::SM)
            .gap(theme::SM)
            .border_t_1()
            .border_color(p.hairline)
            .text_size(theme::CAPTION)
            // The dot stands where the boxes of the tasks stand.
            .child(
                h_flex()
                    .flex_none()
                    .w(plan::BOX)
                    .justify_center()
                    .child(widgets::state_dot("issue-plan-run", DotState::Working, p)),
            )
            .child(div().flex_none().text_color(p.ink).child(what))
            .child(
                div()
                    .id("issue-plan-run-last")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.dim)
                    .when(!last.is_empty(), |step| step.tooltip(widgets::wide_tip(last.clone())))
                    .child(last),
            )
            .children(time.map(|time| {
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(time)
            }))
            .child(stop)
            .into_any_element()
    }

    /// The card "Plan". Before the approval: the tasks with their files, a box each that says
    /// whether the task goes with the run, and one box for all; a click on a task opens it in
    /// the sheet. Later the same list with a tick for what is done. The text alone for a plan
    /// without tasks; one line for none. While a model writes the plan a slim line says so; a
    /// run that failed says why.
    fn plan_card(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let before = issue.awaits_approval();
        let has_tasks = !issue.tasks.is_empty();
        let count = match before {
            true => plan::chosen_line(&issue.tasks),
            false => plan::count(issue.tasks_done()),
        };
        let count = count.map(|count| {
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(count)
                .into_any_element()
        });
        let whole = (has_tasks && !issue.plan.is_empty() && !self.editing_plan).then(|| {
            Button::new("issue-plan-whole")
                .label("Whole plan")
                .ghost()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .tooltip("Read the whole answer of the model that wrote the plan")
                .on_click(cx.listener(|this, _, window, cx| this.open_task(0, Tab::Plan, window, cx)))
                .into_any_element()
        });
        let right = count
            .into_iter()
            .chain(whole)
            .chain((!issue.plan.is_empty() || self.editing_plan).then(|| self.edit_plan_button(cx)))
            .collect();
        let lead = (before && has_tasks && !self.editing_plan).then(|| plan::select_all(issue, &self.data));
        let running = (before && issue.is_running()).then(|| self.plan_run(issue, p));
        let failed = run_failed(issue).filter(|_| before).map(|why| {
            div()
                .w_full()
                .px(theme::LG)
                .pb(theme::MD)
                .child(widgets::text_banner(Tone::Bad, why, p))
        });
        let card = Self::card(lead, "Plan", right, p).children(running).children(failed);
        let inset = |el: AnyElement| div().w_full().px(theme::LG).pb(theme::MD).child(el);
        if self.editing_plan {
            return card.child(inset(self.plan_words())).into_any_element();
        }
        if has_tasks {
            let (view, data) = (cx.entity().downgrade(), self.data.read(cx));
            let list = plan::List {
                issue,
                data: &self.data,
                dense: false,
                open: Some(std::rc::Rc::new(move |at, window, cx| {
                    view.update(cx, |this, cx| this.open_task(at, Tab::Task, window, cx))
                        .ok();
                })),
                shown: self.sheet.read(cx).shown_task(&issue.id),
                refine: data.refine_of(&issue.id),
                out_of_date: data.refine_out_of_date(&issue.id),
            };
            // The rows reach as far to the sides as their ground on hover; their boxes stand
            // under the one of the head.
            return card
                .child(
                    div()
                        .w_full()
                        .px(theme::LG - plan::ROW_SIDE)
                        .pb(theme::SM)
                        .child(list.build(p, cx)),
                )
                .into_any_element();
        }
        if !issue.plan.is_empty() {
            return card.child(inset(self.plan_words())).into_any_element();
        }
        let none = match (before, issue.is_running()) {
            (true, true) => return card.into_any_element(),
            (true, false) => "No plan yet. Let a model write one, with your words for it if you like.",
            (false, _) => "No plan was written.",
        };
        card.child(inset(
            div()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(none)
                .into_any_element(),
        ))
        .into_any_element()
    }

    /// A row of a card or of the panel: what it is, and its value.
    pub(super) fn fact(label: &'static str, value: AnyElement, label_width: f32, p: &Palette) -> gpui::Div {
        h_flex()
            .w_full()
            .min_h(px(34.))
            .gap(theme::SM)
            .text_size(theme::CAPTION)
            .child(div().w(px(label_width)).flex_none().text_color(p.dim).child(label))
            .child(div().flex_1().min_w_0().child(value))
    }

    /// The card "What Codex gets": the contexts, the service, and where the work will be.
    fn gets_card(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let left = |button: AnyElement| h_flex().child(button).into_any_element();
        let of_worktree = self.worktree_branch(issue, cx);
        let facts = place::facts(issue, of_worktree, &cx.entity(), &self.data, p, cx);
        let mut rows = vec![("Contexts", self.contexts(issue, p, cx))];
        if let Some(service) = self.service_button(issue, cx) {
            rows.push(("Service", left(service)));
        }
        rows.extend(facts.repository.map(|value| ("Repository", value)));
        rows.push(("Branch", facts.branch));
        rows.push(("Folder", facts.worktree));
        let rows = rows.into_iter().map(|(label, value)| {
            Self::fact(label, value, 76., p)
                .px(theme::LG)
                .py(px(3.))
                .border_t_1()
                .border_color(p.hairline)
        });
        Self::card(None, "What Codex gets", Vec::new(), p)
            .children(rows)
            .into_any_element()
    }

    /// The card "Plan" and the card "What Codex gets" under each other: what goes up into the
    /// head when the plan is approved.
    fn plan_cards(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        v_flex()
            .w_full()
            .gap(theme::LG)
            .child(self.plan_card(issue, p, cx))
            .child(self.gets_card(issue, p, cx))
    }

    /// The page of an issue before its plan is approved: title, text, the card "Plan" and the
    /// card "What Codex gets". Title and text are edited in place.
    fn planning_head(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            return div().into_any_element();
        };
        // The component's own line is too low for a title: it cuts the lower part of y and g.
        let title = div().w_full().min_w_0().font_weight(FontWeight::SEMIBOLD).child(
            Input::new(&self.title)
                .appearance(false)
                .px_0()
                .line_height(px(28.))
                .text_size(theme::TITLE),
        );
        v_flex()
            .w_full()
            .gap(theme::LG)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(title)
                    .child(h_flex().child(self.status_button(&issue, &p, cx)))
                    .child(
                        div()
                            .w_full()
                            .pt(theme::XS)
                            .text_size(theme::MESSAGE)
                            .child(composer::text_area(&self.body)),
                    ),
            )
            // Where the cards stand is kept: an approval carries them up from there.
            .child(motion::watch(&self.cards, self.plan_cards(&issue, &p, cx)))
            .into_any_element()
    }

    /// The cards of the plan on their way up into the chip of the header, while that lasts: one
    /// box over the page that begins where they stood, gets smaller towards the chip and fades
    /// at the end. They are drawn as they stood at the click.
    fn flying_plan(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (flight, stage) = self.moves.flight.as_ref().zip(self.stage.get())?;
        // A chip that is new is not seen in its first frame: the box begins where it stands anyway.
        let to = self.chip.get().unwrap_or(flight.from);
        let cards = self.plan_cards(&flight.issue, p, cx);
        // The ground of the page behind the cards, so that the gap between them is not a hole.
        // It is lifted off the page while it goes.
        let frame = div().rounded(theme::RADIUS_CARD).bg(p.window).shadow_lg();
        Some(motion::fly(
            SharedString::from(format!("issue-plan-up-{}", flight.issue.id)),
            // Held at the left: the boxes and the titles of the tasks are what is seen on the way.
            Route::new(flight.from, to, stage).pin(Pin::Left),
            theme::MOTION_MOVE,
            theme::ease_move(),
            frame,
            // What was hidden over the part in view stays hidden.
            div().w_full().mt(-flight.hidden).child(cards),
        ))
    }
}

impl Render for IssueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.issue(cx).cloned() else {
            let loading = self.data.read(cx).board.is_none();
            return if loading {
                div().into_any_element()
            } else {
                // No header here, so the way back to the board is in the card.
                let state = self.state.clone();
                let back = Button::new("issue-gone-back")
                    .label("Board")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.issue = None, cx)))
                    .into_any_element();
                parts::empty_card(icons::kanban(), "This issue is gone", "It was deleted.", Some(back), &p)
            };
        };
        let after = self.data.read(cx).after(&issue.id).cloned();
        let after: Option<&After> = after.as_deref();
        let marks = stages::marks(&issue, after);
        let width = window.viewport_size().width.as_f32();
        // One quiet line when a teammate changes a file of this issue. It stops nothing.
        let overlap = self
            .overlap
            .read(cx)
            .notice(&issue.id)
            .map(|notice| crate::ui::team::overlap::line(notice, &self.state, &p));
        if self.is_plan(&issue) {
            // The page is the plan: its head in a scroll of its own, and the bar at the foot.
            let header = self.header(&issue, marks, None, &p, cx);
            let head = self.planning_head(window, cx);
            let bar = self.action_bar(&issue, &p, cx);
            let room = task_sheet::keeps_room(self.sheet.read(cx).is_open(&issue.id), width);
            let scroll = div()
                .id("issue-plan-page")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(column(div().w_full().py(theme::XL).child(head)));
            let page = v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(motion::watch(&self.plan_view, scroll))
                .child(bar);
            let root = v_flex().size_full().bg(p.window).child(header).children(overlap).child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(page)
                    // The open sheet stands beside the plan, not over it.
                    .when(room, |row| row.child(div().flex_none().h_full().w(theme::SHEET))),
            );
            return motion::watch(&self.stage, root).into_any_element();
        }

        // The plan goes up into the head; when it has arrived the message box comes up and the
        // panel, where it is open, grows out of the chip.
        let up = self.moves.going_up;
        let flying = motion::still_leaving(&mut self.moves.going_up, window, cx);
        if let Some(up) = up.filter(|_| !flying) {
            self.moves.land(up, cx.background_executor().now(), cx.reduce_motion());
        }
        let risen = motion::passed(&self.moves.rising, cx);
        let foot = match (flying, motion::still_leaving(&mut self.moves.rising, window, cx)) {
            (true, _) => Foot::Hidden,
            (false, true) => Foot::Rising {
                share: risen,
                moves: !cx.reduce_motion(),
            },
            (false, false) => Foot::There,
        };
        let coming = motion::still_leaving(&mut self.moves.panel_coming, window, cx);
        let leaving = motion::still_leaving(&mut self.moves.panel_leaving, window, cx);
        let open = panel::is_open(self.panel_choice, width);
        // A panel on its way back into the chip still lies where it lay: its room stays so long.
        let there = open || leaving;
        // The open sheet of a task lies over the panel: in a wide window the conversation
        // keeps its room in place of the panel's.
        let sheet = task_sheet::keeps_room(self.sheet.read(cx).is_open(&issue.id), width);
        let room = match (sheet, panel::keeps_room(there, width)) {
            (true, _) => Some(theme::SHEET),
            (false, true) => Some(panel::ROOM),
            (false, false) => None,
        };
        let foot_room = if sheet { px(0.) } else { panel::foot_room(there, width) };
        let chip = self.plan_chip(&issue, open, &p, cx);
        let header = self.header(
            &issue,
            marks,
            Some(motion::watch(&self.chip, chip).into_any_element()),
            &p,
            cx,
        );
        let talk = self.conversation(&issue, foot_room, foot, &p, cx);
        let floating = match flying {
            // The plan is still on its way into the chip.
            true => None,
            false => self.floating_panel(&issue, after, panel::Shown::of(open, coming, leaving), &p, cx),
        };
        let page = div().flex_1().min_h_0().child(
            h_flex()
                .size_full()
                .child(talk)
                .when_some(room, |row, room| row.child(div().flex_none().h_full().w(room))),
        );
        let root = v_flex()
            .size_full()
            .bg(p.window)
            .child(header)
            .children(overlap)
            .child(motion::watch(&self.area, page))
            // What moves is laid out in the page itself and lies over all of it.
            .children(floating)
            .children(self.flying_plan(&p, cx));
        motion::watch(&self.stage, root).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_says_why_it_cannot_start() {
        let mut issue = Issue::default();
        assert_eq!(
            cannot_start(&issue, None),
            None,
            "an older engine names no routes: it may start"
        );
        issue.routes.work.error = Some("Codex is not signed in. Run `codex login` in Terminal.".into());
        assert_eq!(
            cannot_start(&issue, None).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        // Asking and planning may work where the work cannot start.
        issue.routes.discuss.error = None;
        assert!(cannot_start(&issue, None).is_some());
        // An answer that is being written comes first: it ends, the other reason stays.
        issue.run.state = "running".into();
        assert_eq!(
            cannot_start(&issue, None).as_deref(),
            Some("It is answering. Wait for the answer, or stop it.")
        );
        issue.routes.work.error = None;
        assert!(cannot_start(&issue, None).is_some());
        issue.run.state = "idle".into();
        assert_eq!(cannot_start(&issue, None), None);
    }

    fn flight() -> Option<Flight> {
        Some(Flight {
            issue: Issue::default(),
            from: Bounds::default(),
            hidden: px(0.),
        })
    }

    #[test]
    fn the_way_in_of_an_approval_does_not_play_again_on_a_later_visit() {
        let click = Instant::now();
        let ms = Duration::from_millis;
        // The click: the plan goes up, and nothing else moves yet.
        let mut moves = Moves::default();
        moves.take_off(flight(), click, false);
        assert!(moves.flies(click + ms(399)) && !moves.flies(click + theme::MOTION_MOVE));
        assert!(moves.flight.is_some() && moves.rising.is_none() && moves.panel_coming.is_none());
        // The page was drawn until the plan arrived: the message box comes up and the panel
        // grows out of the chip, once.
        let up = moves.going_up.expect("on its way");
        let landed = click + theme::MOTION_MOVE + ms(16);
        moves.land(up, landed, false);
        assert!(moves.flight.is_none() && moves.going_up.is_none());
        assert_eq!(moves.rising, Some(Leaving::at(theme::MOTION_IN, landed, false)));
        assert_eq!(moves.panel_coming, moves.rising);

        // The board was opened within the way up, and the same issue minutes later: the first
        // frame of that visit finds a way up that ended long ago. Nothing plays.
        let mut moves = Moves::default();
        moves.take_off(flight(), click, false);
        let up = moves.going_up.expect("on its way");
        moves.land(up, click + Duration::from_secs(180), false);
        assert!(moves.rising.is_none() && moves.panel_coming.is_none());
        assert!(moves.flight.is_none() && moves.going_up.is_none());
        // And the page forgets what moved as soon as it is left.
        assert_eq!(turn(None, Some(&"iss1".into())), Turn::Left);
        assert_eq!(turn(None, None), Turn::Left);
        assert_eq!(turn(Some(&"iss2".into()), Some(&"iss1".into())), Turn::Another);
        assert_eq!(turn(Some(&"iss1".into()), None), Turn::Another);
        assert_eq!(turn(Some(&"iss1".into()), Some(&"iss1".into())), Turn::Same);
        let mut moves = Moves::default();
        moves.take_off(flight(), click, false);
        moves.turn_panel(false, click + ms(500), false);
        moves.forget();
        assert!(moves.flight.is_none() && moves.going_up.is_none() && moves.rising.is_none());
        assert!(moves.panel_coming.is_none() && moves.panel_leaving.is_none());

        // Nothing of the plan was in view at the click: the message box comes up at once.
        moves.take_off(None, click, false);
        assert!(!moves.flies(click) && moves.going_up.is_none());
        assert_eq!(moves.rising, Some(Leaving::at(theme::MOTION_IN, click, false)));
        // With "Reduce motion" each part is a short fade.
        moves.take_off(flight(), click, true);
        assert_eq!(moves.going_up.map(|up| up.length), Some(motion::REDUCED));
    }

    #[test]
    fn a_panel_that_was_hidden_while_the_plan_went_up_does_not_show_after_it() {
        let click = Instant::now();
        let ms = Duration::from_millis;
        let mut moves = Moves::default();
        moves.take_off(flight(), click, false);
        // A click on the chip in the last part of the way up hides the panel, which is open
        // in a wide window. It is not drawn while the plan flies: it has no way back.
        moves.turn_panel(true, click + ms(300), false);
        assert_eq!((moves.panel_coming, moves.panel_leaving), (None, None));
        let up = moves.going_up.expect("on its way");
        moves.land(up, click + ms(400), false);
        assert_eq!(moves.panel_leaving, None);
        assert_eq!(
            panel::Shown::of(false, moves.panel_coming.is_some(), moves.panel_leaving.is_some()),
            None,
            "hidden: nothing of the panel is drawn"
        );
        // A way back that was begun all the same does not outlive the landing.
        moves.take_off(flight(), click, false);
        moves.panel_leaving = Some(Leaving::at(theme::MOTION_OUT, click + ms(300), false));
        moves.land(up, click + ms(400), false);
        assert_eq!(moves.panel_leaving, None);

        // A second click within the way up opens it again: it grows when the plan has landed.
        moves.take_off(flight(), click, false);
        moves.turn_panel(true, click + ms(200), false);
        moves.turn_panel(false, click + ms(300), false);
        assert_eq!((moves.panel_coming, moves.panel_leaving), (None, None));
        moves.land(up, click + ms(400), false);
        assert!(moves.panel_coming.is_some());

        // On a page at rest the chip moves the panel as ever.
        let mut moves = Moves::default();
        let now = click + Duration::from_secs(5);
        moves.turn_panel(true, now, false);
        assert_eq!(moves.panel_leaving, Some(Leaving::at(theme::MOTION_OUT, now, false)));
        assert_eq!(moves.panel_coming, None);
        moves.turn_panel(false, now, false);
        assert_eq!(moves.panel_coming, Some(Leaving::at(theme::MOTION_IN, now, false)));
        assert_eq!(moves.panel_leaving, None);
    }

    #[test]
    fn the_plan_flies_up_from_the_part_of_it_that_is_in_view() {
        use gpui::{point, size};
        let at = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let view = at(300., 44., 700., 500.);
        // All of the cards are in view: the box is the cards.
        let cards = at(400., 100., 500., 300.);
        assert_eq!(in_view(cards, view), Some((cards, px(0.))));
        // Scrolled: their top is hidden over the view, and the box begins where the view does.
        let cards = at(400., -56., 500., 300.);
        assert_eq!(in_view(cards, view), Some((at(400., 44., 500., 200.), px(100.))));
        // Longer than the view: the box ends where the view does.
        let cards = at(400., 100., 500., 900.);
        assert_eq!(in_view(cards, view), Some((at(400., 100., 500., 444.), px(0.))));
        // Scrolled away: there is nothing to carry up.
        assert_eq!(in_view(at(400., -400., 500., 300.), view), None);
    }
}
