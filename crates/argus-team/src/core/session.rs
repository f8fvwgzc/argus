//! What the agent of a member has here from the begin of a turn to its end, and the three calls
//! with which it works: `begin`, `call` and `end`.
//!
//! Each call is a stream of its own, on a thread of its own, and asks anew whether that member
//! may work here ([`Inner::may_work_here`]). A guest names a repository, a branch, a key and a
//! tool, and never a folder: which one is meant is what its session says.

use super::{refusal, Reading, Refused};
use crate::host::{CommandHere, Host};
use crate::lanes::{calls::clean_message, NoWork, Sent, Work};
use crate::proto::{CoreAnswer, CoreAsk, Msg, WirePlace, WireSent};
use crate::repos::is_repo_id;
use crate::rule::{Guest, Whose};
use crate::team::{complain_of, lock, Inner};
use crate::text::{clean_line, random_hex};
use crate::{repo, Fingerprint, Stream};
use argus_projects::hands::{Hands, Numbers, FAILED};
use argus_projects::ProjectInfo;
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Sessions of all members together. One member has one that reads and one that works.
const TOGETHER: usize = 8;
/// Calls of one session that run at a time, and all of them.
pub(crate) const AT_ONCE: u32 = 4;
const CALLS: u32 = 3_000;
/// What one session may write: bytes and files.
const BYTES: u64 = 50 * 1024 * 1024;
const FILES: u32 = 2_000;
/// The room on the disk without which nothing is begun.
pub(super) const ROOM: u64 = 2 * 1024 * 1024 * 1024;
/// Bytes of the arguments of a call, of its answer, and of the message of an end.
pub(crate) const ARGS_MAX: u64 = 4 * 1024 * 1024;
pub(crate) const TEXT_MAX: usize = 2 * 1024 * 1024;
const MESSAGE_MAX: u64 = 256 * 1024;
/// What is read of too long arguments, so that whoever sends them gets to hear why.
const DRAINED: u64 = 16 * 1024 * 1024;
/// An end is answered again with the same words for so long.
const REMEMBERED: Duration = Duration::from_secs(600);
/// Sessions that are over and are kept for that, of one member.
const OVER_MAX: usize = 32;
/// So long an end waits for the calls that still run.
const LAST_CALLS: Duration = Duration::from_secs(60);

/// The tools that change something.
const WRITES: [&str; 4] = ["write_file", "edit_file", "delete_file", "move_file"];
/// The tool that runs a command, where the user of this computer lets the agents of members do so.
pub(crate) const RUN: &str = "run_command";
/// Commands of all members together that run at a time. Another one waits for so long.
const COMMANDS: usize = 2;
const COMMAND_WAITS: Duration = Duration::from_secs(300);
/// Characters of a command in the list for the user here.
const COMMAND_CHARS: usize = 200;
/// What one user's agent remembers is not for another one.
const MEMORY: [&str; 2] = ["recall_memory", "retain_memory"];

/// The tools in one folder. In the tests something small stands for them.
pub(crate) trait Tools: Send + Sync {
    fn call(&self, tool: &str, args: &Value, mask: &dyn Fn(&str, &str) -> String) -> Result<String, String>;
    fn numbers(&self) -> Numbers;
    /// Look for the files that something else than these tools made, such as a command.
    fn notice(&self) {}
}

impl Tools for Hands {
    fn call(&self, tool: &str, args: &Value, mask: &dyn Fn(&str, &str) -> String) -> Result<String, String> {
        Hands::call(self, tool, args, mask)
    }

    fn numbers(&self) -> Numbers {
        Hands::numbers(self)
    }

    fn notice(&self) {
        // What it does not find now it finds after the next command, and the commit at the end
        // looks for itself.
        let _ = Hands::notice(self);
    }
}

/// A command that runs, or waits for its place.
struct Command {
    line: String,
    stop: AtomicBool,
}

/// A repository a session has.
pub(crate) struct PlaceHere {
    pub rid: String,
    project: ProjectInfo,
    folder: PathBuf,
    tools: Box<dyn Tools>,
}

/// Where a session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Its folders are made.
    Making,
    Open,
    Ending,
    Ended,
}

