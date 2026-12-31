//! The rule with real git repositories, and a network, a clock and people that are made up.
//!
//! Each case is one number: from it come the computers, what people and agents do, which links
//! break, which messages are lost and where a program is killed. It runs the same
//! [`rule::pass`] and the same git code as the program. At the end everybody comes back, and
//! then nothing may be lost, everybody has the same line, and each conflict is somebody's.
//!
//! A case is some hundred calls of git, so a normal run of the tests plays a few.
//! `ARGUS_LANE_CASES=100 cargo test … workspaces_lose_nothing` plays more of them: do that after
//! each change of the rule. `ARGUS_LANE_CASE=17` tells the story of one.

mod people;

use crate::lanes::world::{refs_of, Brought, Cache, Folder, GitWorld, Outside};
use crate::rule::{
    self, short, Change, CopyNow, Fetched, Forward, Guest, Joined, Keeper, Memory, Other, Place, Refs, Row, View,
    Waits, Whose, World,
};
use anyhow::Result;
use argus_projects::bundle::lane_bundle;
use argus_projects::commit::{commit_all, Author};
use argus_projects::lane::{self, Copy, Lane, Settling};
use argus_projects::ProjectInfo;
use std::any::Any;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

pub(super) const WORKSPACE: &str = "w_0a1b2c3d4e5f6071";
const TICK: u64 = 5;
/// Cases of a normal run.
const FEW: u64 = 10;
const WAITS: Waits = Waits {
    soon: Duration::from_secs(5),
    long: Duration::from_secs(60),
};

/// Numbers that are the same every time for one beginning.
pub(super) struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, of: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= of && of > 0.0
    }
    fn pick<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())].clone()
    }
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, out) = try_git(dir, args);
    assert!(ok, "git {args:?} in {}: {out}", dir.display());
    out
}

pub(super) fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    for (name, value) in [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "Bat"),
        ("GIT_AUTHOR_EMAIL", "bat@example.com"),
        ("GIT_COMMITTER_NAME", "Bat"),
        ("GIT_COMMITTER_EMAIL", "bat@example.com"),
        ("GIT_AUTHOR_DATE", "1700000000 +0000"),
        ("GIT_COMMITTER_DATE", "1700000000 +0000"),
    ] {
        command.env(name, value);
    }
    let out = command.output().expect("git runs");
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
    (
        out.status.success(),
        if out.status.success() {
            text
        } else {
            format!("{text} {said}")
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Participant,
    Viewer,
    Left,
}

#[derive(Debug, Clone, PartialEq)]
enum Message {
    /// Its program, and whether the repository is connected there.
    Hello {
        v: u32,
        here: bool,
    },
    Registers(Keeper, (u64, String, bool)),
    Row(Row),
}

#[derive(Debug, Clone)]
enum Event {
    Tick(usize),
    /// The computer `at` notices that the link to `of` came or went.
    Notice {
        at: usize,
        of: usize,
        up: bool,
        boot: u32,
    },
    Arrive {
        from: usize,
        to: usize,
        boot: u32,
        message: Message,
    },
    Start(usize),
    Connected(usize),
    Healed(Vec<(usize, usize)>),
    TurnEnds {
        at: usize,
        whose: Whose,
        boot: u32,
    },
    Again(usize),
    Poke(usize),
}

#[derive(Debug, Clone, Default)]
pub(super) struct CopyRec {
    pub copy: Option<Copy>,
    pub settle: Option<Settling>,
}

/// What a computer has written down.
#[derive(Debug, Clone, Default)]
pub(super) struct Record {
    pub keeper: Keeper,
    pub name: (u64, String, bool),
    pub copies: BTreeMap<Whose, CopyRec>,
}

#[derive(Default)]
struct Told {
    v: u32,
    here: bool,
    row: Option<Row>,
}

pub(super) struct Machine {
    pub me: String,
    pub project: ProjectInfo,
    data: PathBuf,
    pub online: bool,
    boot: u32,
    pub role: Role,
    here: bool,
    merges: bool,
    /// An Argus that knows no branches.
    pub old: bool,
    pub record: Record,
    // From here on: gone with the program.
    sees: BTreeSet<usize>,
    told: BTreeMap<usize, Told>,
    memory: Memory,
    cache: Cache,
    pub row: Option<Row>,
    said: u64,
    busy: BTreeSet<Whose>,
    news: bool,
    /// The refs as the last pass left them, when nobody touched them since.
    after: Option<(Refs, BTreeMap<String, String>)>,
    coming: BTreeSet<String>,
    /// Files somebody changed and nobody sent: what stands in them, `None` for a deleted one.
    loose: BTreeMap<Whose, BTreeMap<String, Option<String>>>,
}

impl Machine {
    pub(super) fn id(&self) -> &str {
        short(&self.me)
    }
    fn root(&self) -> &Path {
        &self.project.root
    }
    fn takes_part(&self) -> bool {
        self.role == Role::Participant && !self.old
    }
}

/// Another computer, as far as a fetch needs it.
struct Peer {
    id: String,
    root: PathBuf,
    there: bool,
}

struct Killed;

/// Kills the program after so many steps: 0 never. The second one: whether it did anything yet.
struct Fuse(Cell<u32>, Cell<bool>);

impl Fuse {
    fn burn(&self) {
        self.1.set(true);
        match self.0.get() {
            0 => {}
            1 => {
                self.0.set(0);
                // Without the hook: a kill says nothing.
                resume_unwind(Box::new(Killed));
            }
            n => self.0.set(n - 1),
        }
    }
}

/// What the rule needs beside git, made up.
struct Near<'a> {
    now: u64,
    peers: Vec<Peer>,
    lane: &'a Lane,
    have: Vec<String>,
    record: &'a mut Record,
    busy: &'a BTreeSet<Whose>,
    tell: &'a Cell<bool>,
    fuse: &'a Fuse,
    dice: &'a mut Dice,
    loss: f64,
    coming: &'a mut BTreeSet<String>,
    dir: &'a Path,
    files: &'a mut u32,
}

