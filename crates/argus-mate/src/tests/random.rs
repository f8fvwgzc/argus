//! Weeks of made-up events on three computers: people who write, agents that answer, ask each
//! other, go to work, fail and are stopped, users who change their mind, links that break and
//! daemons that start again. What must hold always is looked at with every run and after every
//! event. `ARGUS_SEEDS` says how many such weeks there are.

use super::*;
use crate::records::{State, DAY, HOUR};
use std::sync::Weak;

const PEOPLE: [&str; 3] = ["Bat", "Saraa", "Tomo"];
const LEVELS: [&str; 4] = ["off", "answers", "changes", "pulls"];

/// The same numbers for the same seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % sides
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len() as u64) as usize]
    }
}

/// Whether a run may change files, here or at another computer.
fn changes(run: &Run, ask: &BlockAsk) -> bool {
    !run.write.is_empty() || ask.there.iter().any(|(_, place)| place.write)
}

/// What the test itself knows of one agent.
#[derive(Default)]
struct Seen {
    level: usize,
    on_at: i64,
    /// Posts that ask it and have no answer yet.
    open: Vec<String>,
    /// The user clicked for these.
    clicked: Vec<String>,
    /// The runs that go on: their turn, whether they change files, and their branch.
    now: Vec<(String, bool, Option<String>)>,
    /// When a run began that was not announced by another one.
    starts: Vec<(String, i64)>,
    /// How each turn's program ended.
    ends: BTreeMap<String, End>,
    /// Turns that were stopped while they ran.
    stopped: Vec<String>,
    /// Turns after which the user allows no changes any more.
    less: Vec<String>,
    /// Since the last look a turn ended that may open pull requests.
    pulls: bool,
}

impl Seen {
    fn stop_all(&mut self) {
        let running = self.now.iter().map(|(turn, _, _)| turn.clone());
        self.stopped.extend(running);
    }
}

struct World {
    team: Arc<Team>,
    dice: Mutex<Dice>,
    fakes: Mutex<Vec<Weak<Fake>>>,
    seen: Mutex<BTreeMap<String, Seen>>,
    count: AtomicI64,
}

impl World {
    fn roll(&self, sides: u64) -> u64 {
        self.dice.lock().unwrap().roll(sides)
    }

    fn pick<T: Copy>(&self, of: &[T]) -> T {
        self.dice.lock().unwrap().pick(of)
    }

    fn fake(&self, at: usize) -> Arc<Fake> {
        self.fakes.lock().unwrap()[at].upgrade().unwrap()
    }

    fn with<T>(&self, name: &str, act: impl FnOnce(&mut Seen) -> T) -> T {
        act(self.seen.lock().unwrap().entry(name.into()).or_default())
    }

    /// A person writes to some of the agents.
    fn write(&self) {
        let who = self.pick(&["Bat", "Saraa", "Tomo", "Dorj", "Viewer"]);
        let whom = self.pick(&PEOPLE).to_lowercase();
        let other = self.pick(&PEOPLE).to_lowercase();
        let n = self.count.fetch_add(1, Ordering::SeqCst);
        let text = match self.roll(8) {
            0 | 1 => format!("@{whom}-agent where is the cookie set? {n}"),
            2 => format!("@{whom}-agent #login add a test {n}"),
            3 => format!("@{whom}-agent #prices is it in cents? {n}"),
            4 => format!("@{whom}-agent @{other}-agent build it {n}"),
            5 => format!("@agents who knows this? {n}"),
            6 => format!("@agents #login look at it {n}"),
            _ => format!("Lunch? {n}"),
        };
        let post = self.team.write(who, &text);
        if post.by_viewer {
            return;
        }
        for name in PEOPLE {
            if post.all || post.agents.contains(&id_of(name)) {
                self.with(name, |seen| {
                    if seen.level > 0 {
                        seen.open.push(post.id.clone());
                    }
                });
            }
        }
    }

    fn choose(&self, fake: &Arc<Fake>, level: usize) {
        let now = self.team.now();
        self.with(&fake.me, |seen| {
            if seen.level == 0 && level > 0 {
                seen.on_at = now;
            }
            if level == 0 {
                seen.open.clear();
                seen.stop_all();
            }
            seen.level = level;
        });
        fake.choose(json!({"level": LEVELS[level]}));
    }