struct Now {
    stage: Stage,
    /// Why it was ended by somebody else than its own agent.
    over: Option<&'static str>,
    used: Instant,
    /// Since when its member is not connected.
    lost: Option<Instant>,
    running: u32,
    commands: Vec<Arc<Command>>,
    places: Vec<Arc<PlaceHere>>,
    /// The copies of the branch and the folders to read in. They are free when this is dropped.
    work: Option<Work>,
    reading: Vec<Reading>,
    begun: CoreAnswer,
    sent: Vec<WireSent>,
    ended: Option<Instant>,
}

pub(crate) struct Session {
    /// For the lists people see and the click that ends it. The key is told to nobody but its
    /// member.
    pub id: String,
    pub key: String,
    boot: String,
    turn: String,
    pub workspace: String,
    /// The life of the workspace it belongs to.
    life: String,
    pub member: Fingerprint,
    pub lid: Option<String>,
    /// Repository, and the project that stood for it as the session began.
    pub repos: Vec<(String, String)>,
    pub write: bool,
    /// Unix seconds.
    pub since: i64,
    began: Instant,
    calls: AtomicU32,
    pub files: AtomicU32,
    bytes: AtomicU64,
    now: Mutex<Now>,
    changed: Condvar,
}

/// Said where commands are not allowed, or not any more.
const NO_COMMAND: &str = "No command can be run on this computer: its person has not allowed it. Say in your answer \
                          what to run.";

/// A command in the list of its session, as long as it runs.
struct Listed<'a>(&'a Session, &'a Arc<Command>);

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.0.now().commands.retain(|one| !Arc::ptr_eq(one, self.1));
    }
}

/// One of the places for commands.
struct CommandPlace<'a>(&'a AtomicUsize);

impl Drop for CommandPlace<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

/// One call that runs.
struct Running<'a>(&'a Session);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut now = self.0.now();
        now.running -= 1;
        now.used = Instant::now();
        drop(now);
        self.0.changed.notify_all();
    }
}

impl Session {
    fn now(&self) -> MutexGuard<'_, Now> {
        lock(&self.now)
    }

    /// Whether it still has something here.
    pub(crate) fn is_live(&self) -> bool {
        self.now().stage != Stage::Ended
    }

    /// Whether its agent works on, as far as anybody knows.
    pub(crate) fn is_at_work(&self) -> bool {
        let now = self.now();
        now.over.is_none() && matches!(now.stage, Stage::Making | Stage::Open)
    }

    pub(super) fn life(&self) -> &str {
        &self.life
    }

    /// Why somebody else than its agent ended it.
    pub(super) fn over(&self) -> Option<&'static str> {
        self.now().over
    }

    /// The command that it runs, for the user here.
    pub(super) fn command(&self) -> Option<String> {
        self.now().commands.first().map(|one| one.line.clone())
    }

    /// The user here does not allow them any more.
    pub(super) fn stop_commands(&self) {
        self.now().commands.iter().for_each(|one| one.stop.store(true, SeqCst));
    }

    /// Ended long ago.
    pub(super) fn is_forgotten(&self) -> bool {
        self.now().ended.is_some_and(|at| at.elapsed() >= REMEMBERED)
    }

    /// Wait until it is not in the stage `stage` any more, `most` at the longest.
    fn wait_while(&self, stage: Stage, most: Duration) -> Stage {
        let until = Instant::now() + most;
        let mut now = self.now();
        while now.stage == stage {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            now = match self.changed.wait_timeout(now, left) {
                Ok((now, _)) => now,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        now.stage
    }

    /// Everything it holds is let go of, and nothing in its folders is touched: for a program that
    /// is about to end. The next turn there hears that this one was cut.
    pub(super) fn let_go(&self) {
        let mut now = self.now();
        now.over = now.over.or(Some("over"));
        now.commands.iter().for_each(|one| one.stop.store(true, SeqCst));
        let (work, reading) = (now.work.take(), std::mem::take(&mut now.reading));
        now.places.clear();
        drop(now);
        drop((work, reading));
    }

    /// Why it has to end now, though nothing about the workspace changed.
    pub(super) fn is_too_old(&self, connected: bool, pace: &crate::team::Pace) -> bool {
        let mut now = self.now();
        match connected {
            true => now.lost = None,
            false => drop(now.lost.get_or_insert_with(Instant::now)),
        }
        now.lost.is_some_and(|at| at.elapsed() >= pace.guest_lost)
            || now.running == 0 && now.used.elapsed() >= pace.guest_idle
            || self.began.elapsed() >= pace.guest_most
    }
}

fn is_word(text: &str, most: usize) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.');
    (1..=most).contains(&text.len()) && text.bytes().all(plain)
}