impl Outside for Near<'_> {
    fn now(&self) -> Duration {
        Duration::from_secs(self.now)
    }
    fn bring(&mut self, from: &str, commit: &str) -> Brought {
        let peer = self.peers.iter().find(|peer| peer.id == from && peer.there);
        let Some(peer) = peer.filter(|_| !self.dice.chance(self.loss)) else {
            return Brought::No;
        };
        if !self.coming.remove(commit) && self.dice.chance(0.5) {
            self.coming.insert(commit.to_string());
            return Brought::Coming;
        }
        *self.files += 1;
        let file = self.dir.join(format!("{}.bundle", self.files));
        match lane_bundle(&peer.root, self.lane, commit, &self.have, &file, 50_000_000) {
            Ok(bundled) => Brought::Bundle {
                file,
                head: bundled.head,
            },
            Err(error) => {
                eprintln!("no bundle of {commit} from {from}: {error:#}");
                Brought::No
            }
        }
    }
    fn free(&mut self, whose: Whose) -> bool {
        !self.busy.contains(&whose)
    }
    fn quiet(&mut self, whose: Whose) -> bool {
        !self.busy.contains(&whose)
    }
    fn claim(&mut self, whose: Whose) -> Option<Box<dyn Any>> {
        self.free(whose).then(|| Box::new(()) as Box<dyn Any>)
    }
    fn settle_over(&mut self, whose: Whose) -> Result<()> {
        self.fuse.burn();
        self.record.copies.entry(whose).or_default().settle = None;
        self.fuse.burn();
        Ok(())
    }
    fn take_over(&mut self, keeper: &Keeper) -> Result<()> {
        self.fuse.burn();
        self.record.keeper = keeper.clone();
        // Stored, and nobody was told yet.
        self.fuse.burn();
        self.tell.set(true);
        Ok(())
    }
}

/// The world with a program that can end between any two steps.
struct Dying<'a, W>(&'a mut W, &'a Fuse);

impl<W: World> World for Dying<'_, W> {
    fn now(&self) -> Duration {
        self.0.now()
    }
    fn has(&mut self, commit: &str) -> bool {
        self.0.has(commit)
    }
    fn contains(&mut self, newer: &str, older: &str) -> Result<bool> {
        self.0.contains(newer, older)
    }
    fn change(&mut self, changes: &[Change]) -> Result<bool> {
        self.1.burn();
        let changed = self.0.change(changes);
        self.1.burn();
        changed
    }
    fn join(&mut self, line: &str, offered: &str) -> Result<Joined> {
        self.0.join(line, offered)
    }
    fn date(&mut self, commit: &str) -> i64 {
        self.0.date(commit)
    }
    fn base(&mut self) -> Result<String> {
        self.0.base()
    }
    fn copies(&mut self) -> Vec<CopyNow> {
        self.0.copies()
    }
    fn settle_over(&mut self, whose: Whose) -> Result<()> {
        self.0.settle_over(whose)
    }
    fn forward(&mut self, whose: Whose, to: &str) -> Result<Forward> {
        self.1.burn();
        let went = self.0.forward(whose, to);
        self.1.burn();
        went
    }
    fn fetch(&mut self, from: &str, commit: &str, member: &str) -> Fetched {
        self.1.burn();
        let got = self.0.fetch(from, commit, member);
        self.1.burn();
        got
    }
    fn take_over(&mut self, keeper: &Keeper) -> Result<()> {
        self.0.take_over(keeper)
    }
}

/// How a commit came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Work,
    Settle,
    Private,
}

/// What is true of all commits of a case, whoever knows it.
#[derive(Default)]
struct Truth {
    history: HashMap<String, Rc<HashSet<String>>>,
    made: Vec<(String, usize, Kind)>,
    /// Commits with the marks of a conflict in their files.
    marked: HashSet<String>,
}

impl Truth {
    fn of(&mut self, root: &Path, commit: &str) -> Rc<HashSet<String>> {
        if let Some(known) = self.history.get(commit) {
            return known.clone();
        }
        let all = git(root, &["rev-list", commit]);
        let all: Rc<HashSet<String>> = Rc::new(all.lines().map(str::to_string).collect());
        self.history.insert(commit.to_string(), all.clone());
        all
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Counts {
    pub passes: u32,
    pub merges: u32,
    pub taken_over: u32,
    pub conflicts: u32,
    pub settled: u32,
    pub kills: u32,
    pub commits: u32,
}

pub(super) struct Play {
    pub now: u64,
    dice: Dice,
    events: BTreeMap<(u64, u64), Event>,
    n: u64,
    pub machines: Vec<Machine>,
    cut: BTreeSet<(usize, usize)>,
    pipe: BTreeMap<(usize, usize), u64>,
    pub loss: f64,
    pub crashes: f64,
    truth: Truth,
    lane: Lane,
    dir: PathBuf,
    files: u32,
    words: u64,
    /// The agent and the person each have a copy of their own.
    two: bool,
    /// The copies of the agents of other members, on every computer.
    guests: Vec<Whose>,
    pub counts: Counts,
    story: Vec<String>,
    tells: bool,
}

/// The repository everybody has a clone of: one commit, or two.
fn seed(dir: &Path, commits: usize) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet", "-b", "main"]);
    for name in ["s0", "s1", "s2"] {
        let lines: String = (0..12).map(|n| format!("{name} line {n}\n")).collect();
        std::fs::write(dir.join(name), lines).unwrap();
    }
    std::fs::write(dir.join(".gitignore"), "*.log\nout/\n").unwrap();
    for n in 1..=commits {
        std::fs::write(dir.join(format!("main{n}")), n.to_string()).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "--quiet", "-m", &format!("main {n}")]);
    }
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &to),
            false => drop(std::fs::copy(entry.path(), to).unwrap()),
        }
    }
}

