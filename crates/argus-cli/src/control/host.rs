//! Everything the control commands do to the machine outside their own files: the programs
//! they run (launchctl, lsof, ps, codex, codesign, tar, git, plutil, the install script), the
//! background daemon they start, the signal that stops one, the daemon's `/health` and the
//! clock. [`System`] is the real machine; tests use a stand-in, so they never call launchctl
//! or Codex.

use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// `launchctl`: loads, starts and stops the LaunchAgent.
pub const LAUNCHCTL: &str = "/bin/launchctl";
/// `lsof`: the process that listens on the daemon's port.
pub const LSOF: &str = "/usr/sbin/lsof";
/// `ps`: the command line of that process.
pub const PS: &str = "/bin/ps";
/// `codesign`: checks the signature of a downloaded binary, and makes an ad hoc one.
pub const CODESIGN: &str = "/usr/bin/codesign";
/// `tar`: unpacks a downloaded release.
pub const TAR: &str = "/usr/bin/tar";
/// `bash`: runs the install script of a source checkout.
pub const BASH: &str = "/bin/bash";
/// `plutil`: reads a value of a property list, binary or not (Codex's managed preferences).
pub const PLUTIL: &str = "/usr/bin/plutil";

/// What a finished program printed, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The exit code; `None` when it could not be started or was killed by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    #[cfg(test)]
    pub fn new(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            code: Some(code),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
        }
    }

    /// A program that could not be started at all.
    pub fn not_started(why: impl std::fmt::Display) -> Output {
        Output {
            code: None,
            stdout: String::new(),
            stderr: why.to_string(),
        }
    }

    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// Why it failed, in one line: the first line of stderr, else of stdout, else the exit code.
    pub fn why(&self) -> String {
        let first = |text: &str| text.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string);
        first(&self.stderr)
            .or_else(|| first(&self.stdout))
            .unwrap_or_else(|| match self.code {
                Some(code) => format!("exit code {code}"),
                None => "it did not finish".to_string(),
            })
    }
}

/// The machine, as the control commands see it.
pub trait Host {
    /// The user id that names the launchd domain `gui/<uid>`.
    fn uid(&self) -> u32;
    /// Run a program to its end and collect what it printed. Its stdin is empty.
    fn run(&self, program: &str, args: &[String], cwd: Option<&Path>) -> Output;
    /// As [`Host::run`], from the home folder, and ended when it takes longer than `limit`.
    fn run_for(&self, program: &str, args: &[String], limit: Duration) -> Output;
    /// Run a program to its end with its output sent to this process's stderr (stdout stays
    /// free for the one JSON object). Returns the exit code.
    fn run_to_stderr(&self, program: &str, args: &[String], cwd: Option<&Path>) -> io::Result<Option<i32>>;
    /// Start a program that outlives this one: its own process group, `cwd` as its folder,
    /// stdout and stderr appended to `log`, stdin empty, and nothing in its environment of a Codex
    /// or Claude Code session this was started from. Returns its process id.
    fn spawn_detached(&self, program: &Path, args: &[String], cwd: &Path, log: &Path) -> io::Result<u32>;
    /// Ask a process to stop (SIGTERM).
    fn terminate(&self, pid: u32) -> io::Result<()>;
    /// End a process that does not end when it is asked to (SIGKILL).
    fn kill(&self, pid: u32) -> io::Result<()>;
    /// The JSON object `GET <url>/health` answers with, `None` when nothing answers so.
    fn health(&self, url: &str) -> Option<Value>;
    /// Where a program the user installed is, looked up on PATH and in the usual folders.
    fn find_program(&self, name: &str) -> Option<PathBuf>;
    fn sleep(&self, duration: Duration);
    /// From here on Ctrl-C and a closed terminal window do not end this program.
    fn hold_signals(&self);
}

/// The real machine.
pub struct System;

#[cfg(unix)]
fn signal(pid: u32, signal: libc::c_int) -> io::Result<()> {
    let pid = libc::pid_t::try_from(pid).map_err(|_| io::Error::other("no such process id"))?;
    // SAFETY: kill only sends a signal to the process id given.
    match unsafe { libc::kill(pid, signal) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(not(unix))]
fn no_signals() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "signals are sent on Unix only")
}