/// What a begin that nobody can answer yet says.
fn no_work(why: NoWork) -> Refused {
    match why {
        NoWork::Busy => refusal("busy"),
        NoWork::Held => refusal("held"),
        NoWork::Conflict => refusal("conflict"),
        NoWork::Closed => refusal("closed"),
        NoWork::Failed(text) => Refused { why: "failed", text },
    }
}

fn failed(error: anyhow::Error) -> Refused {
    Refused {
        why: "failed",
        text: format!("{error:#}"),
    }
}

/// `text` without the folders of this computer: a member is told a repository and a path in it.
fn without_folders(text: &str, data_dir: &Path, project: Option<&ProjectInfo>, folder: Option<&Path>) -> String {
    let mut out = text.to_string();
    let mut hide = |dir: &Path| {
        let real = dir.canonicalize().ok();
        for dir in [Some(dir), real.as_deref()].into_iter().flatten() {
            let Some(dir) = dir.to_str().filter(|dir| dir.len() > 1) else {
                continue;
            };
            out = out.replace(&format!("{dir}/"), "").replace(dir, ".");
        }
    };
    folder.into_iter().for_each(&mut hide);
    project.into_iter().for_each(|project| hide(&project.root));
    hide(data_dir);
    if let Some(home) = std::env::var_os("HOME") {
        hide(Path::new(&home));
    }
    out
}

/// The first `most` bytes of `text`, and a line that says so.
fn cut_to(mut text: String, most: usize) -> String {
    if text.len() > most {
        let end = (0..=most).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0);
        text.truncate(end);
        text.push_str("\n(The rest is left out. Ask for a smaller part.)");
    }
    text
}

impl Inner {
    /// Answer a stream that began with [`CoreAsk`].
    pub(crate) fn serve_core(self: &Arc<Self>, host: &Arc<dyn Host>, from: Fingerprint, ask: CoreAsk, stream: Stream) {
        let (inner, host) = (self.clone(), host.clone());
        // Without a thread that answers the stream is dropped, which refuses it.
        let _ = std::thread::Builder::new()
            .name("argus-team-guest".to_string())
            .spawn(move || {
                let Stream { mut reader, mut writer } = stream;
                let most = if ask.what == "end" { MESSAGE_MAX } else { ARGS_MAX };
                let mut sent = Vec::new();
                if (&mut reader).take(most + 1).read_to_end(&mut sent).is_err() {
                    return;
                }
                if sent.len() as u64 > most {
                    let _ = std::io::copy(&mut (&mut reader).take(DRAINED), &mut std::io::sink());
                }
                let is_long = sent.len() as u64 > most;
                let answer = writer.while_working(Some(inner.pace.wait), || match ask.what.as_str() {
                    "begin" => inner.guest_begins(&host, &from, &ask).map(|answer| (answer, None)),
                    "call" if is_long => Err(Refused {
                        why: "full",
                        text: "This is more than one call can take. Do it in smaller parts.".to_string(),
                    }),
                    "call" => {
                        let text = inner.guest_calls(&*host, &from, &ask, &sent);
                        text.map(|text| (CoreAnswer::default(), Some(text)))
                    }
                    "end" => {
                        let message = String::from_utf8_lossy(&sent);
                        inner.guest_ends(&host, &from, &ask, &message).map(|sent| {
                            let answer = CoreAnswer {
                                sent,
                                ..CoreAnswer::default()
                            };
                            (answer, None)
                        })
                    }
                    "leave" => inner
                        .guest_leaves(&host, &from, &ask)
                        .map(|()| (CoreAnswer::default(), None)),
                    _ => Err(refusal("no")),
                });
                let written = match answer {
                    Ok((answer, text)) => {
                        let answer = CoreAnswer { ok: true, ..answer };
                        let text = text.unwrap_or_default();
                        writer
                            .write_frame(&answer)
                            .and_then(|()| writer.write_all(text.as_bytes()))
                    }
                    Err(refused) => writer.write_frame(&CoreAnswer {
                        why: Some(refused.why.to_string()),
                        text: Some(cut_to(refused.text, 8_000)),
                        ..CoreAnswer::default()
                    }),
                };
                if written.is_ok() {
                    let _ = writer.finish();
                }
            });
    }

