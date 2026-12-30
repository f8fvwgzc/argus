//! What the pages of a workspace say, worked out from the answers of the engine. Nothing here
//! draws.
//!
//! - [`rows`]: the channel as rows: a line where the day changes, the words of a person or an
//!   agent, and the facts Argus wrote down.
//! - [`is_mine`]: which post stands at the right.
//! - [`unread`]: how many posts came since the channel was read.
//! - [`branch_state`]: what can be done with a shared branch.
//! - [`standing`]: what became of the workspace (this computer was removed, the admin left).
//! - [`asked_to_join`]: which requests of this computer to join are listed, and [`joining_line`]
//!   how each stands.
//! - [`wants_to_join`]: who asks to be let into a workspace of this computer.
//! - [`waits`], [`waits_words`], [`agents_at_work`]: what the icon of the workspaces and the
//!   menu-bar panel say of all workspaces together.
//! - The short texts of the panel and the lists: [`running`], [`files`], [`work_of`],
//!   [`fingerprint`].

use std::collections::BTreeMap;

use crate::api::team::{
    self, Author, JoinRequest, Joining, Member, MemberWorktree, Post, Running, Shared, TeamStatus, unix_of,
};
use crate::ui::widgets::{DotState, LocalTime, MONTHS, day_number};

/// After this many seconds of silence the same speaker gets the name line again.
const NAME_AGAIN_AFTER: i64 = 300;

/// A row of the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// The day the rows under it are of: "Today", "Yesterday", "Dec 3", "Dec 3, 2025".
    Day { day: i64, label: String },
    /// What Argus wrote down: somebody joined, a task started, a branch was shared.
    Fact { seq: i64, text: String },
    /// What the person at this computer said.
    Mine { seq: i64, text: String },
    /// What somebody else said, or an agent (also the agent of this computer).
    Said {
        seq: i64,
        /// The name line; empty when the row before is by the same speaker.
        who: String,
        agent: bool,
        /// The time, "14:32".
        when: String,
        text: String,
    },
}

/// The post is the own words of the person at this computer: it stands at the right. A note of
/// this computer's agent does not: the agent wrote it, and it has the agent's name.
pub fn is_mine(post: &Post) -> bool {
    post.author.me && post.author.kind == team::author::PERSON && !is_fact(post)
}

/// The post is a fact that Argus wrote down, not somebody's words.
fn is_fact(post: &Post) -> bool {
    use team::post::{DONE, JOINED, LEFT, SHARED, STARTED};
    post.author.kind == team::author::ARGUS || matches!(post.kind.as_str(), STARTED | DONE | SHARED | JOINED | LEFT)
}

/// The post is the words of a person or an agent. A kind this version does not know is: its
/// text is shown as it is.
pub fn is_words(post: &Post) -> bool {
    !is_fact(post)
}

/// The name of an agent as it is written.
pub fn agent_name(agent: &str) -> String {
    let mut letters = agent.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => "Agent".into(),
    }
}

/// Who says something, as the name line has it: "Bat", "Bat's agent", "Your agent". The program
/// behind an agent stands small beside it.
pub fn speaker(author: &Author) -> String {
    let name = match author.name.trim() {
        "" => "Someone",
        name => name,
    };
    if author.kind != team::author::AGENT {
        return name.to_string();
    }
    match author.me {
        true => "Your agent".into(),
        false => format!("{name}'s agent"),
    }
}

/// "3 files", "1 file".
pub fn files(count: i64) -> String {
    match count {
        1 => "1 file".into(),
        n => format!("{} files", n.max(0)),
    }
}

/// "task 2 of 5", "task 2", or nothing.
fn task_words(task: Option<i64>, of: Option<i64>) -> Option<String> {
    match (task.filter(|n| *n > 0), of.filter(|n| *n > 0)) {
        (Some(task), Some(of)) => Some(format!("task {task} of {of}")),
        (Some(task), None) => Some(format!("task {task}")),
        _ => None,
    }
}

/// The line of a fact, made here from what the post names; `None` for somebody's words. A fact
/// of a kind this version does not know is the text the engine gave it.
///
/// Who joined, left or was removed is in the engine's sentence alone ("Tomo joined as a
/// viewer.", "Tomo was removed."): the author of such a post is the admin's computer, which
/// wrote it down, not the member it is about. So that sentence is shown as it is.
pub fn line_of(post: &Post) -> Option<String> {
    if !is_fact(post) {
        return None;
    }
    let who = match (post.author.me, post.author.name.trim()) {
        (true, _) => "You",
        (false, "") => "Someone",
        (false, name) => name,
    };
    let refs = &post.refs;
    let issue = refs.issue.map(|issue| format!("issue {issue}"));
    let task = task_words(refs.task, refs.of);
    let changed = refs.files.filter(|n| *n > 0).map(files);
    let joined = |parts: Vec<Option<String>>| parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let line = match post.kind.as_str() {
        team::post::JOINED | team::post::LEFT if !post.text.trim().is_empty() => post.text.trim().to_string(),
        team::post::JOINED => format!("{who} joined"),
        team::post::LEFT => format!("{who} left"),
        team::post::STARTED => match (&issue, &task) {
            (None, None) => format!("{who} started a run"),
            _ => format!("{who} started {}", joined(vec![issue, task])),
        },
        team::post::DONE => match (&issue, &task) {
            (None, None) => joined(vec![Some(format!("{who} finished a run")), changed]),
            _ => format!("{who} finished {}", joined(vec![issue, task, changed])),
        },
        team::post::SHARED => match refs.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(branch) => joined(vec![Some(format!("{who} shared {branch}")), changed]),
            None => format!("{who} shared a branch"),
        },
        team::post::REPO | team::post::BRANCH | team::post::PULL => done_by(who, post.text.trim()),
        _ => post.text.trim().to_string(),
    };
    Some(line)
}

/// What the engine writes of a repository, a branch or a pull request begins with what was done
/// ("Made the branch #fix-login in web."): who did it stands before it here. A sentence about
/// the thing itself ("Pull request 12 for #fix-login is merged.") stays as it is.
fn done_by(who: &str, text: &str) -> String {
    const DONE: [&str; 6] = ["Added", "Closed", "Made", "Opened", "Removed", "Renamed"];
    match text.split_once(' ').filter(|(first, _)| DONE.contains(first)) {
        Some((done, rest)) => format!("{who} {} {rest}", done.to_lowercase()),
        None => text.to_string(),
    }
}