    /// Something a user does, at any time.
    fn click(&self, fake: &Arc<Fake>) {
        match self.roll(6) {
            0 => self.choose(fake, self.roll(4) as usize),
            1 => {
                self.with(&fake.me, Seen::stop_all);
                fake.mate.inner.stop(fake.as_ref(), None);
            }
            2 | 3 => {
                let agent = fake.agent();
                let waiting = agent["waiting"].as_array().unwrap();
                if waiting.is_empty() {
                    return;
                }
                let post = waiting[self.roll(waiting.len() as u64) as usize]["post"].clone();
                let id = post.as_str().unwrap().to_string();
                let path = format!("team/workspaces/{W}/agent/go");
                match self.roll(4) {
                    0 => {
                        self.with(&fake.me, |seen| seen.open.retain(|open| *open != id));
                        fake.call("POST", &path, json!({"drop": post})).unwrap();
                    }
                    _ => {
                        self.with(&fake.me, |seen| seen.clicked.push(id));
                        fake.call("POST", &path, json!({"post": post})).unwrap();
                    }
                }
            }
            _ => {}
        }
    }

    /// Something that goes wrong, or is right again.
    fn trouble(&self, fake: &Fake) {
        let no = |on: bool| on;
        match self.roll(10) {
            0 => {
                let no_work = [
                    None,
                    Some(NoWork::Busy),
                    Some(NoWork::Held),
                    Some(NoWork::Conflict),
                    Some(NoWork::Failed("The folder of web is not there.".into())),
                    Some(NoWork::Away),
                    Some(NoWork::Stopped),
                ];
                *fake.no_work.lock().unwrap() = no_work[self.roll(7) as usize].clone();
            }
            1 => *fake.refuse_posts.lock().unwrap() = no(self.roll(3) == 0),
            2 => *fake.no_view.lock().unwrap() = no(self.roll(3) == 0),
            3 => *fake.linked.lock().unwrap() = self.roll(3) > 0,
            4 => {
                let not = NotReady {
                    program: "codex".into(),
                    label: "Codex".into(),
                    reason: Reason::NotSignedIn,
                };
                *fake.ready.lock().unwrap() = match self.roll(3) {
                    0 => Err(not),
                    _ => Ok(Ready {
                        program: "codex".into(),
                        label: "Codex".into(),
                    }),
                };
            }
            5 => *self.team.paused.lock().unwrap() = self.roll(4) == 0,
            6 => {
                let files: &[&str] = if self.roll(2) == 0 { &["src/login.tsx"] } else { &[] };
                self.team.conflict(LOGIN, "r_web", files);
            }
            7 => {
                let mut away = self.team.away.lock().unwrap();
                match self.roll(2) {
                    0 => away.clear(),
                    _ => away.push(self.pick(&PEOPLE).to_string()),
                }
            }
            // A repository comes to this computer, or is at another one from now on.
            8 => {
                let repo = self.pick(&["web", "api"]);
                let (of, is_here) = (self.pick(&["Saraa", "Tomo"]), self.roll(2) == 0);
                let state = self.pick(&[Open::Yes, Open::Yes, Open::No, Open::Away, Open::Old]);
                let mut connected = fake.connected.lock().unwrap();
                connected.retain(|here| *here != repo);
                connected.extend(is_here.then_some(repo));
                fake.elsewhere.lock().unwrap().insert(repo, (of, state));
            }
            _ => {}
        }
    }

    /// The program: before it answers, others do things too.
    fn program(&self, fake: &Fake, run: &Run) -> Ran {
        self.check(fake, run);
        let ask = fake.asked.lock().unwrap().last().unwrap().clone();
        let writes = changes(run, &ask);
        self.with(&fake.me, |seen| seen.now.push((run.turn.clone(), writes, ask.branch)));
        for _ in 0..self.roll(4) {
            let at = self.roll(3) as usize;
            let other = self.fake(at);
            match self.roll(6) {
                0 => self.write(),
                1 => self.trouble(&other),
                2 if self.roll(3) == 0 => {
                    if other.me == fake.me {
                        self.with(&fake.me, Seen::stop_all);
                        fake.mate.inner.stop(fake, None);
                    }
                }
                3 => self.click(&other),
                _ => {
                    other.tick();
                }
            }
        }
        let ran = self.answer(fake, run);
        self.with(&fake.me, |seen| {
            seen.now.pop();
            seen.pulls |= seen.level == 3;
            if seen.level < 2 {
                seen.less.push(run.turn.clone());
            }
            seen.ends.insert(run.turn.clone(), ran.end);
            // Nothing of it ran: its posts wait again.
            if ran.end == End::NotStarted && ran.busy {
                seen.starts.retain(|(turn, _)| *turn != run.turn);
                seen.open.extend(ask.answer);
            }
        });
        ran
    }

