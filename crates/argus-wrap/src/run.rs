//! `argus wrap COMMAND`: runs the command and prints its output shorter.
//!
//! The command runs as it would without `argus wrap`: the same folder,
//! environment and input, and the same end, also when a signal ends it. Its
//! standard output and standard error are read from one pipe, in the order
//! they were written.
//!
//! Codex and a terminal send a signal to the whole group, so the command has
//! it already: it is not sent a second time, which would cut its clean-up
//! short. A command with a group of its own (`timeout 600 pytest`) has not, and
//! gets it from here.
//!
//! The command takes the place of this process, and nothing is shortened,
//! when its output goes to a terminal or a file, when `ARGUS_RAW=1` is set,
//! or when Argus has no filter for it.
//!
//! What cannot be shortened is printed byte for byte. If anything goes wrong
//! in a filter, or if it takes too long, the same.

use crate::family::{family, Family};
use crate::filters::{closed, shorten, Ended, CODEX_CUT};
use crate::rewrite::Options;
use argus_core::names;
use argus_proxy::keep::Keep;
use argus_proxy::wrapped;
use argus_retrieve::budget::count;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use std::cell::LazyCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// An output is kept in memory, for a filter, up to this size. A larger one
/// would take a filter many seconds: it goes on to its file only, and its start
/// and its end are printed.
const IN_MEMORY: usize = 16 * 1024 * 1024;
/// What is printed of the start and of the end of such an output.
const ENDS: usize = 16 * 1024;
/// The command has ended: nobody waits longer than this for a shorter output.
const SHORTEN_AT_MOST: Duration = Duration::from_secs(10);
/// The stack of the thread that shortens, as large as that of a program.
const STACK: usize = 8 * 1024 * 1024;
/// A file grows up to this size: an eighth of what all of them may take, so
/// that several large ones written at the same time do not push each other out.
const FILE_LIMIT: u64 = 64 * 1024 * 1024;
/// So many pieces of the output wait to be written down. A command that prints
/// faster than a slow disk takes it waits, as it would for any slow reader.
const QUEUE: usize = 16;
/// How long to read on after the command has ended while a process it left
/// behind holds its output open and prints nothing.
const AFTER_END: Duration = Duration::from_millis(400);
/// The same for one that goes on printing.
const AFTER_END_AT_MOST: Duration = Duration::from_secs(5);
/// A command that still runs so long after a signal came did not get it: only
/// this process was meant to end, and the command with it.
const SIGNAL_AFTER: Duration = Duration::from_secs(2);

/// Codex looks at the output of a command after so many milliseconds when the
/// call does not say another time, and never later than this.
const LOOK: u64 = 10_000;
const LOOK_AT_MOST: u64 = 30_000;
/// When a command that takes long says how far it is, in milliseconds after its
/// start: shortly before Codex looks the first time, and then at these.
const NOTES: [u64; 3] = [8_000, 25_000, 55_000];
/// After these, once in as many.
const NOTE_EVERY: u64 = 60_000;
/// Characters shown of the last line in such a note.
const LAST_LINE: usize = 160;

/// Run `argus wrap`'s arguments and return the exit code to end with.
pub fn main(args: &[OsString]) -> i32 {
    let (options, command) = Options::read(args);
    if command.is_empty() || command[0].to_string_lossy().starts_with('-') {
        eprintln!("argus wrap runs a command and prints its output shorter: argus wrap cargo test");
        return 2;
    }
    let words: Option<Vec<String>> = command.iter().map(|w| w.to_str().map(String::from)).collect();
    let found = words
        .filter(|_| !crate::asked_raw() && is_pipe(1))
        .and_then(|words| Some((family(&words)?, words)));
    match found {
        Some((family, words)) => wrap(command, &family, &words, options, &Keep::default()),
        None => replace(command),
    }
}

/// Whether `fd` is a pipe or a socket: someone reads what is printed.
fn is_pipe(fd: RawFd) -> bool {
    matches!(kind_of(fd), Some(libc::S_IFIFO | libc::S_IFSOCK))
}

