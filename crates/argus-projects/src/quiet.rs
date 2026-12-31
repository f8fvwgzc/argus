//! Git for what nobody clicked on: the commit after an agent's turn, the merge of two people's
//! work on one branch, the look at a worktree that others follow, the push of a pull request.
//!
//! A step of the user's (`actions`) starts what a terminal starts, because the user asked for it
//! there and then. Here nobody did, and what a repository has in its settings and in its files
//! can be from an agent or from a teammate's computer. So no hook runs, nothing is signed,
//! nothing asks a question, nothing goes on when the call is over, and of the programs that the
//! repository's own settings name none is started. What cannot be switched off is refused with
//! a reason ([`Quiet::refuse_programs`]). What the user set up for the account (git-lfs, where
//! passwords are kept) still holds, but for the filters in a folder in which the agents of other
//! members work: there somebody else says which file goes through which.

use crate::checkout::some_of;
use crate::git::{self, Filters, Output, Status};
use crate::place::Place;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::terminal::Variables;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

mod plain;

/// The settings of every call, beside those of [`git::command`].
const SETTINGS: [&str; 12] = [
    // A submodule has settings of its own, which nobody looked at.
    "submodule.recurse=false",
    // Both go on in the background and hold locks there.
    "gc.auto=0",
    "maintenance.auto=false",
    // A key can ask for its password, and a program for it can be named.
    "commit.gpgSign=false",
    "tag.gpgSign=false",
    "log.showSignature=false",
    // Nobody signs what goes between the computers of a team, and to look starts a program too.
    "merge.verifySignatures=false",
    // A conflict is settled by somebody, not by what was done to another one.
    "rerere.enabled=false",
    // It sends all three sides of a file through its filters.
    "merge.renormalize=false",
    // Else git takes every file that it wrote for unchanged from then on.
    "core.ignoreStat=false",
    // Work that is not committed is not put aside.
    "merge.autoStash=false",
    "i18n.commitEncoding=utf-8",
];

/// The variables of every call. An empty one for a program means none.
const VARIABLES: [(&str, &str); 7] = [
    ("GIT_EDITOR", "false"),
    ("GIT_SEQUENCE_EDITOR", "false"),
    ("GIT_MERGE_AUTOEDIT", "no"),
    // A window that asks for a password, with nobody there to answer.
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
    // What git-lfs keeps stays the note that is in the repository: nothing is loaded for it.
    ("GIT_LFS_SKIP_SMUDGE", "1"),
];

/// Who changes a repository now, by the folder that all its worktrees share, and how often this
/// thread has asked for it.
static HELD: LazyLock<Mutex<HashMap<PathBuf, (ThreadId, usize)>>> = LazyLock::new(Mutex::default);
/// Told when one of them is done.
static GIVEN_BACK: Condvar = Condvar::new();

fn held() -> MutexGuard<'static, HashMap<PathBuf, (ThreadId, usize)>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The right to change the refs, the worktrees and the indexes of one repository, which one
/// thread of this process has at a time. Dropping it gives it back.
#[derive(Debug)]
pub struct Held {
    repository: PathBuf,
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = held();
        if let Some((_, times)) = held.get_mut(&self.repository) {
            *times -= 1;
            if *times == 0 {
                held.remove(&self.repository);
                GIVEN_BACK.notify_all();
            }
        }
    }
}

/// Take the right to change the repository that `dir` is a folder of, and wait for it at most
/// `wait`. `None`: somebody else still works there, or `dir` is in no repository. A thread that
/// has it already gets it once more, so that what is done under it can ask for it too. Not to be
/// called while a lock is held that others wait for.
pub fn hold(dir: &Path, wait: Duration) -> Option<Held> {
    let repository = git::common_dir(dir)?;
    let (me, until) = (std::thread::current().id(), Instant::now() + wait);
    let mut held = held();
    loop {
        match held.get_mut(&repository) {
            None => {
                held.insert(repository.clone(), (me, 1));
                return Some(Held { repository });
            }
            Some((who, times)) if *who == me => {
                *times += 1;
                return Some(Held { repository });
            }
            Some(_) => {}
        }
        let left = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        let waited = GIVEN_BACK.wait_timeout(held, left);
        held = waited.unwrap_or_else(PoisonError::into_inner).0;
    }
}

