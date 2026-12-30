//! What a worktree has that is not committed, not pushed or not in a pull
//! request yet, and the three steps that change it.
//!
//! The look (`GET projects/<id>/git`) starts no program that the repository
//! names, takes no lock, leaves the index alone and fetches nothing. A step
//! (`POST`) comes from a click of the user's and is what a terminal would do:
//! hooks, filters and signing run, with the variables of that terminal. Only
//! that nobody can answer a question there, so nothing may ask one for long.

use crate::checkout::last_lines;
use crate::git::{self, Filters};
use crate::review::stage;
use crate::CHANGED_FILES;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::{output, Output};
use argus_core::programs::{clean_env, path_for};
use argus_core::terminal::Variables;
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Longest one command of a step may take.
pub(crate) const LIMIT: Duration = Duration::from_secs(120);
/// Longest a look waits for GitHub.
const LOOKUP: Duration = Duration::from_secs(20);
/// What git keeps in its folder while it has stopped in the middle of something.
const STOPS: [(&str, &str); 6] = [
    ("MERGE_HEAD", "a merge"),
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
    ("sequencer", "a cherry-pick or revert"),
];
const NO_BRANCH: &str =
    "this worktree is on no branch: make one for its work with `git switch -c <name>` in a terminal first";

/// The default branch and the ref to compare with (`main`, `origin/main`).
pub(crate) type Main = (String, String);

/// A worktree as it is now.
#[derive(Debug, Default)]
pub(crate) struct Look {
    /// `None` on a detached head.
    branch: Option<String>,
    /// `None` before the first commit.
    head: Option<String>,
    /// How many files a commit takes, a renamed one under both names.
    changed: usize,
    /// The first of them.
    files: Vec<String>,
    /// Git could not list all new files in time.
    endless: bool,
    /// Repositories that only lie in the folder: a commit leaves them out.
    nested: Vec<String>,
    /// What has to be finished before a commit.
    stopped: Option<String>,
    /// Commits the default branch does not have, `None` when git cannot say.
    ahead: Option<i64>,
    goal: Goal,
}

/// Where a push goes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Goal {
    /// The name of the remote, or its address where the settings have that.
    pub remote: String,
    /// The branch there, as this repository saw it last (`origin/x`). Empty
    /// while there is none.
    branch: String,
    /// Commits it would send.
    unpushed: i64,
    /// The branch follows none yet, so the push has it follow this one.
    first: bool,
    /// Why there is no saying where it goes.
    pub unclear: Option<String>,
}

impl Goal {
    /// The remote for the user: an address without the password it may have.
    fn name(&self) -> String {
        git::strip_userinfo(&self.remote)
    }
}

/// Standard output of a git that looks.
fn read(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git::run(dir, args)?).into_owned())
}

/// How many commits `range` names.
fn count(dir: &Path, range: &[&str]) -> Result<i64> {
    let args = [&["rev-list", "--count"], range, &["--"]].concat();
    Ok(read(dir, &args)?.trim().parse()?)
}

/// Whether this repository has what it saw last of `branch` at `remote`.
fn has_seen(dir: &Path, remote: &str, branch: &str) -> bool {
    let there = format!("refs/remotes/{remote}/{branch}");
    git::text(dir, &["rev-parse", "--verify", "--quiet", &there]).is_some()
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn look(dir: &Path, main: Option<&Main>) -> Result<Look> {
    let status = |new_files| git::status_with(dir, &["--no-renames", new_files], git::TIMEOUT);
    let began = Instant::now();
    let (status, endless) = match status("--untracked-files=all") {
        Err(_) if began.elapsed() >= git::TIMEOUT => (status("--untracked-files=normal")?, true),
        status => (status?, false),
    };
    // Git goes into every new folder, but not into one that is a repository.
    let (nested, files): (Vec<String>, Vec<String>) = status
        .changed
        .into_iter()
        .partition(|path| !endless && path.ends_with('/'));
    let goal = match &status.branch {
        Some(branch) => aim(dir, branch, main)?,
        None => Goal::default(),
    };
    let ahead = main.and_then(|(_, compare)| count(dir, &[&format!("{compare}..HEAD")]).ok());
    Ok(Look {
        branch: status.branch,
        head: status.oid,
        changed: files.len(),
        files: files.into_iter().take(CHANGED_FILES).collect(),
        endless,
        nested,
        stopped: stopped(dir, status.unmerged)?,
        ahead,
        goal,
    })
}

/// Why no commit can be made now.
pub(crate) fn stopped(dir: &Path, unmerged: usize) -> Result<Option<String>> {
    let folder = read(dir, &["rev-parse", "--absolute-git-dir"])?;
    Ok(stopped_at(Path::new(folder.trim_end_matches(['\n', '\r'])), unmerged))
}

/// The same for the checkout whose index is in `folder`.
pub(crate) fn stopped_at(folder: &Path, unmerged: usize) -> Option<String> {
    match STOPS.iter().find(|(file, _)| folder.join(file).exists()) {
        Some((_, what)) => Some(format!(
            "{what} is not finished in this worktree: finish it or take it back in a terminal, then commit"
        )),
        None if unmerged > 0 => Some(format!(
            "{} still in conflict: fix that first, then commit",
            match unmerged {
                1 => "1 file is".to_string(),
                n => format!("{n} files are"),
            }
        )),
        None => None,
    }
}

/// Where a push of `branch` goes: to a branch of the same name, at the remote
/// that its settings name or at the only one there is. Never to one of another
/// name: a branch that was cut from `origin/main` follows that, and its work
/// must not land there.
pub(crate) fn aim(dir: &Path, branch: &str, main: Option<&Main>) -> Result<Goal> {
    let remotes = read(dir, &["remote"])?;
    let remotes: Vec<&str> = remotes.lines().collect();
    let settings = "--format=%(push:remotename)%00%(upstream:remotename)%00%(upstream:remoteref)";
    let here = format!("refs/heads/{branch}");
    let settings = read(dir, &["for-each-ref", settings, &here])?;
    // Before the first commit there is no branch.
    let count = |range: &[&str]| match settings.is_empty() {
        true => Ok(0),
        false => count(dir, range),
    };
    let mut settings = settings.trim_end().split('\0');
    let mut next = || settings.next().unwrap_or_default();
    let (named, upstream, followed) = (next(), next(), next());
    let remote = match (named, &remotes[..]) {
        // `.` is this repository.
        ("" | ".", []) => return Ok(Goal::default()),
        ("" | ".", [only]) => only,
        ("" | ".", _) => {
            return Ok(Goal {
                unclear: Some(format!(
                    "this repository has several remotes ({}): push {branch} once in a terminal, with \
                     `git push -u <remote> {branch}`, and Argus goes on with that one",
                    remotes.join(", ")
                )),
                ..Goal::default()
            })
        }
        (named, _) => named,
    };
    let followed = followed.strip_prefix("refs/heads/").unwrap_or(followed);
    let is_main = main.is_some_and(|(_, compare)| *compare == format!("{remote}/{followed}"));
    let unclear = (upstream == remote && followed != branch && !is_main).then(|| {
        let at = git::strip_userinfo(remote);
        format!(
            "{branch} follows {followed} at {at}, and Argus pushes only to a branch of the same name: push it in a \
             terminal, with `git push {at} {branch}:{followed}` to there, or with `git push -u {at} {branch}` to one \
             of its own"
        )
    });
    let mut goal = Goal {
        remote: remote.to_string(),
        first: upstream.is_empty(),
        unclear,
        ..Goal::default()
    };
    if has_seen(dir, remote, branch) {
        goal.branch = format!("{remote}/{branch}");
        goal.unpushed = count(&[&format!("refs/remotes/{remote}/{branch}..{here}")])?;
    } else {
        // An address has no branches here to compare with.
        let known = match remotes.contains(&remote) {
            true => format!("--remotes={remote}"),
            false => "--remotes".to_string(),
        };
        goal.unpushed = count(&[&here, "--not", &known])?;
    }
    Ok(goal)
}

/// `GET projects/<id>/git`. `ask`: whether GitHub is asked for the pull request.
pub(crate) fn state(dir: &Path, main: Option<&Main>, gh: Option<&Path>, ask: bool) -> Value {
    let (look, mut error) = match look(dir, main) {
        Ok(look) => {
            let error = look.obstacle().unwrap_or_default();
            (look, error)
        }
        Err(e) => (Look::default(), format!("{e:#}")),
    };
    let main = main.map_or("", |(name, _)| name);
    let branch = look.branch.as_deref().unwrap_or_default();
    let mut pull = Value::Null;
    if let Some(gh) = gh.filter(|_| ask && !look.goal.remote.is_empty() && branch != main) {
        match pull_request(dir, gh) {
            Ok(found) => pull = found,
            Err(e) if error.is_empty() => error = format!("{e:#}"),
            Err(_) => {}
        }
    }
    json!({
        "branch": branch, "default_branch": main, "changed": look.changed, "files": look.files,
        "ahead": look.ahead.unwrap_or(0),
        "unpushed": look.goal.unpushed, "upstream": look.goal.branch, "remote": look.goal.name(),
        "gh": gh.is_some(), "pr": pull, "error": error,
    })
}

/// The pull request of the branch in `dir`, `null` without one.
fn pull_request(dir: &Path, gh: &Path) -> Result<Value> {
    const WHY: &str = "the pull request could not be looked up";
    let mut command = Command::new(gh);
    clean_env(&mut command);
    command.env("PATH", path_for(gh)).env("GIT_TERMINAL_PROMPT", "0");
    let args = ["pr", "view", "--json", "number,url,state,title"];
    let out = output(alone(command, dir, &args), LOOKUP).context(WHY)?;
    if !out.ok && out.stderr.contains("no pull requests found") {
        return Ok(Value::Null);
    }
    if !out.ok {
        bail!("{WHY}: {}", words(&out));
    }
    let found: Value = serde_json::from_str(&out.stdout).context("gh gave an answer that is not JSON")?;
    Ok(json!({ "number": found["number"], "url": found["url"], "state": found["state"], "title": found["title"] }))
}

/// `gh` for one call, which asks nothing and speaks of the repository in `dir`.
pub(crate) fn alone(mut gh: Command, dir: &Path, args: &[&str]) -> Command {
    gh.args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("NO_COLOR", "1")
        // It has git look for files that are not committed, only to warn of them,
        // and git starts what the settings of submodules name for that. Without
        // an index git says no at once.
        .env("GIT_INDEX_FILE", "/dev/null")
        .env_remove("GH_REPO")
        .env_remove("GH_FORCE_TTY")
        .env_remove("GH_DEBUG")
        .env_remove("DEBUG");
    gh
}

/// `variables` as the git of this crate takes them.
fn borrowed(variables: &Variables) -> Vec<(&str, &OsStr)> {
    variables.iter().map(|(name, value)| (&**name, &**value)).collect()
}

/// The last words of a program that failed. A hook may have said why on
/// standard output.
pub(crate) fn words(out: &Output) -> String {
    let said = last_lines(&format!("{}\n{}", out.stdout, out.stderr), 12, 1_600);
    match said.is_empty() {
        true => "it gave no reason, a hook may have stopped it".to_string(),
        false => said,
    }
}

impl Look {
    /// Why nothing can be committed, apart from that there may be nothing.
    fn no_commit(&self) -> Option<String> {
        let endless = self.endless.then(|| {
            format!(
                "git cannot list all new files of this worktree in {} s: name their folder in .gitignore, or commit in \
                 a terminal",
                git::TIMEOUT.as_secs()
            )
        });
        self.stopped.clone().or(endless)
    }

    /// What stands in the way of a commit or a push and cannot be seen in the numbers.
    fn obstacle(&self) -> Option<String> {
        self.no_commit().or_else(|| self.goal.unclear.clone())
    }

    fn on_branch(&self) -> Result<&str> {
        self.branch.as_deref().ok_or_else(|| anyhow!(NO_BRANCH))
    }
}

/// A step, as the app asks for it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// With this message.
    Commit(String),
    Push,
    Pull(Pull),
}