impl System {
    /// An absolute program path that does not exist here (Linux keeps lsof and ps elsewhere)
    /// is looked up by its name on PATH.
    fn program(program: &str) -> PathBuf {
        let path = Path::new(program);
        if path.is_absolute() && !path.exists() {
            if let Some(name) = path.file_name() {
                return PathBuf::from(name);
            }
        }
        path.to_path_buf()
    }

    /// A program found by its full path runs with its own folder first on PATH: `codex`
    /// installed with npm is a script for `node` beside it, and an app opened from Finder
    /// has only the system's folders on PATH.
    fn command(program: &str, args: &[String], cwd: Option<&Path>) -> Command {
        let program = Self::program(program);
        let mut command = Command::new(&program);
        if program.is_absolute() {
            command.env("PATH", argus_core::programs::path_for(&program));
        }
        // Without such a locale, which an app opened from Finder does not have, `ps` writes a
        // folder like `Büro` in a form that names no folder.
        if program == Path::new(PS) {
            command.env("LC_ALL", "en_US.UTF-8");
        }
        command.args(args).stdin(Stdio::null());
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        command
    }
}

impl Host for System {
    fn uid(&self) -> u32 {
        #[cfg(unix)]
        {
            // SAFETY: getuid has no preconditions and cannot fail.
            unsafe { libc::getuid() }
        }
        #[cfg(not(unix))]
        {
            0
        }
    }

    fn run(&self, program: &str, args: &[String], cwd: Option<&Path>) -> Output {
        match Self::command(program, args, cwd).output() {
            Ok(out) => Output {
                code: out.status.code(),
                stdout: String::from_utf8_lossy(&out.stdout).to_string(),
                stderr: String::from_utf8_lossy(&out.stderr).to_string(),
            },
            Err(e) => Output::not_started(format!("cannot run {program}: {e}")),
        }
    }

    fn run_for(&self, program: &str, args: &[String], limit: Duration) -> Output {
        let home = std::env::home_dir();
        match argus_core::process::output(Self::command(program, args, home.as_deref()), limit) {
            Ok(out) => Output {
                code: Some(i32::from(!out.ok)),
                stdout: out.stdout,
                stderr: out.stderr,
            },
            Err(e) => Output::not_started(e),
        }
    }

    fn run_to_stderr(&self, program: &str, args: &[String], cwd: Option<&Path>) -> io::Result<Option<i32>> {
        let status = Self::command(program, args, cwd)
            .stdout(io::stderr())
            .stderr(io::stderr())
            .status()?;
        Ok(status.code())
    }

    fn spawn_detached(&self, program: &Path, args: &[String], cwd: &Path, log: &Path) -> io::Result<u32> {
        let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let err = out.try_clone()?;
        let mut command = Command::new(program);
        argus_core::programs::clean_env(&mut command);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group: a Ctrl-C in the terminal, or the app quitting, does not reach it.
            command.process_group(0);
        }
        // Not waited for: it keeps running after this process exits.
        Ok(command.spawn()?.id())
    }

    #[cfg(unix)]
    fn terminate(&self, pid: u32) -> io::Result<()> {
        signal(pid, libc::SIGTERM)
    }

    #[cfg(unix)]
    fn kill(&self, pid: u32) -> io::Result<()> {
        signal(pid, libc::SIGKILL)
    }

    #[cfg(not(unix))]
    fn terminate(&self, _pid: u32) -> io::Result<()> {
        Err(no_signals())
    }

    #[cfg(not(unix))]
    fn kill(&self, _pid: u32) -> io::Result<()> {
        Err(no_signals())
    }

    fn health(&self, url: &str) -> Option<Value> {
        let base = argus_bench::ab::daemon_address(url).ok()?;
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                // The daemon is local: an HTTP_PROXY in the environment must not catch it.
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(2)))
                .build(),
        );
        let mut response = agent.get(format!("{base}/health")).call().ok()?;
        if response.status().as_u16() != 200 {
            return None;
        }
        let text = response.body_mut().read_to_string().ok()?;
        serde_json::from_str::<Value>(&text).ok().filter(Value::is_object)
    }

    fn find_program(&self, name: &str) -> Option<PathBuf> {
        match name {
            "codex" => argus_core::programs::find_codex(),
            _ => argus_core::programs::find_program(name),
        }
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn hold_signals(&self) {
        #[cfg(unix)]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGHUP] {
            // A handler and not "ignore", which the daemon started later would inherit.
            let _ = signal_hook::flag::register(signal, std::sync::Arc::default());
        }
    }
}