    fn guest_begins(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        from: &Fingerprint,
        ask: &CoreAsk,
    ) -> Result<CoreAnswer, Refused> {
        let mut rids = ask.rids.clone();
        rids.sort();
        rids.dedup();
        let fits = is_word(&ask.turn, 100)
            && is_word(&ask.boot, 64)
            && (1..=32).contains(&rids.len())
            && rids.len() == ask.rids.len()
            && rids.iter().all(|rid| is_repo_id(rid))
            && ask.lid.as_deref().is_none_or(crate::lanes::is_lane_id)
            // Nothing is written outside of a branch.
            && (ask.lid.is_some() || !ask.write);
        if !fits {
            return Err(refusal("no"));
        }
        let (repos, life) = self.may_begin_here(from, ask)?;
        // Its program was started anew: nobody goes on with these.
        for old in self.sessions_of(from).into_iter().filter(|old| old.boot != ask.boot) {
            let _ = self.finish(host, &old, Some("over"), false, "");
        }
        let session = match self.take_place(host, from, ask, &repos, &life)? {
            Ok(session) => session,
            // The answer to the same question was lost.
            Err(there) => {
                return match there.wait_while(Stage::Making, self.pace.transfer) {
                    Stage::Open => Ok(there.now().begun.clone()),
                    Stage::Making => Err(refusal("busy")),
                    Stage::Ending | Stage::Ended => Err(refusal(there.now().over.unwrap_or("over"))),
                }
            }
        };
        let made = self.make_places(host, &session, ask);
        // It took its time: may the member still work here?
        let made = made.and_then(|made| {
            let still = self.may_work_here(from, &session.workspace, &session.life, &session.repos);
            still.map_err(refusal).map(|()| made)
        });
        let mut now = session.now();
        let over = now.over.map(refusal);
        let answer = match (made, over) {
            (Ok(answer), None) if !self.stop.load(SeqCst) => {
                now.begun = answer.clone();
                now.stage = Stage::Open;
                now.used = Instant::now();
                Ok(answer)
            }
            (Err(refused), None) => Err(refused),
            (_, over) => Err(over.unwrap_or_else(|| refusal("over"))),
        };
        drop(now);
        if let Err(refused) = &answer {
            // Whoever waits for this one hears the same. Nothing was changed in the folders.
            let (work, reading) = {
                let mut now = session.now();
                now.over = now.over.or(Some(refused.why));
                now.places.clear();
                (now.work.take(), std::mem::take(&mut now.reading))
            };
            if let Some(work) = work.filter(|_| !self.stop.load(SeqCst)) {
                self.end_work(host, work, "", false);
            }
            drop(reading);
            // The turn can be tried again.
            lock(&self.core.sessions).remove(&session.key);
            let mut now = session.now();
            now.stage = Stage::Ended;
            now.ended = Some(Instant::now());
            drop(now);
        }
        session.changed.notify_all();
        answer
    }

    /// A session for this turn, or the one it has already.
    #[allow(clippy::type_complexity)]
    pub(crate) fn take_place(
        &self,
        host: &Arc<dyn Host>,
        from: &Fingerprint,
        ask: &CoreAsk,
        repos: &[(String, String)],
        life: &str,
    ) -> Result<Result<Arc<Session>, Arc<Session>>, Refused> {
        if self.stop.load(SeqCst) {
            return Err(refusal("over"));
        }
        // Outside the lock: it asks the disk.
        let has_room = repo::free_bytes(&self.data_dir).is_none_or(|free| free >= self.core.room());
        let mut all = lock(&self.core.sessions);
        let mine = || all.values().filter(|one| one.member == *from);
        let same = mine().find(|one| (&one.turn, &one.boot, &one.workspace) == (&ask.turn, &ask.boot, &ask.w));
        if let Some(same) = same {
            return Ok(Err(same.clone()));
        }
        if mine().any(|one| one.write == ask.write && one.is_live()) {
            return Err(refusal("busy"));
        }
        if all.values().filter(|one| one.is_live()).count() >= TOGETHER {
            return Err(refusal("full"));
        }
        if !has_room {
            return Err(refusal("disk"));
        }
        let mut over: Vec<(Instant, String)> = mine()
            .filter_map(|one| Some((one.now().ended?, one.key.clone())))
            .collect();
        over.sort();
        for (_, key) in over.iter().rev().skip(OVER_MAX) {
            all.remove(key);
        }
        let session = Arc::new(Session {
            id: format!("s_{}", random_hex::<8>()),
            key: random_hex::<16>(),
            boot: ask.boot.clone(),
            turn: ask.turn.clone(),
            workspace: ask.w.clone(),
            life: life.to_string(),
            member: *from,
            lid: ask.lid.clone(),
            repos: repos.to_vec(),
            write: ask.write,
            since: host.now(),
            began: Instant::now(),
            calls: AtomicU32::new(0),
            files: AtomicU32::new(0),
            bytes: AtomicU64::new(0),
            now: Mutex::new(Now {
                stage: Stage::Making,
                over: None,
                used: Instant::now(),
                lost: None,
                running: 0,
                commands: Vec::new(),
                places: Vec::new(),
                work: None,
                reading: Vec::new(),
                begun: CoreAnswer::default(),
                sent: Vec::new(),
                ended: None,
            }),
            changed: Condvar::new(),
        });
        all.insert(session.key.clone(), session.clone());
        Ok(Ok(session))
    }

