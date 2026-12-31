//! How the commits of a branch of the workspace come together, for one branch in one
//! repository.
//!
//! Every computer keeps the branch as hidden refs: `line`, the branch as this computer knows
//! it, and a set `open/<member>/<commit>` of commits that the line does not have yet. One
//! computer, the keeper, takes the open commits of everybody into its line. The others follow
//! that line. Who the keeper is stands in a small register that every computer holds, and
//! another one takes over when the keeper is away while something waits.
//!
//! This file decides: who keeps, what is offered, what is taken, what waits and for whom. Git,
//! the link, the clock and the records are behind [`World`], so the same code runs in the
//! program and in the tests, where computers go away, messages are lost and programs are
//! killed between any two steps.
//!
//! What holds at every moment:
//! 1. The commits that hang on `line`, on `open` and on the branches of the copies never get
//!    fewer on one computer: a line that has to go back is offered in the same step, and only
//!    what the computer's OWN line has is taken out of `open`.
//! 2. So each commit Argus has seen is in somebody's line or is offered by somebody who goes on
//!    telling it.
//! 3. Only the keeper merges, and only commits the line does not have. So it ends.
//! 4. A commit that is offered is in the line, or it is named in `stuck` with one member.
//! 5. A folder changes in one way only: the fast-forward that git itself refuses when a file
//!    would be lost.
//! 6. A commit with the marks of a conflict in it is never offered.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

/// A member as the refs name it: the first [`ID`] characters of its fingerprint.
pub(crate) type Id = String;
const ID: usize = 16;

/// The short name of a member. The order of the short names is that of the long ones.
pub(crate) fn short(member: &str) -> &str {
    member.get(..ID).unwrap_or(member)
}

/// How long the rule waits before somebody takes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Waits {
    /// A branch that nobody has begun yet.
    pub soon: Duration,
    /// A keeper that is not there any more. Also: before a copy that could not be moved is
    /// tried again, and the longest time between two tries to fetch a commit.
    pub long: Duration,
}

impl Default for Waits {
    fn default() -> Waits {
        Waits {
            soon: Duration::from_secs(5),
            long: Duration::from_secs(60),
        }
    }
}

/// Who puts a branch together in one repository, and the commit it began at. Every computer
/// holds one, and the newest wins: the higher `ver`, and of two equal ones the higher `by`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keeper {
    pub ver: u64,
    /// Who wrote it: a whole fingerprint, as `keeper`.
    pub by: String,
    /// `None`: whoever made the branch does not have the repository. Somebody else begins it.
    pub keeper: Option<String>,
    pub start: Option<String>,
}

/// A commit the keeper could not take in, and the one member that has to do something.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stuck {
    pub member: String,
    pub commit: String,
    /// The files both sides changed in the same lines. Empty when `why` says it.
    pub files: Vec<String>,
    /// Why the commit cannot be taken at all, such as two names that are one on a Mac.
    pub why: Option<String>,
}

/// What a computer tells of a branch in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Row {
    /// It takes part and its git merges without a folder.
    pub can: bool,
    pub line: Option<String>,
    pub open: Vec<(Id, String)>,
    /// The keeper's word alone counts.
    pub stuck: Vec<Stuck>,
}

/// What this computer knows of another member at this moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Other {
    /// A participant or the admin.
    pub takes: bool,
    pub connected: bool,
    /// What it told on this connection. `None`: nothing. It does not have the repository
    /// connected, or its program does not know branches.
    pub row: Option<Row>,
    /// Connected, and it is certain that no row will come: nothing waits for it.
    pub never: bool,
}

/// Everything the rule is told about one branch in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct View {
    /// This computer's member, the whole fingerprint.
    pub me: String,
    /// This computer takes part.
    pub takes: bool,
    /// Its git merges without a folder.
    pub merges: bool,
    pub others: BTreeMap<Id, Other>,
    pub keeper: Keeper,
}

/// The refs of the branch, as they are in git.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Refs {
    pub line: Option<String>,
    pub open: BTreeSet<(Id, String)>,
}