/// Write `text` to `path` in one step: a new file beside it, then a rename, so a reader never
/// sees half a file. A link at `path` is followed (the file it points to is replaced, the link
/// stays). The file keeps its permissions; a new one gets `new_mode`.
pub fn write_atomic(path: &Path, text: &str, new_mode: u32) -> io::Result<()> {
    use std::io::Write;
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let temp = dir.join(format!(".{name}.argus-{}.tmp", std::process::id()));
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(&target)
            .map(|m| m.permissions().mode() & 0o7777)
            .unwrap_or(new_mode)
    };
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = new_mode;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
pub mod fake {
    //! A stand-in machine: programs answer from a script, every call is recorded.

    use super::*;
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};

    #[derive(Default)]
    pub struct FakeHost {
        /// Answers by a key: the whole call (`launchctl print gui/501/x`), else the program's file
        /// name and its first argument (`launchctl print`), else the file name alone. A queue:
        /// each call takes the next answer, the last one stays.
        pub answers: RefCell<HashMap<String, VecDeque<Output>>>,
        /// Health answers in order; the last one stays.
        pub health: RefCell<VecDeque<Option<Value>>>,
        /// Every call, as one line: `launchctl print gui/501/x`, `spawn /bin/argus serve ...`.
        pub calls: RefCell<Vec<String>>,
        /// What `find_program` finds, by name.
        pub programs: HashMap<String, PathBuf>,
        /// What a program does besides answering, by its file name and arguments: `tar` leaves files.
        pub effect: Option<fn(&str, &[String])>,
    }

    impl FakeHost {
        pub fn new() -> FakeHost {
            FakeHost::default()
        }

        /// Script the answers of `key` (`launchctl print`, `lsof`, `codex`).
        pub fn answer(&self, key: &str, outputs: Vec<Output>) {
            self.answers.borrow_mut().insert(key.to_string(), outputs.into());
        }

        pub fn healths(&self, answers: Vec<Option<Value>>) {
            *self.health.borrow_mut() = answers.into();
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }

        /// The calls that start with `prefix`.
        pub fn calls_to(&self, prefix: &str) -> Vec<String> {
            self.calls().into_iter().filter(|c| c.starts_with(prefix)).collect()
        }

        fn next(&self, key: &str) -> Option<Output> {
            let mut answers = self.answers.borrow_mut();
            let queue = answers.get_mut(key)?;
            if queue.len() > 1 {
                queue.pop_front()
            } else {
                queue.front().cloned()
            }
        }
    }

    fn name(program: &str) -> String {
        Path::new(program)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    impl Host for FakeHost {
        fn uid(&self) -> u32 {
            501
        }

        fn run(&self, program: &str, args: &[String], _cwd: Option<&Path>) -> Output {
            let name = name(program);
            let line = format!("{name} {}", args.join(" ")).trim().to_string();
            self.calls.borrow_mut().push(line.clone());
            if let Some(effect) = &self.effect {
                effect(&name, args);
            }
            let first = args.first().map(String::as_str).unwrap_or_default();
            self.next(&line)
                .or_else(|| self.next(&format!("{name} {first}")))
                .or_else(|| self.next(&name))
                // Unscripted: launchctl knows no such job, lsof lists nothing, the rest succeeds.
                .unwrap_or_else(|| match name.as_str() {
                    "launchctl" if first == "print" => Output::new(113, "", "Could not find service"),
                    "lsof" => Output::new(1, "", ""),
                    _ => Output::new(0, "", ""),
                })
        }

        fn run_for(&self, program: &str, args: &[String], _limit: Duration) -> Output {
            self.run(program, args, None)
        }

        fn run_to_stderr(&self, program: &str, args: &[String], cwd: Option<&Path>) -> io::Result<Option<i32>> {
            Ok(self.run(program, args, cwd).code)
        }

        fn spawn_detached(&self, program: &Path, args: &[String], _cwd: &Path, _log: &Path) -> io::Result<u32> {
            self.calls
                .borrow_mut()
                .push(format!("spawn {} {}", program.display(), args.join(" ")));
            Ok(4242)
        }

        fn terminate(&self, pid: u32) -> io::Result<()> {
            self.calls.borrow_mut().push(format!("terminate {pid}"));
            Ok(())
        }

        /// What is killed listens no more.
        fn kill(&self, pid: u32) -> io::Result<()> {
            self.calls.borrow_mut().push(format!("kill {pid}"));
            self.answer("lsof", vec![Output::new(1, "", "")]);
            Ok(())
        }

        fn health(&self, _url: &str) -> Option<Value> {
            let mut answers = self.health.borrow_mut();
            if answers.len() > 1 {
                answers.pop_front().flatten()
            } else {
                answers.front().cloned().flatten()
            }
        }

        fn find_program(&self, name: &str) -> Option<PathBuf> {
            self.programs.get(name).cloned()
        }

        fn sleep(&self, _duration: Duration) {}

        fn hold_signals(&self) {
            self.calls.borrow_mut().push("hold signals".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::programs::find_program_in;

    /// `codex` from npm is `#!/usr/bin/env node` with `node` in the same folder; with only
    /// the system's folders on PATH it starts when its folder comes first.
    #[cfg(unix)]
    #[test]
    fn a_program_found_by_its_path_finds_what_sits_beside_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let write = |name: &str, text: &str| {
            let path = bin.join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        write("helper-beside", "#!/bin/sh\necho found\n");
        let program = write("tool", "#!/bin/sh\nexec helper-beside\n");
        let command = System::command(program.to_str().unwrap(), &[], None);
        let path = command
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v.map(std::ffi::OsStr::to_os_string))
            .expect("PATH is set");
        assert_eq!(std::env::split_paths(&path).next().as_deref(), Some(bin.as_path()));
        let out = System.run(program.to_str().unwrap(), &[], None);
        assert_eq!((out.code, out.stdout.trim()), (Some(0), "found"), "{}", out.stderr);
        // A program named without a path keeps the PATH as it is.
        let plain = System::command("sh", &[], None);
        assert!(plain.get_envs().all(|(k, _)| k != "PATH"));
    }

    #[cfg(unix)]
    #[test]
    fn a_detached_program_is_no_part_of_an_agents_session() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        // As when Argus is started from Codex; nothing in these tests reads it.
        std::env::set_var("CODEX_THREAD_ID", "thread-1");
        let args = ["-c", "env; echo end"].map(String::from);
        System
            .spawn_detached(Path::new("/bin/sh"), &args, dir.path(), &log)
            .unwrap();
        let read = || std::fs::read_to_string(&log).unwrap();
        for _ in 0..200 {
            if read().ends_with("end\n") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let env = read();
        assert!(env.contains("PATH=") && env.ends_with("end\n"), "{env}");
        assert!(!env.contains("CODEX_THREAD_ID"), "{env}");
    }

    #[test]
    fn why_prefers_stderr_then_stdout_then_the_code() {
        assert_eq!(Output::new(5, "out\n", "\n  boom \nmore").why(), "boom");
        assert_eq!(Output::new(5, "\nout", "").why(), "out");
        assert_eq!(Output::new(5, "", "").why(), "exit code 5");
        assert!(Output::new(0, "", "").ok());
        assert!(!Output::not_started("no such file").ok());
    }

    #[cfg(unix)]
    #[test]
    fn programs_are_found_on_path_then_in_the_usual_folders() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let make = |p: &Path| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let empty = std::ffi::OsString::from(home.path().join("nothing"));
        assert_eq!(find_program_in("codex-test-x", Some(&empty), Some(home.path())), None);
        let old = home.path().join(".nvm/versions/node/v9.11.2/bin/codex-test-x");
        let new = home.path().join(".nvm/versions/node/v22.12.0/bin/codex-test-x");
        make(&old);
        make(&new);
        assert_eq!(
            find_program_in("codex-test-x", Some(&empty), Some(home.path())),
            Some(new)
        );
        let local = home.path().join(".local/bin/codex-test-x");
        make(&local);
        assert_eq!(
            find_program_in("codex-test-x", Some(&empty), Some(home.path())),
            Some(local)
        );
        let on_path = home.path().join("bin/codex-test-x");
        make(&on_path);
        let path = std::ffi::OsString::from(home.path().join("bin"));
        assert_eq!(
            find_program_in("codex-test-x", Some(&path), Some(home.path())),
            Some(on_path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_atomic_write_keeps_the_mode_and_follows_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("sub/config.toml");
        write_atomic(&fresh, "a = 1\n", 0o600).unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "a = 1\n");
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o600);

        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&fresh, "a = 2\n", 0o600).unwrap();
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o640);

        let link = dir.path().join("link.toml");
        std::os::unix::fs::symlink(&fresh, &link).unwrap();
        write_atomic(&link, "a = 3\n", 0o600).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "a = 3\n");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("sub"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
