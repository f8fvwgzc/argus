//! Workspaces > Branches: the branches people and agents change code on together.
//!
//! | file | what is in it |
//! |---|---|
//! | [`words`] | what the pages say and offer, worked out from the answer of the engine |
//! | [`list`] | the rows of the list, and the two folds under it |
//! | [`one`] | the page of one branch: who works there, what they change, the own copy |
//! | [`steps`] | what a click on that page does in the engine |
//!
//! The page itself is [`BranchesPage`](super::branches_page::BranchesPage); the changes of a person
//! are asked for in [`changes`](super::changes).

pub mod list;
pub mod one;
pub mod samples;
pub mod steps;
pub mod words;