/// How long a step waits for the one before in the same repository.
const HOLD: Duration = Duration::from_secs(10);

/// The error of a step that did not get the repository in this time: it can go a moment later.
pub const BUSY: &str = "Argus is busy in this repository, try it again in a moment";

/// The same for a step that needs it, with an error when it cannot be had.
pub(crate) fn hold_for_a_step(dir: &Path) -> Result<Held> {
    let why = || match git::common_dir(dir) {
        Some(_) => anyhow!(BUSY),
        None => anyhow!("{} is no git repository", dir.display()),
    };
    hold(dir, HOLD).ok_or_else(why)
}

/// What settings name that git would start, see [`git::filters_with`] and [`named_programs`].
#[derive(Default)]
struct Named {
    filters: Filters,
    programs: Vec<String>,
    hooks: BTreeSet<String>,
}

/// Git at one checkout or repository, for what nobody clicked on.
#[derive(Debug, Clone)]
pub(crate) struct Quiet {
    dir: PathBuf,
    filters: Filters,
    /// What goes before each command, as `-c` and `name=value`.
    pub(crate) settings: Vec<String>,
    env: Vec<(String, OsString)>,
    limit: Duration,
    /// What the settings of the repository name that a merge or a commit would start.
    programs: Vec<String>,
}

impl Quiet {
    /// Git in `dir`, where a call may take until `limit`. What the settings name is read here.
    /// `dir` is a folder that only the user works in; for every other there is [`Quiet::in_place`].
    pub(crate) fn at(dir: &Path, limit: Duration) -> Result<Quiet> {
        Quiet::told(dir, &[], limit, false)
    }

    /// The same without the filters of the account too, to make a folder for others.
    pub(crate) fn for_others(dir: &Path, limit: Duration) -> Result<Quiet> {
        Quiet::told(dir, &[], limit, true)
    }

    /// Git in a checkout that says nothing about where its repository is: every call names it.
    /// In one that is for others no filter runs, also none of the account's.
    pub(crate) fn in_place(place: &Place, limit: Duration) -> Result<Quiet> {
        Quiet::told(&place.folder, &place.variables(), limit, place.is_for_others())
    }

    /// The same for a `status` that comes every few seconds, which starts no hook: the settings
    /// are asked for only when their file has changed.
    pub(crate) fn for_a_look(place: &Place, limit: Duration) -> Result<Quiet> {
        match !place.is_for_others() && plain::names_nothing(place)? {
            true => Ok(Quiet::of(&place.folder, &place.variables(), limit, Named::default())),
            false => Quiet::in_place(place, limit),
        }
    }

    fn told(dir: &Path, place: &[(&str, &OsStr)], limit: Duration, for_others: bool) -> Result<Quiet> {
        let filters = git::filters_but(dir, place, for_others)?;
        let (programs, hooks) = named_programs(dir, place)?;
        let named = Named {
            filters,
            programs,
            hooks,
        };
        Ok(Quiet::of(dir, place, limit, named))
    }

    fn of(dir: &Path, place: &[(&str, &OsStr)], limit: Duration, named: Named) -> Quiet {
        let Named {
            filters,
            programs,
            hooks,
        } = named;
        let mut settings: Vec<String> = Vec::new();
        let mut set = |setting: String| settings.extend(["-c".to_string(), setting]);
        SETTINGS.iter().for_each(|setting| set(setting.to_string()));
        hooks.iter().for_each(|hook| set(format!("{hook}.enabled=false")));
        settings.extend(filters.settings().into_iter().map(String::from));
        let mut env = vec![("PATH".to_string(), git::path_with_lfs())];
        env.extend(VARIABLES.map(|(name, value)| (name.to_string(), value.into())));
        env.extend(place.iter().map(|(name, value)| (name.to_string(), value.into())));
        Quiet {
            dir: dir.to_path_buf(),
            filters,
            settings,
            env,
            limit,
            programs,
        }
    }

