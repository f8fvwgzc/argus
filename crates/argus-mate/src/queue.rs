//! Which posts ask this computer's agent, in which order they are answered, and why one
//! waits. Nothing here has an effect: it looks at what is known and says what follows.

use crate::ending;
use crate::host::{Elsewhere, Level, NotReady, Open, Post, Ready, Repo, Space, Standing, View};
use crate::records::{Asked, Core, Kind, Rights, Talk, Thread, Turn, Waiting, DAY, HOUR};
use crate::words::{self, Code};
use crate::RE_MAX;
use std::collections::BTreeMap;

/// A post older than this waits for the user's word: longer than a meeting, shorter than a
/// night.
pub(crate) const OLD_AFTER: i64 = 4 * HOUR;
/// A person's post is 0, an agent's one more than what it answers. A post with so many
/// starts nobody.
pub(crate) const CHAIN_MAX: u32 = 10;
/// After so many turns in a row that settled a conflict of one branch and repository, the
/// next one there is for a person.
pub(crate) const SETTLES_MAX: u32 = 2;
/// The conversation without a branch goes on when its last turn is not older than this, and
/// has so many turns at most: the provider's cache is gone by then, and a long history costs
/// more than the block.
const TALK_REST: i64 = 30 * 60;
const TALK_TURNS: u32 = 5;
/// The same of the conversation of a branch, which has more in it: it goes on for an hour, and
/// after that only while it is small. A long one would be read once more from its beginning, and
/// the folders and the posts say how far the work is.
const WORK_REST: i64 = 60 * 60;
const WORK_READ: u64 = 400_000;
const WAITING_MAX: usize = 100;
const ASKED_MAX: usize = 40;
/// So much of a post is kept for the list of those that wait.
const TEXT_CHARS: usize = 1_000;

/// A turn that goes on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Running {
    pub turn: String,
    pub kind: Kind,
    pub branch: Option<String>,
}

/// Which of the two places of this computer are taken, by any workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Busy {
    pub talk: bool,
    pub work: bool,
}

impl Busy {
    fn of(self, kind: Kind) -> bool {
        match kind.writes() {
            true => self.work,
            false => self.talk,
        }
    }

    pub fn take(&mut self, kind: Kind) {
        match kind.writes() {
            true => self.work = true,
            false => self.talk = true,
        }
    }
}

/// All a decision rests on.
pub(crate) struct Look<'a> {
    pub now: i64,
    /// The user's clock, ahead of UTC.
    pub offset: i64,
    /// The team link is on.
    pub linked: bool,
    pub space: &'a Space,
    pub view: &'a View,
    pub rights: &'a Rights,
    pub talk: &'a Talk,
    pub turns: &'a [Turn],
    pub running: &'a [Running],
    pub busy: Busy,
    /// `None`: not looked at yet.
    pub ready: Option<&'a Result<Ready, NotReady>>,
    /// Branches whose conflict is not looked at again before a time.
    pub settle_later: &'a BTreeMap<String, (i64, u32)>,
}

/// How it stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Outlook {
    pub standing: Standing,
    pub code: Option<Code>,
    pub why: Option<String>,
    pub until: Option<i64>,
    /// For each post that waits, in their order.
    pub reasons: Vec<(Code, String)>,
    /// The turns that can start now: at most one that answers and one that works.
    pub next: Vec<Next>,
    /// A conflict waits for this agent.
    pub settles: bool,
    /// Conflicts that are for the user from now on: branch and repository.
    pub leave: Vec<(String, String)>,
    pub hour: u32,
    pub today: u32,
}

/// A turn that can start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Next {
    pub kind: Kind,
    pub branch: Option<String>,
    pub repos: Vec<String>,
    /// The member at whose computer these repositories are; `None`: they are here.
    pub there: Option<Core>,
    /// By id.
    pub posts: Vec<String>,
    pub follows: Option<String>,
}

