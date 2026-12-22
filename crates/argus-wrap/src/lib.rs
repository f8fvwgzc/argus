//! `argus wrap COMMAND`: run a command and print its output shorter, before
//! Codex reads it. And `argus hook codex`: the Codex hook that puts
//! `argus wrap` in front of the commands Codex runs.
//!
//! * [`family`]: which commands have an output Argus can shorten.
//! * [`filters`]: what each kind of output becomes.
//! * [`run`]: running the command, with its exit code, its signals and a word
//!   now and then while it takes long.
//! * [`keep`]: the file that holds the whole output of a shortened one.
//! * [`rewrite`]: a command line with `argus wrap` in the places where it is safe.
//! * [`noted`]: what is written down about a session of Codex's.
//! * [`rules`]: the command rules of Codex and of a company, which a wrapped
//!   command would no longer match, so a command they may match is left alone.
//! * [`startup`]: names that a person's shell does not run as programs.
//! * [`hook`]: what Codex asks and what it is answered.
//!
//! Three things hold everywhere. The command itself is never changed, only
//! what is printed of it. Whatever is left out is kept in a file the closing
//! line names. And when anything is not certain, the output (or the command)
//! stays as it is.

pub mod family;
pub mod filters;
pub mod hook;
pub mod keep;
pub mod noted;
pub mod rewrite;
pub mod rules;
#[cfg(unix)]
pub mod run;
pub mod startup;

/// `ARGUS_RAW=1` in the environment: everything whole. `LGE_RAW` is its old name.
pub fn asked_raw() -> bool {
    ["ARGUS_RAW", "LGE_RAW"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| v == "1"))
}