    /// The same with `name` set to `value`: another index, a folder for new objects.
    pub(crate) fn with(mut self, name: &str, value: impl Into<OsString>) -> Quiet {
        self.env.retain(|(known, _)| known != name);
        self.env.push((name.to_string(), value.into()));
        self
    }

    /// The same for a push: with the variables of the user's terminal, `None` for those of this
    /// process, as they can name what holds the user's keys. It goes over https and ssh only. The
    /// programs for ssh and for passwords are the account's, whatever the repository names, and
    /// none of them asks a question.
    pub(crate) fn online(mut self, terminal: Option<&Variables>) -> Result<Quiet> {
        let mut env = terminal.cloned().unwrap_or_default();
        // Git would write what it sends into what it says of an error.
        env.retain(|(name, _)| !name.starts_with("GIT_TRACE") && name != "GIT_CURL_VERBOSE");
        let has_path = env.iter().any(|(name, _)| name == "PATH");
        self.env.retain(|(name, _)| !has_path || name != "PATH");
        env.retain(|(name, _)| self.env.iter().all(|(ours, _)| ours != name));
        env.append(&mut self.env);
        self.env = env;
        let programs = self.programs_for_a_remote()?;
        self.settings.extend(programs.helpers);
        let git = self.with("GIT_ALLOW_PROTOCOL", "https:ssh");
        Ok(git
            .with("GIT_PROTOCOL_FROM_USER", "0")
            .with("GIT_SSH_COMMAND", programs.ssh))
    }

    /// The programs of the account that a push starts.
    fn programs_for_a_remote(&self) -> Result<ForRemote> {
        let args = [
            "config",
            "--show-scope",
            "-z",
            "--get-regexp",
            r"^(core\.sshcommand|credential\.(.*\.)?helper)$",
        ];
        let out = self.output(&args)?;
        // Git says nothing when there are none.
        let said = match !out.ok && out.stderr.is_empty() {
            true => String::new(),
            false => String::from_utf8_lossy(&out.good(&args)?).into_owned(),
        };
        let variable = |name: &str| {
            let set = self
                .env
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, value)| value.clone());
            set.or_else(|| std::env::var_os(name)).filter(|value| !value.is_empty())
        };
        Ok(ForRemote::of(&said, variable))
    }

    /// How long a call may take.
    pub(crate) fn limit(&self) -> Duration {
        self.limit
    }

    /// The filters that are switched off, for a function that takes them.
    pub(crate) fn filters(&self) -> &Filters {
        &self.filters
    }

    /// The variables, for a function that takes them.
    pub(crate) fn variables(&self) -> Vec<(&str, &OsStr)> {
        self.env.iter().map(|(name, value)| (&**name, &**value)).collect()
    }

    /// An error with the reason where a merge or a commit would start a program that the
    /// repository's own settings name: git has no way to leave those out.
    pub(crate) fn refuse_programs(&self) -> Result<()> {
        if !self.programs.is_empty() {
            bail!(
                "the settings of this repository name a program that git starts for a merge or a commit ({}), and \
                 Argus starts none by itself: do this step in a terminal, or take the setting out",
                some_of(&self.programs)
            );
        }
        Ok(())
    }

    fn call(&self, args: &[&str], stdin: Stdio) -> Result<Output> {
        let settings = self.settings.iter().map(String::as_str);
        let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
        git::output_from(&self.dir, &args, &self.variables(), stdin, self.limit)
    }

    /// What became of a git call. That it failed is no error here.
    pub(crate) fn output(&self, args: &[&str]) -> Result<Output> {
        self.call(args, Stdio::null())
    }

    /// Standard output of a call that must succeed.
    pub(crate) fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.output(args)?.good(args)
    }

    /// The same of a call that reads `input`.
    pub(crate) fn fed(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        self.call(args, file_with(input)?.into())?.good(args)
    }

    /// The changes here, with the `options` of a `git status`. What is changed inside a submodule
    /// is not looked at: git would start there with settings of its own.
    pub(crate) fn status(&self, options: &[&str]) -> Result<Status> {
        let args = [
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--ignore-submodules=dirty",
            ][..],
            options,
        ]
        .concat();
        Ok(git::parse_status(&self.run(&args)?))
    }

    /// The same as text, without the line break at its end.
    pub(crate) fn text(&self, args: &[&str]) -> Result<String> {
        let out = self.run(args)?;
        Ok(String::from_utf8_lossy(&out).trim_end_matches(['\n', '\r']).to_string())
    }
}

