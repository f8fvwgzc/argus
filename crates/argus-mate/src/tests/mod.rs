//! Computers of a team, each with its agent, a chat they share, a clock that only moves when
//! a test moves it, and a program that answers what the test says. No thread is started: a
//! round and its turns run where the test calls them.

mod calls;
mod limits;
mod random;
mod several;
mod starts;
mod there;
mod turns;

use crate::host::*;
use crate::mate::Mate;
use crate::Answer;
use argus_projects::Call;
use argus_providers::{Tokens, Use};
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

pub const W: &str = "w_1";
pub const LOGIN: &str = "b_login";
pub const PRICES: &str = "b_prices";
/// 30 December 2026, 14:00.
pub const START: i64 = 1_798_639_200;

/// What all computers of a workspace see.
pub struct Team {
    now: AtomicI64,
    posts: Mutex<Vec<Post>>,
    told: Mutex<BTreeMap<String, Told>>,
    pub away: Mutex<Vec<String>>,
    people: Vec<&'static str>,
    pub branches: Mutex<Vec<Branch>>,
    pub paused: Mutex<bool>,
}

type Script = Arc<dyn Fn(&Fake, &Run) -> Ran + Send + Sync>;
type Hook = Arc<dyn Fn(&Fake) + Send + Sync>;

/// One computer.
pub struct Fake {
    pub team: Arc<Team>,
    pub me: String,
    pub mate: Mate,
    store: Store,
    dir: TempDir,
    pub joined: AtomicI64,
    pub takes_part: Mutex<bool>,
    /// The repositories that are connected here, and whether anybody looked for them yet.
    pub connected: Mutex<Vec<&'static str>>,
    /// Repositories that are not here: whose computer has them, and whether agents of members
    /// work there.
    pub elsewhere: Mutex<BTreeMap<&'static str, (&'static str, Open)>>,
    pub looked: Mutex<bool>,
    pub ready: Mutex<Result<Ready, NotReady>>,
    script: Mutex<Script>,
    pub runs: Mutex<Vec<Run>>,
    pub asked: Mutex<Vec<BlockAsk>>,
    pub begun: Mutex<Vec<(String, Vec<String>, bool)>>,
    pub begun_there: Mutex<Vec<ThereAsk>>,
    pub no_work: Mutex<Option<NoWork>>,
    /// The changes fit together in its folder, and the branch does not say so yet.
    pub fits: Mutex<bool>,
    /// What the next copies say: commits of others, a turn that was cut.
    pub moved: Mutex<bool>,
    pub cut: Mutex<bool>,
    /// Commands can be run at the other member.
    pub runs_there: Mutex<bool>,
    /// The files a turn that works changes.
    pub files: Mutex<usize>,
    pub ended: Mutex<Vec<(String, bool)>>,
    /// The turns whose copies are not given back yet, and those that were sent.
    pub held: Mutex<Vec<String>>,
    pub well: Mutex<Vec<String>>,
    pub sent: Mutex<Option<Vec<Sent>>>,
    pub pulls: Mutex<Vec<PullAsk>>,
    pub early: Mutex<Vec<(Option<String>, bool)>>,
    /// The member at whose computer the last one of them worked.
    pub early_there: Mutex<Option<String>>,
    pub left: Mutex<Vec<(String, String)>>,
    pub stopped: Mutex<Vec<String>>,
    pub refuse_posts: Mutex<bool>,
    /// The workspace cannot be read right now; so often its posts cannot be read; whether the
    /// program can run cannot be looked at.
    pub no_view: Mutex<bool>,
    pub no_posts: Mutex<u32>,
    pub no_look: Mutex<bool>,
    /// What happens on this computer while a branch is being got ready, and while an answer
    /// is being posted.
    pub at_begin: Mutex<Option<Hook>>,
    pub at_post: Mutex<Option<Hook>>,
    pub linked: Mutex<bool>,
    pub made: Mutex<Vec<(String, Vec<String>)>>,
}

pub fn id_of(name: &str) -> String {
    format!("m_{}", name.to_lowercase())
}

