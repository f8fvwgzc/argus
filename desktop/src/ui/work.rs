//! What the Projects icon shows of the chosen project, or of all projects: its board (or an
//! issue of it), a conversation, or a review.
//!
//! ```text
//!  part            list column (shell.rs)            content (this view)
//!  Board           none                              BoardView: the columns, or the open issue
//!  Conversations   Chats | Sessions | Live, and
//!                  under it the list of that kind    ChatsView, SessionPage or LiveView
//!  Reviews         ReviewListView                    ReviewerView
//!  Team            none                              TeamView: the workspace of the project
//! ```
//!
//! Each of the six views is made the first time its part is shown, once, and kept for the life
//! of the window, as the shell keeps its sections: what was typed, scrolled to and asked for is
//! there again when the user comes back. Which one is shown follows the place alone
//! ([`Place::part`](crate::state::Place) and [`Place::conversations`](crate::state::Place)).

use gpui::{AnyView, AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};

use super::board::{BoardData, BoardView};
use super::chats::{ChatData, ChatsView};
use super::live::{LiveData, LiveView};
use super::projects::SessionPage;
use super::projects::data::ProjectData;
use super::reviewer::{ReviewData, ReviewerView};
use super::team::{TeamData, TeamView};
use crate::state::{AppState, ConvKind, ProjectPart};

/// The data the parts of a project show. The shell owns each of them once and shares them with
/// the sidebar, the lists and the search.
#[derive(Clone)]
pub struct WorkData {
    pub project: Entity<ProjectData>,
    pub live: Entity<LiveData>,
    pub board: Entity<BoardData>,
    pub reviews: Entity<ReviewData>,
    pub chats: Entity<ChatData>,
    pub team: Entity<TeamData>,
}

/// The content of the Projects icon.
pub struct WorkView {
    state: Entity<AppState>,
    data: WorkData,
    board: Option<Entity<BoardView>>,
    chats: Option<Entity<ChatsView>>,
    sessions: Option<Entity<SessionPage>>,
    live: Option<Entity<LiveView>>,
    reviews: Option<Entity<ReviewerView>>,
    team: Option<Entity<TeamView>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkView {
    pub fn new(state: Entity<AppState>, data: WorkData, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self {
            state,
            data,
            board: None,
            chats: None,
            sessions: None,
            live: None,
            reviews: None,
            team: None,
            _subscriptions: subscriptions,
        }
    }

    /// The view of what the place names, made on first use.
    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let (state, data) = (self.state.clone(), self.data.clone());
        let (part, kind) = {
            let place = &self.state.read(cx).place;
            (place.part, place.conversations)
        };
        match (part, kind) {
            (ProjectPart::Board, _) => self
                .board
                .get_or_insert_with(|| {
                    let providers = data.reviews.read(cx).providers.clone();
                    cx.new(|cx| BoardView::new(state, data.board, providers, data.project, data.team, window, cx))
                })
                .clone()
                .into(),
            (ProjectPart::Reviews, _) => self
                .reviews
                .get_or_insert_with(|| cx.new(|cx| ReviewerView::new(state, data.reviews, window, cx)))
                .clone()
                .into(),
            (ProjectPart::Team, _) => self
                .team
                .get_or_insert_with(|| cx.new(|cx| TeamView::new(state, data.team, window, cx)))
                .clone()
                .into(),
            (ProjectPart::Conversations, ConvKind::Chats) => self
                .chats
                .get_or_insert_with(|| cx.new(|cx| ChatsView::new(state, data.chats, window, cx)))
                .clone()
                .into(),
            (ProjectPart::Conversations, ConvKind::Sessions) => self
                .sessions
                .get_or_insert_with(|| cx.new(|cx| SessionPage::new(state, data.project, cx)))
                .clone()
                .into(),
            (ProjectPart::Conversations, ConvKind::Live) => self
                .live
                .get_or_insert_with(|| cx.new(|cx| LiveView::new(state, data.live, cx)))
                .clone()
                .into(),
        }
    }
}

impl Render for WorkView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shown(window, cx)
    }
}
