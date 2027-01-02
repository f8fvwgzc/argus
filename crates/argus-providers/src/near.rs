//! The models of this computer (`argus-local`), as the providers see them. No program stands
//! between: Argus's own agent asks them through this daemon, in the form of the OpenAI API.
//!
//! In a choice and in a record one stands as a model of Codex whose name begins with [`LOCAL`],
//! as Codex can use it too. An Argus from before 0.10.9 reads that, and lets Codex do the work.

use crate::{Model, ProviderId, Use};
use std::time::Duration;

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

/// What a model of this computer took for its answers, since the daemon began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    pub answers: u64,
    /// Until the first word of each, in which the model is loaded and reads; and from there on.
    pub waited: Duration,
    pub wrote: Duration,
    /// Tokens that it wrote.
    pub output: u64,
}

impl Spent {
    /// What was spent after `before`, in words for the line under an answer.
    pub fn since(&self, before: &Spent) -> Option<String> {
        let answers = self.answers.checked_sub(before.answers).filter(|n| *n > 0)?;
        let waited = self.waited.saturating_sub(before.waited).as_secs_f64();
        let wrote = self.wrote.saturating_sub(before.wrote).as_secs_f64();
        let output = self.output.saturating_sub(before.output);
        let mut text = match answers {
            1 => format!("first words after {waited:.0} s"),
            n => format!("{waited:.0} s until the first words of {n} answers"),
        };
        // A few words say nothing about the speed.
        if output >= 10 && wrote >= 0.5 {
            text.push_str(&format!(" · {:.0} tokens a second", output as f64 / wrote));
        }
        Some(text)
    }
}

/// Who knows of them: the daemon.
pub trait Nearby: Send + Sync {
    /// Those that are set up, and none while they are switched off.
    fn models(&self) -> Vec<Near>;

    /// Where this daemon answers, as `http://127.0.0.1:8787`. `None` before it does.
    fn address(&self) -> Option<String>;

    /// What the model `id` took so far, when that is counted.
    fn spent(&self, _id: &str) -> Option<Spent> {
        None
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_turn_took_is_said_in_a_few_words() {
        let spent = |answers, waited, wrote, output| Spent {
            answers,
            waited: Duration::from_secs(waited),
            wrote: Duration::from_secs(wrote),
            output,
        };
        let before = spent(3, 100, 50, 400);
        let since = |now: Spent| now.since(&before);
        assert_eq!(since(before), None, "nothing was answered");
        assert_eq!(since(spent(4, 195, 50, 404)).unwrap(), "first words after 95 s");
        assert_eq!(
            since(spent(4, 195, 70, 520)).unwrap(),
            "first words after 95 s · 6 tokens a second"
        );
        assert_eq!(
            since(spent(6, 130, 60, 500)).unwrap(),
            "30 s until the first words of 3 answers · 10 tokens a second"
        );
        // The daemon was started again in between.
        assert_eq!(since(spent(1, 5, 5, 50)), None);
    }
}
