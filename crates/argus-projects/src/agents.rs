//! Which coding agent made a commit or owns a branch.
//!
//! Ported from github.com/mikelgarciaurbina/adar src/shared/agents.ts, MIT, (c) 2026 Mikel Garcia
//! (see THIRD_PARTY_NOTICES.md). The attribution chain, in order: a
//! `Co-authored-by` trailer value matched against one pattern per agent, then
//! a branch-name prefix, then a folder path inside an agent's own folder
//! (`/.codex/` for Codex's managed worktrees).

use regex::Regex;
use std::sync::OnceLock;

/// Trailer patterns, checked in this order; the value names the agent.
fn trailer_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (r"(?i)\bclaude\b|anthropic", "claude"),
            (r"(?i)copilot", "copilot"),
            (r"(?i)codex|chatgpt|openai", "codex"),
            (r"(?i)cursor", "cursor"),
            (r"(?i)gemini|jules", "gemini"),
            (r"(?i)devin", "devin"),
            (r"(?i)aider", "aider"),
            (r"(?i)\bamp\b|ampcode", "amp"),
        ]
        .into_iter()
        .filter_map(|(p, agent)| Regex::new(p).ok().map(|r| (r, agent)))
        .collect()
    })
}

/// Branch prefixes agents name their branches with.
const BRANCH_PREFIXES: [(&str, &str); 4] = [
    ("claude/", "claude"),
    ("codex/", "codex"),
    ("copilot/", "copilot"),
    ("cursor/", "cursor"),
];

/// Folders agents keep their own worktrees in.
const PATH_MARKS: [(&str, &str); 3] = [("/.claude/", "claude"), ("/.codex/", "codex"), ("/.cursor/", "cursor")];

/// The agent a `Co-authored-by` value names, if any.
pub(crate) fn from_trailers<S: AsRef<str>>(values: &[S]) -> Option<&'static str> {
    values.iter().find_map(|v| {
        trailer_patterns()
            .iter()
            .find(|(re, _)| re.is_match(v.as_ref()))
            .map(|(_, agent)| *agent)
    })
}

/// The agent a branch name's prefix names (`codex/fix-x`), if any. A remote
/// branch (`origin/codex/x`) is read without its remote.
pub(crate) fn from_branch(name: &str) -> Option<&'static str> {
    let candidates = [name, name.split_once('/').map_or("", |(_, rest)| rest)];
    candidates.iter().find_map(|n| {
        BRANCH_PREFIXES
            .iter()
            .find(|(prefix, _)| n.starts_with(prefix))
            .map(|(_, agent)| *agent)
    })
}

/// The agent whose own folder `path` is in, if any.
pub(crate) fn from_path(path: &str) -> Option<&'static str> {
    PATH_MARKS
        .iter()
        .find(|(mark, _)| path.contains(mark))
        .map(|(_, agent)| *agent)
}

/// The whole chain: trailers, then branch, then folder.
pub(crate) fn agent_of<S: AsRef<str>>(
    trailers: &[S],
    branch: Option<&str>,
    path: Option<&str>,
) -> Option<&'static str> {
    from_trailers(trailers)
        .or_else(|| branch.and_then(from_branch))
        .or_else(|| path.and_then(from_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailers_name_agents() {
        assert_eq!(from_trailers(&["Codex <noreply@openai.com>"]), Some("codex"));
        assert_eq!(from_trailers(&["Claude Opus <noreply@anthropic.com>"]), Some("claude"));
        assert_eq!(from_trailers(&["Jane Doe <jane@example.com>"]), None);
        // "example" contains "amp" but is not the word.
        assert_eq!(from_trailers(&["Sam <sam@example.org>"]), None);
        assert_eq!(from_trailers(&["Amp <amp@ampcode.com>"]), Some("amp"));
    }

    #[test]
    fn chain_order() {
        assert_eq!(from_branch("codex/fix-login"), Some("codex"));
        assert_eq!(from_branch("origin/claude/x"), Some("claude"));
        assert_eq!(from_branch("main"), None);
        assert_eq!(from_path("/Users/me/.codex/worktrees/ab12/repo"), Some("codex"));
        let none: [&str; 0] = [];
        assert_eq!(
            agent_of(&none, Some("feat/x"), Some("/r/.codex/worktrees/a/r")),
            Some("codex")
        );
        assert_eq!(
            agent_of(&["Copilot <c@github.com>"], Some("codex/x"), None),
            Some("copilot")
        );
        assert_eq!(agent_of(&none, Some("main"), Some("/r")), None);
    }
}
