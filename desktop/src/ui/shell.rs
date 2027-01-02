//! The main window, the only one: the rail of icons, the sidebar of the chosen icon, the list
//! column of the page, and what is read or done (DESIGN.md section 2).
//!
//! ```text
//! ┌────────┬───────────────┬────────────────────────────────────────────────────┐
//! │  ● ● ● │ ▯ ‹ ›         │ shop / web                          Invite   ···   │
//! │   ▦    │ Projects      │ Issues 9  Chats  Reviews   Changes  Branches …     │
//! │Dashbo… │ ▦ All proj… 14├──────────────────────┬─────────────────────────────┤
//! │   ▥    │ ▢ shop       9│ Chats│Sessions│Live  │ ⌂ Codex   ⑂ main            │
//! │Projects│    ⑂ api     3│ 128 sessions       ⟳ │ Fix the flaky test          │
//! │   ⚇    │    ⑂ web     4│ Today                │ gpt-5.5 · 12 turns          │
//! │  Team  │ ▢ site       1│  Fix the flaky test  ├─────────────────────────────┤
//! │        │ + Open a pr…  │  Add a retry         │                             │
//! │ ☾ ⌕ ⚙  │               │ Yesterday            │ the conversation            │
//! │   •    │ ● status      │  …                   │                             │
//! └────────┴───────────────┴──────────────────────┴─────────────────────────────┘
//!  80 px    240 px (⌘B)     320 px (⌘\ hides)      the rest
//! ```
//!
//! A light line divides the columns. Over the list and the page of a project stands its head
//! (`projects/head.rs`): its name, and the tabs that pick what of it is shown. Only two of them
//! have a list column ([`Place::has_list`](crate::state::Place::has_list)): Chats, where a control
//! at its top picks the kind (chats, sessions, live) and the list of that kind stands under it,
//! and Reviews. The board, an issue, every page of a repository, the Dashboard, Team and
//! Settings use the whole width. In a window narrower than 1,200 px the list gives way by itself
//! once something is open beside it (`AppState::shows_list`), and ⌘\ brings it back. The rail
//! is always there. The button that hides the sidebar is the first thing in the top row of the
//! content, before the words that say where one is; back and forward are ⌘[ and ⌘]. The app name
//! is never drawn.
//!
//! Views are created the first time they are shown and kept (see `ui/mod.rs`): one per
//! [`Section`], and under Projects one per part (`work.rs`). The content of a place fades in
//! once ([`theme::enter`]), named by [`Place::enter_key`](crate::state::Place::enter_key).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Animation, AnimationExt as _, AnyElement, AnyView, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, NavigationDirection, ParentElement as _, Pixels, Render, SharedString, Styled as _,
    Subscription, Window, canvas, div, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};

use crate::state::{AppState, ConvKind, Rail, Section};
use crate::theme::{self, Palette};
use crate::ui::board::BoardData;
use crate::ui::chats::{ChatData, ChatListView};
use crate::ui::live::{LiveData, LiveListView};
use crate::ui::projects::data::ProjectData;
use crate::ui::projects::head::ProjectHead;
use crate::ui::projects::{ProjectView, SessionListView, manage};
use crate::ui::rail::IconRail;
use crate::ui::reviewer::{ReviewData, ReviewListView};
use crate::ui::search::SearchPanel;
use crate::ui::settings::SettingsView;
use crate::ui::sidebar::Sidebar;
use crate::ui::team::{TeamData, TeamView};
use crate::ui::work::{WorkData, WorkView};
use crate::ui::{cache, folders, icons, overlay, overview, parts, prompts, replay, rules, savings, sessions, setup};

