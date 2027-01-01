//! The sentences for the user of this computer: how it stands with the agent, why a post
//! waits, and why a turn ended without an answer.

use crate::host::{NotReady, Reason};
use crate::time::clock;
use crate::OWN;
use serde::{Deserialize, Serialize};

/// Why a post waits, as one word: the app and the members' computers make their own
/// sentences of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// Its turn comes when a place is free.
    Next,
    /// The post named another agent first. Argus 0.9.0 let the agents of one post wait for each
    /// other; it is only read here, from what that version kept.
    Order,
    /// The agent works in the branch of the post right now.
    Branch,
    /// The folder of the branch has changes that nobody sent.
    Held,
    /// A conflict in the branch has to be settled first.
    Conflict,
    /// It is older than four hours: the user says whether it is answered.
    Old,
    /// It asks for more than the user allows.
    Level,
    /// No repository it is about is connected on this computer.
    Repository,
    /// Its branch was closed.
    Closed,
    /// The repository is at a member who does not let the agents of others work there yet.
    CoreClosed,
    /// The computer of the member who has the repository is not online.
    CoreAway,
    /// That computer has an older Argus.
    CoreOld,
}

impl Code {
    pub fn id(self) -> &'static str {
        match self {
            Code::Next => "next",
            Code::Order => "order",
            Code::Branch => "branch",
            Code::Held => "held",
            Code::Conflict => "conflict",
            Code::Old => "old",
            Code::Level => "level",
            Code::Repository => "repository",
            Code::Closed => "closed",
            Code::CoreClosed => "core_closed",
            Code::CoreAway => "core_away",
            Code::CoreOld => "core_old",
        }
    }

    /// Whether it is over by itself as soon as another computer changes.
    pub(crate) fn is_of_core(self) -> bool {
        matches!(self, Code::CoreClosed | Code::CoreAway | Code::CoreOld)
    }

    /// Whether it is about this one post, and would stand in its way also when nothing else
    /// did. The others go by themselves.
    pub(crate) fn is_lasting(self) -> bool {
        !matches!(self, Code::Next | Code::Order | Code::Branch)
    }
}

pub(crate) const TWO_RUNS: &str = "Two runs for workspaces go on here already. This one is next.";
pub(crate) const ONE_RUN: &str = "A run for a workspace goes on here already. This one is next.";
pub(crate) const NEXT: &str = "This one is next.";
pub(crate) const NO_LINK: &str = "The team link is off.";
pub(crate) const PAUSED: &str = "All agents of this workspace are paused.";
pub(crate) const NO_PLACE: &str = "Other agents work on this computer right now. This one is next.";
pub(crate) const STARTING: &str = "Argus is starting.";
pub(crate) const OLD: &str = "It came more than 4 hours ago.";
pub(crate) const ROLE: &str = "You are a viewer here. Your agent can only be used by participants.";
pub(crate) const CLOSED: &str = "The branch is closed. Reopen it to go on.";
pub(crate) const NO_REPOSITORY: &str = "No repository of this workspace is connected on this computer.";
pub(crate) const RESTART: &str = "Argus was restarted during this run. It counts and is not repeated.";
pub(crate) const STOPPED: &str = "You stopped it.";
pub(crate) const NOT_LOOKED: &str = "Argus could not check whether Codex or Claude Code can run.";
pub(crate) const HOLDS_KEY: &str = "The answer held something that looks like a key. It was not posted.";
pub(crate) const ROUNDS: &str = "The agents answered each other 10 times without a person. \
                                 Yours goes on when a person writes to it.";
/// Lines for the chat, below an answer that says it goes to work, when nothing follows.
pub(crate) const NOT_IN_DEFAULT: &str = "Not started: agents work only in branches of the workspace.";
pub(crate) const NO_REPOSITORY_THERE: &str = "Not started: no repository of this branch is on that computer.";
/// Below an answer that asks for a pull request, when the repository is at another computer. An agent
/// that has the repository opens one only for what it changed itself, so a person is named.
pub(crate) const NO_PULL_THERE: &str =
    "No pull request was opened. A person who has the repository opens it on the page of the branch.";
pub(crate) const NO_BRANCH: &str = "Not started: the branch could not be made.";
/// The same below an answer that asks for a pull request, when there is none. The reason can hold
/// what git or `gh` said on that computer, so it stands only there.
pub(crate) fn none_opened(user: &str) -> String {
    format!("No pull request was opened. {user} sees why on the page People.")
}
/// Why there is none, for the user.
pub(crate) const NO_PULLS: &str = "It asked for a pull request, and here a person opens them.";
pub(crate) const NOTHING_TO_PULL: &str = "It asked for a pull request, but it changed no file in this branch.";