/// The moment of a post as the clock of this computer shows it.
pub type Local<'a> = &'a dyn Fn(i64) -> Option<LocalTime>;

/// When something is or was, on the clock of this computer: `at 14:02`, `tomorrow, 14:02`,
/// `yesterday, 14:02`, `on Dec 3, 14:02`.
pub fn moment(at: i64, now: i64, local: Local) -> Option<String> {
    let (time, today) = (local(at)?, local(now)?);
    let clock = format!("{:02}:{:02}", time.hour, time.minute);
    let day = |t: &LocalTime| day_number(t.year, t.month, t.day);
    Some(match day(&time) - day(&today) {
        0 => format!("at {clock}"),
        1 => format!("tomorrow, {clock}"),
        -1 => format!("yesterday, {clock}"),
        _ => format!("on {} {}, {clock}", MONTHS[time.month as usize - 1], time.day),
    })
}

/// The label of a day line.
fn day_label(day: &LocalTime, today: Option<&LocalTime>) -> String {
    let number = |t: &LocalTime| day_number(t.year, t.month, t.day);
    let month = MONTHS[(day.month.clamp(1, 12) - 1) as usize];
    match today {
        Some(today) if number(today) == number(day) => "Today".into(),
        Some(today) if number(today) - number(day) == 1 => "Yesterday".into(),
        Some(today) if today.year == day.year => format!("{month} {}", day.day),
        _ => format!("{month} {}, {}", day.day, day.year),
    }
}

/// The channel as the page shows it, oldest first. `now` and `local` are the clock: the day
/// lines and the times are in the time of this computer.
pub fn rows(posts: &[Post], now: i64, local: Local) -> Vec<Row> {
    let today = local(now);
    let mut rows = Vec::with_capacity(posts.len() + 2);
    let mut last_day = None;
    // Who said the row before, and when: the same speaker gets one name line for a run of posts.
    let mut before: Option<(String, String, Option<String>, i64)> = None;
    for post in posts {
        let at = unix_of(&post.at);
        let time = at.and_then(local);
        if let Some(time) = &time {
            let day = day_number(time.year, time.month, time.day);
            if last_day != Some(day) {
                rows.push(Row::Day {
                    day,
                    label: day_label(time, today.as_ref()),
                });
                (last_day, before) = (Some(day), None);
            }
        }
        if let Some(text) = line_of(post) {
            before = None;
            if !text.is_empty() {
                rows.push(Row::Fact { seq: post.seq, text });
            }
            continue;
        }
        if post.text.trim().is_empty() {
            continue;
        }
        if is_mine(post) {
            before = None;
            rows.push(Row::Mine {
                seq: post.seq,
                text: post.text.clone(),
            });
            continue;
        }
        let author = &post.author;
        let by = (author.member.clone(), author.kind.clone(), author.agent.clone());
        let at = at.unwrap_or(0);
        let goes_on = before.as_ref().is_some_and(|(member, kind, agent, then)| {
            (member, kind, agent) == (&by.0, &by.1, &by.2) && at - then < NAME_AGAIN_AFTER
        });
        rows.push(Row::Said {
            seq: post.seq,
            who: if goes_on { String::new() } else { speaker(author) },
            agent: author.kind == team::author::AGENT,
            when: time.map_or(String::new(), |t| format!("{:02}:{:02}", t.hour, t.minute)),
            text: post.text.clone(),
        });
        before = Some((by.0, by.1, by.2, at));
    }
    rows
}

/// How many posts came since the channel was read. `seen`: the number of the last post that was
/// read, `None` when the channel was never opened here: then nothing counts as unread, because
/// what was said before this computer looked is not news.
pub fn unread(last_seq: i64, seen: Option<i64>) -> usize {
    match seen {
        Some(seen) => (last_seq - seen).max(0) as usize,
        None => 0,
    }
}

/// How many posts after the number `seen` name the person `me`: not those to the agent, and not
/// the own ones.
pub fn naming(posts: &[Post], me: &str, seen: i64) -> usize {
    let names = |post: &&Post| {
        let mut named = post.mentions.iter();
        post.seq > seen && !post.author.me && named.any(|name| !name.agent && name.member.as_deref() == Some(me))
    };
    posts.iter().filter(names).count()
}

/// What can be done with a shared branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Branch {
    /// This computer shared it.
    Mine,
    /// A teammate offers it; nothing of it is here.
    Offered,
    /// It is on its way: the bytes that came.
    Fetching(i64),
    /// It did not arrive: why.
    Failed(String),
    /// It was fetched, and its owner shared newer commits since: what is here is the older
    /// commit, and it can be fetched again.
    Newer,
    /// It is here and can be opened in a worktree.
    Fetched,
    /// It is opened: the name of the worktree.
    Opened(String),
}

/// What the row of a branch says under its button when newer commits are on offer.
pub const NEWER: &str = "New commits since your fetch";

/// The state of a shared branch. What is on its way or failed counts before what came earlier:
/// a branch that is fetched again shows the new transfer. A branch whose owner shared it again
/// after more commits is offered again, whether it was opened or not: what was fetched is not
/// what is shared now.
pub fn branch_state(shared: &Shared) -> Branch {
    if shared.mine {
        return Branch::Mine;
    }
    if let Some(transfer) = &shared.transfer {
        match transfer.state.as_str() {
            team::state::FETCHING => return Branch::Fetching(transfer.bytes.max(0)),
            team::state::FAILED => {
                let why = transfer.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
                return Branch::Failed(why.unwrap_or("The transfer stopped.").to_string());
            }
            _ => {}
        }
    }
    let newer = |fetched: &team::Fetched| {
        let (here, offered) = (fetched.head.trim(), shared.head.trim());
        !here.is_empty() && !offered.is_empty() && here != offered
    };
    if shared.fetched.as_ref().is_some_and(newer) {
        return Branch::Newer;
    }
    match (&shared.worktree, &shared.fetched) {
        (Some(folder), _) if !folder.trim().is_empty() => Branch::Opened(folder_name(folder)),
        (_, Some(_)) => Branch::Fetched,
        _ => Branch::Offered,
    }
}

/// The button of an opened branch whose worktree is behind what was fetched since.
pub const UPDATE: &str = "Update worktree";
/// What is said when the worktree was moved forward.
pub const UPDATED: &str = "The worktree is at the fetched commit now.";

