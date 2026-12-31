//! What the list of branches and the page of one branch say, worked out from the answer of the
//! engine. Nothing here draws or asks.
//!
//! - [`standing`]: how a branch is, in a few words: the first of them that fits.
//! - [`who`], [`facts`]: the small line of its row.
//! - [`people`]: whose changes can be looked at; [`asked`]: in which repositories.
//! - [`own`]: what is said about the own copy, and about files the own agent left; [`guests`]: the
//!   folders on this computer in which agents of members work; [`troubles`]: the changes that do
//!   not fit. All are [`Line`]s: a sentence, and what can be done about it.
//! - [`there`]: the repositories that are on the computer of another member.
//! - [`hindered`]: where this computer cannot bring the branch up to date, with the reason.
//! - [`stays`]: files that Argus never sends, such as `.env`. They are named and count nowhere.
//!
//! One word for one thing: changes that touch the same lines are "fixed", a computer is "online"
//! or "away", a repository is "connected", and a branch always has its `#`.

use crate::api::team::{Member, Workspace, presence};
use crate::api::workspace::{
    Branch, BranchRepo, Conflict, Elsewhere, GuestCopy, LeftOut, Of, OtherCopy, Publishing, Pull, Repo, Whose,
    WorkCopy, copy, elsewhere, pull,
};
use crate::ui::team::agent_words::person as called_so;
use crate::ui::team::core_words;
use crate::ui::team::words::files;
use crate::ui::widgets::DotState;

/// What a member that was removed reads in the place of the changes.
pub const REMOVED: &str = "You are not in this workspace any more. Your folders stay on this computer.";
/// What a viewer reads in the place of the changes.
pub const VIEWER: &str = "A viewer sees names and numbers, not code.";

/// What the foot of a closed branch says, as the engine and the agents say it. Only who takes
/// part has "Reopen branch" in the menu of the page.
pub fn closed(workspace: &Workspace) -> &'static str {
    match workspace.takes_part() {
        true => "The branch is closed. Reopen it to go on.",
        false => "The branch is closed.",
    }
}

/// How a branch is: the first that fits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Changes of this member do not fit, and the person has to do something.
    FixNeeded,
    /// They do not fit, and the own agent works on it.
    AgentFixes,
    /// This computer cannot bring the branch up to date in this repository.
    Trouble(String),
    /// Whose changes do not fit.
    DoesNotFit(String),
    /// How many people and agents change it right now.
    AtWork(usize),
    /// Nobody began it in this repository; `true`: somebody who is online has it.
    NotStarted(String, bool),
    /// Whose computer has to be online before changes come together again.
    WaitsFor(String),
    /// The link of this computer is off: whose computer it waits for is not known.
    WaitsForLink,
    /// Files in the own copy, or left by the own agent, that nobody sent.
    NotSent(i64),
    /// None of its repositories is connected on this computer.
    NotHere,
    /// All of them are on the computer of this member.
    There(String),
    /// The computer of this member has the code and is away: how the branch is there is not known.
    NotOnline(String),
    /// The pull requests of all its repositories are merged.
    Merged,
    Closed,
    /// This member was removed: what is left is on this computer.
    OnlyHere,
    UpToDate,
}

impl Standing {
    pub fn dot(&self) -> DotState {
        match self {
            Self::FixNeeded | Self::Trouble(_) => DotState::NeedsYou,
            Self::AgentFixes | Self::AtWork(_) => DotState::Working,
            Self::Merged => DotState::Finished,
            _ => DotState::Idle,
        }
    }

    pub fn words(&self) -> String {
        match self {
            Self::FixNeeded => "Fix needed".into(),
            Self::AgentFixes => "Your agent is fixing it".into(),
            Self::Trouble(repo) => format!("Not up to date in {repo}"),
            Self::DoesNotFit(whose) => format!("{whose} changes do not fit yet"),
            Self::AtWork(n) => format!("{n} at work"),
            Self::NotStarted(repo, true) => format!("Not started in {repo} yet"),
            Self::NotStarted(repo, false) => format!("Not started in {repo}: nobody online has it"),
            Self::WaitsFor(name) => format!("Waits for {name}'s computer"),
            Self::WaitsForLink => "Waits for your team link".into(),
            Self::NotSent(n) => format!("{} not sent", files(*n)),
            Self::NotHere => "Not on this computer".into(),
            Self::There(name) => format!("On {name}'s computer"),
            // Short, for the panel beside the chat.
            Self::NotOnline(name) => format!("{name} is not online"),
            Self::Merged => "Merged".into(),
            Self::Closed => "Closed".into(),
            Self::OnlyHere => "On this computer".into(),
            Self::UpToDate => "Up to date".into(),
        }
    }
}

/// Changes of this member that the branch did not take, and that the person has to look at.
fn needs_me(workspace: &Workspace, branch: &Branch) -> bool {
    let stuck = |repo: &BranchRepo| repo.stuck.iter().any(|stuck| stuck.member == workspace.me);
    branch.waits_for_me() || branch.repos.iter().any(stuck)
}

/// The repositories in which this computer cannot bring the branch up to date, each with the
/// sentence of the engine. What was closed or left is not brought up to date at all.
pub fn hindered<'a>(workspace: &Workspace, branch: &'a Branch) -> Vec<(&'a BranchRepo, String)> {
    if !branch.is_open() || workspace.removed {
        return Vec::new();
    }
    let told = |repo: &'a BranchRepo| {
        let why = repo.trouble.as_deref().map(str::trim).filter(|why| !why.is_empty())?;
        Some((repo, sentence(why)))
    };
    branch.repos.iter().filter_map(told).collect()
}

