//! Which posts ask this computer's agent, in which order they are answered, and why one
//! waits. Nothing here has an effect: it looks at what is known and says what follows.

use crate::ending;
use crate::host::{Level, NotReady, Post, Ready, Space, Standing, View};
use crate::records::{Asked, Kind, Rights, Talk, Thread, Turn, Waiting, DAY, HOUR};
use crate::words::{self, Code};
use crate::RE_MAX;
use std::collections::BTreeMap;

/// A post older than this waits for the user's word: longer than a meeting, shorter than a
/// night.
pub(crate) const OLD_AFTER: i64 = 4 * HOUR;
/// A person's post is 0, an agent's one more than what it answers. A post with so many
/// starts nobody.
pub(crate) const CHAIN_MAX: u32 = 10;
/// How long an agent waits for the answer of one that was named in front of it.
pub(crate) const PATIENCE: i64 = 120;
/// So many of all agents start at the same time.
const AT_ONCE: usize = 3;
/// After so many turns in a row that settled a conflict of one branch and repository, the
/// next one there is for a person.
pub(crate) const SETTLES_MAX: u32 = 2;
/// The conversation without a branch goes on when its last turn is not older than this, and
/// has so many turns at most: the provider's cache is gone by then, and a long history costs
/// more than the block.
const TALK_REST: i64 = 30 * 60;
const TALK_TURNS: u32 = 5;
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
        if post.by_agent {
            for waiting in talk.waiting.iter_mut().filter(|w| post.re.contains(&w.post)) {
                waiting.answered.entry(post.author.clone()).or_insert(now);
            }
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
    if !look.view.repos.iter().any(|repo| repo.is_here()) {
        return wall(Standing::NotReady, Some(Code::Repository), words::NO_REPOSITORY);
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
    // What follows goes by the repositories that are here.
    if !look.view.looked {
        return Err((Code::Next, words::STARTING.to_string()));
    }
    let mut want = Want {
        kind: Kind::Talk,
        branch: waiting.branch.clone(),
        repos: Vec::new(),
    };
    let mut name = "";
    if let Some(id) = &waiting.branch {
        let branch = look.view.branch(id);
        name = branch.map_or("", |branch| branch.name.as_str());
        let Some(branch) = branch.filter(|branch| branch.open) else {
            return Err((Code::Closed, words::CLOSED.to_string()));
        };
        let asked_for = waiting.work.as_ref().map_or(&branch.repos, |work| &work.repos);
        let (here, away): (Vec<&String>, Vec<&String>) = asked_for
            .iter()
            .partition(|id| look.view.repo(id).is_some_and(|repo| repo.is_here()));
        if here.is_empty() {
            let names: Vec<String> = away
                .iter()
                .filter_map(|id| look.view.repo(id))
                .map(|repo| repo.name.clone())
                .collect();
            let why = match names.is_empty() {
                true => words::NO_REPOSITORY.to_string(),
                false => words::not_connected(&names),
            };
            return Err((Code::Repository, why));
        }
        want.repos = here.into_iter().cloned().collect();
        if look.rights.level >= Level::Changes {
            want.kind = Kind::Work;
        }
    }
    if !waiting.go && waiting.work.is_none() {
        if let Some((other, named)) = in_front(look, waiting) {
            return Err((Code::Order, words::after(&other, named)));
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

/// Whose agent starts before this one: its person's name, and whether the post names it. One
/// that is off, paused, at its limit, cannot run or is away is passed over. Each computer
/// works this out alone, from the same post and what it was told of the others.
fn in_front(look: &Look, waiting: &Waiting) -> Option<(String, bool)> {
    let me = look.view.me.as_str();
    let can_start = |id: &str| {
        let member = look.view.member(id);
        member.is_some_and(|member| {
            let told = member.told.as_ref();
            member.online
                && told.is_some_and(|told| {
                    told.level != Level::Off
                        && matches!(told.standing, Standing::Ready | Standing::Working | Standing::Waiting)
                })
        })
    };
    let name = |id: &str| {
        look.view
            .member(id)
            .map_or("", |member| member.name.as_str())
            .to_string()
    };
    if let Some(mine) = waiting.agents.iter().position(|id| id == me) {
        let mut start = waiting.seen;
        for other in waiting.agents[..mine].iter().filter(|id| can_start(id)) {
            let latest = start + PATIENCE;
            start = match waiting.answered.get(other) {
                Some(at) => (*at).clamp(start, latest),
                None => latest,
            };
            if look.now < start {
                return Some((name(other), true));
            }
        }
        return None;
    }
    if !waiting.all {
        return None;
    }
    let mut order: Vec<&str> = look
        .view
        .members
        .iter()
        .map(|member| member.id.as_str())
        .filter(|id| *id == me || can_start(id))
        .collect();
    let place = |id: &&str| *blake3::hash(format!("{}:{id}", waiting.post).as_bytes()).as_bytes();
    order.sort_by_key(place);
    let group = order.iter().position(|id| *id == me)? / AT_ONCE;
    if group == 0 || look.now >= waiting.seen + group as i64 * PATIENCE {
        return None;
    }
    order.get(group * AT_ONCE - 1).map(|id| (name(id), false))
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

/// The posts of one turn: they are for the same branch. The posts of whoever had the fewest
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
            posts: Vec::new(),
            follows: follows.clone(),
        });
        if next.branch == want.branch && next.follows == follows && next.posts.len() < RE_MAX {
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
                _ if look.view.repo(&conflict.repo).is_some_and(|repo| repo.is_here()) => {
                    repos.push(conflict.repo.clone());
                }
                _ => {}
            }
        }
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
                ..Next::default()
            });
        }
    }
    first
}

pub(crate) fn settled_key(branch: &str, repo: &str) -> String {
    format!("{branch}/{repo}")
}

/// The conversation that a turn goes on in; `None`: it begins one.
pub(crate) fn thread(talk: &Talk, branch: Option<&str>, program: &str, now: i64) -> Option<Thread> {
    let thread = talk.threads.get(branch.unwrap_or(""))?;
    let goes_on = branch.is_some() || (now - thread.ended < TALK_REST && thread.turns < TALK_TURNS);
    (goes_on && !thread.id.is_empty() && thread.program == program).then(|| thread.clone())
}

/// Whether posts, or a conflict in a branch, wait for something only the user can do. A
/// conflict that the user has to settle is counted with the branches.
pub(crate) fn needs(out: &Outlook) -> bool {
    let cannot = out.standing == Standing::NotReady && (out.settles || !out.reasons.is_empty());
    let waits = |code: &Code| matches!(code, Code::Held | Code::Old | Code::Level | Code::Repository);
    cannot || out.reasons.iter().any(|(code, _)| waits(code))
}
