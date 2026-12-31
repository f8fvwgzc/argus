//! Workspaces: what the computers of one network share (DESIGN.md section 15).
//!
//! ```text
//!  cart-demo         …  Workspaces / cart-demo / Chat                      [Invite]
//!  Chat            ● 2  Tomo wants to join · 192.168.1.31        [Admit…] [Refuse]
//!  Branches          4  ──────────────────────────────────┬────────────────────────
//!  Repositories      1              Yesterday             │ People · 2 online
//!  People     2 online  Bat  15:03                        │ ● Bat            Admin
//!  ──────────────────   ╭ Welcome. I take the totals. ╮   │   argus/12-… · 3 files
//!  Workspaces                     ╭ Good. I am on … ╮     │   Codex · issue 12 · …
//!  cart-demo            Bat started issue 12 · task 1     │ Shared branches
//!  pay-demo          ●  ╭ Codex wants to tell the team ╮  │ fix/price-rounding
//!  New workspace        │ …               [Drop] [Post]│  │ Bat · 2 files   [Fetch]
//!  Join with a link     ╭ Message to the team    [Send]╮  │ Same file changed by two
//! ```
//!
//! | Module | What |
//! |---|---|
//! | [`data`] | [`TeamData`]: asks the engine while a workspace is on the screen, keeps the answers |
//! | [`calls`] | one call for each line of the contract |
//! | [`words`] | what the pages say, worked out from the answers: rows, unread, states |
//! | [`page`] | [`TeamView`]: the frame of the four pages, and the parts they share |
//! | [`chat_page`], [`branches_page`], [`repositories_page`], [`people_page`] | the pages, each on its own |
//! | [`branches`] | the parts of the page of branches: the list, the page of one branch, its steps and words |
//! | [`changes`] | [`changes::ChangesView`]: what a branch or a person changes now, asked again while it is looked at |
//! | [`channel`] | the posts as blocks of the conversation: who, what it answers, where its names lead |
//! | [`message_line`], [`ask_menus`] | what happens when the text in the box is sent, and the menus that write names into it |
//! | [`agent_words`] | what the pages say about agents: the own one, those of the others, who was asked |
//! | [`worktree_page`] | what a member who shows open changes has changed in one worktree |
//! | [`core_words`] | what is said of agents that work on the computer of another member: may they, who works, where the own one works |
//! | [`core_cards`] | the card that asks the maker of a workspace whether members' agents may work on this computer |
//! | [`link_words`] | what is said while the computers do not find each other: another network, nobody there, a request to join nobody answers |
//! | [`agent_form`], [`agent_card`] | what the own agent may do; how it stands and what it did, on the page of the people |
//! | [`lines`] | the lines under the strip about agents and branches: paused, a conflict, files that were not sent |
//! | [`ready_card`] | what is left to do on this computer after a workspace was made or joined |
//! | [`members`] | what the admin may do with a member, in words |
//! | [`start_page`] | the page without a workspace |
//! | [`panel`] | the panel at the right of the chat in a wide window |
//! | [`dialogs`] | what the team asks in a dialog: the questions, and the way to every form |
//! | [`new_form`], [`join_form`], [`forms`] | the forms: a new workspace, joining one, another name, letting somebody in |
//! | [`form_parts`] | what the forms share: sending, the address of the link, the repositories to tick |
//! | [`invite`] | for whom an invite is, and its link and code |
//! | [`names`] | the names behind `@` and `#` in a text that is being written |
//! | [`share`] | which branch to offer to the team |
//! | [`repo_form`] | repositories of this computer that come into a workspace |
//! | [`new_branch`] | a new branch of the workspace |
//! | [`pull`] | a pull request from a branch of the workspace |
//! | [`link_page`] | [`LinkPage`]: Settings > Team link |
//! | [`overlap`] | [`IssueOverlap`]: the files of an issue that a teammate changes too |
//! | [`samples`], [`samples_work`], [`samples_core`] | the sample answers of the fixture switch |

mod agent_card;
mod agent_form;
mod agent_words;
mod ask_menus;
pub mod branches;
pub mod branches_page;
pub mod calls;
pub mod changes;
mod channel;
pub mod chat_page;
pub mod core_cards;
pub mod core_words;
pub mod data;
pub mod dialogs;
mod form_parts;
mod forms;
mod invite;
mod join_form;
mod lines;
pub mod link_page;
pub mod link_words;
mod members;
mod message_line;
mod names;
mod new_branch;
mod new_form;
pub mod overlap;
pub mod page;
pub mod panel;
pub mod people_page;
mod pull;
mod ready_card;
mod repo_form;
pub mod repositories_page;
pub mod samples;
mod samples_core;
mod samples_work;
mod share;
pub mod start_page;
pub mod words;
mod worktree_page;

pub use data::TeamData;
pub use link_page::LinkPage;
pub use overlap::IssueOverlap;
pub use page::TeamView;
