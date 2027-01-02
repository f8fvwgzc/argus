//! Chat with Codex, or with Argus's own agent and a model of this computer (DESIGN.md section 14): the chats of the chosen project, or of every project,
//! and the page of one. They are a kind of conversation: Projects > Chats > Chats
//! (`ConvKind::Chats`), with the list under the control that picks the kind (`shell.rs`).
//!
//! - `data.rs`: [`ChatData`], the Codex that answers, the list, and every change.
//! - `follow.rs`: what the daemon said about one chat so far.
//! - `words.rs`: how a chat says its state, its order in the list, and the facts over it.
//! - `list.rs`: [`ChatListView`], the chats in the list column.
//! - `page.rs`: one chat: its header, the conversation, its plan and the message box.
//! - `question.rs`: what Codex asks, as a card over the message box.
//! - `start.rs`: the page that starts a chat.
//! - `model.rs`, `pictures.rs`: what a message is sent with.
//! - `draft.rs`: what was written and not sent.

pub mod data;
mod draft;
mod follow;
mod list;
mod model;
mod page;
mod pictures;
mod question;
mod start;
pub mod words;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Subscription, Window};
use gpui_component::Sizable as _;
use gpui_component::button::Button;

pub use data::ChatData;
pub use list::ChatListView;

use crate::api::OLDER_ENGINE;
use crate::api::chat::ChatStatus;
use crate::state::AppState;
use crate::theme;
use crate::ui::projects::fixtures;
use crate::ui::{icons, parts};
use page::ChatPage;
use start::StartView;

/// Projects > Chats > Chats: an open chat, or the page that starts one.
pub struct ChatsView {
    state: Entity<AppState>,
    data: Entity<ChatData>,
    start: Entity<StartView>,
    page: Entity<ChatPage>,
    _subscriptions: Vec<Subscription>,
}

impl ChatsView {
    pub fn new(state: Entity<AppState>, data: Entity<ChatData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = cx.new(|cx| StartView::new(state.clone(), data.clone(), window, cx));
        let page = cx.new(|cx| ChatPage::new(state.clone(), data.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            data,
            start,
            page,
            _subscriptions: subscriptions,
        }
    }
}

/// Why no chat can be started, with either agent, and what to do about it. `up`: Argus answers other questions;
/// `error`: why it did not answer this one.
fn missing(
    status: Option<&ChatStatus>,
    error: Option<&SharedString>,
    up: bool,
) -> Option<(&'static str, SharedString)> {
    match (status, error) {
        (Some(status), _) if status.has_chats() => None,
        (Some(status), _) => match status.codex.error.replace('`', "") {
            error if error.is_empty() => None,
            error => Some(("Codex is not ready", error.into())),
        },
        _ if !up => Some(("Argus is not running", "Start it at the bottom of the sidebar.".into())),
        (None, Some(error)) if error.contains(OLDER_ENGINE) => Some(("Chat needs a newer Argus", OLDER_ENGINE.into())),
        (None, Some(error)) => Some(("The chats did not load", error.clone())),
        (None, None) => None,
    }
}

/// Asks everything again.
fn again(data: &Entity<ChatData>) -> gpui::AnyElement {
    let data = data.clone();
    Button::new("chats-again")
        .label("Try again")
        .small()
        .rounded(theme::RADIUS_BUTTON)
        .on_click(move |_, _, cx: &mut App| data.update(cx, |data, cx| data.reload(cx)))
        .into_any_element()
}

impl Render for ChatsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        if state.place.chat.is_some() {
            return self.page.clone().into_any_element();
        }
        let up = state.is_up() || fixtures::enabled();
        let data = self.data.read(cx);
        match missing(data.status.as_deref(), data.error.as_ref(), up) {
            Some((title, text)) => {
                let again = up.then(|| again(&self.data));
                parts::empty_card(icons::messages(), title, text, again, &theme::palette(cx))
            }
            None => self.start.clone().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_says_what_is_missing() {
        let error = |text: &str| Some(SharedString::from(text.to_string()));
        assert_eq!(missing(None, None, true), None, "the first answer is on its way");
        let title = |status, error: Option<SharedString>, up| missing(status, error.as_ref(), up).map(|m| m.0);
        assert_eq!(title(None, error("refused"), false), Some("Argus is not running"));
        assert_eq!(title(None, error(OLDER_ENGINE), true), Some("Chat needs a newer Argus"));
        assert_eq!(
            title(None, error("a broken file"), true),
            Some("The chats did not load")
        );

        let mut status = ChatStatus::default();
        assert_eq!(missing(Some(&status), None, true), None, "Codex starts");
        // One question without an answer does not take the page away.
        assert_eq!(missing(Some(&status), error("refused").as_ref(), true), None);
        status.codex.error = "Codex is not signed in. Run `codex login` in a terminal.".into();
        let (title, text) = missing(Some(&status), None, true).unwrap();
        assert_eq!(title, "Codex is not ready");
        assert_eq!(text, "Codex is not signed in. Run codex login in a terminal.");
        status.models = crate::api::models::from_value(&serde_json::json!([{"id": "local/small", "agent": "argus"}]));
        assert_eq!(
            missing(Some(&status), None, true),
            None,
            "a model of this computer needs no Codex"
        );
    }
}
