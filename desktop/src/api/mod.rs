//! Everything the app knows about the daemon's HTTP API.
//!
//! - [`client`]: the blocking loopback client (prefix negotiation, GET/POST/DELETE).
//! - [`models`]: tolerant serde types for every existing endpoint (`.notes/map_api.md`).
//! - [`projects`]: tolerant serde types and paths for the phase-2 endpoints (DESIGN.md section 4).
//! - [`ask`]: questions about the code (section 4, `POST ask`).
//! - [`schema`], [`profiles`]: the databases of a project and its recorded profiles (section 13).
//! - [`board`], [`reviewer`], [`providers`], [`chat`]: the same for the issue board, the Reviewer
//!   agent, the AI providers and the chats with Codex (sections 8, 9, 10 and 14).
//! - [`team`], [`workspace`]: the workspaces this computer shares with others on its network, and
//!   their repositories, branches and agents (section 15).
//!
//! The client blocks: run it with `cx.background_spawn`, never on the main thread. Paths below
//! are relative to the negotiated prefix (`/argus/api/` or `/lge/api/`).

pub mod ask;
pub mod board;
pub mod chat;
pub mod client;
pub mod local;
pub mod models;
pub mod profiles;
pub mod projects;
pub mod providers;
pub mod reviewer;
pub mod schema;
pub mod skills;
pub mod team;
pub mod workspace;

pub use client::{ApiError, Client, DEFAULT_DAEMON, OLDER_ENGINE, encode_component};

/// `GET status`.
pub const STATUS: &str = "status";
/// `GET compact-whatif` (slow, cached 10 min by the daemon).
pub const COMPACT_WHATIF: &str = "compact-whatif";
/// `GET trim-whatif` (slow, cached 10 min by the daemon).
pub const TRIM_WHATIF: &str = "trim-whatif";
/// `POST settings` with a [`models::SettingsPatch`].
pub const SETTINGS: &str = "settings";
/// `POST repos {"path": …}` adds or re-indexes a folder.
pub const REPOS: &str = "repos";
/// `POST graphs/prune {"days": n}`.
pub const PRUNE_GRAPHS: &str = "graphs/prune";
/// `POST import-history {}` (slow).
pub const IMPORT_HISTORY: &str = "import-history";
/// `POST discover {}` (slow, not cached).
pub const DISCOVER: &str = "discover";

/// `sessions/<id>/requests`.
pub fn session_requests_path(id: &str) -> String {
    format!("sessions/{}/requests", encode_component(id))
}

/// `browse?path=<path>` (an empty path lists the workspaces or the home folder).
pub fn browse_path(path: &str) -> String {
    format!("browse?path={}", encode_component(path))
}

/// `DELETE repos?path=<root>`; pass `repos[].root` verbatim.
pub fn remove_repo_path(root: &str) -> String {
    format!("repos?path={}", encode_component(root))
}

/// `DELETE graphs?dir=<graph folder name>`.
pub fn delete_graph_path(dir: &str) -> String {
    format!("graphs?dir={}", encode_component(dir))
}