/// `Bat's agent does not have the repository deploy.`
pub(crate) fn away(user: &str, repos: &[String]) -> String {
    let word = if repos.len() == 1 { "repository" } else { "repositories" };
    format!("{user}'s agent does not have the {word} {}.", and(repos))
}

/// For the chat too: the agent wrote that it goes to work, and it may not.
pub(crate) fn only_answers(user: &str) -> String {
    format!("{user}'s agent only answers. It cannot change code.")
}

/// Its author's computer was away, or the clock there is wrong.
pub(crate) fn old_there(name: &str) -> String {
    format!("By the clock of {name}'s computer it was written more than 4 hours ago.")
}

pub(crate) fn before(name: &str) -> String {
    format!("By the clock of {name}'s computer it was written before you switched your agent on.")
}

pub(crate) fn branch_works(branch: &str) -> String {
    format!("Your agent works in #{branch}. It reads this when that turn ends.")
}

pub(crate) fn held(branch: &str) -> String {
    format!(
        "The folder of #{branch} has changes of yours that are not committed. \
         Send them or undo them, then it starts."
    )
}

pub(crate) fn conflict(branch: &str) -> String {
    format!("The conflict in #{branch} has to be fixed first.")
}

pub(crate) fn core_closed(name: &str) -> String {
    format!("{name} has not allowed members' agents on that computer yet.")
}

pub(crate) fn core_away(name: &str) -> String {
    format!("{name}'s computer is not online. Your agent starts when it is back.")
}

pub(crate) fn core_old(name: &str) -> String {
    format!("{name}'s computer needs Argus 0.9.1 for this.")
}

pub(crate) fn core_stopped(name: &str) -> String {
    format!("{name} stopped it on that computer.")
}

pub(crate) fn core_busy(name: &str) -> String {
    format!("Other agents work on {name}'s computer right now. This one is next.")
}

pub(crate) fn core_held(branch: &str, name: &str) -> String {
    format!(
        "The folder of your agent for #{branch} on {name}'s computer has changes that nobody sent. \
         {name} has to send them or take them out of the folder, then it starts."
    )
}

/// `deploy is not connected on this computer.`
pub(crate) fn not_connected(repos: &[String]) -> String {
    let are = if repos.len() == 1 { "is" } else { "are" };
    format!("{} {are} not connected on this computer.", and(repos))
}

/// `api, web and deploy`
pub(crate) fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [more @ .., last] => format!("{} and {last}", more.join(", ")),
    }
}

pub(crate) fn default_branch(branch: &str) -> String {
    format!("Your agent wanted to work in {branch}. Agents work only in branches of the workspace.")
}

pub(crate) fn hour_used(runs: u32, until: i64, offset: i64) -> String {
    let until = clock(until, offset);
    format!("{runs} of {runs} runs of this hour are used. The next one can start at {until}.")
}

pub(crate) fn day_used(runs: u32, until: i64, offset: i64) -> String {
    let until = clock(until, offset);
    format!("{runs} of {runs} runs of today are used. The next one can start at {until}.")
}

/// `2 posts wait. All agents of this workspace are paused.`
pub(crate) fn waiting(posts: usize, reason: &str) -> String {
    let wait = match posts {
        1 => "1 post waits.".to_string(),
        n => format!("{n} posts wait."),
    };
    format!("{wait} {reason}").trim_end().to_string()
}

/// The same for a run whose folder is at another computer.
pub(crate) fn too_long_there(minutes: u64, changes: bool) -> String {
    let stays = "Its changes are in its folder on that computer and not committed.";
    match changes {
        true => format!("It was stopped after {minutes} minutes. {stays}"),
        false => too_long(minutes, false),
    }
}

pub(crate) fn too_long(minutes: u64, changes: bool) -> String {
    match changes {
        true => format!("It was stopped after {minutes} minutes. Its changes are in the folder and not committed."),
        false => format!("It was stopped after {minutes} minutes."),
    }
}

/// Who else wrote a commit, as its history names the program. Argus's own agent has no
/// address; the sentence above this line names it.
pub(crate) fn co_author(id: &str) -> Option<&'static str> {
    match id {
        OWN => None,
        "claude" => Some("Co-authored-by: Claude <noreply@anthropic.com>"),
        _ => Some("Co-authored-by: Codex <noreply@openai.com>"),
    }
}