/// Look at new posts: put those that ask this agent into the queue, and note what became of
/// what it asked others.
pub(crate) fn take_in(talk: &mut Talk, view: &View, posts: &[Post], now: i64) {
    for post in posts {
        if post.seq <= talk.read {
            continue;
        }
        talk.read = post.seq;
        if post.by_agent && post.mine {
            ask(talk, view, post);
            continue;
        }
        if post.by_viewer {
            continue;
        }
        let answered = answer_to_mine(talk, post);
        let named = post.agents.contains(&view.me) || (post.all && !post.by_agent);
        if !named && answered.is_none() {
            continue;
        }
        if post.chain >= CHAIN_MAX {
            talk.rounds = true;
            continue;
        }
        talk.rounds = false;
        if talk.waiting.iter().any(|waiting| waiting.post == post.id) {
            continue;
        }
        talk.waiting.push(Waiting {
            post: post.id.clone(),
            at: post.at,
            seen: now,
            author: post.author.clone(),
            name: post.name.clone(),
            by_agent: post.by_agent,
            text: post.text.chars().take(TEXT_CHARS).collect(),
            agents: post.agents.clone(),
            all: post.all && !post.by_agent,
            branch: post.branches.first().cloned().or(answered.flatten()),
            ..Waiting::default()
        });
    }
    while talk.waiting.len() > WAITING_MAX {
        let_go(&mut talk.waiting);
    }
}

/// Let one post go: the oldest one of whoever has the most of them there. What the agent or
/// the user said a word about stays.
fn let_go(waiting: &mut Vec<Waiting>) {
    let of = |author: &str| waiting.iter().filter(|waiting| waiting.author == author).count();
    let free = waiting.iter().enumerate().filter(|(_, w)| w.work.is_none() && !w.go);
    let most = free.max_by_key(|(at, waiting)| (of(&waiting.author), std::cmp::Reverse(*at)));
    let at = most.map_or(0, |(at, _)| at);
    waiting.remove(at);
}

/// Let posts go that nobody waits for any more: their author is not in the workspace now, or
/// their branch was closed and they are old by now. And forget a conflict that was handed to
/// the user, as soon as it is not among those for the agent: one that is there later is a new
/// one. True when there was something.
pub(crate) fn sweep(talk: &mut Talk, view: &View, now: i64) -> bool {
    let before = (talk.waiting.len(), talk.settled.len());
    let there: Vec<String> = view
        .branches
        .iter()
        .flat_map(|branch| {
            branch
                .conflicts
                .iter()
                .map(|conflict| settled_key(&branch.id, &conflict.repo))
        })
        .collect();
    talk.settled.retain(|key, settled| !settled.left || there.contains(key));
    let is_gone = |waiting: &Waiting| !view.members.is_empty() && view.member(&waiting.author).is_none();
    let is_closed = |waiting: &Waiting| {
        let branch = waiting.branch.as_ref().and_then(|id| view.branch(id));
        branch.is_some_and(|branch| !branch.open)
    };
    talk.waiting
        .retain(|waiting| !is_gone(waiting) && !(is_closed(waiting) && is_old(waiting, now)));
    (talk.waiting.len(), talk.settled.len()) != before
}

/// Note whom this agent asked, to go on when the answer comes.
fn ask(talk: &mut Talk, view: &View, post: &Post) {
    let members: Vec<String> = post.agents.iter().filter(|id| **id != view.me).cloned().collect();
    if members.is_empty() {
        return;
    }
    talk.asked.push(Asked {
        post: post.id.clone(),
        members,
        branch: post.branch.clone(),
    });
    let over = talk.asked.len().saturating_sub(ASKED_MAX);
    talk.asked.drain(..over);
}