/// Files nobody sends.
fn is_ignored(name: &str) -> bool {
    name.ends_with(".log") || name.starts_with("out/")
}

impl Play {
    /// `n` computers, which all have the repository at the same commit, and the branch that
    /// the computer `keeper` made. Nothing goes wrong by itself.
    pub(super) fn calm(dir: &Path, n: usize, keeper: usize) -> Play {
        let mut play = Play::empty(dir, 1, n);
        for i in 0..n {
            play.add(i, 2);
        }
        play.make(keeper);
        play.begin();
        play.run(20);
        play
    }

    fn empty(dir: &Path, case: u64, _n: usize) -> Play {
        let dir = dir.canonicalize().unwrap();
        seed(&dir.join("seed1"), 1);
        seed(&dir.join("seed2"), 2);
        let lane = Lane::new(WORKSPACE, &crate::lanes::lane_id(WORKSPACE, "fix")).unwrap();
        Play {
            now: 0,
            dice: Dice(case.wrapping_mul(7919)),
            events: BTreeMap::new(),
            n: 0,
            machines: Vec::new(),
            cut: BTreeSet::new(),
            pipe: BTreeMap::new(),
            loss: 0.0,
            crashes: 0.0,
            truth: Truth::default(),
            lane,
            dir,
            files: 0,
            words: 0,
            two: false,
            guests: Vec::new(),
            counts: Counts::default(),
            story: Vec::new(),
            tells: false,
        }
    }

    fn add(&mut self, i: usize, commits: usize) {
        let home = self.dir.join(format!("home{i}"));
        let root = home.join("cart-demo");
        copy_folder(&self.dir.join(format!("seed{commits}")), &root);
        let project = ProjectInfo {
            id: "p1".to_string(),
            name: "cart-demo".to_string(),
            root: root.clone(),
            git: true,
            default_branch: Some(("main".to_string(), "main".to_string())),
            worktrees: vec![root],
        };
        self.machines.push(Machine {
            me: blake3::hash(format!("computer {i}").as_bytes()).to_hex().to_string(),
            project,
            data: home.join("data"),
            online: true,
            boot: 0,
            role: Role::Participant,
            here: true,
            merges: true,
            old: false,
            record: Record::default(),
            sees: BTreeSet::new(),
            told: BTreeMap::new(),
            memory: Memory::default(),
            cache: Cache::default(),
            row: None,
            said: 0,
            busy: BTreeSet::new(),
            news: true,
            after: None,
            coming: BTreeSet::new(),
            loose: BTreeMap::new(),
        });
    }

    /// The computer `i` makes the branch.
    fn make(&mut self, i: usize) {
        let m = &mut self.machines[i];
        let can = m.here && m.merges;
        m.record.keeper = Keeper {
            ver: 1,
            by: m.me.clone(),
            keeper: can.then(|| m.me.clone()),
            start: can.then(|| lane::start_point(&m.project, None).unwrap()),
        };
        m.record.name = (1, m.me.clone(), true);
    }

    fn begin(&mut self) {
        for i in 0..self.machines.len() {
            let first = self.dice.below(TICK as usize + 1) as u64;
            self.at(first, Event::Tick(i));
            self.links(i);
        }
    }

    /// Everything of the case comes from its number.
    fn random(dir: &Path, case: u64) -> Play {
        let mut play = Play::empty(dir, case, 0);
        play.tells = std::env::var("ARGUS_LANE_CASE").is_ok();
        let n = play.dice.pick(&[3, 3, 4]);
        play.loss = play.dice.pick(&[0.0, 0.0, 0.05, 0.2]);
        play.crashes = play.dice.pick(&[0.0, 0.0, 0.01, 0.04]);
        play.two = play.dice.chance(0.4);
        for i in 0..n {
            // One has pulled lately, another one has not.
            let commits = play.dice.pick(&[1, 2, 2]);
            play.add(i, commits);
        }
        if play.dice.chance(0.3) {
            let i = play.dice.below(n);
            play.machines[i].merges = false;
        }
        if n == 4 && play.dice.chance(0.3) {
            let i = play.dice.below(n);
            play.machines[i].old = true;
        }
        for i in 0..n {
            if play.dice.chance(0.2) {
                play.machines[i].here = false;
                let when = 30 + play.dice.below(470) as u64;
                play.at(when, Event::Connected(i));
            }
        }
        let makers: Vec<usize> = (0..n).filter(|i| !play.machines[*i].old).collect();
        let maker = play.dice.pick(&makers);
        play.make(maker);
        play.say(maker, "makes the branch".to_string());
        play.begin();
        play
    }

    fn say(&mut self, i: usize, what: String) {
        let line = format!("{:5}  {i} {what}", self.now);
        if self.tells {
            println!("{line}");
        }
        self.story.push(line);
    }

