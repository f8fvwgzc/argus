//! What the board and a team's workspace tell each other, through the two team
//! methods of [`Host`]. The board knows nothing of teammates, links or
//! channels: it asks its host for a block of text when it builds a turn the
//! user started, and tells it when a run starts, a task is done and a run ends.
//! A host without a workspace keeps the defaults, and nothing here changes
//! anything then.
//!
//! Nothing a host answers starts a run, and no call here is made for anybody
//! but the user of this computer: a block is asked for inside a run that the
//! user started, and never by itself.

use crate::model::{Issue, Mode};
use crate::talk::Talk;
use crate::Host;
use argus_providers::ProviderId;

/// Longest block a turn takes, in characters. A longer one is left out whole: cut
/// short, the frame its host put around a teammate's words would stay open.
pub const TEAM_MAX: usize = 64_000;
/// Longest note for the team that is copied from an answer, in characters. The answer
/// itself keeps the paragraph.
pub const TEAM_NOTE_MAX: usize = 1_000;
/// How a paragraph begins that an agent writes for its user's teammates.
pub const FOR_THE_TEAM: &str = "For the team:";

/// What the board asks its host when it builds a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamAsk {
    pub project_id: String,
    pub issue_id: String,
    pub issue_number: i64,
    /// The branch of the issue's worktree; empty while it has none.
    pub branch: String,
    /// [`TeamBlock::seq`] of the last block that a model was told in this issue's
    /// conversation and answered; `None` when there was none, so the host gives
    /// the whole picture. A block whose turn nobody answered does not count: what
    /// was in it is asked for again.
    pub last_seq: Option<i64>,
}

/// What a host has for a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamBlock {
    /// The text for the model, exactly as it is to be read: the host has put its
    /// frame around every word of a teammate. It goes to the end of the turn
    /// under one line of the board's, and is kept with the conversation.
    pub sent: String,
    /// The same as plain lines for the person who reads the conversation, one for
    /// each post or fact.
    pub text: String,
    /// How many posts and facts it has.
    pub count: usize,
    /// Where the host's news end with this block. The next question of this
    /// conversation brings it back as [`TeamAsk::last_seq`].
    pub seq: i64,
}

/// A program that works on an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamAgent {
    Codex,
    Claude,
    /// Argus's own one, over an API.
    Argus,
}

impl TeamAgent {
    /// `codex`, `claude` or `argus`.
    pub fn id(self) -> &'static str {
        match self {
            TeamAgent::Codex => "codex",
            TeamAgent::Claude => "claude",
            TeamAgent::Argus => "argus",
        }
    }

    fn of(provider: ProviderId, mode: Mode) -> Option<TeamAgent> {
        match provider {
            ProviderId::Codex => Some(TeamAgent::Codex),
            ProviderId::Claude => Some(TeamAgent::Claude),
            ProviderId::Openai | ProviderId::Anthropic => (mode == Mode::Work).then_some(TeamAgent::Argus),
        }
    }
}

/// A task of an issue's plan by its place in the list, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeamTask {
    pub n: usize,
    pub of: usize,
}

/// The run an event is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamRun {
    pub project_id: String,
    pub issue_number: i64,
    /// The branch of the issue's worktree; empty while it has none.
    pub branch: String,
    /// `None` for a model that is asked over an API: it reads and changes nothing.
    pub agent: Option<TeamAgent>,
    /// The one task of the plan the run does, when the plan is worked task by task.
    pub task: Option<TeamTask>,
}

/// What happened on the board that a team may want to know. Nothing of it is
/// text a model wrote, but [`TeamEvent::RunEnded::note`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamEvent {
    /// A model was started on an issue.
    RunStarted { run: TeamRun },
    /// A run that did one task of the plan ended well, and the task has its
    /// mark. `run.task` is the task where it stands in the list now.
    TaskDone {
        run: TeamRun,
        /// How many files of the worktree differ from its last commit.
        files: usize,
    },
    /// A run is over. It comes after the [`TeamEvent::TaskDone`] of the same run
    /// and before the start of the next task.
    RunEnded {
        run: TeamRun,
        /// How many files of the worktree differ from its last commit; 0 for a run
        /// that only reads, and for one that was stopped, where nobody looks.
        files: usize,
        /// It ended by itself and without an error.
        ok: bool,
        /// What the agent wrote for the teammates: the words behind
        /// [`FOR_THE_TEAM`] in the last paragraph of its last answer, at most
        /// [`TEAM_NOTE_MAX`] characters. `None` without such a paragraph, and for
        /// a run that did not end well. A model wrote it: it is for the user to
        /// read and to send, not to be sent as it is.
        note: Option<String>,
    },
}

/// The branch an issue's work is on: the one of its worktree.
pub(crate) fn branch_of(issue: &Issue) -> String {
    match issue.worktree {
        Some(_) => issue.branch.clone(),
        None => String::new(),
    }
}