pub fn standing(workspace: &Workspace, branch: &Branch, listening: bool) -> Standing {
    let repos = &branch.repos;
    let copies = repos.iter().flat_map(|repo| [&repo.copy, &repo.agent_copy]);
    let not_sent = copies.map(|copy| unsent(copy.as_ref())).sum::<i64>();
    if workspace.removed {
        // Nothing of the branch arrives here any more: how it was then says nothing.
        return if not_sent > 0 {
            Standing::NotSent(not_sent)
        } else {
            Standing::OnlyHere
        };
    }
    let merged = |repo: &BranchRepo| repo.pull.as_ref().is_some_and(|p| p.state == pull::MERGED);
    let merged = !repos.is_empty() && repos.iter().all(merged);
    if !branch.is_open() {
        return if merged { Standing::Merged } else { Standing::Closed };
    }
    if needs_me(workspace, branch) {
        return Standing::FixNeeded;
    }
    if repos.iter().flat_map(|repo| &repo.conflicts).any(|c| c.mine) {
        return Standing::AgentFixes;
    }
    if let Some((repo, _)) = hindered(workspace, branch).first() {
        return Standing::Trouble(workspace.repo_name(&repo.repo).into());
    }
    // Whose they are: the engine tells of an agent only when the agent fixes them.
    let conflicts = repos.iter().flat_map(|repo| &repo.conflicts).map(|c| (&c.name, false));
    let stuck = repos.iter().flat_map(|repo| &repo.stuck).map(|s| (&s.name, s.agent));
    if let Some((name, agent)) = conflicts.chain(stuck).next() {
        return Standing::DoesNotFit(whose(name, agent));
    }
    match at_work(branch) {
        0 => {}
        n => return Standing::AtWork(n),
    }
    // What was sent there is not known here while that computer is away: it can be a lot.
    if let Some(name) = repos.iter().find_map(|repo| unseen_at(workspace, repo)) {
        return Standing::NotOnline(name);
    }
    if let Some(repo) = repos.iter().find(|repo| repo.line.is_none()) {
        let has = somebody_has(workspace, &repo.repo, listening);
        return Standing::NotStarted(workspace.repo_name(&repo.repo).into(), has);
    }
    if let Some(name) = repos.iter().find_map(|repo| repo.waits_for.clone()) {
        return if listening {
            Standing::WaitsFor(name)
        } else {
            Standing::WaitsForLink
        };
    }
    if not_sent > 0 {
        return Standing::NotSent(not_sent);
    }
    match (repos.iter().any(|repo| repo.connected), merged) {
        (false, _) => match elsewhere(workspace, branch) {
            Some(name) => Standing::There(name),
            None => Standing::NotHere,
        },
        (true, true) => Standing::Merged,
        (true, false) => Standing::UpToDate,
    }
}

/// The computer that has every repository of a branch, while none of them is connected here.
fn elsewhere(workspace: &Workspace, branch: &Branch) -> Option<String> {
    let at = |repo: &BranchRepo| Some(called_so(&is_at(workspace, repo)?.name).to_string());
    let mut names = branch.repos.iter().map(at);
    let first = names.next()??;
    names.all(|name| name.as_ref() == Some(&first)).then_some(first)
}

/// Whose computer has a repository that is not connected here.
fn is_at<'a>(workspace: &'a Workspace, repo: &BranchRepo) -> Option<&'a Elsewhere> {
    let known = workspace.repo(&repo.repo).filter(|_| !repo.connected)?;
    known.elsewhere.as_ref()
}

/// The computer that has a repository of the branch and is away, while nobody else says how far
/// the branch is there.
fn unseen_at(workspace: &Workspace, repo: &BranchRepo) -> Option<String> {
    let there = is_at(workspace, repo).filter(|there| there.state == elsewhere::AWAY && repo.line.is_none())?;
    Some(called_so(&there.name).to_string())
}

/// Files in a copy that nobody sent.
fn unsent(copy: Option<&WorkCopy>) -> i64 {
    copy.filter(|copy| copy.state == copy::CHANGED)
        .map_or(0, |copy| copy.files.max(0))
}

/// Somebody who is online now and has a repository connected: a branch can begin there.
pub fn online_with<'a>(workspace: &'a Workspace, repo: &str, listening: bool) -> Option<&'a Member> {
    let here = &workspace.repo(repo)?.here;
    let online = |member: &&Member| workspace.presence_of(member, listening) == presence::ONLINE;
    here.iter().filter_map(|id| workspace.member(id)).find(online)
}

/// Whether a branch can begin in a repository now.
pub fn somebody_has(workspace: &Workspace, repo: &str, listening: bool) -> bool {
    online_with(workspace, repo, listening).is_some()
}

/// How many people and agents change a branch right now: each once, in however many repositories.
fn at_work(branch: &Branch) -> usize {
    let others = branch.repos.iter().flat_map(|repo| &repo.others);
    let mut seen: Vec<(&str, bool)> = others
        .filter(|other| other.state == copy::WORKING)
        .map(|other| (other.member.as_str(), other.agent))
        .collect();
    let guests = branch.repos.iter().flat_map(|repo| &repo.guests);
    let guests = guests.filter(|guest| guest.state == copy::WORKING);
    seen.extend(guests.map(|guest| (guest.member.as_str(), true)));
    seen.sort_unstable();
    seen.dedup();
    seen.len() + usize::from(agent_works(branch))
}

/// The own agent works in one of its copies of the branch.
pub fn agent_works(branch: &Branch) -> bool {
    let works = |copy: &Option<WorkCopy>| copy.as_ref().is_some_and(|copy| copy.state == copy::WORKING);
    branch
        .repos
        .iter()
        .any(|repo| works(&repo.agent_copy) || works(&repo.copy))
}

/// Whose agent made changes that do not fit and that the person here has to fix: the engine says
/// it. Of a member who left it may not know the name; then the folder they are in tells that they
/// are nobody's here.
fn made_by(workspace: &Workspace, repo: &BranchRepo, told: Option<&str>) -> Option<String> {
    if let Some(name) = told {
        return Some(core_words::agent(name));
    }
    let waits = |state: &str| [copy::CONFLICT, copy::FIXING].contains(&state);
    let own = [&repo.copy, &repo.agent_copy].into_iter().flatten();
    if own.map(|copy| copy.state.as_str()).any(waits) {
        return None;
    }
    let mut guests = repo.guests.iter().filter(|guest| guest.on == workspace.me);
    let guest = guests.find(|guest| waits(&guest.state))?;
    Some(core_words::agent(&guest.name))
}

/// The changes that wait for the person here, in a branch: "Your changes", "The changes of Tomo's
/// agent"; and whose copy shows them.
pub fn mine_to_fix(workspace: &Workspace, branch: &Branch) -> (String, Of) {
    let mine = |c: &Conflict| c.mine && !c.by_agent;
    let mut makers = branch.repos.iter().flat_map(|repo| {
        let told = repo.conflicts.iter().filter(|c| mine(c));
        told.map(|c| made_by(workspace, repo, c.from_name.as_deref()))
    });
    let first = makers.next().flatten();
    // Own ones among them are the first thing to look at.
    let Some(agent) = first.filter(|first| makers.all(|maker| maker.as_ref() == Some(first))) else {
        return ("Your changes".into(), Of::Mine);
    };
    let mut guests = branch.repos.iter().flat_map(|repo| &repo.guests);
    let is_it = |guest: &&GuestCopy| guest.on == workspace.me && core_words::agent(&guest.name) == agent;
    let of = guests
        .find(is_it)
        .map_or(Of::Mine, |guest| Of::GuestOf(guest.member.clone()));
    (the_changes_of(&agent), of)
}

/// "The changes of Tomo's agent".
fn the_changes_of(agent: &str) -> String {
    format!("The changes of {}", core_words::inside(agent))
}

/// "Tomo's", "Saraa's agent's".
fn whose(name: &str, agent: bool) -> String {
    match agent {
        true => format!("{name}'s agent's"),
        false => format!("{name}'s"),
    }
}

/// "Tomo", "Saraa's agent".
pub fn called(name: &str, agent: bool) -> String {
    match agent {
        true => format!("{name}'s agent"),
        false => name.to_string(),
    }
}

