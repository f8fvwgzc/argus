//! Code review (DESIGN.md section 9): the chat with the Reviewer agent, and the page a review is
//! started from. It is Projects > Reviews (`ProjectPart::Reviews`): the reviews of the chosen
//! project, or of every project.
//!
//! - `data.rs`: [`ReviewData`], the reviews, the agent's settings and every change to them.
//! - `list.rs`: [`ReviewListView`], the reviews in the list column.
//! - `start.rs`: choosing what is reviewed.
//! - `chat.rs`: one review: its header, its steps, findings and messages.
//! - `claims.rs`: which names of a review are not in the version it is about.
//! - `github.rs`: the dialog that shows exactly what would be posted.
//! - `settings.rs`: [`ReviewSettings`], the Code review page of Settings.

mod chat;
mod claims;
pub mod data;
mod github;
mod list;
mod settings;
mod start;

use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};

pub use claims::not_found;
pub use data::ReviewData;
pub use list::ReviewListView;
pub use settings::ReviewSettings;

use crate::state::AppState;
use crate::theme::Palette;
use chat::ReviewChatView;
use start::StartView;

/// The Code review section: an open review, or the page that starts one.
pub struct ReviewerView {
    state: Entity<AppState>,
    start: Entity<StartView>,
    chat: Entity<ReviewChatView>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewerView {
    pub fn new(state: Entity<AppState>, data: Entity<ReviewData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = cx.new(|cx| StartView::new(state.clone(), data.clone(), window, cx));
        let chat = cx.new(|cx| ReviewChatView::new(state.clone(), data, window, cx));
        let subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self {
            state,
            start,
            chat,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for ReviewerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.read(cx).place.review.is_some() {
            self.chat.clone().into_any_element()
        } else {
            self.start.clone().into_any_element()
        }
    }
}

/// A verdict as a word and its colour.
pub fn verdict(verdict: &str, p: &Palette) -> (&'static str, gpui::Hsla) {
    match verdict {
        "approve" => ("Looks good", p.success),
        "request_changes" => ("Changes needed", p.warn),
        "revert" => ("Should be reverted", p.bad),
        "needs_info" => ("Open questions", p.accent),
        _ => ("No verdict", p.dim),
    }
}

/// The colour of a finding's severity.
pub fn severity(severity: &str, p: &Palette) -> gpui::Hsla {
    match severity {
        "critical" | "high" => p.bad,
        "medium" => p.warn,
        _ => p.dim,
    }
}

/// The state of the checks as a word and its colour.
pub fn checks(checks: &str, p: &Palette) -> Option<(&'static str, gpui::Hsla)> {
    match checks {
        "pass" => Some(("Checks pass", p.success)),
        "fail" => Some(("Checks fail", p.bad)),
        "pending" => Some(("Checks running", p.accent)),
        _ => None,
    }
}