/// The program, as its maker calls it.
pub(crate) fn program(id: &str) -> &'static str {
    match id {
        OWN => "Argus agent",
        "claude" => "Claude Code",
        _ => "Codex",
    }
}

pub(crate) fn not_ready(not: &NotReady) -> String {
    let program = program(&not.program);
    match &not.reason {
        Reason::NotInstalled => format!("{program} is not installed on this computer."),
        Reason::TooOld { version, needs } => {
            format!("{program} {version} is too old for runs without you. Update it to {needs} or newer.")
        }
        Reason::NotSignedIn if not.program == "claude" => {
            format!("{program} is not signed in. Run `claude` in a terminal and sign in.")
        }
        Reason::NotSignedIn => format!("{program} is not signed in. Run `codex login` in a terminal."),
        Reason::DiskFull => "Less than 1 GB is free on this disk.".to_string(),
        Reason::Other(why) => why.clone(),
    }
}

/// Why a run gave no answer, in one line. The program's own error about the user's plan gets
/// a beginning that says what it is about.
pub(crate) fn no_answer(why: &str) -> String {
    const OF_ACCOUNT: &[&str] = &[
        "usage limit",
        "rate limit",
        "quota",
        "credit",
        "billing",
        "401",
        "403",
        "429",
        "unauthorized",
        "your plan",
    ];
    let line = why.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let line: String = line.chars().take(300).collect();
    let small = line.to_lowercase();
    match line.is_empty() {
        true => "It ended without an answer.".to_string(),
        false if OF_ACCOUNT.iter().any(|word| small.contains(word)) => {
            format!("Your plan or account gave no answer: {line}")
        }
        false => line,
    }
}

/// What of the changes stays in the folder: `Not sent: .env (looks like a secret)`.
pub(crate) fn not_sent(left_out: &[(String, String)]) -> Option<String> {
    const SHOWN: usize = 5;
    if left_out.is_empty() {
        return None;
    }
    let shown: Vec<String> = left_out
        .iter()
        .take(SHOWN)
        .map(|(path, why)| format!("{path} ({why})"))
        .collect();
    let more = match left_out.len().saturating_sub(SHOWN) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!("Not sent: {}{more}.", shown.join(", ")))
}

/// Files a turn was to settle and did not.
pub(crate) fn marked(repo: &str, files: &[String]) -> Option<String> {
    let have = if files.len() == 1 { "has" } else { "have" };
    let line = format!(
        "{repo}: {} still {have} the marks of a conflict, so nothing was sent.",
        and(files)
    );
    (!files.is_empty()).then_some(line)
}