/// "a", "a and b", "a, b and c".
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What a branch of somebody's folder is called on the pages: a copy of a branch of the
/// workspace, `argus/fix-login`, and that of an agent, `argus/fix-login-agent`, are #fix-login.
pub fn branch_there(workspace: &Workspace, branch: &str) -> String {
    let branch = branch.trim();
    let is_there = |name: &&str| workspace.branches.iter().any(|branch| branch.name == *name);
    let copy = branch.strip_prefix("argus/").and_then(|name| {
        let mut names = [Some(name), name.strip_suffix("-agent")].into_iter().flatten();
        names.find(is_there)
    });
    copy.map_or_else(|| branch.to_string(), |name| format!("#{name}"))
}

// ------------------------------------------------------------------------------------------
// The rows of the list
// ------------------------------------------------------------------------------------------

/// How many names a line lists before it counts the others.
const NAMED: usize = 3;
/// How many reasons stand over a line.
const WHYS: usize = 8;

/// The names of the repositories of a branch, and how many are left out: a row has room for
/// three, a narrow one for two, or for one and the number of the others.
pub fn chips(workspace: &Workspace, branch: &Branch, wide: bool) -> (Vec<String>, usize) {
    let all = branch.repos.len();
    let named = match (wide, all) {
        (true, _) => NAMED,
        (false, 0..=2) => 2,
        (false, _) => 1,
    };
    let names = branch
        .repos
        .iter()
        .map(|repo| workspace.repo_name(&repo.repo).to_string());
    (names.take(named).collect(), all.saturating_sub(named))
}

/// Who has a copy of the branch: "You, your agent, Saraa's agent, +2"; while nobody has one, who
/// made it.
pub fn who(workspace: &Workspace, branch: &Branch) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !names.contains(&name) {
            names.push(name);
        }
    };
    for repo in &branch.repos {
        repo.copy.iter().for_each(|_| add("You".into()));
        repo.agent_copy.iter().for_each(|_| add("your agent".into()));
    }
    for guest in branch.repos.iter().flat_map(|repo| &repo.guests) {
        add(match guest.member == workspace.me {
            true => "your agent".into(),
            false => core_words::inside(&core_words::agent(&guest.name)),
        });
    }
    for other in branch.repos.iter().flat_map(|repo| &repo.others) {
        add(called(&other.name, other.agent));
    }
    if names.is_empty() {
        return format!("Made by {}", maker(workspace, branch));
    }
    let more = names.len().saturating_sub(NAMED);
    names.truncate(NAMED);
    if more > 0 {
        names.push(format!("+{more}"));
    }
    if let Some(first) = names.first_mut() {
        for (small, large) in [("your agent", "Your agent"), ("the agent", "The agent")] {
            if let Some(rest) = first.strip_prefix(small) {
                *first = format!("{large}{rest}");
                break;
            }
        }
    }
    names.join(", ")
}

/// Who made the branch, in the middle of a sentence: "you", "your agent", "Saraa's agent".
pub fn maker(workspace: &Workspace, branch: &Branch) -> String {
    let by = &branch.made_by;
    match (
        by.member == workspace.me && !by.member.is_empty(),
        by.agent,
        by.name.trim(),
    ) {
        (true, true, _) => "your agent".into(),
        (true, false, _) => "you".into(),
        (false, _, "") => "somebody".into(),
        (false, agent, name) => called(name, agent),
    }
}

/// "web #12 draft", "web #12", "web #12 merged".
pub fn pull_words(repo: &str, pull: &Pull) -> String {
    let state = match pull.state.as_str() {
        pull::MERGED => " merged",
        pull::CLOSED => " closed",
        _ if pull.draft => " draft",
        _ => "",
    };
    format!("{repo} #{}{state}", pull.number)
}

/// The small line of a row: who, how many files changed, and in a wide row the pull requests.
pub fn facts(workspace: &Workspace, branch: &Branch, wide: bool) -> String {
    let changed = branch.repos.iter().map(|repo| repo.files.max(0)).sum::<i64>();
    let mut parts = vec![who(workspace, branch)];
    let unseen = branch.repos.iter().any(|repo| unseen_at(workspace, repo).is_some());
    match changed {
        // Nobody who is online can say it.
        0 if unseen => {}
        0 => parts.push("no changes yet".into()),
        n => parts.push(files(n)),
    }
    let pulls = branch.repos.iter().filter_map(|repo| {
        let pull = repo.pull.as_ref()?;
        Some(pull_words(workspace.repo_name(&repo.repo), pull))
    });
    parts.extend(pulls.filter(|_| wide));
    parts.join(" · ")
}

/// The line under the title of the list: "3 open, 4 closed".
pub fn count(workspace: &Workspace) -> String {
    let open = workspace.open_branches().count();
    let closed = workspace.branches.len() - open;
    match (open, closed) {
        (0, 0) => "None yet".into(),
        (open, 0) => format!("{open} open"),
        (open, closed) => format!("{open} open, {closed} closed"),
    }
}

// ------------------------------------------------------------------------------------------
// Whose changes
// ------------------------------------------------------------------------------------------

/// Somebody whose changes of the branch can be looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub of: Of,
    /// "Together", "You", "Your agent", "Tomo", "Saraa's agent", "Tomo's agent, on Bat's
    /// computer".
    pub name: String,
    /// Changes files right now.
    pub works: bool,
    /// Files nobody sent yet, in all repositories.
    pub files: i64,
}

/// Everybody whose changes can be looked at: what all sent first, then this member, its agent and
/// the others. The one that is chosen stays in the list when its copy is gone.
pub fn people(workspace: &Workspace, branch: &Branch, chosen: &Of) -> Vec<Person> {
    let person = |of: Of, name: &str| Person {
        of,
        name: name.into(),
        works: false,
        files: 0,
    };
    let mut people = vec![person(Of::Together, "Together")];
    // Who has none of the code has no copy and can have none: the agents work where it is.
    let only_there = elsewhere(workspace, branch).is_some() && branch.repos.iter().all(|repo| repo.copy.is_none());
    if !only_there || *chosen == Of::Mine {
        people.push(person(Of::Mine, "You"));
    }
    let agent = branch.repos.iter().any(|repo| repo.agent_copy.is_some());
    if agent || *chosen == Of::MyAgent {
        people.push(person(Of::MyAgent, "Your agent"));
    }
    for repo in &branch.repos {
        for (of, copy) in [(Of::Mine, &repo.copy), (Of::MyAgent, &repo.agent_copy)] {
            if let (Some(copy), Some(person)) = (copy, people.iter_mut().find(|person| person.of == of)) {
                person.works |= copy.state == copy::WORKING;
                person.files += if copy.state == copy::SAME { 0 } else { copy.files.max(0) };
            }
        }
        for guest in &repo.guests {
            let of = Of::GuestOf(guest.member.clone());
            let at = people.iter().position(|person| person.of == of).unwrap_or_else(|| {
                people.push(person(of, &core_words::guest(guest, &workspace.me)));
                people.len() - 1
            });
            people[at].works |= guest.state == copy::WORKING;
            people[at].files += if guest.state == copy::SAME {
                0
            } else {
                guest.files.max(0)
            };
        }
        for other in &repo.others {
            let of = Of::who(&other.member, false, other.agent);
            let at = people.iter().position(|person| person.of == of).unwrap_or_else(|| {
                people.push(person(of, &called(&other.name, other.agent)));
                people.len() - 1
            });
            people[at].works |= other.state == copy::WORKING;
            people[at].files += if other.state == copy::SAME {
                0
            } else {
                other.files.max(0)
            };
        }
    }
    if !people.iter().any(|person| person.of == *chosen) {
        people.push(person(chosen.clone(), &name_of(workspace, chosen)));
    }
    people
}