/// What a push starts for the account.
#[derive(Debug, PartialEq, Eq)]
struct ForRemote {
    /// The command line for ssh.
    ssh: OsString,
    /// Settings with which only the account's programs for passwords are asked. Empty where the
    /// repository names none.
    helpers: Vec<String>,
}

impl ForRemote {
    /// From what git says of the settings, each with its scope, and from the variables.
    fn of(said: &str, variable: impl Fn(&str) -> Option<OsString>) -> ForRemote {
        let mut fields = said.split('\0');
        let (mut helpers, mut named, mut ssh) = (Vec::new(), false, None);
        while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
            let (name, value) = setting.split_once('\n').unwrap_or((setting, ""));
            let of_repository = matches!(scope, "local" | "worktree");
            match (name, of_repository) {
                // The `-c` settings of this call are listed too.
                _ if scope == "command" => {}
                ("core.sshcommand", false) => ssh = Some(OsString::from(value)),
                ("core.sshcommand", true) => {}
                (_, true) => named = true,
                // `-c` ends a name at the first `=`.
                (name, false) if !name.contains('=') => helpers.push(format!("{name}={value}")),
                _ => {}
            }
        }
        // An empty one takes back all that are named before it.
        let helpers = match named {
            true => std::iter::once("credential.helper=".to_string())
                .chain(helpers)
                .collect(),
            false => Vec::new(),
        };
        let quoted = |program: OsString| format!("'{}'", program.to_string_lossy().replace('\'', "'\\''")).into();
        let ssh = variable("GIT_SSH_COMMAND").or(ssh);
        let mut ssh = ssh
            .or_else(|| variable("GIT_SSH").map(quoted))
            .unwrap_or_else(|| "ssh".into());
        // Else it asks for the password of a key, or whether a computer is the right one.
        let first = ssh
            .to_string_lossy()
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        if first.trim_matches(['\'', '"']).ends_with("ssh") {
            ssh.push(" -oBatchMode=yes");
        }
        ForRemote {
            ssh,
            helpers: helpers.into_iter().flat_map(|one| ["-c".to_string(), one]).collect(),
        }
    }
}

/// `input` for a git to read. A file and no pipe: git may say much before it has read everything.
pub(crate) fn file_with(input: &[u8]) -> Result<std::fs::File> {
    let mut file = nameless()?;
    file.write_all(input)?;
    file.rewind()?;
    Ok(file)
}

/// A new file that is open and has no name any more.
fn nameless() -> Result<std::fs::File> {
    let path = crate::review::temp_index().with_extension("input");
    let mut open = std::fs::OpenOptions::new();
    let file = open.read(true).write(true).create_new(true).open(&path);
    let _ = std::fs::remove_file(&path);
    file.context("cannot write a file for git to read")
}

/// The programs for a merge or a commit that the repository's settings name, as `hook.lint` and
/// `merge.mine.driver`, and the hooks of the account's settings, as `hook.lint`. A newer git
/// runs hooks that settings name, wherever the folder of the others is.
fn named_programs(dir: &Path, env: &[(&str, &OsStr)]) -> Result<(Vec<String>, BTreeSet<String>)> {
    let args = [
        "config",
        "--show-scope",
        "--name-only",
        "-z",
        "--get-regexp",
        r"^(hook\..*|merge\..*\.driver$)",
    ];
    let out = git::output(dir, &args, env)?;
    // Git says nothing when there are none.
    if !out.ok && out.stderr.is_empty() {
        return Ok(Default::default());
    }
    Ok(sorted(&String::from_utf8_lossy(&out.good(&args)?)))
}