    // --------------------------------------------------------------------------- the network

    fn at(&mut self, after: u64, event: Event) {
        self.n += 1;
        self.events.insert((self.now + after, self.n), event);
    }

    fn real(&self, a: usize, b: usize) -> bool {
        let there = |i: usize| self.machines[i].online && self.machines[i].role != Role::Left;
        a != b && there(a) && there(b) && !self.cut.contains(&(a.min(b), a.max(b)))
    }

    /// The link between the two changed: each side notices in its own time.
    fn link(&mut self, a: usize, b: usize) {
        let up = self.real(a, b);
        for (at, of) in [(a, b), (b, a)] {
            let delay = self.dice.below(if up { 5 } else { 46 }) as u64;
            let boot = self.machines[at].boot;
            self.at(delay, Event::Notice { at, of, up, boot });
        }
    }

    fn links(&mut self, a: usize) {
        for b in (0..self.machines.len()).filter(|b| *b != a) {
            self.link(a, b);
        }
    }

    pub(super) fn cut(&mut self, pairs: &[(usize, usize)]) {
        for (a, b) in pairs {
            self.cut.insert((*a.min(b), *a.max(b)));
            self.link(*a, *b);
        }
    }

    pub(super) fn heal(&mut self) {
        let cut: Vec<(usize, usize)> = std::mem::take(&mut self.cut).into_iter().collect();
        for (a, b) in cut {
            self.link(a, b);
        }
    }

    fn send(&mut self, from: usize, to: usize, message: Message) {
        if from == to || !self.machines[from].sees.contains(&to) {
            return;
        }
        // What comes first is not lost while the link holds: everything behind it waits for it.
        let loss = match message {
            Message::Hello { .. } => 0.0,
            _ => self.loss,
        };
        if !self.real(from, to) || self.dice.chance(loss) {
            return;
        }
        let when = self.now + self.dice.below(4) as u64;
        let when = when.max(self.pipe.get(&(from, to)).copied().unwrap_or(0));
        self.pipe.insert((from, to), when);
        let boot = self.machines[to].boot;
        let event = Event::Arrive {
            from,
            to,
            boot,
            message,
        };
        self.at(when - self.now, event);
    }

    fn broadcast(&mut self, from: usize, message: Message) {
        let to: Vec<usize> = self.machines[from].sees.iter().copied().collect();
        for to in to {
            self.send(from, to, message.clone());
        }
    }

    fn registers(&self, i: usize) -> Message {
        let record = &self.machines[i].record;
        Message::Registers(record.keeper.clone(), record.name.clone())
    }

    fn hello(&mut self, i: usize, to: usize) {
        let m = &self.machines[i];
        let v = if m.old { 1 } else { 2 };
        let here = m.here;
        self.send(i, to, Message::Hello { v, here });
        if self.machines[i].old {
            return;
        }
        let registers = self.registers(i);
        self.send(i, to, registers);
        if let Some(row) = self.machines[i].row.clone().filter(|_| here) {
            self.send(i, to, Message::Row(row));
        }
    }