/// The name of somebody whose changes are looked at.
pub fn name_of(workspace: &Workspace, of: &Of) -> String {
    let member = |id: &str| workspace.member(id).map_or("Someone", |member| member.name.as_str());
    match of {
        Of::Together => "Together".into(),
        Of::Mine => "You".into(),
        Of::MyAgent => "Your agent".into(),
        Of::Member(id) => called(member(id), false),
        Of::AgentOf(id) => called(member(id), true),
        Of::GuestOf(id) => match a_guest(workspace, id) {
            Some(guest) => core_words::guest(guest, &workspace.me),
            // The computer it works on is away, and tells of no folder.
            None => {
                let who = match *id == workspace.me {
                    true => "Your agent".to_string(),
                    false => called(member(id), true),
                };
                match away(workspace) {
                    Some(name) => format!("{who}, on {name}'s computer"),
                    None => who,
                }
            }
        },
    }
}

/// The computer that has code which is not here, when it is away.
fn away(workspace: &Workspace) -> Option<&str> {
    let mut there = workspace.repos.iter().filter_map(|repo| repo.elsewhere.as_ref());
    let there = there.find(|there| there.state == elsewhere::AWAY)?;
    Some(called_so(&there.name))
}

/// A folder in which the agent of this member works on the computer of another one.
fn a_guest<'a>(workspace: &'a Workspace, member: &str) -> Option<&'a GuestCopy> {
    let repos = workspace.branches.iter().flat_map(|branch| &branch.repos);
    let mut guests = repos.flat_map(|repo| &repo.guests);
    guests.find(|guest| guest.member == member)
}

/// The copy somebody else has of a branch in a repository.
fn other<'a>(repo: &'a BranchRepo, member: &str, agent: bool) -> Option<&'a OtherCopy> {
    repo.others
        .iter()
        .find(|other| other.member == member && other.agent == agent)
}

/// Whose changes a post means that says "3 files in web": the copy they were made in while
/// something in it is not sent, else the branch. What was sent is not in the copy any more.
pub fn changed_by(workspace: &Workspace, branch: &Branch, member: &str, agent: bool) -> Of {
    let me = member == workspace.me;
    // While an agent works again, what it did before is sent.
    let waits = |state: &str, files: i64| match state {
        copy::AHEAD | copy::CONFLICT | copy::FIXING => true,
        state => files > 0 && state == copy::CHANGED,
    };
    let in_copy = |repo: &BranchRepo| {
        let own = if agent { &repo.agent_copy } else { &repo.copy };
        let own = own.as_ref().filter(|_| me);
        let theirs = other(repo, member, agent).filter(|_| !me);
        own.is_some_and(|copy| waits(&copy.state, copy.files))
            || theirs.is_some_and(|copy| waits(&copy.state, copy.files))
    };
    let mut guests = branch.repos.iter().flat_map(|repo| &repo.guests);
    let mut in_folder = || guests.any(|guest| guest.member == member && waits(&guest.state, guest.files));
    if branch.repos.iter().any(in_copy) {
        Of::who(member, me, agent)
    } else if agent && in_folder() {
        Of::GuestOf(member.into())
    } else {
        Of::Together
    }
}

/// The repositories in which the changes of somebody are asked for: those in which there is
/// something of that person. The own copies are looked at only where the repository is connected.
/// All the rest comes from the computer that has it when the repository is not here.
pub fn asked<'a>(workspace: &Workspace, branch: &'a Branch, of: &Of) -> Vec<&'a BranchRepo> {
    let has = |repo: &&BranchRepo| match of {
        Of::Together if repo.connected => repo.line.is_some(),
        // While that computer is away its line is not known. What came from it before still shows.
        Of::Together => {
            let there = is_at(workspace, repo);
            there.is_some_and(|there| repo.line.is_some() || there.state == elsewhere::AWAY)
        }
        Of::Mine => repo.connected && repo.copy.is_some(),
        Of::MyAgent => repo.connected && repo.agent_copy.is_some(),
        Of::Member(member) => other(repo, member, false).is_some(),
        Of::AgentOf(member) => other(repo, member, true).is_some(),
        Of::GuestOf(member) => repo.guests.iter().any(|guest| guest.member == *member),
    };
    branch.repos.iter().filter(has).collect()
}

/// What is said when nothing of somebody can be asked for, or when nothing changed: a title and a
/// sentence.
pub fn nothing(workspace: &Workspace, branch: &Branch, of: &Of, listening: bool) -> (String, String) {
    let reached = |repo: &BranchRepo| repo.connected || is_at(workspace, repo).is_some();
    if *of == Of::Together && !branch.repos.iter().any(reached) {
        return (
            "Not on this computer".into(),
            not_here(workspace, branch).unwrap_or_default(),
        );
    }
    let sent = "What was sent is under Together.";
    match of {
        Of::Together if !branch.is_open() => ("No changes".into(), "Nobody sent changes to this branch.".into()),
        Of::Together => (
            "No changes yet".into(),
            "What people and agents send to this branch shows here.".into(),
        ),
        Of::Mine => match branch.repos.iter().any(|repo| repo.copy.is_some()) {
            true => ("You have no changes that are not sent".into(), sent.into()),
            false => (
                "You have no copy of this branch".into(),
                "With a copy you change its files in your editor.".into(),
            ),
        },
        Of::MyAgent => ("Your agent has no changes that are not sent".into(), sent.into()),
        Of::GuestOf(id) => {
            let guest = a_guest(workspace, id);
            let who = match (*id == workspace.me, guest) {
                (true, _) => "Your agent".to_string(),
                (false, Some(guest)) => core_words::agent(&guest.name),
                (false, None) => name_of(workspace, &Of::AgentOf(id.clone())),
            };
            let Some(guest) = guest else {
                return match away(workspace) {
                    Some(name) => not_online(
                        name,
                        "What the agent changed there shows here when that computer is back.",
                    ),
                    None => (format!("{who} has no changes that are not sent"), sent.into()),
                };
            };
            let name = called_so(&guest.on_name);
            let host = workspace.member(&guest.on);
            let online = host.is_some_and(|host| workspace.presence_of(host, listening) == presence::ONLINE);
            match (guest.on == workspace.me, online) {
                (true, _) => (
                    format!("{who} has no changes on this computer that are not sent"),
                    sent.into(),
                ),
                (false, true) => (
                    format!("{who} has no changes on {name}'s computer that are not sent"),
                    sent.into(),
                ),
                (false, false) => not_online(name, sent),
            }
        }
        Of::Member(id) | Of::AgentOf(id) => {
            let member = workspace.member(id);
            let online = member.is_some_and(|member| workspace.presence_of(member, listening) == presence::ONLINE);
            let name = member.map_or("Someone", |member| member.name.as_str());
            match online {
                false => (format!("{name}'s computer is away"), sent.into()),
                true => (
                    format!("{} has no changes that are not sent", name_of(workspace, of)),
                    sent.into(),
                ),
            }
        }
    }
}