/// A fetch of this branch leaves a worktree behind: it stands on the commit it was opened at,
/// and only the engine's `open` moves it forward.
pub fn fetch_leaves_behind(shared: &Shared) -> bool {
    !shared.mine
        && shared
            .worktree
            .as_deref()
            .is_some_and(|folder| !folder.trim().is_empty())
}

/// Whether the row offers to move the worktree forward: it is opened, nothing newer is on
/// offer or on its way, and this app fetched over the worktree (`behind`). The engine does not
/// say at which commit a worktree is, so the app knows it only of its own fetches.
pub fn update_offered(shared: &Shared, behind: bool) -> bool {
    behind && matches!(branch_state(shared), Branch::Opened(_))
}

/// The last part of a folder's path.
pub fn folder_name(folder: &str) -> String {
    let trimmed = folder.trim().trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).to_string()
}

/// What an agent of a member does: "Codex · issue 12 · task 2 of 5".
pub fn running(run: &Running) -> String {
    let mut parts = vec![agent_name(&run.agent)];
    if run.issue > 0 {
        parts.push(format!("issue {}", run.issue));
    }
    parts.extend(task_words(Some(run.task), Some(run.of)));
    parts.join(" · ")
}

/// The worktree of a member the panel names: the one with changes, as the engine orders them
/// (the contract has no time for a worktree), or else the one it lists before the others.
pub fn work_of(member: &Member) -> Option<&MemberWorktree> {
    let changed = member
        .worktrees
        .iter()
        .find(|w| w.dirty || w.changed_count > 0 || !w.changed_files.is_empty());
    changed.or(member.worktrees.first())
}

/// How many files a worktree changed: the count of the engine, or the files it names.
pub fn changed_in(worktree: &MemberWorktree) -> i64 {
    worktree.changed_count.max(worktree.changed_files.len() as i64)
}

/// The role as the panel shows it.
pub fn role(role: &str) -> &str {
    match role {
        team::ADMIN => "Admin",
        team::PARTICIPANT => "Participant",
        team::VIEWER => "Viewer",
        other => other,
    }
}

/// A fingerprint in groups of four, as two people read it to each other. The first 16
/// characters stand for it where the whole does not fit: `short`.
pub fn fingerprint(fingerprint: &str, short: bool) -> String {
    let letters: Vec<char> = fingerprint.chars().filter(|c| !c.is_whitespace()).collect();
    let shown = if short {
        &letters[..letters.len().min(16)]
    } else {
        &letters[..]
    };
    let groups: Vec<String> = shown.chunks(4).map(|group| group.iter().collect()).collect();
    groups.join(" ")
}

/// A whole fingerprint in lines of eight groups, for a place too narrow for one line: two
/// people compare it line by line.
pub fn fingerprint_lines(fingerprint: &str) -> Vec<String> {
    let whole = self::fingerprint(fingerprint, false);
    let groups: Vec<&str> = whole.split(' ').filter(|group| !group.is_empty()).collect();
    groups.chunks(8).map(|line| line.join(" ")).collect()
}

/// Why a viewer cannot write.
pub const VIEWER_REASON: &str = "You are a viewer here. A viewer reads the chat and does not post.";
/// The line over the channel on a computer the admin removed.
pub const REMOVED: &str = "The admin removed this computer from the workspace. Your folders stay on this computer.";
/// The line over the channel after the admin left.
pub const CLOSED: &str = "The admin left this workspace. Nobody can be admitted or removed any more.";
/// What stands in the place of the message box on a computer the admin removed.
pub const REMOVED_REASON: &str = "This computer is no longer in the workspace. Nothing can be posted from here.";

/// The line over the channel that says what became of the workspace, when something did. A
/// removed computer is told that alone: what the admin did later does not reach it.
pub fn standing(removed: bool, closed: bool) -> Option<&'static str> {
    match (removed, closed) {
        (true, _) => Some(REMOVED),
        (false, true) => Some(CLOSED),
        (false, false) => None,
    }
}

/// What the role column says of a member: the role, or that the member left.
pub fn role_of(member: &Member) -> &str {
    match member.left {
        true => "Left",
        false => role(&member.role),
    }
}

/// How long a request to join that ended without letting this computer in stays listed, in
/// seconds.
pub const ENDED_SHOWN: i64 = 300;

/// The requests to join that are listed under "You asked to join" and in the sidebar: those that
/// still wait, and those that were refused or failed a short time ago. One that let this
/// computer in is not listed: its workspace is there. Nor is one that ended (a mistyped code)
/// when another one to the same workspace let it in. `ended`: when this app first saw each
/// request ended (the engine gives no time).
pub fn asked_to_join<'a>(joining: &'a [Joining], ended: &BTreeMap<String, i64>, now: i64) -> Vec<&'a Joining> {
    // The engine lists them in the order they were sent.
    let got_in_later = |at: usize, of: &Joining| {
        let same = |other: &Joining| (&other.host, &other.workspace_name) == (&of.host, &of.workspace_name);
        let mut later = joining[at + 1..].iter();
        later.any(|other| other.state == team::state::JOINED && same(other))
    };
    let shown = |(at, joining): &(usize, &Joining)| match joining.state.as_str() {
        team::state::JOINED => false,
        team::state::REFUSED | team::state::FAILED if got_in_later(*at, joining) => false,
        team::state::REFUSED | team::state::FAILED => ended.get(&joining.id).is_none_or(|at| now - at < ENDED_SHOWN),
        // Waiting, or a state of a later engine.
        _ => true,
    };
    let shown = joining.iter().enumerate().filter(shown);
    shown.map(|(_, joining)| joining).collect()
}

/// The address of a host without its port: what a person reads on the other computer.
pub fn host_of(host: &str) -> &str {
    let host = host.trim();
    match host.rsplit_once(':') {
        // `[fe80::1]:8788`, and an address of the old kind with one colon.
        Some((address, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            match address.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
                Some(inside) => inside,
                None if !address.contains(':') => address,
                None => host,
            }
        }
        _ => host,
    }
}

/// The workspace of a request to join, by its name; before the host was asked only its address
/// may be known.
pub fn joining_name(joining: &Joining) -> &str {
    match joining.workspace_name.trim() {
        "" => host_of(&joining.host),
        name => name,
    }
}

