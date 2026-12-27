//! Child processes in a group of their own: signals that reach what a child
//! started too, and helper commands with a time limit.

use std::io::{Error, ErrorKind, Read, Result};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a child asked to end may take before it is killed, and how long
/// its output is waited for once it is gone.
const END_GRACE: Duration = Duration::from_secs(2);
/// Most that is kept of what a helper command prints.
const OUTPUT_MAX: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// What Ctrl-C sends (SIGINT).
    Interrupt,
    /// Ask to end (SIGTERM).
    Term,
    /// End now (SIGKILL).
    Kill,
}

/// Start `command` as the leader of a new process group, so that a signal
/// reaches what it starts and not the daemon.
pub fn own_group(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// Send `signal` to every process of the group `group`.
#[cfg(unix)]
pub fn signal_group(group: i32, signal: Signal) {
    // SAFETY: getpgrp takes nothing and cannot fail.
    let own = unsafe { libc::getpgrp() };
    if group <= 1 || group == own {
        return;
    }
    let number = match signal {
        Signal::Interrupt => libc::SIGINT,
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: killpg takes two integers and touches no memory of this process.
    unsafe { libc::killpg(group, number) };
}

#[cfg(not(unix))]
pub fn signal_group(_group: i32, _signal: Signal) {}

/// Let this process, and what it starts, have as many files open as one program may
/// on macOS. As a service it gets 256, and Codex's server has files open for each chat.
#[cfg(unix)]
pub fn allow_many_files() {
    const MANY: libc::rlim_t = 10_240;
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only use the struct, which outlives them.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return;
        }
        let most = limit.rlim_max.min(MANY);
        if limit.rlim_cur < most {
            limit.rlim_cur = most;
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

#[cfg(not(unix))]
pub fn allow_many_files() {}

/// What a helper command gave.
#[derive(Debug)]
pub struct Output {
    /// It ended with exit code 0.
    pub ok: bool,
    /// The exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Run a helper command to its end, `limit` at most.
pub fn output(mut command: Command, limit: Duration) -> Result<Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    own_group(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::new(e.kind(), format!("cannot run {name}: {e}")))?;
    let stdout = Collected::of(child.stdout.take(), OUTPUT_MAX);
    let stderr = Collected::of(child.stderr.take(), OUTPUT_MAX);
    let Some(status) = wait(&mut child, limit)? else {
        let group = i32::try_from(child.id()).unwrap_or(0);
        // Asked first: git removes a half-made worktree when it is told to end.
        signal_group(group, Signal::Term);
        if wait(&mut child, END_GRACE)?.is_none() {
            signal_group(group, Signal::Kill);
            let _ = child.kill();
            let _ = child.wait();
        }
        let late = format!("{name} took longer than {} s", limit.as_secs());
        return Err(Error::new(ErrorKind::TimedOut, late));
    };
    Ok(Output {
        ok: status.success(),
        code: status.code(),
        stdout: stdout.text(),
        stderr: stderr.text(),
    })
}

/// How the child ended, or `None` when it still runs after `limit`.
fn wait(child: &mut Child, limit: Duration) -> Result<Option<ExitStatus>> {
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// What the pipe of a command gives, read beside it.
pub struct Collected {
    /// `None` once nobody wants it any more.
    bytes: Arc<Mutex<Option<Vec<u8>>>>,
    ended: Receiver<()>,
}

impl Collected {
    /// Read `pipe` to its end and keep its first `most` bytes.
    pub fn of(pipe: Option<impl Read + Send + 'static>, most: usize) -> Collected {
        let (done, ended) = channel();
        let bytes = Arc::new(Mutex::new(Some(Vec::new())));
        if let Some(mut pipe) = pipe {
            let bytes = bytes.clone();
            std::thread::spawn(move || {
                let mut part = vec![0; 64 * 1024];
                // Read to its end, also when no more is kept: a command must not
                // fail because nobody reads what it prints.
                loop {
                    match pipe.read(&mut part) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Some(bytes) = &mut *held(&bytes) {
                                let room = most - bytes.len();
                                bytes.extend_from_slice(&part[..n.min(room)]);
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                let _ = done.send(());
            });
        }
        Collected { bytes, ended }
    }

    /// What came, once the command is over.
    pub fn bytes(self) -> Vec<u8> {
        // Something the command left behind may keep the pipe open: then what
        // came until now is all there is.
        let _ = self.ended.recv_timeout(END_GRACE);
        held(&self.bytes).take().unwrap_or_default()
    }

    fn text(self) -> String {
        String::from_utf8_lossy(&self.bytes()).into_owned()
    }
}

impl Drop for Collected {
    /// What the command left behind may go on printing: nothing keeps that.
    fn drop(&mut self) {
        held(&self.bytes).take();
    }
}

fn held(bytes: &Mutex<Option<Vec<u8>>>) -> MutexGuard<'_, Option<Vec<u8>>> {
    bytes.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_helper_gives_its_output_and_how_it_ended() {
        let mut sh = Command::new("sh");
        sh.args(["-c", "echo out; echo err >&2; exit 3"]);
        let out = output(sh, Duration::from_secs(10)).unwrap();
        assert_eq!(
            (out.ok, out.code, out.stdout.as_str(), out.stderr.as_str()),
            (false, Some(3), "out\n", "err\n")
        );
        let mut killed = Command::new("sh");
        killed.args(["-c", "kill -9 $$"]);
        let out = output(killed, Duration::from_secs(10)).unwrap();
        assert_eq!((out.ok, out.code), (false, None));
        let missing = output(Command::new("/no/such/program"), Duration::from_secs(1)).unwrap_err();
        assert!(missing.to_string().contains("cannot run /no/such/program"), "{missing}");
    }

    #[test]
    fn a_helper_that_prints_more_than_is_kept_ends_well() {
        let mut head = Command::new("head");
        head.args(["-c", "20000000", "/dev/zero"]);
        let out = output(head, Duration::from_secs(30)).unwrap();
        assert_eq!((out.ok, out.stdout.len()), (true, OUTPUT_MAX));
    }

    #[test]
    fn what_a_helper_said_is_there_when_something_it_started_keeps_the_pipe() {
        let mut sh = Command::new("sh");
        sh.args(["-c", "echo out; echo err >&2; sleep 8 & exit 1"]);
        let out = output(sh, Duration::from_secs(10)).unwrap();
        assert_eq!(
            (out.ok, out.stdout.as_str(), out.stderr.as_str()),
            (false, "out\n", "err\n")
        );
    }

    #[test]
    fn a_helper_that_hangs_is_ended() {
        let mut sleep = Command::new("sleep");
        sleep.arg("30");
        let began = Instant::now();
        let late = output(sleep, Duration::from_millis(50)).unwrap_err();
        assert!(late.to_string().contains("sleep took longer"), "{late}");
        assert!(began.elapsed() < Duration::from_secs(10));
    }
}