    /// The folders of a turn. Git works here, for minutes the first time in a large repository.
    fn make_places(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        session: &Session,
        ask: &CoreAsk,
    ) -> Result<CoreAnswer, Refused> {
        let hidden = |refused: Refused| Refused {
            text: without_folders(&refused.text, &self.data_dir, None, None),
            ..refused
        };
        let runs = session.write && self.may_run_here(&session.workspace) && host.runs_commands();
        let mut places = Vec::new();
        let mut told = Vec::new();
        let mut cut = false;
        let add = |project: ProjectInfo, folder: PathBuf, start: Option<&str>, began: &str, told: &WirePlace| {
            let tools = self
                .core
                .tools(&project, &folder, start, began, told.write)
                .map_err(failed)?;
            Ok::<_, Refused>(Arc::new(PlaceHere {
                rid: told.rid.clone(),
                project,
                folder,
                tools,
            }))
        };
        match &session.lid {
            Some(lid) => {
                let guest = Guest::of(&session.member.hex()).ok_or_else(|| refusal("no"))?;
                // In the order they were asked for.
                let work = self.begin_work(
                    host,
                    &session.workspace,
                    lid,
                    &ask.rids,
                    Whose::Guest(guest),
                    session.write,
                );
                let work = work.map_err(no_work).map_err(hidden)?;
                let of_copies: Vec<_> = work.copies.iter().cloned().zip(work.began.clone()).collect();
                cut = work.cut;
                // From here on it is let go of also when something below fails.
                session.now().work = Some(work);
                for (copy, began) in of_copies {
                    let project = self
                        .project_here(&**host, &copy.project_id)
                        .map_err(failed)
                        .map_err(hidden)?;
                    if runs {
                        // A test without the packages says nothing. One that misses some says so.
                        let _ = argus_projects::lane::modules::clone_later(&project, &copy.dir);
                    }
                    let (name, start) = self.lane_of_guest(&session.workspace, lid, &copy.rid);
                    let place = WirePlace {
                        rid: copy.rid,
                        write: session.write,
                        at: format!("#{name}"),
                        moved: copy.moved,
                        conflict: copy.conflict.unwrap_or_default(),
                    };
                    places.push(add(project, copy.dir, start.as_deref(), &began, &place).map_err(hidden)?);
                    told.push(place);
                }
            }
            None => {
                for rid in &ask.rids {
                    let project = session.repos.iter().find(|(one, _)| one == rid);
                    let (_, project) = project.ok_or_else(|| refusal("none"))?;
                    let project = self.project_here(&**host, project).map_err(failed).map_err(hidden)?;
                    let reading = self.core.read_in(&self.data_dir, &project, &session.workspace, rid);
                    let reading = reading.map_err(failed).map_err(hidden)?;
                    let (folder, at) = (reading.folder.clone(), reading.at.clone());
                    session.now().reading.push(reading);
                    let branch = project.default_branch.as_ref().map(|(name, _)| name.clone());
                    let place = WirePlace {
                        rid: rid.clone(),
                        write: false,
                        at: format!("{} at {}", branch.unwrap_or_default(), &at[..7])
                            .trim_start()
                            .to_string(),
                        moved: false,
                        conflict: Vec::new(),
                    };
                    places.push(add(project, folder, None, &at, &place).map_err(hidden)?);
                    told.push(place);
                }
            }
        }
        session.now().places = places;
        Ok(CoreAnswer {
            ok: true,
            key: session.key.clone(),
            on: self.my_name_in(&session.workspace),
            places: told,
            cut,
            runs,
            ..CoreAnswer::default()
        })
    }

