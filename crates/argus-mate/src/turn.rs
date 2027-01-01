//! One turn: its folders, its prompt, its run, what becomes of its changes, and its post.
//!
//! What its answer asks for is done by Argus, and only what the level allows when the turn
//! is over: the user can have changed it meanwhile. Changes are sent only after a turn that
//! ended well.

use crate::answer::{self, Known as Folder};
use crate::ending::{self, Ending, Wish};
use crate::host::{
    BlockAsk, CodeAt, Copied, End, Host, Level, NoWork, NotReady, Place, Post, PostRefs, PullAsk, Ran, Ready, Repo,
    Run, Sent, ThereAsk, View, Work, WorkRef, WorkThere,
};
use crate::mate::{posts_after, Inner, AGAIN};
use crate::prompt::{self, Who};
use crate::queue;
use crate::records::{Follow, Kind, Pending, Rights, Settled, State, Talk, Thread, Turn, Waiting, DAY};
use crate::words::{self, Code};
use crate::{OWN, RE_MAX};
use anyhow::{anyhow, Result};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

/// So often, a minute apart, a turn that settles a conflict is tried when it cannot begin.
const SETTLE_TRIES: u32 = 5;
/// So much of the posts is asked of the graph.
const QUESTION_CHARS: usize = 2_000;
/// So many repositories are asked where they know most about a question.
const GRAPHS_MAX: usize = 8;
/// An answer that cannot be posted is given up after so many tries.
const POST_TRIES: u32 = 30;

/// What came of a turn.
#[derive(Default)]
struct Done {
    state: State,
    why: Option<String>,
    tokens: u64,
    files: usize,
    /// The repositories they are in.
    changed: Vec<String>,
    /// It is one of the runs of the hour.
    counts: bool,
    /// What is posted.
    text: Option<String>,
    refs: PostRefs,
    /// The members are told that it ended early, and whether it left changes.
    early: Option<bool>,
    /// The repositories where it left the marks of a conflict: a person has to decide.
    undecided: Vec<String>,
    /// The conversation to keep; `None`: the next turn begins a new one.
    thread: Option<Thread>,
    /// The work its answer announced: the branch and the repositories.
    work: Option<(String, Vec<String>)>,
}

/// Why nothing of a turn ran: its posts wait again.
enum Not {
    Ready(NotReady),
    Now {
        code: Code,
        why: Option<String>,
    },
    /// The user allows less than a moment ago.
    Allowed,
}

/// A turn on its way.
struct Doing<'a> {
    inner: &'a Inner,
    host: &'a dyn Host,
    workspace: &'a str,
    turn: Turn,
    /// The repositories that its earlier turns changed in the same branch.
    before: Vec<String>,
    posts: Vec<Waiting>,
    rights: Rights,
    talk: Talk,
    view: View,
}

/// The copies of a turn. However it ends, the host is told, and without [`Copies::end`]
/// nothing of them is sent.
struct Copies<'a> {
    host: &'a dyn Host,
    turn: &'a str,
    ended: bool,
}

impl Copies<'_> {
    fn end(mut self, message: &str, well: bool) -> Vec<Sent> {
        self.ended = true;
        self.host.end_work(self.turn, message, well)
    }
}

impl Drop for Copies<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.host.end_work(self.turn, "", false);
        }
    }
}

