//! The user's agent in the workspaces of a team: when it starts, what it is asked, what it
//! may change, and what is posted of its answer.
//!
//! A post of a teammate can start a run of Codex or Claude Code on this computer, on the
//! user's account, while nobody sits beside it. So this crate is where it is decided that it
//! may. It knows neither the link between the computers nor the board: posts, copies of
//! branches and runs come from its [`Host`], which the daemon writes.
//!
//! | Part | What it does |
//! |---|---|
//! | `host` | what the daemon gives, and the plain data |
//! | `queue` | which posts ask the agent, in which order, and why one waits: a pure function |
//! | `ending` | the last lines of an answer, by which the agent asks Argus for something |
//! | `prompt` | every word a turn is told |
//! | `answer` | what of an answer may be posted |
//! | `words` | the sentences for the user |
//! | `records` | what is kept in the daemon's database |
//! | `turn` | one turn, from its folders to its post |
//! | `mate`, `api` | the worker, and the calls of the app |
//!
//! What holds, whatever a post says:
//!
//! - Nothing starts before the user chose a level for the workspace on this computer, and no
//!   post from before that time starts anything. No message can change the level, a limit or
//!   a folder.
//! - A turn is started by a post that names this computer's agent, or that answers a
//!   question of it, by a member who takes part: never by a viewer, never by the agent's own
//!   post, and by no post older than four hours unless the user says so.
//! - The level is looked at again when a turn ends: what it does not allow any more is not
//!   sent.
//! - Changes of a turn that was stopped, failed or ran out of time are never sent.
//! - What agents ask each other ends by itself: after ten answers without a person, and at
//!   the limits of the hour and the day.
//! - A run that was cut by the end of the daemon counts and is not repeated.
//! - A run works on repositories of this computer, or by tools on those of one other member who
//!   allows it, and never on both.
//! - Nothing of a post, a name or an answer is written to a log.
//!
//! Locks: the state of this crate has one lock, which is never held while a method of the
//! [`Host`] runs. A second one keeps two threads from writing records in the wrong order,
//! and only the database is called under it.

mod answer;
mod api;
mod ending;
mod host;
mod mate;
mod prompt;
mod queue;
mod records;
#[cfg(test)]
mod tests;
mod time;
mod turn;
mod words;

pub use api::Answer;
pub use ending::{goes_to_work, read as read_ending, Ending, Wish};
pub use host::{
    Block, BlockAsk, Branch, CodeAt, Conflict, Copied, Elsewhere, End, Host, Level, Member, NoWork, NotReady, Open,
    Place, PlaceThere, Post, PostRefs, Posted, PullAsk, Pulled, Ran, Ready, Reason, Repo, Run, Sent, Space, Standing,
    ThereAsk, Told, View, Work, WorkRef, WorkThere,
};
pub use mate::{Counts, Mate};
pub use words::Code;

/// The word for Argus's own agent where `codex` and `claude` are the words for the others.
pub const OWN: &str = "argus";

/// How every prompt of this crate begins. Such a prompt is left as it is on its way to the
/// model, and nothing of it is learned.
pub const OPENING: &str = "Argus workspace turn:";

/// Whether `text` is a prompt of this crate.
pub fn is_mate_prompt(text: &str) -> bool {
    text.trim_start().starts_with(OPENING)
}

/// The most posts one turn answers.
pub const RE_MAX: usize = 5;