fn kind_of(fd: RawFd) -> Option<libc::mode_t> {
    // SAFETY: `stat` is plain data for which all zeroes is a value, and `fstat`
    // writes only to it.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        (libc::fstat(fd, &mut stat) == 0).then_some(stat.st_mode & libc::S_IFMT)
    }
}

/// The command, to be started as a shell would start it.
fn command(args: &[OsString]) -> Command {
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    command
}

/// The command through the user's shell, for a program that is no file on the
/// PATH: a function or an alias of the shell's own start files, or nothing,
/// and then the shell says so in its own words.
fn through_shell(args: &[OsString]) -> Command {
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let line: Vec<String> = args
        .iter()
        .map(|w| crate::family::quoted(&w.to_string_lossy()))
        .collect();
    let mut command = Command::new(shell);
    command.arg("-lc").arg(line.join(" "));
    command
}

/// The command in place of this process. Returns only when it cannot start.
fn replace(args: &[OsString]) -> i32 {
    let mut error = command(args).exec();
    if error.kind() == io::ErrorKind::NotFound {
        error = through_shell(args).exec();
    }
    could_not_start(args, &error)
}

/// What a shell says and returns for a program it cannot start. zsh gives 127
/// also for one a sandbox does not let start.
fn could_not_start(args: &[OsString], error: &io::Error) -> i32 {
    eprintln!("{} {}: {error}", names::note(), args[0].to_string_lossy());
    let zsh = || std::env::var_os("SHELL").is_some_and(|shell| Path::new(&shell).ends_with("zsh"));
    match error.raw_os_error() {
        Some(libc::ENOENT) => 127,
        Some(libc::EPERM) if zsh() => 127,
        _ => 126,
    }
}

/// What the threads tell the one that waits.
enum Event {
    Output(Vec<u8>),
    /// The output is closed.
    End,
    Signal(i32),
}

/// What a command has printed.
struct Collected {
    bytes: Vec<u8>,
    /// The end of an output too large for `bytes`.
    tail: VecDeque<u8>,
    total: u64,
    lines: u64,
    /// The file it goes to while it runs long or is large.
    file: Option<(File, PathBuf)>,
    /// A file was asked for and there is no place for one.
    no_file: bool,
}

impl Collected {
    fn new() -> Collected {
        Collected {
            bytes: Vec::new(),
            tail: VecDeque::new(),
            total: 0,
            lines: 0,
            file: None,
            no_file: false,
        }
    }

    fn whole(&self) -> bool {
        self.total == self.bytes.len() as u64
    }

    fn add(&mut self, chunk: &[u8], keep: &Keep) {
        self.lines += chunk.iter().filter(|b| **b == b'\n').count() as u64;
        let fits = self.whole() && self.bytes.len() + chunk.len() <= IN_MEMORY;
        if !fits {
            self.start_file(keep);
        }
        self.total += chunk.len() as u64;
        if fits {
            self.bytes.extend_from_slice(chunk);
        } else {
            self.tail.extend(chunk);
            let over = self.tail.len().saturating_sub(ENDS);
            self.tail.drain(..over);
        }
        if self.total <= FILE_LIMIT {
            self.write(chunk);
        }
    }

    /// From now on everything is in a file as well: what came so far, and what comes.
    fn start_file(&mut self, keep: &Keep) {
        if self.file.is_some() || self.no_file {
            return;
        }
        self.file = keep.open();
        self.no_file = self.file.is_none();
        let so_far = std::mem::take(&mut self.bytes);
        self.write(&so_far);
        self.bytes = so_far;
    }

    /// A full disk is no reason to stop the command: the output goes on, and
    /// the part of it that was written goes, to leave the disk to others.
    fn write(&mut self, bytes: &[u8]) {
        if let Some((mut file, path)) = self.file.take() {
            if file.write_all(bytes).is_ok() {
                self.file = Some((file, path));
            } else {
                let _ = std::fs::remove_file(path);
                self.no_file = true;
            }
        }
    }

    fn path(&self) -> Option<&Path> {
        self.file.as_ref().map(|(_, path)| path.as_path())
    }

    /// Where the closing line says the output is; the file of a very large one
    /// has only its start.
    fn place(&self) -> Option<String> {
        let path = self.path()?.display().to_string();
        Some(match self.total > FILE_LIMIT {
            true => format!("{path} (its first {} MB)", FILE_LIMIT >> 20),
            false => path,
        })
    }

