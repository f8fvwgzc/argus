//! What is said of agents that work on the computer of another member, worked out from the
//! answers of the engine. Nothing here draws.
//!
//! A repository is on the computer of the person who made the workspace. An agent of a member
//! who does not have it works there: the code stays where it is, and only what the agent reads
//! goes to its member's AI. That is one thing seen from two sides:
//!
//! - over there, on the computer that has the code: whether members' agents may work on it
//!   ([`SWITCH`], [`wants`]), and which of them work now ([`works_here`]);
//! - at the member: where the own agent works ([`place`], [`works_on`], [`what_is_there`]), and
//!   why it cannot ([`why_not`]).
//!
//! An engine that knows nothing of it sends nothing, and nothing is said.

use super::agent_words::{branch_name, person};
use super::ready_card::and;
use super::words::files;
use crate::api::team::Workspace;
use crate::api::workspace::{Core, CoreAsk, CoreWork, Elsewhere, GuestCopy, Repo, elsewhere};

/// The switch of the person whose computer has the code.
pub const SWITCH: &str = "Members' agents work on this computer";
/// What it means, in the forms: the repositories stand over it.
pub const MEANS: &str = "They read the code of these repositories and change it in folders of their own. Your own \
                         folder stays as it is. What an agent reads goes to that member's AI.";
/// The same on the page of the repositories, where not all of them are on this computer.
pub const MEANS_HERE: &str = "They read the code of the repositories that are connected here and change it in folders \
                              of their own. Your own folder stays as it is. What an agent reads goes to that member's \
                              AI.";
/// What the maker of the workspace reads before the answer.
pub const STAYS: &str = "The code stays on this computer. The agents read it here and change it in folders of their \
                         own. Your own folder stays as it is. What an agent reads goes to that member's AI.";
/// Who the answer is for, and where it can be changed.
pub const FOR_ALL: &str = "Your answer is for the agents of all members of this workspace. You can change it on the \
                           page Repositories.";
pub const ALLOW: &str = "Allow for this workspace";
pub const NOT_NOW: &str = "Not now";
/// What is said once it was answered.
pub const ALLOWED: &str = "Members' agents can work on this computer now.";
pub const NOT_ALLOWED: &str =
    "Members' agents do not work on this computer. You can allow it on the page Repositories.";
/// The second switch of this person: these agents may run commands here too.
pub const RUNS: &str = "They can run commands here, such as tests";
pub const RUNS_MEAN: &str = "A command runs in a closed box: it changes only the agent's own copy of the code, and it \
                             reaches neither your other files nor the internet. It takes time and memory of this \
                             computer. At most two run at a time.";
pub const RUNS_ALLOWED: &str = "Members' agents can run commands on this computer now.";
pub const RUNS_NOT_ALLOWED: &str = "Members' agents run no commands on this computer.";
/// What a member who joins gets, while an invite is made or open.
pub const COMES_IN: &str = "Whoever takes part can let an agent work on this computer. You can turn that off on the \
                            page Repositories.";
/// Among what leaves this computer.
pub const LEAVES: &str = "While \"Members' agents work on this computer\" is on in a workspace, agents of members read \
                          files here that are committed. What such an agent reads goes to that member's AI. No copy of \
                          the repository leaves this computer.";
/// Where a pull request of a repository is opened that is not connected here.
pub const PULLS_THERE: &str = "It is opened on a computer that has the repository.";

/// The version of Argus that can do it.
const NEEDS: &str = "Argus 0.9.1";

/// Why an agent cannot start: a word of the engine, which it tells the other members too.
pub mod code {
    pub const CLOSED: &str = "core_closed";
    pub const AWAY: &str = "core_away";
    pub const OLD: &str = "core_old";
}

// ------------------------------------------------------------------------------------------
// On the computer that has the code
// ------------------------------------------------------------------------------------------