    /// The session of `key`, when it is one of `from`. Of every other key the answer is the same.
    fn session_of(&self, from: &Fingerprint, ask: &CoreAsk) -> Result<Arc<Session>, Refused> {
        let all = lock(&self.core.sessions);
        let found = match ask.key.is_empty() {
            false => all.get(&ask.key),
            true if ask.what == "end" => all
                .values()
                .find(|one| (&one.turn, &one.boot) == (&ask.turn, &ask.boot) && one.member == *from),
            true => None,
        };
        let found = found.filter(|one| one.member == *from && one.workspace == ask.w);
        found.cloned().ok_or_else(|| refusal("over"))
    }

    pub(super) fn sessions_of(&self, member: &Fingerprint) -> Vec<Arc<Session>> {
        let all = lock(&self.core.sessions);
        all.values()
            .filter(|one| one.member == *member && one.is_live())
            .cloned()
            .collect()
    }

    /// One tool. No lock is held while it works.
    fn guest_calls(
        self: &Arc<Self>,
        host: &dyn Host,
        from: &Fingerprint,
        ask: &CoreAsk,
        args: &[u8],
    ) -> Result<String, Refused> {
        let session = self.session_of(from, ask)?;
        self.still_may(&session)?;
        let args: Value = match args.is_empty() {
            true => Value::Null,
            false => serde_json::from_slice(args).map_err(|_| Refused {
                why: "failed",
                text: "The arguments of this call cannot be read.".to_string(),
            })?,
        };
        let too_much = |text: &str| Refused {
            why: "full",
            text: text.to_string(),
        };
        let writes = WRITES.contains(&ask.tool.as_str()) || ask.tool == RUN;
        let (place, _running) = {
            let mut now = session.now();
            if now.stage != Stage::Open || now.over.is_some() {
                return Err(refusal(now.over.unwrap_or("over")));
            }
            let place = now.places.iter().find(|place| place.rid == ask.rid).cloned();
            let place = place.ok_or_else(|| refusal("none"))?;
            if now.running >= AT_ONCE {
                return Err(refusal("busy"));
            }
            if writes && !session.write {
                return Err(Refused {
                    why: "failed",
                    text: "This turn only reads. Nothing can be changed.".to_string(),
                });
            }
            if session.calls.load(SeqCst) >= CALLS {
                return Err(too_much(
                    "This turn made too many calls. End it now: nothing more can be done in it.",
                ));
            }
            if writes && (session.bytes.load(SeqCst) >= BYTES || session.files.load(SeqCst) >= FILES) {
                return Err(too_much(
                    "This turn wrote as much as one turn may. End it now: the next one can go on.",
                ));
            }
            session.calls.fetch_add(1, SeqCst);
            now.running += 1;
            now.used = Instant::now();
            (place, Running(&session))
        };
        let mask = |path: &str, text: &str| host.mask(path, text);
        let said = match ask.tool.strip_prefix("graph:") {
            Some(name) if MEMORY.contains(&name) || !is_word(name, 64) => {
                Err("There is no such tool here.".to_string())
            }
            Some(name) => {
                let hide = |text: String| {
                    let text = without_folders(&text, &self.data_dir, Some(&place.project), Some(&place.folder));
                    mask("answer.md", &text)
                };
                host.graph_tool(&place.folder, name, &args).map(hide).map_err(hide)
            }
            None if ask.tool == RUN => {
                let hide = |text: String| {
                    let text = without_folders(&text, &self.data_dir, Some(&place.project), Some(&place.folder));
                    mask("output.txt", &text)
                };
                self.guest_runs(host, &session, &place, &args).map(hide).map_err(hide)
            }
            None => place.tools.call(&ask.tool, &args, &mask),
        };
        if said.as_ref().is_err_and(|why| why == FAILED) {
            complain_of("a tool did not work for a member's agent", &session.id, "");
        }
        let numbers: Vec<Numbers> = {
            let places = session.now().places.clone();
            places.iter().map(|place| place.tools.numbers()).collect()
        };
        session.files.store(numbers.iter().map(|one| one.files).sum(), SeqCst);
        session
            .bytes
            .store(numbers.iter().map(|one| one.bytes_written).sum(), SeqCst);
        // It took its time: may the member still see it?
        self.still_may(&session)?;
        let said = said.map(|text| cut_to(text, TEXT_MAX));
        said.map_err(|text| Refused { why: "failed", text })
    }

