//! Child processes in a group of their own: signals that reach what a child
//! started too, and helper commands with a time limit.

use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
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

/// The folder for files that Argus writes for git and removes in a moment: `argus-<uid>` in the
/// temporary folder, which only this user can open. It is closed to an agent that works for a
/// team's workspace, as the kept outputs in it are. The temporary folder itself, where no such
/// folder can be had.
pub fn scratch_dir() -> PathBuf {
    let temp = std::env::temp_dir();
    #[cfg(unix)]
    {
        // SAFETY: geteuid takes nothing and cannot fail.
        let dir = temp.join(format!("argus-{}", unsafe { libc::geteuid() }));
        if private_dir(&dir).is_ok() {
            return dir;
        }
    }
    temp
}

/// Make the folder `dir`, which only this user can open. An error where something else has that
/// name: in a temporary folder everybody can make files.
#[cfg(unix)]
pub fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // Several may do this at the same time: what counts is what is there after.
    let made = std::fs::DirBuilder::new().mode(0o700).create(dir);
    let Ok(about) = std::fs::symlink_metadata(dir) else {
        return made;
    };
    // SAFETY: geteuid takes nothing and cannot fail.
    let user = unsafe { libc::geteuid() };
    match about.is_dir() && about.uid() == user && about.mode() & 0o077 == 0 {
        true => Ok(()),
        false => Err(Error::new(
            ErrorKind::PermissionDenied,
            format!("{} is not a folder that only you can open", dir.display()),
        )),
    }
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

/// Held by who starts a program, and alone by a helper that looks at the open files of others.
///
/// macOS gives a program that is started a copy of every open file and closes most copies in the
/// same call. When somebody looks at the copy of a socket in that moment, as `lsof` does, macOS
/// marks the socket itself as closing, and it is the one that this process has too. The
/// descriptor stays open, but whoever waits at the socket gets an error, now and each time
/// after: "Bad file descriptor" for who reads, "Software caused connection abort" for who takes
/// connections. No code of this process closes anything there.
static STARTS: RwLock<()> = RwLock::new(());

/// Start `command`, but not while a helper of [`output_alone`] looks. Everything that the
/// daemon starts is started here.
pub fn spawn(command: &mut Command) -> Result<Child> {
    let _starts = STARTS.read().unwrap_or_else(PoisonError::into_inner);
    command.spawn()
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

/// When the process `id` began, in seconds and microseconds: its number goes to another one
/// some time after its end, and by this nobody takes that one for it. `None` when there is no
/// such process of this user, and where the system is not asked.
#[cfg(target_os = "macos")]
pub fn began(id: u32) -> Option<(u64, u64)> {
    let id = libc::pid_t::try_from(id).ok().filter(|id| *id > 1)?;
    // SAFETY: an all-zero value of that plain C struct is a valid one.
    let mut about: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&about) as libc::c_int;
    // SAFETY: `about` is live, and the call writes at most `size` bytes to it.
    let written = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, (&raw mut about).cast(), size) };
    (written == size).then_some((about.pbi_start_tvsec, about.pbi_start_tvusec))
}

#[cfg(not(target_os = "macos"))]
pub fn began(_id: u32) -> Option<(u64, u64)> {
    None
}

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
pub fn output(command: Command, limit: Duration) -> Result<Output> {
    output_of(command, limit, spawn)
}

/// The same for a helper that looks at the open files of all programs. Nothing is started by
/// [`spawn`] until it has ended, and it waits for what is being started.
pub fn output_alone(command: Command, limit: Duration) -> Result<Output> {
    let _alone = STARTS.write().unwrap_or_else(PoisonError::into_inner);
    output_of(command, limit, Command::spawn)
}

fn output_of(mut command: Command, limit: Duration, start: fn(&mut Command) -> Result<Child>) -> Result<Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    own_group(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = start(&mut command).map_err(|e| Error::new(e.kind(), format!("cannot run {name}: {e}")))?;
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

    #[cfg(unix)]
    #[test]
    fn only_its_user_opens_the_folder_for_scratch_files() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch_dir();
        let about = std::fs::symlink_metadata(&dir).unwrap();
        assert_eq!(
            dir.parent(),
            Some(std::env::temp_dir().as_path())
                .map(|t| std::path::Path::new(t.to_str().unwrap().trim_end_matches('/')))
        );
        assert!(about.is_dir() && about.mode() & 0o077 == 0, "{}", dir.display());
        assert_eq!(
            dir.file_name().unwrap().to_str().unwrap(),
            format!("argus-{}", about.uid())
        );
        assert_eq!(scratch_dir(), dir);
    }

    #[test]
    fn a_private_folder_is_not_taken_from_somebody_else() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let at = |name: &str| temp.path().join(name);
        private_dir(&at("own")).unwrap();
        std::fs::write(at("own/x"), "x").unwrap();
        private_dir(&at("own")).unwrap();
        assert!(at("own/x").is_file(), "one that is there stays as it is");

        std::fs::create_dir(at("open")).unwrap();
        std::fs::set_permissions(at("open"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(at("file"), "x").unwrap();
        symlink(at("own"), at("link")).unwrap();
        for other in ["open", "file", "link"] {
            let error = private_dir(&at(other)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{other}");
        }
        assert_eq!(private_dir(&at("no/parent")).unwrap_err().kind(), ErrorKind::NotFound);
    }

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
    fn nothing_is_started_while_a_helper_looks_at_open_files() {
        let temp = tempfile::tempdir().unwrap();
        let looks = temp.path().join("looks");
        let mut look = Command::new("sh");
        look.args(["-c", "touch \"$1\"; sleep 0.4; rm \"$1\"", "sh"])
            .arg(&looks);
        let helper = std::thread::spawn(move || output_alone(look, Duration::from_secs(20)));
        let began = Instant::now();
        while !looks.exists() {
            assert!(began.elapsed() < Duration::from_secs(20), "it was not started");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut child = spawn(&mut Command::new("true")).unwrap();
        assert!(!looks.exists(), "it had ended before");
        assert!(child.wait().unwrap().success());
        assert!(helper.join().unwrap().unwrap().ok);
        // The other way round, and `output` beside others, as before.
        assert!(output(Command::new("true"), Duration::from_secs(20)).unwrap().ok);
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
