//! The server of the model files, as a program that Argus starts: llama.blood's
//! `llama-blood-server`. It is started for the first request, listens on a port of its own that
//! only this computer reaches, and ends when nobody asked it anything for a while, because a
//! model takes gigabytes of memory. One model runs at a time.

use crate::lock;
use crate::settings::REST;
use anyhow::{Context, Result};
use argus_core::process::{self, Signal};
use argus_core::{family, programs};
use argus_providers::write_private;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub(crate) const PROGRAM: &str = "llama-blood-server";
/// What the server was started as, so that one which outlived its Argus is found again.
const LEFT: &str = "local-server.json";
const LISTENS: &str = "listening on http://127.0.0.1:";
/// For `--version`, the first time too, when macOS looks at the program.
const VERSION_MAX: Duration = Duration::from_secs(5);
/// Reading the weights from a slow disk takes its time.
const START_MAX: Duration = Duration::from_secs(180);
/// How often who waits says that it still does.
const TURN: Duration = Duration::from_millis(500);
const LINES: usize = 30;

/// How a server is started: with the same, the one that runs is the right one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Start {
    /// The model's name for the user.
    pub name: String,
    pub id: String,
    pub program: PathBuf,
    pub file: String,
    pub window: u32,
    pub reply: u32,
    /// Where prompts that were read are kept, and how many gigabytes of them.
    pub disk: Option<(PathBuf, u32)>,
    /// Why the program most likely cannot run the model. A newer one may be able to, so it is tried.
    pub unfit: Option<String>,
}

impl Start {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        programs::clean_env(&mut command);
        command.arg(&self.file);
        command.args(["--port", "0", "--agents", "1"]);
        command.args(["--ctx", &self.window.to_string()]);
        command.args(["--tail", &(self.reply + REST).to_string()]);
        if let Some((folder, gigabytes)) = &self.disk {
            command.arg("--kv-cache-dir").arg(folder);
            command.args(["--kv-cache-size", &gigabytes.to_string()]);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // A model file is found by its whole path, and nothing else of the user is needed.
        command.current_dir("/");
        process::own_group(&mut command);
        command
    }
}

/// The last lines that the server said. Prompts and answers are not among them.
type Said = Arc<Mutex<VecDeque<String>>>;

struct Running {
    start: Start,
    child: Child,
    port: u16,
    began: Instant,
    said: Said,
}

impl Running {
    fn lives(&mut self) -> bool {
        !family::has_exited(&mut self.child)
    }

    fn end(mut self, patience: Duration) {
        let group = i32::try_from(self.child.id()).unwrap_or(0);
        process::signal_group(group, Signal::Term);
        let until = Instant::now() + patience;
        while self.lives() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        process::signal_group(group, Signal::Kill);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Seat {
    running: Option<Running>,
    /// The name of the model that somebody is starting.
    starting: Option<String>,
    /// Requests that it answers now.
    busy: usize,
    used: Option<Instant>,
    /// Why the last start came to nothing.
    failed: Option<String>,
    /// How often the user ended the server: a start from before that ends as well.
    stops: u32,
    closed: bool,
}

pub(crate) struct Server {
    data_dir: PathBuf,
    seat: Mutex<Seat>,
    changed: Condvar,
    /// Minutes without a request after which it ends.
    idle: Mutex<Duration>,
    watched: AtomicBool,
}

/// A request that the server answers: while one is there, it does not end.
pub(crate) struct Guest {
    server: Arc<Server>,
    pub port: u16,
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut seat = lock(&self.server.seat);
        seat.busy = seat.busy.saturating_sub(1);
        seat.used = Some(Instant::now());
        drop(seat);
        self.server.changed.notify_all();
    }
}

/// Why there is no server for a request.
#[derive(Debug, PartialEq)]
pub(crate) enum No {
    /// Who asked has gone.
    Gone,
    Why(String),
}

const ENDS: &str = "Argus is ending.";
const STOPPED: &str = "The server of the model was stopped.";

impl Server {
    pub(crate) fn new(data_dir: &Path) -> Arc<Server> {
        let server = Server {
            data_dir: data_dir.to_path_buf(),
            seat: Mutex::default(),
            changed: Condvar::new(),
            idle: Mutex::new(Duration::from_secs(600)),
            watched: AtomicBool::new(false),
        };
        server.end_what_was_left();
        Arc::new(server)
    }

    pub(crate) fn set_idle(&self, minutes: u32) {
        *lock(&self.idle) = Duration::from_secs(u64::from(minutes) * 60);
    }

    #[cfg(test)]
    pub(crate) fn rest_after(&self, idle: Duration) {
        *lock(&self.idle) = idle;
    }