/// One change of a ref. `None`: it is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Line { from: Option<String>, to: String },
    Open { member: Id, commit: String },
    Close { member: Id, commit: String },
}

/// What came of putting an offered commit into the line. No ref has moved yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Joined {
    Commit(String),
    Conflict { files: Vec<String> },
    Refused { why: String },
}

/// The copies a member can have of a branch: its own, the one of its agent, and one for each
/// other member whose agent works here, as its own computer does not have the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Whose {
    Own,
    Agent,
    Guest(Guest),
}

impl Whose {
    /// An agent works in it and no person.
    pub(crate) fn is_agents(self) -> bool {
        self != Whose::Own
    }

    pub(crate) fn guest(self) -> Option<Guest> {
        match self {
            Whose::Guest(guest) => Some(guest),
            Whose::Own | Whose::Agent => None,
        }
    }
}

/// The member whose agent is a guest here, by its [`short`] name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Guest([u8; ID]);

impl Guest {
    /// `None` when `member` does not begin with the id of one.
    pub(crate) fn of(member: &str) -> Option<Guest> {
        let id: [u8; ID] = member.as_bytes().get(..ID)?.try_into().ok()?;
        let hex = id.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        hex.then_some(Guest(id))
    }

    pub(crate) fn id(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl std::fmt::Debug for Guest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// A copy as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyNow {
    pub whose: Whose,
    /// The commit of the copy's own branch, whatever is checked out in the folder.
    pub head: String,
    /// The commit with the marks of a conflict that this copy stands on while it is settled.
    pub settle: Option<String>,
    /// Nobody works in it, and its own branch is checked out: it may move.
    pub free: bool,
    /// What its branch has may be offered: it is not half of a step, nor of a turn that did
    /// not end well.
    pub sends: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Forward {
    Moved,
    /// Git or a look before it said no: something in the folder would be lost.
    Stays {
        why: String,
    },
    /// Somebody began to work there in the meantime. It is no refusal.
    InUse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fetched {
    /// The commit that is here now, on a ref of `open`: the one asked for, or the other
    /// computer's line, which has it by now.
    Got(String),
    /// It is on its way, and the next pass comes when it is here.
    Coming,
    /// Not this time: the connection, or no free place. It is asked again.
    No,
    /// It came, and it may not be used here.
    Refused(String),
}

/// What the rule needs done. Every call can fail or be cut short, and the next pass goes on
/// from what git and the record say then.
pub(crate) trait World {
    /// A clock that only goes forward.
    fn now(&self) -> Duration;

    /// Whether `commit` is in this repository AND belongs to the workspace or to everybody. A
    /// commit that is only on this person's own branches is not: another computer that names
    /// it must not get it into the branch, and from there to itself.
    fn has(&mut self, commit: &str) -> bool;
    /// Whether `older` is `newer` or in its history. Both are here.
    fn contains(&mut self, newer: &str, older: &str) -> Result<bool>;
    /// All of `changes` or none. `false`: a ref had another value than the change names.
    fn change(&mut self, changes: &[Change]) -> Result<bool>;
    fn join(&mut self, line: &str, offered: &str) -> Result<Joined>;
    /// When `commit` was made, in Unix seconds.
    fn date(&mut self, commit: &str) -> i64;
    /// Where a branch begins that nobody has begun: this repository's default branch.
    fn base(&mut self) -> Result<String>;

    fn copies(&mut self) -> Vec<CopyNow>;
    /// The copy no longer stands on the commit with the marks: forget that it settles.
    fn settle_over(&mut self, whose: Whose) -> Result<()>;
    fn forward(&mut self, whose: Whose, to: &str) -> Result<Forward>;

    /// Ask the computer of `from` for `commit` and hang it on `open/<member>/…`.
    fn fetch(&mut self, from: &str, commit: &str, member: &str) -> Fetched;
    /// Store the register, then tell it. An error: it is not stored, and nothing was told.
    fn take_over(&mut self, keeper: &Keeper) -> Result<()>;
}

/// What the rule remembers from pass to pass. A restart loses it, and nothing is lost by that.
#[derive(Debug, Clone, Default)]
pub(crate) struct Memory {
    /// When the last pass began.
    looked: Duration,
    /// Since when there is no keeper that is able.
    since: Option<Duration>,
    /// What this computer named when it was the keeper.
    stuck: Vec<Stuck>,
    /// The last move of a copy that was refused: from where, to where, when, and why.
    refused: HashMap<Whose, (String, String, Duration, String)>,
    /// Offers that did not go into a line: they are not merged again for the same line.
    joined: HashMap<(String, String), Joined>,
    /// Fetches that brought nothing: how often in a row, and when to ask again.
    asked: HashMap<(Id, String), (u32, Duration)>,
    /// The last pass asked for a commit that was still on its way.
    coming: bool,
    /// Commits that may not be used here, with the reason and since when.
    unfit: HashMap<String, (String, Duration)>,
    /// Why the line of another computer was not taken, until one that is told is here.
    not_taken: Option<String>,
}

impl Memory {
    /// Why the copy could not go on to the line, as far as that is still so.
    pub(crate) fn stays(&self, whose: Whose, head: &str, line: &str) -> Option<&str> {
        let (from, to, _, why) = self.refused.get(&whose)?;
        (from == head && to == line).then_some(why.as_str())
    }

    /// Whether a pass has something to do although nothing changed: a wait ended since the last
    /// one, or a commit was on its way then and can be here now.
    pub(crate) fn due(&self, now: Duration, waits: Waits) -> bool {
        let ended = |at: Duration| self.looked < at && at <= now;
        self.coming
            || self
                .since
                .is_some_and(|since| ended(since + waits.soon) || ended(since + waits.long))
            || self.asked.values().any(|(_, at)| ended(*at))
            || self.unfit.values().any(|(_, at)| ended(*at + waits.long))
            || self.refused.values().any(|(_, _, at, _)| ended(*at + waits.long))
    }

    /// Nothing here may grow without an end.
    fn trim(&mut self) {
        if self.joined.len() > 500 {
            self.joined.clear();
        }
        if self.asked.len() > 500 {
            self.asked.clear();
        }
        if self.unfit.len() > 500 {
            self.unfit.clear();
        }
    }
}

/// What a pass leaves behind.
#[derive(Debug, Default)]
pub(crate) struct Passed {
    pub refs: Refs,
    pub keeper: Keeper,
    /// What this computer tells of the branch now.
    pub row: Row,
    /// The step that failed, for the log: a fixed word and what git said.
    pub trouble: Option<(&'static str, String)>,
    /// Why this computer does not take the line that another one has, as the end of a sentence.
    pub refused: Option<String>,
}

/// One pass of the rule. It is safe to run it again at any time, and to end it anywhere.
pub(crate) fn pass(view: &View, refs: Refs, memory: &mut Memory, world: &mut dyn World, waits: Waits) -> Passed {
    memory.trim();
    memory.looked = world.now();
    let on_its_way = std::mem::take(&mut memory.coming);
    let mut run = Run {
        view,
        refs,
        memory,
        world,
        waits,
        on_its_way,
        keeper: view.keeper.clone(),
        trouble: None,
    };
    if view.takes {
        run.all();
    }
    let keeps = run.keeps();
    let row = Row {
        can: view.takes && view.merges,
        line: run.refs.line.clone(),
        open: run.refs.open.iter().cloned().collect(),
        stuck: match keeps {
            true => run.memory.stuck.clone(),
            false => Vec::new(),
        },
    };
    Passed {
        refs: run.refs,
        keeper: run.keeper,
        row,
        trouble: run.trouble,
        refused: run.memory.not_taken.clone(),
    }
}

struct Run<'a> {
    view: &'a View,
    refs: Refs,
    memory: &'a mut Memory,
    world: &'a mut dyn World,
    waits: Waits,
    /// The pass before this one asked for a commit that had not arrived yet.
    on_its_way: bool,
    keeper: Keeper,
    trouble: Option<(&'static str, String)>,
}

impl Run<'_> {
    fn all(&mut self) {
        // A step that fails does not keep the ones behind it from their work, but for the
        // first two: what a copy has must hang on a ref before anything else moves.
        for (name, step) in [
            ("begin", Run::begin as fn(&mut Self) -> Result<()>),
            ("notice", Run::notice),
        ] {
            if let Err(error) = step(self) {
                self.note(name, &error);
                return;
            }
        }
        if let Err(error) = self.choose() {
            self.note("choose", &error);
        }
        let step = match self.keeps() {
            true => {
                self.memory.not_taken = None;
                ("keep", self.keep())
            }
            false => ("follow", self.follow()),
        };
        if let (name, Err(error)) = step {
            self.note(name, &error);
        }
        for (name, step) in [
            ("copies", Run::copies as fn(&mut Self) -> Result<()>),
            ("clean", Run::clean),
        ] {
            if let Err(error) = step(self) {
                self.note(name, &error);
            }
        }
    }

    fn note(&mut self, step: &'static str, error: &anyhow::Error) {
        self.trouble.get_or_insert((step, format!("{error:#}")));
    }

    // ------------------------------------------------------------------------- who is there

    fn me(&self) -> &str {
        short(&self.view.me)
    }

    fn takes(&self, member: &str) -> bool {
        match member == self.me() {
            true => self.view.takes,
            false => self.view.others.get(member).is_some_and(|other| other.takes),
        }
    }

    /// The members that are connected, take part and told a row.
    fn there(&self) -> impl Iterator<Item = (&Id, &Row)> {
        let there = self.view.others.iter();
        let there = there.filter(|(_, other)| other.takes && other.connected);
        there.filter_map(|(id, other)| Some((id, other.row.as_ref()?)))
    }

    /// Could begin the branch: it has the repository and merges without a folder.
    fn can(&self, member: &str) -> bool {
        match member == self.me() {
            true => self.view.takes && self.view.merges,
            false => self.there().any(|(id, row)| id == member && row.can),
        }
    }

    /// Can put the branch together now.
    fn able(&self, member: &str) -> bool {
        match member == self.me() {
            true => self.can(member) && self.refs.line.is_some(),
            false => self
                .there()
                .any(|(id, row)| id == member && row.can && row.line.is_some()),
        }
    }

    fn keeps(&self) -> bool {
        let me = self.me();
        self.keeper.keeper.as_deref().map(short) == Some(me) && self.able(me)
    }

    /// The smallest member for which `is` holds, this computer's among them.
    fn smallest(&self, is: impl Fn(&str) -> bool) -> Option<&str> {
        let everybody = self.view.others.keys().map(String::as_str).chain([self.me()]);
        everybody.filter(|id| is(id)).min()
    }

    // ------------------------------------------------------------------------- commits, refs

    /// `older` is in the history of `newer`, which is here. A commit that is not here is in
    /// nothing that is.
    fn inside(&mut self, older: &str, newer: &str) -> Result<bool> {
        Ok(older == newer || (self.world.has(older) && self.world.contains(newer, older)?))
    }

    fn in_line(&mut self, commit: &str) -> Result<bool> {
        match self.refs.line.clone() {
            Some(line) => self.inside(commit, &line),
            None => Ok(false),
        }
    }

    fn change(&mut self, changes: Vec<Change>) -> Result<()> {
        if !self.world.change(&changes)? {
            // Somebody else changed the refs. The next pass reads them again.
            bail!("the refs of the branch are not what was read a moment ago");
        }
        for change in changes {
            match change {
                Change::Line { to, .. } => self.refs.line = Some(to),
                Change::Open { member, commit } => drop(self.refs.open.insert((member, commit))),
                Change::Close { member, commit } => drop(self.refs.open.remove(&(member, commit))),
            }
        }
        Ok(())
    }

    fn line_to(&mut self, to: &str) -> Result<()> {
        let from = self.refs.line.clone();
        self.change(vec![Change::Line {
            from,
            to: to.to_string(),
        }])
    }

    /// Get `commit` from `from`. What came back empty is not asked for again at once.
    fn fetch(&mut self, from: &str, commit: &str, member: &str) -> Fetched {
        let now = self.world.now();
        if let Some((why, since)) = self.memory.unfit.get(commit).cloned() {
            // Too large or too slow to check can be over some time later.
            if now < since + self.waits.long * 10 {
                return Fetched::Refused(why);
            }
            self.memory.unfit.remove(commit);
        }
        let key = (from.to_string(), commit.to_string());
        let times = match self.memory.asked.get(&key) {
            Some((_, at)) if now < *at => return Fetched::No,
            Some((times, _)) => *times,
            None => 0,
        };
        let came = self.world.fetch(from, commit, member);
        match &came {
            Fetched::Got(head) => {
                self.memory.asked.remove(&key);
                self.refs.open.insert((member.to_string(), head.clone()));
            }
            Fetched::Refused(why) => {
                self.memory.asked.remove(&key);
                self.memory.unfit.insert(commit.to_string(), (why.clone(), now));
            }
            Fetched::Coming => self.memory.coming = true,
            Fetched::No => {
                let wait = self.waits.soon * 2u32.saturating_pow(times.min(6));
                let at = now + wait.min(self.waits.long);
                self.memory.asked.insert(key, (times.saturating_add(1), at));
            }
        }
        came
    }

    // ------------------------------------------------------------------------- the steps

    /// 0. A branch begins at `start` on every computer that has that commit.
    fn begin(&mut self) -> Result<()> {
        let start = self.keeper.start.clone().filter(|_| self.refs.line.is_none());
        match start {
            Some(start) if self.world.has(&start) => self.line_to(&start),
            _ => Ok(()),
        }
    }

    /// 1. What a copy has and the line does not have is offered.
    fn notice(&mut self) -> Result<()> {
        for copy in self.world.copies().into_iter().filter(|copy| copy.sends) {
            if let Some(marked) = &copy.settle {
                // The folder never moved to that commit, or the branch went on from it by the
                // step that ends the settling: the program was ended in between.
                if self.world.contains(&copy.head, marked)? {
                    continue;
                }
                self.world.settle_over(copy.whose)?;
            }
            if self.refs.line.is_some() && !self.own_held(&copy.head)? {
                let (member, commit) = (self.me().to_string(), copy.head.clone());
                self.change(vec![Change::Open { member, commit }])?;
            }
        }
        Ok(())
    }

    /// A commit of an own copy hangs on a ref of the branch already. It is here, whatever it
    /// belongs to.
    fn own_held(&mut self, commit: &str) -> Result<bool> {
        let tips = self.refs.line.iter().chain(self.refs.open.iter().map(|(_, open)| open));
        for tip in tips.cloned().collect::<Vec<_>>() {
            if tip == commit || self.world.contains(&tip, commit)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 2. Who puts the branch together.
    fn choose(&mut self) -> Result<()> {
        let now = self.world.now();
        let keeper = self.keeper.keeper.as_deref().map(|id| short(id).to_string());
        if keeper.as_deref().is_some_and(|id| self.able(id)) {
            self.memory.since = None;
            return Ok(());
        }
        // It takes no part any more. Or it is there and puts nothing together: its user went
        // back to an earlier Argus, or the repository is not connected there any more.
        let never = |id: &str| {
            self.view
                .others
                .get(id)
                .is_some_and(|other| other.connected && other.never)
        };
        let gone = keeper.as_deref().is_some_and(|id| !self.takes(id) || never(id));
        if keeper.is_some() && !gone && self.there().next().is_none() {
            // Nobody takes over alone: a laptop in a train must not take the branch away from
            // everybody who goes on without it. The time does not run either. Whoever comes
            // back meets the others one after the other, and the keeper can be the last one.
            self.memory.since = None;
            return Ok(());
        }
        let waited = now.saturating_sub(*self.memory.since.get_or_insert(now));
        let me = self.me().to_string();
        let first_able = self.smallest(|id| self.able(id)).map(str::to_string);
        let start = if keeper.is_none() || (gone && first_able.is_none()) {
            // Nobody has begun it, or whoever did is gone and nobody has a line.
            let wait = match keeper.is_none() {
                true => self.waits.soon,
                false => self.waits.long,
            };
            if waited < wait || self.smallest(|id| self.can(id)) != Some(&me) {
                return Ok(());
            }
            match self.keeper.start.clone() {
                Some(start) if self.world.has(&start) => start,
                _ => self.world.base()?,
            }
        } else {
            if waited < self.waits.long || first_able.as_deref() != Some(&me) {
                return Ok(());
            }
            // Nor with a line that may be the older one: the newer one is on its way. Nor while
            // nothing waits.
            if self.on_its_way || !self.waits_here()? {
                return Ok(());
            }
            match self.keeper.start.clone() {
                Some(start) => start,
                None => self.world.base()?,
            }
        };
        let next = Keeper {
            ver: self.keeper.ver.saturating_add(1),
            by: self.view.me.clone(),
            keeper: Some(self.view.me.clone()),
            start: Some(start),
        };
        self.world.take_over(&next)?;
        self.keeper = next;
        self.memory.since = None;
        self.begin()
    }

    /// Something waits to be put together: an offer here or told, or a line of another
    /// member that went apart from the one here.
    fn waits_here(&mut self) -> Result<bool> {
        let mut all: BTreeSet<String> = self.refs.open.iter().map(|(_, commit)| commit.clone()).collect();
        for (_, row) in self.there() {
            all.extend(row.open.iter().map(|(_, commit)| commit.clone()));
            all.extend(row.line.clone());
        }
        for commit in all {
            if !self.in_line(&commit)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 3. The keeper takes in what is offered and the line does not have.
    fn keep(&mut self) -> Result<()> {
        // Who offers which commit, and which computer has it.
        let mut who: BTreeMap<String, BTreeSet<Id>> = BTreeMap::new();
        let mut at: BTreeMap<String, Vec<Id>> = BTreeMap::new();
        for (id, row) in self.there() {
            for (member, commit) in &row.open {
                who.entry(commit.clone()).or_default().insert(member.clone());
                at.entry(commit.clone()).or_default().push(id.clone());
            }
        }
        let mut unfit: Vec<(String, String)> = Vec::new();
        for (commit, computers) in &at {
            if self.world.has(commit) {
                continue;
            }
            let member = who[commit].first().cloned().unwrap_or_default();
            for from in computers {
                match self.fetch(from, commit, &member) {
                    Fetched::Got(_) | Fetched::Coming => break,
                    Fetched::No => {}
                    Fetched::Refused(why) => {
                        unfit.push((commit.clone(), why));
                        break;
                    }
                }
            }
        }
        for (member, commit) in &self.refs.open {
            who.entry(commit.clone()).or_default().insert(member.clone());
        }
        let mut offers: Vec<String> = Vec::new();
        for commit in who.keys() {
            if self.world.has(commit) && !self.in_line(commit)? {
                offers.push(commit.clone());
            }
        }
        // What is in another offer comes with it.
        let mut tips: Vec<(bool, i64, String)> = Vec::new();
        for commit in &offers {
            let mut covered = false;
            for other in offers.iter().filter(|other| *other != commit) {
                covered = covered || self.world.contains(other, commit)?;
            }
            if !covered {
                let line = self.refs.line.clone().unwrap_or_default();
                let on_top = self.world.contains(commit, &line)?;
                tips.push((!on_top, self.world.date(commit), commit.clone()));
            }
        }
        tips.sort();
        let mut stuck: Vec<Stuck> = Vec::new();
        for (_, _, commit) in tips {
            if self.in_line(&commit)? {
                continue;
            }
            let line = self.refs.line.clone().unwrap_or_default();
            let key = (line.clone(), commit.clone());
            let joined = match self.memory.joined.get(&key) {
                Some(known) => known.clone(),
                None => match self.world.join(&line, &commit) {
                    Ok(joined) => {
                        if !matches!(joined, Joined::Commit(_)) {
                            self.memory.joined.insert(key, joined.clone());
                        }
                        joined
                    }
                    // One commit that git cannot look at does not stop the others. It is
                    // named, and tried again in the next pass.
                    Err(error) => {
                        self.note("join", &error);
                        let why = "git could not put it together with the branch here".to_string();
                        Joined::Refused { why }
                    }
                },
            };
            let (files, why) = match joined {
                Joined::Commit(next) => {
                    self.line_to(&next)?;
                    continue;
                }
                Joined::Conflict { files } => (files, None),
                Joined::Refused { why } => (Vec::new(), Some(why)),
            };
            let member = self.named(&commit, &who[&commit]);
            stuck.push(Stuck {
                member,
                commit,
                files,
                why,
            });
        }
        for (commit, why) in unfit {
            stuck.push(Stuck {
                member: self.named(&commit, &who[&commit]),
                files: Vec::new(),
                why: Some(why),
                commit,
            });
        }
        self.memory.stuck = stuck;
        Ok(())
    }

    /// The one member that has to do something about `commit`: the one that was named before,
    /// else the smallest of those who offer it and can, or are away and may come back. Else
    /// this computer's.
    fn named(&self, commit: &str, offered_by: &BTreeSet<Id>) -> Id {
        let may = |id: &Id| match id == self.me() {
            true => self.can(id),
            false => self.view.others.get(id).is_some_and(|other| {
                other.takes && !(other.connected && (other.never || other.row.as_ref().is_some_and(|row| !row.can)))
            }),
        };
        let before = self.memory.stuck.iter().find(|stuck| stuck.commit == commit);
        let before = before.map(|stuck| &stuck.member).filter(|id| offered_by.contains(*id));
        let first = || offered_by.iter().find(|id| may(id));
        let named = before.filter(|id| may(id)).or_else(first);
        named.cloned().unwrap_or_else(|| self.me().to_string())
    }

    /// 4. Everybody else has the line the keeper tells.
    fn follow(&mut self) -> Result<()> {
        let keeper = self.keeper.keeper.as_deref().map(|id| short(id).to_string());
        let told: Vec<(Id, String)> = self
            .there()
            .filter_map(|(id, row)| Some((id.clone(), row.line.clone()?)))
            .collect();
        let by_keeper = told.iter().find(|(id, _)| Some(id) == keeper.as_ref());
        let lines = match by_keeper {
            Some((from, line)) => {
                self.take_line(from, line, false)?;
                vec![line]
            }
            None => {
                // Without the keeper: a newer line of anybody, but never back.
                for (from, line) in &told {
                    if !self.in_line(line)? {
                        self.take_line(from, line, true)?;
                    }
                }
                told.iter().map(|(_, line)| line).collect()
            }
        };
        // A newer one that is on its way can build on the same commit: the reason holds until then.
        let refused = self.memory.not_taken.is_some() && !lines.is_empty();
        if refused && lines.into_iter().all(|line| self.world.has(line)) {
            self.memory.not_taken = None;
        }
        Ok(())
    }

    fn take_line(&mut self, from: &str, told: &str, only_forward: bool) -> Result<()> {
        if self.refs.line.as_deref() == Some(told) {
            return Ok(());
        }
        let next = match self.world.has(told) {
            true => told.to_string(),
            false => match self.fetch(from, told, from) {
                Fetched::Got(line) => line,
                Fetched::Coming | Fetched::No => return Ok(()),
                Fetched::Refused(why) => {
                    self.memory.not_taken = Some(why);
                    return Ok(());
                }
            },
        };
        let Some(line) = self.refs.line.clone() else {
            return self.line_to(&next);
        };
        if self.world.contains(&next, &line)? {
            return self.line_to(&next);
        }
        if only_forward {
            return Ok(());
        }
        // The keeper's line lacks something of the one here. It is offered in the same step in
        // which the line goes back, so there is no moment without a ref on it.
        let mut changes = vec![Change::Line {
            from: Some(line.clone()),
            to: next,
        }];
        let mut covered = false;
        for open in self.refs.open.iter().map(|(_, open)| open.clone()).collect::<Vec<_>>() {
            covered = covered || open == line || self.world.contains(&open, &line)?;
        }
        if !covered {
            changes.push(Change::Open {
                member: self.me().to_string(),
                commit: line,
            });
        }
        self.change(changes)
    }

    /// 5. A copy goes on to the line when git says that nothing in the folder is lost.
    fn copies(&mut self) -> Result<()> {
        let Some(line) = self.refs.line.clone() else {
            return Ok(());
        };
        let now = self.world.now();
        for copy in self.world.copies() {
            let (whose, head) = (copy.whose, copy.head);
            if !copy.free || copy.settle.is_some() || head == line || !self.world.contains(&line, &head)? {
                continue;
            }
            let refused = self.memory.refused.get(&whose);
            if refused.is_some_and(|(from, to, at, _)| *from == head && *to == line && now < *at + self.waits.long) {
                continue;
            }
            match self.world.forward(whose, &line)? {
                Forward::Moved => drop(self.memory.refused.remove(&whose)),
                Forward::InUse => {}
                Forward::Stays { why } => {
                    self.memory.refused.insert(whose, (head, line.clone(), now, why));
                }
            }
        }
        Ok(())
    }

    /// 6. A ref of `open` goes when the line or another open commit here has its commit.
    ///
    /// Nothing else ever takes a ref away.
    fn clean(&mut self) -> Result<()> {
        let mut left: Vec<(Id, String)> = self.refs.open.iter().cloned().collect();
        let mut gone: Vec<Change> = Vec::new();
        for (member, commit) in self.refs.open.clone() {
            let mut covered = match self.refs.line.clone() {
                Some(line) => self.world.contains(&line, &commit)?,
                None => false,
            };
            for (_, other) in left.clone() {
                covered = covered || (other != commit && self.world.contains(&other, &commit)?);
            }
            if covered {
                left.retain(|(id, open)| (id, open) != (&member, &commit));
                gone.push(Change::Close { member, commit });
            }
        }
        match gone.is_empty() {
            true => Ok(()),
            false => self.change(gone),
        }
    }
}

/// The copy in which a conflict is settled, and the commit that is put together with the line
/// there. `None`: no copy is free for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// This copy, and the commit: the one that waits, or a newer one of the same copy.
    Copy(Whose, String),
    /// A copy that has to be made first.
    New(Whose),
}

/// Where the commit `stuck` is settled: in a copy whose branch has it, else in one that
/// nothing is lost in, else in a new one. `wanted` are the copies to look at, the best first.
pub(crate) fn place(
    copies: &[CopyNow],
    wanted: &[Whose],
    stuck: &str,
    line: &str,
    contains: &mut dyn FnMut(&str, &str) -> Result<bool>,
) -> Result<Option<Place>> {
    let of = |whose: &Whose| copies.iter().find(|copy| copy.whose == *whose);
    let free = |copy: &&CopyNow| copy.free && copy.settle.is_none();
    for copy in wanted.iter().filter_map(of).filter(free) {
        if copy.head == stuck || contains(&copy.head, stuck)? {
            return Ok(Some(Place::Copy(copy.whose, copy.head.clone())));
        }
    }
    for whose in wanted {
        match of(whose) {
            None => return Ok(Some(Place::New(*whose))),
            Some(copy) if free(&copy) && (contains(line, &copy.head)? || contains(stuck, &copy.head)?) => {
                return Ok(Some(Place::Copy(copy.whose, stuck.to_string())));
            }
            Some(_) => {}
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "rule/tests.rs"]
mod tests;
