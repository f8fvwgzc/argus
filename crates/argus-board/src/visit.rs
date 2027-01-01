//! A turn of an agent for a team's workspace, which nobody sits beside: outside every issue,
//! without a plan, and without anybody to ask. It goes on in a conversation or begins one,
//! reads, or also changes files in the copies it is given, and its caller gets what it said
//! and did. Nothing of it is stored here.
//!
//! Others wrote a part of its prompt. So it reaches the folders it is given and no other file
//! of the developer's (`closed`), no network, no tool server but Argus's, and none of the
//! developer's variables. The settings for that are in `codex` and `claude`, and only
//! versions they were tried with are started.

pub(crate) mod closed;

use crate::cli::{Fence, Start, There, CODE, GRAPH};
use crate::events::{is_thread_id, Event};
use crate::follow::{self, Failure, Message};
use crate::model::Mode;
use crate::rows::new_id;
use crate::run::{Refused, Stopper};
use crate::start::{capital, own_setting};
use crate::steps::Steps;
use crate::talk::{Item, Ran};
use crate::{Board, Host, Shared};
use argus_core::family::ASKED;
use argus_core::process::{began, output, private_dir, signal_group, Signal};
use argus_core::terminal::{self, start_in, Variables};
use argus_projects::checkout::repository;
use argus_providers::{Cli, ProviderId, Tokens, Use};
use closed::{is_pattern, keys, tools, Closed};
use serde::Serialize;
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// The versions the settings of a turn were tried with. Nobody tried an older one, which may
/// not know them, or read them in another way.
const CODEX_SINCE: [u64; 3] = [0, 180, 0];
const CLAUDE_SINCE: [u64; 3] = [2, 1, 302];
/// More paths are not closed one by one: they come on the command line, and every command of
/// the turn waits for the sandbox to read them, with this many a second or two.
const CLOSED_MAX: usize = 1_500;
/// The variables a turn gets of the terminal's: who and where the user is, how programs are
/// found, and the way out of a company's network.
const BASIC: [&str; 21] = [
    "ALL_PROXY",
    "CODEX_CA_CERTIFICATE",
    "HOME",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "NODE_EXTRA_CA_CERTS",
    "NO_PROXY",
    "PATH",
    "SHELL",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "TMPDIR",
    "USER",
    "all_proxy",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// One turn of an agent for a workspace.
pub struct Visit {
    /// The caller's id for it, to stop it by. The log names it.
    pub id: String,
    /// What `Providers::route` gave, and the program for it. An API cannot do such a turn.
    pub pick: Use,
    pub cli: Cli,
    /// Where it runs. It can read there; when it changes files, this is one of `write`.
    pub folder: PathBuf,
    /// The repository the graph tools answer for.
    pub graph: PathBuf,
    /// More folders it can read.
    pub read: Vec<PathBuf>,
    /// The copies it can change files in; none for a turn that only reads.
    pub write: Vec<PathBuf>,
    /// More to close, in these folders too, each with all that is in it.
    pub closed: Vec<PathBuf>,
    /// The code is at another member's computer, and these servers reach it. `folder` is an
    /// empty one then, and `read` and `write` have none.
    pub there: Option<There>,
    /// The conversation to go on in.
    pub thread: Option<String>,
    pub prompt: String,
    /// It is stopped after this time.
    pub limit: Duration,
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitEnd {
    Answered,
    Failed,
    /// Somebody stopped it, or Argus itself was ending.
    Stopped,
    TimedOut,
    /// Nothing of it ran.
    NotStarted,
}

/// What came of a turn.
#[derive(Debug, Clone)]
pub struct Visited {
    /// The conversation to go on in next time.
    pub thread: Option<String>,
    /// The conversation it was to go on in is gone: the same turn has to begin a new one.
    pub thread_lost: bool,
    /// Its last message. There exactly when it is [`VisitEnd::Answered`].
    pub answer: Option<String>,
    /// Why there is no answer, for the user of this computer: it can have words of the
    /// program in it, and so a path.
    pub why: Option<String>,
    pub end: VisitEnd,
    /// Nothing is wrong with the turn, the same one can go later: no place was free, or an
    /// agent works in its folder or in its conversation.
    pub busy: bool,
    pub tokens: Option<Tokens>,
    pub ms: u64,
    /// What it did, in the rows of a run on the board. The first one is the run itself.
    pub items: Vec<Item>,
}

/// Why a turn was not started.
#[derive(Debug)]
pub(crate) struct Not {
    pub why: String,
    end: VisitEnd,
    busy: bool,
}

/// Why a program does not suit for a turn on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// Its version, and the first one that will do.
    TooOld { version: String, needs: String },
    /// Something else, in a sentence for the user.
    Other(String),
}

impl Not {
    /// What is told of the turn. `thread`: the conversation it was to go on in.
    pub(crate) fn visited(self, thread: Option<String>) -> Visited {
        Visited {
            thread,
            thread_lost: false,
            answer: None,
            why: Some(self.why),
            end: self.end,
            busy: self.busy,
            tokens: None,
            ms: 0,
            items: Vec::new(),
        }
    }
}

impl From<String> for Not {
    fn from(why: String) -> Not {
        Not {
            why,
            end: VisitEnd::NotStarted,
            busy: false,
        }
    }
}

impl From<&str> for Not {
    fn from(why: &str) -> Not {
        why.to_string().into()
    }
}

impl From<Refused> for Not {
    fn from(refused: Refused) -> Not {
        let stopped = refused == Refused::Stopped;
        Not {
            why: format!("{}.", capital(&refused.to_string())),
            end: match stopped {
                true => VisitEnd::Stopped,
                false => VisitEnd::NotStarted,
            },
            busy: !stopped,
        }
    }
}

impl Board {
    /// Do one turn for a workspace. It returns when the turn is over; `seen` gets each of its
    /// rows when it is made and whenever it changes.
    ///
    /// A turn takes one of the places of the board's runs. At most two have one at a time, and
    /// the last free place is left to the user.
    pub fn visit(&self, host: &dyn Host, visit: Visit, seen: &mut dyn FnMut(&Item)) -> Visited {
        let began = Instant::now();
        let thread = visit.thread.clone();
        let done = self.shared.visit(host, visit, seen);
        let mut visited = done.unwrap_or_else(|not| not.visited(thread));
        visited.ms = began.elapsed().as_millis() as u64;
        visited
    }

    /// Whether a turn could start here with `cli`, the program of `provider`: to tell the user
    /// before one is wanted. It starts the program for its version, so it takes a moment.
    pub fn visit_fits(host: &dyn Host, provider: ProviderId, cli: &Cli) -> Result<(), Unfit> {
        let other = |not: Not| Unfit::Other(not.why);
        closes_files_on(std::env::consts::OS).map_err(other)?;
        let since = since(provider).map_err(other)?;
        let settings = settings(host, provider).map_err(other)?;
        let Some(version) = version(cli, &variables(&settings.variables)) else {
            let (program, id) = (program(provider), provider.id());
            let why = format!("{program} does not start. Run `{id} --version` in Terminal to see why.");
            return Err(Unfit::Other(why));
        };
        let text = |version: [u64; 3]| version.map(|number| number.to_string()).join(".");
        match version >= since {
            true => Ok(()),
            false => Err(Unfit::TooOld {
                version: text(version),
                needs: text(since),
            }),
        }
    }

    /// Ask the turn `id` to end; false when it does not go on.
    pub fn stop_visit(&self, id: &str) -> bool {
        self.shared.runs.visit_stop(id)
    }

    /// End the programs of turns that a daemon before this one could not end, and remove the
    /// temporary folders. For a daemon that starts, before its first turn.
    pub fn clear_visits(data_dir: &Path) {
        let dir = data_dir.join(RUNNING);
        let files = std::fs::read_dir(&dir).into_iter().flatten().flatten();
        let left: Vec<Process> = files.filter_map(|file| Noted::read(&file.path())).collect();
        let left: Vec<Process> = left.into_iter().filter(Process::goes_on).collect();
        if !left.is_empty() {
            eprintln!(
                "argus: {} turns of an agent went on without Argus and are ended now",
                left.len()
            );
            left.iter().for_each(|process| process.signal(Signal::Term));
            // For one that does not listen.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(5));
                left.iter().for_each(|process| process.signal(Signal::Kill));
            });
        }
        crate::walls::end_left(data_dir);
        for dir in [dir, temps(data_dir)] {
            let _ = std::fs::remove_dir_all(dir);
        }
        crate::walls::clear_caches(data_dir);
    }

    /// How many turns for workspaces go on.
    pub fn visits(&self) -> usize {
        self.shared.runs.visits()
    }
}