/// The pull request to create.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pull {
    title: String,
    body: String,
    draft: bool,
}

/// What a step did, for the person who clicked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub text: String,
    /// The page of the pull request.
    pub url: String,
}

/// With what a step runs its programs.
pub(crate) struct Hands {
    /// The variables of the user's terminal, `None` for those of this process.
    pub terminal: Option<Variables>,
    pub gh: Option<PathBuf>,
    /// Longest one command may take.
    pub limit: Duration,
}

impl Step {
    pub(crate) fn of(body: &Value) -> Result<Step> {
        let text = |key: &str| -> Result<String> {
            let text = body.get(key).and_then(Value::as_str).unwrap_or_default().trim();
            if text.contains('\0') {
                bail!("`{key}` has a NUL character in it, take it out");
            }
            Ok(text.to_string())
        };
        let needed = |key: &str| match text(key)? {
            empty if empty.is_empty() => bail!("`{key}` is empty, write one first"),
            text => Ok(text),
        };
        Ok(match text("do")?.as_str() {
            "commit" => Step::Commit(needed("message")?),
            "push" => Step::Push,
            "pr" => Step::Pull(Pull {
                title: needed("title")?,
                body: text("body")?,
                draft: body.get("draft").and_then(Value::as_bool).unwrap_or(false),
            }),
            _ => bail!("`do` is commit, push or pr"),
        })
    }

    pub(crate) fn run(&self, dir: &Path, main: Option<&Main>, hands: &Hands) -> Result<Done> {
        let look = look(dir, main)?;
        let branch = look.on_branch()?;
        let (text, url) = match self {
            Step::Commit(message) => (hands.commit(dir, &look, branch, message)?, String::new()),
            Step::Push => {
                let nothing = || {
                    let remote = look.goal.name();
                    format!("There was nothing to push, {remote} has every commit of {branch}.")
                };
                (hands.push(dir, &look, branch)?.unwrap_or_else(nothing), String::new())
            }
            Step::Pull(pull) => hands.pull(dir, &look, branch, main, pull)?,
        };
        Ok(Done { text, url })
    }
}

impl Hands {
    /// The variables that this process may not have.
    fn variables(&self) -> Variables {
        let own = || vec![("PATH".to_string(), git::path_with_lfs())];
        self.terminal.clone().unwrap_or_else(own)
    }

    /// `program` as a terminal in `dir` starts it, only that no git asks for a
    /// name, a password or a text.
    pub(crate) fn command(&self, program: &OsStr, dir: &Path) -> Command {
        let mut command = Command::new(program);
        let has = |name: &str| match &self.terminal {
            Some(all) => all.iter().any(|(known, _)| known == name),
            None => std::env::var_os(name).is_some(),
        };
        match self.terminal {
            Some(_) => _ = command.env_clear(),
            None => clean_env(&mut command),
        }
        let variables = self.variables();
        // The variable would win over the setting.
        let setting = ["config", "--get", "core.sshCommand"];
        let set = || git::output(dir, &setting, &borrowed(&variables)).is_ok_and(|out| out.ok);
        if !has("GIT_SSH_COMMAND") && !has("GIT_SSH") && !set() {
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        command
            .envs(variables)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "false");
        command
    }