/// Root view of the main window (wrapped in `gpui_component::Root` by `main`).
pub struct Shell {
    state: Entity<AppState>,
    views: HashMap<Section, AnyView>,
    project: Entity<ProjectData>,
    live: Entity<LiveData>,
    board: Entity<BoardData>,
    reviews: Entity<ReviewData>,
    chats: Entity<ChatData>,
    team: Entity<TeamData>,
    rail: Entity<IconRail>,
    sidebar: Entity<Sidebar>,
    head: Entity<ProjectHead>,
    session_list: Entity<SessionListView>,
    live_list: Entity<LiveListView>,
    review_list: Entity<ReviewListView>,
    chat_list: Entity<ChatListView>,
    search: Entity<SearchPanel>,
    /// How high the line of the message card was drawn last: the library's notices stand over it.
    message_height: Rc<Cell<Pixels>>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// Entry point (see `ui/mod.rs`). `reviews` outlives the window: the menu-bar panel's app
    /// keeps it, and with it the one list of AI providers that Settings and the board share.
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
        let team = cx.new(|cx| TeamData::new(state.clone(), cx));
        let rail = cx.new(|cx| {
            IconRail::new(
                state.clone(),
                board.clone(),
                reviews.clone(),
                chats.clone(),
                team.clone(),
                cx,
            )
        });
        let sidebar = cx.new(|cx| Sidebar::new(state.clone(), board.clone(), team.clone(), cx));
        let head = cx.new(|cx| ProjectHead::new(state.clone(), board.clone(), team.clone(), cx));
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
        // A narrow window has no room for the list beside what is open.
        let width = window.viewport_size().width.as_f32();
        state.update(cx, |s, cx| s.set_window_width(width, cx));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, _, cx| theme::sync(cx)),
            cx.observe_window_visibility(window, |this, visibility, _, cx| {
                let visible = visibility.is_visible();
                this.state.update(cx, |s, cx| s.set_main_window_visible(visible, cx));
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                let width = window.viewport_size().width.as_f32();
                this.state.update(cx, |s, cx| s.set_window_width(width, cx));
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
            team,
            rail,
            sidebar,
            head,
            session_list,
            live_list,
            review_list,
            chat_list,
            search,
            message_height: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    /// What is known of the team: the link of this computer and its workspaces. The dialogs of
    /// the team are opened with it.
    pub fn team(&self) -> &Entity<TeamData> {
        &self.team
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
            // The issues, the chats and the reviews of the chosen project.
            Section::Projects => {
                let data = WorkData {
                    project: self.project.clone(),
                    live: self.live.clone(),
                    board: self.board.clone(),
                    reviews: self.reviews.clone(),
                    chats: self.chats.clone(),
                    team: self.team.clone(),
                };
                cx.new(|cx| WorkView::new(state, data, cx)).into()
            }
            // A repository of it.
            Section::Repository => {
                let data = self.project.clone();
                cx.new(|cx| ProjectView::new(state, data, window, cx)).into()
            }
            // What this computer shares with teammates.
            Section::Workspaces => {
                let team = self.team.clone();
                cx.new(|cx| TeamView::new(state, team, window, cx)).into()
            }
            Section::Sessions => cx.new(|cx| sessions::SessionsView::new(state, window, cx)).into(),
            Section::Savings => cx.new(|cx| savings::SavingsView::new(state, window, cx)).into(),
            Section::Rules => cx.new(|cx| rules::RulesView::new(state, window, cx)).into(),
            Section::Cache => cx.new(|cx| cache::CacheView::new(state, window, cx)).into(),
            Section::Folders => cx.new(|cx| folders::FoldersView::new(state, window, cx)).into(),
            Section::Replay => cx.new(|cx| replay::ReplayView::new(state, window, cx)).into(),
            Section::Prompts => cx.new(|cx| prompts::PromptsView::new(state, window, cx)).into(),
            // Kept like every view: what the command-line tool says is read again on arrival.
            Section::Settings => {
                let (reviews, board, team) = (self.reviews.clone(), self.board.clone(), self.team.clone());
                cx.new(|cx| SettingsView::new(state, reviews, board, team, window, cx))
                    .into()
            }
        };
        self.views.insert(section, view.clone());
        view
    }

    /// The page that opens a project, in place of one that would be empty for want of it: no
    /// folder is open at all, or the one that is shown is not. Chats and sessions are there
    /// without a project, and so are the reviews of before.
    fn opens_project(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let place = &state.place;
        let issues = self.board.read(cx).issues();
        let needs_one = place.is_board()
            || place.repo().is_some()
            || place.is_reviews() && self.reviews.read(cx).reviews().is_empty();
        if state.projects.is_none() || !needs_one {
            return None;
        }
        match state.current_project() {
            None => {
                (state.open_projects().is_empty() && issues.is_empty()).then(|| manage::first_page(&self.state, p, cx))
            }
            Some(guest) => {
                let scope = state.scope();
                let empty = place.is_board() && !issues.iter().any(|issue| scope.shows(issue));
                (empty && !guest.is_open() && !guest.missing).then(|| manage::guest_page(&self.state, guest, p))
            }
        }
    }

    /// The list column of the page, if it has one: the reviews, or the conversations of the
    /// chosen kind under the control that picks the kind.
    fn list(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        if !state.shows_list() {
            return None;
        }
        let place = &state.place;
        let list = match place.conversation() {
            Some(kind) => {
                let app = self.state.clone();
                let kinds = parts::segmented(
                    "conversation-kinds",
                    ConvKind::ALL.iter().map(|kind| kind.label().into()).collect(),
                    ConvKind::ALL.iter().position(|&k| k == kind),
                    move |ix, _, cx| {
                        if let Some(&kind) = ConvKind::ALL.get(ix) {
                            app.update(cx, |s, cx| s.select_conversations(kind, cx));
                        }
                    },
                );
                let list = match kind {
                    ConvKind::Chats => self.chat_list.clone().into_any_element(),
                    ConvKind::Sessions => self.session_list.clone().into_any_element(),
                    ConvKind::Live => self.live_list.clone().into_any_element(),
                };
                v_flex()
                    .size_full()
                    .child(parts::list_strip(kinds, &p))
                    .child(div().flex_1().min_h_0().child(list))
                    .into_any_element()
            }
            None if place.is_reviews() => self.review_list.clone().into_any_element(),
            None => return None,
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
    /// message box or a button. One rule for every notice (`overlay.rs`): it is
    /// [`theme::TOAST_WIDTH`] wide and stands in the middle under the content; what went well
    /// has at most two lines and goes by itself, a failure shows all of its text and stays until
    /// it is closed.
    fn message(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let message = self.state.read(cx).message.clone()?;
        let state = self.state.clone();
        let goes = overlay::goes_by_itself(message.tone);
        let card = h_flex()
            .w(theme::TOAST_WIDTH)
            .flex_none()
            .gap(theme::SM)
            .pl(theme::LG)
            .pr(theme::XS)
            .py(theme::XS)
            .rounded(theme::RADIUS_CARD)
            .bg(p.surface)
            .border_1()
            .border_color(p.hairline)
            .child(overlay::notice_words(
                "message-words",
                None,
                message.text,
                message.tone,
                goes,
                cx,
            ))
            .child(
                Button::new("message-close")
                    .icon(icons::close())
                    .ghost()
                    .small()
                    .flex_none()
                    .tooltip("Close")
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.clear_message(cx))),
            );
        // Named by the message, so each one comes in once: a fade, no movement.
        let card = card.with_animation(
            ("message", message.serial),
            Animation::new(theme::MOTION_IN).with_easing(theme::ease_enter()),
            |card, t| card.opacity(t),
        );
        // How high this line is: known once it is drawn, and drawn again when it changed.
        let height = self.message_height.clone();
        let measure = canvas(
            move |bounds, window, _| {
                if height.get() != bounds.size.height {
                    height.set(bounds.size.height);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        Some(
            h_flex()
                .relative()
                .flex_none()
                .w_full()
                .px(theme::XXL)
                .pt(theme::SM)
                .pb(theme::MD)
                .justify_center()
                .child(measure)
                .child(card)
                .into_any_element(),
        )
    }
}

/// A page of the Dashboard under its header. Its first page brings its own, and so does every
/// page that is not of the Dashboard (Settings too: its header names the page that is shown).
fn page(section: Section, body: AnyView, state: &Entity<AppState>, cx: &Context<Shell>) -> AnyElement {
    if section == Section::Overview || section.rail() != Rail::Dashboard {
        return body.into_any_element();
    }
    let state = state.clone();
    v_flex()
        .size_full()
        .child(parts::page_header(
            section.label(),
            "",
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
        let (section, key, headed) = {
            let place = &self.state.read(cx).place;
            // The tab Team of a project shows its workspace, as Team does.
            let section = if place.is_team() {
                Section::Workspaces
            } else {
                place.section
            };
            (section, SharedString::from(place.enter_key()), place.has_project_head())
        };
        let opens = self.opens_project(&p, cx);
        let nothing = opens.is_some();
        let body = match opens {
            Some(opens) => opens,
            None => page(section, self.section_view(section, window, cx), &self.state, cx),
        };
        // Named by the place, so it fades in on arrival and never when a poll answers.
        let body = theme::enter(key, div().size_full().child(body));
        let list = if nothing { None } else { self.list(cx) };
        let head = (headed || nothing).then(|| self.head.clone());
        let message = self.message(cx);
        let sidebar_hidden = self.state.read(cx).prefs.sidebar_hidden;
        // The library's notices stand where the card of a message stands: in the middle under
        // the content, which begins after the rail, the sidebar and the list.
        let mut left = parts::sidebar_width(cx);
        if list.is_some() {
            left += theme::LIST_WIDTH;
        }
        let seat = overlay::Seat {
            left,
            width: window.viewport_size().width - left,
            // The line of the card has a gap over the card, which is the gap between the two.
            over: match message {
                Some(_) => (self.message_height.get() - theme::MD).max(Pixels::ZERO),
                None => Pixels::ZERO,
            },
        };
        overlay::seat_notices(Some(seat), cx);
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
            .child(self.rail.clone())
            .when(!sidebar_hidden, |s| s.child(self.sidebar.clone()))
            .child(
                v_flex().flex_1().min_w_0().h_full().children(head).child(
                    h_flex().flex_1().min_h_0().w_full().items_start().children(list).child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().flex_1().min_h_0().child(body))
                            .children(message),
                    ),
                ),
            )
            .children(setup::opened(cx).map(|page| div().absolute().inset_0().occlude().child(page)))
    }
}
