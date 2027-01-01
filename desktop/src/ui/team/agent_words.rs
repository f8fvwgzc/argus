//! What the pages say about agents, worked out from the answers of the engine. Nothing here
//! draws.
//!
//! An agent is called after its owner: "Saraa's agent", "Your agent". What the owner alone sees
//! (why the own agent cannot run) is said about the own one only; about others the engine tells
//! a state, a branch and a time.

use super::branches::words::{listed, sentence};
use super::core_words;
use super::words::{Local, moment};
use crate::api::team::{self, Member, Post, Workspace, unix_of};
use crate::api::workspace::{MyAgent, Repo, Turn, TurnNow, Who, agent, elsewhere, level, waits};
use crate::ui::widgets::DotState;

/// How long a post waits for an agent whose computer is away, in seconds.
pub const WAITS: i64 = 4 * 3_600;
/// After this long without an answer nothing more is known of an agent that is ready.
const SOON: i64 = 180;
/// How many status rows stand under the posts; the others are counted.
const ROWS: usize = 4;
/// From this version on ([`Member::version`]) an agent works on the computer of another member
/// when its own does not have the repository.
const AT_A_MEMBER: i64 = 3;
/// What the engine says of a run that this person stopped.
const STOPPED: &str = "You stopped it.";

/// The four things an agent may do by itself when somebody asks it, in the order they add up:
/// the word of the engine, its name, and what it means.
pub const LEVELS: [(&str, &str, &str); 4] = [
    (level::OFF, "Off", "Your agent does nothing for this workspace."),
    (
        level::ANSWERS,
        "Answers",
        "It reads the repositories you connected, also what you have not committed yet, and answers in the chat when \
         somebody names it.",
    ),
    (
        level::CHANGES,
        "Changes code",
        "It also changes code in branches of this workspace, in folders Argus makes for that. Argus commits its \
         changes and sends them to the members.",
    ),
    (
        level::PULLS,
        "Opens pull requests",
        "Argus also pushes such a branch and opens a pull request with your GitHub sign-in. A person merges it.",
    ),
];

/// What a level means. `there`: no repository is connected here, and the agent works on the
/// computer of this member.
pub fn level_text(at: usize, there: Option<&str>) -> String {
    let (word, _, text) = LEVELS[at];
    let Some(name) = there else { return text.into() };
    match word {
        level::ANSWERS => {
            format!("It reads the code on {name}'s computer, and answers in the chat when somebody names it.")
        }
        level::CHANGES => format!(
            "It also changes code in branches of this workspace, in folders of its own on {name}'s computer. Argus \
             commits its changes there and sends them to the members."
        ),
        level::PULLS => format!(
            "It also opens pull requests for repositories that are connected here. For those on {name}'s computer, a \
             person there opens them."
        ),
        _ => text.into(),
    }
}

/// A name to speak of a member with.
pub fn person(name: &str) -> &str {
    match name.trim() {
        "" => "Someone",
        name => name,
    }
}

/// "Saraa's agent", "Your agent".
pub fn agent_of(member: &Member) -> String {
    match member.me {
        true => "Your agent".into(),
        false => format!("{}'s agent", person(&member.name)),
    }
}

/// The Argus of this member is 0.8.0, which knows no agents in a workspace: there is nothing its
/// owner could switch on.
pub fn is_earlier(member: &Member) -> bool {
    member.version == 1 && !member.me
}

/// What is said of the agent of such a member, in the place of "off".
pub fn earlier_words(member: &Member) -> String {
    format!(
        "{} has Argus 0.8.0: no agent answers there until it is updated.",
        person(&member.name)
    )
}

/// The program behind an agent, as it is written: "Codex", "Claude Code", "Argus agent".
pub fn program(by: &str) -> &str {
    match by {
        "codex" => "Codex",
        "claude" => "Claude Code",
        "argus" => "Argus agent",
        other => other,
    }
}

/// `#fix-login`, for the id of a branch the workspace has.
pub fn branch_name(workspace: &Workspace, id: Option<&str>) -> Option<String> {
    let branch = workspace.branch(id?)?;
    Some(format!("#{}", branch.name))
}