/// The folders of a turn, without symbolic links.
pub(crate) struct Folders {
    pub dir: PathBuf,
    /// Without `dir` and those of `write`.
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

impl Folders {
    fn of(visit: &Visit) -> Result<Folders, Not> {
        Folders::new(&visit.folder, &visit.read, &visit.write)
    }

    pub(crate) fn new(dir: &Path, reads: &[PathBuf], writes: &[PathBuf]) -> Result<Folders, Not> {
        let there = |path: &Path| {
            let real = path.canonicalize().ok().filter(|real| real.is_dir());
            real.ok_or_else(|| Not::from(format!("The folder {} is not there.", name(path))))
        };
        let dir = there(dir)?;
        let write: Vec<PathBuf> = writes.iter().map(|folder| there(folder)).collect::<Result<_, _>>()?;
        if !write.is_empty() && !write.contains(&dir) {
            return Err("A turn that changes files has to run in one of the folders it may change.".into());
        }
        let mut read = Vec::new();
        for folder in reads {
            let folder = there(folder)?;
            if folder != dir && !write.contains(&folder) && !read.contains(&folder) {
                read.push(folder);
            }
        }
        Ok(Folders { dir, read, write })
    }

    pub(crate) fn all(&self) -> Vec<&PathBuf> {
        let more = self.write.iter().filter(|folder| **folder != self.dir);
        [&self.dir].into_iter().chain(&self.read).chain(more).collect()
    }
}

/// That the user's files are closed to a turn was tried on macOS only, so none starts elsewhere.
fn closes_files_on(system: &str) -> Result<(), Not> {
    match system {
        "macos" => Ok(()),
        _ => Err("An agent can work in a workspace only on macOS.".into()),
    }
}

/// The last name of a path, as the user knows the folder.
fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Shared {
    fn visit(&self, host: &dyn Host, visit: Visit, seen: &mut dyn FnMut(&Item)) -> Result<Visited, Not> {
        closes_files_on(std::env::consts::OS)?;
        let provider = visit.pick.provider;
        since(provider)?;
        let folders = Folders::of(&visit)?;
        if visit.there.is_some() && !(folders.read.is_empty() && folders.write.is_empty()) {
            return Err("A turn whose code is at another computer has no folder of this one.".into());
        }
        // Taken before all that takes time, so that it can be stopped from here on.
        let place = self.runs.visit(&visit.id, &folders.write)?;
        // Removed before the place is free again.
        let own = match provider {
            ProviderId::Claude => Some(OwnTemp::make(&host.data_dir())?),
            _ => None,
        };
        let given = visit.thread.clone();
        let before = given.as_deref().map(|thread| host.counted(thread)).unwrap_or_default();
        let ran = {
            let (provider, label) = host.providers().describe(&visit.pick);
            Ran {
                pick: visit.pick.clone(),
                label,
                provider: provider.to_string(),
                why: String::new(),
            }
        };
        let is_there = visit.there.is_some();
        let (what, limit) = (format!("workspace turn {}", visit.id), visit.limit);
        let (start, variables) = start(host, &visit, folders, own.as_ref())?;
        let mode = start.mode;
        place.still_wanted()?;
        let started = follow::start_apart(start, &variables);
        let (quiet, sender) = started.map_err(|error| Not::from(format!("{error:#}")))?;
        place.started(Stopper::Process(sender.clone()));
        let _noted = Noted::of(&host.data_dir(), quiet.process());

        let mut steps = Steps::apart(mode, ran);
        let mut told = 0;
        tell(&steps, &mut told, seen);
        let mut others = false;
        let mut hear = |event| {
            match event {
                // It was told of Argus's servers only, and must not have another way out.
                Event::Servers(names) if names.iter().any(|name| name != GRAPH && !(is_there && name == CODE)) => {
                    others = true;
                    let _ = sender.send(Message::Stop(ASKED));
                }
                Event::Heard(heard) => steps.hear(host, heard),
                Event::Output { id, text, ok } => steps.output(host, &id, &text, None, ok),
                Event::Warned(warning) => steps.warn(host, &warning),
                _ => return,
            }
            // A CLI says a message in one piece.
            steps.settle(host);
            tell(&steps, &mut told, seen);
        };
        let (start, ended) = quiet.wait(&what, Instant::now().checked_add(limit), &mut hear);

        let program = program(provider);
        let (mut lost, mut busy) = (false, false);
        let (end, why) = if others {
            let why = format!("{program} started tools that Argus did not give it, so Argus stopped it.");
            (VisitEnd::Failed, Some(why))
        } else if ended.late {
            (VisitEnd::TimedOut, Some(too_long(limit)))
        } else if ended.stopped {
            let why = match self.runs.closed() {
                true => "Argus itself was stopped during this turn.",
                false => "It was stopped.",
            };
            (VisitEnd::Stopped, Some(why.to_string()))
        } else {
            // One that ends without a word is no answer, whatever it changed.
            match follow::failure_of(&start, Mode::Discuss, &ended) {
                None => (VisitEnd::Answered, None),
                Some(failure) => {
                    lost = failure == Failure::Lost;
                    busy = failure == Failure::Elsewhere;
                    (VisitEnd::Failed, Some(in_words(program, failure)))
                }
            }
        };
        let answered = end == VisitEnd::Answered;
        let report = ended.report;
        let count = |thread: &str| host.counted(thread);
        let tokens = follow::used(count, report.thread.as_deref(), before, report.tokens);
        // A stop is no error of the turn: the row of the run says that it did not end well.
        let error = why.as_deref().filter(|_| end != VisitEnd::Stopped);
        steps.end(host, answered, tokens, error);
        tell(&steps, &mut told, seen);
        Ok(Visited {
            thread: report.thread.or(given).filter(|_| !lost),
            thread_lost: lost,
            answer: report.answer.filter(|_| answered),
            why,
            end,
            busy,
            tokens,
            ms: 0,
            items: steps.talk().rows(None),
        })
    }
}

/// Pass on the rows that are new since the last time.
pub(crate) fn tell(steps: &Steps, told: &mut u64, seen: &mut dyn FnMut(&Item)) {
    let (news, now) = steps.talk().news(*told);
    *told = now;
    for item in &news {
        // The process has to be followed to its end, whatever happens to a reader.
        let _ = catch_unwind(AssertUnwindSafe(|| seen(item)));
    }
}

/// The program of a provider, as its maker calls it: that is what the user updates.
fn program(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Claude => "Claude Code",
        provider => provider.name(),
    }
}