    /// The last line with something on it.
    fn last_line(&self) -> String {
        let end: Vec<u8> = if self.whole() {
            let from = self.bytes.len().saturating_sub(4096);
            self.bytes[from..].to_vec()
        } else {
            self.tail.iter().copied().collect()
        };
        let text = argus_filter::normalize_terminal(&String::from_utf8_lossy(&end)).into_owned();
        let line = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        if line.chars().count() > LAST_LINE {
            line.chars().take(LAST_LINE).chain("...".chars()).collect()
        } else {
            line.to_string()
        }
    }
}

/// Run the command with its output read from a pipe, and print it shorter.
fn wrap(args: &[OsString], family: &Family, words: &[String], options: Options, keep: &Keep) -> i32 {
    // What goes wrong in a filter is not the command's: nothing is said about
    // it, and the output is printed as it is.
    std::panic::set_hook(Box::new(|_| {}));
    let (sender, events) = sync_channel(QUEUE);
    // Before the start: a signal that comes in between is not lost. One that is
    // ignored here (`nohup`) stays so, for the command too.
    let heard = [SIGINT, SIGTERM, SIGHUP].into_iter().filter(|s| !is_ignored(*s));
    let signals = signal_hook::iterator::Signals::new(heard).ok();
    let (mut child, reader) = match start(args) {
        Ok(started) => started,
        Err(error) => return could_not_start(args, &error),
    };
    if let Some(mut signals) = signals {
        let sender = sender.clone();
        std::thread::spawn(move || {
            for signal in signals.forever() {
                if sender.send(Event::Signal(signal)).is_err() {
                    break;
                }
            }
        });
    }
    let unread = Arc::new(AtomicBool::new(false));
    let told = unread.clone();
    std::thread::spawn(move || read_all(reader, &sender, &told));

    let mut collected = Collected::new();
    let first = options.look.unwrap_or(LOOK).min(LOOK_AT_MOST) * 4 / 5;
    let status = follow(&mut child, &events, &mut collected, keep, first, &unread);
    // The command has ended: from here on a signal ends this process at once.
    [SIGINT, SIGTERM, SIGHUP]
        .into_iter()
        .filter(|s| !is_ignored(*s))
        .for_each(as_by_default);
    let ended = Ended {
        exit: status.and_then(|s| s.code()),
        nested: options.nested,
    };
    print(&finish(collected, family, words, ended, keep));
    keep.tidy();
    status.map_or(1, end_like)
}

/// End as the command did. bash goes on with the next command of a line unless
/// this one died of the Ctrl-C itself, and a shell says of what a command died.
/// Returns the exit code when this process is still there.
fn end_like(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    let signal = status.signal().unwrap_or(0);
    let quietly = [
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGKILL,
        libc::SIGPIPE,
        libc::SIGALRM,
        libc::SIGTERM,
        libc::SIGUSR1,
        libc::SIGUSR2,
        libc::SIGVTALRM,
        libc::SIGPROF,
    ];
    if quietly.contains(&signal) {
        as_by_default(signal);
        // SAFETY: a signal set is plain data that `sigemptyset` fills in; the
        // calls after it only read it, and `raise` takes a number.
        unsafe {
            let mut only: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut only);
            libc::sigaddset(&mut only, signal);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &only, std::ptr::null_mut());
            libc::raise(signal);
        }
    } else {
        // The others write a crash report, which would be about Argus.
        print(format!("{} the command was ended by {status}\n", names::note()).as_bytes());
    }
    128 + signal
}

/// `signal` does what it does in a process that says nothing about it.
fn as_by_default(signal: i32) {
    // SAFETY: `signal` takes a number and a constant, and touches no memory of ours.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
    }
}

fn is_ignored(signal: i32) -> bool {
    // SAFETY: `sigaction` is plain data for which all zeroes is a value; without
    // a new action the call only writes the current one to it.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut now) == 0 && now.sa_sigaction == libc::SIG_IGN
    }
}

