//! Child processes in a group of their own: signals that reach what a child
//! started too, and helper commands with a time limit.

use std::io::{Error, ErrorKind, Read, Result};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// How long a child asked to end may take before it is killed, and how long
/// its output is waited for once it is gone.
const END_GRACE: Duration = Duration::from_secs(2);
/// Most a helper command may print.
const OUTPUT_MAX: u64 = 8 * 1024 * 1024;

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

/// What a helper command gave.
#[derive(Debug)]
pub struct Output {
    /// It ended with exit code 0.
    pub ok: bool,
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
    let stdout = collect(child.stdout.take());
    let stderr = collect(child.stderr.take());
    let Some(ok) = wait(&mut child, limit)? else {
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
    // Something the command left behind may keep the pipes open.
    let text = |from: Receiver<Vec<u8>>| {
        let bytes = from.recv_timeout(END_GRACE).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(Output {
        ok,
        stdout: text(stdout),
        stderr: text(stderr),
    })
}

/// Whether the child ended well, or `None` when it still runs after `limit`.
fn wait(child: &mut Child, limit: Duration) -> Result<Option<bool>> {
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.success()));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

fn collect(pipe: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (done, all) = channel();
    if let Some(pipe) = pipe {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.take(OUTPUT_MAX).read_to_end(&mut bytes);
            let _ = done.send(bytes);
        });
    }
    all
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
            (out.ok, out.stdout.as_str(), out.stderr.as_str()),
            (false, "out\n", "err\n")
        );
        let missing = output(Command::new("/no/such/program"), Duration::from_secs(1)).unwrap_err();
        assert!(missing.to_string().contains("cannot run /no/such/program"), "{missing}");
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