fn too_long(limit: Duration) -> String {
    let minutes = limit.as_secs().div_ceil(60).max(1);
    let s = if minutes == 1 { "" } else { "s" };
    format!("It took longer than {minutes} minute{s}, so Argus stopped it.")
}

fn in_words(program: &str, failure: Failure) -> String {
    match failure {
        Failure::Lost => format!("{program} does not have this conversation any more. The next turn begins a new one."),
        Failure::Elsewhere => {
            format!("This conversation is open in another {program}. Close it there and try again in a minute.")
        }
        Failure::Other(error) => error,
    }
}

/// What the turn is started with: the program, its settings and its variables.
fn start(host: &dyn Host, visit: &Visit, folders: Folders, own: Option<&OwnTemp>) -> Result<(Start, Variables), Not> {
    let mut pick = visit.pick.clone();
    let codex = pick.provider == ProviderId::Codex;
    let codex_home = host.codex_home();
    let settings = settings(host, pick.provider)?;
    let variables = variables(&settings.variables);
    let version = version(&visit.cli, &variables);
    let since = since(pick.provider)?;
    let Some([major, minor, _]) = version.filter(|version| *version >= since) else {
        return Err(format!("Update {} to let your agent work here", program(pick.provider)).into());
    };
    let thread = visit.thread.clone();
    if thread.as_ref().is_some_and(|id| !is_thread_id(id)) {
        return Err("The id of this conversation is damaged. Begin a new one.".into());
    }
    if codex && thread.is_some() && !pick.is_named() {
        // Codex would go on with the model the conversation had last.
        own_setting(&mut pick, argus_projects::own_model(&codex_home, None), false);
    }
    let mut fence = fence(host, visit, &folders, codex)?;
    fence.servers = settings.servers;
    let home = host.home().unwrap_or_default();
    fence.env.push(("HOME", home.into()));
    if let Some(own) = own {
        fence.closed.open.push(own.real());
        fence.temp = Some(own.real());
        let config = std::env::var_os("CLAUDE_CONFIG_DIR").map(|dir| ("CLAUDE_CONFIG_DIR", dir));
        fence.env.extend(config);
        // All sessions of a user share a folder in /tmp else, which no sandbox closes.
        fence.env.push(("CLAUDE_CODE_TMPDIR", own.0.clone().into()));
        fence.env.extend(
            [
                // A server left running in the background would keep the turn open to its limit.
                ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
                // Nothing that publishes, and no tools of the account.
                ("CLAUDE_CODE_DISABLE_ARTIFACT", "1"),
                ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
            ]
            .map(|(name, value)| (name, OsString::from(value))),
        );
    } else if codex_home.is_dir() {
        fence.env.push(("CODEX_HOME", codex_home.into()));
    }
    let tells = !codex || !host.codex_starts_graph_tools();
    // Codex puts its own settings and these together, and one server cannot be a program and
    // an address. The person's own graph would answer in place of the one over there.
    if visit.there.is_some() && (!tells || fence.servers.iter().any(|name| codex && name == CODE)) {
        let name = if tells { CODE } else { GRAPH };
        let why = format!("The settings of Codex have a tool server `{name}` of their own.");
        return Err(format!("{why} Remove it there, then your agent can work at another member's computer.").into());
    }
    let start = Start {
        cli: visit.cli.clone(),
        version: Some((major, minor)),
        pick,
        named: false,
        mode: match folders.write.is_empty() {
            true => Mode::Discuss,
            false => Mode::Work,
        },
        git: repository(&folders.dir).is_some(),
        dir: folders.dir,
        project: visit.graph.clone(),
        repository: None,
        thread,
        mcp_url: host.mcp_url().filter(|_| tells),
        options: match codex {
            true => host.codex_options(),
            false => Vec::new(),
        },
        prompt: visit.prompt.clone(),
        fence: Some(fence),
    };
    Ok((start, variables))
}

