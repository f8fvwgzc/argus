//! The variables of the user's terminal. A commit starts programs of the user's:
//! hooks, a signing program, git-lfs. Codex takes the key of a company's gateway
//! from a variable and starts tool servers by their name. All of it works with
//! what the start files of the shell set, and a daemon that launchd or systemd
//! started has none of it, not even the folder of `node` on its PATH.

use crate::process::output;
use crate::programs::{clean_env, path_with};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Names and values, as a child gets them.
pub type Variables = Vec<(String, OsString)>;

/// The last answer of the shell, and when that was.
type Known = Option<(Instant, Option<Variables>)>;
static KNOWN: Mutex<Known> = Mutex::new(None);
/// Held while the shell is asked, which takes a second or more. Who only needs the last
/// answer does not wait for it.
static ASKS: Mutex<()> = Mutex::new(());
const KEPT: Duration = Duration::from_secs(600);
/// The same while a program is missing, which the user may just install.
const KEPT_WHILE_MISSING: Duration = Duration::from_secs(60);

/// Some start files take seconds.
const LIMIT: Duration = Duration::from_secs(15);
/// What a start file prints comes before it.
const MARK: &str = "argus-variables";
/// They say where that shell was started, or would lead git to another place
/// than the worktree of a step.
const NOT_TAKEN: [&str; 7] = [
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
];
/// Where a request to an `http` address goes instead.
const PROXIES: [&str; 4] = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"];

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a new terminal of the user's has set. `None` when this process has it
/// already, as a shell started it, or when the shell does not say.
pub fn variables() -> Option<Variables> {
    heard_within(KEPT)
}

fn heard_within(kept: Duration) -> Option<Variables> {
    if std::env::var_os("SHLVL").is_some() {
        return None;
    }
    let shell = || ask(Path::new(&std::env::var_os("SHELL")?), LIMIT);
    renewed(&KNOWN, &ASKS, kept, shell)
}

/// What is `known`, asked for again after a while, by one at a time. What was heard before still
/// holds when the shell does not say it this time.
fn renewed(
    known: &Mutex<Known>,
    asks: &Mutex<()>,
    kept: Duration,
    ask: impl FnOnce() -> Option<Variables>,
) -> Option<Variables> {
    let last = || {
        let known = lock(known);
        let (_, all) = known.as_ref().filter(|(at, _)| at.elapsed() < kept)?;
        Some(all.clone())
    };
    if let Some(all) = last() {
        return all;
    }
    let _asks = lock(asks);
    // Somebody else may have asked meanwhile.
    if let Some(all) = last() {
        return all;
    }
    let said = ask();
    let mut known = lock(known);
    let before = known.take().and_then(|(_, all)| all);
    known.insert((Instant::now(), said.or(before))).1.clone()
}

fn path_in(all: Option<&Variables>) -> Option<OsString> {
    all?.iter().find(|one| one.0 == "PATH").map(|one| one.1.clone())
}

/// The PATH of the user's terminal as it was last heard. The shell is asked only when nothing
/// is known yet. `None` as for [`variables`].
pub fn path() -> Option<OsString> {
    let last = lock(&KNOWN).as_ref().map(|(_, all)| path_in(all.as_ref()));
    last.unwrap_or_else(|| path_in(variables().as_ref()))
}

/// The same for a program that is not there: the shell is asked again soon.
pub fn path_now() -> Option<OsString> {
    path_in(heard_within(KEPT_WHILE_MISSING).as_ref())
}

/// Something was missing: the user may set it before the next try.
pub fn forget() {
    // An answer that is on its way is from before.
    let _asks = lock(&ASKS);
    *lock(&KNOWN) = None;
}

/// Whether [`path`] answers at once.
pub fn is_heard() -> bool {
    std::env::var_os("SHLVL").is_some() || lock(&KNOWN).is_some()
}

/// Whether Codex failed because a variable is not set that its settings name.
pub fn is_missing(error: &str) -> bool {
    error.contains("Missing environment variable")
}

