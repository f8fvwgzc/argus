//! Work on a repository that is not on this computer, at a member who has it.
//!
//! The computer of the person who made a workspace is its core. An agent whose computer does
//! not have a repository works there: its program runs here, with the account of its user, and
//! every read, search and change is a call over the link. The code stays on the other computer,
//! which decides anew at each call whether this one may.

use crate::core::session::{ARGS_MAX, AT_ONCE, RUN, TEXT_MAX};
use crate::host::Host;
use crate::lanes::{Sent, Settler};
use crate::proto::{CoreAnswer, CoreAsk, KNOWS};
use crate::team::{lock, Inner, Space, Team};
use crate::text::{clean_line, clean_path, clean_text, random_hex, NAME_CHARS};
use crate::{Fingerprint, Stream};
use argus_projects::bundle::is_commit_id;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a call waits for a connection that was lost.
const CALL_WAITS: Duration = Duration::from_secs(30);
/// How long a command can take with its wait for a place. The other computer ends it earlier.
const RUN_WAITS: Duration = Duration::from_secs(960);
/// How long to wait before the other computer is asked once more.
const AGAIN: Duration = Duration::from_millis(500);
/// Without the member for so long the work there is over: that computer ends it then too.
const LOST: Duration = Duration::from_secs(120);
/// For so long it is tried to tell another computer something that it has to know.
const OWES: Duration = Duration::from_secs(24 * 3_600);
/// Characters of a sentence of another computer.
const TEXT_CHARS: usize = 1_000;
/// The tools after which nothing is other than before. One of them can be asked twice.
const READS: [&str; 4] = ["list_files", "read_file", "search_text", "show_changes"];

/// Where this computer's agent can work on a repository that is not connected here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Elsewhere {
    /// The member, and the name people know that computer by.
    pub member: String,
    pub name: String,
    pub state: Open,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Open {
    /// It is there and its person lets the agents of members work on it.
    Yes,
    /// Its person did not allow it, or did not decide yet.
    #[default]
    No,
    /// Its Argus is too old for that.
    Old,
    Away,
}

/// What a turn wants to work on at the other computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BeginThere {
    /// The id of the turn, for the lists people see.
    pub turn: String,
    /// The branch; `None` for a turn that reads what the default branch has.
    pub lane: Option<String>,
    pub repos: Vec<String>,
    pub write: bool,
    pub limit: Duration,
}

/// What a turn has at the other computer until [`Team::end_there`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkThere {
    /// For the calls that follow. Never told to the agent's program.
    pub id: String,
    pub member: String,
    pub name: String,
    pub places: Vec<PlaceThere>,
    /// The last turn there ended early: its files are still there and not committed.
    pub cut: bool,
    /// Commands can be run there, with the tool `run_command`.
    pub runs: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaceThere {
    pub rid: String,
    pub write: bool,
    /// `#fix-login`, or `main at 1a2b3c4`.
    pub at: String,
    /// Commits of others came into the branch since the last turn there.
    pub moved: bool,
    /// The files both sides changed, when this turn has to settle them.
    pub conflict: Vec<String>,
}

/// Why nothing can be done there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoThere {
    /// Somebody works in the folder, or all places are taken. It can go in a moment.
    Busy,
    /// Its folder there has files that nobody sent and that no turn of its own left.
    Held,
    /// A conflict in it is for the person there.
    Conflict,
    /// The branch was closed.
    Closed,
    /// The person there does not allow it, or did not decide yet.
    NotOpen,
    Away,
    Old,
    /// The person there ended it.
    Stopped,
    /// Something else, in a sentence for the user.
    Failed(String),
}

impl Open {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Open::Yes => "open",
            Open::No => "closed",
            Open::Old => "old",
            Open::Away => "away",
        }
    }
}

/// The turns of this computer's agent at other members.
#[derive(Default)]
pub(crate) struct There {
    works: Mutex<BTreeMap<String, Arc<Work>>>,
    /// What other computers have to know and did not answer to yet, in its order.
    owed: Mutex<Vec<Arc<Owed>>>,
    /// Held by the one who tells it.
    paying: Mutex<()>,
}

