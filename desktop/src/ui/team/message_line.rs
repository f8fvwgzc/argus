//! The one line in the message box of a workspace: what happens when the text is sent. It is
//! read anew with every letter, from the text and from what the members told about their agents.
//!
//! | The text has | The line |
//! |---|---|
//! | more characters than a post may have | that it is too long: nothing is sent |
//! | a name nobody has | that nobody, or no branch, is called so |
//! | nobody's agent | "The team reads this. No agent starts." |
//! | an agent that cannot start now, or not in that branch | why, for at most two of them |
//! | an agent | that it starts, where, and on whose account |

use super::agent_words::{agent_of, branch_name, earlier_words, has_none_of, is_away, is_earlier, person};
use super::core_words;
use super::form_parts::handle;
use super::names;
use super::words::{Local, moment};
use crate::api::team::{Member, Workspace, unix_of};
use crate::api::workspace::{agent, level};
use crate::ui::widgets::n;

/// The most characters a post has.
pub const MOST: usize = 4_000;
/// How many agents that do not start are named.
const NAMED: usize = 2;

/// What the box says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// The post cannot be sent as it is.
    pub stops: bool,
    /// It will not do what it looks like: the line stands out.
    pub warns: bool,
    /// The name behind `#` that is no branch yet: it can be made.
    pub new_branch: Option<String>,
}

impl Line {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    fn warn(text: impl Into<String>) -> Self {
        Self {
            warns: true,
            ..Self::plain(text)
        }
    }
}

/// Several members have the name that was typed: how each is written.
fn which_of(typed: &str, workspace: &Workspace) -> Option<String> {
    let person = typed.rsplit_once('-').map(|(name, _)| name.to_lowercase())?;
    let alike: Vec<&Member> = workspace
        .members
        .iter()
        .filter(|member| !member.left && handle(&member.name) == person)
        .collect();
    let (last, rest) = alike.split_last().filter(|(_, rest)| !rest.is_empty())?;
    let write = |member: &Member| format!("@{}-agent", member.handle);
    let rest: Vec<String> = rest.iter().map(|member| write(member)).collect();
    let count = match alike.len() {
        2 => "two".to_string(),
        n => n.to_string(),
    };
    Some(format!(
        "There are {count} members called {}: write {} or {}.",
        last.name,
        rest.join(", "),
        write(last)
    ))
}

/// Why the agent of a member does not start when the post is sent; `None`: it starts. `branch`:
/// the id of the one the post names.
fn not_now(member: &Member, workspace: &Workspace, branch: Option<&str>, now: i64, local: Local) -> Option<String> {
    let (who, name) = (agent_of(member), person(&member.name));
    if is_earlier(member) {
        return Some(format!("{} Only the team reads this.", earlier_words(member)));
    }
    let Some(told) = member.agent.as_ref().filter(|agent| agent.is_on()) else {
        return Some(match member.me {
            true => "Your agent is off. Only the team reads this.".into(),
            false => format!("{who} is off. Only the team reads this."),
        });
    };
    if is_away(member) {
        return Some(format!(
            "{name}'s computer is away. The agent answers when it is back within 4 hours and yours is on."
        ));
    }
    // The most lasting reason: nothing changes it but that person.
    if let Some(missing) = has_none_of(member, workspace, branch) {
        let on = branch_name(workspace, branch).unwrap_or_default();
        return Some(format!("{who} cannot work on {on}: {missing}"));
    }
    match told.state.as_str() {
        agent::LIMIT => {
            let until = told
                .until
                .as_deref()
                .and_then(unix_of)
                .and_then(|at| moment(at, now, local));
            let after = until.map(|until| until.trim_start_matches("at ").to_string());
            Some(match after {
                Some(after) => format!("{who} is at its limit. It answers after {after}."),
                None => format!("{who} is at its limit. It answers later."),
            })
        }
        agent::NOT_READY if member.me => Some(match told.why.as_deref() {
            Some(why) if core_words::other_waits(Some(why)).is_some() => {
                format!("Your agent waits. {}", core_words::why_not(why, workspace))
            }
            _ => "Your agent cannot run now.".into(),
        }),
        agent::NOT_READY => Some(match core_words::other_waits(told.why.as_deref()) {
            Some(why) => format!("{who} {why}."),
            None => format!("{who} cannot start on that computer now. {name} sees why."),
        }),
        agent::PAUSED => Some(format!("{who} is paused.")),
        agent::WORKING => Some(format!("{who} is at work. It reads this when that run ends.")),
        _ => None,
    }
}

