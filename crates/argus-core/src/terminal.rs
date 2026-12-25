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

/// The last answer of the shell, and when it was asked. It takes a second or more.
static KNOWN: Mutex<Option<(Instant, Option<Variables>)>> = Mutex::new(None);
const KEPT: Duration = Duration::from_secs(600);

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

fn known() -> MutexGuard<'static, Option<(Instant, Option<Variables>)>> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a new terminal of the user's has set. `None` when this process has it
/// already, as a shell started it, or when the shell does not say.
pub fn variables() -> Option<Variables> {
    if std::env::var_os("SHLVL").is_some() {
        return None;
    }
    let mut known = known();
    match &*known {
        Some((at, all)) if at.elapsed() < KEPT => all.clone(),
        _ => {
            let shell = std::env::var_os("SHELL");
            let all = shell.and_then(|shell| ask(Path::new(&shell), LIMIT));
            known.insert((Instant::now(), all)).1.clone()
        }
    }
}

/// Something was missing: the user may set it before the next try.
pub fn forget() {
    *known() = None;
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