    fn receive(&mut self, i: usize, from: usize, message: Message) {
        if self.machines[i].old {
            return;
        }
        let part = self.machines[from].role == Role::Participant;
        let m = &mut self.machines[i];
        match message {
            Message::Hello { v, here } => {
                let told = m.told.entry(from).or_default();
                (told.v, told.here) = (v, here);
                m.news = true;
            }
            Message::Registers(keeper, name) if part => {
                let mut news = false;
                if (keeper.ver, &keeper.by) > (m.record.keeper.ver, &m.record.keeper.by) {
                    m.record.keeper = keeper;
                    news = true;
                }
                if (name.0, &name.1) > (m.record.name.0, &m.record.name.1) {
                    m.record.name = name;
                    news = true;
                }
                if news {
                    m.news = true;
                    let registers = self.registers(i);
                    self.broadcast(i, registers);
                }
            }
            Message::Row(row) if part => {
                let told = m.told.entry(from).or_default();
                if told.row.as_ref() != Some(&row) {
                    told.row = Some(row);
                    m.news = true;
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------------------- the time

    pub(super) fn run(&mut self, seconds: u64) {
        let until = self.now + seconds;
        while let Some((&(at, _), _)) = self.events.first_key_value() {
            if at > until {
                break;
            }
            let ((at, _), event) = self.events.pop_first().unwrap();
            self.now = at;
            self.happens(event);
        }
        self.now = until;
    }

    fn happens(&mut self, event: Event) {
        match event {
            Event::Tick(i) => {
                self.pass(i);
                self.at(TICK, Event::Tick(i));
            }
            Event::Notice { at, of, up, boot } => {
                let now = self.real(at, of);
                let m = &mut self.machines[at];
                if m.boot != boot || now != up || m.sees.contains(&of) == up {
                    return;
                }
                m.news = true;
                if up {
                    m.sees.insert(of);
                    self.pipe.remove(&(at, of));
                    self.hello(at, of);
                    // A new connection is new on both sides, also where nobody saw the old one end.
                    if self.machines[of].sees.contains(&at) {
                        self.hello(of, at);
                    }
                } else {
                    m.sees.remove(&of);
                    m.told.remove(&of);
                }
            }
            Event::Arrive {
                from,
                to,
                boot,
                message,
            } => {
                if self.real(from, to) && self.machines[to].boot == boot {
                    self.receive(to, from, message);
                }
            }
            Event::Start(i) => {
                if !self.machines[i].online {
                    self.starts(i);
                }
            }
            Event::Connected(i) => {
                let m = &mut self.machines[i];
                m.here = true;
                m.news = true;
                for to in 0..self.machines.len() {
                    self.hello(i, to);
                }
            }
            Event::Healed(pairs) => {
                for (a, b) in pairs {
                    self.cut.remove(&(a, b));
                    self.link(a, b);
                }
            }
            Event::TurnEnds { at, whose, boot } => {
                let m = &self.machines[at];
                if m.boot != boot || !m.busy.contains(&whose) || !m.online {
                    return;
                }
                for _ in 0..1 + self.dice.below(3) {
                    self.edit(at, whose, false);
                }
                self.commit(at, whose);
                self.machines[at].busy.remove(&whose);
                self.machines[at].news = true;
            }
            Event::Again(i) => {
                let m = &mut self.machines[i];
                if m.role == Role::Viewer {
                    m.role = Role::Participant;
                    self.everybody_looks();
                }
            }
            Event::Poke(i) => self.machines[i].news = true,
        }
    }

    /// Somebody did something with git there.
    fn touched(&mut self, i: usize) {
        self.machines[i].news = true;
        self.machines[i].after = None;
    }

    fn everybody_looks(&mut self) {
        for m in &mut self.machines {
            m.news = true;
        }
    }

    /// The program ends at once. Refs, the record and the folders are left.
    pub(super) fn kill(&mut self, i: usize, back_after: Option<u64>) {
        let m = &mut self.machines[i];
        m.online = false;
        m.boot += 1;
        self.links(i);
        if let Some(after) = back_after {
            self.at(after, Event::Start(i));
        }
    }

    pub(super) fn starts(&mut self, i: usize) {
        let m = &mut self.machines[i];
        if m.role == Role::Left {
            return;
        }
        m.boot += 1;
        m.online = true;
        m.sees.clear();
        m.told.clear();
        m.memory = Memory::default();
        m.cache = Cache::default();
        m.row = None;
        m.said = 0;
        m.busy.clear();
        m.coming.clear();
        m.news = true;
        self.links(i);
    }

    // ------------------------------------------------------------------------------- the rule

    fn view(&self, i: usize) -> View {
        let m = &self.machines[i];
        let mut others = BTreeMap::new();
        for (j, other) in self.machines.iter().enumerate() {
            if j == i || other.role == Role::Left {
                continue;
            }
            let connected = m.sees.contains(&j);
            let told = m.told.get(&j).filter(|_| connected);
            let row = told.filter(|told| told.here).and_then(|told| told.row.clone());
            let row = row.map(|row| Row {
                stuck: Vec::new(),
                ..row
            });
            others.insert(
                other.id().to_string(),
                Other {
                    takes: other.role == Role::Participant,
                    connected,
                    row,
                    never: told.is_some_and(|told| told.v == 1 || told.v > 1 && !told.here),
                },
            );
        }
        View {
            me: m.me.clone(),
            takes: m.role == Role::Participant,
            merges: m.merges,
            others,
            keeper: m.record.keeper.clone(),
        }
    }

    pub(super) fn refs(&self, i: usize) -> Refs {
        let all = lane::refs_of(self.machines[i].root(), WORKSPACE).unwrap();
        refs_of(all.values().next())
    }

    fn heads(&self, i: usize) -> BTreeMap<String, String> {
        let copies = self.machines[i].record.copies.values();
        let branches: Vec<String> = copies
            .filter_map(|rec| Some(rec.copy.as_ref()?.branch.clone()))
            .collect();
        lane::heads_of(self.machines[i].root(), &branches).unwrap()
    }

    /// Commits that a ref of the branch or of a copy holds on this computer.
    fn hanging(&self, refs: &Refs, heads: &BTreeMap<String, String>) -> BTreeSet<String> {
        let open = refs.open.iter().map(|(_, commit)| commit.clone());
        let all = refs.line.iter().cloned().chain(open).chain(heads.values().cloned());
        all.collect()
    }

    fn pass(&mut self, i: usize) {
        let now = Duration::from_secs(self.now);
        let m = &self.machines[i];
        if !m.online || !m.here || m.old || m.record.keeper.ver == 0 || m.role == Role::Left {
            return;
        }
        let again = self.now >= m.said + 60;
        if !m.news && !m.memory.due(now, WAITS) && !again {
            return;
        }
        let view = self.view(i);
        let kept = self.machines[i].after.take();
        let (refs, heads) = kept.unwrap_or_else(|| (self.refs(i), self.heads(i)));
        let before = self.hanging(&refs, &heads);
        let peers = (0..self.machines.len()).map(|j| Peer {
            id: self.machines[j].id().to_string(),
            root: self.machines[j].root().to_path_buf(),
            there: self.real(i, j) && self.machines[j].here && self.machines[j].takes_part(),
        });
        let peers = peers.collect();
        let crashes = self.crashes;
        let fuse = match self.dice.chance(crashes) {
            true => 1 + self.dice.below(8) as u32,
            false => 0,
        };
        let (fuse, tell) = (Fuse(Cell::new(fuse), Cell::new(false)), Cell::new(false));
        let mut have: Vec<String> = refs.line.iter().cloned().collect();
        have.extend(refs.open.iter().map(|(_, commit)| commit.clone()));
        let m = &mut self.machines[i];
        m.news = false;
        let folders = m.record.copies.iter().filter_map(|(whose, rec)| {
            Some(Folder {
                whose: *whose,
                copy: rec.copy.clone()?,
                settle: rec.settle.as_ref().map(|settling| settling.merged.clone()),
                cut: false,
                gave_up: false,
            })
        });
        let folders = folders.collect();
        let was = m.record.keeper.clone();
        let as_before = (refs.clone(), heads.clone());
        let (memory, cache, dice, files) = (&mut m.memory, &mut m.cache, &mut self.dice, &mut self.files);
        let near = Near {
            now: self.now,
            peers,
            lane: &self.lane,
            have,
            record: &mut m.record,
            busy: &m.busy,
            tell: &tell,
            fuse: &fuse,
            dice,
            loss: self.loss,
            coming: &mut m.coming,
            dir: &self.dir,
            files,
        };
        let project = &m.project;
        let lane = &self.lane;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut world = GitWorld {
                project,
                workspace: WORKSPACE,
                lane,
                folders,
                heads,
                cache,
                outside: near,
                missing: HashSet::new(),
            };
            rule::pass(&view, refs, memory, &mut Dying(&mut world, &fuse), WAITS)
        }));
        self.counts.passes += 1;
        // The rule only asked: git need not be read again.
        let (refs, heads) = match fuse.1.get() {
            true => (self.refs(i), self.heads(i)),
            false => as_before,
        };
        self.nothing_got_lost(i, &before, &refs, &heads);
        self.files_are_as_they_were(i);
        if self.machines[i].record.keeper != was {
            self.counts.taken_over += 1;
            let keeper = self.machines[i].record.keeper.clone();
            self.say(i, format!("keeps the branch from now on: version {}", keeper.ver));
        }
        let passed = match outcome {
            Ok(passed) => passed,
            Err(why) if why.is::<Killed>() => {
                self.counts.kills += 1;
                self.say(i, "is killed".to_string());
                let after = 1 + self.dice.below(20) as u64;
                return self.kill(i, Some(after));
            }
            Err(other) => resume_unwind(other),
        };
        if let Some((step, why)) = &passed.trouble {
            panic!("the step {step} of {i} failed: {why}");
        }
        if passed.refs != refs {
            panic!("{i} thinks {:?}, and git has {refs:?}", passed.refs);
        }
        self.machines[i].after = Some((refs.clone(), heads));
        self.no_mark_and_nothing_private(i, &refs);
        if self.machines[i].row.as_ref().and_then(|row| row.line.clone()) != refs.line {
            self.say(
                i,
                format!("line {}", refs.line.as_deref().map_or("-", |line| &line[..6])),
            );
        }
        if !self.machines[i].coming.is_empty() {
            let after = 1 + self.dice.below(9) as u64;
            self.at(after, Event::Poke(i));
        }
        let named = |row: &Option<Row>| row.as_ref().map_or(0, |row| row.stuck.len());
        let (old, new) = (named(&self.machines[i].row), passed.row.stuck.len());
        if new > old {
            self.counts.conflicts += (new - old) as u32;
            self.say(i, format!("names {:?}", passed.row.stuck));
        }
        let news = self.machines[i].row.as_ref() != Some(&passed.row);
        self.machines[i].row = Some(passed.row.clone());
        if self.machines[i].role != Role::Participant {
            return;
        }
        if tell.get() || again {
            let registers = self.registers(i);
            self.broadcast(i, registers);
        }
        if news || again {
            self.machines[i].said = self.now;
            self.broadcast(i, Message::Row(passed.row));
        }
    }

    /// Whatever hung on a ref here before still does, or in the history of what hangs there.
    fn nothing_got_lost(&mut self, i: usize, before: &BTreeSet<String>, refs: &Refs, heads: &BTreeMap<String, String>) {
        let after = self.hanging(refs, heads);
        let root = self.machines[i].root().to_path_buf();
        for commit in before {
            let kept = after.contains(commit) || after.iter().any(|top| self.truth.of(&root, top).contains(commit));
            assert!(kept, "{i} let go of {commit}");
        }
    }

    fn no_mark_and_nothing_private(&mut self, i: usize, refs: &Refs) {
        let root = self.machines[i].root().to_path_buf();
        let all: Vec<String> = refs
            .line
            .iter()
            .cloned()
            .chain(refs.open.iter().map(|(_, id)| id.clone()))
            .collect();
        for top in all {
            let history = self.truth.of(&root, &top);
            let marked = history.iter().find(|commit| self.truth.marked.contains(*commit));
            assert!(marked.is_none(), "{i} gives a commit with marks");
            let private = self
                .truth
                .made
                .iter()
                .find(|(commit, _, kind)| *kind == Kind::Private && history.contains(commit));
            assert!(private.is_none(), "{i} gives a private commit of {private:?}");
        }
    }

    /// Every file that somebody changed and did not send stands there as it was typed.
    fn files_are_as_they_were(&self, i: usize) {
        let m = &self.machines[i];
        for (whose, files) in &m.loose {
            let Some(copy) = m.record.copies.get(whose).and_then(|rec| rec.copy.as_ref()) else {
                continue;
            };
            for (name, text) in files {
                let now = std::fs::read_to_string(copy.path.join(name)).ok();
                assert_eq!(&now, text, "{name} in the {whose:?} copy of {i} is not what was typed");
            }
        }
    }

    // ------------------------------------------------------------------------------- the end

    /// Those that take part and have the repository.
    pub(super) fn group(&self) -> Vec<usize> {
        let in_it = |i: &usize| {
            let m = &self.machines[*i];
            m.takes_part() && m.here
        };
        (0..self.machines.len()).filter(in_it).collect()
    }

    /// Everybody is there and nobody works: run until nothing changes any more.
    pub(super) fn quiet(&mut self) {
        let (mut still, mut last) = (0, None);
        for _ in 0..300 {
            self.run(TICK);
            let state = |m: &Machine| (m.row.clone(), m.record.keeper.clone());
            let now: Vec<_> = self.machines.iter().map(state).collect();
            still = if last.as_ref() == Some(&now) { still + 1 } else { 0 };
            last = Some(now);
            if still >= 26 {
                return;
            }
        }
        panic!("it never gets quiet: lines, offers or the keeper go on changing");
    }

    /// Nothing is lost, and everybody has the same. False: nobody here can put a branch
    /// together, so there is nothing to look at.
    pub(super) fn check(&mut self, at_the_end: bool) -> bool {
        let group = self.group();
        if !group.iter().any(|i| self.machines[*i].merges)
            || group.iter().all(|i| self.machines[*i].record.keeper.ver == 0)
        {
            return false;
        }
        let keeper = self.machines[group[0]].record.keeper.clone();
        for i in &group {
            assert_eq!(
                self.machines[*i].record.keeper, keeper,
                "the register of {i} is another one"
            );
        }
        let start = keeper.start.clone().expect("somebody began the branch");
        let refs: Vec<Refs> = group.iter().map(|i| self.refs(*i)).collect();
        let line = refs[0].line.clone().expect("there is a line");
        for (i, refs) in group.iter().zip(&refs) {
            assert_eq!(refs.line.as_ref(), Some(&line), "the line of {i} is another one");
        }
        let keeps = group
            .iter()
            .find(|i| Some(&self.machines[**i].me) == keeper.keeper.as_ref());
        // Nobody follows a keeper that is gone as long as nothing waits.
        let keeps = keeps.copied();
        let root = self.machines[group[0]].root().to_path_buf();
        let in_line = self.truth.of(&root, &line);
        assert!(in_line.contains(&start), "where the branch began is not in the line");

        let mut offered: BTreeMap<String, usize> = BTreeMap::new();
        for (i, refs) in group.iter().zip(&refs) {
            for (_, commit) in &refs.open {
                offered.entry(commit.clone()).or_insert(*i);
            }
        }
        let mut safe: HashSet<String> = in_line.iter().cloned().collect();
        for (commit, i) in &offered {
            let root = self.machines[*i].root().to_path_buf();
            safe.extend(self.truth.of(&root, commit).iter().cloned());
        }
        for (commit, by, kind) in &self.truth.made {
            match kind {
                Kind::Private => assert!(!safe.contains(commit), "a private commit of {by} was sent"),
                _ if group.contains(by) => {
                    assert!(
                        safe.contains(commit),
                        "the commit {commit} of {by} is in no line and not offered"
                    );
                }
                _ => {}
            }
        }
        assert!(
            safe.is_disjoint(&self.truth.marked),
            "a commit with marks is in the branch"
        );

        // What is offered and not in another offer is somebody's, and only one member's.
        let row = keeps.and_then(|i| self.machines[i].row.clone());
        let stuck = row.unwrap_or_default().stuck;
        let mut tops = Vec::new();
        for (commit, i) in &offered {
            let mut under = false;
            for other in offered.keys().filter(|other| *other != commit) {
                let root = self.machines[offered[other]].root().to_path_buf();
                under |= self.truth.of(&root, other).contains(commit);
            }
            if !under && !in_line.contains(commit) {
                let named = stuck.iter().filter(|stuck| stuck.commit == *commit).count();
                assert_eq!(
                    named, 1,
                    "{commit} is offered by {i}, and {named} members have to settle it"
                );
                tops.push(commit.clone());
            }
        }
        if at_the_end {
            assert!(tops.is_empty(), "these cannot be settled: {tops:?} {stuck:?}");
        }
        for i in &group {
            self.copies_are_there(*i, &line, &in_line);
        }
        self.counts.merges = git(&root, &["rev-list", "--count", "--merges", &line]).parse().unwrap();
        true
    }

    /// A free copy whose commits are all in the line stands on the line, or it has a reason.
    fn copies_are_there(&self, i: usize, line: &str, in_line: &HashSet<String>) {
        self.files_are_as_they_were(i);
        for (whose, rec) in &self.machines[i].record.copies {
            let Some(copy) = rec
                .copy
                .as_ref()
                .filter(|copy| rec.settle.is_none() && self.on_branch(copy))
            else {
                continue;
            };
            let head = git(&copy.path, &["rev-parse", "HEAD"]);
            if self.machines[i].busy.contains(whose) || head == line || !in_line.contains(&head) {
                continue;
            }
            let changed = git(&copy.path, &["diff", "--name-only", "--no-renames", &head, line]);
            let loose = self.machines[i].loose.get(whose).cloned().unwrap_or_default();
            let meets = |name: &str| {
                let is = |file: &String| file == name || file.starts_with(&format!("{name}/"));
                loose
                    .keys()
                    .any(|file| is(file) || name.starts_with(&format!("{file}/")))
            };
            assert!(
                changed.lines().any(meets),
                "the {whose:?} copy of {i} stays behind without a reason"
            );
        }
    }

    /// Where everything stands, for whoever looks into a case.
    fn state(&self) -> String {
        let mut out = String::new();
        for (i, m) in self.machines.iter().enumerate() {
            let refs = self.refs(i);
            let part = (m.role, m.online, m.here, m.merges, m.old);
            out += &format!("{i} {} {part:?} keeper {:?}\n", m.id(), m.record.keeper);
            out += &format!("  sees {:?}, refs {refs:?}\n  row {:?}\n", m.sees, m.row);
            for (from, told) in &m.told {
                out += &format!("  told by {from}: {} {} {:?}\n", told.v, told.here, told.row);
            }
            out += &format!("  {:?} news {} coming {:?}\n", m.memory, m.news, m.coming);
            for (whose, rec) in &m.record.copies {
                let head = rec
                    .copy
                    .as_ref()
                    .and_then(|copy| self.heads(i).get(&copy.branch).cloned());
                out += &format!("  {whose:?} at {head:?}, settles {:?}\n", rec.settle.is_some());
            }
        }
        out
    }

    fn whole(&mut self) {
        for _ in 0..45 {
            let seconds = self.dice.pick(&[0, 0, 2, 5, 10, 30, 60]);
            self.run(seconds);
            self.hands();
        }
        self.run(5);
        self.say(0, "---- everybody is back, and nobody works".to_string());
        (self.loss, self.crashes) = (0.0, 0.0);
        for i in 0..self.machines.len() {
            self.machines[i].busy.clear();
            self.machines[i].news = true;
            if !self.machines[i].here {
                self.machines[i].here = true;
                self.at(1, Event::Connected(i));
            }
            if !self.machines[i].online && self.machines[i].role != Role::Left {
                self.starts(i);
            }
        }
        self.heal();
        for i in 0..self.machines.len() {
            self.links(i);
        }
        self.run(300);
        self.quiet();
        if !self.check(false) {
            return;
        }
        for _ in 0..40 {
            for i in 0..self.machines.len() {
                self.finish_work(i);
            }
            let did = (0..self.machines.len()).filter(|i| self.settle_some(*i, false)).count();
            self.quiet();
            let offered = self.group().iter().any(|i| !self.refs(*i).open.is_empty());
            if did == 0 && !offered {
                break;
            }
        }
        self.quiet();
        self.check(true);
    }

    /// The person does what the app says: goes back to the branch, takes away what is in the
    /// way, and sends the rest.
    fn finish_work(&mut self, i: usize) {
        if !self.machines[i].takes_part() {
            return;
        }
        for whose in self.all_copies(i) {
            let Some(copy) = self.copy(i, whose).filter(|_| !self.settles(i, whose)) else {
                continue;
            };
            let loose = self.machines[i].loose.entry(whose).or_default();
            loose.retain(|name, _| {
                if is_ignored(name) {
                    let _ = std::fs::remove_file(copy.path.join(name));
                }
                !is_ignored(name)
            });
            if !self.on_branch(&copy) {
                self.machines[i].loose.remove(&whose);
                git(&copy.path, &["switch", "--quiet", "--discard-changes", &copy.branch]);
                self.touched(i);
            }
            self.commit(i, whose);
        }
    }
}

/// A story that goes wrong tells what happened in it.
impl Drop for Play {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let end = self.story.len().saturating_sub(60);
            eprintln!("{}\n{}", self.story[end..].join("\n"), self.state());
        }
    }
}