/// What is closed to a turn in these folders, whatever runs it, and where git keeps what belongs
/// to them. `more`: closed too, in these folders as well.
pub(crate) fn closed_to(host: &dyn Host, folders: &Folders, more: &[PathBuf]) -> Result<(Closed, Vec<PathBuf>), Not> {
    let home = host.home().and_then(|home| home.canonicalize().ok());
    let home = home.ok_or("Argus does not find your home folder, so it cannot close your files to your agent.")?;
    let temp = system_temp();
    // The settings, sign-ins and data of the programs are in the home folder, unless the
    // user has put them elsewhere.
    let mut places = vec![home.clone()];
    let config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let mut apart = vec![host.data_dir(), host.codex_home()];
    apart.extend(config);
    apart.push(temps(&host.data_dir()));
    apart.extend(cfg!(target_os = "macos").then(|| PathBuf::from("/Volumes")));
    // Where Argus and Claude Code keep what commands of other conversations gave, and Argus
    // copies of what git knows of a repository.
    // SAFETY: getuid only gives a number.
    let user = unsafe { libc::getuid() };
    let parents = [Some(PathBuf::from("/tmp")), temp.clone(), Some(std::env::temp_dir())];
    for parent in parents.into_iter().flatten() {
        apart.extend(["argus", "claude"].map(|name| parent.join(format!("{name}-{user}"))));
    }
    for place in apart.iter().filter_map(|place| real(place)) {
        if !places.iter().any(|before| place.starts_with(before)) {
            places.push(place);
        }
    }
    let all = folders.all();
    if let Some(folder) = all
        .iter()
        .find(|folder| places.iter().any(|place| place.starts_with(folder)))
    {
        let why = "holds other files of yours too, so your agent cannot work there. Choose a folder in it.";
        return Err(format!("The folder {} {why}", name(folder)).into());
    }
    // A home folder that is a repository itself is no part of the work.
    let is_of_work = |git: &PathBuf| git.parent().is_none_or(|top| !home.starts_with(top));
    let mut git: Vec<PathBuf> = all.iter().filter_map(|folder| repository(folder)).collect();
    git.retain(is_of_work);
    git.sort();
    git.dedup();
    let mut closed = Closed {
        places,
        open: all.iter().map(|folder| folder.to_path_buf()).collect(),
        files: keys(&home),
        named: Vec::new(),
    };
    closed.open.extend(git.iter().cloned());
    closed.open.extend(tools(&home));
    closed.files.extend(more.iter().filter_map(|path| real(path)));
    Ok((closed, git))
}

