//! Running `git` and `gh`: argument arrays only (no shell), a time limit, a
//! bound on what is read, and an end when the review is stopped.

use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Bytes read of a child's output; a diff or a log beyond this is cut.
const MAX_STDOUT: u64 = 16 * 1024 * 1024;
/// Bytes [`stream`] hands over at once, and how many such pieces may wait.
const PIECE: usize = 256 * 1024;
const PIECES: usize = 4;
const MAX_STDERR: u64 = 64 * 1024;
/// How long to wait for the pipes after the child ended: a process it left
/// behind may still hold them.
const PIPES: Duration = Duration::from_secs(2);

/// Set once to stop a run and everything it waits for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);

impl From<Arc<AtomicBool>> for Cancel {
    fn from(flag: Arc<AtomicBool>) -> Cancel {
        Cancel(flag)
    }
}

impl Cancel {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub(crate) fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub(crate) fn flag(&self) -> &AtomicBool {
        &self.0
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_set() {
            bail!("stopped");
        }
        Ok(())
    }
}

/// What a finished child gave.
#[derive(Debug)]
pub(crate) struct Output {
    /// It ended with exit code 0, or its output was cut at the bound.
    pub ok: bool,
    /// The output was cut at the bound: what is not in it may still be there.
    pub cut: bool,
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Run `cmd` to its end. `what` names it in errors (never its arguments). It
/// is killed after `limit`, or when `cancel` is set.
pub(crate) fn run(
    mut cmd: Command,
    what: &str,
    stdin: Option<Vec<u8>>,
    limit: Duration,
    cancel: &Cancel,
) -> Result<Output> {
    cancel.check()?;
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = argus_core::process::spawn(&mut cmd).with_context(|| format!("cannot run {what}"))?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        std::thread::spawn(move || {
            // A child that does not read its input ends with its own error.
            let _ = pipe.write_all(&bytes);
        });
    }
    let stdout = read_all(child.stdout.take(), MAX_STDOUT);
    let stderr = read_all(child.stderr.take(), MAX_STDERR);
    let status = wait(&mut child, what, limit, Instant::now() + limit, cancel)?;
    let stdout = stdout.recv_timeout(PIPES).unwrap_or_default();
    let stderr = stderr.recv_timeout(PIPES).unwrap_or_default();
    let cut = stdout.len() as u64 == MAX_STDOUT;
    Ok(Output {
        ok: status.success() || cut,
        cut,
        code: status.code(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).trim().to_string(),
    })
}

/// Wait for the end of `child`; it is killed at `deadline`, or when `cancel`
/// is set. `limit` is only for the error's words.
fn wait(child: &mut Child, what: &str, limit: Duration, deadline: Instant, cancel: &Cancel) -> Result<ExitStatus> {
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline || cancel.is_set() {
            let _ = child.kill();
            let _ = child.wait();
            cancel.check()?;
            bail!("{what} took longer than {} s", limit.as_secs());
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    }
}

/// Run `cmd` and hand its output to `each` piece by piece, for what is too
/// much to keep. It ends early, and well, once `each` returns false. The
/// limits are those of [`run`].
pub(crate) fn stream(
    mut cmd: Command,
    what: &str,
    limit: Duration,
    cancel: &Cancel,
    each: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<()> {
    cancel.check()?;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = argus_core::process::spawn(&mut cmd).with_context(|| format!("cannot run {what}"))?;
    let deadline = Instant::now() + limit;
    let stderr = read_all(child.stderr.take(), MAX_STDERR);
    let (send, pieces) = mpsc::sync_channel::<Vec<u8>>(PIECES);
    let mut pipe = child.stdout.take();
    std::thread::spawn(move || {
        while let Some(pipe) = &mut pipe {
            let mut piece = Vec::with_capacity(PIECE);
            let read = pipe.take(PIECE as u64).read_to_end(&mut piece);
            // Nobody listens any more: the pipe closes, and the child ends by itself.
            if read.is_err() || piece.is_empty() || send.send(piece).is_err() {
                break;
            }
        }
    });
    let mut wanted = true;
    while wanted && Instant::now() < deadline && !cancel.is_set() {
        match pieces.recv_timeout(Duration::from_millis(20)) {
            Ok(piece) => wanted = each(&piece),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if !wanted {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(());
    }
    let status = wait(&mut child, what, limit, deadline, cancel)?;
    if !status.success() {
        let why = stderr.recv_timeout(PIPES).unwrap_or_default();
        bail!("{what} failed: {}", String::from_utf8_lossy(&why).trim());
    }
    Ok(())
}

/// Read a pipe on its own thread, up to `max` bytes; then it is closed.
fn read_all(pipe: Option<impl Read + Send + 'static>, max: u64) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            let _ = pipe.take(max).read_to_end(&mut bytes);
        }
        let _ = send.send(bytes);
    });
    receive
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[test]
    fn output_exit_code_and_stdin() {
        let out = run(
            sh("cat; echo no >&2; exit 3"),
            "sh",
            Some(b"hi".to_vec()),
            Duration::from_secs(10),
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!((out.ok, out.code, out.text().as_str()), (false, Some(3), "hi"));
        assert_eq!(out.stderr, "no");
    }

    #[test]
    fn a_long_output_is_handed_over_piece_by_piece() {
        let limit = Duration::from_secs(20);
        let mut bytes = 0;
        let all = stream(
            sh("head -c 3000000 /dev/zero"),
            "sh",
            limit,
            &Cancel::default(),
            &mut |p| {
                bytes += p.len();
                true
            },
        );
        assert!(all.is_ok() && bytes == 3_000_000, "{bytes}: {all:?}");
        // Enough was read of what has no end.
        let began = Instant::now();
        let some = stream(sh("cat /dev/zero"), "sh", limit, &Cancel::default(), &mut |_| false);
        assert!(some.is_ok() && began.elapsed() < Duration::from_secs(10), "{some:?}");
        let failed = stream(sh("echo no >&2; exit 2"), "sh", limit, &Cancel::default(), &mut |_| {
            true
        });
        assert_eq!(failed.unwrap_err().to_string(), "sh failed: no");
        let late = stream(
            sh("cat /dev/zero"),
            "sh",
            Duration::from_millis(50),
            &Cancel::default(),
            &mut |_| true,
        );
        assert!(late.unwrap_err().to_string().contains("took longer"));
    }

    #[test]
    fn a_child_is_killed_when_late_or_stopped() {
        let began = Instant::now();
        let late = run(
            sh("sleep 30"),
            "sh",
            None,
            Duration::from_millis(50),
            &Cancel::default(),
        );
        assert!(late.unwrap_err().to_string().contains("took longer"));
        let cancel = Cancel::default();
        let setter = cancel.clone();
        std::thread::spawn(move || setter.cancel());
        let stopped = run(sh("sleep 30"), "sh", None, Duration::from_secs(60), &cancel);
        assert_eq!(stopped.unwrap_err().to_string(), "stopped");
        assert!(began.elapsed() < Duration::from_secs(10));
    }
}