/// Play the cases `first..first + many` on several threads. What each one counted.
fn play_cases(first: u64, many: u64, guests: bool) -> Vec<Counts> {
    let next = AtomicU64::new(first);
    let (all, failed) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let one = || loop {
        let case = next.fetch_add(1, Ordering::SeqCst);
        if case >= first + many {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut play = Play::random(dir.path(), case);
        if guests {
            let id = |n: u64| Guest::of(&format!("{n:016x}")).unwrap();
            play.guests = (1..=1 + case % 2).map(|n| Whose::Guest(id(n))).collect();
        }
        match catch_unwind(AssertUnwindSafe(|| play.whole())) {
            Ok(()) => all.lock().unwrap().push(play.counts.clone()),
            Err(_) => {
                let end = play.story.len().saturating_sub(25);
                eprintln!("case {case}:\n{}\n{}", play.story[end..].join("\n"), play.state());
                failed.lock().unwrap().push(case);
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(one);
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "these cases went wrong: {failed:?}");
    all.into_inner().unwrap()
}

/// As many as the environment says, or [`FEW`].
fn cases(guests: bool) -> Vec<Counts> {
    let number = |name: &str| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok());
    match number("ARGUS_LANE_CASE") {
        Some(case) => play_cases(case, 1, guests),
        None => play_cases(1, number("ARGUS_LANE_CASES").unwrap_or(FEW), guests),
    }
}

#[test]
fn nothing_is_lost_where_the_agents_of_others_work_too() {
    let counts = cases(true);
    if counts.len() >= 50 {
        assert!(counts.iter().map(|c| c.merges).sum::<u32>() > 50);
        assert!(counts.iter().map(|c| c.settled).sum::<u32>() > 5);
    }
}

#[test]
fn workspaces_lose_nothing_and_come_together() {
    let counts = cases(false);
    let sum = |of: fn(&Counts) -> u32| counts.iter().map(of).sum::<u32>();
    println!(
        "{} cases: {} passes, {} commits, {} merges, {} conflicts named, {} settled, {} times taken over, {} kills",
        counts.len(),
        sum(|c| c.passes),
        sum(|c| c.commits),
        sum(|c| c.merges),
        sum(|c| c.conflicts),
        sum(|c| c.settled),
        sum(|c| c.taken_over),
        sum(|c| c.kills),
    );
    if counts.len() >= 50 {
        // The cases are about something: without these the rest proves nothing.
        assert!(sum(|c| c.merges) > 50 && sum(|c| c.settled) > 5 && sum(|c| c.taken_over) > 5 && sum(|c| c.kills) > 0);
    }
}
