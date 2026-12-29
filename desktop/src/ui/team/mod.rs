//! Team: the workspace a project shares with the computers of one network (DESIGN.md section 15).
//!
//! ```text
//!  Projects / Team / cart-demo                 [Invite] [Share branch] […]
//!  Tomo wants to join · 192.168.1.31                    [Admit…] [Refuse]
//!  ───────────────────────────────────────────┬──────────────────────────
//!                  Yesterday                  │ MEMBERS · 2 online
//!  Bat  15:03                                 │ ● Bat              Admin
//!  ╭ Welcome. I take the cart totals. ╮       │   argus/12-… · 3 files
//!                      ╭ Good. I am on … ╮    │   Codex · issue 12 · …
//!  Bat started issue 12 · task 1 of 5         │ SHARED BRANCHES
//!  ╭ Codex wants to tell the team ────────╮   │ fix/price-rounding
//!  │ …                       [Drop] [Post]│   │ Bat · 2 files     [Fetch]
//!  ╭ Message to the team            [Send]╮   │ OVERLAPS
//! ```
//!
//! | Module | What |
//! |---|---|
//! | [`data`] | [`TeamData`]: asks the engine while the team is on the screen, keeps the answers |
//! | [`calls`] | one call for each line of the contract |
//! | [`words`] | what the page says, worked out from the answers: rows, unread, states |
//! | [`page`] | [`TeamView`]: the page |
//! | [`panel`] | the panel at its right |
//! | [`dialogs`] | what the team asks in a dialog: the questions, and the way to every form |
//! | [`forms`] | the forms: a new workspace, joining one, letting somebody in |
//! | [`invite`] | the link and the code of an invite, shown once |
//! | [`share`] | which branch to offer to the team |
//! | [`members`] | the members; the admin gives a role or removes one |
//! | [`link_page`] | [`LinkPage`]: Settings > Team link |
//! | [`overlap`] | [`IssueOverlap`]: the files of an issue that a teammate changes too |
//! | [`samples`] | the sample answers of the fixture switch |

pub mod calls;
pub mod data;
pub mod dialogs;
mod forms;
mod invite;
pub mod link_page;
mod members;
pub mod overlap;
pub mod page;
pub mod panel;
pub mod samples;
mod share;
pub mod words;

pub use data::TeamData;
pub use link_page::LinkPage;
pub use overlap::IssueOverlap;
pub use page::TeamView;