/// Start the command with one pipe for its output. Standard error goes there
/// too, unless the caller sent it somewhere of its own (`2>/dev/null`).
fn start(args: &[OsString]) -> io::Result<(Child, File)> {
    let own_errors = !is_pipe(2);
    let attempt = |mut command: Command| -> io::Result<(Child, File)> {
        let (reader, writer) = pipe()?;
        if own_errors {
            command.stderr(Stdio::inherit());
        } else {
            command.stderr(writer.try_clone()?);
        }
        command.stdout(writer);
        // The command and its copies of the pipe's end go when this returns:
        // while they are open the output has no end.
        Ok((command.spawn()?, reader))
    };
    match attempt(command(args)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => attempt(through_shell(args)),
        other => other,
    }
}

/// A pipe whose two ends other programs do not inherit.
fn pipe() -> io::Result<(File, OwnedFd)> {
    let (reader, writer) = io::pipe()?;
    let (reader, writer): (OwnedFd, OwnedFd) = (reader.into(), writer.into());
    Ok((File::from(reader), writer))
}

/// Send on what the command prints. Once nobody reads what this process prints
/// (`unread`), the command's output is closed: its next line ends it, as it
/// would without `argus wrap`.
fn read_all(mut reader: File, sender: &SyncSender<Event>, unread: &AtomicBool) {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                if unread.load(Ordering::Relaxed) || sender.send(Event::Output(buffer[..n].to_vec())).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    drop(reader);
    let _ = sender.send(Event::End);
}

/// Read until the command has ended and its output is closed, and say now and
/// then how far a long run is, the first time after `first` milliseconds.
fn follow(
    child: &mut Child,
    events: &Receiver<Event>,
    collected: &mut Collected,
    keep: &Keep,
    first: u64,
    unread: &AtomicBool,
) -> Option<ExitStatus> {
    let started = Instant::now();
    let mut next_note = first;
    let mut noted_at = 0u64;
    let mut status: Option<(ExitStatus, Instant)> = None;
    let mut last_output = started;
    let mut closed: Option<Instant> = None;
    // A signal the command may not have got.
    let mut to_pass: Option<(i32, Instant)> = None;
    let mut looked = started;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(ended)) => status = Some((ended, Instant::now())),
                Ok(None) => {}
                Err(_) => return None,
            }
        }
        if let Some((ended, at)) = status {
            let quiet = at.max(last_output).elapsed() >= AFTER_END;
            if closed.is_some() || quiet || at.elapsed() >= AFTER_END_AT_MOST {
                return Some(ended);
            }
        }
        let due = Duration::from_millis(next_note);
        let short = |of: Duration| of.clamp(Duration::from_millis(1), Duration::from_millis(20));
        let pause = match (&status, closed) {
            (Some(_), _) => short(AFTER_END),
            // An output that is closed says nothing more: only the end is waited for.
            (None, Some(at)) => short(at.elapsed() / 8),
            (None, None) => due
                .saturating_sub(started.elapsed())
                .clamp(Duration::from_millis(1), Duration::from_millis(250)),
        };
        match events.recv_timeout(pause) {
            Ok(Event::Output(chunk)) => {
                last_output = Instant::now();
                collected.add(&chunk, keep);
            }
            Ok(Event::End) => closed = Some(Instant::now()),
            Ok(Event::Signal(signal)) => {
                let pid = libc::pid_t::try_from(child.id()).ok().filter(|_| status.is_none());
                if let Some(pid) = pid.filter(|pid| has_own_group(*pid)) {
                    send(pid, signal);
                } else if signal != SIGINT {
                    // Ctrl-C always goes to the whole group.
                    to_pass = Some((signal, Instant::now()));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(pause),
        }
        if let (None, Some((signal, at)), Ok(pid)) = (&status, to_pass, libc::pid_t::try_from(child.id())) {
            if at.elapsed() >= SIGNAL_AFTER {
                to_pass = None;
                send(pid, signal);
            }
        }
        if looked.elapsed() >= Duration::from_millis(250) {
            looked = Instant::now();
            if is_unread(1) {
                unread.store(true, Ordering::Relaxed);
            }
        }
        if status.is_none() && started.elapsed() >= due {
            next_note = note_after(next_note);
            if collected.total > noted_at {
                noted_at = collected.total;
                let first = collected.file.is_none() && !collected.no_file;
                collected.start_file(keep);
                print(&note(collected, started.elapsed(), first));
            }
        }
    }
}