/// "deploy is not connected on Tomo's computer.", when a branch is in no repository that the agent
/// of this member can work on: no run of it starts there. `None`: it has one of them, here or on
/// the computer of another member, or the branch or its repositories are not known here.
pub fn has_none_of(member: &Member, workspace: &Workspace, branch: Option<&str>) -> Option<String> {
    let branch = workspace.branch(branch?)?;
    let of = |id: &str| workspace.repos.iter().find(|repo| repo.id == id);
    let repos: Vec<_> = branch.repos.iter().filter_map(|repo| of(&repo.repo)).collect();
    let there = |repo: &Repo| match member.me {
        true => repo
            .elsewhere
            .as_ref()
            .is_some_and(|there| there.state == elsewhere::OPEN),
        // Whether the computer that has it lets the agent in is told by the state of the agent.
        false => member.version >= AT_A_MEMBER && !repo.here.is_empty(),
    };
    let has = |repo: &&Repo| match member.me {
        true => repo.project_id.is_some() || there(repo),
        false => repo.here.contains(&member.id) || there(repo),
    };
    if repos.is_empty() || repos.iter().any(has) {
        return None;
    }
    let closed = |repo: &&Repo| Some(core_words::place(repo.elsewhere.as_ref()?, true));
    if let Some(why) = repos.iter().find_map(closed).filter(|_| member.me) {
        return Some(why);
    }
    let names: Vec<String> = repos.iter().map(|repo| repo.name.clone()).collect();
    let are = if names.len() == 1 { "is" } else { "are" };
    let place = match member.me {
        true => "this computer".to_string(),
        false => format!("{}'s computer", person(&member.name)),
    };
    Some(format!("{} {are} not connected on {place}.", listed(&names)))
}

/// How long something goes on: "14 s", "2 min", "1 h 5 min".
pub fn lasts(seconds: i64) -> String {
    match seconds.max(0) {
        s @ 0..=59 => format!("{s} s"),
        s @ 60..=3_599 => format!("{} min", s / 60),
        s if s % 3_600 < 60 => format!("{} h", s / 3_600),
        s => format!("{} h {} min", s / 3_600, s % 3_600 / 60),
    }
}

/// The same for something that goes on now: under a minute nobody counts.
fn since(at: Option<&str>, now: i64) -> Option<String> {
    let seconds = now - unix_of(at?)?;
    (seconds >= 60).then(|| lasts(seconds))
}

/// The words of a level beside "agent": "answers", "changes code", "opens pull requests".
pub fn may(level: &str) -> &'static str {
    match level {
        level::ANSWERS => "answers",
        level::CHANGES => "changes code",
        level::PULLS => "opens pull requests",
        level::OFF | "" => "off",
        // A level of a later engine: it is on, and this version cannot say more.
        _ => "is on",
    }
}

// ------------------------------------------------------------------------------------------
// The own agent
// ------------------------------------------------------------------------------------------

/// The button of the own agent over every page: its words, the dot in front of them, and
/// whether it waits for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub text: &'static str,
    pub dot: Option<DotState>,
    /// Nothing happens before the owner did something.
    pub asks: bool,
}

pub fn label(chosen: bool, may_do: &str, state: &str) -> Label {
    let plain = |text: &'static str| Label {
        text,
        dot: None,
        asks: false,
    };
    if !chosen || matches!(may_do, level::OFF | "") {
        return plain("Turn on my agent");
    }
    match state {
        agent::WORKING => Label {
            dot: Some(DotState::Working),
            ..plain("My agent works")
        },
        agent::NOT_READY => Label {
            dot: Some(DotState::NeedsYou),
            asks: true,
            ..plain("My agent cannot run")
        },
        agent::WAITING => plain("My agent waits"),
        agent::LIMIT => plain("My agent is at its limit"),
        _ => plain(match may_do {
            level::ANSWERS => "My agent: answers",
            level::CHANGES => "My agent: changes code",
            level::PULLS => "My agent: opens pull requests",
            _ => "My agent is on",
        }),
    }
}