/// The end of a turn nobody waits for, or a conflict that this computer's agent leaves. Without
/// it the other computer would keep the branch for a turn that is over.
struct Owed {
    member: Fingerprint,
    ask: CoreAsk,
    since: Instant,
}

struct Work {
    workspace: String,
    member: Fingerprint,
    name: String,
    /// What that computer knows the turn by. It is a secret of the two.
    key: String,
    turn: String,
    /// The repositories it writes in.
    writes: Vec<String>,
    now: Mutex<Now>,
    changed: Condvar,
}

#[derive(Default)]
struct Now {
    /// Why it is over before its end, as a sentence.
    over: Option<String>,
    running: u32,
    lost: Option<Instant>,
    /// The files that a call changed there, or may have changed, by repository.
    wrote: BTreeSet<(String, String)>,
}

/// Why there is no answer to a question.
enum Lost {
    /// The other computer cannot have heard it.
    NotSent,
    /// It may have.
    NoAnswer,
}

/// One of the calls that run now.
struct Running<'a>(&'a Work);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock(&self.0.now).running -= 1;
        self.0.changed.notify_one();
    }
}

impl Space {
    /// Where this computer's agent can work on the repository `rid`, which is not connected here:
    /// at one who lets it, whoever made the workspace before the others. While nobody does, it is
    /// for whoever made it to say yes, or to come back.
    pub(crate) fn elsewhere(&self, rid: &str) -> Option<Elsewhere> {
        self.hosts(rid).into_iter().next()
    }

    /// Every member who has the repository, the best one first.
    fn hosts(&self, rid: &str) -> Vec<Elsewhere> {
        if self.project_of(rid).is_some() || !self.takes_part() || self.is_gone(rid) {
            return Vec::new();
        }
        let state = |id: &Fingerprint| match self.live.get(id).filter(|live| live.connected) {
            None => Open::Away,
            // It did not say hello yet.
            Some(live) if live.told.v == 0 => Open::Away,
            Some(live) if live.told.v < KNOWS => Open::Old,
            Some(live) if live.agents_here => Open::Yes,
            Some(_) => Open::No,
        };
        let others = self.others().map(|(id, _)| *id).filter(|id| self.has_a_part(id));
        let mut all: Vec<(Open, bool, Fingerprint)> = others
            .filter(|id| self.has_repo(id, rid))
            .map(|id| (state(&id), id != self.admin, id))
            .collect();
        let rank = |open: Open| match open {
            Open::Yes => 0,
            Open::No => 1,
            Open::Old => 2,
            Open::Away => 3,
        };
        // Of one who is not here it may not be known that it has the repository.
        let added = self
            .repos
            .all
            .get(rid)
            .and_then(|repo| Fingerprint::parse(&repo.told.added_by));
        let silent = |id: &Fingerprint| {
            let heard = self.live.get(id).is_some_and(|live| live.connected && live.told.v > 0);
            *id != self.me && self.has_a_part(id) && !heard && !all.iter().any(|(_, _, one)| one == id)
        };
        let known = match all.is_empty() {
            true => [added, Some(self.admin)].into_iter().flatten().find(silent),
            false => added.filter(|id| *id == self.admin).filter(silent),
        };
        all.extend(known.map(|id| (Open::Away, id != self.admin, id)));
        all.sort_by_key(|(open, other, id)| (*open != Open::Yes, *other, rank(*open), id.hex()));
        let one = |(state, _, id): (Open, bool, Fingerprint)| Elsewhere {
            member: id.hex(),
            name: clean_line(&self.name_of(&id), NAME_CHARS),
            state,
        };
        all.into_iter().map(one).collect()
    }
}

/// `elsewhere` of a repository in the local API.
pub(crate) fn elsewhere_json(space: &Space, rid: &str) -> Value {
    space.elsewhere(rid).map_or(
        Value::Null,
        |there| json!({ "member": there.member, "name": there.name, "state": there.state.word() }),
    )
}