/// What the turn can reach.
fn fence(host: &dyn Host, visit: &Visit, folders: &Folders, codex: bool) -> Result<Fence, Not> {
    let (mut closed, git) = closed_to(host, folders, &visit.closed)?;
    let home = host
        .home()
        .and_then(|home| home.canonicalize().ok())
        .unwrap_or_default();
    let (all, temp) = (folders.all(), system_temp());
    if let Some(folder) = folders.write.iter().find(|folder| codex && is_pattern(folder)) {
        let why = "has one of the letters * ? [ ] in its path. Codex cannot change files there.";
        return Err(format!("The folder {} {why}", name(folder)).into());
    }
    if codex {
        closed.open.extend(files_of_codex(&visit.cli.program, &home));
        // With the program in it, the folder of its settings is closed file by file. These two
        // hold keys, and can come while the turn runs.
        let keys = ["auth.json", ".credentials.json"].map(|name| host.codex_home().join(name));
        closed.files.extend(keys.iter().filter_map(|path| real(path)));
    } else {
        // It is in the home folder, and a command can start it again: it has an `rg` in it.
        closed.open.extend(visit.cli.program.canonicalize().ok());
        // Git looks here at every command, and says so each time it may not, whether there is
        // something or not.
        let settings = home.join(".config");
        closed
            .open
            .push(settings.canonicalize().unwrap_or(settings).join("git"));
    }
    for folder in all {
        let changes = folders.write.iter().any(|write| write.as_path() == folder);
        closed.close_secrets(folder, codex && changes);
    }
    let entries = match codex {
        true => closed
            .entries()
            .map_err(|error| Not::from(format!("Argus could not close your files to your agent: {error}")))?,
        false => Vec::new(),
    };
    if entries.len().max(closed.files.len()) > CLOSED_MAX {
        let why = "There are too many files beside the folders of this turn to close them one by one. \
                   Put the repository in a folder with less in it.";
        return Err(why.into());
    }
    // One that cannot be written down would stay open.
    if entries.iter().chain(&closed.files).any(|path| path.to_str().is_none()) {
        return Err("A file of yours has a name that Argus cannot read, so it cannot be closed to your agent.".into());
    }
    Ok(Fence {
        graph: visit.graph.clone(),
        read: folders.read.clone(),
        write: folders.write.clone(),
        git,
        closed,
        entries,
        temp,
        servers: Vec::new(),
        env: Vec::new(),
        there: visit.there.clone(),
    })
}

/// What a turn needs of Codex itself inside the sandbox: the links it is called by, and the
/// package it is in. For every file that its own tool for edits reads or changes it starts
/// itself again in there. Its installer puts it into the folder of its settings, and `npm`
/// where the user wants it, so it can lie in a folder that is closed.
fn files_of_codex(program: &Path, home: &Path) -> Vec<PathBuf> {
    // Where this works the links come to an end.
    let Ok(real) = program.canonicalize() else {
        return Vec::new();
    };
    let mut files = Vec::new();
    let mut at = program.to_path_buf();
    while let Ok(to) = std::fs::read_link(&at) {
        let folder = at.parent().and_then(|folder| folder.canonicalize().ok());
        let Some((folder, name)) = folder.zip(at.file_name()) else {
            break;
        };
        files.push(folder.join(name));
        at = folder.join(to);
    }
    let of_npm = real.ancestors().find(|folder| folder.ends_with("node_modules/@openai"));
    let mut near = real.ancestors().skip(1).take(2);
    let package = of_npm.or_else(|| near.find(|folder| folder.join("codex-package.json").is_file()));
    // A package that somebody unpacked in the home folder does not open this one.
    let package = package.filter(|folder| !home.starts_with(folder));
    files.push(package.unwrap_or(&real).to_path_buf());
    files
}

/// `path` without links. One that is not there yet is closed as well, as another program can
/// make it during the turn; the sandbox of Linux only knows what is there.
fn real(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok().or_else(|| {
        let folder = path.parent()?.canonicalize().ok()?;
        cfg!(target_os = "macos").then(|| Some(folder.join(path.file_name()?)))?
    })
}

/// The first version of the program of `provider` that a turn can have.
fn since(provider: ProviderId) -> Result<[u64; 3], Not> {
    match provider {
        ProviderId::Codex => Ok(CODEX_SINCE),
        ProviderId::Claude => Ok(CLAUDE_SINCE),
        _ => Err("Only Codex and Claude Code can work here. Choose one of them for your agent.".into()),
    }
}

/// Of Codex's settings, the user's and the computer's; nothing for another program.
fn settings(host: &dyn Host, provider: ProviderId) -> Result<CodexSettings, Not> {
    match provider {
        ProviderId::Codex => {
            CodexSettings::of(&[host.codex_home().join("config.toml"), "/etc/codex/config.toml".into()])
        }
        _ => Ok(CodexSettings::default()),
    }
}

/// What a turn has to know of Codex's settings.
#[derive(Debug, Default, PartialEq, Eq)]
struct CodexSettings {
    /// The names of the tool servers.
    servers: Vec<String>,
    /// The variables from which Codex takes what it sends to its model provider.
    variables: Vec<String>,
}