/// The names of the people who asked for a run: "Saraa", "Saraa and Tomo's agent".
fn askers(asked: &[Who]) -> String {
    let name = |who: &Who| match who.agent {
        true => format!("{}'s agent", person(&who.name)),
        false => person(&who.name).to_string(),
    };
    match asked {
        [] => "somebody".into(),
        [one] => name(one),
        [one, two] => format!("{} and {}", name(one), name(two)),
        [one, rest @ ..] => format!("{} and {} others", name(one), rest.len()),
    }
}

fn turn_words(turn: &TurnNow, workspace: &Workspace, now: i64, local: Local) -> String {
    let branch = branch_name(workspace, turn.branch.as_deref());
    let names: Vec<&str> = turn.repos.iter().map(|id| workspace.repo_name(id)).collect();
    let place = match (&branch, names.is_empty()) {
        (Some(branch), false) => format!("{branch} ({})", names.join(", ")),
        (Some(branch), true) => branch.clone(),
        (None, _) => String::new(),
    };
    let at = unix_of(&turn.started_at).and_then(|at| moment(at, now, local));
    let at = at
        .map(|at| format!(", since {}", at.trim_start_matches("at ")))
        .unwrap_or_default();
    let there = turn.there.as_ref().map(|there| person(&there.name));
    let at = match there {
        Some(name) => format!(" on {name}'s computer{at}"),
        None => at,
    };
    match (turn.kind.as_str(), place.is_empty()) {
        ("settle", false) => format!("Fixes a conflict in {place}{at}."),
        ("work", false) => format!("Works in {place} for {}{at}.", askers(&turn.asked_by)),
        ("work", true) => format!("Works for {}{at}.", askers(&turn.asked_by)),
        _ => format!("Answers {}{at}.", askers(&turn.asked_by)),
    }
}

/// How the own agent stands, in one line. `handle`: what one writes to reach it.
pub fn my_state(mine: &MyAgent, workspace: &Workspace, now: i64, local: Local) -> String {
    // What the engine says about it is a finished sentence.
    let why = mine.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
    let why = why.map(|why| core_words::why_not(why, workspace));
    let why = why.as_deref();
    let handle = workspace
        .own()
        .and_then(|me| me.agent.as_ref())
        .map(|agent| agent.handle.clone());
    let handle = handle.filter(|handle| !handle.is_empty());
    match mine.state.as_str() {
        _ if !mine.is_on() => "Off.".into(),
        agent::WORKING => match &mine.turn {
            Some(turn) => turn_words(turn, workspace, now, local),
            None => "Works.".into(),
        },
        // The engine's sentence begins with how many posts wait.
        agent::WAITING if why.is_some() => why.unwrap_or_default().into(),
        agent::WAITING => {
            let posts = match mine.waiting.len() {
                0 => String::new(),
                1 => "1 post waits. ".into(),
                n => format!("{n} posts wait. "),
            };
            let first = mine.waiting.first().map(|waiting| waiting.why.trim());
            let first = first.filter(|why| !why.is_empty());
            let first = first.map(|why| core_words::why_not(why, workspace));
            format!("{posts}{}", first.as_deref().unwrap_or("It goes on by itself."))
        }
        agent::PAUSED => match &workspace.agents_paused {
            Some(paused) if workspace.own().is_some_and(|me| me.id == paused.by) => {
                "You paused all agents of this workspace.".into()
            }
            Some(paused) => {
                let by = person(&paused.name);
                format!("All agents of this workspace are paused by {by}.")
            }
            None => "Paused. Nothing starts.".into(),
        },
        agent::LIMIT | agent::ROUNDS if why.is_some() => why.unwrap_or_default().into(),
        agent::LIMIT => {
            let hour = mine.per_hour > 0 && mine.hour >= mine.per_hour;
            let used = match hour {
                true => format!("{} of {} runs of this hour are used.", mine.hour, mine.per_hour),
                false => format!("{} of {} runs of today are used.", mine.today, mine.per_day),
            };
            let until = mine
                .until
                .as_deref()
                .and_then(unix_of)
                .and_then(|at| moment(at, now, local));
            match until {
                Some(until) => format!("{used} The next one can start {until}."),
                None => used,
            }
        }
        agent::ROUNDS => {
            "The agents answered each other 10 times without a person. Yours goes on when a person writes to it.".into()
        }
        agent::NOT_READY => match why {
            Some(why) => core_words::why_not(why, workspace),
            None => "It cannot run on this computer now.".into(),
        },
        _ => match handle {
            Some(handle) => format!("Ready. It starts when somebody writes @{handle} or @agents."),
            None => "Ready. It starts when somebody asks it in the chat.".into(),
        },
    }
}