/// A sentence of another computer, for the user or the agent here.
fn said(answer: &CoreAnswer) -> Option<String> {
    let text = clean_text(answer.text.as_deref()?);
    let text: String = text.chars().take(TEXT_CHARS).collect();
    Some(text.trim().to_string()).filter(|text| !text.is_empty())
}

/// Why the work there is over, when `why` is one of the words that say so.
fn is_over(why: &str, name: &str) -> Option<String> {
    Some(match why {
        "stopped" => format!("{name} stopped it on that computer."),
        "closed_here" => format!("{name} does not let the agents of members work on that computer."),
        "paused" => "All agents of the workspace are paused.".to_string(),
        "no" => format!("You may not work on {name}'s computer any more."),
        "over" => format!("The work on {name}'s computer is over. What was changed is still there."),
        _ => return None,
    })
}

impl Inner {
    /// One question and its answer. Every step waits, but no longer than `limit` for the answer.
    fn ask_core(
        &self,
        member: &Fingerprint,
        ask: &CoreAsk,
        more: &[u8],
        limit: Duration,
    ) -> Result<(CoreAnswer, String), Lost> {
        let stream = self.link.open_stream(member, ask).map_err(|_| Lost::NotSent)?;
        let Stream { mut reader, mut writer } = stream;
        // The other side can have closed it with an answer before it had everything.
        let _ = writer.write_all(more).map(|()| writer.finish());
        let answer = reader.read_answer(limit).ok().flatten().ok_or(Lost::NoAnswer)?;
        let answer: CoreAnswer = serde_json::from_value(answer).map_err(|_| Lost::NoAnswer)?;
        let mut text = Vec::new();
        let most = TEXT_MAX as u64 + 4_096;
        (&mut reader)
            .take(most)
            .read_to_end(&mut text)
            .map_err(|_| Lost::NoAnswer)?;
        let text = String::from_utf8_lossy(&text).into_owned();
        Ok((answer, text))
    }

    /// The member who has all of `rids`, or why there is none.
    fn host_for(&self, workspace: &str, rids: &[String]) -> Result<(Fingerprint, String), NoThere> {
        let st = self.state();
        let failed = |text: &str| NoThere::Failed(text.to_string());
        let space = st.spaces.get(workspace);
        let space = space.ok_or_else(|| failed("There is no such workspace on this computer."))?;
        space.may_act().map_err(|error| NoThere::Failed(format!("{error:#}")))?;
        if !st.config.on {
            return Err(NoThere::Away);
        }
        let all: Vec<Vec<Elsewhere>> = rids.iter().map(|rid| space.hosts(rid)).collect();
        let Some(first) = all.first() else {
            return Err(failed("No repository was named."));
        };
        if let Some(none) = all.iter().position(Vec::is_empty) {
            let name = space.repo_name(&rids[none]);
            return Err(NoThere::Failed(format!(
                "No member of this workspace has {name} connected."
            )));
        }
        let has_all = |one: &&Elsewhere| {
            all.iter()
                .all(|hosts| hosts.iter().any(|host| host.member == one.member))
        };
        let Some(host) = first.iter().find(has_all) else {
            return Err(failed(
                "These repositories are on the computers of different members. Work on one of them at a time.",
            ));
        };
        let id = Fingerprint::parse(&host.member).ok_or(NoThere::Away)?;
        match host.state {
            Open::Yes => Ok((id, host.name.clone())),
            Open::No => Err(NoThere::NotOpen),
            Open::Old => Err(NoThere::Old),
            Open::Away => Err(NoThere::Away),
        }
    }

    /// That computer ended a turn. [`Team::over_there`] says it to whoever runs the program.
    pub(crate) fn on_ended(&self, from: Fingerprint, turn: &str, why: &str) {
        let works = lock(&self.there.works);
        for work in works.values().filter(|work| work.member == from && work.turn == turn) {
            if let Some(why) = is_over(why, &work.name) {
                work.end(why);
            }
        }
    }

    fn work_there(&self, work: &str) -> Option<Arc<Work>> {
        lock(&self.there.works).get(work).cloned()
    }