/// What a run on `issue` by `provider` is for the team; `task`: the place of the
/// one task it does, from 0.
pub(crate) fn run_of(issue: &Issue, provider: ProviderId, mode: Mode, task: Option<usize>) -> TeamRun {
    TeamRun {
        project_id: issue.works_in().to_string(),
        issue_number: issue.number,
        branch: branch_of(issue),
        agent: TeamAgent::of(provider, mode),
        task: task.map(|place| TeamTask {
            n: place + 1,
            of: issue.tasks.len(),
        }),
    }
}

/// Ask the host what the team has for the next turn of `issue`, whose
/// conversation is `talk`. A block without text for the model, or with more of
/// it than a turn takes, is none.
pub(crate) fn block(host: &dyn Host, issue: &Issue, talk: &Talk) -> Option<TeamBlock> {
    let ask = TeamAsk {
        project_id: issue.works_in().to_string(),
        issue_id: issue.id.clone(),
        issue_number: issue.number,
        branch: branch_of(issue),
        last_seq: talk.team_told(),
    };
    let block = host.team_block(&ask)?;
    let sent = block.sent.trim();
    let length = sent.chars().count();
    if length == 0 {
        return None;
    }
    if length > TEAM_MAX {
        eprintln!(
            "argus: issue {}: what the team has for it is {length} characters long and was left out",
            issue.id
        );
        return None;
    }
    Some(TeamBlock {
        sent: sent.to_string(),
        text: block.text.trim().chars().take(TEAM_MAX).collect(),
        ..block
    })
}

/// The note for the team in `answer`: its last paragraph, when that begins with
/// [`FOR_THE_TEAM`], without those words. The marks of bold or slanted type
/// around the words are allowed for, as a model likes to set them.
pub(crate) fn note_in(answer: &str) -> Option<String> {
    let mut last: Vec<&str> = Vec::new();
    for line in answer.lines().rev() {
        match (line.trim().is_empty(), last.is_empty()) {
            (true, true) => continue,
            (true, false) => break,
            (false, _) => last.push(line),
        }
    }
    last.reverse();
    let paragraph = last.join("\n");
    let marks = ['*', '_'];
    let words = paragraph.trim().trim_start_matches(marks).strip_prefix(FOR_THE_TEAM)?;
    let words = words.trim_start_matches(marks).trim();
    let note: String = words.chars().take(TEAM_NOTE_MAX).collect();
    Some(note.trim_end().to_string()).filter(|note| !note.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_is_the_last_paragraph_that_begins_with_the_words() {
        let note = |answer: &str| note_in(answer);
        assert_eq!(
            note("Done.\n\nFor the team: I moved the price rule to cart.rs.\n").as_deref(),
            Some("I moved the price rule to cart.rs.")
        );
        // Several lines of one paragraph, and blank lines behind it.
        assert_eq!(
            note("Done.\n\n  For the team:\nUse `total()` now.\nThe old one is gone.\n\n \n").as_deref(),
            Some("Use `total()` now.\nThe old one is gone.")
        );
        assert_eq!(note("For the team: all of it").as_deref(), Some("all of it"));
        assert_eq!(
            note("x\r\n\r\nFor the team: with other line ends\r\n").as_deref(),
            Some("with other line ends")
        );
        assert_eq!(note("x\n\n**For the team:** in bold").as_deref(), Some("in bold"));
        assert_eq!(note("x\n\n_For the team:_ slanted").as_deref(), Some("slanted"));
        // One in the middle is none, nor one inside a paragraph, nor other words.
        assert_eq!(note("For the team: first.\n\nAnd then the summary."), None);
        assert_eq!(note("Summary.\nFor the team: not a paragraph of its own"), None);
        assert_eq!(note("Done.\n\nFor the team:"), None);
        assert_eq!(note("Done.\n\nFor the team:  \n"), None);
        assert_eq!(note("Done.\n\nfor the team: in small letters"), None);
        assert_eq!(note("Done.\n\nFor the teams: x"), None);
        assert_eq!(note("Done.\n\n- For the team: in a list"), None);
        assert_eq!(note(""), None);
        let long = format!("For the team: {}", "é".repeat(TEAM_NOTE_MAX + 50));
        assert_eq!(note(&long).unwrap().chars().count(), TEAM_NOTE_MAX);
    }

    #[test]
    fn an_agent_is_who_can_change_files() {
        let id = |provider, mode| TeamAgent::of(provider, mode).map(TeamAgent::id);
        for mode in [Mode::Discuss, Mode::Work] {
            assert_eq!(id(ProviderId::Codex, mode), Some("codex"));
            assert_eq!(id(ProviderId::Claude, mode), Some("claude"));
        }
        for api in [ProviderId::Openai, ProviderId::Anthropic] {
            assert_eq!((id(api, Mode::Discuss), id(api, Mode::Work)), (None, Some("argus")));
        }
    }
}