/// Let `command`, which runs `program`, start as in the terminal these variables
/// are from, or with those of this process. But what it asks of this machine
/// never goes through a proxy, as Argus is there, and Codex's folder is the one
/// this process knows, as Argus reads the settings in it. Call it before setting
/// the variables the child needs, as it replaces them all.
pub fn start_in(terminal: Option<&Variables>, command: &mut Command, program: &Path) {
    let value = |name: &str| match terminal {
        Some(all) => all.iter().find(|one| one.0 == name).map(|one| one.1.clone()),
        None => std::env::var_os(name),
    };
    match terminal {
        Some(all) => _ = command.env_clear().envs(all.iter().map(|(name, value)| (name, value))),
        None => clean_env(command),
    }
    match std::env::var_os("CODEX_HOME") {
        Some(home) => command.env("CODEX_HOME", home),
        None => command.env_remove("CODEX_HOME"),
    };
    command.env("PATH", path_with(program, value("PATH").unwrap_or_default()));
    if PROXIES.iter().any(|name| value(name).is_some()) {
        for (name, other) in [("NO_PROXY", "no_proxy"), ("no_proxy", "NO_PROXY")] {
            let mut direct = value(name).or_else(|| value(other)).unwrap_or_default();
            let all = direct.to_string_lossy();
            if !all.split(',').any(|one| ["*", "127.0.0.1"].contains(&one.trim())) {
                let comma = if all.trim().is_empty() { "" } else { "," };
                direct.push(format!("{comma}127.0.0.1,localhost"));
            }
            command.env(name, direct);
        }
    }
}