/// What the agents that start are said to do. `branch`: the one the post names.
/// `there`: the own agent has no repository here and works on the computer of this member.
fn starts(members: &[&Member], branch: Option<&str>, all: bool, there: Option<&str>) -> Option<String> {
    let [member] = members else {
        let up_to = if all { "Up to " } else { "" };
        return match members.len() {
            0 => None,
            n => Some(format!(
                "{up_to}{n} agents start when you send this, each on its owner's account."
            )),
        };
    };
    let who = agent_of(member);
    let answers = member.agent.as_ref().is_some_and(|agent| agent.level == level::ANSWERS);
    Some(match branch {
        Some(branch) if answers => format!("{who} only answers. It will not change {branch}."),
        Some(branch) => format!("{who} works on {branch} when you send this."),
        None if member.me => match there {
            Some(name) => format!("{who} starts when you send this, on your account. It works on {name}'s computer."),
            None => format!("{who} starts when you send this, on this computer and your account."),
        },
        None => {
            let name = person(&member.name);
            format!("{who} starts when you send this, on {name}'s computer and account.")
        }
    })
}

/// The name behind `#` at the very end of the text can still become that of a branch: its next
/// letter was not typed yet.
fn is_being_written(text: &str, typed: &str, workspace: &Workspace) -> bool {
    let begun = typed.to_lowercase();
    let mut open = workspace.open_branches();
    text.ends_with(typed) && open.any(|branch| branch.name.to_lowercase().starts_with(&begun))
}