    /// The server as `start` wants it, started when it does not run yet. `waits` is called again
    /// and again meanwhile and says whether who asked is still there.
    pub(crate) fn enter(self: &Arc<Self>, start: &Start, waits: &mut dyn FnMut() -> bool) -> Result<Guest, No> {
        let mut seat = lock(&self.seat);
        loop {
            if seat.closed {
                return Err(No::Why(ENDS.into()));
            }
            if seat.running.as_mut().is_some_and(|running| !running.lives()) {
                // It ended by itself: the next one begins anew.
                seat.running.take().into_iter().for_each(|it| it.end(Duration::ZERO));
            }
            let free = seat.starting.is_none() && seat.busy == 0;
            match &seat.running {
                Some(running) if running.start == *start => {
                    let port = running.port;
                    seat.busy += 1;
                    return Ok(Guest {
                        server: self.clone(),
                        port,
                    });
                }
                _ if free => break,
                // Another model answers somebody, or this one is being started.
                _ => {
                    seat = self
                        .changed
                        .wait_timeout(seat, TURN)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            }
            drop(seat);
            if !waits() {
                return Err(No::Gone);
            }
            seat = lock(&self.seat);
        }
        seat.starting = Some(start.name.clone());
        let (before, stops) = (seat.running.take(), seat.stops);
        drop(seat);
        before.into_iter().for_each(|it| it.end(Duration::from_secs(4)));
        let started = self.start(start, stops, waits);

        let mut seat = lock(&self.seat);
        seat.starting = None;
        seat.used = Some(Instant::now());
        let answer = match started {
            Ok(running) if seat.stops != stops => {
                drop(seat);
                running.end(Duration::from_secs(1));
                self.changed.notify_all();
                return Err(No::Why(STOPPED.into()));
            }
            Ok(running) => {
                let port = running.port;
                seat.running = Some(running);
                seat.failed = None;
                seat.busy += 1;
                Ok(Guest {
                    server: self.clone(),
                    port,
                })
            }
            Err(no) => {
                if let No::Why(why) = &no {
                    seat.failed = (why != STOPPED).then(|| why.clone());
                }
                Err(no)
            }
        };
        drop(seat);
        self.changed.notify_all();
        self.watch();
        answer
    }

    fn start(&self, start: &Start, stops: u32, waits: &mut dyn FnMut() -> bool) -> Result<Running, No> {
        let why = |why: String| {
            No::Why(match &start.unfit {
                Some(unfit) => format!(
                    "{} did not start. llama.blood does not run it, because {unfit}. Choose another model: Argus offers those that run in Settings, \
                     AI providers.",
                    start.name
                ),
                None => format!("{} did not start: {why}", start.name),
            })
        };
        if let Some((folder, _)) = &start.disk {
            process::private_dir(folder).map_err(|error| why(error.to_string()))?;
        }
        let mut child = process::spawn(&mut start.command())
            .map_err(|error| why(format!("{} cannot be run ({error}).", start.program.display())))?;
        let began = Instant::now();
        let said = Said::default();
        let ports = listen(&mut child, said.clone());
        let mut running = Running {
            start: start.clone(),
            child,
            port: 0,
            began,
            said,
        };
        self.remember(&running);
        loop {
            match ports.recv_timeout(TURN) {
                Ok(port) => {
                    running.port = port;
                    return Ok(running);
                }
                // Its last words come before its end is seen.
                Err(RecvTimeoutError::Disconnected) => {
                    let last = last_words(&running.said);
                    running.end(Duration::from_secs(1));
                    let silent = "the program ended without a word. macOS ends one that it does not trust; on a \
                                  company computer ask its IT.";
                    return Err(why(last.unwrap_or_else(|| silent.to_string())));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let late = began.elapsed() > START_MAX;
            let stopped = lock(&self.seat).stops != stops;
            if late || stopped || !waits() {
                running.end(Duration::from_secs(1));
                return Err(match (late, stopped) {
                    (true, _) => why(format!("it was not ready after {} seconds.", START_MAX.as_secs())),
                    (_, true) => No::Why(STOPPED.into()),
                    _ => No::Gone,
                });
            }
        }
    }

    /// Ends the server when nobody needs it any longer.
    fn watch(self: &Arc<Self>) {
        if self.watched.swap(true, Ordering::SeqCst) {
            return;
        }
        let server = self.clone();
        std::thread::spawn(move || loop {
            let seat = lock(&server.seat);
            let mut seat = server
                .changed
                .wait_timeout(seat, Duration::from_secs(5))
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if seat.closed {
                return;
            }
            let idle = *lock(&server.idle);
            let rests = seat.busy == 0 && seat.used.is_none_or(|used| used.elapsed() >= idle);
            if let Some(running) = seat.running.take_if(|_| rests) {
                drop(seat);
                running.end(Duration::from_secs(4));
            }
        });
    }

    /// Ends the server now, also one that is being started. An answer that it is giving breaks off.
    pub(crate) fn stop(&self) {
        let running = {
            let mut seat = lock(&self.seat);
            seat.stops += 1;
            seat.failed = None;
            seat.running.take()
        };
        running.into_iter().for_each(|it| it.end(Duration::from_secs(4)));
        self.changed.notify_all();
    }

    /// Ends the server when it runs the model `id`.
    pub(crate) fn stop_if(&self, id: &str) {
        if lock(&self.seat)
            .running
            .as_ref()
            .is_some_and(|running| running.start.id == id)
        {
            self.stop();
        }
    }

    /// Argus ends: so does the server, and no other one begins.
    pub(crate) fn close(&self) {
        lock(&self.seat).closed = true;
        self.stop();
        // One that is being started hears of it within a turn.
        let until = Instant::now() + Duration::from_secs(3);
        while lock(&self.seat).starting.is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn status(&self) -> Value {
        let mut seat = lock(&self.seat);
        let alive = seat.running.as_mut().is_some_and(Running::lives);
        let busy = seat.busy;
        match (&seat.starting, &seat.running) {
            (Some(name), _) => json!({ "state": "starting", "text": format!("{name} is starting.") }),
            (None, Some(running)) if alive => json!({
                "state": "running",
                "text": format!("{} {}.", running.start.name, if busy > 0 { "is answering" } else { "is ready" }),
                "model": running.start.id,
                "pid": running.child.id(),
                "seconds": running.began.elapsed().as_secs(),
            }),
            _ => match &seat.failed {
                Some(why) => json!({ "state": "failed", "text": why }),
                None => json!({ "state": "off", "text": "No model is in memory." }),
            },
        }
    }

    /// The last line that says why the server ended, when it did.
    pub(crate) fn ended_with(&self) -> Option<String> {
        let mut seat = lock(&self.seat);
        let running = seat.running.as_mut()?;
        (!running.lives()).then(|| last_words(&running.said)).flatten()
    }

    fn remember(&self, running: &Running) {
        let id = running.child.id();
        let left = json!({ "pid": id, "began": process::began(id) });
        let _ = write_private(&self.data_dir.join(LEFT), left.to_string().as_bytes());
    }

    /// An Argus that was killed could not end its server, which goes on and holds the memory.
    fn end_what_was_left(&self) {
        let path = self.data_dir.join(LEFT);
        let Ok(bytes) = std::fs::read(&path) else { return };
        let left: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let id = left["pid"].as_u64().and_then(|id| u32::try_from(id).ok());
        let same = |id: &u32| process::began(*id).is_some_and(|began| json!(began) == left["began"]);
        if let Some(group) = id.filter(same).and_then(|id| i32::try_from(id).ok()) {
            process::signal_group(group, Signal::Term);
        }
        let _ = std::fs::remove_file(path);
    }
}

/// Reads what the server says, to its end: one that nobody reads would stop at a full pipe. The
/// port comes as soon as it is said.
fn listen(child: &mut Child, said: Said) -> Receiver<u16> {
    let (tell, ports) = channel();
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut tell = Some(tell);
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line[..line.len().min(500)]).trim().to_string();
                if let Some(port) = line
                    .split_once(LISTENS)
                    .and_then(|(_, port)| port.trim_end_matches('/').parse().ok())
                {
                    let _ = tell.take().map(|tell| tell.send(port));
                    continue;
                }
                let mut said = lock(&said);
                if said.len() == LINES {
                    said.pop_front();
                }
                said.push_back(line);
            }
        });
    }
    ports
}

