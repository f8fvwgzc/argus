//! The list column of Chat: the chats that wait for the user, those at work, then the others by day.
//! A click opens one.
//!
//! Titles are what the user typed: never logged.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ListAlignment, ListOffset,
    ListState, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, list, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::words::{self, Line};
use super::{ChatData, again};
use crate::api::OLDER_ENGINE;
use crate::api::chat::{Thread, ThreadsQuery};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::projects::sessions::{client_icon, loading_rows};
use crate::ui::projects::{fixtures, style};
use crate::ui::{icons, parts, widgets};

/// The chats to choose from.
pub struct ChatListView {
    state: Entity<AppState>,
    data: Entity<ChatData>,
    /// What the lines were asked for: another question starts at the top.
    query: ThreadsQuery,
    lines: Vec<Line>,
    /// Older chats can be asked for: one more line.
    more: bool,
    list: ListState,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl ChatListView {
    pub fn new(state: Entity<AppState>, data: Entity<ChatData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a chat"));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |this: &mut Self, _, cx| this.follow(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(None, cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            data,
            query: ThreadsQuery::default(),
            lines: Vec::new(),
            more: false,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            search,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Asks for what is typed, in the list or in the archive.
    fn filter(&mut self, archived: Option<bool>, cx: &mut Context<Self>) {
        let search = self.search.read(cx).value().trim().to_string();
        let archived = archived.unwrap_or(self.query.archived);
        self.data.update(cx, |data, cx| data.filter(search, archived, cx));
    }

    /// Takes the chats; the list stays where it was scrolled to unless something else was asked for.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        let lines = words::lines(data.listed(), widgets::unix_now());
        let (more, query) = (data.has_more(), data.query.clone());
        let other = query != self.query;
        if other || lines != self.lines || more != self.more {
            let top = (!other).then(|| self.list.logical_scroll_top());
            let len = |lines: &[Line], more: bool| lines.len() + usize::from(more);
            self.list.splice(0..len(&self.lines, self.more), len(&lines, more));
            self.list.scroll_to(top.unwrap_or(ListOffset {
                item_ix: 0,
                offset_in_item: Pixels::ZERO,
            }));
            (self.lines, self.more, self.query) = (lines, more, query);
        }
        cx.notify();
    }

    fn line(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        match self.lines.get(ix) {
            None if self.more => self.more_button(cx),
            None => div().into_any_element(),
            Some(Line::Head(name)) => parts::list_section(name.clone(), &p).into_any_element(),
            Some(Line::Chat(chat)) => {
                let selected = self.state.read(cx).place.chat.as_deref() == Some(chat.id.as_str());
                let (state, id) = (self.state.clone(), SharedString::from(chat.id.clone()));
                div()
                    .w_full()
                    .px(theme::SM)
                    .child(
                        row(chat, self.query.project.is_some(), selected, &p).on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| s.go(|place| place.chat = Some(id.clone()), cx))
                        }),
                    )
                    .into_any_element()
            }
        }
    }

    fn more_button(&self, cx: &Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .justify_center()
            .py(theme::MD)
            .child(self.older(cx))
            .into_any_element()
    }

    fn older(&self, cx: &Context<Self>) -> Button {
        let data = self.data.clone();
        Button::new("chats-older")
            .label("Show older chats")
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(self.data.read(cx).is_list_loading())
            .on_click(move |_, _, cx| data.update(cx, |d, cx| d.load_more(cx)))
    }

    fn header(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let data = self.data.read(cx);
        let title: SharedString = match state.place.chat_project.as_ref() {
            _ if self.query.archived => "Archive".into(),
            Some(id) => state
                .project(id)
                .map_or_else(|| "Project".into(), |p| p.name.clone().into()),
            None => "All chats".into(),
        };
        let of_these = |chat: &&Thread| self.query.project.is_none() || chat.project_id == self.query.project;
        let archived = self.query.archived;
        let subtitle = words::at_work(data.open().iter().filter(of_these)).filter(|_| !archived);
        let view = cx.entity();
        let menu =
            parts::icon_button("chats-menu", icons::more(), "What is listed").dropdown_menu(move |menu, _, _| {
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Show the archive")
                        .checked(archived)
                        .on_click(move |_, _, cx| view.update(cx, |this, cx| this.filter(Some(!archived), cx))),
                )
            });
        let new = {
            let state = self.state.clone();
            parts::icon_button("chat-add", icons::plus(), "New chat (⌘N)")
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.new_chat(cx)))
        };
        let search = Input::new(&self.search)
            .small()
            .cleanable(true)
            .prefix(icons::search().size(px(14.)).text_color(p.dim));
        v_flex()
            .flex_none()
            .w_full()
            .child(parts::page_header(
                title,
                subtitle.unwrap_or_default(),
                vec![menu.into_any_element(), new.into_any_element()],
                parts::LIST_INSET,
                p,
            ))
            .child(div().px(parts::LIST_INSET).pb(theme::SM).child(search))
            .into_any_element()
    }

    /// Instead of rows: loading, why not, or nothing yet.
    fn blank(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let up = self.state.read(cx).is_up() || fixtures::enabled();
        let codex = data.status.as_ref().map(|s| &s.codex);
        let mut action = None;
        let (title, text): (&str, SharedString) = if let Some(error) = &data.error {
            // The page beside the list says what to do about it, also when Codex cannot answer.
            match error.contains(OLDER_ENGINE) {
                true => ("A newer Argus is needed", "".into()),
                false => ("The chats did not load", "".into()),
            }
        } else if codex.is_some_and(|c| !c.ready && !c.error.is_empty()) {
            ("No chats without Codex", "".into())
        } else if let Some(error) = &data.list_error {
            action = Some(again(&self.data));
            ("The chats did not load", error.clone())
        } else if up && !data.is_list_loaded() {
            return loading_rows(p);
        } else if data.has_more() {
            action = Some(self.older(cx).into_any_element());
            ("Nothing found yet", "Older chats were not looked at.".into())
        } else if !self.query.search.is_empty() {
            ("Nothing found", "No chat has these words.".into())
        } else if self.query.archived {
            ("The archive is empty", "".into())
        } else {
            (
                "No chats yet",
                "The chats you start here or in Codex are listed here.".into(),
            )
        };
        div()
            .size_full()
            .px(theme::XXL)
            .pt(px(64.))
            .child(parts::placeholder(icons::messages(), title, text, action, p))
            .into_any_element()
    }
}