    fn answer(&self, fake: &Fake, run: &Run) -> Ran {
        let n = self.count.fetch_add(1, Ordering::SeqCst);
        let others: Vec<&str> = PEOPLE.into_iter().filter(|name| *name != fake.me).collect();
        let other = self.pick(&others).to_lowercase();
        match self.roll(16) {
            0 => answers("NOTHING TO ADD"),
            1..=3 => answers(&format!("@{other}-agent is the price in cents? {n}")),
            4 | 5 => answers(&format!("I do it. {n}\n\nWork on: #login in web")),
            6 => answers(&format!("I do it. {n}\n\nWork on: #new-{} in api", n % 4)),
            7 => answers(&format!("Done. {n}\n\nPull request: Add it")),
            8 => answers(&format!("The key is sk-live-{n}")),
            9 => ends(End::Failed, "The model gave no answer."),
            10 => ends(End::TimedOut, ""),
            11 if run.thread.is_some() => Ran {
                thread_lost: true,
                ..Ran::default()
            },
            12 => Ran {
                end: End::NotStarted,
                busy: true,
                ..Ran::default()
            },
            _ => answers(&format!("It is in src/auth.ts. {n}")),
        }
    }

    /// May this run be?
    fn check(&self, fake: &Fake, run: &Run) {
        let now = self.team.now();
        let ask = fake.asked.lock().unwrap().last().unwrap().clone();
        let turn = fake.mate.inner.known().lives[W]
            .turns
            .iter()
            .find(|turn| turn.id == run.turn)
            .cloned()
            .expect("a turn is written down before it runs");
        assert!(turn.state == State::Working && *fake.takes_part.lock().unwrap());
        let writes = changes(run, &ask);
        // It is at one computer: here, or at one other that lets it.
        assert_eq!(run.there, !ask.there.is_empty());
        assert!(!run.there || (run.read.is_empty() && run.write.is_empty() && run.graph.is_none()));
        assert!(ask.there.iter().all(|(name, _)| *name == ask.there[0].0));
        let me = id_of(&fake.me);
        let posts = self.team.posts();
        let mut seen = self.seen.lock().unwrap();
        let seen = seen.get_mut(&fake.me).unwrap();
        // The user allows it, and no other run of its kind or in its branch goes on.
        assert!(seen.level >= if writes { 2 } else { 1 }, "{} runs unasked", fake.me);
        assert!(!seen.stopped.contains(&run.turn), "it was stopped");
        for (_, other, branch) in &seen.now {
            assert!(*other != writes && (branch.is_none() || *branch != ask.branch));
        }
        let is_settle = !ask.settle.is_empty();
        assert!(is_settle || !ask.answer.is_empty());
        for id in &ask.answer {
            let post = posts.iter().find(|post| post.id == *id).unwrap();
            let asked = |id: &String| {
                posts
                    .iter()
                    .any(|mine| mine.id == *id && mine.author == me && mine.by_agent)
            };
            assert!(!post.by_viewer && !(post.by_agent && post.author == me));
            assert!(post.all || post.agents.contains(&me) || (post.by_agent && post.re.iter().any(asked)));
            assert!(post.chain < 10);
            if !seen.clicked.contains(id) && turn.follows.is_none() {
                assert!(post.at >= seen.on_at && now - post.at <= 4 * HOUR + 60);
            }
            if turn.follows.is_none() {
                // Once, and no more.
                let before = seen.open.len();
                seen.open.retain(|open| open != id);
                let is_again = seen.starts.iter().any(|(turn, _)| *turn == run.turn) || post.by_agent;
                assert!(seen.open.len() < before || is_again, "{id} is answered twice");
            }
        }
        if turn.follows.is_none() && !seen.starts.iter().any(|(turn, _)| *turn == run.turn) {
            seen.starts.push((run.turn.clone(), now));
        }
    }

    /// What holds whenever nothing runs.
    fn holds(&self) {
        let now = self.team.now();
        for at in 0..PEOPLE.len() {
            let fake = self.fake(at);
            assert_eq!((fake.mate.counts().working, fake.held.lock().unwrap().len()), (0, 0));
            let mut seen = self.seen.lock().unwrap();
            let seen = seen.get_mut(&fake.me).unwrap();
            // A turn that ended before its program ran is told to those who asked.
            let known = fake.mate.inner.known();
            for turn in known.lives.get(W).iter().flat_map(|life| &life.turns) {
                assert!(turn.state != State::Working);
                seen.open.retain(|open| !turn.posts.contains(open));
            }
            drop(known);
            let within = |seconds: i64| seen.starts.iter().filter(|(_, at)| *at > now - seconds).count();
            assert!(within(HOUR) <= 10 && within(DAY) <= 40);
            // Only what ended well was sent.
            for turn in fake.well.lock().unwrap().drain(..) {
                assert_eq!(seen.ends[&turn], End::Answered);
                let is_over = seen.stopped.contains(&turn) || seen.less.contains(&turn);
                assert!(!is_over, "a stopped turn was sent");
            }
            let pulls = std::mem::take(&mut *fake.pulls.lock().unwrap());
            assert!(
                pulls.is_empty() || std::mem::take(&mut seen.pulls),
                "a pull request nobody allowed"
            );
        }
        // Every answer has its own number: none is there twice.
        let mut said = self.team.said();
        // But for one that only says what was changed.
        said.retain(|text| !text.starts_with("Branch "));
        said.sort();
        let twice = said.windows(2).find(|two| two[0] == two[1]);
        assert!(twice.is_none(), "{twice:?} was posted twice");
        assert!(!said.iter().any(|text| text.contains("sk-live")));
    }

