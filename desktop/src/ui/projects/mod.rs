//! The sessions of a project and the views of its repository (DESIGN.md section 2, "Project view").
//!
//! - `sessions.rs`: [`SessionListView`], the list column of Chats > Sessions: the sessions of
//!   the chosen project, or of every project.
//! - `page.rs`: [`SessionPage`], what is beside it: a session's conversation.
//! - `head.rs`: [`head::ProjectHead`], the name of the project with its menu and its tabs, over every
//!   page of it.
//! - `project.rs`: [`ProjectView`], the pages of a repository of the project: one row that says which
//!   one, over `review.rs` (the view called Changes), `branches.rs`, `worktrees.rs`, `tables.rs` or
//!   `profiles.rs`, as the tabs pick them.
//! - `diff_pane.rs`: [`DiffPane`], changed files with the diff of the chosen one, for every page that has
//!   some: Changes is one. It can follow changes that go on while one reads.
//! - `git.rs`: [`git::GitView`], Commit, Push and Create pull request in Changes, with their sheets.
//! - `tables.rs`: [`TablesView`], the databases the project's files describe, with `tables_text.rs` (what
//!   it says), `diagram.rs` (the layout of its diagram) and `diagram_view.rs` (its canvas).
//! - `profiles.rs`: [`ProfilesView`], the recorded profiles, with `flame.rs` (the layout of a flame graph)
//!   and `flame_view.rs` (its canvas). `paint.rs`, `plain_table.rs` and `blank.rs` are shared by the two.
//! - `lanes.rs`: the lane-graph algorithm (plain functions, no view).
//! - `manage.rs`: the sheets that open a folder as a project, give it a name, another folder or
//!   services, and remove it from Argus; and the page while no project is open. `service.rs`: the services of a monorepo, as the sidebar and the lists of
//!   sessions narrow to one of them.
//! - `data.rs`: [`data::ProjectData`], the selected project's detail and commits, shared by the
//!   views, the list and the sidebar; `fixtures.rs`: the debug-only `ARGUS_DESKTOP_FIXTURES=1` switch.
//! - `style.rs`: tokens, dots, number and duration formats, icons used by these views.
//!
//! The data comes from `GET projects` (polled by `AppState` every 5 s while the window is
//! visible) and per-project endpoints fetched by the views. Daemons before v0.1 do not have
//! these endpoints: `AppState::projects_supported` is then `Some(false)`.
//!
//! `ARGUS_DESKTOP_SELFTEST=projects` (with `ARGUS_DESKTOP_FIXTURES=1` or a daemon that has the
//! endpoints) opens the first project's repository, a session, then every view of the repository, and logs one line
//! per view built.

pub mod blank;
pub mod branches;
pub mod data;
pub mod diagram;
pub mod diagram_view;
pub mod diff_pane;
pub mod fixtures;
pub mod flame;
pub mod flame_view;
pub mod git;
pub mod head;
pub mod lanes;
pub mod manage;
pub mod page;
pub mod paint;
pub mod plain_table;
pub mod profile_text;
pub mod profiles;
pub mod project;
pub mod review;
pub mod service;
pub mod sessions;
pub mod style;
pub mod tables;
pub mod tables_text;
pub mod worktrees;

pub use branches::BranchesView;
pub use diff_pane::{DiffEvent, DiffPane};
pub use page::SessionPage;
pub use profiles::ProfilesView;
pub use project::ProjectView;
pub use review::ReviewView;
pub use sessions::SessionListView;
pub use tables::TablesView;
pub use worktrees::WorktreesView;

/// True when `ARGUS_DESKTOP_SELFTEST=projects` asks for the scripted walk through the views.
pub fn selftest() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("ARGUS_DESKTOP_SELFTEST").is_ok_and(|v| v == "projects"))
}