/// The two lines of a chat.
fn row(chat: &Thread, in_project: bool, selected: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let state = state_word(chat, p);
    let mut meta =
        vec![state.unwrap_or_else(|| client_icon(&chat.source).size(px(15.)).flex_none().into_any_element())];
    let badge = if in_project { &chat.branch } else { &chat.project };
    if let Some(name) = badge.clone().filter(|name| !name.is_empty()) {
        meta.push(parts::badge(name, p));
    }
    meta.push(parts::spacer());
    let full = widgets::when_long(chat.updated_at);
    meta.push(
        div()
            .id(SharedString::from(format!("chat-time-{}", chat.id)))
            .flex_none()
            .child(widgets::when_short(chat.updated_at, widgets::unix_now()))
            .tooltip(widgets::wide_tip(full))
            .into_any_element(),
    );
    parts::list_row(
        SharedString::from(format!("chat-{}", chat.id)),
        selected,
        words::title(chat),
        meta,
        p,
    )
}

/// What a chat does now, as a dot and a word; nothing for one that rests.
pub fn state_word(chat: &Thread, p: &Palette) -> Option<AnyElement> {
    let (live, word) = words::state(chat)?;
    Some(
        h_flex()
            .flex_none()
            .gap(theme::ICON_GAP)
            .child(style::dot(
                SharedString::from(format!("chat-dot-{}", chat.id)),
                live,
                style::DOT,
                p,
            ))
            .child(word)
            .into_any_element(),
    )
}

impl Render for ChatListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let body = if self.lines.is_empty() {
            self.blank(&p, cx)
        } else {
            list(
                self.list.clone(),
                cx.processor(|this, ix: usize, window, cx| this.line(ix, window, cx)),
            )
            .size_full()
            .into_any_element()
        };
        v_flex().size_full().child(self.header(&p, cx)).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(body)
                .vertical_scrollbar(&self.list),
        )
    }
}
