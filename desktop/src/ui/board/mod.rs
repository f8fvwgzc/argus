//! The issue board (DESIGN.md section 8): contexts and issues of the connected projects in
//! columns, and an issue as a page with its conversation. It is the tab Issues of a project
//! (`ProjectPart::Board`), the place the app opens on: the board of the chosen project, or of all.
//!
//! - `data.rs`: [`BoardData`], the issues and contexts and every change to them.
//! - `columns.rs`: the head, the filters, the columns, and drag and drop.
//! - `card.rs`: a card of the board; `filter.rs`: what the row of filters hides.
//! - `statuses.rs`: [`StatusesPage`], the page of Settings that sets the statuses of a board.
//! - `context.rs`: the dialog a context is written in.
//! - `issue.rs`: the page of one issue in its two phases, planned and then worked on, with
//!   `conversation.rs` (the message box and what starts a run), `talk.rs` (what was said),
//!   `place.rs` (its branch and worktree), `stages.rs` (Plan, Run, Speed, Review), `plan.rs`
//!   (the tasks: chosen before the plan is approved, done after), `task_sheet.rs` (the sheet
//!   one task is read, changed and refined in), `marks.rs` (what a proposal takes away and
//!   adds, word by word), `panel.rs` (the floating panel of an issue that is worked on) and
//!   `then.rs` (what comes after the run, in words).
//! - `pending.rs`: which answers count while a change or the start of a run is on its way.
//! - `after.rs`: what is known of an issue's work after its run, and when the engine is asked.
//! - `engine_samples.rs` (tests only): answers of a real engine of 0.6.0 and of 0.7.0, read with
//!   the app's types.

mod after;
mod card;
mod columns;
mod context;
mod conversation;
pub mod data;
#[cfg(test)]
mod engine_samples;
mod filter;
mod ground;
mod issue;
mod marks;
mod panel;
mod pending;
mod place;
mod plan;
mod stages;
mod statuses;
mod talk;
mod task_sheet;
mod then;

use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};

pub use data::BoardData;
pub use statuses::StatusesPage;

use crate::state::AppState;
use crate::ui::projects::data::ProjectData;
use crate::ui::providers::ProviderData;
use crate::ui::team::TeamData;
use columns::ColumnsView;
use issue::IssueView;

/// Projects > Board: the columns, or the open issue.
pub struct BoardView {
    state: Entity<AppState>,
    columns: Entity<ColumnsView>,
    issue: Entity<IssueView>,
    _subscriptions: Vec<Subscription>,
}

impl BoardView {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<BoardData>,
        providers: Entity<ProviderData>,
        project: Entity<ProjectData>,
        team: Entity<TeamData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let columns = cx.new(|cx| ColumnsView::new(state.clone(), data.clone(), window, cx));
        let issue = cx.new(|cx| {
            IssueView::new(
                state.clone(),
                data.clone(),
                providers.clone(),
                project,
                team,
                window,
                cx,
            )
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Another default or rule changes which model does the work of every issue.
            cx.observe(&providers, move |_, _, cx| data.update(cx, |data, cx| data.reload(cx))),
        ];
        Self {
            state,
            columns,
            issue,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for BoardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.read(cx).place.issue.is_some() {
            self.issue.clone().into_any_element()
        } else {
            self.columns.clone().into_any_element()
        }
    }
}
