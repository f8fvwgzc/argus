//! What Argus has to know of Codex's own settings before it starts Codex itself,
//! for an issue or a chat. The command line reads the settings, company files
//! among them (`argus codex status`); the daemon asks for the answer.

/// Where Codex sends its requests to a model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CodexRoute {
    /// Its settings send them to this daemon.
    Through,
    /// They name no address, or the one of an Argus on another port. A Codex
    /// that this daemon starts gets this daemon's.
    #[default]
    Open,
    /// The user or the company chose another address or provider; this says
    /// which, in one sentence. Argus never goes around it.
    Elsewhere(String),
}

/// Codex's settings, as far as Argus needs them when it starts Codex.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexSetup {
    pub route: CodexRoute,
    /// `model_auto_compact_token_limit` where a settings file has one, and which file.
    pub compact_limit: Option<(u64, String)>,
    /// A model answers Codex's questions in place of the user (`approvals_reviewer`).
    pub model_reviews: bool,
}