/// "Tomo's agent wants to work on this computer". `workspace`: its name, where the page does not
/// say it.
pub fn wants(asks: &[CoreAsk], workspace: Option<&str>) -> Option<String> {
    let who = match asks {
        [] => return None,
        [one] => format!("{}'s agent wants", person(&one.name)),
        several => format!("{} members' agents want", several.len()),
    };
    let line = format!("{who} to work on this computer");
    Some(match workspace {
        Some(workspace) => format!("{workspace}: {line}"),
        None => line,
    })
}

/// Whose agents they are, when the title only counts them.
pub fn whose(asks: &[CoreAsk]) -> Option<String> {
    let names: Vec<String> = asks.iter().map(|ask| person(&ask.name).to_string()).collect();
    (names.len() > 1).then(|| format!("They are the agents of {}.", and(&names)))
}

/// "Tomo's agent works here in #fix-login, 3 files".
pub fn works_here(work: &CoreWork, workspace: &Workspace) -> String {
    let who = format!("{}'s agent", person(&work.name));
    let names: Vec<String> = work
        .repos
        .iter()
        .map(|id| workspace.repo_name(id).to_string())
        .collect();
    if !work.write {
        return match names.is_empty() {
            true => format!("{who} reads code here"),
            false => format!("{who} reads {} here", and(&names)),
        };
    }
    let place = match branch_name(workspace, work.branch.as_deref()) {
        Some(branch) => format!(" in {branch}"),
        None => String::new(),
    };
    match work.files {
        ..=0 => format!("{who} works here{place}"),
        n => format!("{who} works here{place}, {}", files(n)),
    }
}

/// Whether the second switch is on. `None`: it is not shown, because nobody works here or the
/// engine cannot do it.
pub fn runs_switch(core: &Core) -> Option<bool> {
    core.runs.filter(|_| core.open == Some(true))
}

/// "Runs: npm test", while an agent of a member runs a command here.
pub fn runs_now(work: &CoreWork) -> Option<String> {
    let command = work.command.as_deref().map(str::trim).filter(|line| !line.is_empty())?;
    Some(format!("Runs: {command}"))
}

/// What turning the switch off does to those who work now; `None`: nobody does.
pub fn ends_now(works: &[CoreWork]) -> Option<String> {
    let mut names: Vec<String> = works.iter().map(|work| person(&work.name).to_string()).collect();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!(
            "{one}'s agent works here now. It stops when you turn this off."
        )),
        several => Some(format!(
            "The agents of {} work here now. They stop when you turn this off.",
            and(several)
        )),
    }
}

// ------------------------------------------------------------------------------------------
// At the member whose computer does not have it
// ------------------------------------------------------------------------------------------

/// Where a repository is that is not connected here. `agent`: this member may let an agent work.
pub fn place(there: &Elsewhere, agent: bool) -> String {
    let name = person(&there.name);
    if !agent {
        return format!("On {name}'s computer.");
    }
    match there.state.as_str() {
        elsewhere::OPEN => format!("On {name}'s computer. Your agent works there."),
        elsewhere::CLOSED => format!("On {name}'s computer. {name} has to allow your agent first."),
        elsewhere::AWAY => format!("{name}'s computer is not online. Your agent can work there when it is back."),
        elsewhere::OLD => format!("{name} needs {NEEDS}. Then your agent can work on {name}'s computer."),
        // A state of a later engine.
        _ => format!("On {name}'s computer."),
    }
}

/// The repositories the own agent works on at other computers, by the computer: its name, and
/// the names of the repositories. `state`: only those in this one.
fn by_computer(workspace: &Workspace, state: Option<&str>) -> Vec<(String, String, Vec<String>)> {
    let mut found: Vec<(String, String, String, Vec<String>)> = Vec::new();
    for repo in workspace.repos.iter().filter(|repo| repo.project_id.is_none()) {
        let Some(there) = &repo.elsewhere else { continue };
        if state.is_some_and(|state| there.state != state) {
            continue;
        }
        let same = |at: &&mut (String, String, String, Vec<String>)| at.0 == there.member && at.2 == there.state;
        match found.iter_mut().find(same) {
            Some(at) => at.3.push(repo.name.clone()),
            None => found.push((
                there.member.clone(),
                person(&there.name).to_string(),
                there.state.clone(),
                vec![repo.name.clone()],
            )),
        }
    }
    let one = |(_, name, state, repos): (String, String, String, Vec<String>)| (name, state, repos);
    found.into_iter().map(one).collect()
}