/// The line that says what went wrong: the last one that calls itself an error, or the last.
fn last_words(said: &Said) -> Option<String> {
    let said = lock(said);
    let lines = || said.iter().rev().filter(|line| !line.is_empty());
    let line = lines()
        .find_map(|line| line.strip_prefix("error:"))
        .or_else(|| lines().next().map(String::as_str))?;
    let line = line.trim();
    let end = if line.ends_with(['.', '!', '?']) { "" } else { "." };
    Some(format!("{line}{end}"))
}

/// What the program at `path` says of itself: its version, or why it does not run here.
pub(crate) fn version(path: &Path) -> Result<Option<String>, String> {
    let mut command = Command::new(path);
    command.arg("--version");
    match process::output(command, VERSION_MAX) {
        Ok(said) if said.ok => {
            let word = said.stdout.split_whitespace().last().map(String::from);
            Ok(word.filter(|word| word.len() < 20 && word.starts_with(|c: char| c.is_ascii_digit())))
        }
        Ok(said) if said.code.is_none() => Err("the system ended it at its start".into()),
        // Another build of it may not know the question.
        Ok(_) => Ok(None),
        Err(why) if why.kind() == std::io::ErrorKind::TimedOut => Ok(None),
        Err(why) => Err(why.to_string()),
    }
}

/// Where the server is: at the place the user gave, at `own`, where Argus puts the one that it
/// fetched, or where programs are.
pub(crate) fn find(program: &str, own: &Path) -> Result<PathBuf> {
    match program {
        "" if own.is_file() => Ok(own.to_path_buf()),
        "" => programs::find_program(PROGRAM).context("llama.blood is not installed on this computer yet"),
        path if Path::new(path).is_file() => Ok(PathBuf::from(path)),
        path => anyhow::bail!("there is no program at {path}"),
    }
}
