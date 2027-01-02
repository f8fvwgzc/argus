//! The models of this computer (`argus-local`), as the providers see them. No program stands
//! between: Argus's own agent asks them through this daemon, in the form of the OpenAI API.
//!
//! In a choice and in a record one stands as a model of Codex whose name begins with [`LOCAL`],
//! as Codex can use it too. An Argus from before 0.10.9 reads that, and lets Codex do the work.

use crate::{Model, ProviderId, Use};

/// How the names of the models on this computer begin.
pub const LOCAL: &str = "local/";

/// The name on the screen of what works with them.
pub(crate) const AGENT: &str = "Argus agent";

/// A model of this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Near {
    /// As it is chosen: its id begins with [`LOCAL`].
    pub model: Model,
    /// Tokens that a request can have.
    pub window: u64,
}

/// Who knows of them: the daemon.
pub trait Nearby: Send + Sync {
    /// Those that are set up, and none while they are switched off.
    fn models(&self) -> Vec<Near>;

    /// Where this daemon answers, as `http://127.0.0.1:8787`. `None` before it does.
    fn address(&self) -> Option<String>;
}

impl Use {
    /// Whether it is a model of this computer.
    pub fn is_local(&self) -> bool {
        self.provider == ProviderId::Codex && self.model.starts_with(LOCAL)
    }

    /// In whose way the work is done: a program, or Argus's own agent in the form of an API.
    pub fn by(&self) -> ProviderId {
        match self.is_local() {
            true => ProviderId::Openai,
            false => self.provider,
        }
    }

    /// The name on the screen of what does the work.
    pub fn who(&self) -> &'static str {
        match self.is_local() {
            true => AGENT,
            false => self.provider.name(),
        }
    }
}