/// Where the code of a turn is.
#[derive(Clone, Copy)]
enum Ground<'a> {
    /// In the folders of this computer: no copies for a turn without a branch.
    Here(Option<&'a Work>),
    There(&'a WorkThere),
}

/// What the program was given and what it gave.
struct Told {
    ran: Ran,
    thread: Option<Thread>,
    /// The repository a turn without a branch looked into.
    repo: Option<String>,
}

impl Inner {
    /// Do a turn that was begun, on the thread of the caller.
    pub fn turn(&self, host: &dyn Host, workspace: &str, id: &str) {
        // Everything new is known to it: it can have waited for its thread.
        let view = host.view(workspace);
        let doing = {
            let mut known = self.known();
            let Some(life) = known.lives.get_mut(workspace) else {
                return;
            };
            if let Some(view) = view {
                life.view = view;
            }
            let posts = life
                .active
                .iter()
                .find(|active| active.turn == id)
                .map(|active| active.posts.clone());
            let (Some(posts), Some(turn)) = (posts, life.turn(id).cloned()) else {
                return;
            };
            let mut before: Vec<String> = Vec::new();
            for old in life
                .turns
                .iter()
                .filter(|old| old.kind == Kind::Work && old.branch == turn.branch)
            {
                let new = old.changed.iter().filter(|repo| !before.contains(repo)).cloned();
                before.extend(new.collect::<Vec<_>>());
            }
            Doing {
                inner: self,
                host,
                workspace,
                turn,
                before,
                posts,
                rights: life.rights.clone(),
                talk: life.talk.clone(),
                view: life.view.clone(),
            }
        };
        let (kind, branch) = (doing.turn.kind, doing.turn.branch.clone());
        let mut doing = doing;
        let done = catch_unwind(AssertUnwindSafe(|| doing.go()));
        let program = doing.turn.program.clone();
        // It was stopped before anything of it ran: its posts do not wait for another try.
        let done = match done {
            Ok(Err(_)) if self.is_stopped(id) => Ok(Ok(Done {
                state: State::Stopped,
                why: Some(words::STOPPED.to_string()),
                early: Some(false),
                ..Done::default()
            })),
            done => done,
        };
        match done {
            Ok(Ok(done)) => self.finish(host, workspace, id, &program, done),
            Ok(Err(Not::Ready(not))) => {
                let pick = doing.rights.pick.clone();
                self.looked(workspace, pick, Some(Err(not)), host.now());
                self.undo(host, workspace, id, |_| {});
            }
            Ok(Err(Not::Allowed)) => self.undo(host, workspace, id, |_| {}),
            Ok(Err(Not::Now { code, why })) => {
                let settles = branch.as_deref().filter(|_| kind == Kind::Settle);
                self.wait(host, workspace, id, settles, code, why);
            }
            Err(_) => {
                eprintln!("argus: a turn of the workspace agent failed");
                let done = Done {
                    state: State::Failed,
                    why: Some(words::no_answer("")),
                    counts: true,
                    early: Some(kind.writes()),
                    ..Done::default()
                };
                self.finish(host, workspace, id, &program, done);
            }
        }
    }

    /// Put the posts of a turn back that could not begin, to be tried again in a while. One
    /// that `settles` a conflict has none: its branch waits.
    fn wait(&self, host: &dyn Host, workspace: &str, id: &str, settles: Option<&str>, code: Code, why: Option<String>) {
        // What only the user can clear away is not looked at every few seconds.
        let is_of_user = code.is_lasting() && !code.is_of_core();
        let wait = if is_of_user { 3 * AGAIN } else { AGAIN };
        let later = host.now() + wait;
        if let Some(branch) = settles {
            let mut known = self.known();
            if let Some(life) = known.lives.get_mut(workspace) {
                let (at, tries) = life.settle_later.entry(branch.to_string()).or_default();
                *at = later;
                *tries += u32::from(code != Code::Next && !code.is_of_core());
                // Something is in the way in the agent's folder. It is for the user then: else
                // everybody would wait for an agent that waits itself.
                if *tries >= SETTLE_TRIES {
                    let repos = life.turn(id).map(|turn| turn.repos.clone()).unwrap_or_default();
                    for repo in repos {
                        let settled = life.talk.settled.entry(queue::settled_key(branch, &repo)).or_default();
                        settled.times = settled.times.max(queue::SETTLES_MAX);
                        settled.at = later;
                    }
                }
            }
        }
        self.undo(host, workspace, id, |waiting| {
            waiting.code = Some(code);
            waiting.why.clone_from(&why);
            waiting.later = later;
        });
    }

    /// Write down how a turn ended, and post its answer.
    fn finish(&self, host: &dyn Host, workspace: &str, id: &str, program: &str, done: Done) {
        let now = host.now();
        // With the branch that was just made.
        let view = done.work.as_ref().and_then(|_| host.view(workspace));
        let ended = {
            let mut known = self.known();
            // The daemon is ending, and so its programs were ended: that is no failure of
            // the turn. It stays as it is, and the next start says that it was cut.
            if known.closed && !matches!(done.state, State::Answered | State::Worked | State::Nothing) {
                return;
            }
            // The workspace was left meanwhile.
            let Some(life) = known.lives.get_mut(workspace) else {
                return;
            };
            let Some(at) = life.active.iter().position(|active| active.turn == id) else {
                return;
            };
            let active = life.active.remove(at);
            if let Some(view) = view {
                life.view = view;
            }
            let read = life.talk.read;
            let Some(turn) = life.turn(id) else { return };
            turn.state = done.state;
            turn.ended = Some(now);
            turn.why = done.why;
            turn.tokens = done.tokens;
            turn.files = done.files;
            turn.changed = done.changed;
            turn.counts &= done.counts;
            turn.program = program.to_string();
            turn.pending = done.text.map(|text| Pending {
                text: answer::cut(&text, answer::POST_CHARS),
                refs: done.refs,
                read,
                ..Pending::default()
            });
            let (kind, repos) = (turn.kind, turn.repos.clone());
            let key = active.branch.clone().unwrap_or_default();
            match done.thread {
                Some(thread) => life.talk.threads.insert(key.clone(), thread),
                None => life.talk.threads.remove(&key),
            };
            // Whoever stops it wants to settle it: the next turn would begin at once.
            let is_over = done.state == State::Stopped && life.rights.level >= Level::Changes;
            for repo in &repos {
                let key = queue::settled_key(&key, repo);
                match kind {
                    Kind::Settle => {
                        let settled = life.talk.settled.entry(key).or_default();
                        *settled = Settled {
                            // One more turn would find the same question and cost as much.
                            times: match is_over || done.undecided.contains(repo) {
                                true => queue::SETTLES_MAX,
                                false => settled.times + 1,
                            },
                            at: now,
                            left: false,
                        };
                    }
                    // Its own work went well in between: they are not in a row any more.
                    Kind::Work if done.state == State::Worked => {
                        life.talk.settled.remove(&key);
                    }
                    _ => {}
                }
            }
            life.talk.settled.retain(|_, settled| now - settled.at < DAY);
            let view = &life.view;
            let is_closed = |id: &str| view.branch(id).is_some_and(|branch| !branch.open);
            life.talk.threads.retain(|id, _| !is_closed(id));
            if let Some((branch, repos)) = done.work {
                go_on(&mut life.talk, id, active.posts, &branch, &repos, now);
            }
            active.turn
        };
        let _ = self.save(host, workspace, &[ended]);
        self.post(host, workspace, id);
        if let Some(changes) = done.early {
            let (branch, there) = {
                let mut known = self.known();
                let turn = known.lives.get_mut(workspace).and_then(|life| life.turn(id));
                let of = |turn: &mut Turn| (turn.branch.clone(), turn.there.as_ref().map(|at| at.member.clone()));
                turn.map(of).unwrap_or_default()
            };
            host.ended_early(workspace, branch.as_deref(), changes, there.as_deref());
        }
    }

    /// Post the answer of a turn. It is kept until it is in the chat: when that fails, or the
    /// daemon ends in the middle, it is tried again.
    pub fn post(&self, host: &dyn Host, workspace: &str, id: &str) {
        let pending = {
            let mut known = self.known();
            let life = known.lives.get_mut(workspace);
            life.and_then(|life| {
                let pending = life.turn(id)?.pending.clone()?;
                // Two at a time would both find that it is not there yet, and post it twice.
                life.posting.insert(id.to_string()).then_some(pending)
            })
        };
        let Some(pending) = pending else { return };
        let tries = pending.tries;
        let posted = catch_unwind(AssertUnwindSafe(|| self.bring(host, workspace, id, pending)));
        let posted = posted.unwrap_or_else(|_| Err(anyhow!("the daemon failed")));
        let later = host.now() + AGAIN;
        {
            let mut known = self.known();
            let Some(life) = known.lives.get_mut(workspace) else {
                return;
            };
            life.posting.remove(id);
            let Some(turn) = life.turn(id) else { return };
            match posted {
                Ok(post) => {
                    turn.post = Some(post);
                    turn.pending = None;
                }
                Err(why) if tries + 1 >= POST_TRIES => {
                    turn.state = State::Failed;
                    turn.why = Some(format!("Its answer could not be posted: {why:#}"));
                    turn.pending = None;
                }
                Err(_) => {
                    if let Some(pending) = &mut turn.pending {
                        pending.later = later;
                    }
                }
            }
        }
        let _ = self.save(host, workspace, &[id.to_string()]);
    }

    /// Put an answer into the chat, or find it there: the daemon can have ended before it
    /// could note that. Gives the id of the post.
    fn bring(&self, host: &dyn Host, workspace: &str, id: &str, pending: Pending) -> Result<String> {
        if pending.tries > 0 {
            // The team keeps a text without the signs that nobody sees.
            let seen = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
            let is_it = |post: &Post| post.mine && post.by_agent && seen(&post.text) == seen(&pending.text);
            let mut posts = posts_after(host, workspace, pending.read)?.into_iter();
            if let Some(post) = posts.find(is_it) {
                return Ok(post.id);
            }
        }
        self.tried(host, workspace, id);
        host.post(workspace, &pending.text, pending.refs)
            .map(|posted| posted.id)
    }

    /// Note that a post is tried, before it is: afterwards nobody could tell whether it went
    /// out.
    fn tried(&self, host: &dyn Host, workspace: &str, id: &str) {
        {
            let mut known = self.known();
            let life = known.lives.get_mut(workspace);
            let Some(turn) = life.and_then(|life| life.turn(id)) else {
                return;
            };
            let Some(pending) = &mut turn.pending else { return };
            pending.tries += 1;
        }
        let _ = self.save(host, workspace, &[id.to_string()]);
    }

    /// What an agent of the board wrote for the team.
    pub fn board_note(&self, host: &dyn Host, project_id: &str, program: &str, note: &str) -> bool {
        let on: Vec<String> = {
            let known = self.known();
            let on = known.lives.iter().filter(|(_, life)| life.is_on());
            on.map(|(id, _)| id.clone()).collect()
        };
        for workspace in on {
            let Some(view) = host.view(&workspace) else { continue };
            let is_of = |repo: &&Repo| repo.is_here() && repo.project_id.as_deref() == Some(project_id);
            if !view.repos.iter().any(|repo| is_of(&repo)) {
                continue;
            }
            let withhold = |text: &str| host.withhold(text);
            let Ok(text) = answer::checked(note, &folders(&view, None), host.home().as_deref(), &withhold) else {
                return false;
            };
            if text.trim().is_empty() {
                return false;
            }
            let refs = PostRefs {
                by: program.to_string(),
                ..PostRefs::default()
            };
            return host.post(&workspace, &text, refs).is_ok();
        }
        false
    }
}

/// The folders of this computer that the others know by the names of their repositories.
fn folders(view: &View, work: Option<&Work>) -> Vec<Folder> {
    let copies = work.iter().flat_map(|work| &work.copies);
    let copies = copies.filter_map(|copy| Some((&view.repo(&copy.repo)?.name, &copy.path)));
    let roots = view
        .repos
        .iter()
        .filter_map(|repo| Some((&repo.name, repo.root.as_ref()?)));
    copies
        .chain(roots)
        .map(|(repo, path)| Folder {
            repo: repo.clone(),
            path: path.clone(),
        })
        .collect()
}

/// The posts of an answer that ended with `Work on:` wait again, now for that work. The
/// conversation goes with them: the agent has read the code for it already.
fn go_on(talk: &mut Talk, turn: &str, posts: Vec<Waiting>, branch: &str, repos: &[String], now: i64) {
    for waiting in posts {
        talk.waiting.push(Waiting {
            branch: Some(branch.to_string()),
            work: Some(Follow {
                turn: turn.to_string(),
                repos: repos.to_vec(),
            }),
            seen: now,
            go: false,
            code: None,
            why: None,
            later: 0,
            ..waiting
        });
    }
    // Claude Code finds a conversation only in the folder where it began. Turns at another
    // computer have the same one, whatever their branch is.
    let moves = |thread: &Thread| thread.program == "codex" || !thread.there.is_empty();
    if talk.threads.get("").is_some_and(moves) {
        if let Some(thread) = talk.threads.remove("") {
            talk.threads.insert(branch.to_string(), thread);
        }
    }
}

impl Doing<'_> {
    fn go(&mut self) -> Result<Done, Not> {
        let ready = self.host.ready(self.rights.pick.as_ref()).map_err(Not::Ready)?;
        self.turn.program.clone_from(&ready.program);
        self.inner.looked(
            self.workspace,
            self.rights.pick.clone(),
            Some(Ok(ready.clone())),
            self.host.now(),
        );
        if self.turn.there.is_some() {
            return self.go_there(&ready);
        }
        let id = self.turn.id.clone();
        let Some(branch) = self.turn.branch.clone() else {
            let told = self.ask(&ready, Ground::Here(None))?;
            return Ok(self.answered(told));
        };
        let begun = self
            .host
            .begin_work(&id, self.workspace, &branch, &self.turn.repos, self.turn.kind.writes());
        let work = match begun {
            Ok(work) => work,
            Err(no) => return self.no_work(no),
        };
        let copies = Copies {
            host: self.host,
            turn: &id,
            ended: false,
        };
        // A conflict that came a moment ago goes first, in a turn of its own. And one that
        // somebody settled a moment ago needs none.
        self.fits(work.copies.iter().any(|copy| !copy.conflict.is_empty()))?;
        let paths = work.copies.iter().map(|copy| copy.path.clone()).collect();
        self.inner.works_in(&id, paths);
        let told = self.ask(&ready, Ground::Here(Some(&work)))?;
        match self.turn.kind.writes() {
            true => Ok(self.worked(told, Some(&work), copies)),
            false => {
                copies.end("", false);
                Ok(self.answered(told))
            }
        }
    }

    /// The same at the member who has the repositories. There is work to begin and to end also
    /// where no branch is: without it no tool answers.
    fn go_there(&self, ready: &Ready) -> Result<Done, Not> {
        let writes = self.turn.kind.writes();
        let ask = ThereAsk {
            branch: self.turn.branch.clone(),
            repos: self.turn.repos.clone(),
            write: writes,
            seconds: self.turn.kind.seconds(),
        };
        let work = match self.host.begin_there(&self.turn.id, self.workspace, &ask) {
            Ok(work) => work,
            Err(no) => return self.no_work(no),
        };
        let copies = Copies {
            host: self.host,
            turn: &self.turn.id,
            ended: false,
        };
        self.fits(work.places.iter().any(|place| !place.conflict.is_empty()))?;
        let told = self.ask(ready, Ground::There(&work))?;
        if writes {
            return Ok(self.worked(told, None, copies));
        }
        copies.end("", false);
        Ok(self.answered(told))
    }

    /// Whether what is in its folders is for a turn of this kind.
    fn fits(&self, has_conflict: bool) -> Result<(), Not> {
        let fits = match self.turn.kind {
            Kind::Talk => true,
            Kind::Work => !has_conflict,
            Kind::Settle => has_conflict,
        };
        // A conflict that is not in its folder any more is no failed try: whoever puts the
        // branch together says in a moment that the changes fit.
        let code = if has_conflict { Code::Conflict } else { Code::Next };
        fits.then_some(()).ok_or_else(|| self.not_now(code))
    }

    /// The folders of the turn cannot be had: its posts wait again, or it is over.
    fn no_work(&self, no: NoWork) -> Result<Done, Not> {
        let code = match no {
            NoWork::Busy => Code::Next,
            NoWork::Held => Code::Held,
            NoWork::Conflict => Code::Conflict,
            NoWork::Closed => Code::Closed,
            NoWork::NotOpen => Code::CoreClosed,
            NoWork::Away => Code::CoreAway,
            NoWork::Old => Code::CoreOld,
            NoWork::Failed(why) => {
                return Ok(Done {
                    state: State::Failed,
                    why: Some(why),
                    early: Some(false),
                    ..Done::default()
                })
            }
            NoWork::Stopped => {
                return Ok(Done {
                    state: State::Stopped,
                    why: Some(words::core_stopped(self.core())),
                    early: Some(false),
                    ..Done::default()
                })
            }
        };
        Err(self.not_now(code))
    }

    /// The name of the member at whose computer it works; empty for this one.
    fn core(&self) -> &str {
        self.turn.there.as_ref().map_or("", |core| core.name.as_str())
    }

    /// The copies cannot be had now: the posts wait again.
    fn not_now(&self, code: Code) -> Not {
        let branch = self.turn.branch.as_deref().and_then(|id| self.view.branch(id));
        let name = branch.map_or("", |branch| branch.name.as_str());
        let (is_there, core) = (self.turn.there.is_some(), self.core());
        let why = match code {
            Code::Held if is_there => words::core_held(name, core),
            Code::Held => words::held(name),
            Code::Conflict => words::conflict(name),
            Code::Closed => words::CLOSED.to_string(),
            Code::CoreClosed => words::core_closed(core),
            Code::CoreAway => words::core_away(core),
            Code::CoreOld => words::core_old(core),
            _ if is_there => words::core_busy(core),
            _ => words::NO_PLACE.to_string(),
        };
        Not::Now { code, why: Some(why) }
    }

    fn place(repo: &Repo) -> Option<Place> {
        Some(Place {
            repo: repo.id.clone(),
            path: repo.root.clone()?,
        })
    }

    /// What is asked, for the graph.
    fn question(&self) -> String {
        let words = self.posts.iter().flat_map(|waiting| waiting.text.split_whitespace());
        // Whom it names is no part of the question.
        let words: Vec<&str> = words.filter(|word| !word.starts_with(['@', '＠'])).collect();
        words.join(" ").chars().take(QUESTION_CHARS).collect()
    }

    /// The repository a turn looks into first, and what its graph knows: the one the posts
    /// name, else the one that knows most about them, else the first. For one with a copy it is
    /// the graph of the copy: that of the user's own folder has another branch and lines that
    /// are not committed, and the turn works on the code of its branch.
    fn knows(&self, copies: &[Copied]) -> (Option<&Repo>, String) {
        let here: Vec<&Repo> = self.view.repos.iter().filter(|repo| repo.is_here()).collect();
        let question = self.question();
        let ask = |repo: &Repo| {
            let copy = copies.iter().find(|copy| copy.repo == repo.id);
            let at = match copy {
                Some(copy) => Some(CodeAt::Copy(&copy.path)),
                None => repo.project_id.as_deref().map(CodeAt::Project),
            };
            at.map_or_else(String::new, |at| self.host.graph(at, &repo.name, &question))
        };
        let in_branch = self.turn.repos.first().and_then(|id| self.view.repo(id));
        let named = || {
            queue::named(&self.view, &question)
                .into_iter()
                .find(|repo| repo.is_here())
        };
        if let Some(repo) = in_branch.or_else(named) {
            return (Some(repo), ask(repo));
        }
        let mut most: Option<(&Repo, String)> = None;
        for repo in here.into_iter().take(GRAPHS_MAX) {
            let text = ask(repo);
            if most.as_ref().is_none_or(|(_, known)| text.len() > known.len()) {
                most = Some((repo, text));
            }
        }
        most.map_or((None, String::new()), |(repo, text)| (Some(repo), text))
    }

    /// The repository a turn at another computer looks into first, and what the graph there
    /// knows: the one the posts name, else the first.
    fn knows_there(&self) -> (Option<&Repo>, String) {
        let question = self.question();
        let its = |repo: &&Repo| self.turn.repos.contains(&repo.id);
        let named = queue::named(&self.view, &question).into_iter().find(its);
        let repo = named.or_else(|| self.turn.repos.first().and_then(|id| self.view.repo(id)));
        let knows = repo.map(|repo| {
            let (turn, repo, name) = (self.turn.id.as_str(), repo.id.as_str(), &repo.name);
            self.host.graph(CodeAt::There { turn, repo }, name, &question)
        });
        (repo, knows.unwrap_or_default())
    }

    /// The empty folder of the turns that change nothing on this computer: the program runs
    /// there, and not in a folder of the user's.
    fn empty_folder(&self) -> std::io::Result<PathBuf> {
        let name: String = self
            .workspace
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let folder = self.host.data_dir().join("talk").join(name);
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// Run the program: once, or again with a new conversation when the old one is gone.
    fn ask(&self, ready: &Ready, ground: Ground) -> Result<Told, Not> {
        let failed = |why: &str| Told {
            ran: Ran {
                end: End::NotStarted,
                why: Some(why.to_string()),
                ..Ran::default()
            },
            thread: None,
            repo: None,
        };
        let kind = self.turn.kind;
        let (work, there) = match ground {
            Ground::Here(work) => (work, None),
            Ground::There(work) => (None, Some(work)),
        };
        let copies: &[Copied] = work.map_or(&[], |work| &work.copies);
        let places = there.map_or(&[][..], |work| &work.places);
        let copied: Vec<Place> = copies
            .iter()
            .map(|copy| Place {
                repo: copy.repo.clone(),
                path: copy.path.clone(),
            })
            .collect();
        let of_copy = |repo: &&Repo| !copies.iter().any(|copy| copy.repo == repo.id);
        // A turn at another computer has nothing of this one.
        let is_read = |repo: &&Repo| there.is_none() && repo.is_here();
        let others = self.view.repos.iter().filter(is_read).filter(of_copy);
        let mut read: Vec<Place> = others.filter_map(Self::place).collect();
        let write = match kind.writes() {
            true => copied,
            false => {
                read.splice(0..0, copied);
                Vec::new()
            }
        };
        let writes_here = kind.writes() && there.is_none();
        let folder = match copies.first() {
            Some(copy) if writes_here => copy.path.clone(),
            None if writes_here => return Ok(failed("The folder of the branch could not be made.")),
            _ => match self.empty_folder() {
                Ok(folder) => folder,
                Err(_) => return Ok(failed("The folder for its run could not be made.")),
            },
        };
        let (repo, graph) = match kind {
            Kind::Settle => (self.turn.repos.first().and_then(|id| self.view.repo(id)), String::new()),
            _ if there.is_some() => self.knows_there(),
            _ => self.knows(copies),
        };
        let text_kind = match kind {
            Kind::Talk => prompt::Kind::Talk,
            Kind::Work => prompt::Kind::Work {
                moved: copies.iter().any(|copy| copy.moved) || places.iter().any(|place| place.moved),
                cut: work.is_some_and(|work| work.cut) || there.is_some_and(|work| work.cut),
            },
            Kind::Settle => prompt::Kind::Settle,
        };
        let conflicts = copies.iter().map(|copy| (&copy.repo, &copy.conflict));
        let conflicts = conflicts.chain(places.iter().map(|place| (&place.repo, &place.conflict)));
        let settle = conflicts.flat_map(|(repo, files)| files.iter().map(|file| (repo.clone(), file.clone())));
        let mut ask = BlockAsk {
            workspace: self.workspace.to_string(),
            since: None,
            answer: self.turn.posts.clone(),
            branch: self.turn.branch.clone(),
            read,
            write,
            settle: settle.collect(),
            there: there.map_or_else(Vec::new, |work| {
                let places = work.places.iter();
                places.map(|place| (work.name.clone(), place.clone())).collect()
            }),
        };
        let core = self.turn.there.as_ref().map_or("", |core| core.member.as_str());
        let who = Who {
            agent: &self.view.agent,
            user: &self.view.user,
        };
        let branch = self.turn.branch.as_deref();
        let mut thread = queue::thread(&self.talk, branch, core, &ready.program, self.host.now());
        let worked = self
            .talk
            .threads
            .get(branch.unwrap_or(""))
            .is_some_and(|thread| thread.worked);
        loop {
            let first = match kind {
                Kind::Talk => !thread.as_ref().is_some_and(|thread| thread.talked),
                Kind::Work => !thread.as_ref().is_some_and(|thread| thread.worked),
                Kind::Settle => true,
            };
            ask.since = thread.as_ref().map(|thread| thread.seq);
            let Some(block) = self.host.block(&ask) else {
                return Ok(failed("The workspace could not be read."));
            };
            // Of several posts the newest that asks others too: one place is enough to be told.
            let others = self.posts.iter().rev().find_map(|post| queue::place(&self.view, post));
            let text = prompt::text(
                text_kind,
                there.is_some(),
                first,
                self.rights.level,
                self.rights.draft,
                who,
                others,
            );
            let text = match there.is_some_and(|work| work.runs) {
                true => prompt::with_commands(&text),
                false => text,
            };
            // It worked here, and that conversation is over.
            let text = match thread.is_none() && kind == Kind::Work && worked {
                true => prompt::once_more(&text),
                false => text,
            };
            let text = match ready.program.as_str() {
                OWN => prompt::for_own(&text),
                _ => text,
            };
            // The last moment at which nothing was sent to anybody.
            if self.inner.is_stopped(&self.turn.id) {
                let mut told = failed("");
                told.ran.end = End::Stopped;
                return Ok(told);
            }
            // To make the folders takes a while, and the user can have allowed less meanwhile.
            let least = if kind.writes() { Level::Changes } else { Level::Answers };
            if self.level_now() < least {
                return Err(Not::Allowed);
            }
            let paths = |places: &[Place]| places.iter().map(|place| place.path.clone()).collect();
            let run = Run {
                turn: self.turn.id.clone(),
                workspace: self.workspace.to_string(),
                pick: self.rights.pick.clone(),
                folder: folder.clone(),
                graph: repo.and_then(|repo| repo.root.clone()).filter(|_| there.is_none()),
                read: paths(&ask.read),
                write: paths(&ask.write),
                there: there.is_some(),
                thread: thread.as_ref().map(|thread| thread.id.clone()),
                prompt: prompt::whole(&text, &graph, &block.text),
                seconds: kind.seconds(),
            };
            let mut hear = |item| {
                self.inner.hear(&self.turn.id, item);
                // The user can have stopped it after the last look and before it ran: then
                // there was nothing to end yet.
                if self.inner.is_stopped(&self.turn.id) {
                    self.host.stop(&self.turn.id);
                }
            };
            let ran = self.host.run(run, &mut hear);
            if ran.thread_lost && thread.is_some() {
                thread = None;
                continue;
            }
            if ran.busy && ran.end == End::NotStarted {
                let why = Some(words::NO_PLACE.to_string());
                return Err(Not::Now { code: Code::Next, why });
            }
            let before = thread.unwrap_or_default();
            // One that failed may fail again for what is in it: the next turn begins anew.
            let id = ran.thread.clone().filter(|_| ran.end != End::Failed);
            let thread = id.map(|id| Thread {
                id,
                program: ready.program.clone(),
                turns: before.turns + 1,
                talked: before.talked || kind == Kind::Talk,
                worked: before.worked || kind == Kind::Work,
                ended: self.host.now(),
                seq: block.seq,
                there: core.to_string(),
                read: ran.tokens.as_ref().map_or(0, |tokens| tokens.input),
            });
            return Ok(Told {
                ran,
                thread,
                repo: repo.map(|repo| repo.id.clone()),
            });
        }
    }

    /// What the user allows now. A workspace that was left, or where the user only watches
    /// by now, allows nothing.
    fn level_now(&self) -> Level {
        let known = self.inner.known();
        let life = known.lives.get(self.workspace).filter(|life| life.is_on());
        life.map_or(Level::Off, |life| life.rights.level)
    }

    /// How a run ended that has no answer.
    fn without_answer(&self, told: &Told, changes: bool) -> Done {
        let ran = &told.ran;
        let stopped = self.inner.is_stopped(&self.turn.id) || self.level_now() == Level::Off;
        let (state, why) = match ran.end {
            _ if stopped => (State::Stopped, words::STOPPED.to_string()),
            End::Stopped => (State::Stopped, words::no_answer(ran.why.as_deref().unwrap_or(""))),
            End::TimedOut => {
                let minutes = self.turn.kind.seconds() / 60;
                let too_long = match self.turn.there {
                    Some(_) => words::too_long_there,
                    None => words::too_long,
                };
                (State::Failed, too_long(minutes, changes))
            }
            _ => (State::Failed, words::no_answer(ran.why.as_deref().unwrap_or(""))),
        };
        Done {
            state,
            why: Some(why),
            tokens: ran.tokens.map_or(0, |tokens| tokens.total()),
            counts: ran.end != End::NotStarted,
            early: Some(changes),
            thread: told.thread.clone(),
            ..Done::default()
        }
    }

    /// Its answer as it may be posted, and what it asks for in its last line. `None`: it
    /// holds something that looks like a key.
    fn read(&self, answer: &str, work: Option<&Work>) -> (Option<String>, Ending) {
        // Before it is cut: the line has to be whole.
        let ending = ending::read(answer);
        let withhold = |text: &str| self.host.withhold(text);
        let folders = folders(&self.view, work);
        let text = answer::checked(answer, &folders, self.host.home().as_deref(), &withhold);
        (text.ok(), ending)
    }

    fn refs(&self) -> PostRefs {
        PostRefs {
            by: self.turn.program.clone(),
            re: self.turn.posts.iter().take(RE_MAX).cloned().collect(),
            branch: self.turn.branch.clone(),
            ..PostRefs::default()
        }
    }

    /// The end of a turn that only read.
    fn answered(&self, told: Told) -> Done {
        let level = self.level_now();
        let answer = told.ran.answer.clone().filter(|_| told.ran.end == End::Answered);
        let Some(answer) = answer.filter(|_| level != Level::Off && !self.inner.is_stopped(&self.turn.id)) else {
            return self.without_answer(&told, false);
        };
        let mut done = Done {
            state: State::Answered,
            tokens: told.ran.tokens.map_or(0, |tokens| tokens.total()),
            counts: true,
            thread: told.thread.clone(),
            refs: self.refs(),
            ..Done::default()
        };
        let (text, ending) = self.read(&answer, None);
        if ending.nothing {
            done.state = State::Nothing;
            return done;
        }
        let mut text = match text {
            Some(text) if !text.trim().is_empty() => text,
            text => {
                done.state = State::Failed;
                done.why = Some(text.map_or_else(|| words::HOLDS_KEY.to_string(), |_| words::no_answer("")));
                done.early = Some(false);
                return done;
            }
        };
        if let Some(Wish::WorkOn { branch, sign, repos }) = ending.wish {
            match self.to_work(level, &branch, sign, repos.as_deref(), told.repo.as_deref()) {
                Ok((work, left_out)) => {
                    done.work = work;
                    if let Some(left_out) = left_out {
                        text = format!("{text}\n\n{left_out}");
                    }
                }
                // The line stands in the chat, so it says there too that nothing follows.
                Err((said, why)) => {
                    text = format!("{text}\n\n{said}");
                    done.why = Some(why.unwrap_or(said));
                }
            }
        }
        done.text = Some(text);
        done
    }

    /// The branch and the repositories of an announced work, and a line about those that are
    /// left out. Nothing at all when the line names no branch. An error is the line for the
    /// chat, and more for the user.
    #[allow(clippy::type_complexity)]
    fn to_work(
        &self,
        level: Level,
        name: &str,
        sign: bool,
        repos: Option<&[String]>,
        looked_into: Option<&str>,
    ) -> Result<(Option<(String, Vec<String>)>, Option<String>), (String, Option<String>)> {
        let same = |one: &str, other: &str| one.to_lowercase() == other.to_lowercase();
        let open = self
            .view
            .branches
            .iter()
            .find(|branch| branch.open && same(&branch.name, name));
        if open.is_none() && !sign {
            return Ok((None, None));
        }
        if level < Level::Changes {
            return Err((words::only_answers(&self.view.user), None));
        }
        let defaults = self.view.repos.iter().filter_map(|repo| repo.default_branch.as_deref());
        if defaults.chain(["main", "master"]).any(|default| same(default, name)) {
            let said = words::NOT_IN_DEFAULT.to_string();
            return Err((said, Some(words::default_branch(name))));
        }
        let of_name = |name: &String| self.view.repos.iter().find(|repo| same(&repo.name, name));
        let asked: Vec<String> = match (repos, open) {
            (Some(names), _) => names.iter().filter_map(of_name).map(|repo| repo.id.clone()).collect(),
            (None, Some(open)) => open.repos.clone(),
            (None, None) => looked_into.into_iter().map(str::to_string).collect(),
        };
        // Those that are here, or those at one other computer: a run has only one place.
        let (ids, _) = queue::grounds(&self.view, &asked);
        let is_left_out = |name: &&String| of_name(name).is_none_or(|repo| !ids.contains(&repo.id));
        let away: Vec<String> = repos.unwrap_or(&[]).iter().filter(is_left_out).cloned().collect();
        if ids.is_empty() {
            let said = match away.is_empty() {
                true => words::NO_REPOSITORY_THERE.to_string(),
                false => words::away(&self.view.user, &away),
            };
            let why = match (queue::why_not_there(&self.view, &asked), away.is_empty()) {
                (Some((_, why)), _) => why,
                (None, true) => words::NO_REPOSITORY.to_string(),
                (None, false) => words::not_connected(&away),
            };
            return Err((said, Some(why)));
        }
        let name = open.map_or_else(|| branch_name(name), |open| Some(open.name.clone()));
        let made = name.map(|name| self.host.make_branch(self.workspace, &name, &ids));
        match made {
            Some(Ok(branch)) => {
                let left_out = (!away.is_empty()).then(|| words::away(&self.view.user, &away));
                Ok((Some((branch, ids)), left_out))
            }
            Some(Err(why)) => Err((words::NO_BRANCH.to_string(), Some(format!("{why:#}")))),
            None => Err((words::NO_BRANCH.to_string(), None)),
        }
    }

    /// The end of a turn that could change files.
    fn worked(&self, told: Told, work: Option<&Work>, copies: Copies) -> Done {
        let level = self.level_now();
        let answer = told.ran.answer.clone().filter(|_| told.ran.end == End::Answered);
        let answer = answer.filter(|_| level != Level::Off && !self.inner.is_stopped(&self.turn.id));
        let Some(answer) = answer else {
            let left = copies.end("", false);
            let changes = left.iter().any(|sent| sent.files > 0);
            return self.without_answer(&told, changes);
        };
        let (text, ending) = self.read(&answer, work);
        // The user can have taken the right to change code back while it ran.
        let well = level >= Level::Changes;
        let sent = copies.end(&self.message(text.as_deref()), well);
        let files: usize = sent
            .iter()
            .filter(|sent| sent.commit.is_some())
            .map(|sent| sent.files)
            .sum();
        // A turn that leaves a conflict to a person, as it may, was not cut short: that the
        // person has it is told in its place.
        let settles = self.turn.kind == Kind::Settle;
        let is_marked = |sent: &Sent| !sent.marked.is_empty();
        let stays = |sent: &&Sent| sent.why.is_some() || (is_marked(sent) && !settles) || (!well && sent.files > 0);
        let undecided = sent.iter().filter(|sent| settles && is_marked(sent));
        let mut done = Done {
            state: match files {
                0 => State::Answered,
                _ => State::Worked,
            },
            tokens: told.ran.tokens.map_or(0, |tokens| tokens.total()),
            files,
            counts: true,
            thread: told.thread.clone(),
            early: sent.iter().any(|sent| stays(&sent)).then_some(true),
            undecided: undecided.map(|sent| sent.repo.clone()).collect(),
            refs: self.refs(),
            ..Done::default()
        };
        done.refs.work = sent
            .iter()
            .filter_map(|sent| {
                Some(WorkRef {
                    repo: sent.repo.clone(),
                    head: sent.commit.clone()?,
                    files: sent.files as u32,
                })
            })
            .collect();
        done.changed = done.refs.work.iter().map(|work| work.repo.clone()).collect();
        let mut why: Vec<String> = Vec::new();
        for sent in &sent {
            let name = self.view.repo(&sent.repo).map_or("", |repo| repo.name.as_str());
            why.extend(sent.why.as_ref().map(|why| format!("{name}: {why}")));
            why.extend(words::marked(name, &sent.marked));
            why.extend(words::not_sent(&sent.left_out).map(|line| format!("{name}: {line}")));
        }
        if text.is_none() {
            why.push(words::HOLDS_KEY.to_string());
        }
        let is_there = self.turn.there.is_some();
        if let (Some(Wish::Pull { title }), Kind::Work, false) = (&ending.wish, self.turn.kind, is_there) {
            self.pull(level, title, text.as_deref(), &mut done, &mut why);
        }
        done.why = Some(why.join(" ")).filter(|why| !why.is_empty());

        let branch = self.turn.branch.as_deref().and_then(|id| self.view.branch(id));
        let name = branch.map_or("", |branch| branch.name.as_str());
        let pulls: Vec<(String, u64)> = done
            .refs
            .pulls
            .iter()
            .map(|(repo, number)| {
                let repo = self.view.repo(repo).map_or("", |repo| repo.name.as_str());
                (repo.to_string(), *number)
            })
            .collect();
        let line = (files > 0 || !pulls.is_empty()).then(|| words::work_line(name, files, &pulls));
        let said = text.filter(|text| !text.trim().is_empty() && !ending.nothing);
        // The line that asks for it stands in the chat, so it says there too that there is none.
        let none = matches!(ending.wish, Some(Wish::Pull { .. })) && pulls.is_empty();
        let said = said.map(|said| match none {
            true if is_there => format!("{said}\n\n{}", words::NO_PULL_THERE),
            true => format!("{said}\n\n{}", words::none_opened(&self.view.user)),
            false => said,
        });
        done.text = match (said, line) {
            (Some(said), Some(line)) => Some(format!("{said}\n\n{line}")),
            (said, line) => said.or(line),
        };
        if done.text.is_none() {
            match ending.nothing {
                true => done.state = State::Nothing,
                false => {
                    done.state = State::Failed;
                    done.why = done.why.or_else(|| Some(words::no_answer("")));
                    done.early = done.early.or(Some(false));
                }
            }
        }
        done
    }

    /// The message of its commits: what the answer begins with, and who wanted it.
    fn message(&self, text: Option<&str>) -> String {
        let branch = self.turn.branch.as_deref().and_then(|id| self.view.branch(id));
        let name = branch.map_or("", |branch| branch.name.as_str());
        let plain = match self.turn.kind {
            Kind::Settle => format!("Fix the conflict in {name}"),
            _ => format!("Changes in {name}"),
        };
        let title = text.and_then(answer::title).unwrap_or(plain);
        let mut names: Vec<String> = Vec::new();
        for asker in &self.turn.asked_by {
            let name = match asker.agent {
                true => format!("{}'s agent", asker.name),
                false => asker.name.clone(),
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let by = format!("{}'s agent ({})", self.view.user, words::program(&self.turn.program));
        let asked = match names.is_empty() {
            true => String::new(),
            false => format!(", asked by {}", words::and(&names)),
        };
        let co_author = words::co_author(&self.turn.program).map_or_else(String::new, |line| format!("\n\n{line}"));
        let message = format!("{title}\n\nMade by {by}{asked}.{co_author}");
        answer::without_mentions(&message)
    }

    /// Open pull requests for what this turn changed. Somebody can also ask for them when the
    /// work is done: then for what its earlier turns changed in this branch. Never for a
    /// repository where only others are at work.
    fn pull(&self, level: Level, title: &str, text: Option<&str>, done: &mut Done, why: &mut Vec<String>) {
        if level < Level::Pulls {
            why.push(words::NO_PULLS.to_string());
            return;
        }
        // What an earlier turn changed at another computer cannot be pushed from this one.
        let is_here = |id: &&String| self.view.repo(id).is_some_and(|repo| repo.is_here());
        let repos = match done.changed.is_empty() {
            true => self.before.iter().filter(is_here).cloned().collect(),
            false => done.changed.clone(),
        };
        let withhold = |text: &str| self.host.withhold(text);
        let title = answer::checked(
            title,
            &folders(&self.view, None),
            self.host.home().as_deref(),
            &withhold,
        );
        let (Ok(title), Some(body), false) = (title, text, repos.is_empty()) else {
            why.extend(repos.is_empty().then(|| words::NOTHING_TO_PULL.to_string()));
            return;
        };
        let pulled = self.host.open_pulls(&PullAsk {
            workspace: self.workspace.to_string(),
            branch: self.turn.branch.clone().unwrap_or_default(),
            repos,
            body: answer::body(body, &title),
            title,
            draft: self.rights.draft,
        });
        done.refs.pulls = pulled.opened;
        for (repo, reason) in pulled.failed {
            let name = self.view.repo(&repo).map_or("", |repo| repo.name.as_str());
            why.push(format!("{name}: {reason}"));
        }
    }
}

/// The name of a new branch from what the agent wrote: small letters and digits, `.`, `_` and
/// `-`, at most 40, with a letter in it. A blank and a `/` become `-`.
fn branch_name(written: &str) -> Option<String> {
    let mut name = String::new();
    for c in written.to_lowercase().chars() {
        let c = match c {
            'a'..='z' | '0'..='9' | '.' | '_' => c,
            '-' | '/' | ' ' => '-',
            _ => continue,
        };
        // No two signs in a row: git refuses `..`, and nobody can read `--`.
        let is_sign = |c: char| !c.is_ascii_alphanumeric();
        if is_sign(c) && name.chars().next_back().is_none_or(is_sign) {
            continue;
        }
        if name.len() < 40 {
            name.push(c);
        }
    }
    let name = name.trim_end_matches(['.', '-', '_']);
    let name = name.strip_suffix(".lock").unwrap_or(name);
    name.contains(|c: char| c.is_ascii_lowercase())
        .then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_branch_gets_a_name_that_git_takes() {
        for (written, name) in [
            ("fix-login", Some("fix-login")),
            ("Fix/Login", Some("fix-login")),
            ("feature/prices..now", Some("feature-prices.now")),
            ("v2.1", Some("v2.1")),
            ("--x", Some("x")),
            ("x.lock", Some("x")),
            ("12", None),
            ("ログイン", None),
            ("", None),
        ] {
            assert_eq!(branch_name(written).as_deref(), name, "{written:?}");
        }
        assert_eq!(branch_name(&"a".repeat(90)).unwrap().len(), 40);
    }
}