/// "3 of 10 runs this hour, 12 of 40 today".
pub fn runs(mine: &MyAgent) -> String {
    format!(
        "{} of {} runs this hour, {} of {} today",
        mine.hour, mine.per_hour, mine.today, mine.per_day
    )
}

/// What one of its last runs did: "answered Saraa · 14 s", "changed 3 files in #fix-login · 4 min".
pub fn turn_line(turn: &Turn, workspace: &Workspace) -> String {
    let branch = branch_name(workspace, turn.branch.as_deref());
    let place = branch.map(|branch| format!(" in {branch}")).unwrap_or_default();
    let took = lasts(turn.seconds);
    let why = turn.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
    // Also a run that ended well can have left something undone: a pull request it asked for.
    let undone = why.map(|why| format!(" · {why}")).unwrap_or_default();
    match turn.state.as_str() {
        "working" => format!("works{place} for {}", askers(&turn.asked_by)),
        // Nobody asked for it: it starts when the own changes do not fit.
        "worked" if turn.kind == "settle" => format!("fixed a conflict{place} · {took}{undone}"),
        "worked" if turn.files > 0 => format!("changed {}{place} · {took}{undone}", super::words::files(turn.files)),
        "worked" => format!("worked{place} · {took}{undone}"),
        "nothing" if turn.kind != "settle" => format!("had nothing to add for {} · {took}", askers(&turn.asked_by)),
        // Who pressed Stop knows it. Another reason is said, and that the post waits for nobody.
        "stopped" => match why.filter(|why| *why != STOPPED) {
            Some(why) => format!(
                "was stopped{place} after {took} · {} It does not start again by itself.",
                sentence(why)
            ),
            None => format!("was stopped{place} after {took}"),
        },
        // An answer without a settled conflict: it wrote why, or the marks are still there.
        "failed" | "cut" | "answered" | "nothing" if turn.kind == "settle" => match why {
            Some(why) => format!("fixed no conflict{place}: {why}"),
            None => format!("fixed no conflict{place} · {took}"),
        },
        "failed" | "cut" => match why {
            Some(why) => format!("could not finish{place}: {why}"),
            None => format!("could not finish{place} · {took}"),
        },
        _ => format!("answered {} · {took}{undone}", askers(&turn.asked_by)),
    }
}

// ------------------------------------------------------------------------------------------
// The agents of the others
// ------------------------------------------------------------------------------------------

/// The computer of this member does not answer now.
pub fn is_away(member: &Member) -> bool {
    !member.me && member.state != team::presence::ONLINE
}

/// The agent of a member beside its name: the dot and the words.
pub fn beside_name(member: &Member, workspace: &Workspace, now: i64, local: Local) -> Option<(DotState, String)> {
    let told = member.agent.as_ref()?;
    if !told.is_on() {
        return Some((DotState::Idle, "agent off".into()));
    }
    if is_away(member) {
        return Some((DotState::Idle, format!("agent {}", may(&told.level))));
    }
    let until = told
        .until
        .as_deref()
        .and_then(unix_of)
        .and_then(|at| moment(at, now, local));
    Some(match told.state.as_str() {
        agent::WORKING => {
            let on = match branch_name(workspace, told.branch.as_deref()) {
                Some(branch) => format!("agent works on {branch}"),
                None => "agent writes an answer".into(),
            };
            let on = match since(told.since.as_deref(), now) {
                Some(time) => format!("{on} · {time}"),
                None => on,
            };
            (DotState::Working, on)
        }
        agent::WAITING => (DotState::Idle, "agent waits".into()),
        agent::PAUSED => (DotState::Idle, "agent paused".into()),
        agent::LIMIT => (
            DotState::Idle,
            match until {
                Some(until) => format!("agent at its limit, goes on {until}"),
                None => "agent at its limit".into(),
            },
        ),
        // Whether it could run says nothing: nobody can ask it.
        agent::NOT_READY if member.role == team::VIEWER => (DotState::Idle, "a viewer's agent is not used".into()),
        agent::NOT_READY => (
            DotState::Idle,
            match core_words::other_waits_short(told.why.as_deref()) {
                Some(why) => format!("agent {why}"),
                None => "agent cannot run now".into(),
            },
        ),
        _ => (DotState::Idle, format!("agent {}", may(&told.level))),
    })
}