/// Send `signal` to a child that has not been waited for: its number is still its
/// own.
fn send(pid: libc::pid_t, signal: i32) {
    // SAFETY: `kill` takes two integers and touches no memory of ours.
    unsafe {
        libc::kill(pid, signal);
    }
}

/// Whether the child has made a process group of its own, as `timeout` does: what
/// is sent to this process's group does not reach it.
fn has_own_group(pid: libc::pid_t) -> bool {
    // SAFETY: both calls take or give integers only.
    let (child, own) = unsafe { (libc::getpgid(pid), libc::getpgrp()) };
    child > 0 && child != own
}

/// When the next note is due, in milliseconds after the start, after one at `at`.
fn note_after(at: u64) -> u64 {
    let last = NOTES[NOTES.len() - 1];
    let fixed = NOTES.iter().copied().find(|next| *next >= at * 2);
    fixed.unwrap_or_else(|| at.max(last) + NOTE_EVERY)
}

/// Whether the one who read from this pipe is gone.
fn is_unread(fd: RawFd) -> bool {
    let mut poll = libc::pollfd {
        fd,
        // macOS says nothing about an end that is asked nothing.
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: `poll` is given one entry, which it reads and writes, and no time to wait.
    let changed = unsafe { libc::poll(&mut poll, 1, 0) } > 0;
    changed && poll.revents & (libc::POLLHUP | libc::POLLERR) != 0
}

/// How far a command is that still runs.
fn note(collected: &Collected, after: Duration, first: bool) -> Vec<u8> {
    let after = match after.as_secs() {
        0..=9 => format!("{:.1}", after.as_secs_f64()).trim_end_matches(".0").to_string(),
        seconds => seconds.to_string(),
    };
    let mut out = format!(
        "{} still running after {after} s, {} lines so far",
        names::note(),
        collected.lines
    );
    if let (true, Some(path)) = (first, collected.path()) {
        out.push_str(&format!(" (all of them: {})", path.display()));
    }
    out.push_str(&format!(". Last: {}\n", collected.last_line()));
    out.into_bytes()
}

/// What `work` returns, or `None` when it goes wrong or is not done in time.
fn in_time<T: Send + 'static>(at_most: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (sender, done) = sync_channel(1);
    let thread = std::thread::Builder::new().stack_size(STACK);
    thread.spawn(move || sender.send(work())).ok()?;
    done.recv_timeout(at_most).ok()
}

/// What to print at the end.
fn finish(collected: Collected, family: &Family, words: &[String], ended: Ended, keep: &Keep) -> Vec<u8> {
    if !collected.whole() {
        return ends(&collected);
    }
    let collected = Arc::new(collected);
    let (whole, family, words, keep) = (collected.clone(), family.clone(), words.to_vec(), keep.clone());
    let shorter = in_time(SHORTEN_AT_MOST, move || shorter(&whole, &family, &words, ended, &keep));
    match shorter.flatten() {
        Some(text) => text.into_bytes(),
        None => collected.bytes.clone(),
    }
}

/// The shorter output with its closing line; a whole one that Codex will cut
/// says where all of it is. `None`: print it as it is.
fn shorter(collected: &Collected, family: &Family, words: &[String], ended: Ended, keep: &Keep) -> Option<String> {
    let bytes = &collected.bytes;
    let text = std::str::from_utf8(bytes).ok()?;
    let path = |kept: Option<PathBuf>| {
        collected
            .path()
            .map(Path::to_path_buf)
            .or(kept)
            .map(|p| p.display().to_string())
    };
    // Counted once, and not at all when nothing asks for it.
    let tokens = LazyCell::new(|| count(text));
    let short = shorten(family, words, text, ended).and_then(|short| {
        // Worked out before anything is written; the name has the same length.
        closed(&short, *tokens, path(Some(keep.name(bytes))).as_deref())?;
        closed(&short, *tokens, path(keep.save(bytes)).as_deref())
    });
    short.or_else(|| {
        // Every token is a byte or more: most outputs are ruled out by their length.
        if text.len() <= CODEX_CUT || *tokens <= CODEX_CUT {
            return None;
        }
        Some(whole_but_cut(text, &path(keep.save(bytes))?))
    })
}