/// Whether `post` is the answer of an agent that this one asked: then the branch where it
/// asked. One that only says which work begins is no answer yet: the post at the end of that
/// work is.
fn answer_to_mine(talk: &mut Talk, post: &Post) -> Option<Option<String>> {
    if !post.by_agent || ending::goes_to_work(&post.text) {
        return None;
    }
    let is_answer = |asked: &Asked| post.re.contains(&asked.post) && asked.members.contains(&post.author);
    let at = talk.asked.iter().position(is_answer)?;
    let asked = &mut talk.asked[at];
    // Once: what it writes later on this starts nothing.
    asked.members.retain(|member| *member != post.author);
    let branch = asked.branch.clone();
    if asked.members.is_empty() {
        talk.asked.remove(at);
    }
    Some(branch)
}

/// Runs of the last hour and the last day, and when the next one can start.
fn used(turns: &[Turn], rights: &Rights, now: i64) -> (u32, u32, Option<(i64, bool)>) {
    let at: Vec<i64> = turns.iter().filter(|turn| turn.counts).map(|turn| turn.at).collect();
    let within = |seconds: i64| -> Vec<i64> {
        let mut at: Vec<i64> = at.iter().copied().filter(|at| *at > now - seconds).collect();
        at.sort_unstable();
        at
    };
    let free_at = |at: &[i64], most: u32, seconds: i64| {
        let over = at.len().checked_sub(most.max(1) as usize)?;
        Some(at[over] + seconds)
    };
    let (hour, day) = (within(HOUR), within(DAY));
    let until = [
        free_at(&hour, rights.per_hour, HOUR).map(|until| (until, true)),
        free_at(&day, rights.per_day, DAY).map(|until| (until, false)),
    ];
    let until = until.into_iter().flatten().max_by_key(|(until, _)| *until);
    (hour.len() as u32, day.len() as u32, until)
}

/// Of `repos` those a turn can work on, and the member at whose computer: `None` is here. One
/// that is here goes first, and a run is never at two computers: of several members the one
/// who has the most of them. Empty when there is none.
pub(crate) fn grounds<'a>(view: &View, repos: impl IntoIterator<Item = &'a String>) -> (Vec<String>, Option<Core>) {
    let repos: Vec<&Repo> = repos.into_iter().filter_map(|id| view.repo(id)).collect();
    let ids = |of: &dyn Fn(&Repo) -> bool| -> Vec<String> {
        let repos = repos.iter().filter(|repo| of(repo));
        repos.map(|repo| repo.id.clone()).collect()
    };
    let here = ids(&Repo::is_here);
    if !here.is_empty() {
        return (here, None);
    }
    let mut most: (Vec<String>, Option<&Elsewhere>) = Default::default();
    for core in repos.iter().filter_map(|repo| repo.there()) {
        let its = ids(&|repo| repo.there().is_some_and(|other| other.member == core.member));
        if its.len() > most.0.len() {
            most = (its, Some(core));
        }
    }
    let core = most.1.map(|core| Core {
        member: core.member.clone(),
        name: core.name.clone(),
    });
    (most.0, core)
}

/// Why a turn can work on none of `repos` at another computer; `None` when nobody else has one
/// of them where agents could work at all.
pub(crate) fn why_not_there<'a>(view: &View, repos: impl IntoIterator<Item = &'a String>) -> Option<(Code, String)> {
    let mut repos = repos.into_iter().filter_map(|id| view.repo(id));
    let core = repos.find_map(|repo| repo.elsewhere.as_ref())?;
    match core.state {
        Open::Yes => None,
        Open::No => Some((Code::CoreClosed, words::core_closed(&core.name))),
        Open::Away => Some((Code::CoreAway, words::core_away(&core.name))),
        Open::Old => Some((Code::CoreOld, words::core_old(&core.name))),
    }
}