fn not_online(name: &str, then: &str) -> (String, String) {
    (format!("{name}'s computer is not online"), then.into())
}

/// Why nothing of the branch could be read, when the one computer that has it is away: a title and
/// a sentence, in the place of an error.
pub fn unread(workspace: &Workspace, branch: &Branch, of: &Of) -> Option<(String, String)> {
    let there = asked(workspace, branch, of);
    let mut names = there.iter().map(|repo| unseen_at(workspace, repo));
    let first = names.next()?.filter(|_| *of == Of::Together)?;
    let all = names.all(|name| name.as_ref() == Some(&first));
    all.then(|| {
        not_online(
            &first,
            "What was sent to this branch shows here when that computer is back.",
        )
    })
}

/// What is said while the changes of somebody are asked for and none are known yet.
pub fn asking(workspace: &Workspace, of: &Of) -> String {
    match of {
        Of::Together => "Reading the branch…".into(),
        Of::Mine | Of::MyAgent => "Reading the files…".into(),
        Of::GuestOf(id) => match a_guest(workspace, id) {
            Some(guest) if guest.on == workspace.me => "Reading the files…".into(),
            Some(guest) => format!("Asking {}'s computer…", called_so(&guest.on_name)),
            None => "Asking the other computer…".into(),
        },
        Of::Member(id) | Of::AgentOf(id) => {
            let name = workspace.member(id).map_or("the other", |member| member.name.as_str());
            match name {
                "the other" => "Asking the other computer…".into(),
                name => format!("Asking {name}'s computer…"),
            }
        }
    }
}

/// Where the repositories of a branch are that the computer of another member has, and that the
/// own agent works there. Each has its name in front where the branch has more than one.
pub fn there(workspace: &Workspace, branch: &Branch) -> Vec<String> {
    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    for repo in branch.repos.iter().filter(|repo| !repo.connected) {
        let Some(known) = workspace.repo(&repo.repo) else {
            continue;
        };
        let Some(line) = core_words::in_branch(known, workspace.takes_part()) else {
            continue;
        };
        match lines.iter_mut().find(|(known, _)| *known == line) {
            Some((_, names)) => names.push(known.name.clone()),
            None => lines.push((line, vec![known.name.clone()])),
        }
    }
    let several = branch.repos.len() > 1;
    let line = |(line, names): (String, Vec<String>)| match several {
        true => format!("{}: {line}", listed(&names)),
        false => line,
    };
    lines.into_iter().map(line).collect()
}

/// "deployment is not on this computer.", of the repositories of a branch that are not connected
/// and that no other computer is known to have ([`there`]).
pub fn not_here(workspace: &Workspace, branch: &Branch) -> Option<String> {
    let is_there = |repo: &Repo| repo.elsewhere.is_some();
    let missing = branch.repos.iter().filter(|repo| !repo.connected);
    let missing = missing.filter(|repo| !workspace.repo(&repo.repo).is_some_and(is_there));
    let names: Vec<String> = missing
        .map(|repo| workspace.repo_name(&repo.repo).to_string())
        .collect();
    match names.len() {
        0 => None,
        1 => Some(format!("{} is not on this computer.", names[0])),
        _ => Some(format!("{} are not on this computer.", listed(&names))),
    }
}

/// How far the last push or pull request of a repository got. What did not work in a branch that
/// was closed afterwards is over: nothing is opened there, so there is nothing to try again.
pub fn publishing<'a>(branch: &Branch, repo: &'a BranchRepo) -> Option<&'a Publishing> {
    let told = repo.publishing.as_ref();
    told.filter(|publishing| branch.is_open() || publishing.state == "working")
}

// ------------------------------------------------------------------------------------------
// The own copy
// ------------------------------------------------------------------------------------------

/// What can be done about a [`Line`]. The names are ids of repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Makes the own copy in these repositories.
    Copy(Vec<String>),
    /// Shows these folders of this computer in the Finder.
    Show(Vec<String>),
    /// Sends what is new in the own copy, in that of the own agent, or in the folder of a
    /// member's agent that works here.
    Send {
        repos: Vec<String>,
        whose: Whose,
    },
    /// Removes the folder of a member's agent from this computer.
    Remove {
        repos: Vec<String>,
        /// The fingerprint of the member.
        member: String,
        /// Whose agent it is, inside a sentence: "Tomo's agent".
        name: String,
    },
    /// Gives up what the own agent left in its copy.
    Undo {
        repos: Vec<String>,
        files: i64,
    },
    /// Stops the run of the own agent.
    StopAgent,
    /// Begins to fix the lines that two changed; `Done` ends it, `Stop` takes it back.
    Fix(String),
    Stop(String),
    Done(String),
}

/// A sentence about the own changes, and what can be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// More about it, for who points at it.
    pub tip: Option<String>,
    /// The person has to do something, or it stays as it is.
    pub warn: bool,
    pub acts: Vec<Act>,
}

impl Line {
    fn quiet(text: impl Into<String>, acts: Vec<Act>) -> Self {
        Self {
            text: text.into(),
            tip: None,
            warn: false,
            acts,
        }
    }

    fn warn(text: impl Into<String>, acts: Vec<Act>) -> Self {
        Self {
            text: text.into(),
            tip: None,
            warn: true,
            acts,
        }
    }
}

/// The copies of one owner that are in a state, with their repositories.
fn copies<'a>(branch: &'a Branch, agent: bool, state: &str) -> Vec<(&'a BranchRepo, &'a WorkCopy)> {
    copies_in(branch, agent, &[state])
}

fn copies_in<'a>(branch: &'a Branch, agent: bool, states: &[&str]) -> Vec<(&'a BranchRepo, &'a WorkCopy)> {
    let mut copies = copies_of(branch, agent);
    copies.retain(|(_, copy)| states.contains(&copy.state.as_str()) && !is_lost(copy));
    copies
}

/// A copy that Argus cannot look at any more: its repository was moved, or its branch deleted by
/// hand. The engine counts no file in it and says why. Nothing can be sent from it, and nothing
/// says that there is nothing in it.
fn is_lost(copy: &WorkCopy) -> bool {
    let why = copy.why.as_deref().is_some_and(|why| !why.trim().is_empty());
    copy.state == copy::CHANGED && copy.files == 0 && copy.stays.is_empty() && why
}