    fn end_ask(&self, work: &Work, well: bool) -> CoreAsk {
        CoreAsk {
            t: "core".to_string(),
            w: work.workspace.clone(),
            what: "end".to_string(),
            turn: work.turn.clone(),
            boot: self.core.boot.clone(),
            key: work.key.clone(),
            well,
            ..CoreAsk::default()
        }
    }

    /// Ask for the end again and again until there is an answer. `None`: there was none.
    fn ask_end(&self, work: &Work, message: &str, well: bool, wait: Duration) -> Option<CoreAnswer> {
        let ask = self.end_ask(work, well);
        let until = Instant::now() + wait;
        loop {
            match self.ask_core(&work.member, &ask, message.as_bytes(), self.pace.transfer) {
                Ok((answer, _)) if answer.why.as_deref() != Some("busy") => return Some(answer),
                Ok(_) | Err(_) => {}
            }
            if Instant::now() >= until || !self.pause(AGAIN) {
                return None;
            }
        }
    }

    /// The end of a turn nobody waits for: it only frees the places there.
    fn end_later(self: &Arc<Self>, work: &Work) {
        self.owe(work.member, self.end_ask(work, false));
    }

    /// Tell `member` this as soon as it is there.
    fn owe(self: &Arc<Self>, member: Fingerprint, ask: CoreAsk) {
        let since = Instant::now();
        lock(&self.there.owed).push(Arc::new(Owed { member, ask, since }));
        self.pay_soon();
    }

    /// Each tick: what could not be told until now, to those who are there again.
    pub(crate) fn pay_all(self: &Arc<Self>) {
        let members: BTreeSet<Fingerprint> = {
            let mut owed = lock(&self.there.owed);
            owed.retain(|one| one.since.elapsed() < OWES);
            owed.iter().map(|one| one.member).collect()
        };
        let st = self.state();
        let is_there = |member: &Fingerprint| st.spaces.values().any(|space| space.is_connected(member));
        let any = members.iter().any(is_there);
        drop(st);
        if any {
            self.pay_soon();
        }
    }

    fn pay_soon(self: &Arc<Self>) {
        let inner = self.clone();
        // Without a thread the next tick tries it again.
        let _ = std::thread::Builder::new()
            .name("argus-team-there-end".to_string())
            .spawn(move || {
                let Ok(_one) = inner.there.paying.try_lock() else {
                    return;
                };
                let mut away: BTreeSet<Fingerprint> = BTreeSet::new();
                while !inner.stop.load(SeqCst) {
                    let next = lock(&inner.there.owed)
                        .iter()
                        .find(|one| !away.contains(&one.member))
                        .cloned();
                    let Some(next) = next else {
                        return;
                    };
                    if !inner.pay(&next) {
                        away.insert(next.member);
                    }
                }
            });
    }

    /// Whether it knows it now.
    fn pay(&self, owed: &Arc<Owed>) -> bool {
        let told = match self.ask_core(&owed.member, &owed.ask, b"", CALL_WAITS) {
            Ok((answer, _)) => answer.why.as_deref() != Some("busy"),
            Err(_) => false,
        };
        if told {
            lock(&self.there.owed).retain(|one| !Arc::ptr_eq(one, owed));
        }
        told
    }

    /// What `member` has to know before a new turn begins there: else that turn would wait for
    /// one that is over.
    fn pay_first(&self, member: &Fingerprint) {
        let all: Vec<Arc<Owed>> = lock(&self.there.owed)
            .iter()
            .filter(|one| one.member == *member)
            .cloned()
            .collect();
        let _ = all.iter().all(|one| self.pay(one));
    }

    /// The agent here leaves a conflict of its own that is at another computer: the person there
    /// has the folder with it. `false`: there is none.
    pub(crate) fn leave_there(self: &Arc<Self>, workspace: &str, lid: &str, rid: &str) -> bool {
        let members: BTreeSet<Fingerprint> = {
            let st = self.state();
            let Some(space) = st.spaces.get(workspace) else {
                return false;
            };
            let stuck = space.stuck_now(rid, lid).iter().filter(|stuck| stuck.why.is_none());
            let of_mine = stuck.filter_map(|stuck| {
                let on = space.member_of(&stuck.member).filter(|on| *on != space.me)?;
                (space.settler(rid, lid, &on, &stuck.commit) == Settler::Guest(space.me)).then_some(on)
            });
            of_mine.collect()
        };
        for member in &members {
            let ask = CoreAsk {
                t: "core".to_string(),
                w: workspace.to_string(),
                what: "leave".to_string(),
                boot: self.core.boot.clone(),
                lid: Some(lid.to_string()),
                rids: vec![rid.to_string()],
                ..CoreAsk::default()
            };
            self.owe(*member, ask);
        }
        !members.is_empty()
    }
}

