//! The main window's UI.
//!
//! # The section pattern (every section and project view follows it)
//!
//! Each section is a **view entity** with a fixed entry point. The shell creates it lazily the
//! first time the section is shown and keeps it for the life of the window, so table state
//! (`Entity<TableState<…>>`), input state, scroll positions and in-flight fetches survive
//! switching sections:
//!
//! ```ignore
//! use gpui::{Context, Entity, IntoElement, Render, Subscription, Window};
//! use crate::state::AppState;
//!
//! pub struct RulesView {
//!     state: Entity<AppState>,
//!     _subscriptions: Vec<Subscription>,
//! }
//!
//! impl RulesView {
//!     /// Entry point: the shell calls `cx.new(|cx| RulesView::new(state.clone(), window, cx))`.
//!     pub fn new(state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
//!         // Re-render when the polled data changes (AppState notifies only on real changes).
//!         let subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
//!         Self { state, _subscriptions: subscriptions }
//!     }
//! }
//!
//! impl Render for RulesView {
//!     fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
//!         let p = crate::theme::palette(cx);            // copy colours first (Palette is Copy)
//!         let state = self.state.read(cx);
//!         // … build elements; helpers return AnyElement (see widgets.rs)
//!     }
//! }
//! ```
//!
//! Rules of thumb:
//! - **Entry point:** `pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self`
//!   plus `impl Render`. Keep the struct name listed below; add fields freely.
//! - **Data:** read `state.read(cx).status` (an `Arc<Status>`, last good snapshot) and friends.
//!   For actions call `state.read(cx).call(cx, |client| client.post(...))` and await it in
//!   `cx.spawn`; then `state.update(cx, |s, cx| { s.say(…, Tone::Ok, cx); s.refresh(cx) })`.
//! - **Rebuild tables only on change:** compare `Arc::ptr_eq` of the status snapshot before
//!   refreshing a `TableState`.
//! - **Borrows:** helper methods that take `&self` and `cx` must return `AnyElement`, not
//!   `impl IntoElement` (edition 2024 capture rules cause E0502). Copy theme colours into
//!   locals before `cx.listener(...)`. Elements built in loops need unique ids (`Label::id`).
//! - **Messages:** use `AppState::say` (the one card under a page) instead of per-tab lines. A
//!   page of Settings or of the Dashboard shows an `overlay::Notice` instead. One rule for both
//!   (`overlay.rs`): what went well goes by itself, a failure stays until it is closed.
//! - **Dialogs, questions and sheets:** only through `overlay.rs` (`open`, `Question`, `sheet`),
//!   which has their widths and the height of their buttons. The session drawer is a sheet with
//!   a `DrawerView` entity in it.
//! - Non-view helpers (`widgets.rs`, `projects/lanes.rs`) are plain functions.
//!
//! # Entry points
//!
//! | File | Type |
//! |---|---|
//! | `overview.rs` | `OverviewView` |
//! | `sessions.rs` | `SessionsView` |
//! | `drawer.rs` | `DrawerView` (inside a `Sheet`) |
//! | `rules.rs` | `RulesView` |
//! | `savings.rs` | `SavingsView` |
//! | `cache.rs` | `CacheView` |
//! | `folders.rs` | `FoldersView` |
//! | `replay.rs` | `ReplayView` |
//! | `prompts.rs` | `PromptsView` |
//! | `settings.rs` | `SettingsView` (a place of the main window; its pages are rows of the sidebar) |
//! | `setup.rs` | `SetupView` (over the main window, see `shell.rs`) |
//! | `work.rs` | `WorkView` (issues, chats and reviews: picks one of the five views below by the place) |
//! | `board/` | `BoardView` (Projects > Issues, and an open issue) |
//! | `chats/` | `ChatListView` (list column), `ChatsView` (Projects > Chats > Chats) |
//! | `projects/sessions.rs` | `SessionListView` (list column) |
//! | `projects/page.rs` | `SessionPage` (Projects > Chats > Sessions: one session) |
//! | `live.rs` | `LiveListView` (list column), `LiveView` (Projects > Chats > Live) |
//! | `reviewer/` | `ReviewListView` (list column), `ReviewerView` (Projects > Reviews) |
//! | `team/` | `TeamView` (Team, and the tab Team of a project: the frame of its four pages, each a view in a file of its own) |
//! | `providers/` | `ProvidersPage` (a page of Settings), `Picker` |
//! | `projects/project.rs` | `ProjectView` (the pages of a repository: a short header over one of the five below) |
//! | `projects/head.rs` | the head of a project: its name, Invite, "…" and the tabs |
//! | `projects/worktrees.rs` | `WorktreesView` |
//! | `projects/branches.rs` | `BranchesView` |
//! | `projects/review.rs` | `ReviewView` (the view called Changes) |
//! | `projects/tables.rs` | `TablesView` (the tab Database) |
//! | `projects/profiles.rs` | `ProfilesView` (Flame graph) |
//! | `projects/lanes.rs` | `compute_graph(&[Commit]) -> Vec<GraphRow>` (algorithm, no view) |
//!
//! # Where the user is
//!
//! The rail has three places and Settings (`state::Rail`): **Dashboard** (the eight pages about
//! the proxy), **Projects** and **Team** (`Rail::Workspaces`: what ONE chosen workspace shares, its
//! chat, its branches, its repositories, its people). Under Projects the sidebar says WHERE: all
//! projects, one of them, or a repository or a service in it (`scope.rs`). The tabs in the head
//! (`projects/head.rs`) say WHAT: issues, chats, reviews (`ProjectPart`), the five pages of a
//! repository (`RepoTab`), and the workspace of the project (`ProjectPart::Team`). A view never
//! compares sections to learn whether it is on the screen: it asks `AppState` (`shows_board()`,
//! `shows_reviews()`, `shows_chat()`, `shows_sessions()`, `shows_live()`, `shows_dashboard()`,
//! `shows_repository()`, `shows_repo_tab(tab)`, `shows_workspaces()`, `shows_workspace_part(part)`),
//! or the place (`place.is_board()`, `place.is_chats()`, …) where the window need not be visible.
//!
//! Around them: `shell.rs` (the window), `rail.rs` (`IconRail`, the icons at its left edge),
//! `sidebar.rs` (the rows of the chosen icon), `search.rs` (⌘K) and `ask.rs` (its tab "Ask the
//! code"), `parts.rs` and `widgets.rs` (what pages are built of), `reader.rs` (the header over a
//! conversation), `chat.rs`, `items.rs` and `composer.rs` (every conversation), `charts.rs`,
//! `icons.rs`,
//! `motion.rs` (what moves between two places of a page: `watch`, `fly`, `grow`, `rest`, `shrink`), and
//! `overlay.rs` (every dialog, sheet at the right edge and notice, and the heights of buttons: one set of sizes).

pub mod ask;
pub mod board;
pub mod cache;
pub mod charts;
pub mod chat;
pub mod chats;
pub mod composer;
pub mod drawer;
pub mod folders;
pub mod icons;
pub mod items;
pub mod live;
pub mod motion;
pub mod overlay;
pub mod overview;
pub mod parts;
pub mod projects;
pub mod prompts;
pub mod providers;
pub mod rail;
pub mod reader;
pub mod replay;
pub mod reviewer;
pub mod rules;
pub mod savings;
pub mod search;
pub mod sessions;
pub mod settings;
pub mod setup;
pub mod sheet;
pub mod shell;
pub mod sidebar;
pub mod skills;
pub mod team;
pub mod transcript;
pub mod widgets;
pub mod work;