fn copies_of(branch: &Branch, agent: bool) -> Vec<(&BranchRepo, &WorkCopy)> {
    let mut copies = Vec::new();
    for repo in &branch.repos {
        let copy = if agent { &repo.agent_copy } else { &repo.copy };
        copies.extend(copy.as_ref().map(|copy| (repo, copy)));
    }
    copies
}

/// "2 files in web and 1 file in api".
fn counts(workspace: &Workspace, copies: &[(&BranchRepo, &WorkCopy)]) -> String {
    let count = |(repo, copy): &(&BranchRepo, &WorkCopy)| {
        format!("{} in {}", files(copy.files), workspace.repo_name(&repo.repo))
    };
    listed(&copies.iter().map(count).collect::<Vec<_>>())
}

/// "It is not sent." of one file, "They are not sent." of more. Somebody who was made a viewer has
/// no way to send them any more, and reads why.
fn not_sent(workspace: &Workspace, copies: &[(&BranchRepo, &WorkCopy)]) -> &'static str {
    let one = copies.iter().map(|(_, copy)| copy.files).sum::<i64>() == 1;
    match (workspace.takes_part() || workspace.removed, one) {
        (true, true) => "It is not sent.",
        (true, false) => "They are not sent.",
        (false, true) => "A viewer cannot send it. It stays on this computer.",
        (false, false) => "A viewer cannot send them. They stay on this computer.",
    }
}

fn ids(copies: &[(&BranchRepo, &WorkCopy)]) -> Vec<String> {
    copies.iter().map(|(repo, _)| repo.repo.clone()).collect()
}

fn folders(copies: &[(&BranchRepo, &WorkCopy)]) -> Vec<String> {
    let folders = copies.iter().map(|(_, copy)| copy.worktree.clone());
    folders.filter(|folder| !folder.is_empty()).collect()
}

/// The changed files in the copies of one owner that Argus never sends, with the reasons. Each
/// has the name of its repository in front where that owner has more than one copy.
pub fn stays(workspace: &Workspace, branch: &Branch, agent: bool) -> Vec<LeftOut> {
    let copies = copies_of(branch, agent);
    let several = copies.len() > 1;
    let mut found = Vec::new();
    for (repo, copy) in copies {
        let front = match several {
            true => format!("{}/", workspace.repo_name(&repo.repo)),
            false => String::new(),
        };
        found.extend(copy.stays.iter().map(|file| LeftOut {
            path: format!("{front}{}", file.path),
            why: file.why.clone(),
        }));
    }
    found
}

/// "1 file stays on this computer: .env". Nobody else can see that such a file is missing.
pub fn stay_words(stays: &[LeftOut], agent: bool) -> Option<String> {
    let mut names: Vec<String> = stays.iter().take(NAMED).map(|file| file.path.clone()).collect();
    let more = stays.len() - names.len();
    if more > 0 {
        names.push(format!("{more} more"));
    }
    let whose = if agent { " of your agent" } else { "" };
    let stay = if stays.len() == 1 { "stays" } else { "stay" };
    let count = files(stays.len() as i64);
    (!stays.is_empty()).then(|| format!("{count}{whose} {stay} on this computer: {}", listed(&names)))
}

/// The line about them, with their folders unless one of `lines` shows them already.
fn stay_line(workspace: &Workspace, branch: &Branch, agent: bool, lines: &[Line]) -> Option<Line> {
    let files = stays(workspace, branch, agent);
    let text = stay_words(&files, agent)?;
    let mut copies = copies_of(branch, agent);
    copies.retain(|(_, copy)| !copy.stays.is_empty());
    let mut folders = folders(&copies);
    folders.retain(|folder| {
        let mut acts = lines.iter().flat_map(|line| &line.acts);
        !acts.any(|act| matches!(act, Act::Show(shown) if shown.contains(folder)))
    });
    let show = (!folders.is_empty()).then_some(Act::Show(folders));
    let whys = files.iter().filter(|file| !file.why.trim().is_empty()).take(WHYS);
    let whys: Vec<String> = whys.map(|file| format!("{}: {}", file.path, file.why)).collect();
    Some(Line {
        tip: (!whys.is_empty()).then(|| whys.join("\n")),
        ..Line::quiet(text, show.into_iter().collect())
    })
}