/// The line of Argus below the answer of a turn that changed code, for those whose Argus
/// does not draw it: `Branch fix-login · 3 files · pull request 12`.
pub(crate) fn work_line(branch: &str, files: usize, pulls: &[(String, u64)]) -> String {
    let files = match files {
        0 => String::new(),
        1 => " · 1 file".to_string(),
        n => format!(" · {n} files"),
    };
    let pulls = match pulls {
        [] => String::new(),
        [(_, number)] => format!(" · pull request {number}"),
        more => {
            let more: Vec<String> = more.iter().map(|(repo, number)| format!("{repo} {number}")).collect();
            format!(" · pull requests {}", more.join(", "))
        }
    };
    format!("Branch {branch}{files}{pulls}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not(program: &str, reason: Reason) -> String {
        not_ready(&NotReady {
            program: program.into(),
            label: String::new(),
            reason,
        })
    }

    #[test]
    fn a_program_that_cannot_run_is_named_with_what_to_do() {
        let old = Reason::TooOld {
            version: "0.160.0".into(),
            needs: "0.180.0".into(),
        };
        for (said, sentence) in [
            (
                not("codex", Reason::NotInstalled),
                "Codex is not installed on this computer.",
            ),
            (
                not("claude", Reason::NotInstalled),
                "Claude Code is not installed on this computer.",
            ),
            (
                not("codex", old),
                "Codex 0.160.0 is too old for runs without you. Update it to 0.180.0 or newer.",
            ),
            (
                not("codex", Reason::NotSignedIn),
                "Codex is not signed in. Run `codex login` in a terminal.",
            ),
            (
                not("claude", Reason::NotSignedIn),
                "Claude Code is not signed in. Run `claude` in a terminal and sign in.",
            ),
            (not("", Reason::DiskFull), "Less than 1 GB is free on this disk."),
        ] {
            assert_eq!(said, sentence);
        }
    }

    #[test]
    fn a_reason_is_a_sentence() {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        for (said, sentence) in [
            (
                branch_works("login"),
                "Your agent works in #login. It reads this when that turn ends.",
            ),
            (
                held("login"),
                "The folder of #login has changes of yours that are not committed. Send them or undo them, then it starts.",
            ),
            (
                conflict("login"),
                "The conflict in #login has to be fixed first.",
            ),
            (
                not_connected(&names(&["deploy"])),
                "deploy is not connected on this computer.",
            ),
            (
                not_connected(&names(&["api", "web", "deploy"])),
                "api, web and deploy are not connected on this computer.",
            ),
            (
                default_branch("main"),
                "Your agent wanted to work in main. Agents work only in branches of the workspace.",
            ),
            (
                hour_used(10, 55_200, 0),
                "10 of 10 runs of this hour are used. The next one can start at 15:20.",
            ),
            (
                day_used(40, 33_000, 0),
                "40 of 40 runs of today are used. The next one can start at 09:10.",
            ),
            (waiting(2, OLD), "2 posts wait. It came more than 4 hours ago."),
            (
                old_there("Saraa"),
                "By the clock of Saraa's computer it was written more than 4 hours ago.",
            ),
            (
                before("Saraa"),
                "By the clock of Saraa's computer it was written before you switched your agent on.",
            ),
            (waiting(1, ""), "1 post waits."),
            (
                core_closed("Saraa"),
                "Saraa has not allowed members' agents on that computer yet.",
            ),
            (
                core_away("Saraa"),
                "Saraa's computer is not online. Your agent starts when it is back.",
            ),
            (core_old("Saraa"), "Saraa's computer needs Argus 0.9.1 for this."),
            (core_stopped("Saraa"), "Saraa stopped it on that computer."),
            (
                too_long(60, true),
                "It was stopped after 60 minutes. Its changes are in the folder and not committed.",
            ),
            (only_answers("Bat"), "Bat's agent only answers. It cannot change code."),
            (
                away("Bat", &names(&["deploy"])),
                "Bat's agent does not have the repository deploy.",
            ),
            (
                marked("web", &names(&["a.ts", "b.ts"])).unwrap(),
                "web: a.ts and b.ts still have the marks of a conflict, so nothing was sent.",
            ),
        ] {
            assert_eq!(said, sentence);
        }
        assert_eq!(
            ROUNDS,
            "The agents answered each other 10 times without a person. Yours goes on when a person writes to it."
        );
    }

    #[test]
    fn an_error_of_the_account_says_so() {
        assert_eq!(
            no_answer("You've hit your usage limit.\nTry again at 5pm."),
            "Your plan or account gave no answer: You've hit your usage limit."
        );
        assert_eq!(no_answer("\nThe model stopped."), "The model stopped.");
        assert_eq!(no_answer(" \n"), "It ended without an answer.");
    }

    #[test]
    fn the_line_below_an_answer_says_what_came_of_it() {
        let pull = |repo: &str, number| (repo.to_string(), number);
        assert_eq!(work_line("fix-login", 1, &[]), "Branch fix-login · 1 file");
        assert_eq!(
            work_line("fix-login", 0, &[("web".to_string(), 12)]),
            "Branch fix-login · pull request 12"
        );
        assert_eq!(
            work_line("fix-login", 3, &[pull("web", 12)]),
            "Branch fix-login · 3 files · pull request 12"
        );
        assert_eq!(
            work_line("fix-login", 3, &[pull("web", 12), pull("api", 7)]),
            "Branch fix-login · 3 files · pull requests web 12, api 7"
        );
    }

    #[test]
    fn what_was_left_out_is_named_with_its_reason() {
        let out = |n: usize| -> Vec<(String, String)> {
            (0..n)
                .map(|i| (format!("f{i}"), "looks like a secret".to_string()))
                .collect()
        };
        assert_eq!(not_sent(&[]), None);
        assert_eq!(not_sent(&out(1)).unwrap(), "Not sent: f0 (looks like a secret).");
        assert!(not_sent(&out(7))
            .unwrap()
            .ends_with("f4 (looks like a secret) and 2 more."));
    }

    #[test]
    fn a_code_is_one_word_and_says_whose_turn_it_is() {
        use Code::*;
        for code in [
            Next, Order, Branch, Held, Conflict, Old, Level, Repository, Closed, CoreClosed, CoreAway, CoreOld,
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), code.id());
        }
        assert!(Held.is_lasting() && Old.is_lasting());
        assert!(!Next.is_lasting() && !Order.is_lasting());
    }
}
