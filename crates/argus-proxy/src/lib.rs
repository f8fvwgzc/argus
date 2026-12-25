//! The middle layer: a local proxy between a coding agent and its model
//! provider that uses the code graph to send fewer tokens for the same work.

mod above;
pub mod brief;
mod caller;
mod codex_limit;
pub mod command;
pub mod config_hint;
pub mod delta;
pub mod discover;
pub mod enhance;
pub mod entries;
pub mod fold;
pub mod graphs;
pub mod guardian;
pub mod keep;
pub mod lockfile;
pub mod long;
mod models;
mod nearby;
pub mod noise;
pub mod notes;
pub mod profiles;
pub mod responses;
pub mod rules;
pub mod server;
pub mod session;
pub mod shorten;
pub mod wrapped;