/// An output that stays whole but is more than Codex shows: Codex will cut it
/// in the middle, and a last line says where all of it is.
fn whole_but_cut(text: &str, path: &str) -> String {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{} the whole output is in {path}\n", names::note()));
    out
}

/// The start and the end of an output too large to keep in memory: whole
/// lines, or parts of one that is longer than what is printed.
fn ends(collected: &Collected) -> Vec<u8> {
    let start = &collected.bytes[..collected.bytes.len().min(ENDS)];
    let start = match start.iter().rposition(|b| *b == b'\n') {
        Some(end) => &start[..=end],
        None => &start[..start.iter().rposition(|b| *b & 0xc0 != 0x80).unwrap_or(0)],
    };
    let tail: Vec<u8> = collected.tail.iter().copied().collect();
    let line = tail.iter().position(|b| *b == b'\n').map(|end| end + 1);
    let tail = match line.filter(|from| *from < tail.len()) {
        Some(from) => &tail[from..],
        None => &tail[tail.iter().position(|b| *b & 0xc0 != 0x80).unwrap_or(0)..],
    };
    let mut out = start.to_vec();
    out.extend(
        format!(
            "\n{} {} bytes left out here, not searched for errors\n\n",
            names::note(),
            collected.total - (start.len() + tail.len()) as u64
        )
        .into_bytes(),
    );
    out.extend(tail);
    if out.last() != Some(&b'\n') {
        out.push(b'\n');
    }
    // About four bytes to a token; the output is too large to count.
    let tokens = |bytes: u64| usize::try_from(bytes / 4).unwrap_or(usize::MAX);
    let shown = tokens(out.len() as u64);
    out.extend(
        wrapped::line(
            "the start and the end of a very long output",
            shown,
            tokens(collected.total),
            collected.place().as_deref(),
        )
        .into_bytes(),
    );
    out.push(b'\n');
    out
}