/// What the foot of the page says: the own copy first, then what the own agent left. A person
/// always has a line, for without a copy nothing can be changed here. Changes that do not fit are
/// in [`troubles`].
pub fn own(workspace: &Workspace, branch: &Branch, listening: bool) -> Vec<Line> {
    let (may, open) = (workspace.takes_part(), branch.is_open());
    let mut lines = Vec::new();
    // Why the branch does not come on in a repository stands first, in the place of the lines that
    // say of a copy there that it is up to date, or that something comes or goes now.
    let hindered = hindered(workspace, branch);
    let comes_on = |repo: &BranchRepo| !hindered.iter().any(|(other, _)| other.repo == repo.repo);
    for (repo, why) in &hindered {
        let left_out = |copy: &&WorkCopy| {
            copy.state == copy::SAME || copy.state == copy::AHEAD || (copy.state == copy::BEHIND && copy.why.is_none())
        };
        let copy = repo.copy.as_ref().filter(left_out);
        let show = copy.map(|copy| Act::Show(vec![copy.worktree.clone()]));
        let text = format!("{}: {why}", workspace.repo_name(&repo.repo));
        lines.push(Line::warn(text, show.into_iter().collect()));
    }
    for (agent, whose) in [(false, "Your copy of"), (true, "The copy of your agent in")] {
        for (repo, copy) in copies_of(branch, agent).into_iter().filter(|(_, copy)| is_lost(copy)) {
            let why = sentence(copy.why.as_deref().unwrap_or_default());
            let text = format!("{whose} {}: {why}", workspace.repo_name(&repo.repo));
            lines.push(Line::warn(text, vec![Act::Show(vec![copy.worktree.clone()])]));
        }
    }
    let begun: Vec<&BranchRepo> = branch
        .repos
        .iter()
        .filter(|r| r.connected && r.line.is_some())
        .collect();
    let without: Vec<&BranchRepo> = begun.iter().copied().filter(|repo| repo.copy.is_none()).collect();
    if may && open && !without.is_empty() {
        let repos: Vec<String> = without.iter().map(|repo| repo.repo.clone()).collect();
        let text = match branch.repos.iter().any(|repo| repo.copy.is_some()) {
            false => "You have no copy of this branch.".to_string(),
            true => format!("You have no copy of {}.", listed(&workspace.repo_names(&repos))),
        };
        lines.push(Line::quiet(text, vec![Act::Copy(repos)]));
    }
    let changed = copies(branch, false, copy::CHANGED);
    if !changed.is_empty() {
        let text = format!(
            "You changed {}. {}",
            counts(workspace, &changed),
            not_sent(workspace, &changed)
        );
        let mut acts = vec![Act::Show(folders(&changed))];
        if may && open {
            acts.push(Act::Send {
                repos: ids(&changed),
                whose: Whose::Mine,
            });
        }
        lines.push(Line::quiet(text, acts));
    }
    // Newer changes come into a copy by themselves, unless something in it is in their way.
    for (repo, copy) in copies_in(branch, false, &[copy::BEHIND, copy::CHANGED, copy::AHEAD]) {
        let name = workspace.repo_name(&repo.repo);
        let show = vec![Act::Show(vec![copy.worktree.clone()])];
        match copy.why.as_deref().map(str::trim).filter(|why| !why.is_empty()) {
            // The line about its files shows the folder already.
            Some(why) if copy.state == copy::CHANGED => {
                lines.push(Line::warn(
                    format!("Your copy of {name} is behind: {}", sentence(why)),
                    Vec::new(),
                ));
            }
            Some(why) => lines.push(Line::warn(
                format!("Your copy of {name} is behind: {}", sentence(why)),
                show,
            )),
            None if copy.state == copy::BEHIND && comes_on(repo) => {
                lines.push(Line::quiet(
                    format!("Newer changes come into your copy of {name} now."),
                    show,
                ));
            }
            None => {}
        }
    }
    for (repo, _) in copies(branch, false, copy::AHEAD) {
        let name = workspace.repo_name(&repo.repo);
        let text = match &repo.waits_for {
            // Whose computer is away nobody can say from here then.
            Some(_) if !listening => format!("What you sent in {name} waits until your team link is on."),
            Some(whose) => format!("What you sent in {name} waits for {whose}'s computer."),
            None if !comes_on(repo) => continue,
            None => format!("What you sent in {name} goes into the branch now."),
        };
        lines.push(Line::quiet(text, Vec::new()));
    }
    if !copies(branch, false, copy::WORKING).is_empty() {
        lines.push(Line::quiet("Your agent works in your copy.", vec![Act::StopAgent]));
    }
    // Beside another line, or a copy that has none here (its changes do not fit), it says which
    // one: its folder is to be found too.
    let mut same = copies(branch, false, copy::SAME);
    same.retain(|(repo, _)| comes_on(repo));
    // A copy whose repository was disconnected here is looked at by nobody: that it is up to date
    // is not known, nor whether there is something in it that was not sent.
    let (same, unseen): (Vec<_>, Vec<_>) = same
        .into_iter()
        .partition(|(repo, _)| repo.connected || workspace.removed);
    for (repo, copy) in unseen {
        let name = workspace.repo_name(&repo.repo);
        let text = format!("{name} is not connected here. Argus does not look at your copy there.");
        lines.push(Line::quiet(text, vec![Act::Show(vec![copy.worktree.clone()])]));
    }
    if !same.is_empty() {
        let names = listed(&workspace.repo_names(&ids(&same)));
        let alone = lines.is_empty() && same.len() == copies_of(branch, false).len();
        let text = match (alone, same.len()) {
            (true, _) => "Your copy is up to date.".to_string(),
            (false, 1) => format!("Your copy of {names} is up to date."),
            (false, _) => format!("Your copies of {names} are up to date."),
        };
        lines.push(Line::quiet(text, vec![Act::Show(folders(&same))]));
    }
    lines.extend(stay_line(workspace, branch, false, &lines));
    // A run that was stopped or failed sends nothing: the person looks at what it left.
    let left = copies(branch, true, copy::CHANGED);
    if !left.is_empty() {
        let text = format!(
            "Your agent left {}. {}",
            counts(workspace, &left),
            not_sent(workspace, &left)
        );
        let mut acts = vec![Act::Show(folders(&left))];
        if may {
            acts.push(Act::Undo {
                repos: ids(&left),
                files: left.iter().map(|(_, copy)| copy.files).sum(),
            });
        }
        if may && open {
            acts.push(Act::Send {
                repos: ids(&left),
                whose: Whose::MyAgent,
            });
        }
        lines.push(Line::warn(text, acts));
    }
    // Undoing leaves them where they are as well: nobody has a second one.
    if !agent_works(branch) {
        lines.extend(stay_line(workspace, branch, true, &lines));
    }
    lines
}

/// The folders on this computer in which agents of members work on the branch: each has files that
/// nobody sent, or can go. One where a run goes on now has a line of its own, with "Stop".
pub fn guests(workspace: &Workspace, branch: &Branch) -> Vec<Line> {
    let mut found: Vec<(&GuestCopy, Vec<(&BranchRepo, &GuestCopy)>)> = Vec::new();
    for repo in &branch.repos {
        let here = repo.guests.iter().filter(|guest| guest.on == workspace.me);
        // What is being fixed in one stands with the conflicts.
        let quiet = |guest: &&GuestCopy| ![copy::WORKING, copy::FIXING].contains(&guest.state.as_str());
        for guest in here.filter(quiet) {
            let same = |(first, _): &&mut (&GuestCopy, Vec<_>)| {
                first.member == guest.member && is_sent(first) == is_sent(guest) && first.why == guest.why
            };
            match found.iter_mut().find(same) {
                Some((_, all)) => all.push((repo, guest)),
                None => found.push((guest, vec![(repo, guest)])),
            }
        }
    }
    let may = workspace.takes_part();
    let line = |(first, all): (&GuestCopy, Vec<(&BranchRepo, &GuestCopy)>)| {
        let who = core_words::agent(&first.name);
        let repos: Vec<String> = all.iter().map(|(repo, _)| repo.repo.clone()).collect();
        let folders = all.iter().filter_map(|(_, guest)| guest.worktree.clone());
        let folders: Vec<String> = folders.filter(|folder| !folder.trim().is_empty()).collect();
        let mut acts: Vec<Act> = (!folders.is_empty())
            .then_some(Act::Show(folders))
            .into_iter()
            .collect();
        if may {
            acts.push(Act::Remove {
                repos: repos.clone(),
                member: first.member.clone(),
                name: core_words::inside(&who),
            });
        }
        let count: i64 = all.iter().map(|(_, guest)| guest.files.max(0)).sum();
        let why = first.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
        let why = why.map(|why| format!(" {}", sentence(why))).unwrap_or_default();
        if is_sent(first) || count == 0 {
            let names = listed(&workspace.repo_names(&repos));
            let has = format!("{who} has a folder for {names} on this computer.");
            return match is_sent(first) {
                true => Line::quiet(format!("{has} Everything in it is sent."), acts),
                false => Line::quiet(format!("{has} Something in it is not in the branch yet.{why}"), acts),
            };
        }
        if may && branch.is_open() {
            acts.push(Act::Send {
                repos,
                whose: Whose::Guest(first.member.clone()),
            });
        }
        let count = |(repo, guest): &(&BranchRepo, &GuestCopy)| {
            format!("{} in {}", files(guest.files), workspace.repo_name(&repo.repo))
        };
        let counts = listed(&all.iter().map(count).collect::<Vec<_>>());
        let sent = match all.iter().map(|(_, guest)| guest.files).sum::<i64>() {
            1 => "It is not sent.",
            _ => "They are not sent.",
        };
        Line::warn(format!("{who} left {counts} on this computer. {sent}{why}"), acts)
    };
    found.into_iter().map(line).collect()
}