/// The repositories of a question without a branch. Those that are here are all looked into.
/// It goes to another computer when none is here, and when it names only such as are there.
fn asked_about(view: &View, text: &str) -> (Vec<String>, Option<Core>) {
    let ids = |repos: Vec<&Repo>| repos.into_iter().map(|repo| repo.id.clone()).collect::<Vec<_>>();
    let all = ids(view.repos.iter().collect());
    let named = ids(named(view, text));
    let (_, core) = match named
        .iter()
        .any(|id| view.repo(id).is_some_and(|repo| repo.there().is_none()))
    {
        true => grounds(view, &all),
        false => match grounds(view, &named) {
            (_, None) => grounds(view, &all),
            found => found,
        },
    };
    let Some(core) = core else { return (Vec::new(), None) };
    // What it does not name can still be needed for the answer.
    let is_there = |repo: &&Repo| repo.there().is_some_and(|other| other.member == core.member);
    (ids(view.repos.iter().filter(is_there).collect()), Some(core))
}

/// The repositories whose names stand in `text`.
pub(crate) fn named<'a>(view: &'a View, text: &str) -> Vec<&'a Repo> {
    let words: Vec<String> = text
        .split_whitespace()
        // Whom it names is no part of the question.
        .filter(|word| !word.starts_with(['@', '＠']))
        .flat_map(|word| word.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))))
        .map(|word| word.trim_matches('.').to_lowercase())
        .collect();
    let is_named = |repo: &&Repo| words.contains(&repo.name.to_lowercase());
    view.repos.iter().filter(is_named).collect()
}

/// What is in the way of every post.
struct Wall {
    standing: Standing,
    code: Option<Code>,
    why: String,
    until: Option<i64>,
}

fn wall(look: &Look, until: Option<(i64, bool)>) -> Option<Wall> {
    let wall = |standing, code, why: &str| {
        Some(Wall {
            standing,
            code,
            why: why.to_string(),
            until: None,
        })
    };
    if !look.space.takes_part {
        return wall(Standing::NotReady, None, words::ROLE);
    }
    if !look.linked {
        return wall(Standing::NotReady, None, words::NO_LINK);
    }
    if look.space.paused {
        return wall(Standing::Paused, None, words::PAUSED);
    }
    // It goes on in some seconds by itself: nobody has to do anything.
    if !look.view.looked {
        return wall(Standing::Waiting, None, words::STARTING);
    }
    let is_usable = |repo: &Repo| repo.is_here() || repo.there().is_some();
    if !look.view.repos.iter().any(is_usable) {
        let of_core = why_not_there(look.view, look.view.repos.iter().map(|repo| &repo.id));
        let (code, why) = of_core.unwrap_or_else(|| (Code::Repository, words::NO_REPOSITORY.to_string()));
        return wall(Standing::NotReady, Some(code), &why);
    }
    if let Some(Err(not)) = look.ready {
        return wall(Standing::NotReady, None, &words::not_ready(not));
    }
    let (until, of_hour) = until?;
    let why = match of_hour {
        true => words::hour_used(look.rights.per_hour, until, look.offset),
        false => words::day_used(look.rights.per_day, until, look.offset),
    };
    Some(Wall {
        until: Some(until),
        ..wall(Standing::Limit, None, &why)?
    })
}

/// What a post would start.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Want {
    kind: Kind,
    branch: Option<String>,
    repos: Vec<String>,
    there: Option<Core>,
}

fn is_old(waiting: &Waiting, now: i64) -> bool {
    let since = match waiting.work {
        // By the author's clock, when that is not ahead of this one.
        None => waiting.at.min(waiting.seen),
        // Announced work is as old as its announcement.
        Some(_) => waiting.seen,
    };
    now - since > OLD_AFTER
}

/// Why an old post waits. Whether its author's clock is right is not known here: only what
/// this computer saw itself is said without a word about that.
fn why_old(waiting: &Waiting, now: i64) -> String {
    match now - waiting.seen > OLD_AFTER {
        true => words::OLD.to_string(),
        false => words::old_there(&waiting.name),
    }
}