/// How a request to join that this computer sent stands. While the host was not reached the line
/// says that: that the admin has not answered would promise that somebody can see the request.
pub fn joining_line(joining: &Joining) -> (DotState, String) {
    let name = joining_name(joining);
    let why = joining.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
    match joining.state.as_str() {
        team::state::WAITING if joining.reached == Some(false) => (
            DotState::Working,
            match joining.workspace_name.trim() {
                "" => format!("Looking for {name}"),
                name => format!("{name}: looking for {}", host_of(&joining.host)),
            },
        ),
        team::state::WAITING => (DotState::Working, format!("{name}: the admin has not let you in yet")),
        team::state::JOINED => (DotState::Up, format!("{name}: you are in")),
        team::state::REFUSED => (
            DotState::Down,
            match why {
                Some(why) => format!("{name}: refused. {why}"),
                None => format!("{name}: refused"),
            },
        ),
        team::state::FAILED => (DotState::Down, format!("{name}: {}", why.unwrap_or("it did not work"))),
        other => (DotState::Unknown, format!("{name}: {other}")),
    }
}

/// Who asks to be let into a workspace of this computer, in one line: "Tomo wants to join
/// cart-demo", "Tomo and 1 more want to join". `count`: how many there are by the status, which
/// is all that is known before the names were asked for. `None`: nobody asks.
pub fn wants_to_join(joins: &[JoinRequest], count: i64) -> Option<String> {
    let who = |join: &JoinRequest| match join.name.trim() {
        "" => "Someone".to_string(),
        name => name.to_string(),
    };
    Some(match joins {
        [] if count <= 0 => return None,
        [] if count == 1 => "A computer wants to join a workspace".into(),
        [] => format!("{count} computers want to join"),
        [one] => match one.workspace_name.trim() {
            "" => format!("{} wants to join a workspace", who(one)),
            workspace => format!("{} wants to join {workspace}", who(one)),
        },
        [first, rest @ ..] => format!("{} and {} more want to join", who(first), rest.len()),
    })
}

/// What waits for this person in all workspaces: computers that want in, changes that do not fit
/// and posts the own agent cannot answer, and posts that name the person and were not read.
/// `seen`: for each workspace the number of the newest post that was read.
pub fn waits(status: Option<&TeamStatus>, seen: &BTreeMap<String, i64>) -> i64 {
    let Some(status) = status else {
        return 0;
    };
    // A chat that was never opened here has nothing new, as in `unread`.
    let new = |(id, named): &(&String, &i64)| seen.get(*id).is_some_and(|seen| *named > seen);
    let named = status.named.iter().filter(new).count() as i64;
    status.joins.max(0) + status.needs.max(0) + named
}

/// The same in words: who wants in while nothing else waits, else the number.
pub fn waits_words(waits: i64, joins: &[JoinRequest], counted: i64) -> Option<String> {
    match waits {
        ..=0 => None,
        n if n == counted => wants_to_join(joins, counted),
        1 => Some("1 thing waits for you".into()),
        n => Some(format!("{n} things wait for you")),
    }
}

/// How many agents of this computer work for a workspace now.
pub fn agents_at_work(working: i64) -> Option<String> {
    match working {
        ..=0 => None,
        1 => Some("1 agent works".into()),
        n => Some(format!("{n} agents work")),
    }
}

