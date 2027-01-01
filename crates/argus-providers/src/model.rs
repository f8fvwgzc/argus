//! The words of the contract: providers, kinds of work, models, choices and
//! rules, as the API and `providers.json` write them.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    /// The user's Codex CLI.
    Codex,
    /// The user's Claude Code CLI.
    Claude,
    /// The Responses API, with a key.
    Openai,
    /// The Messages API, with a key.
    Anthropic,
}

/// What a provider is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Work {
    Discuss,
    Plan,
    /// Change files.
    Work,
    /// Review a change.
    Review,
}

impl ProviderId {
    /// In the order they are tried when there is no default.
    pub const ALL: [ProviderId; 4] = [
        ProviderId::Codex,
        ProviderId::Claude,
        ProviderId::Openai,
        ProviderId::Anthropic,
    ];

    /// Its id in the API. Of a CLI it is also the name of the program.
    pub fn id(self) -> &'static str {
        match self {
            ProviderId::Codex => "codex",
            ProviderId::Claude => "claude",
            ProviderId::Openai => "openai",
            ProviderId::Anthropic => "anthropic",
        }
    }

    /// Its name on the screen.
    pub fn name(self) -> &'static str {
        match self {
            ProviderId::Codex => "Codex",
            ProviderId::Claude => "Claude",
            ProviderId::Openai => "OpenAI API",
            ProviderId::Anthropic => "Anthropic API",
        }
    }

    pub fn is_cli(self) -> bool {
        matches!(self, ProviderId::Codex | ProviderId::Claude)
    }

    /// Over an API, Argus's own agent changes the files. Only the APIs are driven by the
    /// Reviewer.
    pub fn can(self) -> &'static [Work] {
        if self.is_cli() {
            &[Work::Discuss, Work::Plan, Work::Work]
        } else {
            &[Work::Discuss, Work::Plan, Work::Work, Work::Review]
        }
    }

    /// The API of the same company: whose key a CLI can use.
    pub(crate) fn api(self) -> ProviderId {
        match self {
            ProviderId::Codex | ProviderId::Openai => ProviderId::Openai,
            ProviderId::Claude | ProviderId::Anthropic => ProviderId::Anthropic,
        }
    }
}

impl Work {
    /// In a sentence: "Rule: plans in repo-a".
    pub(crate) fn words(self) -> &'static str {
        match self {
            Work::Discuss => "discussions",
            Work::Plan => "plans",
            Work::Work => "work",
            Work::Review => "code reviews",
        }
    }

    /// After "to" and "cannot": "Codex cannot review code".
    pub(crate) fn goal(self) -> &'static str {
        match self {
            Work::Discuss => "answer questions",
            Work::Plan => "make plans",
            Work::Work => "change files",
            Work::Review => "review code",
        }
    }
}

/// A choice: this model, thinking this hard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    pub provider: ProviderId,
    /// Empty (CLIs only): what the CLI itself is set to.
    #[serde(default)]
    pub model: String,
    /// The reasoning level. Empty: none is sent.
    #[serde(default)]
    pub effort: String,
}

impl Use {
    /// Whether it names a model or a level, so that not all is as the CLI itself is set.
    pub fn is_named(&self) -> bool {
        !self.model.is_empty() || !self.effort.is_empty()
    }

    /// The choice a caller sends as `"use"`, checked; `None` for null: the
    /// rules decide.
    pub fn read(value: &Value) -> Result<Option<Use>> {
        let pick: Option<Use> = serde_json::from_value(value.clone())
            .map_err(|_| anyhow!("a choice names a provider, its model and a reasoning level"))?;
        if let Some(pick) = &pick {
            pick.check(None)?;
        }
        Ok(pick)
    }

    /// Refuse what cannot be, of any provider or for `work`.
    pub(crate) fn check(&self, work: Option<Work>) -> Result<()> {
        let name = self.provider.name();
        if !self.model.is_empty() {
            check_model(&self.model)?;
        } else if !self.provider.is_cli() {
            bail!("choose a model of {name}");
        }
        check_effort(&self.effort)?;
        match work.filter(|w| !self.provider.can().contains(w)) {
            Some(work) => bail!("{name} cannot {}", work.goal()),
            None => Ok(()),
        }
    }
}

/// Which choice does which work. A condition that is `None` always holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    pub project: Option<String>,
    pub context: Option<String>,
    /// The column of the issue.
    pub status: Option<String>,
    pub work: Option<Work>,
    #[serde(rename = "use")]
    pub pick: Use,
}

/// A model of a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// The reasoning level it is used with.
    #[serde(default)]
    pub effort: String,
    /// The levels it has, lowest first.
    #[serde(default)]
    pub efforts: Vec<String>,
}

/// Where a provider stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Ready,
    /// The first look is under way.
    Checking,
    NotInstalled,
    NotSignedIn,
    NoKey,
    Failed,
}

/// A model's name goes to a CLI as an argument: it must not read as an option.
pub(crate) fn check_model(id: &str) -> Result<()> {
    let odd = |c: char| c.is_control() || c.is_whitespace();
    if id.is_empty() || id.starts_with('-') || id.chars().count() > 200 || id.chars().any(odd) {
        bail!("that is not the name of a model");
    }
    Ok(())
}

pub(crate) fn check_effort(effort: &str) -> Result<()> {
    if effort.len() > 20 || !effort.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        bail!("a reasoning level is a word like low, medium or high, or empty for none");
    }
    Ok(())
}