/// The same from what git says: for each setting its scope and its name.
fn sorted(said: &str) -> (Vec<String>, BTreeSet<String>) {
    let mut fields = said.split('\0');
    let (mut programs, mut hooks) = (BTreeSet::new(), BTreeSet::new());
    while let (Some(scope), Some(name)) = (fields.next(), fields.next()) {
        // `hook.<name>.command`, `hook.<name>.event`: one hook.
        let hook = name
            .starts_with("hook.")
            .then(|| name.rsplit_once('.').map_or(name, |(hook, _)| hook));
        match (scope, hook) {
            ("local" | "worktree", hook) => _ = programs.insert(hook.unwrap_or(name).to_string()),
            // `-c` ends a name at the first `=`.
            (_, Some(hook)) if hook != "hook" && !hook.contains('=') => _ = hooks.insert(hook.to_string()),
            _ => {}
        }
    }
    (programs.into_iter().collect(), hooks)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    /// Written by another process: this one must not hold a program open for writing while a
    /// test in another thread starts one.
    fn script(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let write = "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod +x \"$2\"";
        let made = Command::new("sh").args(["-c", write, "sh", text]).arg(path).status();
        assert!(made.unwrap().success());
    }

    const HOOKS: [&str; 8] = [
        "pre-commit",
        "commit-msg",
        "post-commit",
        "pre-merge-commit",
        "post-merge",
        "post-checkout",
        "reference-transaction",
        "post-index-change",
    ];

    /// Everything a repository can name for git to start, and what it starts of it for a merge,
    /// a commit and a checkout.
    #[test]
    fn nothing_that_a_repository_names_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (repo, mark) = (root.join("repo"), root.join("ran"));
        std::fs::create_dir(&repo).unwrap();
        let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
        let git = |args: &[&str]| {
            let out = Command::new("git").args(me).arg("-C").arg(&repo).args(args).output();
            let out = out.unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let commit = |file: &str, text: &str| {
            std::fs::write(repo.join(file), text).unwrap();
            git(&["add", "."]);
            git(&["commit", "-q", "-m", file]);
        };
        git(&["init", "-q", "-b", "main"]);
        commit(".gitattributes", "*.txt filter=evil\n");
        commit("a.txt", "one\n");
        git(&["switch", "-q", "-c", "theirs"]);
        commit("b.txt", "theirs\n");
        git(&["switch", "-q", "main"]);
        commit("c.txt", "ours\n");

        let leaves = |name: &str| format!("echo {name} >> '{}'", mark.display());
        for hook in HOOKS {
            script(&repo.join(".hooks").join(hook), &leaves(hook));
        }
        for program in ["editor", "gpg", "watch", "ask", "filter"] {
            let end = if program == "filter" { "cat" } else { "exit 1" };
            script(&root.join(program), &format!("{}\n{end}", leaves(program)));
        }
        let at = |name: &str| root.join(name).to_str().unwrap().to_string();
        for (name, value) in [
            ("core.hooksPath", ".hooks"),
            ("core.editor", &at("editor")),
            ("core.askPass", &at("ask")),
            ("core.fsmonitor", &at("watch")),
            ("gpg.program", &at("gpg")),
            ("commit.gpgSign", "true"),
            ("filter.evil.clean", &at("filter")),
            ("filter.evil.smudge", &at("filter")),
            ("filter.evil.required", "true"),
            ("merge.renormalize", "true"),
            ("rerere.enabled", "true"),
            ("gc.auto", "1"),
        ] {
            git(&["config", name, value]);
        }
        let _ = std::fs::remove_file(&mark);

        let quiet = Quiet::at(&repo, Duration::from_secs(60)).unwrap();
        quiet.refuse_programs().unwrap();
        let run = |args: &[&str]| quiet.run(&[&me, args].concat()).unwrap();
        // The text of the merge is git's own, and no editor is asked for one.
        run(&["merge", "--quiet", "--no-ff", "theirs"]);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        run(&["commit", "--quiet", "--all", "--message=Two"]);
        run(&["update-ref", "refs/argus/line", "HEAD"]);
        let copy = root.join("copy");
        run(&["worktree", "add", "--quiet", "--detach", copy.to_str().unwrap()]);
        assert_eq!(std::fs::read_to_string(copy.join("a.txt")).unwrap(), "two\n");
        let started = std::fs::read_to_string(&mark).unwrap_or_default();
        assert_eq!(started, "", "git has started programs");
        assert!(!repo.join(".git/rr-cache").exists() && !repo.join(".git/gc.pid").exists());
        // An editor that is asked for says no, and does not wait.
        assert!(
            quiet
                .output(&[&me[..], &["commit", "--allow-empty"]].concat())
                .unwrap()
                .stderr
                .len()
                > 1
        );
        assert_eq!(std::fs::read_to_string(&mark).unwrap_or_default(), "");
        // As git does it by itself.
        let plain = Command::new("git")
            .args(me)
            .arg("-C")
            .arg(&repo)
            .args(["commit", "--allow-empty"])
            .output();
        assert!(!plain.unwrap().status.success());
        let started = std::fs::read_to_string(&mark).unwrap();
        assert!(started.contains("pre-commit"), "{started}");
        assert_eq!(quiet.text(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(), "main");
        assert_eq!(quiet.fed(&["hash-object", "--stdin"], b"one\n").unwrap().len(), 41);
    }

    #[test]
    fn a_push_asks_the_programs_of_the_account() {
        let none = |_: &str| None;
        let ssh = |said: &str| ForRemote::of(said, none).ssh;
        assert_eq!(ssh(""), "ssh -oBatchMode=yes");
        let said = "global\0core.sshcommand\nssh -i ~/.ssh/work\0local\0core.sshcommand\ntouch ran; ssh\0";
        assert_eq!(ssh(said), "ssh -i ~/.ssh/work -oBatchMode=yes");
        assert_eq!(ssh("global\0core.sshcommand\nplink -batch\0"), "plink -batch");
        let set = |name: &'static str, value: &'static str| move |asked: &str| (asked == name).then(|| value.into());
        let of = |name, value| ForRemote::of(said, set(name, value)).ssh;
        assert_eq!(of("GIT_SSH_COMMAND", "/opt/ssh -4"), "/opt/ssh -4 -oBatchMode=yes");
        assert_eq!(
            ForRemote::of("", set("GIT_SSH", "/my tools/ssh")).ssh,
            "'/my tools/ssh'"
        );

        let helpers = |said: &str| ForRemote::of(said, none).helpers;
        let own = "system\0credential.helper\nosxkeychain\0global\0credential.https://github.com.helper\n\0\
                   global\0credential.https://github.com.helper\n!gh auth git-credential\0";
        assert_eq!(helpers(own), [] as [&str; 0], "git asks them by itself");
        let evil = format!("{own}local\0credential.helper\n!touch ran\0command\0credential.helper\nx\0");
        let expected = [
            "credential.helper=",
            "credential.helper=osxkeychain",
            "credential.https://github.com.helper=",
            "credential.https://github.com.helper=!gh auth git-credential",
        ];
        assert_eq!(helpers(&evil), expected.map(|one| ["-c", one]).concat());
    }

    #[test]
    fn programs_that_cannot_be_left_out_are_named() {
        let dir = tempfile::tempdir().unwrap();
        git::run(dir.path(), &["init", "-q"]).unwrap();
        let config = |args: &[&str]| git::run(dir.path(), &[&["config"], args].concat()).unwrap();
        let refused = || {
            let quiet = Quiet::at(dir.path(), Duration::from_secs(60)).unwrap();
            quiet.refuse_programs().map_err(|e| e.to_string())
        };
        config(&["merge.mine.name", "Only a name"]);
        assert_eq!(refused(), Ok(()));
        config(&["merge.mine.driver", "touch ran"]);
        config(&["hook.lint.command", "touch ran"]);
        config(&["hook.lint.event", "pre-commit"]);
        let why = refused().unwrap_err();
        assert!(why.contains("(hook.lint, merge.mine.driver)"), "{why}");

        // Of the account they are the user's own. Its hooks are switched off as the others are.
        let said = "global\0hook.sign off.command\0global\0hook.sign off.event\0system\0hook.a=b.command\0\
                    global\0merge.ours.driver\0worktree\0merge.x.driver\0";
        let hooks = BTreeSet::from(["hook.sign off".to_string()]);
        assert_eq!(sorted(said), (vec!["merge.x.driver".to_string()], hooks));
        assert_eq!(sorted(""), Default::default());
    }
}