    pub(crate) fn finish(&self, command: Command) -> Result<Output> {
        output(command, self.limit).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => anyhow!(
                "it took longer than {} s and was stopped. A hook, a signing key or the network may wait for something: \
                 try it in a terminal",
                self.limit.as_secs()
            ),
            _ => e.into(),
        })
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Result<Output> {
        let mut command = self.command(OsStr::new("git"), dir);
        // No program of the repository's settings watches its files for us.
        command.args(["-c", "core.fsmonitor=false", "-C"]).arg(dir).args(args);
        self.finish(command)
    }

    /// Every change of the worktree, as `git add -A` and `git commit` take it.
    fn commit(&self, dir: &Path, look: &Look, branch: &str, message: &str) -> Result<String> {
        if let Some(why) = look.no_commit() {
            bail!("{why}");
        }
        if look.changed == 0 {
            match look.nested.first() {
                Some(other) => bail!("there is nothing to commit: {other} is a repository of its own, commit in there"),
                None => bail!("there is nothing to commit"),
            }
        }
        // As in a terminal: every filter runs.
        let all = Filters::default();
        stage(dir, &all, &borrowed(&self.variables()), self.limit).context("nothing was committed")?;
        // Quiet, else it names every new file.
        let failed = match self.git(dir, &["commit", "--quiet", &format!("--message={message}")]) {
            Ok(out) if out.ok => None,
            Ok(out) => Some(words(&out)),
            Err(e) => Some(format!("{e:#}")),
        };
        if let Some(why) = &failed {
            let head = git::text(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]);
            if head.is_none() || head == look.head {
                bail!("nothing was committed: {why}");
            }
        }
        let after = match failed {
            Some(_) => " A hook that runs after it did not finish.",
            None => "",
        };
        let args = [
            "diff-tree",
            "-r",
            "--root",
            "--no-commit-id",
            "--no-renames",
            "--name-only",
            "-z",
            "HEAD",
        ];
        let files = git::run(dir, &args).map(|names| names.split(|b| *b == 0).filter(|name| !name.is_empty()).count());
        let files = plural(files.unwrap_or(look.changed), "file");
        let id = git::text(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "a new commit".to_string());
        let left_out = match &look.nested[..] {
            [] => String::new(),
            [one] => format!(" Left out {one}, a repository of its own."),
            [one, more @ ..] => format!(" Left out {one} and {} more repositories of their own.", more.len()),
        };
        Ok(format!("Committed {files} as {id} on {branch}.{after}{left_out}"))
    }

    /// Push `branch`. What was sent, `None` when the remote had every commit.
    fn push(&self, dir: &Path, look: &Look, branch: &str) -> Result<Option<String>> {
        let goal = &look.goal;
        if let Some(why) = &goal.unclear {
            bail!("{why}");
        }
        if goal.remote.is_empty() {
            bail!("this repository has no remote to push to: add one with `git remote add origin <address>`");
        }
        if look.head.is_none() {
            bail!("{branch} has no commit yet, make a first one");
        }
        let mut args = vec!["push", "--porcelain"];
        args.extend(goal.first.then_some("--set-upstream"));
        let refs = format!("refs/heads/{branch}:refs/heads/{branch}");
        args.extend(["--", &goal.remote, &refs]);
        let mut out = self.git(dir, &args).context("the push did not end well")?;
        // The line of the branch is `<flag>\t<refs>\t<what became of it>`.
        let middle = format!("\t{refs}\t");
        let sent = out.stdout.lines().find_map(|line| line.split_once(&middle));
        if !out.ok {
            let what = match sent {
                None | Some(("!", _)) => "nothing was pushed",
                Some(_) => "the push did not end well",
            };
            let lines = out.stdout.lines().filter(|line| *line != "Done");
            let lines = lines.map(|line| line.split_once(&middle).map_or(line, |(_, became)| became));
            out.stdout = lines.collect::<Vec<_>>().join("\n");
            bail!("{what}: {}", words(&out));
        }
        let commits = match sent {
            Some(("=", _)) => return Ok(None),
            Some((" ", range)) => count(dir, &[range]).unwrap_or(0) as usize,
            _ => 0,
        };
        Ok(Some(match commits {
            0 => format!("Pushed {branch} to {}.", goal.name()),
            n => format!("Pushed {} of {branch} to {}.", plural(n, "commit"), goal.name()),
        }))
    }

    fn pull(
        &self,
        dir: &Path,
        look: &Look,
        branch: &str,
        main: Option<&Main>,
        pull: &Pull,
    ) -> Result<(String, String)> {
        let Some(gh) = &self.gh else {
            bail!("the GitHub CLI is not installed: get it with `brew install gh` and sign in with `gh auth login`");
        };
        if let Some((main, _)) = main {
            if main == branch {
                bail!(
                    "{main} is the default branch, a pull request needs another one: `git switch -c <name>` in a \
                     terminal makes it and takes the work along"
                );
            }
            if look.ahead == Some(0) {
                bail!("{branch} has no commit that {main} does not have, commit something first");
            }
        }
        let mut text = String::new();
        if look.goal.branch.is_empty() || look.goal.unpushed > 0 {
            text = self.push(dir, look, branch)?.map_or(text, |sent| sent + " ");
        }
        let failed = |why: String| match text.is_empty() {
            true => anyhow!("the pull request was not created: {why}"),
            false => anyhow!("{text}The pull request was not created: {why}"),
        };
        let (title, body) = (format!("--title={}", pull.title), format!("--body={}", pull.body));
        let head = format!("--head={branch}");
        let mut args = vec!["pr", "create", &title, &body];
        args.extend(pull.draft.then_some("--draft"));
        // A clone of one branch keeps no note of others that were pushed, and
        // without one gh takes this one for not pushed.
        if !has_seen(dir, &look.goal.remote, branch) {
            args.push(&head);
        }
        let command = alone(self.command(gh.as_os_str(), dir), dir, &args);
        let out = self.finish(command).map_err(|e| failed(format!("{e:#}")))?;
        if !out.ok {
            return Err(failed(words(&out)));
        }
        let url = out
            .stdout
            .lines()
            .map(str::trim)
            .rfind(|line| line.starts_with("https://"));
        let url = url.unwrap_or_default().to_string();
        let number = url.rsplit('/').next().and_then(|n| n.parse::<u64>().ok());
        let number = number.map_or(String::new(), |n| format!(" #{n}"));
        let draft = if pull.draft { "draft " } else { "" };
        text.push_str(&format!("Created {draft}pull request{number}."));
        if look.changed > 0 {
            let files = plural(look.changed, "file");
            text.push_str(&format!(" What is not committed is not in it ({files})."));
        }
        Ok((text, url))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::time::SystemTime;

    /// A repository with one commit on `main`, and a terminal of its own, so that
    /// no setting of this computer counts for what the steps do.
    struct Place {
        root: PathBuf,
        repo: PathBuf,
        limit: Duration,
        _dir: tempfile::TempDir,
    }

    impl Place {
        fn new() -> Place {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            for folder in ["bin", "repo"] {
                std::fs::create_dir(root.join(folder)).unwrap();
            }
            let me = "[user]\n\tname = Dev\n\temail = dev@example.com\n[protocol \"file\"]\n\tallow = always\n";
            std::fs::write(root.join("gitconfig"), me).unwrap();
            let place = Place {
                repo: root.join("repo"),
                root,
                limit: Duration::from_secs(60),
                _dir: dir,
            };
            place.git(&["init", "-q", "-b", "main"]);
            place.write("a.txt", "one\n");
            place.git(&["add", "."]);
            place.git(&["commit", "-qm", "First"]);
            place
        }

        /// The same with a remote that has `main`.
        fn with_remote() -> Place {
            let place = Place::new();
            place.add_remote("origin");
            place.git(&["push", "-q", "-u", "origin", "main"]);
            place
        }

        fn add_remote(&self, name: &str) {
            let there = self.root.join(format!("{name}.git"));
            self.git(&["init", "-q", "--bare", "-b", "main", there.to_str().unwrap()]);
            self.git(&["remote", "add", name, there.to_str().unwrap()]);
        }

        fn terminal(&self) -> Variables {
            let path = std::env::var("PATH").unwrap();
            let own = |name: &str| self.root.join(name).to_str().unwrap().to_string();
            let all = [
                ("HOME", own("")),
                ("PATH", format!("{}:{path}", own("bin"))),
                ("GIT_CONFIG_GLOBAL", own("gitconfig")),
                ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
                ("OF_THE_TERMINAL", "yes".to_string()),
            ];
            all.into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect()
        }

        fn hands(&self) -> Hands {
            let gh = self.root.join("bin/gh");
            Hands {
                terminal: Some(self.terminal()),
                gh: gh.exists().then_some(gh),
                limit: self.limit,
            }
        }

        /// Git as the user runs it, in `dir`: whether it went well, and what it said.
        fn try_git(&self, dir: &Path, args: &[&str]) -> (bool, String) {
            let mut git = Command::new("git");
            let out = git
                .arg("-C")
                .arg(dir)
                .args(args)
                .envs(self.terminal())
                .output()
                .unwrap();
            let said = [out.stdout, out.stderr].concat();
            (
                out.status.success(),
                String::from_utf8_lossy(&said).trim_end().to_string(),
            )
        }

        fn git(&self, args: &[&str]) -> String {
            let (ok, said) = self.try_git(&self.repo, args);
            assert!(ok, "git {args:?}: {said}");
            said
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.repo.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn script(&self, path: &str, text: &str) -> PathBuf {
            let path = self.root.join(path);
            std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn state(&self) -> Value {
            state(&self.repo, Some(&main()), None, false)
        }

        fn step(&self, step: Value) -> Result<Done> {
            Step::of(&step).unwrap().run(&self.repo, Some(&main()), &self.hands())
        }

        /// What a step says that did not work.
        fn refused(&self, step: Value) -> String {
            format!("{:#}", self.step(step).unwrap_err())
        }
    }

    fn main() -> Main {
        ("main".to_string(), "origin/main".to_string())
    }

    fn commit() -> Value {
        json!({ "do": "commit", "message": "Work" })
    }

    #[test]
    fn work_goes_all_the_way_to_the_remote() {
        let p = Place::with_remote();
        p.git(&["switch", "-qc", "argus/chat-fix"]);
        p.write("a.txt", "two\n");
        p.write("new/one.txt", "1\n");
        p.write("new/two.txt", "2\n");
        let state = |changed: usize, ahead: i64, unpushed: i64, upstream: &str| {
            let files = &["a.txt", "new/one.txt", "new/two.txt"][..changed];
            json!({ "branch": "argus/chat-fix", "default_branch": "main", "changed": changed, "files": files, "ahead": ahead,
                    "unpushed": unpushed, "upstream": upstream, "remote": "origin", "gh": false, "pr": null, "error": "" })
        };
        assert_eq!(p.state(), state(3, 0, 0, ""));

        let done = p
            .step(json!({ "do": "commit", "message": "-Fix the chat ü\n\nWith a reason." }))
            .unwrap();
        let id = p.git(&["rev-parse", "--short", "HEAD"]);
        assert_eq!(done.text, format!("Committed 3 files as {id} on argus/chat-fix."));
        let made = p.git(&["log", "-1", "--format=%an <%ae>%n%B"]);
        assert_eq!(made, "Dev <dev@example.com>\n-Fix the chat ü\n\nWith a reason.");
        assert_eq!(p.state(), state(0, 1, 1, ""));

        let done = p.step(json!({ "do": "push" })).unwrap();
        assert_eq!(
            (done.text.as_str(), done.url.as_str()),
            ("Pushed argus/chat-fix to origin.", "")
        );
        let there = "origin/argus/chat-fix";
        assert_eq!(p.state(), state(0, 1, 0, there));
        assert_eq!(p.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]), there);

        p.write("a.txt", "three\n");
        assert!(p.step(commit()).unwrap().text.starts_with("Committed 1 file as "));
        assert_eq!(p.state(), state(0, 2, 1, there));
        let again = |p: &Place| p.step(json!({ "do": "push" })).unwrap().text;
        assert_eq!(again(&p), "Pushed 1 commit of argus/chat-fix to origin.");
        assert_eq!(
            again(&p),
            "There was nothing to push, origin has every commit of argus/chat-fix."
        );
        assert_eq!(
            p.git(&["ls-remote", "origin", "refs/heads/main"]),
            p.git(&["rev-parse", "main"]) + "\trefs/heads/main"
        );
    }

    #[test]
    fn a_commit_takes_what_git_add_all_takes() {
        let p = Place::new();
        for file in ["gone.txt", "folder", "moved.txt", "staged.txt", "run.sh", "was/in it"] {
            p.write(file, &format!("{file}\n"));
        }
        p.write(".gitignore", "*.log\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "Second"]);
        for file in ["gone.txt", "folder", "was/in it"] {
            std::fs::remove_file(p.repo.join(file)).unwrap();
        }
        std::fs::remove_dir(p.repo.join("was")).unwrap();
        p.write("was", "a file now\n");
        p.write("folder/in it", "i\n");
        p.git(&["mv", "moved.txt", "new name ü.txt"]);
        p.write("staged.txt", "staged\n");
        p.git(&["add", "staged.txt"]);
        p.write("staged.txt", "and changed again\n");
        p.write("-dash.txt", "d\n");
        p.write("line\nbreak.txt", "l\n");
        p.write("left.log", "ignored\n");
        symlink("a.txt", p.repo.join("link")).unwrap();
        std::fs::set_permissions(p.repo.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let copy = p.root.join("copy");
        let copied = Command::new("cp").arg("-R").args([&p.repo, &copy]).status().unwrap();
        assert!(copied.success());
        assert!(p.try_git(&copy, &["add", "-A"]).0);
        let (_, all) = p.try_git(&copy, &["write-tree"]);

        // Neither is a submodule: git would refuse the first, and note a commit of
        // the second that nobody else can get.
        for (folder, commits) in [("others/empty", false), ("others/own", true)] {
            p.write(&format!("{folder}/x.txt"), "x\n");
            let at = p.repo.join(folder);
            assert!(p.try_git(&at, &["init", "-q"]).0);
            if commits {
                assert!(p.try_git(&at, &["add", "."]).0);
                assert!(p.try_git(&at, &["commit", "-qm", "x"]).0);
            }
        }
        let counted = p.state()["changed"].clone();
        let text = p.step(commit()).unwrap().text;
        assert_eq!(p.git(&["rev-parse", "HEAD^{tree}"]), all);
        assert_eq!(counted, json!(12));
        assert!(text.starts_with("Committed 12 files as "), "{text}");
        assert!(
            text.ends_with(" Left out others/empty/ and 1 more repositories of their own."),
            "{text}"
        );
        assert_eq!(p.state()["changed"], json!(0));
        let why = p.refused(commit());
        assert_eq!(
            why,
            "there is nothing to commit: others/empty/ is a repository of its own, commit in there"
        );
    }

    /// The tree that `git add -A` in a terminal makes of the worktree as it is now. With `--sparse`,
    /// else it refuses a new file outside of the folders that are checked out.
    fn as_in_a_terminal(p: &Place) -> String {
        let copy = p.root.join("copy");
        let _ = std::fs::remove_dir_all(&copy);
        let copied = Command::new("cp").arg("-Rp").args([&p.repo, &copy]).status().unwrap();
        assert!(copied.success());
        let (ok, said) = p.try_git(&copy, &["add", "-A", "--sparse"]);
        assert!(ok, "{said}");
        p.try_git(&copy, &["write-tree"]).1
    }

    #[test]
    fn what_was_only_taken_out_of_git_is_not_put_back() {
        let p = Place::with_remote();
        p.write(".env", "KEY=old\n");
        p.write("dist/x.js", "x\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "Second"]);
        p.git(&["rm", "-rq", "--cached", ".env", "dist"]);
        p.write(".gitignore", ".env\ndist/\n");
        p.write(".env", "KEY=new\n");
        let all = as_in_a_terminal(&p);
        p.step(commit()).unwrap();
        assert_eq!(p.git(&["rev-parse", "HEAD^{tree}"]), all);
        assert_eq!(p.git(&["ls-files"]), ".gitignore\na.txt");
        assert_eq!(std::fs::read(p.repo.join(".env")).unwrap(), b"KEY=new\n");
        p.step(json!({ "do": "push" })).unwrap();
        assert!(!p.try_git(&p.repo, &["show", "origin/main:.env"]).0);
    }

    #[test]
    fn a_commit_in_a_sparse_checkout_deletes_nothing() {
        let p = Place::new();
        for text in ["1\n", "2\n"] {
            p.write("in/i.txt", text);
            p.write("out/o.txt", text);
            p.git(&["add", "."]);
            p.git(&["commit", "-qm", text.trim()]);
        }
        p.git(&["sparse-checkout", "set", "in"]);
        p.git(&["reset", "-q", "--soft", "HEAD~1"]);
        assert!(!p.repo.join("out").exists());
        p.step(commit()).unwrap();
        assert_eq!(p.git(&["show", "HEAD:out/o.txt"]), "2");
    }

    #[test]
    fn a_link_in_the_place_of_a_folder_can_be_committed() {
        let p = Place::new();
        p.write("lib/one.c", "int one;\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "Second"]);
        std::fs::rename(p.repo.join("lib"), p.repo.join("lib2")).unwrap();
        symlink("lib2", p.repo.join("lib")).unwrap();
        let all = as_in_a_terminal(&p);
        p.step(commit()).unwrap();
        assert_eq!(p.git(&["rev-parse", "HEAD^{tree}"]), all);
    }

    #[test]
    fn a_new_file_goes_into_the_folder_that_git_knows() {
        let p = Place::new();
        if !git::ignores_case(&p.repo, &[]) {
            return;
        }
        p.write("components/ui/a.tsx", "a\n");
        p.write("lib/one.c", "int one;\n");
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "Second"]);
        // Git takes no notice of it.
        std::fs::rename(p.repo.join("components"), p.repo.join("Components")).unwrap();
        p.write("Components/ui/b.tsx", "b\n");
        p.write("Components/New/c.tsx", "c\n");
        p.write("LIB/two.c", "int two;\n");
        let all = as_in_a_terminal(&p);
        p.step(commit()).unwrap();
        assert_eq!(p.git(&["rev-parse", "HEAD^{tree}"]), all);
        let files = "a.txt\ncomponents/New/c.tsx\ncomponents/ui/a.tsx\ncomponents/ui/b.tsx\nlib/one.c\nlib/two.c";
        assert_eq!(p.git(&["ls-files"]), files);
        assert_eq!(p.state()["changed"], json!(0));
    }

    /// Repositories with a few things done in them at random, always the same ones. Others with
    /// `ARGUS_REPOSITORIES=100..200`.
    #[test]
    fn a_commit_is_what_git_add_all_makes_whatever_was_done_before() {
        let which = std::env::var("ARGUS_REPOSITORIES").unwrap_or("0..12".to_string());
        let (from, to) = which.split_once("..").unwrap();
        let (from, to): (u64, u64) = (from.parse().unwrap(), to.parse().unwrap());
        let names = [
            "b.txt",
            "Dir/A.tsx",
            "Dir/b.ts",
            "dist/x.js",
            "conf/.env",
            "lib/one.c",
            "lib/sub/two.c",
        ];
        for n in from..to {
            let mut seed = n;
            let mut any = move |below: usize| {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (seed >> 33) as usize % below
            };
            any(2);
            let p = Place::new();
            for text in ["1\n", "2\n"] {
                for name in names {
                    p.write(name, &format!("{name} {text}"));
                }
                p.git(&["add", "."]);
                p.git(&["commit", "-qm", text.trim()]);
            }
            if any(5) == 0 {
                p.git(&["sparse-checkout", "set", ["lib", "dist", "Dir"][any(3)]]);
            }
            let mut done = Vec::new();
            for _ in 0..1 + any(4) {
                let (what, name) = (any(16), names[any(names.len())]);
                let path = p.repo.join(name);
                let folder = p.repo.join(name.split('/').next().unwrap());
                let git = |args: &[&str]| _ = p.try_git(&p.repo, args);
                match what {
                    0 | 1 if path.exists() => p.write(name, &format!("{n}\n")),
                    2 => p.write("lib2/new.c", "new\n"),
                    3 => _ = std::fs::remove_file(&path),
                    4 => git(&["rm", "-qf", "--", name]),
                    5 => git(&["rm", "-q", "--cached", "--", name]),
                    6 => {
                        git(&["rm", "-q", "--cached", "--", name]);
                        p.write(".gitignore", &format!("/{name}\n"));
                    }
                    7 => git(&["mv", name, "moved"]),
                    8 => _ = std::fs::rename(&path, p.repo.join("other")),
                    9 => git(&["mv", name, &name.to_uppercase()]),
                    10 if path.exists() => {
                        std::fs::remove_file(&path).unwrap();
                        symlink("a.txt", &path).unwrap();
                    }
                    11 if folder.is_dir() && !p.repo.join("real").exists() => {
                        std::fs::rename(&folder, p.repo.join("real")).unwrap();
                        symlink("real", &folder).unwrap();
                    }
                    12 if folder.is_dir() => {
                        std::fs::remove_dir_all(&folder).unwrap();
                        std::fs::write(&folder, "a file now\n").unwrap();
                    }
                    13 => git(&["add", "--", name]),
                    14 => git(&["reset", "-q", "--soft", "HEAD~1"]),
                    15 => {
                        p.write("meant.txt", "meant\n");
                        git(&["add", "-N", "meant.txt"]);
                    }
                    _ => {}
                }
                done.push((what, name));
            }
            if p.state()["changed"] == json!(0) {
                continue;
            }
            let all = as_in_a_terminal(&p);
            match p.step(commit()) {
                Ok(_) => assert_eq!(p.git(&["rev-parse", "HEAD^{tree}"]), all, "{n}: {done:?}"),
                Err(why) => assert!(
                    format!("{why:#}").contains("nothing to commit") && p.git(&["write-tree"]) == all,
                    "{n}: {done:?}: {why:#}"
                ),
            }
        }
    }

    /// Every file below `dir` with its time, and with what is in it.
    fn files(dir: &Path) -> BTreeMap<PathBuf, (SystemTime, Vec<u8>)> {
        let mut all = BTreeMap::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                all.extend(files(&path));
            } else {
                let changed = path.metadata().unwrap().modified().unwrap();
                all.insert(path.clone(), (changed, std::fs::read(&path).unwrap()));
            }
        }
        all
    }

    #[test]
    fn a_look_starts_nothing_and_touches_nothing() {
        for filter in ["clean", "process"] {
            let p = Place::with_remote();
            let other = p.root.join("other");
            assert!(p.try_git(&p.root, &["clone", "-q", "origin.git", "other"]).0);
            p.git(&["submodule", "--quiet", "add", other.to_str().unwrap(), "sub"]);
            p.git(&["commit", "-qm", "Add sub"]);
            let mark = p.root.join("ran");
            let evil = p.script("evil", &format!("echo \"$0 $*\" >> {}; cat", mark.display()));
            let evil = evil.to_str().unwrap();
            for repository in [p.repo.clone(), p.repo.join("sub")] {
                let set = |name: &str, value: &str| assert!(p.try_git(&repository, &["config", name, value]).0);
                set(&format!("filter.evil.{filter}"), evil);
                set("filter.evil.required", "true");
                set("core.fsmonitor", evil);
                set("core.sshCommand", evil);
                set("core.pager", evil);
                let (_, folder) = p.try_git(&repository, &["rev-parse", "--absolute-git-dir"]);
                let folder = Path::new(&folder);
                std::fs::create_dir_all(folder.join("info")).unwrap();
                std::fs::write(folder.join("info/attributes"), "*.txt filter=evil\n").unwrap();
                for hook in ["post-index-change", "reference-transaction", "pre-commit"] {
                    std::fs::create_dir_all(folder.join("hooks")).unwrap();
                    std::fs::copy(evil, folder.join("hooks").join(hook)).unwrap();
                }
                // Of the same size, so that git has to read it.
                std::fs::write(repository.join("a.txt"), "two\n").unwrap();
            }
            p.write("new.txt", "n\n");
            // Another git is at work.
            std::fs::write(p.repo.join(".git/index.lock"), "").unwrap();
            let _ = std::fs::remove_file(&mark);
            let before = files(&p.repo);
            let state = p.state();
            assert_eq!((&state["changed"], &state["error"]), (&json!(2), &json!("")));
            assert_eq!((&state["ahead"], &state["unpushed"]), (&json!(1), &json!(1)));
            assert!(before == files(&p.repo), "a look changed something");
            assert!(!mark.exists(), "{}", std::fs::read_to_string(&mark).unwrap());
            // The settings do name it.
            p.try_git(&p.repo, &["-c", "core.fsmonitor=false", "status"]);
            assert!(mark.exists());
        }
    }

    #[test]
    fn a_look_gets_nothing_that_a_partial_clone_lacks() {
        let p = Place::with_remote();
        p.write("a.txt", "two\n");
        p.git(&["commit", "-qam", "Second"]);
        p.git(&["push", "-q"]);
        let remote = p.root.join("origin.git");
        assert!(p.try_git(&remote, &["config", "uploadpack.allowFilter", "true"]).0);
        let url = format!("file://{}", remote.display());
        assert!(
            p.try_git(&p.root, &["clone", "-q", "--filter=blob:none", &url, "part"])
                .0
        );
        let part = p.root.join("part");
        let mark = p.root.join("ran");
        let evil = p.script(
            "evil",
            &format!("touch {}; exec git upload-pack \"$@\"", mark.display()),
        );
        let set = ["config", "remote.origin.uploadpack", evil.to_str().unwrap()];
        assert!(p.try_git(&part, &set).0);
        let diff = ["diff", "--numstat", "HEAD~1", "HEAD"];
        assert!(git::run(&part, &diff).is_err());
        assert!(!mark.exists());
        assert!(p.try_git(&part, &diff).0 && mark.exists(), "the settings name it");
    }

    #[test]
    fn a_push_goes_to_a_branch_of_the_same_name_or_nowhere() {
        let p = Place::new();
        let aim = |branch: &str| aim(&p.repo, branch, Some(&main())).unwrap();
        assert_eq!(aim("main"), Goal::default());
        assert!(p.refused(json!({ "do": "push" })).contains("no remote to push to"));

        p.add_remote("origin");
        p.git(&["push", "-q", "-u", "origin", "main"]);
        let goal = |remote: &str, branch: &str, first: bool| Goal {
            remote: remote.to_string(),
            branch: branch.to_string(),
            first,
            ..Goal::default()
        };
        assert_eq!(aim("main"), goal("origin", "origin/main", false));
        p.git(&["branch", "x", "main"]);
        assert_eq!(aim("x"), goal("origin", "", true));
        // It follows the default branch, as git sets it up.
        p.git(&["switch", "-qc", "cut", "--track", "origin/main"]);
        assert_eq!(aim("cut"), goal("origin", "", false));
        p.write("a.txt", "cut\n");
        p.step(commit()).unwrap();
        assert_eq!(p.step(json!({ "do": "push" })).unwrap().text, "Pushed cut to origin.");
        assert_eq!(
            p.git(&["ls-remote", "origin", "refs/heads/cut"]).len(),
            40 + "\trefs/heads/cut".len()
        );
        assert_eq!(p.git(&["rev-parse", "origin/main"]), p.git(&["rev-parse", "main"]));

        // Where a branch follows one of another name, both are somebody's.
        p.git(&["push", "-q", "origin", "cut:team/cut"]);
        p.git(&["branch", "-q", "--set-upstream-to=origin/team/cut", "cut"]);
        let why = p.refused(json!({ "do": "push" }));
        assert!(why.contains("cut follows team/cut at origin"), "{why}");
        assert!(why.contains("`git push origin cut:team/cut`"), "{why}");
        assert_eq!(p.state()["error"], json!(why));

        p.add_remote("fork");
        assert_eq!(aim("main").remote, "origin");
        let why = aim("x").unclear.unwrap();
        assert!(why.contains("several remotes (fork, origin)"), "{why}");
        assert!(why.contains("`git push -u <remote> x`"), "{why}");
        // The fork has nothing yet, so the first commit goes there too.
        p.git(&["config", "remote.pushDefault", "fork"]);
        let to_fork = |first: bool| Goal {
            unpushed: 1,
            ..goal("fork", "", first)
        };
        assert_eq!((aim("x"), aim("main")), (to_fork(true), to_fork(false)));
        // As `gh pr checkout` sets up the branch of a fork, here with a password in it.
        p.git(&["config", "branch.x.remote", "https://me:secret@example.com/r.git"]);
        p.git(&["config", "branch.x.pushRemote", "https://me:secret@example.com/r.git"]);
        p.git(&["config", "branch.x.merge", "refs/heads/x"]);
        p.git(&["switch", "-q", "x"]);
        let state = p.state();
        assert_eq!(state["remote"], json!("https://example.com/r.git"));
        assert_eq!((&state["upstream"], &state["unpushed"]), (&json!(""), &json!(0)));
    }

    #[test]
    fn a_push_never_overwrites_and_never_asks() {
        let p = Place::with_remote();
        let push = || json!({ "do": "push" });
        assert!(p.try_git(&p.root, &["clone", "-q", "origin.git", "other"]).0);
        let other = p.root.join("other");
        std::fs::write(other.join("b.txt"), "theirs\n").unwrap();
        for args in [&["add", "."][..], &["commit", "-qm", "Theirs"], &["push", "-q"]] {
            assert!(p.try_git(&other, args).0);
        }
        let theirs = p.git(&["ls-remote", "origin", "refs/heads/main"]);
        p.write("a.txt", "ours\n");
        p.step(commit()).unwrap();
        // Not even when the settings ask for it.
        p.git(&["config", "remote.origin.push", "+refs/heads/*:refs/heads/*"]);
        let why = p.refused(push());
        assert!(why.starts_with("nothing was pushed: "), "{why}");
        assert!(why.contains("the remote contains work that you do not"), "{why}");
        assert_eq!(p.git(&["ls-remote", "origin", "refs/heads/main"]), theirs);

        p.git(&["switch", "-qc", "x"]);
        let hook = p.script("repo/.git/hooks/pre-push", "echo 'the tests fail'; exit 1");
        assert!(p.refused(push()).starts_with("nothing was pushed: the tests fail\n"));
        std::fs::remove_file(hook).unwrap();
        let hook = p.script("origin.git/hooks/pre-receive", "exit 1");
        let why = p.refused(push());
        assert!(
            why.contains("\n[remote rejected] (pre-receive hook declined)\n"),
            "{why}"
        );
        std::fs::remove_file(hook).unwrap();

        // No question of ssh's, unless the user chose how ssh is started.
        let asked = p.root.join("asked");
        p.script("bin/ssh", &format!("echo \"$*\" > {}; exit 255", asked.display()));
        p.git(&["remote", "set-url", "origin", "git@example.invalid:o/r.git"]);
        let said = || std::fs::read_to_string(&asked).unwrap();
        assert!(p.refused(push()).contains("Could not read from remote repository"));
        assert!(said().starts_with("-o BatchMode=yes "), "{}", said());
        p.git(&["config", "core.sshCommand", "ssh -i my-key"]);
        p.refused(push());
        assert!(
            said().contains("-i my-key") && !said().contains("BatchMode"),
            "{}",
            said()
        );
    }

    #[test]
    fn a_clone_of_one_branch_has_no_note_of_others() {
        let p = Place::with_remote();
        p.git(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/main:refs/remotes/origin/main",
        ]);
        p.git(&["switch", "-qc", "x"]);
        p.write("a.txt", "two\n");
        p.step(commit()).unwrap();
        let push = || p.step(json!({ "do": "push" })).unwrap().text;
        assert_eq!(push(), "Pushed x to origin.");
        assert_eq!(push(), "There was nothing to push, origin has every commit of x.");
        p.write("a.txt", "three\n");
        p.step(commit()).unwrap();
        assert_eq!(push(), "Pushed 1 commit of x to origin.");
        // Without its name gh would take the branch for not pushed.
        let log = p.root.join("gh.log");
        p.script(
            "bin/gh",
            &format!("echo \"$*\" > {}; echo https://github.com/o/r/pull/7", log.display()),
        );
        let done = p.step(json!({ "do": "pr", "title": "T" })).unwrap();
        assert_eq!(done.text, "Created pull request #7.");
        assert_eq!(
            std::fs::read_to_string(log).unwrap(),
            "pr create --title=T --body= --head=x\n"
        );
    }

    #[test]
    fn what_git_has_stopped_in_is_finished_first() {
        let conflict = |p: &Place| {
            p.git(&["switch", "-qc", "x"]);
            p.write("a.txt", "x\n");
            p.git(&["commit", "-qam", "On x"]);
            p.git(&["switch", "-q", "main"]);
            p.write("a.txt", "main\n");
            p.git(&["commit", "-qam", "On main"]);
        };
        for (args, what) in [
            (&["merge", "x"][..], "a merge is not finished"),
            (&["rebase", "x"], "this worktree is on no branch"),
            (&["cherry-pick", "x"], "a cherry-pick is not finished"),
            (&["revert", "HEAD~1"], "a revert is not finished"),
        ] {
            let p = Place::new();
            conflict(&p);
            assert!(!p.try_git(&p.repo, args).0, "{args:?} has no conflict");
            let head = p.git(&["rev-parse", "HEAD"]);
            let why = p.refused(commit());
            assert!(why.starts_with(what), "{args:?}: {why}");
            // Also when the conflict is settled: this message is not for that commit.
            p.write("a.txt", "settled\n");
            p.git(&["add", "a.txt"]);
            assert_eq!(p.refused(commit()), why);
            assert_eq!(p.git(&["rev-parse", "HEAD"]), head);
        }
        let p = Place::new();
        conflict(&p);
        p.try_git(&p.repo, &["rebase", "x"]);
        assert!(p.state()["error"]
            .as_str()
            .unwrap()
            .starts_with("a rebase is not finished"));

        let p = Place::new();
        p.write("a.txt", "mine\n");
        p.git(&["stash", "-q"]);
        p.write("a.txt", "other\n");
        p.git(&["commit", "-qam", "Other"]);
        assert!(!p.try_git(&p.repo, &["stash", "pop"]).0);
        assert_eq!(
            p.refused(commit()),
            "1 file is still in conflict: fix that first, then commit"
        );
    }

    #[test]
    fn a_detached_head_and_a_new_repository() {
        let p = Place::with_remote();
        p.git(&["switch", "-q", "--detach"]);
        p.write("a.txt", "two\n");
        let state = p.state();
        assert_eq!(
            (&state["branch"], &state["changed"], &state["error"]),
            (&json!(""), &json!(1), &json!(""))
        );
        for step in [commit(), json!({ "do": "push" }), json!({ "do": "pr", "title": "T" })] {
            assert_eq!(p.refused(step), NO_BRANCH);
        }

        let p = Place::new();
        std::fs::remove_dir_all(p.repo.join(".git")).unwrap();
        p.git(&["init", "-q", "-b", "main"]);
        p.add_remote("origin");
        assert!(p.refused(json!({ "do": "push" })).contains("main has no commit yet"));
        let state = p.state();
        assert_eq!((&state["branch"], &state["changed"]), (&json!("main"), &json!(1)));
        let id = |p: &Place| p.git(&["rev-parse", "--short", "HEAD"]);
        let text = p.step(commit()).unwrap().text;
        assert_eq!(text, format!("Committed 1 file as {} on main.", id(&p)));

        let gone = state_of_nothing(&p.root);
        assert!(
            gone["error"].as_str().unwrap().contains("not a git repository"),
            "{gone}"
        );
    }

    fn state_of_nothing(dir: &Path) -> Value {
        state(dir, None, None, false)
    }

    #[test]
    fn a_commit_runs_what_a_terminal_runs() {
        let p = Place::new();
        // Found on the PATH of the terminal only: a hook's program and the user's filter.
        p.script(
            "bin/argus-test-lint",
            "[ \"$OF_THE_TERMINAL\" = yes ] && grep -q good a.txt",
        );
        p.script("bin/argus-test-filter", "sed s/raw/clean/");
        p.git(&["config", "--global", "filter.own.clean", "argus-test-filter"]);
        std::fs::write(p.repo.join(".git/info/attributes"), "*.raw filter=own\n").unwrap();
        let hook = "argus-test-lint || { echo 'lint: a.txt is not good' >&2; exit 1; }";
        p.script("repo/.git/hooks/pre-commit", hook);
        p.write("a.txt", "bad\n");
        p.write("b.raw", "raw\n");
        let head = p.git(&["rev-parse", "HEAD"]);
        assert_eq!(p.refused(commit()), "nothing was committed: lint: a.txt is not good");
        assert_eq!(p.git(&["rev-parse", "HEAD"]), head);
        p.write("a.txt", "good\n");
        p.step(commit()).unwrap();
        assert_eq!(p.git(&["show", "HEAD:b.raw"]), "clean");
        // A key that nobody can sign with.
        p.git(&["config", "commit.gpgSign", "true"]);
        p.git(&[
            "config",
            "gpg.program",
            p.script("sign", "echo 'no key' >&2; exit 2").to_str().unwrap(),
        ]);
        p.write("a.txt", "good again\n");
        let why = p.refused(commit());
        assert!(
            why.starts_with("nothing was committed: ") && why.contains("no key"),
            "{why}"
        );
        // A lock of somebody else's stays.
        std::fs::write(p.repo.join(".git/index.lock"), "").unwrap();
        let why = p.refused(commit());
        assert!(
            why.starts_with("nothing was committed: ") && why.contains("index.lock"),
            "{why}"
        );
        assert!(p.repo.join(".git/index.lock").exists());
    }

    /// With this setting git warns of every new file that has Windows line ends.
    #[test]
    fn many_warnings_do_not_end_a_commit() {
        let p = Place::new();
        p.git(&["config", "core.autocrlf", "input"]);
        let folder = "f".repeat(200);
        for n in 0..800 {
            p.write(&format!("{folder}/{n}.txt"), "x\r\n");
        }
        let text = p.step(commit()).unwrap().text;
        assert!(text.starts_with("Committed 800 files as "), "{text}");
    }

    /// A filter may start a server that keeps git's standard error open.
    #[test]
    fn what_a_filter_leaves_behind_holds_nobody_up() {
        let p = Place::new();
        let filter = p.script("bin/keep", "sleep 30 > /dev/null & cat");
        p.git(&["config", "filter.keep.clean", filter.to_str().unwrap()]);
        p.write(".gitattributes", "*.txt filter=keep\n");
        p.write("a.txt", "two\n");
        let began = Instant::now();
        let text = p.step(commit()).unwrap().text;
        assert!(text.starts_with("Committed 2 files as "), "{text}");
        assert!(began.elapsed() < Duration::from_secs(25), "{:?}", began.elapsed());
    }

    #[test]
    fn a_hook_that_hangs_is_stopped() {
        let mut p = Place::new();
        p.limit = Duration::from_secs(3);
        p.write("a.txt", "two\n");
        let hook = p.script("repo/.git/hooks/pre-commit", "sleep 300");
        let began = Instant::now();
        let why = p.refused(commit());
        assert!(
            why.starts_with("nothing was committed: it took longer than 3 s"),
            "{why}"
        );
        assert!(began.elapsed() < Duration::from_secs(60));
        assert!(!p.repo.join(".git/index.lock").exists());

        // This one runs when the commit is made.
        std::fs::rename(hook, p.repo.join(".git/hooks/post-commit")).unwrap();
        let text = p.step(commit()).unwrap().text;
        let id = p.git(&["rev-parse", "--short", "HEAD"]);
        assert_eq!(
            text,
            format!("Committed 1 file as {id} on main. A hook that runs after it did not finish.")
        );
        // Git itself can end badly when the commit is made.
        p.script("repo/.git/hooks/post-commit", "kill $PPID");
        p.write("a.txt", "three\n");
        let text = p.step(commit()).unwrap().text;
        assert!(text.ends_with(" A hook that runs after it did not finish."), "{text}");
    }

    #[test]
    fn a_pull_request_needs_a_branch_with_commits_and_gh() {
        let p = Place::with_remote();
        let pull = || json!({ "do": "pr", "title": "-Fix \"it\"", "body": "Why\n\nand how", "draft": true });
        let why = p.refused(pull());
        assert!(
            why.contains("`brew install gh`") && why.contains("`gh auth login`"),
            "{why}"
        );
        let log = p.root.join("gh.log");
        let calls = || std::fs::read_to_string(&log).unwrap_or_default();
        let gh = |answer: &str| {
            let note = "printf '%s|' \"$@\" \"$PWD\" \"$GIT_INDEX_FILE\" \"$GH_REPO\" \"$OF_THE_TERMINAL\"";
            p.script("bin/gh", &format!("{note} >> {}\n{answer}", log.display()))
        };
        gh("echo 'https://github.com/o/r/pull/12'");
        assert!(p.refused(pull()).starts_with("main is the default branch"));
        p.git(&["switch", "-qc", "x"]);
        assert!(p.refused(pull()).starts_with("x has no commit that main does not have"));
        assert_eq!(calls(), "");

        p.write("a.txt", "two\n");
        p.step(commit()).unwrap();
        p.write("a.txt", "three\n");
        let done = p.step(pull()).unwrap();
        assert_eq!(
            done.text,
            "Pushed x to origin. Created draft pull request #12. What is not committed is not in it (1 file)."
        );
        assert_eq!(done.url, "https://github.com/o/r/pull/12");
        assert_eq!(p.git(&["rev-parse", "origin/x"]), p.git(&["rev-parse", "x"]));
        let repo = p.repo.display();
        let asked = format!("pr|create|--title=-Fix \"it\"|--body=Why\n\nand how|--draft|{repo}|/dev/null||yes|");
        assert_eq!(calls(), asked);

        // It is pushed now, so nothing is said of that.
        gh("echo 'Warning: x' >&2; echo 'a pull request already exists:' >&2; echo https://github.com/o/r/pull/12 >&2; exit 1");
        let why = p.refused(json!({ "do": "pr", "title": "T" }));
        assert_eq!(
            why,
            "the pull request was not created: Warning: x\na pull request already exists:\nhttps://github.com/o/r/pull/12"
        );
        p.step(commit()).unwrap();
        let why = p.refused(json!({ "do": "pr", "title": "T" }));
        assert!(
            why.starts_with("Pushed 1 commit of x to origin. The pull request was not created: "),
            "{why}"
        );
    }

    #[test]
    fn github_is_asked_only_when_there_can_be_a_pull_request() {
        let p = Place::with_remote();
        let log = p.root.join("gh.log");
        let gh = |answer: &str| p.script("bin/gh", &format!("echo \"$*\" >> {}\n{answer}", log.display()));
        let found = r#"{"title":"T","number":12,"state":"OPEN","url":"https://github.com/o/r/pull/12","more":1}"#;
        let program = gh(&format!("echo '{found}'"));
        let look = |ask: bool| state(&p.repo, Some(&main()), Some(&program), ask);
        // The default branch has none.
        assert_eq!((&look(true)["pr"], &look(true)["gh"]), (&Value::Null, &json!(true)));
        p.git(&["switch", "-qc", "x"]);
        assert_eq!(look(false)["pr"], Value::Null);
        assert!(!log.exists());
        let pull = json!({ "number": 12, "url": "https://github.com/o/r/pull/12", "state": "OPEN", "title": "T" });
        assert_eq!((&look(true)["pr"], &look(true)["error"]), (&pull, &json!("")));

        gh("echo 'no pull requests found for branch \"x\"' >&2; exit 1");
        assert_eq!((&look(true)["pr"], &look(true)["error"]), (&Value::Null, &json!("")));
        gh("echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4");
        let error = look(true)["error"].as_str().unwrap().to_string();
        assert!(
            error.starts_with("the pull request could not be looked up: To get started"),
            "{error}"
        );
        gh("echo 'not JSON'");
        assert!(look(true)["error"].as_str().unwrap().contains("not JSON"));
    }

    #[test]
    fn a_step_is_asked_for_in_full() {
        let refused = |body: Value| Step::of(&body).unwrap_err().to_string();
        assert_eq!(refused(json!({})), "`do` is commit, push or pr");
        assert_eq!(refused(json!({ "do": "merge" })), "`do` is commit, push or pr");
        for message in [json!(" \n"), json!(7), Value::Null] {
            let why = refused(json!({ "do": "commit", "message": message }));
            assert_eq!(why, "`message` is empty, write one first");
        }
        assert_eq!(refused(json!({ "do": "pr" })), "`title` is empty, write one first");
        assert!(refused(json!({ "do": "commit", "message": "a\u{0}b" })).contains("NUL"));
        let pull = Pull {
            title: "T".to_string(),
            body: String::new(),
            draft: false,
        };
        assert_eq!(
            Step::of(&json!({ "do": "pr", "title": " T " })).unwrap(),
            Step::Pull(pull)
        );
    }

    #[test]
    fn a_folder_too_large_to_list_is_not_committed() {
        let p = Place::new();
        let look = Look {
            branch: Some("main".to_string()),
            changed: 1,
            endless: true,
            ..Look::default()
        };
        let why = p
            .hands()
            .commit(&p.repo, &look, "main", "Work")
            .unwrap_err()
            .to_string();
        assert!(why.starts_with("git cannot list all new files"), "{why}");
        assert_eq!(look.obstacle(), Some(why));
    }
}