/// What stands in the way of one post, the most lasting reason first.
fn want(look: &Look, waiting: &Waiting) -> Result<Want, (Code, String)> {
    if !waiting.go && is_old(waiting, look.now) {
        return Err((Code::Old, why_old(waiting, look.now)));
    }
    // It comes from a computer that was away when the user switched the agent on, or whose
    // clock is behind.
    if !waiting.go && waiting.at < look.rights.on_at {
        return Err((Code::Old, words::before(&waiting.name)));
    }
    // What follows goes by where the repositories are.
    if !look.view.looked {
        return Err((Code::Next, words::STARTING.to_string()));
    }
    let mut want = Want {
        kind: Kind::Talk,
        branch: waiting.branch.clone(),
        repos: Vec::new(),
        there: None,
    };
    let mut name = "";
    if waiting.branch.is_none() {
        (want.repos, want.there) = asked_about(look.view, &waiting.text);
    }
    if let Some(id) = &waiting.branch {
        let branch = look.view.branch(id);
        name = branch.map_or("", |branch| branch.name.as_str());
        let Some(branch) = branch.filter(|branch| branch.open) else {
            return Err((Code::Closed, words::CLOSED.to_string()));
        };
        let asked_for = waiting.work.as_ref().map_or(&branch.repos, |work| &work.repos);
        (want.repos, want.there) = grounds(look.view, asked_for);
        if want.repos.is_empty() {
            let names: Vec<String> = asked_for
                .iter()
                .filter_map(|id| look.view.repo(id))
                .map(|repo| repo.name.clone())
                .collect();
            let why = || match names.is_empty() {
                true => words::NO_REPOSITORY.to_string(),
                false => words::not_connected(&names),
            };
            return Err(why_not_there(look.view, asked_for).unwrap_or_else(|| (Code::Repository, why())));
        }
        if look.rights.level >= Level::Changes {
            want.kind = Kind::Work;
        }
    }
    if look.now < waiting.later {
        let code = waiting.code.unwrap_or(Code::Next);
        let why = waiting.why.clone().unwrap_or_else(|| words::NO_PLACE.to_string());
        return Err((code, why));
    }
    if want.kind == Kind::Work {
        let branch = waiting.branch.as_ref().and_then(|id| look.view.branch(id));
        if branch.is_some_and(|branch| !branch.conflicts.is_empty()) {
            return Err((Code::Conflict, words::conflict(name)));
        }
    }
    if want.branch.is_some() && look.running.iter().any(|running| running.branch == want.branch) {
        return Err((Code::Branch, words::branch_works(name)));
    }
    if look.busy.of(want.kind) {
        let why = match look.busy.talk && look.busy.work {
            true => words::TWO_RUNS,
            false => words::ONE_RUN,
        };
        return Err((Code::Next, why.to_string()));
    }
    Ok(want)
}

/// How many agents a post asks, and which place this one has among them. All of them start at
/// the same time, so none can read who takes what: each computer works its place out alone,
/// from the same post and from what it was told of the others. One that is off, paused, at its
/// limit, cannot run or is away does nothing now and has no place. `None`: it asks nobody else.
pub(crate) fn place(view: &View, waiting: &Waiting) -> Option<(usize, usize)> {
    let me = view.me.as_str();
    let can_start = |id: &str| {
        let member = view.member(id);
        member.is_some_and(|member| {
            let told = member.told.as_ref();
            member.online
                && told.is_some_and(|told| {
                    told.level != Level::Off
                        && matches!(told.standing, Standing::Ready | Standing::Working | Standing::Waiting)
                })
        })
    };
    // Those that a post names stand in its order. All of them have no order there: the ids
    // give one that is the same on every computer.
    let mut asked: Vec<&str> = match waiting.all {
        true => view.members.iter().map(|member| member.id.as_str()).collect(),
        false => waiting.agents.iter().map(String::as_str).collect(),
    };
    if waiting.all {
        asked.sort_unstable();
    }
    asked.retain(|id| *id == me || can_start(id));
    let place = asked.iter().position(|id| *id == me)? + 1;
    (asked.len() > 1).then_some((asked.len(), place))
}