/// The line for a text that is being written.
pub fn line(text: &str, workspace: &Workspace, now: i64, local: Local) -> Line {
    let long = text.trim().chars().count();
    if long > MOST {
        return Line {
            stops: true,
            ..Line::warn(format!(
                "The message is too long: {} of {} characters.",
                n(long as i64),
                n(MOST as i64)
            ))
        };
    }
    let named = names::read(text, workspace);
    if let Some(typed) = named.unknown_agents.first() {
        let which = which_of(typed, workspace);
        return Line::warn(which.unwrap_or_else(|| format!("Nobody here is called @{typed}.")));
    }
    let unknown = named
        .unknown_branches
        .iter()
        .find(|typed| !is_being_written(text, typed, workspace));
    if let Some(typed) = unknown {
        return Line {
            new_branch: Some(typed.clone()),
            ..Line::warn(format!("There is no branch #{typed}."))
        };
    }
    if !named.is_asking() {
        return Line::plain("The team reads this. No agent starts.");
    }
    if workspace.agents_paused.is_some() {
        return Line::warn("All agents are paused. Nothing starts.");
    }
    let is_named = |member: &&Member| named.agents.contains(&member.id);
    let is_on = |member: &Member| member.agent.as_ref().is_some_and(|agent| agent.is_on());
    let asked = workspace
        .members
        .iter()
        .filter(|member| !member.left && (is_named(member) || (named.all && is_on(member))));
    // The engine goes by the first branch a post names.
    let first = named.branches.first().map(String::as_str);
    let (mut start, mut reasons) = (Vec::new(), Vec::new());
    for member in asked {
        match not_now(member, workspace, first, now, local) {
            // Of those that are only meant with all the others, nobody's reason is told.
            Some(why) if is_named(&member) => reasons.push(why),
            Some(_) => {}
            None => start.push(member),
        }
    }
    let branch = branch_name(workspace, first);
    let more = reasons.len().saturating_sub(NAMED);
    reasons.truncate(NAMED);
    let warns = start.is_empty();
    let mut said = reasons;
    if more > 0 {
        said.push(format!("{more} more do not start now."));
    }
    let there = core_words::only_there(workspace);
    said.extend(starts(&start, branch.as_deref(), named.all, there.as_deref()));
    if said.is_empty() {
        return Line::warn("No agent can start now. Only the team reads this.");
    }
    Line {
        warns,
        ..Line::plain(said.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::workspace::{Branch, BranchRepo, MemberAgent, Paused, Repo, branch};
    use crate::ui::widgets::LocalTime;

    fn member(id: &str, name: &str, may: &str, state: &str) -> Member {
        Member {
            id: id.into(),
            name: name.into(),
            handle: id.into(),
            me: id == "bat",
            state: "online".into(),
            agent: Some(MemberAgent {
                handle: format!("{id}-agent"),
                level: may.into(),
                state: state.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn shop() -> Workspace {
        Workspace {
            members: vec![
                member("bat", "Bat", "changes", "ready"),
                member("saraa", "Saraa", "changes", "ready"),
                member("tomo", "Tomo", "answers", "ready"),
                member("dorj", "Dorj", "off", "off"),
            ],
            branches: vec![Branch {
                id: "b_1".into(),
                name: "fix-login".into(),
                state: branch::OPEN.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn utc(at: i64) -> Option<LocalTime> {
        Some(LocalTime {
            year: 1970,
            month: 1,
            day: 1 + (at / 86_400) as u32,
            hour: (at % 86_400 / 3_600) as u32,
            minute: (at % 3_600 / 60) as u32,
            second: 0,
        })
    }

    fn say(text: &str, shop: &Workspace) -> String {
        line(text, shop, 0, &utc).text
    }

    #[test]
    fn the_line_says_who_starts_where_and_on_whose_account() {
        let shop = shop();
        for (text, line) in [
            ("Good morning", "The team reads this. No agent starts."),
            ("See #fix-login", "The team reads this. No agent starts."),
            (
                "@saraa-agent where is the cookie set?",
                "Saraa's agent starts when you send this, on Saraa's computer and account.",
            ),
            (
                "@bat-agent look",
                "Your agent starts when you send this, on this computer and your account.",
            ),
            (
                "@saraa-agent fix it in #fix-login",
                "Saraa's agent works on #fix-login when you send this.",
            ),
            (
                "@tomo-agent fix it in #fix-login",
                "Tomo's agent only answers. It will not change #fix-login.",
            ),
            (
                "@saraa-agent @tomo-agent hi",
                "2 agents start when you send this, each on its owner's account.",
            ),
            (
                "@agents who knows?",
                "Up to 3 agents start when you send this, each on its owner's account.",
            ),
        ] {
            assert_eq!(say(text, &shop), line, "{text}");
        }
        assert!(!line("@saraa-agent hi", &shop, 0, &utc).warns);
    }

    #[test]
    fn a_name_that_is_still_being_typed_is_no_mistake_yet() {
        let shop = shop();
        let unknown = |text: &str| line(text, &shop, 0, &utc).new_branch;
        for begun in ["see #f", "see #fix-log", "see #FIX"] {
            assert_eq!(unknown(begun), None, "{begun}");
        }
        assert_eq!(
            say("@saraa-agent look at #fix", &shop),
            "Saraa's agent starts when you send this, on Saraa's computer and account."
        );
        // Something stands behind it, or no branch begins like that: it is one that is not there.
        assert_eq!(unknown("see #fix now").as_deref(), Some("fix"));
        assert_eq!(unknown("see #fix-logn").as_deref(), Some("fix-logn"));
    }

    #[test]
    fn an_agent_that_does_not_start_is_told_before_it_is_asked() {
        let mut shop = shop();
        assert_eq!(
            say("@dorj-agent hi", &shop),
            "Dorj's agent is off. Only the team reads this."
        );
        assert!(line("@dorj-agent hi", &shop, 0, &utc).warns);
        // One starts and one does not: both are said.
        assert_eq!(
            say("@dorj-agent @saraa-agent hi", &shop),
            "Dorj's agent is off. Only the team reads this. Saraa's agent starts when you send this, on Saraa's \
             computer and account."
        );
        shop.members[1].state = "away".into();
        assert_eq!(
            say("@saraa-agent hi", &shop),
            "Saraa's computer is away. The agent answers when it is back within 4 hours and yours is on."
        );
        let tomo = shop.members[2].agent.as_mut().unwrap();
        (tomo.state, tomo.until) = ("limit".into(), Some("1970-01-01T15:02:00Z".into()));
        assert_eq!(
            say("@tomo-agent hi", &shop),
            "Tomo's agent is at its limit. It answers after 15:02."
        );
        // To all: only the own one is left.
        assert_eq!(
            say("@agents hi", &shop),
            "Your agent starts when you send this, on this computer and your account."
        );
        shop.members[0].agent.as_mut().unwrap().state = "working".into();
        assert_eq!(
            say("@agents hi", &shop),
            "No agent can start now. Only the team reads this."
        );
        shop.agents_paused = Some(Paused::default());
        assert_eq!(say("@saraa-agent hi", &shop), "All agents are paused. Nothing starts.");
    }

    #[test]
    fn an_agent_that_waits_for_another_computer_says_so_before_it_is_asked() {
        let mut shop = shop();
        shop.repos = vec![Repo {
            name: "web".into(),
            here: vec!["saraa".into()],
            elsewhere: Some(crate::api::workspace::Elsewhere {
                member: "saraa".into(),
                name: "Saraa".into(),
                state: "closed".into(),
            }),
            ..Default::default()
        }];
        for at in [0, 2] {
            let told = shop.members[at].agent.as_mut().unwrap();
            (told.state, told.why) = ("not_ready".into(), Some("core_closed".into()));
        }
        assert_eq!(
            say("@bat-agent hi", &shop),
            "Your agent waits. Saraa has not allowed members' agents on that computer yet."
        );
        assert_eq!(
            say("@tomo-agent hi", &shop),
            "Tomo's agent waits to be allowed on the computer that has the code."
        );
        assert!(line("@bat-agent hi", &shop, 0, &utc).warns);
        shop.members[0].agent.as_mut().unwrap().why = Some("program".into());
        assert_eq!(say("@bat-agent hi", &shop), "Your agent cannot run now.");
    }

    #[test]
    fn an_agent_without_the_repository_of_the_branch_is_told_before_it_is_asked() {
        let mut shop = shop();
        let repo = |name: &str, here: &[&str]| Repo {
            id: format!("r_{name}"),
            name: name.into(),
            here: here.iter().map(|id| id.to_string()).collect(),
            project_id: here.contains(&"bat").then(|| "p_1".into()),
            ..Default::default()
        };
        shop.repos = vec![
            repo("web", &["bat", "saraa", "tomo"]),
            repo("deploy", &["saraa"]),
            repo("infra", &["saraa"]),
        ];
        let branch = |name: &str, repos: &[&str]| Branch {
            id: format!("b_{name}"),
            name: name.into(),
            state: branch::OPEN.into(),
            repos: repos
                .iter()
                .map(|repo| BranchRepo {
                    repo: format!("r_{repo}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        shop.branches = vec![
            branch("ship-it", &["deploy"]),
            branch("both", &["deploy", "web"]),
            branch("ops", &["deploy", "infra"]),
        ];
        assert_eq!(
            say("@tomo-agent #ship-it check it", &shop),
            "Tomo's agent cannot work on #ship-it: deploy is not connected on Tomo's computer."
        );
        assert!(line("@tomo-agent #ship-it check it", &shop, 0, &utc).warns);
        assert_eq!(
            say("@bat-agent #ops check it", &shop),
            "Your agent cannot work on #ops: deploy and infra are not connected on this computer."
        );
        // One of its repositories is enough, and who has it starts.
        assert_eq!(
            say("@tomo-agent #both check it", &shop),
            "Tomo's agent only answers. It will not change #both."
        );
        assert_eq!(
            say("@saraa-agent #ship-it check it", &shop),
            "Saraa's agent works on #ship-it when you send this."
        );
        // To all: those without it are not counted.
        assert_eq!(
            say("@agents #ship-it check it", &shop),
            "Saraa's agent works on #ship-it when you send this."
        );
        // What a computer that is away has nobody knows.
        shop.members[2].state = "away".into();
        assert!(say("@tomo-agent #ship-it check it", &shop).starts_with("Tomo's computer is away."));
    }

    #[test]
    fn the_agent_of_a_member_with_0_8_0_is_not_called_off() {
        let mut shop = shop();
        (shop.members[1].version, shop.members[1].agent) = (1, None);
        assert_eq!(
            say("@saraa-agent hi", &shop),
            "Saraa has Argus 0.8.0: no agent answers there until it is updated. Only the team reads this."
        );
    }

    #[test]
    fn a_name_nobody_has_is_told_and_a_branch_can_be_made() {
        let mut shop = shop();
        assert_eq!(say("@sara-agent hi", &shop), "Nobody here is called @sara-agent.");
        let new = line("@saraa-agent look at #fix-logn", &shop, 0, &utc);
        assert_eq!(new.text, "There is no branch #fix-logn.");
        assert_eq!(new.new_branch.as_deref(), Some("fix-logn"));
        // Two members with one name: the engine gave them other names.
        shop.members[1].handle = "saraa-1f2e".into();
        shop.members[2].handle = "saraa-9a3c".into();
        shop.members[2].name = "Saraa".into();
        for member in &mut shop.members[1..3] {
            member.agent.as_mut().unwrap().handle = format!("{}-agent", member.handle);
        }
        assert_eq!(
            say("@saraa-agent hi", &shop),
            "There are two members called Saraa: write @saraa-1f2e-agent or @saraa-9a3c-agent."
        );
    }

    #[test]
    fn a_text_the_engine_would_not_take_is_not_sent() {
        let shop = shop();
        let most = "a".repeat(MOST);
        assert!(!line(&most, &shop, 0, &utc).stops);
        let long = line(&format!("{most}{}", "b".repeat(120)), &shop, 0, &utc);
        assert!(long.stops);
        assert_eq!(long.text, "The message is too long: 4,120 of 4,000 characters.");
    }
}