/// What can be done about a status row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Ends the run of the own agent.
    Stop,
    /// The own agent is off: its dialog.
    TurnOn,
    /// Writes to an agent, so that the agents go on; its name behind `@`.
    GoOn(String),
}

/// A row under the posts: an agent that was asked and has not answered yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub dot: DotState,
    pub text: String,
    pub act: Option<Act>,
}

/// The newest post that asked the agent of `member` and that it has not answered.
fn unanswered<'a>(posts: &'a [Post], member: &Member, now: i64) -> Option<&'a Post> {
    let by_it = |post: &Post| post.author.member == member.id && post.author.kind == team::author::AGENT;
    let on = member.agent.as_ref().is_some_and(|agent| agent.is_on());
    let names = |post: &Post| {
        let named = post.mentions.iter();
        // To all agents: those that are off are not meant.
        named
            .clone()
            .any(|m| m.agent && m.member.as_deref() == Some(member.id.as_str()))
            || (on && named.clone().any(|m| m.all))
    };
    let at = posts.iter().rposition(|post| names(post) && !by_it(post))?;
    let asked = &posts[at];
    let old = unix_of(&asked.at).is_none_or(|at| now - at > WAITS);
    let ended = |post: &Post| {
        let told = post.author.kind == team::author::ARGUS && post.kind == team::post::AGENT;
        (by_it(post) || told) && post.author.member == member.id
    };
    let answers = |post: &Post| ended(post) && (post.refs.re.is_empty() || post.refs.re.contains(&asked.id));
    (!old && !posts[at + 1..].iter().any(answers)).then_some(asked)
}