impl CodexSettings {
    /// From these files, of which each can be missing. One that cannot be read is an error, as
    /// a tool server in it would start.
    fn of(files: &[PathBuf]) -> Result<CodexSettings, Not> {
        let mut settings = CodexSettings::default();
        for file in files {
            let text = match std::fs::read_to_string(file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                text => text.ok(),
            };
            let table = text.and_then(|text| text.parse::<toml::Table>().ok());
            let table =
                table.ok_or("Argus cannot read Codex's settings (config.toml). Repair them, then try again.")?;
            let rows = |table: &toml::Table, key: &str| -> toml::Table {
                let rows = table.get(key).and_then(toml::Value::as_table);
                rows.cloned().unwrap_or_default()
            };
            settings.servers.extend(rows(&table, "mcp_servers").keys().cloned());
            for provider in rows(&table, "model_providers")
                .values()
                .filter_map(toml::Value::as_table)
            {
                let headers = rows(provider, "env_http_headers");
                let names = provider.get("env_key").into_iter().chain(headers.values());
                settings
                    .variables
                    .extend(names.filter_map(|name| name.as_str().map(String::from)));
            }
        }
        settings.servers.sort();
        settings.servers.dedup();
        Ok(settings)
    }
}

/// Of the variables of the user's terminal the basic ones, and `more`.
pub(crate) fn variables(more: &[String]) -> Variables {
    let all = terminal::variables().unwrap_or_else(|| {
        let own = std::env::vars_os();
        own.filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
            .collect()
    });
    let wanted = |name: &String| BASIC.contains(&name.as_str()) || more.contains(name);
    all.into_iter().filter(|(name, _)| wanted(name)).collect()
}

/// Which version the program is. It is asked each time: the user may have changed it since the
/// last turn.
fn version(cli: &Cli, variables: &Variables) -> Option<[u64; 3]> {
    let mut command = Command::new(&cli.program);
    start_in(Some(variables), &mut command, &cli.program);
    command.arg("--version");
    let out = output(command, Duration::from_secs(20)).ok()?;
    numbers(&out.stdout).filter(|_| out.ok)
}

/// The three numbers in `codex-cli 0.180.0` or `2.1.302 (Claude Code)`.
fn numbers(text: &str) -> Option<[u64; 3]> {
    let is_number = |word: &&str| word.starts_with(|c: char| c.is_ascii_digit());
    let word = text.split_whitespace().find(is_number)?;
    let mut numbers = word.split(['.', '-', '+']).map_while(|part| part.parse().ok());
    Some([numbers.next()?, numbers.next()?, numbers.next().unwrap_or(0)])
}

/// The folder of macOS for the temporary files of this user. Apple's git and compilers keep a
/// file there, whatever `TMPDIR` says, and git takes seconds where it cannot.
#[cfg(target_os = "macos")]
pub(crate) fn system_temp() -> Option<PathBuf> {
    let mut path = [0u8; 1024];
    // SAFETY: confstr writes at most the given length to `path`, a zero at the end.
    let length = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, path.as_mut_ptr().cast(), path.len()) };
    let path = std::ffi::CStr::from_bytes_until_nul(&path).ok()?;
    let path = Path::new(path.to_str().ok()?).canonicalize().ok();
    path.filter(|_| length > 0)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn system_temp() -> Option<PathBuf> {
    None
}

/// The folder in the data folder with the programs of the turns that go on.
const RUNNING: &str = "t";

/// The folder for those below. Not in the data folder, as Claude Code takes no long path: with
/// `/claude-<uid>` behind it, one can have 44 bytes. Of a longer one it says nothing, but its
/// commands get the folder in `/tmp` that all sessions share. That one is closed to a turn, so
/// each command would end as failed.
fn temps(data_dir: &Path) -> PathBuf {
    let id = argus_core::stable_id(&["temporary files", &data_dir.to_string_lossy()]);
    PathBuf::from(format!("/tmp/argus.{}", &id[..8]))
}

/// The folder for the temporary files of one turn of Claude Code: gone with it. All others in
/// the same folder are closed to the turn.
pub(crate) struct OwnTemp(PathBuf);

impl OwnTemp {
    pub(crate) fn make(data_dir: &Path) -> Result<OwnTemp, Not> {
        let parent = temps(data_dir);
        let mut tries = 0;
        loop {
            let dir = parent.join(&new_id("t")[..4]);
            let made = private_dir(&parent).and_then(|()| std::fs::DirBuilder::new().mode(0o700).create(&dir));
            tries += 1;
            match made {
                Ok(()) => return Ok(OwnTemp(dir)),
                // Another turn has that name, or ended just now and took the folder of all along.
                Err(error)
                    if matches!(error.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound) && tries < 9 => {}
                Err(error) => return Err(format!("Argus could not make a folder for temporary files: {error}").into()),
            }
        }
    }

    /// As a sandbox knows it.
    pub(crate) fn real(&self) -> PathBuf {
        self.0.canonicalize().unwrap_or_else(|_| self.0.clone())
    }
}

impl Drop for OwnTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        // When it was the last one.
        let _ = self.0.parent().map(std::fs::remove_dir);
    }
}

/// The program of a turn, known again by when it began: its number goes to others later.
struct Process {
    id: u32,
    began: (u64, u64),
}