    /// A command in the folder of a guest. The daemon puts the walls around it.
    fn guest_runs(
        &self,
        host: &dyn Host,
        session: &Session,
        place: &PlaceHere,
        args: &Value,
    ) -> Result<String, String> {
        let line = args.get("command").and_then(Value::as_str).unwrap_or_default();
        let command = Arc::new(Command {
            line: clean_line(line, COMMAND_CHARS),
            stop: AtomicBool::new(false),
        });
        let folders: Vec<PathBuf> = {
            let mut now = session.now();
            if now.stage != Stage::Open || now.over.is_some() {
                return Err("This turn is over.".to_string());
            }
            now.commands.push(command.clone());
            now.places.iter().map(|place| place.folder.clone()).collect()
        };
        let _listed = Listed(session, &command);
        let _place = self.command_begins(&command.stop)?;
        // Asked when it is its turn: the switch can have gone off while it waited.
        if !self.may_run_here(&session.workspace) {
            return Err(NO_COMMAND.to_string());
        }
        let said = host.run_command(&CommandHere {
            folder: &place.folder,
            write: &folders,
            args,
            stop: &command.stop,
        });
        let places = session.now().places.clone();
        places.iter().for_each(|place| place.tools.notice());
        said
    }

    /// Wait for one of the [`COMMANDS`] places.
    fn command_begins(&self, stop: &AtomicBool) -> Result<CommandPlace<'_>, String> {
        let until = Instant::now() + COMMAND_WAITS;
        let all = &self.core.commands;
        loop {
            if stop.load(SeqCst) || self.stop.load(SeqCst) {
                return Err("The command was stopped before it began.".to_string());
            }
            let now = all.load(SeqCst);
            if now < COMMANDS && all.compare_exchange(now, now + 1, SeqCst, SeqCst).is_ok() {
                return Ok(CommandPlace(all));
            }
            if Instant::now() >= until {
                return Err(
                    "This computer runs commands of other agents now. Go on without it, and say in your \
                            answer what you did not run."
                        .to_string(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The question of each call. A session whose member may not work here any more is over with
    /// it; the next tick takes its things away.
    fn still_may(&self, session: &Session) -> Result<(), Refused> {
        let may = self.may_work_here(&session.member, &session.workspace, &session.life, &session.repos);
        let mut now = session.now();
        if let (Err(why), None) = (may, now.over) {
            now.over = Some(why);
        }
        now.over.map_or(Ok(()), |why| Err(refusal(why)))
    }

    fn guest_ends(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        from: &Fingerprint,
        ask: &CoreAsk,
        message: &str,
    ) -> Result<Vec<WireSent>, Refused> {
        let session = self.session_of(from, ask)?;
        // What was ended well before somebody closed the door stays so.
        if session.is_live() {
            let _ = self.still_may(&session);
        }
        self.finish(host, &session, None, ask.well, message).map_err(refusal)
    }

    /// The agent of `from` does not settle its conflict: it is for the person here now, who has
    /// the folder.
    fn guest_leaves(self: &Arc<Self>, host: &Arc<dyn Host>, from: &Fingerprint, ask: &CoreAsk) -> Result<(), Refused> {
        let lid = ask.lid.as_deref().filter(|lid| crate::lanes::is_lane_id(lid));
        let lid = lid.filter(|_| (1..=32).contains(&ask.rids.len()) && ask.rids.iter().all(|rid| is_repo_id(rid)));
        let lid = lid.ok_or_else(|| refusal("no"))?;
        self.may_begin_here(from, ask)?;
        let guest = Guest::of(&from.hex()).ok_or_else(|| refusal("no"))?;
        for rid in &ask.rids {
            let left = self
                .at(host, &ask.w, lid, rid)
                .and_then(|at| self.left_by_guest(&**host, &at, guest));
            left.map_err(failed).map_err(|refused| Refused {
                text: without_folders(&refused.text, &self.data_dir, None, None),
                ..refused
            })?;
        }
        Ok(())
    }

    /// End a session, or wait for whoever does it now. With `over` somebody else than its agent
    /// ends it, and nothing of it is committed. Again and again the answer is the same.
    pub(super) fn finish(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        session: &Session,
        over: Option<&'static str>,
        well: bool,
        message: &str,
    ) -> Result<Vec<WireSent>, &'static str> {
        loop {
            let mut now = session.now();
            if now.stage != Stage::Ended && now.over.is_none() {
                now.over = over;
            }
            match now.stage {
                // Whoever makes it looks at `over` when it is made.
                Stage::Making | Stage::Ending => {
                    let stage = now.stage;
                    drop(now);
                    if session.wait_while(stage, self.pace.transfer) == stage {
                        return Err("busy");
                    }
                }
                Stage::Ended => return now.over.map_or_else(|| Ok(now.sent.clone()), Err),
                Stage::Open => {
                    now.stage = Stage::Ending;
                    // Nobody reads what they print any more.
                    now.commands.iter().for_each(|one| one.stop.store(true, SeqCst));
                    break;
                }
            }
        }
        // No new call begins now, and what one of these writes belongs to the turn.
        let until = Instant::now() + LAST_CALLS;
        let mut now = session.now();
        while now.running > 0 {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            now = match session.changed.wait_timeout(now, left) {
                Ok((now, _)) => now,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        let is_well = well && now.over.is_none() && now.running == 0;
        let (work, reading) = (now.work.take(), std::mem::take(&mut now.reading));
        drop(now);
        let sent = match work {
            Some(work) if !self.stop.load(SeqCst) => {
                let sent = self.end_work(host, work, &clean_message(message), is_well);
                sent.into_iter().map(|sent| self.told_sent(session, sent)).collect()
            }
            _ => Vec::new(),
        };
        drop(reading);
        let mut now = session.now();
        now.places.clear();
        now.sent = sent;
        now.stage = Stage::Ended;
        now.ended = Some(Instant::now());
        let answer = now.over.map_or_else(|| Ok(now.sent.clone()), Err);
        drop(now);
        session.changed.notify_all();
        answer
    }

    fn told_sent(&self, session: &Session, sent: Sent) -> WireSent {
        let known = {
            let project = session.repos.iter().find(|(rid, _)| *rid == sent.rid);
            project.and_then(|(_, id)| self.known().project(id).cloned())
        };
        let hide = |text: String| without_folders(&text, &self.data_dir, known.as_ref(), None);
        WireSent {
            rid: sent.rid,
            commit: sent.commit,
            files: sent.files,
            left_out: sent
                .left_out
                .into_iter()
                .take(100)
                .map(|(path, why)| (path, hide(why)))
                .collect(),
            marked: sent.marked.into_iter().take(100).collect(),
            why: sent.why.map(hide),
        }
    }

    /// End it because of `why`, on a thread of its own: git works for that. True: it goes on now.
    pub(super) fn end_soon(self: &Arc<Self>, host: &Arc<dyn Host>, session: &Arc<Session>, why: &'static str) {
        {
            let mut now = session.now();
            now.over = now.over.or(Some(why));
            if now.stage != Stage::Open {
                return;
            }
        }
        let ended = Msg::Ended {
            w: session.workspace.clone(),
            turn: session.turn.clone(),
            why: why.to_string(),
        };
        let _ = self.link.send(&session.member, &ended);
        let (inner, host, one) = (self.clone(), host.clone(), session.clone());
        // Without a thread the next tick tries it again.
        let _ = std::thread::Builder::new()
            .name("argus-team-guest-end".to_string())
            .spawn(move || drop(inner.finish(&host, &one, Some(why), false, "")));
    }

    /// Name and start of a branch.
    fn lane_of_guest(&self, workspace: &str, lid: &str, rid: &str) -> (String, Option<String>) {
        let st = self.state();
        let lane = st.spaces.get(workspace).and_then(|space| space.lanes.all.get(lid));
        let start = lane.and_then(|lane| lane.told.repos.iter().find(|repo| repo.rid == rid));
        let start = start.map(|repo| repo.k.start.clone()).filter(|start| !start.is_empty());
        (lane.map(|lane| lane.told.name.clone()).unwrap_or_default(), start)
    }
}