impl Work {
    fn end(&self, why: String) -> String {
        lock(&self.now).over.get_or_insert(why).clone()
    }

    /// Wait for one of the few places for calls at a time. `None`: it took too long.
    fn run(&self) -> Option<Running<'_>> {
        let until = Instant::now() + CALL_WAITS;
        let mut now = lock(&self.now);
        while now.running >= AT_ONCE {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            now = match self.changed.wait_timeout(now, left) {
                Ok((now, _)) => now,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        now.running += 1;
        Some(Running(self))
    }
}

/// Everything another computer says of a turn, cleaned.
fn work_of(answer: CoreAnswer, id: &str, member: &Fingerprint, name: &str, ask: &BeginThere) -> WorkThere {
    let place = |place: crate::proto::WirePlace| {
        let paths = place.conflict.iter().filter_map(|path| clean_path(path));
        ask.repos.contains(&place.rid).then(|| PlaceThere {
            write: place.write && ask.write,
            at: clean_line(&place.at, 100),
            moved: place.moved,
            conflict: paths.take(200).collect(),
            rid: place.rid,
        })
    };
    WorkThere {
        id: id.to_string(),
        member: member.hex(),
        name: name.to_string(),
        places: answer
            .places
            .into_iter()
            .filter_map(place)
            .take(ask.repos.len())
            .collect(),
        cut: answer.cut,
        runs: answer.runs && ask.write,
    }
}

fn sent_of(sent: crate::proto::WireSent) -> Sent {
    let path = |path: &String| clean_path(path);
    let why = |text: &str| clean_line(text, TEXT_CHARS);
    let left_out = sent
        .left_out
        .iter()
        .filter_map(|(one, reason)| Some((path(one)?, why(reason))));
    Sent {
        commit: sent.commit.filter(|commit| is_commit_id(commit)),
        files: sent.files,
        left_out: left_out.take(100).collect(),
        marked: sent.marked.iter().filter_map(path).take(100).collect(),
        why: sent.why.as_deref().map(why).filter(|text| !text.is_empty()),
        rid: sent.rid,
    }
}

impl Team {
    /// Begin a turn at the member who has these repositories. It can take minutes the first
    /// time, when the folder for it is made there: at most `ask.limit`.
    pub fn begin_there(&self, _host: &Arc<dyn Host>, workspace: &str, ask: &BeginThere) -> Result<WorkThere, NoThere> {
        let inner = &self.inner;
        let (member, name) = inner.host_for(workspace, &ask.repos)?;
        let frame = CoreAsk {
            t: "core".to_string(),
            w: workspace.to_string(),
            what: "begin".to_string(),
            // An id of the caller can have any form; this one names nothing.
            turn: blake3::hash(ask.turn.as_bytes()).to_hex()[..32].to_string(),
            boot: inner.core.boot.clone(),
            lid: ask.lane.clone(),
            rids: ask.repos.clone(),
            write: ask.write,
            ..CoreAsk::default()
        };
        let work = |key: &str| Work {
            workspace: workspace.to_string(),
            member,
            name: name.clone(),
            key: key.to_string(),
            turn: frame.turn.clone(),
            writes: if ask.write { ask.repos.clone() } else { Vec::new() },
            now: Mutex::default(),
            changed: Condvar::new(),
        };
        let until = Instant::now() + ask.limit;
        inner.pay_first(&member);
        if let Some(lane) = &ask.lane {
            inner.until_begun(workspace, &member, &ask.repos, lane, until);
        }
        let answer = loop {
            // The same turn gets the same answer there, however often it is asked for.
            let left = until.saturating_duration_since(Instant::now());
            match inner.ask_core(&member, &frame, b"", left) {
                Ok((answer, _)) => break answer,
                Err(lost) if Instant::now() >= until || !inner.pause(AGAIN) => {
                    if let Lost::NoAnswer = lost {
                        inner.end_later(&work(""));
                    }
                    return Err(NoThere::Away);
                }
                Err(_) => {}
            }
        };
        if !answer.ok {
            return Err(match answer.why.as_deref().unwrap_or_default() {
                "busy" | "full" => NoThere::Busy,
                "held" => NoThere::Held,
                "conflict" => NoThere::Conflict,
                "closed" => NoThere::Closed,
                "closed_here" => NoThere::NotOpen,
                "stopped" => NoThere::Stopped,
                "disk" => NoThere::Failed(format!("{name}'s computer has too little room on its disk.")),
                "none" => NoThere::Failed(format!(
                    "{name}'s computer does not have this repository in this branch."
                )),
                why => {
                    let text = is_over(why, &name).or_else(|| said(&answer));
                    NoThere::Failed(text.unwrap_or_else(|| format!("{name}'s computer could not begin this.")))
                }
            });
        }
        let id = format!("t_{}", random_hex::<8>());
        let begun = work_of(answer.clone(), &id, &member, &name, ask);
        let work = Arc::new(work(&answer.key));
        if begun.places.len() != ask.repos.len() || answer.key.is_empty() {
            inner.end_later(&work);
            let text = format!("{name}'s computer gave an answer that cannot be read.");
            return Err(NoThere::Failed(text));
        }
        lock(&inner.there.works).insert(id, work);
        Ok(begun)
    }