/// Notes when each request to join was first seen ended, and forgets those the engine no
/// longer lists. True when something was noted or forgotten.
pub fn note_ended(ended: &mut BTreeMap<String, i64>, joining: &[Joining], now: i64) -> bool {
    let before = ended.len();
    ended.retain(|id, _| joining.iter().any(|joining| &joining.id == id));
    let mut changed = ended.len() != before;
    for joining in joining {
        let over = matches!(joining.state.as_str(), team::state::REFUSED | team::state::FAILED);
        if over && !ended.contains_key(&joining.id) {
            ended.insert(joining.id.clone(), now);
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::{Fetched, Refs, Transfer, rfc3339};

    /// The clock of a computer that is on UTC.
    fn utc(seconds: i64) -> Option<LocalTime> {
        let text = rfc3339(seconds);
        let number = |from: usize, to: usize| text[from..to].parse::<u32>().ok();
        Some(LocalTime {
            year: text[..4].parse().ok()?,
            month: number(5, 7)?,
            day: number(8, 10)?,
            hour: number(11, 13)?,
            minute: number(14, 16)?,
            second: number(17, 19)?,
        })
    }

    /// The same computer four hours east of it.
    fn east(seconds: i64) -> Option<LocalTime> {
        utc(seconds + 4 * 3600)
    }

    const BAT: &str = "3f2a";
    const SARAA: &str = "81c4";

    fn post(seq: i64, at: &str, member: &str, name: &str, kind: &str, text: &str) -> Post {
        let by = match kind {
            "say" => "person",
            "note" => "agent",
            _ => "argus",
        };
        Post {
            seq,
            id: format!("p{seq}"),
            at: at.into(),
            kind: kind.into(),
            text: text.into(),
            author: Author {
                member: member.into(),
                name: name.into(),
                kind: by.into(),
                agent: (by == "agent").then(|| "codex".to_string()),
                me: member == SARAA,
            },
            ..Default::default()
        }
    }

    fn now() -> i64 {
        unix_of("2026-12-29T10:45:00Z").unwrap()
    }

    #[test]
    fn only_the_own_words_of_this_computer_are_mine() {
        let mine = post(1, "2026-12-29T10:00:00Z", SARAA, "Saraa", "say", "Hello");
        assert!(is_mine(&mine) && is_words(&mine));
        let theirs = post(2, "2026-12-29T10:00:00Z", BAT, "Bat", "say", "Hello");
        assert!(!is_mine(&theirs) && is_words(&theirs));
        // The agent of this computer is not the person at it.
        let agent = post(3, "2026-12-29T10:00:00Z", SARAA, "Saraa", "note", "Done.");
        assert!(!is_mine(&agent) && is_words(&agent));
        assert_eq!(speaker(&agent.author), "Your agent");
        assert_eq!(speaker(&post(4, "", BAT, "Bat", "note", "x").author), "Bat's agent");
        assert_eq!(speaker(&theirs.author), "Bat");
        // A fact about this computer is not its words either.
        let fact = post(5, "2026-12-29T10:00:00Z", SARAA, "Saraa", "joined", "");
        assert!(!is_mine(&fact) && !is_words(&fact));
        // An engine that names a fact's author a person still wrote a fact.
        let mut odd = post(6, "2026-12-29T10:00:00Z", SARAA, "Saraa", "say", "");
        odd.kind = "started".into();
        assert!(!is_mine(&odd) && !is_words(&odd));
        // A name that is missing, and an agent of another kind.
        let mut nobody = post(7, "", "", " ", "note", "x");
        nobody.author.agent = Some("claude".into());
        assert_eq!(speaker(&nobody.author), "Someone's agent");
        nobody.author.agent = None;
        assert_eq!(speaker(&nobody.author), "Someone's agent");
    }

    #[test]
    fn a_fact_is_a_line_made_from_what_it_names() {
        let fact = |kind: &str, name: &str, member: &str, refs: Refs| {
            let mut fact = post(1, "2026-12-29T10:00:00Z", member, name, kind, "");
            fact.refs = refs;
            line_of(&fact).unwrap()
        };
        let work = Refs {
            issue: Some(12),
            task: Some(2),
            of: Some(5),
            ..Default::default()
        };
        // Who joined or left is in the engine's sentence: its author is the admin's computer.
        let told = |kind: &str, name: &str, member: &str, text: &str| {
            line_of(&post(1, "2026-12-29T10:00:00Z", member, name, kind, text)).unwrap()
        };
        assert_eq!(
            told("joined", "Bat", BAT, "Tomo joined as a viewer."),
            "Tomo joined as a viewer."
        );
        assert_eq!(
            told("joined", "Saraa", SARAA, " Tomo joined as a viewer. "),
            "Tomo joined as a viewer.",
            "also on the admin's own computer: the admin did not join"
        );
        assert_eq!(told("left", "Bat", BAT, "Tomo was removed."), "Tomo was removed.");
        assert_eq!(told("left", "Saraa", SARAA, "Tomo left."), "Tomo left.");
        // An engine that gives such a fact no sentence: the line names the author.
        assert_eq!(fact("joined", "Tomo", "d09b", Refs::default()), "Tomo joined");
        assert_eq!(fact("joined", "Saraa", SARAA, Refs::default()), "You joined");
        assert_eq!(fact("left", "", "x", Refs::default()), "Someone left");
        assert_eq!(
            fact("started", "Bat", BAT, work.clone()),
            "Bat started issue 12 · task 2 of 5"
        );
        let done = Refs {
            files: Some(3),
            ..work.clone()
        };
        assert_eq!(
            fact("done", "Bat", BAT, done),
            "Bat finished issue 12 · task 2 of 5 · 3 files"
        );
        let whole = Refs {
            issue: Some(7),
            files: Some(1),
            ..Default::default()
        };
        assert_eq!(fact("done", "Saraa", SARAA, whole), "You finished issue 7 · 1 file");
        assert_eq!(fact("started", "Bat", BAT, Refs::default()), "Bat started a run");
        assert_eq!(fact("done", "Bat", BAT, Refs::default()), "Bat finished a run");
        let shared = Refs {
            branch: Some("fix/price-rounding".into()),
            files: Some(7),
            ..Default::default()
        };
        assert_eq!(
            fact("shared", "Bat", BAT, shared),
            "Bat shared fix/price-rounding · 7 files"
        );
        assert_eq!(fact("shared", "Bat", BAT, Refs::default()), "Bat shared a branch");
        // What was done to a branch, a pull request or a repository begins with the verb.
        assert_eq!(
            told("branch", "Bat", BAT, "Made the branch #fix-login in web and api."),
            "Bat made the branch #fix-login in web and api."
        );
        assert_eq!(
            told("branch", "Saraa", SARAA, "Closed the branch #prices."),
            "You closed the branch #prices."
        );
        assert_eq!(
            told(
                "pull",
                "Bat",
                BAT,
                "Opened pull request 12 for #fix-login in web, as a draft."
            ),
            "Bat opened pull request 12 for #fix-login in web, as a draft."
        );
        assert_eq!(
            told("repo", "Bat", BAT, "Added the repository docs."),
            "Bat added the repository docs."
        );
        for about in [
            ("pull", "Pull request 12 for #fix-login in web is merged."),
            ("conflict", "#prices in web: the conflict is fixed."),
            ("conflict", "#prices in web: Bat fixes the conflict by hand."),
            ("agent", "Bat's agent could not answer."),
        ] {
            assert_eq!(told(about.0, "Bat", BAT, about.1), about.1);
        }
        // A fact of a later engine: its own text.
        let mut later = post(1, "", BAT, "Bat", "renamed", " The workspace is called shop now. ");
        assert_eq!(line_of(&later).unwrap(), "The workspace is called shop now.");
        later.author.kind = "person".into();
        assert_eq!(line_of(&later), None, "what a person wrote is their words");
        assert_eq!(line_of(&post(1, "", BAT, "Bat", "say", "Hi")), None);
    }

    #[test]
    fn the_channel_is_grouped_by_day() {
        let posts = [
            post(1, "2025-12-31T22:10:00Z", BAT, "Bat", "say", "Last year."),
            post(2, "2026-12-03T09:00:00Z", BAT, "Bat", "say", "Early."),
            post(
                3,
                "2026-12-28T15:02:00Z",
                BAT,
                "Bat",
                "joined",
                "Saraa joined as a participant.",
            ),
            post(4, "2026-12-28T15:03:00Z", SARAA, "Saraa", "say", "Hello."),
            post(5, "2026-12-29T09:30:00Z", BAT, "Bat", "say", "Morning."),
            post(6, "2026-12-29T09:31:00Z", SARAA, "Saraa", "say", "Morning."),
        ];
        let shown = rows(&posts, now(), &utc);
        let days: Vec<&str> = shown
            .iter()
            .filter_map(|row| match row {
                Row::Day { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(days, ["Dec 31, 2025", "Dec 3", "Yesterday", "Today"]);
        assert_eq!(shown.len(), posts.len() + 4);
        assert!(matches!(&shown[0], Row::Day { .. }), "the day stands over its posts");
        assert!(matches!(&shown[1], Row::Said { seq: 1, .. }));
        assert_eq!(
            shown[5],
            Row::Fact {
                seq: 3,
                text: "Saraa joined as a participant.".into()
            }
        );
        assert!(matches!(&shown[6], Row::Mine { seq: 4, .. }));
        // The day is the day of this computer: four hours east the post of 22:10 is of the
        // next day, which is another year.
        let east_rows = rows(&posts[..1], now(), &east);
        assert_eq!(
            east_rows[0],
            Row::Day {
                day: day_number(2026, 1, 1),
                label: "Jan 1".into()
            }
        );
        let Row::Said { when, .. } = &east_rows[1] else {
            panic!("{east_rows:?}");
        };
        assert_eq!(when, "02:10");
        // Nothing said: no day.
        assert!(rows(&[], now(), &utc).is_empty());
        // A time that cannot be read: the post is shown, under the day before it.
        let odd = [posts[4].clone(), post(7, "soon", BAT, "Bat", "say", "When?")];
        let shown = rows(&odd, now(), &utc);
        assert_eq!(shown.len(), 3);
        assert!(matches!(&shown[2], Row::Said { seq: 7, when, .. } if when.is_empty()));
    }

    #[test]
    fn a_speaker_is_named_once_for_what_they_say_in_a_row() {
        let posts = [
            post(1, "2026-12-29T09:30:00Z", BAT, "Bat", "say", "One."),
            post(2, "2026-12-29T09:31:00Z", BAT, "Bat", "say", "Two."),
            post(3, "2026-12-29T09:32:00Z", BAT, "Bat", "note", "From the agent."),
            post(4, "2026-12-29T09:33:00Z", BAT, "Bat", "say", "Three."),
            post(5, "2026-12-29T09:50:00Z", BAT, "Bat", "say", "Much later."),
            post(6, "2026-12-29T09:51:00Z", SARAA, "Saraa", "say", "Mine."),
            post(7, "2026-12-29T09:52:00Z", BAT, "Bat", "say", "After yours."),
            post(8, "2026-12-29T09:53:00Z", BAT, "Bat", "shared", ""),
            post(9, "2026-12-29T09:54:00Z", BAT, "Bat", "say", "After a fact."),
            post(10, "2026-12-29T09:55:00Z", "d09b", "Tomo", "say", "Another one."),
            post(11, "2026-12-29T09:55:30Z", BAT, "Bat", "say", "  "),
        ];
        let shown = rows(&posts, now(), &utc);
        let names: Vec<(i64, &str, bool)> = shown
            .iter()
            .filter_map(|row| match row {
                Row::Said { seq, who, agent, .. } => Some((*seq, who.as_str(), *agent)),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            [
                (1, "Bat", false),
                (2, "", false),
                (3, "Bat's agent", true),
                (4, "Bat", false),
                (5, "Bat", false),
                (7, "Bat", false),
                (9, "Bat", false),
                (10, "Tomo", false),
            ],
            "a post without words is left out"
        );
    }

    #[test]
    fn unread_counts_what_came_since_the_channel_was_read() {
        assert_eq!(unread(15, Some(12)), 3);
        assert_eq!(unread(15, Some(15)), 0);
        assert_eq!(unread(15, None), 0, "never opened here: nothing is news");
        assert_eq!(unread(3, Some(15)), 0, "a workspace that was made again");
        assert_eq!(unread(0, Some(0)), 0);
    }

    #[test]
    fn a_shared_branch_has_one_state() {
        let offered = Shared {
            id: "s_2".into(),
            member_name: "Bat".into(),
            branch: "fix/price-rounding".into(),
            ..Default::default()
        };
        assert_eq!(branch_state(&offered), Branch::Offered);
        let transfer = |state: &str, bytes, why: Option<&str>| {
            Some(Transfer {
                state: state.into(),
                bytes,
                why: why.map(str::to_string),
            })
        };
        let fetching = Shared {
            transfer: transfer("fetching", 348_160, None),
            ..offered.clone()
        };
        assert_eq!(branch_state(&fetching), Branch::Fetching(348_160));
        let failed = Shared {
            transfer: transfer("failed", 10, Some("The other computer went away.")),
            ..offered.clone()
        };
        assert_eq!(
            branch_state(&failed),
            Branch::Failed("The other computer went away.".into())
        );
        let silent = Shared {
            transfer: transfer("failed", 10, Some(" ")),
            ..offered.clone()
        };
        assert_eq!(branch_state(&silent), Branch::Failed("The transfer stopped.".into()));
        let fetched = Shared {
            head: "3953015e".into(),
            fetched: Some(Fetched {
                head: "3953015e".into(),
                ..Default::default()
            }),
            ..offered.clone()
        };
        assert_eq!(branch_state(&fetched), Branch::Fetched);
        let opened = Shared {
            worktree: Some("/work/trees/cart-demo-team-bat-2/".into()),
            ..fetched.clone()
        };
        assert_eq!(branch_state(&opened), Branch::Opened("cart-demo-team-bat-2".into()));
        // Fetched again: the transfer that runs is what the row shows.
        let again = Shared {
            transfer: transfer("fetching", 0, None),
            ..opened.clone()
        };
        assert_eq!(branch_state(&again), Branch::Fetching(0));
        // A state of a later engine does not hide what is here.
        let later = Shared {
            transfer: transfer("checking", 0, None),
            ..fetched.clone()
        };
        assert_eq!(branch_state(&later), Branch::Fetched);
        // The owner shared it again after more commits: it is offered again, opened or not.
        let newer = Shared {
            head: "f3dd59d5".into(),
            ..fetched.clone()
        };
        assert_eq!(branch_state(&newer), Branch::Newer);
        let newer_opened = Shared {
            head: "f3dd59d5".into(),
            ..opened.clone()
        };
        assert_eq!(branch_state(&newer_opened), Branch::Newer);
        let on_its_way = Shared {
            transfer: transfer("fetching", 12, None),
            ..newer_opened.clone()
        };
        assert_eq!(branch_state(&on_its_way), Branch::Fetching(12));
        // A head the engine does not name says nothing about newer commits.
        let unnamed = Shared {
            head: String::new(),
            ..fetched.clone()
        };
        assert_eq!(branch_state(&unnamed), Branch::Fetched);
        assert_eq!(
            branch_state(&Shared {
                fetched: Some(Fetched::default()),
                ..offered.clone()
            }),
            Branch::Fetched
        );
        let mine = Shared { mine: true, ..opened };
        assert_eq!(branch_state(&mine), Branch::Mine);
    }

    #[test]
    fn a_worktree_that_was_fetched_over_can_be_moved_forward() {
        let fetched = |head: &str| {
            Some(team::Fetched {
                head: head.into(),
                ..Default::default()
            })
        };
        let mut shared = Shared {
            id: "s_1".into(),
            head: "bbbb".into(),
            fetched: fetched("aaaa"),
            worktree: Some("/w/shop-mono-team-bat-12".into()),
            ..Default::default()
        };
        // Newer commits are on offer and a worktree stands: the fetch leaves it behind.
        assert_eq!(branch_state(&shared), Branch::Newer);
        assert!(fetch_leaves_behind(&shared));
        assert!(!update_offered(&shared, true), "first the fetch");
        // After the fetch the row is opened again: the button is there, for this app's fetch alone.
        shared.fetched = fetched("bbbb");
        assert!(update_offered(&shared, true));
        assert!(!update_offered(&shared, false));
        // Nothing to move: no worktree yet, or one's own branch.
        shared.worktree = None;
        assert!(!fetch_leaves_behind(&shared));
        assert!(!update_offered(&shared, true));
        shared.worktree = Some(" ".into());
        assert!(!fetch_leaves_behind(&shared));
        shared.worktree = Some("/w/x".into());
        shared.mine = true;
        assert!(!fetch_leaves_behind(&shared));
        assert!(!update_offered(&shared, true));
    }

    #[test]
    fn the_page_says_what_became_of_the_workspace() {
        assert_eq!(standing(false, false), None);
        assert_eq!(standing(true, false), Some(REMOVED));
        assert_eq!(standing(false, true), Some(CLOSED));
        assert_eq!(standing(true, true), Some(REMOVED));
        assert!(REMOVED.starts_with("The admin removed this computer"));
        // Nobody has to leave it for another one: a computer can be in several.
        assert!(REMOVED.ends_with("Your folders stay on this computer."));
        assert!(CLOSED.starts_with("The admin left this workspace."));
        let member = |role: &str, left: bool| Member {
            role: role.into(),
            left,
            ..Default::default()
        };
        assert_eq!(role_of(&member("admin", true)), "Left");
        assert_eq!(role_of(&member("admin", false)), "Admin");
        assert_eq!(role_of(&member("viewer", false)), "Viewer");
    }

    #[test]
    fn only_requests_that_wait_or_just_ended_are_listed() {
        let joining = |id: &str, state: &str| Joining {
            id: id.into(),
            state: state.into(),
            ..Default::default()
        };
        let all = [
            joining("j1", "joined"),
            joining("j2", "failed"),
            joining("j3", "refused"),
            joining("j4", "waiting"),
            joining("j5", "later"),
        ];
        let mut ended = BTreeMap::new();
        assert!(note_ended(&mut ended, &all, 1_000));
        assert!(!note_ended(&mut ended, &all, 1_100), "the first time counts");
        assert_eq!(ended.keys().collect::<Vec<_>>(), ["j2", "j3"]);
        assert_eq!(ended["j2"], 1_000);
        let ids = |now: i64| -> Vec<&str> {
            asked_to_join(&all, &ended, now)
                .iter()
                .map(|joining| joining.id.as_str())
                .collect()
        };
        // The one that let this computer in is not listed: its workspace is.
        assert_eq!(ids(1_010), ["j2", "j3", "j4", "j5"]);
        // What ended some minutes ago goes; what waits stays.
        assert_eq!(ids(1_000 + ENDED_SHOWN), ["j4", "j5"]);
        // An ended one this app has not noted yet is shown.
        assert_eq!(asked_to_join(&all[1..2], &BTreeMap::new(), 9_999).len(), 1);
        // A mistyped code, and then the right one: the workspace is listed, and stands there once.
        let of = |id: &str, workspace: &str, state: &str| Joining {
            workspace_name: workspace.into(),
            host: "192.168.1.20:8788".into(),
            ..joining(id, state)
        };
        let twice = [
            of("j1", "shop", "failed"),
            of("j2", "cart", "failed"),
            of("j3", "shop", "joined"),
        ];
        let listed = |all: &[Joining]| -> Vec<String> {
            let listed = asked_to_join(all, &BTreeMap::new(), 1_010);
            listed.iter().map(|joining| joining.id.clone()).collect()
        };
        assert_eq!(listed(&twice), ["j2"]);
        // One that failed after that is news.
        assert_eq!(listed(&[twice[2].clone(), twice[0].clone()]), ["j1"]);
        // The engine forgot them: so does the app.
        assert!(note_ended(&mut ended, &all[3..], 2_000));
        assert!(ended.is_empty());
    }

    #[test]
    fn a_request_to_join_says_where_it_stands() {
        let joining = |state: &str, why: Option<&str>| Joining {
            id: "j".into(),
            workspace_name: "cart-demo".into(),
            host: "192.168.1.20:8788".into(),
            state: state.into(),
            why: why.map(str::to_string),
            ..Default::default()
        };
        // An engine that does not say whether the host answered: the admin is waited for.
        assert_eq!(
            joining_line(&joining("waiting", None)),
            (DotState::Working, "cart-demo: the admin has not let you in yet".into())
        );
        let reached = |reached: bool| Joining {
            reached: Some(reached),
            ..joining("waiting", None)
        };
        assert_eq!(
            joining_line(&reached(false)),
            (DotState::Working, "cart-demo: looking for 192.168.1.20".into())
        );
        assert_eq!(joining_line(&reached(true)), joining_line(&joining("waiting", None)));
        assert_eq!(
            joining_line(&joining("refused", None)),
            (DotState::Down, "cart-demo: refused".into())
        );
        assert_eq!(
            joining_line(&joining("refused", Some("Ask Bat first."))).1,
            "cart-demo: refused. Ask Bat first."
        );
        assert_eq!(
            joining_line(&joining("failed", Some("The code is not the one of this invite."))),
            (
                DotState::Down,
                "cart-demo: The code is not the one of this invite.".into()
            )
        );
        assert_eq!(joining_line(&joining("failed", None)).1, "cart-demo: it did not work");
        assert_eq!(joining_line(&joining("joined", None)).0, DotState::Up);
        assert_eq!(joining_line(&joining("later", None)).1, "cart-demo: later");
        // Before the host was asked the name of the workspace may not be known.
        let unnamed = |reached: Option<bool>| Joining {
            workspace_name: String::new(),
            reached,
            ..joining("waiting", None)
        };
        assert_eq!(joining_line(&unnamed(Some(false))).1, "Looking for 192.168.1.20");
        assert_eq!(
            joining_line(&unnamed(None)).1,
            "192.168.1.20: the admin has not let you in yet"
        );
        assert_eq!(joining_name(&joining("waiting", None)), "cart-demo");
    }

    #[test]
    fn a_host_is_named_by_its_address_alone() {
        for (host, address) in [
            ("192.168.1.20:8788", "192.168.1.20"),
            (" 192.168.1.20 ", "192.168.1.20"),
            ("[fe80::1]:8788", "fe80::1"),
            ("fe80::1", "fe80::1"),
            ("cart.local:", "cart.local:"),
            ("", ""),
        ] {
            assert_eq!(host_of(host), address, "{host}");
        }
    }

    #[test]
    fn what_waits_is_counted_over_all_workspaces_and_a_read_post_waits_no_more() {
        let status = TeamStatus {
            joins: 1,
            needs: 2,
            named: [("w_1".to_string(), 41), ("w_2".to_string(), 7), ("w_3".to_string(), 3)].into(),
            ..Default::default()
        };
        // w_1: named in a new post. w_2: that post was read. w_3: its chat was never opened here.
        let seen: BTreeMap<String, i64> = [("w_1".to_string(), 40), ("w_2".to_string(), 7)].into();
        assert_eq!(waits(Some(&status), &seen), 4);
        assert_eq!(waits(Some(&TeamStatus::default()), &seen), 0);
        assert_eq!(waits(None, &seen), 0, "no answer yet");
        let joins = [JoinRequest {
            name: "Tomo".into(),
            workspace_name: "shop".into(),
            ..Default::default()
        }];
        assert_eq!(waits_words(4, &joins, 1).as_deref(), Some("4 things wait for you"));
        assert_eq!(waits_words(1, &[], 0).as_deref(), Some("1 thing waits for you"));
        // Nothing else waits: who it is says more than a number.
        assert_eq!(waits_words(1, &joins, 1).as_deref(), Some("Tomo wants to join shop"));
        assert_eq!(waits_words(0, &[], 0), None);
        assert_eq!(
            [0, 1, 3].map(agents_at_work),
            [None, Some("1 agent works".into()), Some("3 agents work".into())]
        );
    }

    #[test]
    fn who_wants_to_join_is_named_and_counted_before_the_names_are_known() {
        let join = |name: &str, workspace: &str| JoinRequest {
            name: name.into(),
            workspace_name: workspace.into(),
            ..Default::default()
        };
        let says = |joins: &[JoinRequest], count: i64| wants_to_join(joins, count);
        assert_eq!(says(&[], 0), None);
        assert_eq!(says(&[], -1), None);
        assert_eq!(says(&[], 1).as_deref(), Some("A computer wants to join a workspace"));
        assert_eq!(says(&[], 3).as_deref(), Some("3 computers want to join"));
        assert_eq!(
            says(&[join("Tomo", "cart-demo")], 1).as_deref(),
            Some("Tomo wants to join cart-demo")
        );
        assert_eq!(
            says(&[join(" ", " ")], 1).as_deref(),
            Some("Someone wants to join a workspace")
        );
        // The names say who waits now; a number that is a moment older does not matter then.
        let two = [join("Tomo", "cart-demo"), join("Bat", "pay-demo")];
        assert_eq!(says(&two, 1).as_deref(), Some("Tomo and 1 more want to join"));
    }

    #[test]
    fn the_panel_says_what_a_member_works_on() {
        let run = Running {
            issue: 12,
            agent: "codex".into(),
            task: 2,
            of: 5,
            ..Default::default()
        };
        assert_eq!(running(&run), "Codex · issue 12 · task 2 of 5");
        let whole = Running {
            task: 0,
            of: 0,
            agent: "claude".into(),
            ..run.clone()
        };
        assert_eq!(running(&whole), "Claude · issue 12");
        assert_eq!(running(&Running::default()), "Agent");
        assert_eq!(
            (files(3), files(1), files(0), files(-2)),
            ("3 files".into(), "1 file".into(), "0 files".into(), "0 files".into())
        );
        let tree = |name: &str, changed: i64| MemberWorktree {
            name: name.into(),
            dirty: changed > 0,
            changed_count: changed,
            ..Default::default()
        };
        let member = Member {
            worktrees: vec![tree("main", 0), tree("cart-demo-12", 3), tree("cart-demo-9", 8)],
            ..Default::default()
        };
        assert_eq!(work_of(&member).unwrap().name, "cart-demo-12");
        let clean = Member {
            worktrees: vec![tree("main", 0), tree("cart-demo-9", 0)],
            ..Default::default()
        };
        assert_eq!(work_of(&clean).unwrap().name, "main");
        assert!(work_of(&Member::default()).is_none());
        let named = MemberWorktree {
            changed_files: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        assert_eq!(changed_in(&named), 2);
        assert_eq!(changed_in(&tree("x", 12)), 12);
        assert_eq!(
            (role("admin"), role("viewer"), role("guest")),
            ("Admin", "Viewer", "guest")
        );
    }

    #[test]
    fn a_fingerprint_is_read_in_groups_of_four() {
        let whole = "81c4e02b97d35a6f0e1b4c8d72a9f3564b0d8e17c3a52f96e4d1b70a2c8f5e93";
        assert_eq!(
            fingerprint_lines(whole),
            [
                "81c4 e02b 97d3 5a6f 0e1b 4c8d 72a9 f356",
                "4b0d 8e17 c3a5 2f96 e4d1 b70a 2c8f 5e93"
            ]
        );
        assert_eq!(fingerprint_lines("81c4e0"), ["81c4 e0"]);
        assert!(fingerprint_lines(" ").is_empty());
        let print = "3f2a9c1d5e7b8042a6c1d9e03b57f1487c2e0a94d6b3185f29e7c40a8d5b61f3";
        let whole = fingerprint(print, false);
        assert_eq!(whole.split(' ').count(), 16);
        assert!(whole.starts_with("3f2a 9c1d 5e7b 8042 a6c1") && whole.ends_with("8d5b 61f3"));
        assert_eq!(whole.replace(' ', ""), print);
        assert_eq!(fingerprint(print, true), "3f2a 9c1d 5e7b 8042");
        assert_eq!(fingerprint("3f2a9", false), "3f2a 9");
        assert_eq!(fingerprint("", true), "");
    }
}