impl Team {
    pub fn new(people: &[&'static str]) -> Arc<Team> {
        let branch = |id: &str, name: &str, repos: &[&str]| Branch {
            id: id.into(),
            name: name.into(),
            open: true,
            repos: repos.iter().map(|repo| format!("r_{repo}")).collect(),
            conflicts: Vec::new(),
        };
        Arc::new(Team {
            now: AtomicI64::new(START),
            posts: Mutex::default(),
            told: Mutex::default(),
            away: Mutex::default(),
            people: people.to_vec(),
            branches: Mutex::new(vec![
                branch(LOGIN, "login", &["web", "api"]),
                branch(PRICES, "prices", &["api"]),
            ]),
            paused: Mutex::default(),
        })
    }

    pub fn now(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    pub fn pass(&self, seconds: i64) {
        self.now.fetch_add(seconds, Ordering::SeqCst);
    }

    pub fn posts(&self) -> Vec<Post> {
        self.posts.lock().unwrap().clone()
    }

    /// The texts of the agents, in their order.
    pub fn said(&self) -> Vec<String> {
        let posts = self.posts();
        posts
            .into_iter()
            .filter(|post| post.by_agent)
            .map(|post| post.text)
            .collect()
    }

    /// Somebody writes. The names in it are read as the team's own crate reads them, as far as
    /// the tests need it.
    pub fn write(&self, name: &str, text: &str) -> Post {
        self.add(name, text, false, None, &[], self.now())
    }

    pub fn add(&self, name: &str, text: &str, by_agent: bool, branch: Option<&str>, re: &[String], at: i64) -> Post {
        let mut posts = self.posts.lock().unwrap();
        let mut agents: Vec<String> = Vec::new();
        let mut words: Vec<&str> = match by_agent {
            true => text.lines().filter_map(|line| line.split_whitespace().next()).collect(),
            false => text.split_whitespace().collect(),
        };
        words.retain(|word| word.starts_with('@'));
        for word in &words {
            let word = word.trim_end_matches([',', '.', ':', '?', '!']);
            let named = self
                .people
                .iter()
                .find(|person| word == format!("@{}-agent", person.to_lowercase()));
            if let Some(person) = named.filter(|person| !by_agent || **person != name) {
                agents.push(id_of(person));
            }
        }
        if by_agent {
            agents.truncate(2);
        }
        let known = self.branches.lock().unwrap();
        let branches = text
            .split_whitespace()
            .filter_map(|word| word.strip_prefix('#'))
            .filter_map(|word| {
                known
                    .iter()
                    .find(|branch| branch.name == word.trim_end_matches(['.', ',']))
            })
            .map(|branch| branch.id.clone())
            .collect();
        let answered = posts
            .iter()
            .filter(|post| re.contains(&post.id))
            .map(|post| post.chain)
            .max();
        let post = Post {
            seq: posts.len() as i64 + 1,
            id: format!("p_{}_{}", name.to_lowercase(), posts.len() + 1),
            at,
            author: id_of(name),
            name: name.into(),
            by_agent,
            mine: false,
            by_viewer: name == "Viewer",
            text: text.into(),
            agents,
            all: !by_agent && words.iter().any(|word| word.starts_with("@agents")),
            branches,
            branch: branch.map(str::to_string),
            re: re.to_vec(),
            chain: if by_agent { answered.unwrap_or(0) + 1 } else { 0 },
        };
        posts.push(post.clone());
        post
    }

    pub fn conflict(&self, branch: &str, repo: &str, files: &[&str]) {
        let mut branches = self.branches.lock().unwrap();
        let branch = branches.iter_mut().find(|known| known.id == branch).unwrap();
        branch.conflicts = match files {
            [] => Vec::new(),
            files => vec![Conflict {
                repo: repo.into(),
                files: files.iter().map(|file| file.to_string()).collect(),
            }],
        };
    }
}

pub fn answers(text: &str) -> Ran {
    Ran {
        end: End::Answered,
        answer: Some(text.into()),
        thread: Some("th_1".into()),
        tokens: Some(Tokens {
            input: 1_000,
            cached: 900,
            output: 50,
            reasoning: 0,
        }),
        ..Ran::default()
    }
}

pub fn ends(end: End, why: &str) -> Ran {
    Ran {
        end,
        why: Some(why.into()),
        thread: Some("th_1".into()),
        ..Ran::default()
    }
}

impl Fake {
    /// The computer of `name`, with its agent off.
    pub fn new(team: &Arc<Team>, name: &str) -> Arc<Fake> {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        Arc::new(Fake {
            team: team.clone(),
            me: name.into(),
            mate: Mate::new(),
            store,
            dir,
            joined: AtomicI64::new(100),
            takes_part: Mutex::new(true),
            connected: Mutex::new(vec!["web", "api"]),
            elsewhere: Mutex::default(),
            looked: Mutex::new(true),
            ready: Mutex::new(Ok(Ready {
                program: "codex".into(),
                label: "Codex".into(),
            })),
            script: Mutex::new(Arc::new(|_, _| answers("The cookie is set in `api src/auth.ts:42`."))),
            runs: Mutex::default(),
            asked: Mutex::default(),
            begun: Mutex::default(),
            begun_there: Mutex::default(),
            no_work: Mutex::default(),
            fits: Mutex::default(),
            moved: Mutex::default(),
            cut: Mutex::default(),
            runs_there: Mutex::default(),
            files: Mutex::new(2),
            ended: Mutex::default(),
            held: Mutex::default(),
            well: Mutex::default(),
            sent: Mutex::default(),
            pulls: Mutex::default(),
            early: Mutex::default(),
            early_there: Mutex::default(),
            left: Mutex::default(),
            stopped: Mutex::default(),
            refuse_posts: Mutex::default(),
            no_view: Mutex::default(),
            no_posts: Mutex::default(),
            no_look: Mutex::default(),
            at_begin: Mutex::default(),
            at_post: Mutex::default(),
            linked: Mutex::new(true),
            made: Mutex::default(),
        })
    }

    /// One whose user chose `level`.
    pub fn at(team: &Arc<Team>, name: &str, level: &str) -> Arc<Fake> {
        let fake = Fake::new(team, name);
        fake.choose(json!({"level": level}));
        fake.round();
        fake
    }

    /// What the program answers from now on.
    pub fn says(&self, script: impl Fn(&Fake, &Run) -> Ran + Send + Sync + 'static) {
        *self.script.lock().unwrap() = Arc::new(script);
    }

    /// One round of the worker, with all it starts.
    pub fn tick(&self) -> usize {
        let jobs = self.mate.inner.tick(self);
        let count = jobs.len();
        for job in jobs {
            self.mate.inner.run(self, job);
        }
        count
    }

    /// Rounds until nothing is left to do now.
    pub fn round(&self) {
        for _ in 0..50 {
            if self.tick() == 0 {
                return;
            }
        }
        panic!("it does not come to an end");
    }

    pub fn call(self: &Arc<Fake>, method: &str, path: &str, body: Value) -> anyhow::Result<Answer> {
        let host: Arc<dyn Host> = self.clone();
        let call = Call {
            method,
            path,
            query: "",
            body: &body,
            local: true,
        };
        self.mate.handle(&host, &call)
    }

    pub fn choose(self: &Arc<Fake>, body: Value) {
        let path = format!("team/workspaces/{W}/agent");
        assert_eq!(self.call("POST", &path, body).unwrap(), Answer::Workspace(W.into()));
    }

    pub fn agent(&self) -> Value {
        self.mate.agent_json(self, W)
    }

    /// The code of each post that waits.
    pub fn codes(&self) -> Vec<String> {
        let agent = self.agent();
        let waiting = agent["waiting"].as_array().unwrap();
        waiting
            .iter()
            .map(|waiting| waiting["code"].as_str().unwrap().to_string())
            .collect()
    }

    pub fn turns(self: &Arc<Fake>) -> Vec<Value> {
        let path = format!("team/workspaces/{W}/agent/turns");
        let Answer::Json(turns) = self.call("GET", &path, Value::Null).unwrap() else {
            panic!("no turns");
        };
        turns["turns"].as_array().unwrap().clone()
    }

    pub fn runs(&self) -> Vec<Run> {
        self.runs.lock().unwrap().clone()
    }

    pub fn last(&self) -> Run {
        self.runs().pop().expect("nothing ran")
    }

    pub fn is_told(&self) -> Told {
        self.team
            .told
            .lock()
            .unwrap()
            .get(&id_of(&self.me))
            .cloned()
            .expect("nothing was told")
    }

    /// The same computer after its daemon was started again.
    pub fn restart(self: Arc<Fake>) -> Arc<Fake> {
        let mut fake = Arc::into_inner(self).expect("somebody still holds it");
        fake.mate = Mate::new();
        fake.runs = Mutex::default();
        fake.early = Mutex::default();
        Arc::new(fake)
    }

    fn root(&self, repo: &str) -> PathBuf {
        self.dir.path().join("code").join(repo)
    }

    pub fn copy(&self, repo: &str, branch: &str) -> PathBuf {
        self.dir.path().join("copies").join(repo).join(branch)
    }

    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
}

impl Host for Fake {
    fn store(&self) -> &dyn GraphStore {
        &self.store
    }

    fn data_dir(&self) -> PathBuf {
        self.data()
    }

    fn now(&self) -> i64 {
        self.team.now()
    }

    fn offset(&self, _unix: i64) -> i64 {
        0
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.dir.path().to_path_buf())
    }

    fn is_linked(&self) -> bool {
        self.mate.counts();
        *self.linked.lock().unwrap()
    }

    fn spaces(&self) -> Vec<Space> {
        vec![Space {
            id: W.into(),
            created_at: self.joined.load(Ordering::SeqCst),
            last_seq: self.team.posts().len() as i64,
            takes_part: *self.takes_part.lock().unwrap(),
            paused: *self.team.paused.lock().unwrap(),
        }]
    }

    fn view(&self, workspace: &str) -> Option<View> {
        // A host may ask back: no lock of the mate is held here.
        self.mate.counts();
        if workspace != W || *self.no_view.lock().unwrap() {
            return None;
        }
        let looked = *self.looked.lock().unwrap();
        let connected = self.connected.lock().unwrap().clone().into_iter().filter(|_| looked);
        let connected: Vec<&str> = connected.collect();
        let told = self.team.told.lock().unwrap().clone();
        let away = self.team.away.lock().unwrap().clone();
        let repos = ["web", "api", "deploy"].map(|name| {
            let is_here = connected.contains(&name);
            Repo {
                id: format!("r_{name}"),
                name: name.into(),
                project_id: is_here.then(|| format!("prj_{name}")),
                root: is_here.then(|| self.root(name)),
                default_branch: Some("main".into()),
                elsewhere: self.elsewhere.lock().unwrap().get(name).map(|(of, state)| Elsewhere {
                    member: id_of(of),
                    name: of.to_string(),
                    state: *state,
                }),
            }
        });
        let members = self.team.people.iter().map(|name| Member {
            id: id_of(name),
            name: name.to_string(),
            agent: format!("{}-agent", name.to_lowercase()),
            online: !away.contains(&name.to_string()),
            told: told.get(&id_of(name)).cloned(),
        });
        Some(View {
            name: "cart-demo".into(),
            me: id_of(&self.me),
            user: self.me.clone(),
            agent: format!("{}-agent", self.me.to_lowercase()),
            looked,
            repos: repos.to_vec(),
            branches: self.team.branches.lock().unwrap().clone(),
            members: members.collect(),
        })
    }

    fn posts(&self, _workspace: &str, after: i64) -> anyhow::Result<Vec<Post>> {
        self.mate.counts();
        let mut failing = self.no_posts.lock().unwrap();
        if *failing > 0 {
            *failing -= 1;
            anyhow::bail!("the database is busy");
        }
        let posts = self.team.posts().into_iter().filter(|post| post.seq > after);
        // In parts, as the team's own crate gives them.
        let posts = posts.take(3).map(|post| Post {
            mine: post.author == id_of(&self.me),
            ..post
        });
        Ok(posts.collect())
    }

    fn told(&self, _workspace: &str, told: Told) {
        self.mate.counts();
        self.team.told.lock().unwrap().insert(id_of(&self.me), told);
    }

    fn ready(&self, _pick: Option<&Use>) -> Result<Ready, NotReady> {
        self.mate.counts();
        let fails = *self.no_look.lock().unwrap();
        assert!(!fails, "a mistake in the host");
        self.ready.lock().unwrap().clone()
    }

    fn block(&self, ask: &BlockAsk) -> Option<Block> {
        self.mate.counts();
        self.asked.lock().unwrap().push(ask.clone());
        let posts = self.team.posts();
        let mut text = "<team-WORD>\nPosts, oldest first:\n".to_string();
        for post in &posts {
            let is_asked = ask.answer.contains(&post.id);
            if !is_asked && post.seq <= ask.since.unwrap_or(0) {
                continue;
            }
            let mark = if is_asked { ">>" } else { "-" };
            text.push_str(&format!("{mark} {}: {}\n", post.name, post.text));
        }
        text.push_str("</team-WORD>");
        Some(Block {
            text,
            seq: posts.len() as i64,
        })
    }

    fn graph(&self, at: CodeAt, _: &str, question: &str) -> String {
        self.mate.counts();
        let cookie = question.contains("cookie");
        match at {
            CodeAt::Project("prj_api") if cookie => "[Argus]\nset_cookie in src/auth.ts:42 is called by login.".into(),
            CodeAt::Copy(folder) if cookie => format!("[Argus]\nset_cookie in the copy {}.", folder.display()),
            CodeAt::There { turn, repo } if cookie => {
                format!("[Argus]\nset_cookie of {repo} at the other one, for {turn}.")
            }
            _ => String::new(),
        }
    }

    fn run(&self, run: Run, hear: &mut dyn FnMut(Value)) -> Ran {
        self.mate.counts();
        self.runs.lock().unwrap().push(run.clone());
        hear(json!({"seq": 1, "kind": "run", "status": "running"}));
        let script = self.script.lock().unwrap().clone();
        let ran = script(self, &run);
        hear(json!({"seq": 1, "kind": "run", "status": "done"}));
        ran
    }

    fn stop(&self, turn: &str) {
        self.mate.counts();
        self.stopped.lock().unwrap().push(turn.into());
    }

    fn make_branch(&self, _workspace: &str, name: &str, repos: &[String]) -> anyhow::Result<String> {
        self.mate.counts();
        self.made.lock().unwrap().push((name.into(), repos.to_vec()));
        let mut branches = self.team.branches.lock().unwrap();
        if let Some(branch) = branches.iter_mut().find(|branch| branch.name == name) {
            anyhow::ensure!(branch.open, "Reopen it or take another name.");
            for repo in repos {
                if !branch.repos.contains(repo) {
                    branch.repos.push(repo.clone());
                }
            }
            return Ok(branch.id.clone());
        }
        let id = format!("b_{name}");
        branches.push(Branch {
            id: id.clone(),
            name: name.into(),
            open: true,
            repos: repos.to_vec(),
            conflicts: Vec::new(),
        });
        Ok(id)
    }

    fn begin_work(
        &self,
        turn: &str,
        _workspace: &str,
        branch: &str,
        repos: &[String],
        write: bool,
    ) -> Result<Work, NoWork> {
        self.mate.counts();
        self.begun.lock().unwrap().push((branch.into(), repos.to_vec(), write));
        let hook = self.at_begin.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self);
        }
        if let Some(no) = self.no_work.lock().unwrap().clone() {
            return Err(no);
        }
        let branches = self.team.branches.lock().unwrap();
        let known = branches.iter().find(|known| known.id == branch).unwrap();
        let copies = repos.iter().map(|repo| {
            let name = repo.trim_start_matches("r_");
            let conflict = known.conflicts.iter().find(|conflict| conflict.repo == *repo);
            Copied {
                repo: repo.clone(),
                path: self.copy(name, &known.name),
                moved: *self.moved.lock().unwrap(),
                conflict: match (conflict, *self.fits.lock().unwrap()) {
                    (Some(conflict), false) => conflict.files.clone(),
                    _ => Vec::new(),
                },
            }
        });
        self.held.lock().unwrap().push(turn.into());
        Ok(Work {
            copies: copies.collect(),
            cut: *self.cut.lock().unwrap(),
        })
    }

    fn begin_there(&self, turn: &str, _workspace: &str, ask: &ThereAsk) -> Result<WorkThere, NoWork> {
        self.mate.counts();
        self.begun_there.lock().unwrap().push(ask.clone());
        let branch = ask.branch.clone().unwrap_or_default();
        self.begun
            .lock()
            .unwrap()
            .push((branch.clone(), ask.repos.clone(), ask.write));
        if let Some(no) = self.no_work.lock().unwrap().clone() {
            return Err(no);
        }
        let branches = self.team.branches.lock().unwrap();
        let known = branches.iter().find(|known| known.id == branch);
        let conflicts = known.map_or(&[][..], |known| &known.conflicts);
        let places = ask.repos.iter().map(|repo| {
            let conflict = conflicts.iter().find(|conflict| conflict.repo == *repo);
            PlaceThere {
                repo: repo.clone(),
                write: ask.write,
                at: known.map_or("main at 1a2b3c4".into(), |known| format!("#{}", known.name)),
                moved: *self.moved.lock().unwrap(),
                conflict: conflict.map_or_else(Vec::new, |conflict| conflict.files.clone()),
            }
        });
        self.held.lock().unwrap().push(turn.into());
        let name = ask.repos.first().and_then(|repo| {
            let elsewhere = self.elsewhere.lock().unwrap();
            elsewhere
                .get(repo.trim_start_matches("r_"))
                .map(|(of, _)| of.to_string())
        });
        Ok(WorkThere {
            name: name.unwrap_or_default(),
            places: places.collect(),
            cut: *self.cut.lock().unwrap(),
            runs: *self.runs_there.lock().unwrap(),
        })
    }

    fn end_work(&self, turn: &str, message: &str, well: bool) -> Vec<Sent> {
        self.mate.counts();
        let mut held = self.held.lock().unwrap();
        let at = held.iter().position(|held| held == turn);
        held.remove(at.expect("the copies are given back once"));
        drop(held);
        if well {
            self.well.lock().unwrap().push(turn.into());
        }
        self.ended.lock().unwrap().push((message.into(), well));
        if let Some(sent) = self.sent.lock().unwrap().clone() {
            return sent;
        }
        let (branch, repos, write) = self.begun.lock().unwrap().last().cloned().unwrap();
        let files = if write { *self.files.lock().unwrap() } else { 0 };
        if well {
            let mut branches = self.team.branches.lock().unwrap();
            branches
                .iter_mut()
                .find(|known| known.id == branch)
                .unwrap()
                .conflicts
                .clear();
        }
        let first = repos.first().map(|repo| Sent {
            repo: repo.clone(),
            commit: (well && files > 0).then(|| "4f1c2d3e4f1c2d3e4f1c2d3e4f1c2d3e4f1c2d3e".to_string()),
            files,
            ..Sent::default()
        });
        first.into_iter().collect()
    }

    fn open_pulls(&self, ask: &PullAsk) -> Pulled {
        self.mate.counts();
        self.pulls.lock().unwrap().push(ask.clone());
        Pulled {
            opened: ask.repos.iter().map(|repo| (repo.clone(), 12)).collect(),
            failed: Vec::new(),
        }
    }

    fn post(&self, _workspace: &str, text: &str, refs: PostRefs) -> anyhow::Result<Posted> {
        self.mate.counts();
        let hook = self.at_post.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self);
        }
        anyhow::ensure!(!*self.refuse_posts.lock().unwrap(), "The team link is off.");
        let post = self
            .team
            .add(&self.me, text, true, refs.branch.as_deref(), &refs.re, self.team.now());
        Ok(Posted {
            seq: post.seq,
            id: post.id,
        })
    }

    fn ended_early(&self, _workspace: &str, branch: Option<&str>, changes: bool, there: Option<&str>) {
        self.mate.counts();
        *self.early_there.lock().unwrap() = there.map(str::to_string);
        self.early.lock().unwrap().push((branch.map(str::to_string), changes));
    }

    fn leave_conflict(&self, _workspace: &str, branch: &str, repo: &str) {
        self.mate.counts();
        self.left.lock().unwrap().push((branch.into(), repo.into()));
    }

    fn withhold(&self, text: &str) -> String {
        text.replace("sk-live-", "<value not shown>")
    }
}