/// Ask `shell` as a terminal starts it: a login shell reads the one half of its
/// start files, an interactive one the other.
fn ask(shell: &Path, limit: Duration) -> Option<Variables> {
    let mut command = Command::new(shell);
    clean_env(&mut command);
    command.args(["-ilc", &format!("printf '\\0{MARK}\\0'; exec /usr/bin/env -0")]);
    command.env("TERM", "dumb");
    // Not a folder of a project: a start file may load something from where it is.
    if let Some(home) = std::env::var_os("HOME") {
        command.current_dir(home);
    }
    // The terminal sets this one itself.
    if cfg!(target_os = "macos") && std::env::var_os("LANG").is_none() {
        command.env("LANG", "en_US.UTF-8");
    }
    let out = output(command, limit).ok()?;
    let (_, said) = out.stdout.split_once(&format!("\0{MARK}\0"))?;
    let all = said.split('\0').filter_map(|one| one.split_once('='));
    let all = all.filter(|(name, _)| !NOT_TAKEN.contains(name));
    let all: Variables = all.map(|(name, value)| (name.into(), value.into())).collect();
    all.iter().any(|(name, _)| name == "PATH").then_some(all)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Barrier;

    /// A shell with `start` as its start files.
    fn shell(dir: &Path, start: &str) -> std::path::PathBuf {
        let path = dir.join("shell");
        let text = format!("#!/bin/sh\n[ \"$1\" = -ilc ] || exit 3\n{start}\nexec /bin/sh -c \"$2\"\n");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn what_the_start_files_set_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let start =
            "echo 'NAME=of a greeting'; export PATH=\"/opt/tools:$PATH\" TWO='a\nb=c' GIT_DIR=/x; cd /; export PWD";
        let all = ask(&shell(dir.path(), start), LIMIT).unwrap();
        let value = |name: &str| {
            let one = all.iter().find(|(n, _)| n == name);
            one.map(|(_, value)| value.to_string_lossy().into_owned())
        };
        assert!(value("PATH").unwrap().starts_with("/opt/tools:"));
        assert_eq!(value("TWO").as_deref(), Some("a\nb=c"));
        assert_eq!((value("NAME"), value("PWD"), value("GIT_DIR")), (None, None, None));
    }

    #[test]
    fn a_shell_that_does_not_answer_again_takes_nothing_back() {
        let all = |value: &str| Some(vec![("PATH".to_string(), OsString::from(value))]);
        let (known, asks) = (Mutex::new(None), Mutex::new(()));
        let ago = |time: Duration, said| *lock(&known) = Some((Instant::now().checked_sub(time).unwrap(), said));
        let again = |said: Option<Variables>| renewed(&known, &asks, KEPT, || said);
        let unasked = |kept| renewed(&known, &asks, kept, || panic!("asked again at once"));
        assert_eq!(again(None), None);
        assert_eq!(unasked(KEPT), None);
        ago(KEPT, None);
        assert_eq!(again(all("/a")), all("/a"));
        ago(KEPT, all("/a"));
        assert_eq!(again(None), all("/a"));
        assert_eq!(unasked(KEPT), all("/a"));
        ago(KEPT, all("/a"));
        assert_eq!(again(all("/b")), all("/b"));
        // Sooner while a program is missing.
        assert_eq!(unasked(KEPT_WHILE_MISSING), all("/b"));
        ago(KEPT_WHILE_MISSING, all("/b"));
        assert_eq!(unasked(KEPT), all("/b"));
        assert_eq!(renewed(&known, &asks, KEPT_WHILE_MISSING, || all("/c")), all("/c"));
    }

    #[test]
    fn who_needs_the_last_answer_does_not_wait_for_the_next() {
        let all = |value: &str| Some(vec![("PATH".to_string(), OsString::from(value))]);
        let old = Instant::now().checked_sub(KEPT).unwrap();
        let (known, asks) = (Mutex::new(Some((old, all("/a")))), Mutex::new(()));
        let (is_asked, goes_on) = (Barrier::new(2), Barrier::new(2));
        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                renewed(&known, &asks, KEPT, || {
                    is_asked.wait();
                    goes_on.wait();
                    all("/b")
                })
            });
            is_asked.wait();
            assert_eq!(path_in(lock(&known).as_ref().unwrap().1.as_ref()).unwrap(), "/a");
            // One who asks as well gets the same answer.
            let second = scope.spawn(|| renewed(&known, &asks, KEPT, || panic!("asked twice")));
            goes_on.wait();
            assert_eq!([first.join().unwrap(), second.join().unwrap()], [all("/b"), all("/b")]);
        });
    }

    #[test]
    fn a_program_starts_as_in_that_terminal() {
        let given = |all: &[(&str, &str)]| {
            let all: Variables = all
                .iter()
                .map(|(name, value)| (name.to_string(), value.into()))
                .collect();
            let mut command = Command::new("/usr/bin/env");
            command.env("BEFORE", "1");
            start_in(Some(&all), &mut command, Path::new("/opt/codex/bin/codex"));
            let mut lines: Vec<_> = output(command, LIMIT)
                .unwrap()
                .stdout
                .lines()
                .map(String::from)
                .collect();
            lines.retain(|line| !line.starts_with("CODEX_HOME="));
            lines.sort();
            lines
        };
        let path = "PATH=/opt/codex/bin:/opt/tools:/usr/bin";
        assert_eq!(given(&[("PATH", "/opt/tools:/usr/bin"), ("KEY", "k")]), ["KEY=k", path]);
        // Argus is on this machine, and a company's proxy does not reach it.
        let direct = |all: &[(&str, &str)]| {
            let mut lines = given(all);
            lines.retain(|line| line.to_lowercase().starts_with("no_proxy="));
            lines
        };
        let proxy = ("http_proxy", "http://proxy.example:3128");
        let local = ["NO_PROXY=127.0.0.1,localhost", "no_proxy=127.0.0.1,localhost"];
        assert_eq!(direct(&[proxy]), local);
        let both = [
            "NO_PROXY=.example,127.0.0.1,localhost",
            "no_proxy=.example,127.0.0.1,localhost",
        ];
        assert_eq!(direct(&[proxy, ("no_proxy", ".example")]), both);
        for known in ["*", "localhost, 127.0.0.1"] {
            let lines = [format!("NO_PROXY={known}"), format!("no_proxy={known}")];
            assert_eq!(direct(&[proxy, ("NO_PROXY", known)]), lines);
        }
        assert_eq!(direct(&[("NO_PROXY", ".example")]), ["NO_PROXY=.example"]);
        // Without a PATH only the program's own folder is on it.
        assert_eq!(given(&[("KEY", "k")]), ["KEY=k", "PATH=/opt/codex/bin"]);
    }

    #[test]
    fn a_shell_that_does_not_say_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        for start in ["exit 0", "exec sleep 30", "exec cat"] {
            assert_eq!(
                ask(&shell(dir.path(), start), Duration::from_millis(300)),
                None,
                "{start}"
            );
        }
        assert_eq!(ask(&dir.path().join("none"), LIMIT), None);
    }
}
