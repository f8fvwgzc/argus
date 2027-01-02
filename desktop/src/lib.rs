//! Argus.app: the native macOS front end of the local Argus proxy (see `DESIGN.md`).
//!
//! A library plus a thin binary (`main.rs`), so the API, CLI and widget layers the section
//! waves build on are public items and unit tests run against the library.
//!
//! | Module | Content |
//! |---|---|
//! | [`app`] | bootstrap, windows, menus, keys, activation policy, status item loop |
//! | [`tray`] | `NSStatusItem`, menu fallback, commands into gpui |
//! | [`panel`] | the menu-bar popup window |
//! | [`theme`] | palette, fonts, light/dark/system |
//! | [`api`] | HTTP client and serde types of the daemon's API |
//! | [`cli`] | runs the `argus` CLI with `--json` |
//! | [`state`] | `AppState`: polling, snapshot, selection, prefs |
//! | [`ui`] | the main window (shell, widgets, sections) |

pub mod api;
pub mod app;
pub mod cli;
pub mod log;
pub mod panel;
pub mod scope;
pub mod state;
pub mod theme;
pub mod tray;
pub mod ui;