fn status_of(member: &Member, workspace: &Workspace, posts: &[Post], now: i64, local: Local) -> Option<Status> {
    let who = agent_of(member);
    let plain = |text: String| Status {
        dot: DotState::Idle,
        text,
        act: None,
    };
    let told = member.agent.as_ref();
    let state = told.map_or(agent::OFF, |agent| agent.state.as_str());
    if state == agent::WORKING && !is_away(member) {
        let told = told?;
        let on = match branch_name(workspace, told.branch.as_deref()) {
            Some(branch) => format!("{who} is working on {branch}"),
            None => format!("{who} is writing an answer"),
        };
        return Some(Status {
            dot: DotState::Working,
            text: match since(told.since.as_deref(), now) {
                Some(time) => format!("{on} · {time}"),
                None => on,
            },
            act: member.me.then_some(Act::Stop),
        });
    }
    let asked = unanswered(posts, member, now)?;
    let name = person(&member.name);
    if is_earlier(member) {
        return Some(plain(earlier_words(member)));
    }
    // Off or on: its owner's computer refuses the choice, and only the admin changes the role.
    if member.role == team::VIEWER {
        let who = if member.me {
            "You are".into()
        } else {
            format!("{name} is")
        };
        return Some(plain(format!("{who} a viewer here. A viewer's agent is not used.")));
    }
    if !told.is_some_and(|agent| agent.is_on()) {
        return Some(match member.me {
            true => Status {
                act: Some(Act::TurnOn),
                ..plain("Your agent is off.".into())
            },
            false => plain(format!("{who} is off. Only {name} can switch it on.")),
        });
    }
    if workspace.agents_paused.is_some() {
        return Some(plain("All agents are paused. Nothing starts.".into()));
    }
    if is_away(member) {
        return Some(plain(format!(
            "{who} waits: {name}'s computer is away. It starts when that computer is back within 4 hours."
        )));
    }
    let until = told.and_then(|told| told.until.as_deref()).and_then(unix_of);
    let until = until.and_then(|at| moment(at, now, local));
    let word = told.and_then(|told| told.why.as_deref()).unwrap_or_default();
    Some(match state {
        agent::LIMIT => plain(match until {
            Some(until) => format!("{who} is at its limit. It goes on {until}."),
            None => format!("{who} is at its limit. It goes on later."),
        }),
        agent::ROUNDS => Status {
            act: told.map(|told| Act::GoOn(told.handle.clone())),
            ..plain("The agents answered each other 10 times. They go on when a person writes to one of them.".into())
        },
        agent::PAUSED => plain(format!("{who} is paused.")),
        // Another computer has the code: who asked reads here what it waits for.
        agent::NOT_READY | agent::WAITING if member.me && core_words::other_waits(Some(word)).is_some() => {
            plain(format!("Your agent waits. {}", core_words::why_not(word, workspace)))
        }
        agent::NOT_READY if member.me => plain("Your agent cannot run now. The button over the chat says why.".into()),
        agent::NOT_READY => plain(match core_words::other_waits(Some(word)) {
            Some(why) => format!("{who} {why}."),
            None => format!("{who} cannot start on that computer now. {name} sees why."),
        }),
        agent::WAITING => plain(match word {
            word if core_words::other_waits(Some(word)).is_some() => {
                format!("{who} {}.", core_words::other_waits(Some(word)).unwrap_or_default())
            }
            // Only Argus 0.9.0 lets them wait for each other.
            "order" => format!(
                "{who} waits for the agents that were named before it. With Argus 0.9.1 on {} they start at the \
                 same time.",
                match member.me {
                    true => "this computer".to_string(),
                    false => format!("{name}'s computer"),
                }
            ),
            "next" => format!("{who} waits: two runs go on there already. This one is next."),
            waits::HELD | "conflict" => format!("{who} waits: files in its folder have to be looked at first."),
            waits::REPOSITORY => {
                let branch = asked.branches.first().map(|branch| branch.id.as_str());
                let missing = has_none_of(member, workspace, branch);
                let missing = missing.unwrap_or_else(|| match member.me {
                    true => "a repository is not connected on this computer.".into(),
                    false => format!("a repository is not connected on {name}'s computer."),
                });
                format!("{who} waits: {missing}")
            }
            waits::OLD if member.me => {
                format!("{who} does not answer this by itself: the post is too old. Answer now is under People.")
            }
            waits::OLD => {
                format!("{who} does not answer this by itself: the post is too old. {name} can let it answer.")
            }
            waits::LEVEL if member.me => format!("{who} waits: this needs more than you let it do."),
            waits::LEVEL => format!("{who} waits: this needs more than {name} lets it do."),
            "closed" => format!("{who} waits: the branch is closed. Reopen it to go on."),
            "branch" | "" => format!("{who} waits. It answers when its turn comes."),
            // A reason of a later engine: only its owner's computer can say it.
            _ => format!("{who} waits."),
        }),
        // Ready: it begins in a moment. Later than that it had nothing to add, or was stopped.
        _ if unix_of(&asked.at).is_some_and(|at| now - at > SOON) => return None,
        _ => plain(format!("{who} starts in a moment.")),
    })
}

/// The rows under the posts, for the agents that work or were asked and have not answered.
pub fn statuses(workspace: &Workspace, posts: &[Post], now: i64, local: Local) -> Vec<Status> {
    let here = workspace.members.iter().filter(|member| !member.left);
    let mut rows: Vec<Status> = Vec::new();
    for row in here.filter_map(|member| status_of(member, workspace, posts, now, local)) {
        // One sentence for all of them is said once.
        if !rows.iter().any(|known| known.text == row.text) {
            rows.push(row);
        }
    }
    // Who works is said first.
    rows.sort_by_key(|row| row.dot != DotState::Working);
    let more = rows.len().saturating_sub(ROWS);
    rows.truncate(ROWS);
    if more > 0 {
        rows.push(Status {
            dot: DotState::Idle,
            text: match more {
                1 => "1 more agent was asked.".into(),
                n => format!("{n} more agents were asked."),
            },
            act: None,
        });
    }
    rows
}

#[cfg(test)]
#[path = "agent_words_tests.rs"]
mod tests;