impl Process {
    fn goes_on(&self) -> bool {
        began(self.id) == Some(self.began)
    }

    /// To its whole group, which it leads.
    fn signal(&self, signal: Signal) {
        if let Some(group) = i32::try_from(self.id).ok().filter(|_| self.goes_on()) {
            signal_group(group, signal);
        }
    }
}

/// The program of a turn that goes on, in a file for the daemon after this one: when this one
/// is killed nobody ends the program, and it would change the agent's copy beside the next turn.
pub(crate) struct Noted(PathBuf);

impl Noted {
    /// `None` when it is over already, or cannot be written down: the turn goes on without.
    pub(crate) fn of(data_dir: &Path, id: u32) -> Option<Noted> {
        let (seconds, micros) = began(id)?;
        let dir = data_dir.join(RUNNING);
        let file = dir.join(format!("{}.run", new_id("p")));
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&file, format!("{id} {seconds} {micros}")).ok()?;
        Some(Noted(file))
    }

    fn read(file: &Path) -> Option<Process> {
        file.extension().filter(|kind| *kind == "run")?;
        let text = std::fs::read_to_string(file).ok()?;
        let numbers: Vec<u64> = text.split(' ').map_while(|number| number.parse().ok()).collect();
        let [id, seconds, micros] = numbers[..] else {
            return None;
        };
        Some(Process {
            id: u32::try_from(id).ok()?,
            began: (seconds, micros),
        })
    }
}

impl Drop for Noted {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn a_turn_that_outlived_its_daemon_is_ended_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let program = || {
            let mut sleep = std::process::Command::new("/bin/sleep");
            sleep.arg("60");
            argus_core::process::own_group(&mut sleep);
            sleep.spawn().unwrap()
        };
        let (mut turn, mut other) = (program(), program());
        let noted = Noted::of(dir.path(), turn.id()).unwrap();
        // A number that went to another process since.
        let mistaken = Noted::of(dir.path(), other.id()).unwrap();
        std::fs::write(&mistaken.0, format!("{} 1 2", other.id())).unwrap();
        std::fs::write(dir.path().join(RUNNING).join("damaged.run"), "nothing").unwrap();

        Board::clear_visits(dir.path());
        assert!(!dir.path().join(RUNNING).exists());
        let ended = turn.wait().unwrap();
        assert!(!ended.success(), "it was ended, and did not sleep to its end");
        assert!(other.try_wait().unwrap().is_none(), "somebody else's program goes on");
        other.kill().unwrap();
        other.wait().unwrap();

        // A turn that ends leaves nothing.
        drop((noted, mistaken));
        let mut turn = program();
        let noted = Noted::of(dir.path(), turn.id()).unwrap();
        let process = Noted::read(&noted.0).unwrap();
        assert!(process.id == turn.id() && process.goes_on());
        turn.kill().unwrap();
        turn.wait().unwrap();
        assert!(!process.goes_on());
        let file = noted.0.clone();
        drop(noted);
        assert!(!file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn codex_can_start_itself_again_wherever_it_is_installed() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap().join("home");
        let file = |path: &str| {
            std::fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
            std::fs::write(home.join(path), "x").unwrap();
        };
        let link = |to: &str, from: &str| {
            std::fs::create_dir_all(home.join(from).parent().unwrap()).unwrap();
            symlink(to, home.join(from)).unwrap();
        };
        // What stays closed beside the program, below the home folder.
        let closed = |program: &str| {
            let open = files_of_codex(&home.join(program), &home);
            let closed = closed::closed_paths(&home, &open).unwrap();
            let closed = closed.iter().map(|path| path.strip_prefix(&home).unwrap_or(path));
            closed.map(|path| path.display().to_string()).collect::<Vec<_>>()
        };

        // Its own installer: `~/.local/bin/codex`, by way of the release in use.
        let releases = ".codex/packages/standalone/releases";
        for path in [
            "0.179.0/bin/codex",
            "0.180.0/bin/codex",
            "0.180.0/codex-package.json",
            "0.180.0/codex-path/rg",
        ] {
            file(&format!("{releases}/{path}"));
        }
        link("releases/0.180.0", ".codex/packages/standalone/current");
        let current = home.join(".codex/packages/standalone/current/bin/codex");
        link(current.to_str().unwrap(), ".local/bin/codex");
        file(".local/bin/other");
        file(".codex/auth.json");
        file(".codex/sessions/1.jsonl");
        // A link to that link, as in a folder of one's own.
        link("../.local/bin/codex", "bin/codex");
        let old = format!("{releases}/0.179.0");
        let rest = [".codex/auth.json", &old, ".codex/sessions"];
        assert_eq!(
            closed(".local/bin/codex"),
            [&rest[..], &[".local/bin/other", "bin"]].concat()
        );
        assert_eq!(closed("bin/codex"), [&rest[..], &[".local/bin/other"]].concat());

        // `npm` in a folder that nobody knows, where the program lies beside what starts it.
        let npm = "tools/lib/node_modules";
        for path in [
            "@openai/codex/bin/codex.js",
            "@openai/codex-darwin-arm64/bin/codex",
            "other/index.js",
        ] {
            file(&format!("{npm}/{path}"));
        }
        link("../lib/node_modules/@openai/codex/bin/codex.js", "tools/bin/codex");
        assert_eq!(
            closed("tools/bin/codex"),
            [".codex", ".local", "bin", "tools/lib/node_modules/other"]
        );

        // The program alone, and a package that was unpacked in the home folder itself.
        file("apart/codex");
        assert_eq!(closed("apart/codex"), [".codex", ".local", "bin", "tools"]);
        file("codex-package.json");
        assert_eq!(
            files_of_codex(&home.join("apart/codex"), &home),
            [home.join("apart/codex")]
        );
        assert!(files_of_codex(&home.join("gone/codex"), &home).is_empty());
    }