    /// One call of a tool of [`Team::code_tools`], or of a graph tool as `graph:<its name>`.
    /// An error is a sentence for the agent.
    pub fn call_there(&self, work: &str, rid: &str, tool: &str, args: &Value) -> Result<String, String> {
        let inner = &self.inner;
        let work = inner.work_there(work).ok_or("This turn is over.")?;
        if let Some(over) = lock(&work.now).over.clone() {
            return Err(over);
        }
        let sent = serde_json::to_vec(args).unwrap_or_default();
        if sent.len() as u64 > ARGS_MAX {
            return Err("This is more than one call can take. Do it in smaller parts.".to_string());
        }
        let name = &work.name;
        let ask = CoreAsk {
            t: "core".to_string(),
            w: work.workspace.clone(),
            what: "call".to_string(),
            key: work.key.clone(),
            rid: rid.to_string(),
            tool: tool.to_string(),
            ..CoreAsk::default()
        };
        let busy = || format!("{name}'s computer is busy. Try it again in a moment.");
        let _running = work.run().ok_or_else(busy)?;
        let only_reads = READS.contains(&tool) || tool.starts_with("graph:");
        let wrote = || {
            let paths = ["path", "from", "to"].iter().filter_map(|key| args.get(key)?.as_str());
            let paths: Vec<&str> = if only_reads { Vec::new() } else { paths.collect() };
            let mut now = lock(&work.now);
            now.wrote
                .extend(paths.into_iter().map(|path| (rid.to_string(), path.to_string())));
        };
        let until = Instant::now() + CALL_WAITS;
        loop {
            let limit = if tool == RUN { RUN_WAITS } else { inner.pace.transfer };
            let is_late = match inner.ask_core(&work.member, &ask, &sent, limit) {
                Ok((answer, text)) if answer.ok => {
                    wrote();
                    return Ok(text);
                }
                Ok((answer, _)) => {
                    let why = answer.why.as_deref().unwrap_or_default();
                    if let Some(over) = is_over(why, name) {
                        return Err(work.end(over));
                    }
                    if why != "busy" {
                        return Err(said(&answer).unwrap_or_else(|| "This cannot be done there.".to_string()));
                    }
                    if Instant::now() >= until {
                        return Err(busy());
                    }
                    false
                }
                Err(Lost::NoAnswer) if tool == RUN => {
                    return Err(format!(
                        "The connection to {name}'s computer was lost while the command ran, so what came of it is \
                         not known. Run it again if you need it."
                    ));
                }
                Err(Lost::NoAnswer) if !only_reads => {
                    wrote();
                    return Err(format!(
                        "The connection to {name}'s computer was lost during this call. It is not known whether the \
                         change was made. Read the file again before you go on."
                    ));
                }
                Err(_) => Instant::now() >= until,
            };
            if is_late || !inner.pause(AGAIN) {
                return Err(format!(
                    "{name}'s computer cannot be reached now. Try it again in a moment."
                ));
            }
        }
    }