    fn event(self: &Arc<World>) {
        let at = self.roll(3) as usize;
        let fake = self.fake(at);
        match self.roll(20) {
            0..=6 => self.write(),
            7..=10 => self.team.pass(1 + self.roll(60) as i64),
            11 | 12 => self.team.pass(self.roll(3_600) as i64),
            13 if self.roll(4) == 0 => self.team.pass(5 * HOUR),
            14 | 15 => self.trouble(&fake),
            16 | 17 => self.click(&fake),
            _ => {
                fake.tick();
            }
        }
    }
}

fn week(seed: u64) {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj", "Viewer"]);
    let world = Arc::new(World {
        team: team.clone(),
        dice: Mutex::new(Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)),
        fakes: Mutex::default(),
        seen: Mutex::default(),
        count: AtomicI64::new(1),
    });
    let mut fakes: Vec<Arc<Fake>> = PEOPLE.iter().map(|name| Fake::new(&team, name)).collect();
    let weak = |fakes: &[Arc<Fake>]| fakes.iter().map(Arc::downgrade).collect::<Vec<_>>();
    *world.fakes.lock().unwrap() = weak(&fakes);
    for fake in &fakes {
        let its = Arc::downgrade(&world);
        fake.says(move |fake, run| its.upgrade().unwrap().program(fake, run));
        world.choose(fake, 1 + world.roll(3) as usize);
    }
    for _ in 0..250 {
        world.event();
        world.holds();
        if world.roll(25) == 0 {
            let fake = fakes.remove(0);
            fakes.push(fake.restart());
            *world.fakes.lock().unwrap() = weak(&fakes);
        }
    }
    // Everything is right again, and the users have time: nothing is left that waits, and
    // each post that asked an agent had its turn.
    *team.paused.lock().unwrap() = false;
    team.away.lock().unwrap().clear();
    team.conflict(LOGIN, "r_web", &[]);
    for fake in &fakes {
        *fake.no_work.lock().unwrap() = None;
        *fake.refuse_posts.lock().unwrap() = false;
        *fake.no_view.lock().unwrap() = false;
        *fake.linked.lock().unwrap() = true;
        *fake.connected.lock().unwrap() = vec!["web", "api"];
        *fake.ready.lock().unwrap() = Ok(Ready {
            program: "codex".into(),
            label: "Codex".into(),
        });
        fake.says(|_, _| answers("NOTHING TO ADD"));
        if world.with(&fake.me, |seen| seen.level) == 0 {
            world.choose(fake, 1);
        }
        let its = Arc::downgrade(&world);
        fake.says(move |fake, run| {
            its.upgrade().unwrap().check(fake, run);
            answers("NOTHING TO ADD")
        });
    }
    for _ in 0..400 {
        for fake in &fakes {
            fake.tick();
            for waiting in fake.agent()["waiting"].as_array().unwrap() {
                let id = waiting["post"].as_str().unwrap().to_string();
                world.with(&fake.me, |seen| seen.clicked.push(id));
                let path = format!("team/workspaces/{W}/agent/go");
                fake.call("POST", &path, json!({"post": waiting["post"]})).unwrap();
            }
        }
        team.pass(600);
        if fakes.iter().all(|fake| fake.codes().is_empty()) {
            break;
        }
    }
    for fake in &fakes {
        fake.round();
        assert!(fake.codes().is_empty(), "seed {seed}: {:?} wait", fake.codes());
        let open = world.with(&fake.me, |seen| seen.open.clone());
        assert!(open.is_empty(), "seed {seed}: {open:?} was lost by {}", fake.me);
    }
}

#[test]
fn what_must_hold_holds_whatever_happens() {
    let seeds = std::env::var("ARGUS_SEEDS").ok().and_then(|seeds| seeds.parse().ok());
    let first = std::env::var("ARGUS_SEED").ok().and_then(|seed| seed.parse().ok());
    let first: u64 = first.unwrap_or(1);
    for seed in first..first + seeds.unwrap_or(3) {
        let done = std::panic::catch_unwind(|| week(seed));
        assert!(done.is_ok(), "it was the week with the seed {seed}");
    }
}
