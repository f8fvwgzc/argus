//! The issue board (DESIGN.md section 8): contexts and issues of the connected projects in
//! columns, and an issue as a page with its conversation.
//!
//! - `data.rs`: [`BoardData`], the issues and contexts and every change to them.
//! - `columns.rs`: the columns, their cards, and drag and drop.
//! - `context.rs`: the dialog a context is written in.
//! - `issue.rs`: the page of one issue, with `conversation.rs` (its right side), `talk.rs` (what
//!   was said) and `place.rs` (its branch and worktree).
//! - `pending.rs`: which answers count while a change or the start of a run is on its way.

mod columns;
mod context;
mod conversation;
pub mod data;
mod issue;
mod pending;
mod place;
mod talk;

use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};

pub use data::BoardData;

use crate::state::AppState;
use crate::ui::providers::ProviderData;
use columns::ColumnsView;
use issue::IssueView;

/// The Board section: the columns, or the open issue.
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let columns = cx.new(|cx| ColumnsView::new(state.clone(), data.clone(), window, cx));
        let issue = cx.new(|cx| IssueView::new(state.clone(), data.clone(), providers.clone(), window, cx));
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