/// How it stands with the agent in one workspace, and what can start.
pub(crate) fn look(look: &Look) -> Outlook {
    let (hour, today, until) = used(look.turns, look.rights, look.now);
    let mut out = Outlook {
        hour,
        today,
        ..Outlook::default()
    };
    if look.rights.level == Level::Off {
        return out;
    }
    let wall = wall(look, until);
    let mut wants: Vec<Option<Want>> = Vec::new();
    for waiting in &look.talk.waiting {
        // Work that an answer announced is counted with that answer.
        let stops = |wall: &&Wall| wall.standing != Standing::Limit || waiting.work.is_none();
        let wall = wall.as_ref().filter(stops);
        let (want, reason) = match (want(look, waiting), wall) {
            (Ok(want), None) => (Some(want), (Code::Next, words::NEXT.to_string())),
            (Err((code, why)), None) => (None, (code, why)),
            (Err((code, why)), Some(_)) if code.is_lasting() => (None, (code, why)),
            (_, Some(wall)) => (None, (wall.code.unwrap_or(Code::Next), wall.why.clone())),
        };
        wants.push(want);
        out.reasons.push(reason);
    }
    let conflicts = conflicts(look, &mut out.leave);
    out.settles = conflicts.is_some();
    out.next.extend(talk(look, &wants));
    let settle = conflicts.filter(|_| wall.is_none() && !look.busy.work);
    out.next.extend(work(look, &wants, settle));

    let waits = out.reasons.first().cloned();
    (out.standing, out.code, out.why) = match (&wall, waits) {
        _ if !look.running.is_empty() => (Standing::Working, None, None),
        (Some(wall), _) => (wall.standing, wall.code, Some(wall.why.clone())),
        _ if look.talk.rounds => (Standing::Rounds, None, Some(words::ROUNDS.to_string())),
        (None, Some((code, why))) => {
            let why = words::waiting(out.reasons.len(), &why);
            (Standing::Waiting, Some(code), Some(why))
        }
        (None, None) => (Standing::Ready, None, None),
    };
    if out.standing == Standing::Limit {
        out.until = wall.and_then(|wall| wall.until);
    }
    out
}

/// The turn that answers: the oldest post that can be answered now, with the others for the
/// same branch.
fn talk(look: &Look, wants: &[Option<Want>]) -> Option<Next> {
    group(look, wants, |_, want| want.kind == Kind::Talk)
}

/// The turn that works: what an answer announced goes first, then a conflict, as all other
/// work in its branch waits for that.
fn work(look: &Look, wants: &[Option<Want>], settle: Option<Next>) -> Option<Next> {
    let announced = |waiting: &Waiting, want: &Want| want.kind.writes() && waiting.work.is_some();
    let asked = |waiting: &Waiting, want: &Want| want.kind.writes() && waiting.work.is_none();
    group(look, wants, announced)
        .or(settle)
        .or_else(|| group(look, wants, asked))
}

