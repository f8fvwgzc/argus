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
//! - **Messages:** use `AppState::say` (one global status line) instead of per-tab lines. Only the
//!   main window shows it: a page of Settings pushes a `Notification`.
//! - **Sheets:** the session drawer is shown with `window.open_sheet(...)` containing a
//!   `DrawerView` entity.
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
//! | `settings.rs` | `SettingsView` (in a window of its own) |
//! | `setup.rs` | `SetupView` (over the main window, see `shell.rs`) |
//! | `chats/` | `ChatListView` (list column), `ChatsView` |
//! | `live.rs` | `LiveListView` (list column), `LiveView` |
//! | `board/` | `BoardView` |
//! | `reviewer/` | `ReviewListView` (list column), `ReviewerView` |
//! | `providers/` | `ProvidersPage` (a page of Settings), `Picker` |
//! | `projects/sessions.rs` | `SessionListView` (list column) |
//! | `projects/page.rs` | `ProjectPage` (the project, or one of its sessions) |
//! | `projects/project.rs` | `ProjectView` (header and tabs) |
//! | `projects/worktrees.rs` | `WorktreesView` |
//! | `projects/branches.rs` | `BranchesView` |
//! | `projects/review.rs` | `ReviewView` |
//! | `projects/lanes.rs` | `compute_graph(&[Commit]) -> Vec<GraphRow>` (algorithm, no view) |
//!
//! Around them: `shell.rs` (the window), `sidebar.rs`, `search.rs` (⌘K) and `ask.rs` (its tab "Ask the
//! code"), `parts.rs` and `widgets.rs` (what pages are built of), `reader.rs` (the header over a
//! conversation), `chat.rs`, `items.rs` and `composer.rs` (every conversation), `charts.rs`,
//! `icons.rs`.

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
pub mod overview;
pub mod parts;
pub mod projects;
pub mod prompts;
pub mod providers;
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
pub mod transcript;
pub mod widgets;