/// Nothing of the agent is only in this folder. Newer changes come into it before its next run.
fn is_sent(guest: &GuestCopy) -> bool {
    let why = guest.why.as_deref().is_some_and(|why| !why.trim().is_empty());
    guest.files <= 0 && !why && [copy::SAME, copy::BEHIND].contains(&guest.state.as_str())
}

/// The own copies of a branch, to remove or to show: the repository and the folder.
pub fn own_folders(branch: &Branch) -> Vec<(String, String)> {
    let of = |repo: &BranchRepo| Some((repo.repo.clone(), repo.copy.as_ref()?.worktree.clone()));
    branch.repos.iter().filter_map(of).collect()
}

// ------------------------------------------------------------------------------------------
// Changes that do not fit
// ------------------------------------------------------------------------------------------

/// The changes of a branch that did not go into it. `line`: a sentence and what can be done;
/// `repo`: where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub repo: String,
    pub line: Line,
}

/// The folder on this computer in which something is being fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fixing<'a> {
    folder: &'a str,
    marked: &'a [String],
    /// The own agent does it.
    by_agent: bool,
}

/// Where somebody fixes something in a repository: in the own copy, in that of the agent, or in
/// the folder of a member's agent that gave it up. While that agent tries, it is not among them.
fn fixing<'a>(workspace: &Workspace, repo: &'a BranchRepo) -> Option<Fixing<'a>> {
    let fixing = |copy: &&WorkCopy| copy.state == copy::FIXING;
    let mut copies = [&repo.copy, &repo.agent_copy].into_iter().flatten();
    let own = copies.find(fixing).map(|copy| Fixing {
        folder: &copy.worktree,
        marked: &copy.marked,
        by_agent: copy.by.as_deref() == Some("agent"),
    });
    let left = |guest: &&GuestCopy| {
        guest.on == workspace.me && guest.state == copy::FIXING && guest.by.as_deref() != Some("agent")
    };
    own.or_else(|| {
        repo.guests.iter().find(left).map(|guest| Fixing {
            folder: guest.worktree.as_deref().unwrap_or_default(),
            marked: &guest.marked,
            by_agent: false,
        })
    })
}

/// What to do while the marks are in the files.
pub const REMOVE_MARKS: &str = "Open the files in your editor, keep the right lines and remove the marks.";

/// What is said while a person fixes: the files that still have marks, as the engine counted them
/// last.
pub fn marked_words(repo: &str, marked: &[String]) -> String {
    match marked {
        [] => format!("No file in {repo} has marks any more. Look at them once more, then click Done."),
        files => format!("{REMOVE_MARKS} Still marked: {}", files.join(", ")),
    }
}

/// Everything that did not go into the branch: the own changes first, each with what can be done,
/// then those of the others.
pub fn troubles(workspace: &Workspace, branch: &Branch) -> Vec<Trouble> {
    if !branch.is_open() || workspace.removed {
        return Vec::new();
    }
    let may = workspace.takes_part();
    let (mut mine, mut theirs) = (Vec::new(), Vec::new());
    for repo in &branch.repos {
        let id = &repo.repo;
        let name = workspace.repo_name(id);
        let trouble = |line: Line| Trouble { repo: id.clone(), line };
        let fixing = fixing(workspace, repo);
        if let Some(copy) = fixing.filter(|_| may) {
            mine.push(trouble(match copy.by_agent {
                true => Line::warn(
                    format!("Your agent is fixing lines in {name} that others changed too."),
                    vec![Act::StopAgent],
                ),
                false => Line::warn(
                    marked_words(name, copy.marked),
                    vec![
                        Act::Show(vec![copy.folder.to_string()]),
                        Act::Stop(id.clone()),
                        Act::Done(id.clone()),
                    ],
                ),
            }));
        }
        for conflict in &repo.conflicts {
            if !conflict.mine {
                theirs.push(trouble(Line::quiet(their_conflict(name, conflict), Vec::new())));
            } else if fixing.is_none() {
                let act = match (may, conflict.by_agent) {
                    (false, _) => Vec::new(),
                    (true, true) => vec![Act::StopAgent],
                    (true, false) => vec![Act::Fix(id.clone())],
                };
                let maker = made_by(workspace, repo, conflict.from_name.as_deref());
                mine.push(trouble(Line::warn(my_conflict(name, conflict, maker), act)));
            }
        }
        for stuck in &repo.stuck {
            let why = sentence(&stuck.why);
            if stuck.member == workspace.me {
                let whose = match &stuck.from_name {
                    Some(name) => the_changes_of(&core_words::agent(name)),
                    None if stuck.agent => "Your agent's changes".to_string(),
                    None => "Your changes".to_string(),
                };
                let folder = if stuck.agent { &repo.agent_copy } else { &repo.copy };
                let folder = folder.as_ref().filter(|_| stuck.from_name.is_none());
                let show = folder.map(|copy| Act::Show(vec![copy.worktree.clone()]));
                let text = format!("{whose} in {name} are not in this branch. {why}");
                mine.push(trouble(Line::warn(text, show.into_iter().collect())));
            } else {
                let whose = whose(&stuck.name, stuck.agent);
                let text = format!("{whose} changes in {name} are not in this branch yet. {why}");
                theirs.push(trouble(Line::quiet(text, Vec::new())));
            }
        }
    }
    mine.append(&mut theirs);
    mine
}

/// A sentence of the engine, with a full stop and without the marks of code.
pub fn sentence(text: &str) -> String {
    match text.replace('`', "").trim() {
        "" => "The reason is not known.".into(),
        text if text.ends_with(['.', '!', '?']) => text.into(),
        text => format!("{text}."),
    }
}

/// `maker`: the agent of a member who made them.
fn my_conflict(repo: &str, conflict: &Conflict, maker: Option<String>) -> String {
    let whose = maker.map_or_else(|| "Your changes".to_string(), |maker| the_changes_of(&maker));
    let touched = format!(
        "{whose} and newer ones in the branch touch the same lines in {repo}: {}.",
        conflict.files.join(", ")
    );
    match conflict.by_agent {
        true => format!("{touched} Your agent is fixing it."),
        false => touched,
    }
}

fn their_conflict(repo: &str, conflict: &Conflict) -> String {
    let (name, count) = (&conflict.name, conflict.files.len() as i64);
    let fit = if count == 1 { "does" } else { "do" };
    let fixes = match conflict.by_agent {
        true => format!("{name}'s agent is fixing it."),
        // The engine says when an agent does it: here the person has to.
        false => format!("{name} fixes {}.", if count == 1 { "it" } else { "them" }),
    };
    format!(
        "{name}'s changes are not in this branch yet: {} in {repo} {fit} not fit. {fixes}",
        files(count)
    )
}

#[cfg(test)]
#[path = "words_tests.rs"]
mod tests;
