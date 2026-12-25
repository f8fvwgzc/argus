//! The main window: the sidebar, the list column of the page, and what is read or done
//! (DESIGN.md section 2).
//!
//! ```text
//! ┌────────────┬──────────────────┬──────────────────────────────────┐
//! │ ●●● ▯ ‹ ›  │ All sessions   ⟳ │ ⌂ Codex  repo-a  ⑂ main      …   │
//! │ Projects   │ 128 sessions     │ Fix the flaky test               │
//! │ ⌕ Search   │ Today ────────── │ gpt-5.5 · 12 turns · 1.8M in     │
//! │ ▤ All …    │ Fix the flaky …  ├──────────────────────────────────┤
//! │ ⌄ Projects │ Add a retry      │                                  │
//! │   ▢ repo-a │ Yesterday ────── │ the conversation                 │
//! │            │ …                │                                  │
//! │ ▦ ▭ ▣ ◉ ▥ ⑂│                  │                                  │
//! └────────────┴──────────────────┴──────────────────────────────────┘
//!   224 px (⌘B)  336 px (⌘\ hides)  the rest
//! ```
//!
//! A light line divides the columns. Pages without a list (Overview, Board) use the whole width.
//! While the sidebar is hidden, its buttons stay over the first column, whose header leaves room
//! for them. The app name is never drawn. Section views are created the first time they
//! are shown and kept (see `ui/mod.rs`).

use std::collections::HashMap;

use gpui::{
    AnyElement, AnyView, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    NavigationDirection, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

use crate::state::{AppState, Rail, Section};
use crate::theme;
use crate::ui::board::{BoardData, BoardView};
use crate::ui::chats::{ChatData, ChatListView, ChatsView};
use crate::ui::live::{LiveData, LiveListView, LiveView};
use crate::ui::projects::data::ProjectData;
use crate::ui::projects::{ProjectPage, SessionListView};
use crate::ui::reviewer::{ReviewData, ReviewListView, ReviewerView};
use crate::ui::search::SearchPanel;
use crate::ui::sidebar::Sidebar;
use crate::ui::{cache, folders, icons, overview, parts, prompts, replay, rules, savings, sessions, setup};

/// Root view of the main window (wrapped in `gpui_component::Root` by `main`).
pub struct Shell {
    state: Entity<AppState>,
    views: HashMap<Section, AnyView>,
    project: Entity<ProjectData>,
    live: Entity<LiveData>,
    board: Entity<BoardData>,
    reviews: Entity<ReviewData>,
    chats: Entity<ChatData>,
    sidebar: Entity<Sidebar>,
    session_list: Entity<SessionListView>,
    live_list: Entity<LiveListView>,
    review_list: Entity<ReviewListView>,
    chat_list: Entity<ChatListView>,
    search: Entity<SearchPanel>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// Entry point (see `ui/mod.rs`). The Settings window shows the same `reviews`.
    pub fn new(
        state: Entity<AppState>,
        reviews: Entity<ReviewData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx.new(|cx| ProjectData::new(state.clone(), cx));
        let live = cx.new(|cx| LiveData::new(state.clone(), cx));
        let board = cx.new(|cx| BoardData::new(state.clone(), cx));
        let chats = crate::app::chats(cx);
        let sidebar = cx.new(|cx| {
            Sidebar::new(
                state.clone(),
                project.clone(),
                live.clone(),
                board.clone(),
                reviews.clone(),
                chats.clone(),
                cx,
            )
        });
        let session_list = cx.new(|cx| SessionListView::new(state.clone(), project.clone(), cx));
        let live_list = cx.new(|cx| LiveListView::new(state.clone(), live.clone(), cx));
        let review_list = cx.new(|cx| ReviewListView::new(state.clone(), reviews.clone(), cx));
        let chat_list = cx.new(|cx| ChatListView::new(state.clone(), chats.clone(), window, cx));
        let search = cx.new(|cx| {
            SearchPanel::new(
                state.clone(),
                project.clone(),
                board.clone(),
                reviews.clone(),
                window,
                cx,
            )
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, _, cx| theme::sync(cx)),
            cx.observe_window_visibility(window, |this, visibility, _, cx| {
                let visible = visibility.is_visible();
                this.state.update(cx, |s, cx| s.set_main_window_visible(visible, cx));
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                if !window.is_fullscreen() {
                    let b = window.bounds();
                    let frame = [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from);
                    this.state.update(cx, |s, cx| s.set_frame(frame, cx));
                }
            }),
        ];
        Self {
            state,
            views: HashMap::new(),
            project,
            live,
            board,
            reviews,
            chats,
            sidebar,
            session_list,
            live_list,
            review_list,
            chat_list,
            search,
            _subscriptions: subscriptions,
        }
    }

    /// Opens or closes the search (⌘K).
    pub fn toggle_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.toggle(window, cx));
    }

    /// The view of a section, created on first use.
    fn section_view(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(view) = self.views.get(&section) {
            return view.clone();
        }
        let state = self.state.clone();
        let view: AnyView = match section {
            Section::Overview => {
                let live = self.live.clone();
                cx.new(|cx| overview::OverviewView::new(state, live, cx)).into()
            }
            Section::Chat => {
                let data = self.chats.clone();
                cx.new(|cx| ChatsView::new(state, data, window, cx)).into()
            }
            Section::Projects => {
                let data = self.project.clone();
                cx.new(|cx| ProjectPage::new(state, data, window, cx)).into()
            }
            Section::Live => {
                let data = self.live.clone();
                cx.new(|cx| LiveView::new(state, data, cx)).into()
            }
            Section::Board => {
                let data = self.board.clone();
                let providers = self.reviews.read(cx).providers.clone();
                cx.new(|cx| BoardView::new(state, data, providers, window, cx)).into()
            }
            Section::Reviews => {
                let data = self.reviews.clone();
                cx.new(|cx| ReviewerView::new(state, data, window, cx)).into()
            }
            Section::Sessions => cx.new(|cx| sessions::SessionsView::new(state, window, cx)).into(),
            Section::Savings => cx.new(|cx| savings::SavingsView::new(state, window, cx)).into(),
            Section::Rules => cx.new(|cx| rules::RulesView::new(state, window, cx)).into(),
            Section::Cache => cx.new(|cx| cache::CacheView::new(state, window, cx)).into(),
            Section::Folders => cx.new(|cx| folders::FoldersView::new(state, window, cx)).into(),
            Section::Replay => cx.new(|cx| replay::ReplayView::new(state, window, cx)).into(),
            Section::Prompts => cx.new(|cx| prompts::PromptsView::new(state, window, cx)).into(),
        };
        self.views.insert(section, view.clone());
        view
    }

    /// The list column of the page, if it has one.
    fn list(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        if !state.shows_list() {
            return None;
        }
        let list = match state.place.section.rail() {
            Rail::Chat => self.chat_list.clone().into_any_element(),
            Rail::Projects => self.session_list.clone().into_any_element(),
            Rail::Live => self.live_list.clone().into_any_element(),
            Rail::Reviews => self.review_list.clone().into_any_element(),
            Rail::Overview | Rail::Board => return None,
        };
        Some(
            div()
                .flex_none()
                .w(theme::LIST_WIDTH)
                .h_full()
                .bg(p.list)
                .border_r_1()
                .border_color(p.hairline)
                .child(list)
                .into_any_element(),
        )
    }

    /// The last message, on a card under the page: a line of its own, so that it never covers a
    /// message box or a button.
    fn message(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let message = self.state.read(cx).message.clone()?;
        let state = self.state.clone();
        Some(
            h_flex()
                .flex_none()
                .w_full()
                .px(theme::XXL)
                .pt(theme::SM)
                .pb(theme::MD)
                .justify_center()
                .child(
                    h_flex()
                        .max_w(px(560.))
                        .min_w_0()
                        .gap(theme::SM)
                        .pl(theme::LG)
                        .pr(theme::XS)
                        .py(theme::XS)
                        .rounded(theme::RADIUS_CARD)
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.hairline)
                        .text_size(theme::CAPTION)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(message.tone.color(&p))
                                .child(message.text),
                        )
                        .child(
                            parts::icon_button("message-close", icons::close(), "Close")
                                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.clear_message(cx))),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// What a page of the Overview is for, under its title.