    #[test]
    fn a_version_has_three_numbers() {
        for (said, version) in [
            ("codex-cli 0.180.0\n", Some([0, 180, 0])),
            ("2.1.302 (Claude Code)", Some([2, 1, 302])),
            ("codex-cli 0.181.0-alpha.3", Some([0, 181, 0])),
            ("codex-cli 1.2", Some([1, 2, 0])),
            ("codex", None),
            ("", None),
        ] {
            assert_eq!(numbers(said), version, "{said}");
        }
        assert!([2, 1, 100] < CLAUDE_SINCE && [2, 2, 0] > CLAUDE_SINCE && [0, 160, 9] < CODEX_SINCE);
    }

    #[test]
    fn the_names_of_servers_and_keys_are_found_in_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let own = file(
            "own.toml",
            "[mcp_servers.\"do.t\"]\ncommand = \"x\"\n[mcp_servers.mail]\nurl = \"y\"\n\
             [model_providers.shop]\nenv_key = \"SHOP_KEY\"\nenv_http_headers = { \"X-Team\" = \"SHOP_TEAM\" }\n",
        );
        let all = file(
            "all.toml",
            "model = \"m\"\n[mcp_servers.mail]\nurl = \"z\"\n[mcp_servers.a]\n",
        );
        let missing = dir.path().join("missing.toml");
        let settings = CodexSettings::of(&[own.clone(), missing.clone(), all]).unwrap();
        assert_eq!(settings.servers, ["a", "do.t", "mail"]);
        assert_eq!(settings.variables, ["SHOP_KEY", "SHOP_TEAM"]);
        assert_eq!(CodexSettings::of(&[missing]).unwrap(), CodexSettings::default());
        let damaged = file("damaged.toml", "[mcp_servers");
        assert!(CodexSettings::of(&[own, damaged])
            .unwrap_err()
            .why
            .contains("config.toml"));
    }

    #[test]
    fn a_turn_starts_only_where_the_files_are_closed_to_it() {
        assert!(closes_files_on("macos").is_ok());
        for system in ["linux", "windows", "freebsd", ""] {
            let not = closes_files_on(system).unwrap_err();
            assert_eq!(not.why, "An agent can work in a workspace only on macOS.", "{system}");
            assert!(not.end == VisitEnd::NotStarted && !not.busy, "{system}");
        }
    }

    #[test]
    fn what_a_turn_left_behind_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let own = OwnTemp::make(dir.path()).unwrap();
        std::fs::write(own.0.join("of-a-command"), "x").unwrap();
        // Argus ended in the middle of it.
        let left = own.0.clone();
        std::mem::forget(own);
        std::fs::create_dir(dir.path().join("team")).unwrap();
        assert!(left.is_dir());
        Board::clear_visits(dir.path());
        assert!(!left.exists() && dir.path().join("team").is_dir());
        Board::clear_visits(&dir.path().join("not there"));
        assert!(OwnTemp::make(dir.path()).unwrap().0.is_dir());
    }

    #[test]
    fn claude_code_takes_the_folder_for_temporary_files() {
        use std::os::unix::fs::MetadataExt;
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let of_another_argus = OwnTemp::make(other.path()).unwrap();
        let turns: Vec<OwnTemp> = (0..40).map(|_| OwnTemp::make(dir.path()).unwrap()).collect();
        let all = temps(dir.path());
        for turn in &turns {
            // Its own rule, with the longest number of a user.
            assert!(
                turn.0.join("claude-4294967295").as_os_str().len() <= 44,
                "{}",
                turn.0.display()
            );
            assert_eq!(turn.0.parent(), Some(all.as_path()));
            assert_eq!(turn.0.metadata().unwrap().mode() & 0o777, 0o700);
            assert_eq!(turn.real(), turn.0.canonicalize().unwrap());
        }
        assert_ne!(of_another_argus.0.parent(), Some(all.as_path()));
        let mut names: Vec<_> = turns.iter().map(|turn| turn.0.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 40);
        drop(turns);
        assert!(!all.exists() && of_another_argus.0.is_dir());

        // Somebody else has that name: no turn starts in there.
        std::fs::write(&all, "x").unwrap();
        let not = OwnTemp::make(dir.path()).err().unwrap();
        let why = format!(
            "Argus could not make a folder for temporary files: {} is not a folder",
            all.display()
        );
        assert!(not.why.starts_with(&why), "{}", not.why);
        std::fs::remove_file(&all).unwrap();
    }

    #[test]
    fn a_time_is_said_in_minutes() {
        let said = |seconds| too_long(Duration::from_secs(seconds));
        assert_eq!(said(1), "It took longer than 1 minute, so Argus stopped it.");
        assert_eq!(said(1_200), "It took longer than 20 minutes, so Argus stopped it.");
        assert_eq!(said(61), "It took longer than 2 minutes, so Argus stopped it.");
    }
}