/// Print to standard output. Nobody may be reading any more; the command's
/// exit code still counts.
fn print(bytes: &[u8]) {
    // SAFETY: standard output is open as long as this process, and the file made
    // from it is never dropped, which would close it.
    let mut out = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
    let mut left = bytes;
    while !left.is_empty() {
        match out.write(left) {
            Ok(0) => return,
            Ok(n) => left = &left[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // A program before this one in the same line can leave the pipe so
            // that it does not wait for its reader: wait here.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let mut poll = libc::pollfd {
                    fd: 1,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: `poll` is given one entry, which it reads and writes.
                unsafe {
                    libc::poll(&mut poll, 1, 1000);
                }
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn run(command: &[&str]) -> (Collected, Option<ExitStatus>) {
        let (sender, events) = sync_channel(QUEUE);
        let (mut child, reader) = start(&args(command)).unwrap();
        std::thread::spawn(move || read_all(reader, &sender, &AtomicBool::new(false)));
        let mut collected = Collected::new();
        let nowhere = Keep::in_folders(Vec::new());
        let status = follow(
            &mut child,
            &events,
            &mut collected,
            &nowhere,
            60_000,
            &AtomicBool::new(false),
        );
        (collected, status)
    }

    fn with(text: &str) -> Collected {
        let mut collected = Collected::new();
        collected.add(text.as_bytes(), &Keep::in_folders(Vec::new()));
        collected
    }

    const ENDED: Ended = Ended {
        exit: Some(0),
        nested: false,
    };

    #[test]
    fn the_output_and_the_exit_code_are_the_commands() {
        let (collected, status) = run(&["sh", "-c", "printf 'a\\nb'; exit 3"]);
        assert_eq!(collected.bytes, b"a\nb");
        assert_eq!(collected.lines, 1);
        assert_eq!(status.unwrap().code(), Some(3));
        let (_, status) = run(&["sh", "-c", "kill -9 $$"]);
        assert_eq!(status.unwrap().signal(), Some(9));
    }

    #[test]
    fn a_process_left_behind_does_not_hold_the_end_up() {
        let at = Instant::now();
        let (collected, status) = run(&["sh", "-c", "echo done; sleep 20 & exit 0"]);
        assert_eq!(collected.bytes, b"done\n");
        assert_eq!(status.unwrap().code(), Some(0));
        assert!(at.elapsed() < Duration::from_secs(4), "{:?}", at.elapsed());
    }

    #[test]
    fn a_program_that_is_no_file_goes_through_the_shell() {
        let (_, status) = run(&["argus_no_such_program", "a b"]);
        assert_eq!(status.unwrap().code(), Some(127));
    }

    #[test]
    fn a_short_form_names_the_file_that_has_it_all() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = Keep::in_folders(vec![tmp.path().to_path_buf()]);
        let text: String = (0..30)
            .map(|n| format!("commit {n:040x}\nAuthor: Ada <ada@example.com>\nDate:   Mon Dec 21 10:00:00 2026 +0900\n\n    Subject {n}\n\n"))
            .collect();
        let words = ["git".to_string(), "log".to_string()];
        let out = finish(with(&text), &Family::GitLog, &words, ENDED, &keep);
        let out = String::from_utf8(out).unwrap();
        let path = out.trim_end().rsplit(' ').next().unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), text, "{out}");
        assert_eq!(wrapped::marks(&out).len(), 1);
        // The same output is the same text again.
        assert_eq!(
            finish(with(&text), &Family::GitLog, &words, ENDED, &keep),
            out.as_bytes()
        );
        // Without a place for the file the line says how to get it whole.
        let nowhere = Keep::in_folders(Vec::new());
        let out = finish(with(&text), &Family::GitLog, &words, ENDED, &nowhere);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.ends_with("whole output: run it again with ARGUS_RAW=1 in front\n"),
            "{out}"
        );
    }

    #[test]
    fn what_has_no_shorter_form_is_printed_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = Keep::in_folders(vec![tmp.path().to_path_buf()]);
        let words = ["git".to_string(), "log".to_string()];
        for bytes in [&b"fatal: not a git repository\n"[..], b"", b"\xff\xfe not text \x00"] {
            let mut collected = Collected::new();
            collected.add(bytes, &keep);
            assert_eq!(finish(collected, &Family::GitLog, &words, ENDED, &keep), bytes);
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "nothing was kept");
        // More than Codex shows: whole, and where it is.
        let long = "something else than a log\n".repeat(5000);
        let out = String::from_utf8(finish(with(&long), &Family::GitLog, &words, ENDED, &keep)).unwrap();
        let line = out.strip_prefix(long.as_str()).unwrap();
        assert!(line.starts_with("argus: the whole output is in "), "{line}");
        assert!(wrapped::marks(&out).is_empty());
    }

    #[test]
    fn a_reader_that_fails_or_takes_too_long_is_not_waited_for() {
        let at = Instant::now();
        let soon = Duration::from_millis(20);
        assert_eq!(in_time(soon, || std::thread::sleep(Duration::from_secs(20))), None);
        assert!(at.elapsed() < Duration::from_secs(10));
        let long = Duration::from_secs(20);
        assert_eq!(in_time(long, || [1, 2].iter().map(|n| 3 / (n - 1)).sum::<i32>()), None);
        assert!(at.elapsed() < Duration::from_secs(10));
        assert_eq!(in_time(long, || 3), Some(3));
    }

    #[test]
    fn a_very_large_output_keeps_its_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = Keep::in_folders(vec![tmp.path().to_path_buf()]);
        let mut collected = Collected::new();
        let line = format!("{}\n", "x".repeat(1023));
        let chunk = line.repeat(1024);
        collected.add(b"first line\n", &keep);
        for _ in 0..(IN_MEMORY / chunk.len() + 2) {
            collected.add(chunk.as_bytes(), &keep);
        }
        collected.add(b"last line\n", &keep);
        assert!(!collected.whole());
        let out = String::from_utf8(ends(&collected)).unwrap();
        assert!(out.starts_with("first line\nxxx"));
        assert!(out.contains("last line\nargus: the start and the end of a very long output; "));
        assert!(out.len() < 3 * ENDS);
        let path = collected.path().unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), collected.total);
        assert_eq!(wrapped::marks(&out).len(), 1);
        // Larger than its file may get: the line says that it has only the start.
        collected.total = FILE_LIMIT + 1;
        let out = String::from_utf8(ends(&collected)).unwrap();
        assert!(out.ends_with(".txt (its first 64 MB)\n"), "{out}");
    }

    #[test]
    fn a_very_long_line_keeps_its_ends_too() {
        let mut collected = Collected::new();
        let nowhere = Keep::in_folders(Vec::new());
        collected.add("é".repeat(IN_MEMORY / 2).as_bytes(), &nowhere);
        collected.add(format!("{} THE END\n", "é".repeat(ENDS)).as_bytes(), &nowhere);
        let out = String::from_utf8(ends(&collected)).unwrap();
        assert!(
            out.starts_with("éé") && out.contains("éé THE END\nargus: "),
            "{}",
            out.len()
        );
    }

    #[test]
    fn a_command_with_a_group_of_its_own_is_told_apart() {
        for own in [false, true] {
            let mut sleep = Command::new("sleep");
            sleep.arg("20");
            if own {
                sleep.process_group(0);
            }
            let mut child = sleep.spawn().unwrap();
            let pid = libc::pid_t::try_from(child.id()).unwrap();
            assert_eq!(has_own_group(pid), own);
            send(pid, SIGTERM);
            assert_eq!(child.wait().unwrap().signal(), Some(SIGTERM));
        }
    }

    #[test]
    fn notes_come_later_and_later() {
        let times = |first: u64| {
            let all = std::iter::successors(Some(first), |at| Some(note_after(*at)));
            all.take(6).collect::<Vec<_>>()
        };
        assert_eq!(times(8_000), [8_000, 25_000, 55_000, 115_000, 175_000, 235_000]);
        assert_eq!(times(800), [800, 8_000, 25_000, 55_000, 115_000, 175_000]);
        assert_eq!(times(24_000), [24_000, 55_000, 115_000, 175_000, 235_000, 295_000]);
        let mut collected = with("one\n\u{1b}[32mtwo\u{1b}[0m of 3\n\n");
        collected.no_file = true;
        assert_eq!(
            note(&collected, Duration::from_secs(8), true),
            b"argus: still running after 8 s, 3 lines so far. Last: two of 3\n"
        );
        let soon = String::from_utf8(note(&collected, Duration::from_millis(812), true)).unwrap();
        assert!(soon.starts_with("argus: still running after 0.8 s, "), "{soon}");
    }

    #[test]
    fn pipes_are_told_from_files() {
        let (reader, writer) = pipe().unwrap();
        assert!(is_pipe(reader.as_raw_fd()) && is_pipe(writer.as_raw_fd()));
        let file = tempfile::tempfile().unwrap();
        assert!(!is_pipe(file.as_raw_fd()));
        let null = File::open("/dev/null").unwrap();
        assert!(!is_pipe(null.as_raw_fd()));
        assert!(!is_pipe(-1));
    }

    #[test]
    fn a_pipe_that_nobody_reads_is_noticed() {
        let (reader, writer) = pipe().unwrap();
        assert!(!is_unread(writer.as_raw_fd()));
        drop(reader);
        assert!(is_unread(writer.as_raw_fd()));
    }

    #[test]
    fn a_command_nobody_reads_ends_as_it_would_alone() {
        let (sender, _events) = sync_channel(QUEUE);
        let endless = "while :; do echo line; done";
        let (mut child, reader) = start(&args(&["sh", "-c", endless])).unwrap();
        read_all(reader, &sender, &AtomicBool::new(true));
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGPIPE));
    }

    #[test]
    fn a_full_disk_leaves_no_part_of_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run-1-1.txt");
        std::fs::write(&path, "part").unwrap();
        let mut collected = with("some lines\n");
        // A file that cannot be written to, as on a full disk.
        collected.file = Some((File::open(&path).unwrap(), path.clone()));
        collected.add(b"more\n", &Keep::in_folders(Vec::new()));
        assert!(collected.no_file && collected.path().is_none() && !path.exists());
        assert_eq!(collected.bytes, b"some lines\nmore\n");
    }
}
