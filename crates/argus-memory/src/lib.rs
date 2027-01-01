//! Long-term memory: facts the agent keeps between sessions, recalled under a
//! token budget, and markdown pages built from them.
//!
//! Modelled on hindsight (retain, recall, pages) and graphiti (supersede,
//! never delete), reimplemented on the graph store without a model in the
//! loop. See `docs/PRIOR_ART.md`.
//!
//! Beside the facts: `episodes`, what was done for which issue or review.

mod asked;
pub mod dedup;
mod episodes;
mod history;
mod pages;
mod recall;
mod retain;
mod share;
mod unasked;

pub use asked::{answer, Asked, Said};
pub use episodes::{episode_lines, forget_episodes, move_episodes, related_episodes, remember_episode, Episode};
pub use history::{commit_key, ingest_commits, ingest_repo_history, Commit, HISTORY_DEPTH, MASS_FILES};
pub use pages::{
    export_pages, refresh_pages, search_pages, snippet, to_markdown, PageHit, MEMORY_PAGE_KIND, SEEDED, SNIPPET_CHARS,
};
pub use recall::{date, fact_line, recall, Embedder, Recall, RecallOptions, Recalled, BRANCH_TAG, MASS_LINKS};
pub use retain::{entity_links, retain, Outcome, RetainInput, Retained, MAX_FACT_CHARS};
pub use share::{facts_to_share, learn};