/// The posts of one turn: they are for the same branch, and at the same computer. The posts of whoever had the fewest
/// runs of the last hour go first, so that nobody who writes a lot keeps the others waiting.
fn group(look: &Look, wants: &[Option<Want>], fits: impl Fn(&Waiting, &Want) -> bool) -> Option<Next> {
    let mut had: BTreeMap<&str, usize> = BTreeMap::new();
    for turn in look
        .turns
        .iter()
        .filter(|turn| turn.counts && turn.at > look.now - HOUR)
    {
        for asker in &turn.asked_by {
            *had.entry(&asker.member).or_default() += 1;
        }
    }
    let mut order: Vec<(usize, usize, &Waiting, &Want)> = Vec::new();
    for (at, (waiting, want)) in look.talk.waiting.iter().zip(wants).enumerate() {
        if let Some(want) = want.as_ref().filter(|want| fits(waiting, want)) {
            let had = had.entry(&waiting.author).or_default();
            order.push((*had, at, waiting, want));
            *had += 1;
        }
    }
    order.sort_by_key(|(had, at, _, _)| (*had, *at));
    let mut found: Option<Next> = None;
    for (_, _, waiting, want) in order {
        let follows = waiting.work.as_ref().map(|work| work.turn.clone());
        let next = found.get_or_insert_with(|| Next {
            kind: want.kind,
            branch: want.branch.clone(),
            repos: want.repos.clone(),
            there: want.there.clone(),
            posts: Vec::new(),
            follows: follows.clone(),
        });
        let is_alike = next.branch == want.branch && next.there == want.there && next.follows == follows;
        if is_alike && next.posts.len() < RE_MAX {
            next.posts.push(waiting.post.clone());
        }
    }
    let place = |post: &String| look.talk.waiting.iter().position(|waiting| waiting.post == *post);
    if let Some(next) = &mut found {
        next.posts.sort_by_key(place);
    }
    found
}

/// The first branch with a conflict this agent settles, and those that are for the user.
fn conflicts(look: &Look, leave: &mut Vec<(String, String)>) -> Option<Next> {
    if look.rights.level < Level::Changes {
        return None;
    }
    let mut first = None;
    for branch in look.view.branches.iter().filter(|branch| branch.open) {
        let mut repos = Vec::new();
        for conflict in &branch.conflicts {
            let settled = look.talk.settled.get(&settled_key(&branch.id, &conflict.repo));
            match settled.filter(|settled| look.now - settled.at < DAY) {
                Some(settled) if settled.times >= SETTLES_MAX => {
                    if !settled.left {
                        leave.push((branch.id.clone(), conflict.repo.clone()));
                    }
                }
                _ => repos.push(conflict.repo.clone()),
            }
        }
        let (repos, there) = grounds(look.view, &repos);
        let works = look
            .running
            .iter()
            .any(|running| running.branch.as_ref() == Some(&branch.id));
        let later = look
            .settle_later
            .get(&branch.id)
            .is_some_and(|(later, _)| look.now < *later);
        if first.is_none() && !repos.is_empty() && !works && !later {
            first = Some(Next {
                kind: Kind::Settle,
                branch: Some(branch.id.clone()),
                repos,
                there,
                ..Next::default()
            });
        }
    }
    first
}

pub(crate) fn settled_key(branch: &str, repo: &str) -> String {
    format!("{branch}/{repo}")
}

/// The conversation that a turn goes on in; `None`: it begins one. One that read the code at
/// another computer (`there`) knows it by other tools and is told other rules: it goes on only
/// where it was.
pub(crate) fn thread(talk: &Talk, branch: Option<&str>, there: &str, program: &str, now: i64) -> Option<Thread> {
    let thread = talk.threads.get(branch.unwrap_or(""))?;
    if thread.there != there {
        return None;
    }
    let rests = now - thread.ended;
    let goes_on = match branch {
        Some(_) => rests < WORK_REST || thread.read < WORK_READ,
        None => rests < TALK_REST && thread.turns < TALK_TURNS,
    };
    (goes_on && !thread.id.is_empty() && thread.program == program).then(|| thread.clone())
}

/// Whether posts, or a conflict in a branch, wait for something only the user can do. A
/// conflict that the user has to settle is counted with the branches. What only the person of
/// another computer can do is not for this one.
pub(crate) fn needs(out: &Outlook) -> bool {
    let is_of_core = out.code.is_some_and(Code::is_of_core);
    let cannot = out.standing == Standing::NotReady && !is_of_core && (out.settles || !out.reasons.is_empty());
    let waits = |code: &Code| matches!(code, Code::Held | Code::Old | Code::Level | Code::Repository);
    cannot || out.reasons.iter().any(|(code, _)| waits(code))
}