fn page_text(section: Section) -> &'static str {
    match section {
        Section::Sessions => "What each Codex session sent, and what Argus removed and added",
        Section::Savings => "Measured against held-out sessions, and what the prompt cache gave back",
        Section::Rules => "How tool output is shortened, rule by rule",
        Section::Cache => "The part of every request that stays the same",
        Section::Folders => "The repositories Argus has read into its graph",
        Section::Replay => "What the rules would have removed from your past sessions",
        Section::Prompts => "Your messages next to what Codex sent on",
        Section::Overview | Section::Chat | Section::Projects | Section::Live | Section::Board | Section::Reviews => "",
    }
}

/// A page of the Overview under its header. The Dashboard brings its own.
fn page(section: Section, body: AnyView, state: &Entity<AppState>, cx: &Context<Shell>) -> AnyElement {
    if section == Section::Overview || section.rail() != Rail::Overview {
        return body.into_any_element();
    }
    let state = state.clone();
    v_flex()
        .size_full()
        .child(parts::page_header(
            section.label(),
            page_text(section),
            vec![parts::refresh_button("page-refresh", false, move |_, _, cx| {
                state.update(cx, |s, cx| s.refresh(cx))
            })],
            parts::PAGE_INSET,
            &theme::palette(cx),
        ))
        .child(div().flex_1().min_h_0().text_size(theme::MESSAGE).child(body))
        .into_any_element()
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let section = self.state.read(cx).place.section;
        let view = self.section_view(section, window, cx);
        let body = page(section, view, &self.state, cx);
        let list = self.list(cx);
        let message = self.message(cx);
        let sidebar_hidden = self.state.read(cx).prefs.sidebar_hidden;
        let (back, forward) = (self.state.clone(), self.state.clone());
        h_flex()
            .relative()
            .size_full()
            .items_start()
            .bg(p.window)
            .text_color(p.ink)
            .text_size(theme::BODY)
            // The side buttons of a mouse.
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), move |_, _, cx| {
                back.update(cx, |s, cx| s.go_back(cx))
            })
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), move |_, _, cx| {
                forward.update(cx, |s, cx| s.go_forward(cx))
            })
            .when(!sidebar_hidden, |s| s.child(self.sidebar.clone()))
            .children(list)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(div().flex_1().min_h_0().child(body))
                    .children(message),
            )
            .when(sidebar_hidden, |s| {
                s.child(div().absolute().top_0().left_0().child(parts::WindowControls))
            })
            .children(setup::opened(cx).map(|page| div().absolute().inset_0().occlude().child(page)))
    }
}