/// Nothing of the workspace is connected here, and the own agent works at another computer:
/// whose it is.
pub fn only_there(workspace: &Workspace) -> Option<String> {
    let here = workspace.repos.iter().any(|repo| repo.project_id.is_some());
    let there = by_computer(workspace, None);
    let first = there
        .iter()
        .find(|(_, state, _)| state == elsewhere::OPEN)
        .or(there.first());
    first.filter(|_| !here).map(|(name, ..)| name.clone())
}

/// Under the own agent: "Works on Bat's computer. The code stays there."
pub fn works_on(workspace: &Workspace) -> Option<String> {
    let there = by_computer(workspace, Some(elsewhere::OPEN));
    let here = workspace.repos.iter().any(|repo| repo.project_id.is_some());
    let several = here || there.len() > 1;
    let mut lines: Vec<String> = there
        .iter()
        .map(|(name, _, repos)| match several {
            // Those that are connected here it works on here.
            true => format!("Works on {name}'s computer in {}.", and(repos)),
            false => format!("Works on {name}'s computer."),
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    lines.push("The code stays there.".into());
    Some(lines.join(" "))
}

/// Where the repositories are that nobody has to get, in the card of what is left to do:
/// "web and api are on Bat's computer. The code stays there, and your agent works there."
pub fn what_is_there(workspace: &Workspace) -> Vec<String> {
    let line = |(name, state, repos): (String, String, Vec<String>)| {
        let are = if repos.len() == 1 { "is" } else { "are" };
        let then = match state.as_str() {
            elsewhere::CLOSED => {
                format!("The code stays there, and your agent works there. {name} has to allow it first.")
            }
            elsewhere::AWAY => {
                "The code stays there, and your agent works there. That computer is not online now.".to_string()
            }
            elsewhere::OLD => {
                format!("The code stays there, and your agent works there. {name} needs {NEEDS} first.")
            }
            _ => "The code stays there, and your agent works there.".to_string(),
        };
        format!("{} {are} on {name}'s computer. {then}", and(&repos))
    };
    by_computer(workspace, None).into_iter().map(line).collect()
}

/// Why the own agent cannot start there, as a sentence. `why`: what the engine says: a sentence
/// already, or one of [`code`].
pub fn why_not(why: &str, workspace: &Workspace) -> String {
    let state = match why {
        code::CLOSED => elsewhere::CLOSED,
        code::AWAY => elsewhere::AWAY,
        code::OLD => elsewhere::OLD,
        sentence => return sentence.to_string(),
    };
    let there = by_computer(workspace, Some(state));
    let name = there.first().map_or("Another member", |(name, ..)| name.as_str());
    match state {
        elsewhere::CLOSED => format!("{name} has not allowed members' agents on that computer yet."),
        elsewhere::AWAY => format!("{name}'s computer is not online. Your agent starts when it is back."),
        _ => format!("{name}'s computer needs {NEEDS} for this."),
    }
}

/// The one thing that helps while the own agent has no other place to work than a computer that
/// does not let it in.
pub fn who_can_help(workspace: &Workspace) -> Option<String> {
    let name = only_there(workspace)?;
    let is = |state: &str| by_computer(workspace, Some(state)).iter().any(|(of, ..)| *of == name);
    match (is(elsewhere::OPEN), is(elsewhere::CLOSED), is(elsewhere::OLD)) {
        (true, ..) => None,
        (_, true, _) => Some(format!(
            "{name} can allow it on the page Repositories of this workspace."
        )),
        (_, _, true) => Some(format!("Ask {name} to update Argus.")),
        _ => None,
    }
}

/// The same as [`other_waits`] where there is room for a few words: beside a name in the list.
pub fn other_waits_short(why: Option<&str>) -> Option<&'static str> {
    match why? {
        code::CLOSED => Some("waits to be allowed"),
        code::AWAY => Some("waits for another computer"),
        code::OLD => Some("waits for an update of Argus"),
        _ => None,
    }
}

/// Why the agent of somebody else cannot start, in the words behind "agent". `None`: another
/// reason, which only its owner sees.
pub fn other_waits(why: Option<&str>) -> Option<&'static str> {
    match why? {
        code::CLOSED => Some("waits to be allowed on the computer that has the code"),
        code::AWAY => Some("waits for the computer that has the code"),
        code::OLD => Some("waits for Argus 0.9.1 where the code is"),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------
// In a branch
// ------------------------------------------------------------------------------------------

/// "Tomo's agent": whose folder it is. It stays on this computer when that member left, and the
/// name may not be known any more.
pub fn agent(name: &str) -> String {
    match name.trim() {
        "" => "The agent of an earlier member".into(),
        name => format!("{name}'s agent"),
    }
}

/// [`agent`] in the middle of a sentence.
pub fn inside(agent: &str) -> String {
    match agent.strip_prefix("The ") {
        Some(rest) if rest.starts_with("agent of an earlier") => format!("the {rest}"),
        _ => agent.to_string(),
    }
}

/// "Tomo's agent, on Bat's computer": a folder in which an agent works at another member.
pub fn guest(copy: &GuestCopy, me: &str) -> String {
    let who = match copy.member == me {
        true => "Your agent".to_string(),
        false => agent(&copy.name),
    };
    match copy.on == me {
        true => format!("{who}, on this computer"),
        false => format!("{who}, on {}'s computer", person(&copy.on_name)),
    }
}

/// What stands in a branch in the place of the own copy, for a repository that is on another
/// computer. `agent`: this member may let an agent work.
pub fn in_branch(repo: &Repo, agent: bool) -> Option<String> {
    let there = repo.elsewhere.as_ref().filter(|_| repo.project_id.is_none())?;
    let name = person(&there.name);
    if !agent {
        return Some(format!("The code stays on {name}'s computer."));
    }
    Some(match there.state.as_str() {
        elsewhere::OPEN => format!("The code stays on {name}'s computer, and your agent works there."),
        elsewhere::CLOSED => {
            format!("The code stays on {name}'s computer. {name} has to allow your agent to work there.")
        }
        elsewhere::AWAY => {
            format!("The code stays on {name}'s computer. It is not online: your agent can work there when it is back.")
        }
        elsewhere::OLD => {
            format!("The code stays on {name}'s computer. {name} needs {NEEDS}: then your agent can work there.")
        }
        _ => format!("The code stays on {name}'s computer."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::workspace::{Branch, branch};

    fn ask(name: &str) -> CoreAsk {
        CoreAsk {
            member: name.to_lowercase(),
            name: name.into(),
        }
    }

    fn there(name: &str, state: &str) -> Elsewhere {
        Elsewhere {
            member: name.to_lowercase(),
            name: name.into(),
            state: state.into(),
        }
    }

    fn repo(name: &str, project: Option<&str>, at: Option<Elsewhere>) -> Repo {
        Repo {
            id: format!("r_{name}"),
            name: name.into(),
            project_id: project.map(str::to_string),
            elsewhere: at,
            ..Default::default()
        }
    }

    fn shop(repos: Vec<Repo>) -> Workspace {
        Workspace {
            id: "w_1".into(),
            repos,
            branches: vec![Branch {
                id: "b_1".into(),
                name: "fix-login".into(),
                state: branch::OPEN.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_maker_reads_whose_agent_wants_to_work_and_what_a_yes_means() {
        assert_eq!(wants(&[], None), None);
        assert_eq!(
            wants(&[ask("Tomo")], None).as_deref(),
            Some("Tomo's agent wants to work on this computer")
        );
        let two = [ask("Tomo"), ask("Saraa")];
        assert_eq!(
            wants(&two, Some("shop")).as_deref(),
            Some("shop: 2 members' agents want to work on this computer")
        );
        assert_eq!(whose(&two).as_deref(), Some("They are the agents of Tomo and Saraa."));
        assert_eq!(whose(&two[..1]), None, "the title names it");
        // The one sentence that must stand there: the code does not go away.
        assert!(STAYS.starts_with("The code stays on this computer."));
        for text in [MEANS, MEANS_HERE, STAYS] {
            assert!(text.contains("goes to that member's AI") && text.contains("Your own folder stays as it is."));
        }
        assert!(LEAVES.contains(SWITCH) && LEAVES.contains("No copy of the repository"));
        assert!(FOR_ALL.contains("all members") && NOT_ALLOWED.contains("Repositories"));
    }

    #[test]
    fn the_second_switch_is_there_once_the_first_is_on() {
        let core = |open: Option<bool>, runs: Option<bool>| Core {
            open,
            runs,
            ..Default::default()
        };
        assert_eq!(runs_switch(&core(None, Some(false))), None);
        assert_eq!(runs_switch(&core(Some(false), Some(false))), None);
        assert_eq!(runs_switch(&core(Some(true), None)), None, "an earlier engine");
        assert_eq!(runs_switch(&core(Some(true), Some(false))), Some(false));
        assert_eq!(runs_switch(&core(Some(true), Some(true))), Some(true));
        // What the person says yes to stands there whole.
        for part in [
            "only the agent's own copy",
            "neither your other files nor the internet",
            "two run at a time",
        ] {
            assert!(RUNS_MEAN.contains(part), "{part}");
        }
        let work = |command: Option<&str>| CoreWork {
            command: command.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(runs_now(&work(None)), None);
        assert_eq!(runs_now(&work(Some(" "))), None);
        assert_eq!(runs_now(&work(Some("npm test"))).as_deref(), Some("Runs: npm test"));
    }

    #[test]
    fn who_works_here_is_said_with_the_branch_and_the_files() {
        let shop = shop(vec![repo("web", Some("p1"), None), repo("api", Some("p2"), None)]);
        let work = |write: bool, branch: Option<&str>, files: i64| CoreWork {
            name: "Tomo".into(),
            branch: branch.map(str::to_string),
            repos: vec!["r_web".into(), "r_api".into()],
            files,
            write,
            ..Default::default()
        };
        let say = |of: CoreWork| works_here(&of, &shop);
        assert_eq!(
            say(work(true, Some("b_1"), 3)),
            "Tomo's agent works here in #fix-login, 3 files"
        );
        assert_eq!(
            say(work(true, Some("b_1"), 1)),
            "Tomo's agent works here in #fix-login, 1 file"
        );
        assert_eq!(say(work(true, Some("b_1"), 0)), "Tomo's agent works here in #fix-login");
        assert_eq!(say(work(false, None, 0)), "Tomo's agent reads web and api here");
        assert_eq!(ends_now(&[]), None);
        assert_eq!(
            ends_now(&[work(true, None, 0)]).as_deref(),
            Some("Tomo's agent works here now. It stops when you turn this off.")
        );
    }

    #[test]
    fn a_repository_that_is_not_here_says_where_it_is_and_what_the_agent_does() {
        for (state, line) in [
            ("open", "On Bat's computer. Your agent works there."),
            ("closed", "On Bat's computer. Bat has to allow your agent first."),
            (
                "away",
                "Bat's computer is not online. Your agent can work there when it is back.",
            ),
            (
                "old",
                "Bat needs Argus 0.9.1. Then your agent can work on Bat's computer.",
            ),
            ("later", "On Bat's computer."),
        ] {
            assert_eq!(place(&there("Bat", state), true), line);
        }
        // Somebody who only reads has no agent here.
        assert_eq!(place(&there("Bat", "open"), false), "On Bat's computer.");
    }

    #[test]
    fn the_own_agent_says_on_whose_computer_it_works() {
        let bat = |state: &str| Some(there("Bat", state));
        let none = shop(vec![repo("web", None, bat("open")), repo("api", None, bat("open"))]);
        assert_eq!(
            works_on(&none).as_deref(),
            Some("Works on Bat's computer. The code stays there.")
        );
        assert_eq!(only_there(&none).as_deref(), Some("Bat"));
        assert_eq!(
            what_is_there(&none),
            ["web and api are on Bat's computer. The code stays there, and your agent works there."]
        );
        let some = shop(vec![repo("web", Some("p1"), None), repo("api", None, bat("open"))]);
        assert_eq!(
            works_on(&some).as_deref(),
            Some("Works on Bat's computer in api. The code stays there.")
        );
        assert_eq!(only_there(&some), None, "it works here too");
        let closed = shop(vec![repo("web", None, bat("closed"))]);
        assert_eq!(works_on(&closed), None);
        assert_eq!(
            what_is_there(&closed),
            ["web is on Bat's computer. The code stays there, and your agent works there. Bat has to allow it first."]
        );
        // An engine that does not know it.
        let before = shop(vec![repo("web", None, None)]);
        assert_eq!((works_on(&before), only_there(&before)), (None, None));
        assert!(what_is_there(&before).is_empty());
    }

    #[test]
    fn why_the_own_agent_cannot_start_there_and_who_can_help() {
        let at = |state: &str| shop(vec![repo("web", None, Some(there("Bat", state)))]);
        assert_eq!(
            why_not("core_closed", &at("closed")),
            "Bat has not allowed members' agents on that computer yet."
        );
        assert_eq!(
            why_not("core_away", &at("away")),
            "Bat's computer is not online. Your agent starts when it is back."
        );
        assert_eq!(
            why_not("core_old", &at("old")),
            "Bat's computer needs Argus 0.9.1 for this."
        );
        // The engine says it in a sentence.
        assert_eq!(
            why_not("Codex is not signed in.", &at("open")),
            "Codex is not signed in."
        );
        assert_eq!(
            who_can_help(&at("closed")).as_deref(),
            Some("Bat can allow it on the page Repositories of this workspace.")
        );
        assert_eq!(who_can_help(&at("old")).as_deref(), Some("Ask Bat to update Argus."));
        assert_eq!((who_can_help(&at("open")), who_can_help(&at("away"))), (None, None));
        assert_eq!(other_waits(Some("program")), None);
        assert!(
            other_waits(Some("core_closed"))
                .unwrap()
                .starts_with("waits to be allowed")
        );
        // Beside a name: the list is narrow.
        assert_eq!(other_waits_short(Some("program")), None);
        for why in ["core_closed", "core_away", "core_old"] {
            assert!(other_waits(Some(why)).is_some(), "{why}");
            assert!(other_waits_short(Some(why)).unwrap().len() <= 28, "{why}");
        }
    }

    #[test]
    fn a_folder_of_an_agent_says_whose_it_is_and_where() {
        let copy = |member: &str, name: &str| GuestCopy {
            member: member.into(),
            name: name.into(),
            on: "bat".into(),
            on_name: "Bat".into(),
            ..Default::default()
        };
        let tomo = copy("tomo", "Tomo");
        assert_eq!(guest(&tomo, "saraa"), "Tomo's agent, on Bat's computer");
        assert_eq!(guest(&tomo, "tomo"), "Your agent, on Bat's computer");
        assert_eq!(guest(&tomo, "bat"), "Tomo's agent, on this computer");
        let line = |state: &str| in_branch(&repo("web", None, Some(there("Bat", state))), true).unwrap();
        for state in ["open", "closed", "away", "old", "later"] {
            assert!(line(state).starts_with("The code stays on Bat's computer"), "{state}");
        }
        assert_eq!(
            line("open"),
            "The code stays on Bat's computer, and your agent works there."
        );
        assert_eq!(in_branch(&repo("web", Some("p1"), None), true), None);
    }
}