    /// The turn is over. When it ended well, what it changed is committed there and goes into
    /// the branch; else its files stay as they are, the next turn there is told, and the answer
    /// only says in which repositories how many files stay.
    pub fn end_there(&self, work: &str, message: &str, well: bool) -> Vec<Sent> {
        let inner = &self.inner;
        let Some(work) = lock(&inner.there.works).remove(work) else {
            return Vec::new();
        };
        if !well {
            // Nothing of it is sent, so nobody has to wait for a computer that is away.
            inner.end_later(&work);
            let mut left: BTreeMap<String, u32> = BTreeMap::new();
            for (rid, _) in &lock(&work.now).wrote {
                *left.entry(rid.clone()).or_default() += 1;
            }
            let one = |(rid, files)| Sent {
                rid,
                files,
                ..Sent::default()
            };
            return left.into_iter().map(one).collect();
        }
        let answer = inner.ask_end(&work, message, true, inner.pace.end_waits);
        let why = match answer {
            Some(answer) if answer.ok => {
                let mut sent: Vec<Sent> = answer.sent.into_iter().map(sent_of).collect();
                sent.retain(|sent| work.writes.contains(&sent.rid));
                return sent;
            }
            Some(answer) => {
                let over = is_over(answer.why.as_deref().unwrap_or_default(), &work.name);
                over.or_else(|| said(&answer))
                    .unwrap_or_else(|| format!("{}'s computer could not send it.", work.name))
            }
            None => {
                // It is told as not sent, and so it stays when that computer is back.
                inner.end_later(&work);
                format!(
                    "{}'s computer could not be reached. What was changed is still there and is not sent.",
                    work.name
                )
            }
        };
        let one = |rid: &String| Sent {
            rid: rid.clone(),
            why: Some(why.clone()),
            ..Sent::default()
        };
        work.writes.iter().map(one).collect()
    }

    /// Why the other computer ended this work before the turn was over, for the user here. It
    /// looks into the memory only.
    pub fn over_there(&self, work: &str) -> Option<String> {
        let inner = &self.inner;
        let work = inner.work_there(work)?;
        let (connected, open, paused) = {
            let st = inner.state();
            let space = st.spaces.get(&work.workspace);
            let live = space.and_then(|space| space.live.get(&work.member));
            let live = live.filter(|live| live.connected && live.told.v >= KNOWS);
            (
                live.is_some(),
                live.is_none_or(|live| live.agents_here),
                space.is_some_and(|space| space.agents.rules.paused),
            )
        };
        let mut now = lock(&work.now);
        if now.over.is_some() {
            return now.over.clone();
        }
        match connected {
            true => now.lost = None,
            false => drop(now.lost.get_or_insert_with(Instant::now)),
        }
        let is_lost = now.lost.is_some_and(|at| at.elapsed() >= LOST) || inner.stop.load(SeqCst);
        now.over = match () {
            _ if paused => is_over("paused", &work.name),
            _ if !open => is_over("closed_here", &work.name),
            _ if is_lost => Some(format!("The connection to {}'s computer was lost.", work.name)),
            _ => None,
        };
        now.over.clone()
    }

    /// The tools with which an agent reaches the files there, as MCP's `tools/list` gives
    /// them: name, description, `inputSchema` and `annotations`. Those that change something
    /// are there only for a turn that may `write`. `repos`: the names of its repositories.
    pub fn code_tools(write: bool, repos: &[String]) -> Vec<Value> {
        argus_projects::hands::tools(write, repos)
    }
}
