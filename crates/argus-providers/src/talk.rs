//! What a talk with a model over an API is asked with, and what is heard of
//! it. The loop itself is in `argus-agent`.

use crate::Use;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Tokens as the provider counts them. `cached` is part of `input`,
/// `reasoning` is part of `output`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn add(&mut self, other: Tokens) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
        self.reasoning += other.reasoning;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output
    }
}

/// One question to a model over an API.
#[derive(Debug, Clone)]
pub struct ApiAsk {
    pub pick: Use,
    pub project_id: String,
    /// The folder the graph tools answer for.
    pub root: PathBuf,
    pub instructions: String,
    pub prompt: String,
    /// The same for questions that start with the same text.
    pub cache_key: String,
    /// Set to stop it.
    pub cancel: Arc<AtomicBool>,
}

/// What happens while an answer is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// The whole text so far of the message `id`.
    Text { id: String, text: String },
    /// The whole summary so far of the reasoning `id`.
    Reasoning { id: String, text: String },
    /// A tool call: heard when it starts, without output, and again when it
    /// has ended.
    Tool {
        id: String,
        name: String,
        args: String,
        output: Option<String>,
        ms: Option<u64>,
        ok: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    /// Of all requests it took.
    pub tokens: Tokens,
}

/// Why a question has no answer, and what it used all the same: whoever asked
/// finds it in the error with `downcast_ref`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoAnswer {
    pub why: String,
    pub tokens: Tokens,
}

impl fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for NoAnswer {}

/// One turn of Argus's own agent: a model behind an API that works with tools until what it was
/// asked for is done.
#[derive(Debug, Clone)]
pub struct WorkAsk {
    pub pick: Use,
    /// All that the model is told of this turn.
    pub prompt: String,
    /// The conversation to go on in.
    pub thread: Option<String>,
    /// The turn ends after this time.
    pub limit: std::time::Duration,
    /// Set to stop it.
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkEnd {
    Answered,
    Failed,
    Stopped,
    TimedOut,
}

/// What came of such a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worked {
    /// The conversation to go on in next time.
    pub thread: Option<String>,
    /// The conversation to go on in is over, and nothing was asked: what it is about has to be
    /// told from the beginning.
    pub thread_lost: bool,
    pub end: WorkEnd,
    /// Its last message. There exactly when it is [`WorkEnd::Answered`].
    pub answer: Option<String>,
    /// Why there is none, for the user of this computer.
    pub why: Option<String>,
    /// Of all requests it took.
    pub tokens: Tokens,
    pub requests: u32,
}

impl Worked {
    /// One that did not begin.
    pub fn failed(thread: Option<String>, why: String) -> Worked {
        Worked {
            thread,
            thread_lost: false,
            end: WorkEnd::Failed,
            answer: None,
            why: Some(why),
            tokens: Tokens::default(),
            requests: 0,
        }
    }
}
