//! A pull request that nobody clicks: Argus pushes the branch that agents and people worked on
//! together and opens the pull request with the user's `gh`, once the user has allowed that. An
//! agent never pushes.
//!
//! One commit goes to one branch, `argus/<name>`, and never to another one. The first push makes
//! it, and demands that it is not there. A later one names the commit it is at, and that has to be
//! one before the pushed commit: what somebody else pushed is not written over. No hook starts
//! (`quiet`), and it goes only to the address that was noted when the repository was connected.
//! Whatever can be known before is looked at before anything goes out. An error says at which step
//! it happened and what has been done by then, so that the same call can be made again: it goes on
//! where the one before stopped.

use crate::actions::{aim, alone, words, Hands, Main, LIMIT};
use crate::bundle::{check_branch, is_commit_id, shown};
use crate::checkout::last_lines;
use crate::git;
use crate::lane::{check_tree, has, is_slug, move_refs, refs_of, Lane, Move};
use crate::quiet::Quiet;
use crate::util::cut;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::terminal::{self, Variables};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// Most characters of a pull request's text. GitHub takes 65,536.
const MAX_BODY: usize = 60_000;
/// Most characters of its title. GitHub takes 256.
const MAX_TITLE: usize = 200;
/// What the names of the branches begin with that Argus pushes to.
const OURS: &str = "argus/";
/// Below it a repository keeps, by the name of the branch, which commit was pushed last from here.
const PUSHED: &str = "refs/argus/pushed/";
/// How often a push is tried when somebody else pushes at the same time.
const TRIES: usize = 3;

/// The pull request that is wanted.
#[derive(Debug, Clone, Copy)]
pub struct Publish<'a> {
    /// A checkout of the repository. No file of it is changed.
    pub root: &'a Path,
    /// The full id of the commit that is pushed.
    pub commit: &'a str,
    /// The branch it goes to at the remote: `argus/<name>`.
    pub branch: &'a str,
    /// The branch it is to be merged into, `None` for the default branch.
    pub base: Option<&'a str>,
    /// Where the remote was when the repository was connected: `github.com/bat/cart-demo`.
    /// `None` when nobody noted it: then the one that a push of `branch` goes to.
    pub remote: Option<&'a str>,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
    /// The GitHub CLI.
    pub gh: &'a Path,
}

/// The pull request that is there now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub number: u64,
    pub url: String,
    /// It was open before, and only its branch got what was new.
    pub existed: bool,
    /// The remote did not have the commit yet.
    pub pushed: bool,
}

/// Push the commit and open the pull request, or take the one that is open for the branch. In
/// this order: the remote, the default branch, `gh` and who is signed in there, an open pull
/// request, the push, the new pull request.
pub fn publish(p: &Publish) -> Result<Published> {
    Way::of_the_user().publish(p)
}

/// What became of a later push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum More {
    /// The remote has the commit already.
    Same,
    Pushed,
    /// Nothing was pushed: the branch there is at this commit, which the pushed one does not have.
    /// Somebody else pushed to it, or changed a file on the page of the pull request.
    /// [`fetch_remote_branch`] gets it.
    Theirs(String),
}

/// Push a later commit to the `branch` of a pull request; `remote` as in [`Publish`]. Refused when
/// the branch is not at the remote any more, as after a merge.
pub fn push_more(root: &Path, commit: &str, branch: &str, remote: Option<&str>) -> Result<More> {
    Way::of_the_user().push_more(root, commit, branch, remote)
}

/// Get what `branch` has at the remote into the open commits of `lane`, as one of the member
/// `member16` ([`Lane::open`]). The commit it is at there; `None` when it is not there any more.
/// The inner error is the reason why its files cannot be taken here.
pub fn fetch_remote_branch(
    root: &Path,
    branch: &str,
    remote: Option<&str>,
    lane: &Lane,
    member16: &str,
) -> Result<Result<Option<String>, String>> {
    Way::of_the_user()
        .fetch_branch(root, branch, remote, lane, member16)
        .with_context(|| format!("the commits of {} at the remote were not fetched", shown(branch)))
}

/// How a pull request stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullState {
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    /// The last commit of its branch.
    pub head: String,
}

/// Ask GitHub how the pull request stands. `url` is its page, as [`publish`] gave it.
pub fn pull_state(url: &str, gh: &Path) -> Result<PullState> {
    Way::of_the_user().pull_state(url, gh)
}

/// Give the pull request another text. `url` is its page, as [`publish`] gave it.
pub fn set_body(url: &str, body: &str, gh: &Path) -> Result<()> {
    Way::of_the_user().set_body(url, body, gh)
}

/// With what the programs run.
struct Way {
    /// The variables of the user's terminal, `None` for those of this process.
    terminal: Option<Variables>,
    limit: Duration,
}

/// Where a branch goes.
struct There {
    /// The remote's name in the settings.
    name: String,
    /// The host and the repository at it: `github.com` and `bat/cart-demo`.
    host: String,
    repository: String,
    main: Main,
}

impl There {
    fn address(&self) -> String {
        format!("{}/{}", self.host, self.repository)
    }
}

/// The number and the page of a pull request.
type Pull = (u64, String);

fn none_pushed(why: anyhow::Error) -> anyhow::Error {
    why.context("nothing was pushed")
}

impl Way {
    fn of_the_user() -> Way {
        Way {
            terminal: terminal::variables(),
            limit: LIMIT,
        }
    }

    fn publish(&self, p: &Publish) -> Result<Published> {
        let git = Quiet::at(p.root, self.limit).map_err(none_pushed)?;
        let (there, base, open) = self.before_push(&git, p).map_err(none_pushed)?;
        let pushed = self.push_first(&git, &there, p)?;
        let (number, url, existed) = match open {
            Some((number, url)) => (number, url, true),
            None => self.create(p, &there, &base).with_context(|| {
                let done = if pushed { "was pushed to" } else { "is at" };
                let at = there.address();
                format!("{} {done} {at}, but the pull request was not opened", p.branch)
            })?,
        };
        Ok(Published {
            number,
            url,
            existed,
            pushed,
        })
    }

    /// Everything that can be known before something goes out: where it goes, into which branch
    /// it is to be merged, and the pull request that is open.
    fn before_push(&self, git: &Quiet, p: &Publish) -> Result<(There, String, Option<Pull>)> {
        let there = self.ready(git, p.root, p.commit, p.branch, p.remote)?;
        if p.title.trim().is_empty() {
            bail!("the pull request needs a title");
        }
        let (main, compare) = &there.main;
        let new = format!("{compare}..{}", p.commit);
        if git.text(&["rev-list", "--count", &new, "--"])? == "0" {
            bail!("{} has no commit that {main} does not have", p.branch);
        }
        self.signed_in(p.gh, &there.host)?;
        // The one that GitHub names counts too: here it can be a guess, or from long ago.
        let main = self.default_branch(p.gh, &there)?;
        if main == p.branch {
            let at = there.address();
            bail!("{main} is the default branch at {at}, and Argus pushes nothing to it");
        }
        let base = p.base.unwrap_or(&main);
        check_branch(base)?;
        if base == p.branch {
            bail!("{base} cannot be merged into itself");
        }
        let open = self.open_pull(p.gh, &there, p.branch)?;
        Ok((there, base.to_string(), open))
    }

    /// Push the commit of a new pull request. False when the remote has it at the branch already.
    fn push_first(&self, git: &Quiet, there: &There, p: &Publish) -> Result<bool> {
        let online = git.clone().online(self.terminal.as_ref()).map_err(none_pushed)?;
        for _ in 0..TRIES {
            let at = head_at(&online, there, p.branch).map_err(none_pushed)?;
            match at.as_deref() {
                Some(at) if at == p.commit => return Ok(false),
                Some(at) => goes_on(git, there, p, at).map_err(none_pushed)?,
                None => {}
            }
            if push(&online, there, p.commit, p.branch, at.as_deref())? {
                return Ok(true);
            }
        }
        Err(too_many(p.branch))
    }

    fn push_more(&self, root: &Path, commit: &str, branch: &str, remote: Option<&str>) -> Result<More> {
        let git = Quiet::at(root, self.limit).map_err(none_pushed)?;
        let there = self.ready(&git, root, commit, branch, remote).map_err(none_pushed)?;
        let online = git.clone().online(self.terminal.as_ref()).map_err(none_pushed)?;
        for _ in 0..TRIES {
            let Some(at) = head_at(&online, &there, branch).map_err(none_pushed)? else {
                bail!(
                    "nothing was pushed: {branch} is not at {} any more, its pull request may be merged or closed",
                    there.address()
                )
            };
            if at == commit {
                return Ok(More::Same);
            }
            if !is_in(&git, &at, commit).map_err(none_pushed)? {
                return Ok(More::Theirs(at));
            }
            if push(&online, &there, commit, branch, Some(&at))? {
                return Ok(More::Pushed);
            }
        }
        Err(too_many(branch))
    }

    fn fetch_branch(
        &self,
        root: &Path,
        branch: &str,
        remote: Option<&str>,
        lane: &Lane,
        member16: &str,
    ) -> Result<Result<Option<String>, String>> {
        check_ours(branch)?;
        let git = Quiet::at(root, self.limit)?;
        let there = self.find_remote(&git, root, branch, remote)?;
        let online = git.clone().online(self.terminal.as_ref())?;
        let Some(head) = head_at(&online, &there, branch)? else {
            return Ok(Ok(None));
        };
        let name = lane.open(member16, &head).ok_or_else(|| anyhow!("that is no member"))?;
        if !has(root, &head) {
            // No ref of the user's changes, neither does what the last fetch noted.
            online.run(&[
                "-c",
                "fetch.fsckObjects=true",
                "fetch",
                "--quiet",
                "--refmap=",
                "--no-tags",
                "--no-prune",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--recurse-submodules=no",
                // What runs at the other end, as for a push.
                "--upload-pack=git-upload-pack",
                "--",
                &there.name,
                &format!("refs/heads/{branch}"),
            ])?;
            if !has(root, &head) {
                bail!("it was changed there in the meantime, try it again");
            }
        }
        if let Some(why) = check_tree(root, &head)? {
            return Ok(Err(why));
        }
        let (workspace, lid) = lane.ids();
        let (known, offer) = (|| refs_of(root, workspace), (member16.to_string(), head.clone()));
        let is_there = |refs: &crate::lane::Refs| refs.open.contains(&offer);
        if !known()?.get(lid).is_some_and(is_there) {
            let to = Some(head.clone());
            let made = move_refs(root, &[Move { name, from: None, to }])?;
            if !made && !known()?.get(lid).is_some_and(is_there) {
                bail!("they could not be put with the others");
            }
        }
        Ok(Ok(Some(head)))
    }

    fn pull_state(&self, url: &str, gh: &Path) -> Result<PullState> {
        let (host, repository, number) = pull_at(url)?;
        let at = format!("{host}/{repository}");
        let args = [
            "pr",
            "view",
            number,
            "--repo",
            &at,
            "--json",
            "state,isDraft,headRefOid",
        ];
        let said = self.gh(gh, &args).context("GitHub does not show this pull request")?;
        let found: Value = serde_json::from_str(&said).context("gh gave an answer that is not JSON")?;
        let text = |name: &str| found[name].as_str().unwrap_or_default().to_string();
        let state = text("state").to_ascii_lowercase();
        if !matches!(state.as_str(), "open" | "merged" | "closed") {
            bail!("gh did not say whether the pull request is open");
        }
        Ok(PullState {
            state,
            draft: found["isDraft"].as_bool() == Some(true),
            head: text("headRefOid"),
        })
    }

    fn set_body(&self, url: &str, body: &str, gh: &Path) -> Result<()> {
        let changed = (|| {
            let (host, repository, number) = pull_at(url)?;
            let path = format!("repos/{repository}/pulls/{number}");
            let body = format!("body={}", cut(body, MAX_BODY));
            // Not `gh pr edit`: that also asks for things that need more rights.
            self.gh(
                gh,
                &[
                    "api",
                    "--hostname",
                    host,
                    "--method",
                    "PATCH",
                    "--silent",
                    &path,
                    "--raw-field",
                    &body,
                ],
            )
        })();
        changed
            .context("the text of the pull request was not changed")
            .map(|_| ())
    }

    /// What can be known without asking anybody: the names are good ones, the commit is there,
    /// and the remote is where it was. An error is the reason why nothing may be pushed.
    fn ready(&self, git: &Quiet, root: &Path, commit: &str, branch: &str, remote: Option<&str>) -> Result<There> {
        if !is_commit_id(commit) {
            bail!("`{}` is not a full commit id", shown(commit));
        }
        check_ours(branch)?;
        if !git.output(&["cat-file", "-e", &format!("{commit}^{{commit}}")])?.ok {
            bail!("the commit {} is not in this repository", &commit[..8]);
        }
        let there = self.find_remote(git, root, branch, remote)?;
        if there.main.0 == branch {
            bail!("{branch} is the default branch, and Argus pushes nothing to it");
        }
        // Its hook uploads the files that only their short notes stand for, and no hook runs.
        let lfs = [
            "grep",
            "--quiet",
            "--fixed-strings",
            "-e",
            "filter=lfs",
            commit,
            "--",
            ":(top,glob)**/.gitattributes",
        ];
        let found = git.output(&lfs)?;
        if !found.ok && !found.stderr.is_empty() {
            found.good(&lfs)?;
        } else if found.ok {
            bail!("this repository keeps files with git-lfs, which Argus does not upload by itself: push {branch} in a terminal");
        }
        Ok(there)
    }

    /// What `gh` says to `args`. They name the repository: `gh` runs in none, as it starts git to
    /// look at the one it runs in, with what the settings there name.
    fn gh(&self, gh: &Path, args: &[&str]) -> Result<String> {
        installed(gh)?;
        let hands = self.hands();
        let nowhere = Path::new("/");
        let out = hands.finish(alone(hands.command(gh.as_os_str(), nowhere), nowhere, args))?;
        if !out.ok {
            bail!("{}", words(&out));
        }
        Ok(out.stdout)
    }

    fn signed_in(&self, gh: &Path, host: &str) -> Result<()> {
        installed(gh)?;
        let asked = self.gh(gh, &["auth", "status", "--hostname", host]);
        asked.map(|_| ()).with_context(|| {
            format!("the GitHub CLI is not signed in at {host}: sign in with `gh auth login --hostname {host}`")
        })
    }

    fn default_branch(&self, gh: &Path, there: &There) -> Result<String> {
        let address = there.address();
        let args = ["repo", "view", &address, "--json", "defaultBranchRef"];
        let said = self.gh(gh, &args).context("GitHub does not show this repository")?;
        let found: Value = serde_json::from_str(&said).context("gh gave an answer that is not JSON")?;
        let name = found["defaultBranchRef"]["name"].as_str().unwrap_or_default();
        match name.is_empty() {
            true => bail!("{address} has no default branch yet: push a first one in a terminal"),
            false => Ok(name.to_string()),
        }
    }

    /// The open pull request of `branch`.
    fn open_pull(&self, gh: &Path, there: &There, branch: &str) -> Result<Option<Pull>> {
        let address = there.address();
        let args = [
            "pr",
            "list",
            "--repo",
            &address,
            "--head",
            branch,
            "--state",
            "open",
            "--json",
            "number,url,isCrossRepository",
        ];
        let said = self
            .gh(gh, &args)
            .context("the open pull requests could not be looked up")?;
        let found: Value = serde_json::from_str(&said).context("gh gave an answer that is not JSON")?;
        // The branch of a fork can have the same name.
        let mut ours = found.as_array().into_iter().flatten();
        let ours = ours.find(|pull| pull["isCrossRepository"].as_bool() != Some(true));
        let pull = ours.and_then(|pull| Some((pull["number"].as_u64()?, pull["url"].as_str()?.to_string())));
        Ok(pull)
    }

    /// Open the pull request. Its number, its page, and whether somebody was faster.
    fn create(&self, p: &Publish, there: &There, base: &str) -> Result<(u64, String, bool)> {
        let one_line = p.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let (repository, head, base) = (
            there.address(),
            format!("--head={}", p.branch),
            format!("--base={base}"),
        );
        let title = format!("--title={}", cut(&one_line, MAX_TITLE));
        let body = format!("--body={}", cut(p.body, MAX_BODY));
        let mut args = vec!["pr", "create", "--repo", &repository, &head, &base, &title, &body];
        args.extend(p.draft.then_some("--draft"));
        let (said, why) = match self.gh(p.gh, &args) {
            Ok(said) => (said, None),
            Err(why) => (String::new(), Some(why)),
        };
        let url = said.lines().map(str::trim).rfind(|line| line.starts_with("https://"));
        let number = url.and_then(|url| url.rsplit('/').next()?.parse().ok());
        if let (Some(url), Some(number)) = (url, number) {
            return Ok((number, url.to_string(), false));
        }
        // It took too long and is there all the same, or somebody was faster.
        match (self.open_pull(p.gh, there, p.branch), why) {
            (Ok(Some((number, url))), why) => Ok((number, url, why.is_some())),
            (_, Some(why)) => Err(why),
            (_, None) => Err(anyhow!("gh did not say where it is")),
        }
    }

    /// The remote that `branch` goes to, with the default branch as this repository knows it.
    fn find_remote(&self, git: &Quiet, root: &Path, branch: &str, noted: Option<&str>) -> Result<There> {
        let main = git::default_branch(&git::refs(root)).ok_or_else(|| {
            anyhow!("the default branch of this repository is not known: `git remote set-head origin --auto` finds it")
        })?;
        let names = git.text(&["remote"])?;
        let names: Vec<&str> = names.lines().collect();
        // Where a push to it goes, whatever the settings make of its address.
        let address = |name: &str| -> Result<String> {
            let all = git.text(&["remote", "get-url", "--push", "--all", "--", name])?;
            match all.lines().collect::<Vec<_>>()[..] {
                [one] => Ok(git::normalize_remote(one)),
                _ => bail!("a push to {name} goes to several places, and Argus pushes only to one"),
            }
        };
        let (name, address) = match noted {
            Some(noted) => {
                let now = names.iter().filter_map(|name| Some((*name, address(name).ok()?)));
                let now: Vec<(&str, String)> = now.collect();
                let same = |(_, address): &&(&str, String)| address == noted || self.with_host(address) == noted;
                let found = now.iter().find(same).cloned();
                found
                    .map(|(name, address)| (name.to_string(), address))
                    .ok_or_else(|| {
                        let now: Vec<String> = now.into_iter().map(|(_, address)| address).collect();
                        let now = if now.is_empty() {
                            "nowhere".to_string()
                        } else {
                            now.join(", ")
                        };
                        anyhow!(
                            "this repository was connected with {}, and a push goes to {now} now",
                            shown(noted)
                        )
                    })?
            }
            None => {
                let goal = aim(root, branch, Some(&main))?;
                if let Some(why) = goal.unclear {
                    bail!("{why}");
                }
                if !names.contains(&goal.remote.as_str()) {
                    bail!("this repository has no remote to push to: add one with `git remote add origin <address>`");
                }
                let address = address(&goal.remote)?;
                (goal.remote, address)
            }
        };
        let address = self.with_host(&address);
        let parts: Vec<&str> = address.split('/').collect();
        match parts[..] {
            [host, owner, repository] if !(host.is_empty() || owner.is_empty() || repository.is_empty()) => Ok(There {
                name,
                host: host.to_string(),
                repository: format!("{owner}/{repository}"),
                main,
            }),
            _ => bail!(
                "{} is no repository on GitHub, and Argus opens pull requests only there",
                shown(&address)
            ),
        }
    }

    /// `address` with the host itself. People with two accounts often have another name for the
    /// host in the settings of ssh (`github-work`), and `gh` does not know that one.
    fn with_host(&self, address: &str) -> String {
        let Some((name, path)) = address.split_once('/') else {
            return address.to_string();
        };
        // A host has a dot in its name. ssh only reads its settings here.
        if name.is_empty() || name.contains('.') || name.starts_with('-') {
            return address.to_string();
        }
        let nowhere = Path::new("/");
        let hands = self.hands();
        let mut ssh = hands.command("ssh".as_ref(), nowhere);
        ssh.args(["-G", "--", name]).current_dir(nowhere);
        let said = hands.finish(ssh).map(|out| out.stdout).unwrap_or_default();
        match said.lines().find_map(|line| line.strip_prefix("hostname ")) {
            // The one that GitHub has for networks that let only https through.
            Some("ssh.github.com") => format!("github.com/{path}"),
            Some(host) => format!("{host}/{path}"),
            None => address.to_string(),
        }
    }

    fn hands(&self) -> Hands {
        Hands {
            terminal: self.terminal.clone(),
            gh: None,
            limit: self.limit,
        }
    }
}

/// The host, the repository there and the number of the pull request whose page `url` is.
fn pull_at(url: &str) -> Result<(&str, String, &str)> {
    let parts: Vec<&str> = url.strip_prefix("https://").unwrap_or_default().split('/').collect();
    let plain = |part: &str| !part.is_empty() && !part.starts_with(['.', '-']) && !part.contains(['?', '#', '%']);
    match parts[..] {
        [host, owner, repository, "pull", number]
            if [host, owner, repository].into_iter().all(plain) && number.parse::<u64>().is_ok() =>
        {
            Ok((host, format!("{owner}/{repository}"), number))
        }
        _ => bail!("`{}` is not the page of a pull request", shown(url)),
    }
}

/// An error unless `branch` is one of those that Argus pushes to.
fn check_ours(branch: &str) -> Result<()> {
    match branch.strip_prefix(OURS).is_some_and(is_slug) {
        true => Ok(()),
        false => bail!(
            "`{}` is no branch of a workspace: Argus pushes only to `{OURS}<name>`",
            shown(branch)
        ),
    }
}

/// The commit that `branch` is at there, `None` when there is no such branch.
fn head_at(online: &Quiet, there: &There, branch: &str) -> Result<Option<String>> {
    let name = format!("refs/heads/{branch}");
    let listed = online.text(&[
        "ls-remote",
        "--heads",
        "--upload-pack=git-upload-pack",
        "--",
        &there.name,
        &name,
    ])?;
    // A longer name can end like this one.
    let mut heads = listed.lines().filter_map(|line| line.split_once('\t'));
    let head = heads
        .find(|(_, head)| *head == name)
        .map(|(commit, _)| commit.to_string());
    match head {
        Some(head) if !is_commit_id(&head) => bail!("{} says no commit for {branch}", there.address()),
        head => Ok(head),
    }
}

/// Whether the commit `older` is here and `newer` or in its history.
fn is_in(git: &Quiet, older: &str, newer: &str) -> Result<bool> {
    if !git.output(&["cat-file", "-e", &format!("{older}^{{commit}}")])?.ok {
        return Ok(false);
    }
    let args = ["merge-base", "--is-ancestor", older, newer];
    let out = git.output(&args)?;
    if !out.ok && !out.stderr.is_empty() {
        out.good(&args)?;
        return Ok(false);
    }
    Ok(out.ok)
}

/// An error when the branch that is at the remote already, at the commit `at`, is not one that was
/// pushed from the branch of this pull request: a name can have been used before.
fn goes_on(git: &Quiet, there: &There, p: &Publish, at: &str) -> Result<()> {
    let (branch, address) = (p.branch, there.address());
    if !is_in(git, at, p.commit)? {
        bail!(
            "{branch} at {address} has commits that are not here: somebody else pushed to it, or it is another \
             branch with the same name. Argus does not write over them"
        );
    }
    let pushed = git.output(&["rev-parse", "--verify", "--quiet", &format!("{PUSHED}{branch}")])?;
    // A commit that the default branch does not have can only be from this one.
    if String::from_utf8_lossy(&pushed.stdout).trim() != at && is_in(git, at, &there.main.1)? {
        bail!("there is a branch {branch} at {address} already, from before. Delete it there if nobody needs it");
    }
    Ok(())
}

/// Push `commit` to `branch`, which is at the commit `from` there, or not there. `from` has to be
/// in the history of `commit`: git asks only whether the branch is still at it. False when it is
/// not, and then nothing was pushed.
fn push(online: &Quiet, there: &There, commit: &str, branch: &str, from: Option<&str>) -> Result<bool> {
    let refs = format!("{commit}:refs/heads/{branch}");
    let known = format!("--force-with-lease=refs/heads/{branch}:{}", from.unwrap_or_default());
    let args = [
        "push",
        "--porcelain",
        &known,
        "--no-verify",
        "--no-signed",
        "--no-follow-tags",
        "--recurse-submodules=no",
        // What runs at the other end: the settings of a repository can name something else.
        "--receive-pack=git-receive-pack",
        "--",
        &there.name,
        &refs,
    ];
    let out = online.output(&args).context("the push did not end well")?;
    if out.ok {
        // Only for the next pull request of the branch: without it the push is as good.
        let note = format!("{PUSHED}{branch}");
        let _ = online.run(&["update-ref", "--no-deref", &note, commit]);
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    // The line of the branch is `<flag>\t<refs>\t<what became of it>`.
    let middle = format!("\t{refs}\t");
    let line = said.lines().find_map(|line| line.split_once(&middle));
    let became = line.map(|(_, became)| became).unwrap_or_default();
    if became.contains("stale info") {
        return Ok(false);
    }
    let said = format!("{became}\n{}", String::from_utf8_lossy(&out.stderr));
    bail!("nothing was pushed: {}", last_lines(said.trim(), 12, 1_600))
}

fn too_many(branch: &str) -> anyhow::Error {
    anyhow!("nothing was pushed: somebody else pushes to {branch} at the same time, try it again")
}

fn installed(gh: &Path) -> Result<()> {
    match gh.is_file() {
        true => Ok(()),
        false => {
            bail!("the GitHub CLI is not installed: get it with `brew install gh` and sign in with `gh auth login`")
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    const ADDRESS: &str = "github.com/bat/cart-demo";
    const BRANCH: &str = "argus/fix-login";

    /// A repository whose remote is at GitHub, as far as it knows: the ssh of its user leads to a
    /// folder beside it. `gh` is a script that says what the files in `says` have.
    struct Place {
        root: PathBuf,
        repo: PathBuf,
        /// The commit of the branch.
        head: String,
        gh: PathBuf,
        _dir: tempfile::TempDir,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
        let out = Command::new("git")
            .args(me)
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
            .trim_end()
            .to_string();
        assert!(out.status.success(), "git {args:?}: {said}");
        said
    }

    /// Written by another process: this one must not hold a program open for writing while a
    /// test in another thread starts one.
    fn script(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let write = "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod +x \"$2\"";
        let made = Command::new("sh").args(["-c", write, "sh", text]).arg(path).status();
        assert!(made.unwrap().success());
    }

    impl Place {
        fn new() -> Place {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (repo, there) = (root.join("repo"), root.join("remotes/bat/cart-demo.git"));
            for folder in [&repo, &there, &root.join("says")] {
                std::fs::create_dir_all(folder).unwrap();
            }
            git(&there, &["init", "-q", "--bare", "-b", "main"]);
            git(&repo, &["init", "-q", "-b", "main"]);
            // The last word is what the remote is to run.
            let ssh = format!(
                "[ \"$1\" = -G ] && {{ echo user git; echo hostname ssh.github.com; exit; }}\necho \"$*\" >> '{0}/ssh-calls'\nfor last; do :; done\ncd '{0}/remotes' && exec env -i PATH=\"$PATH\" sh -c \"$last\"",
                root.display()
            );
            script(&root.join("bin/ssh"), &ssh);
            let gh = format!(
                "[ \"$(pwd)\" = / ] || exit 9\nprintf '%s|' \"$@\" >> '{0}/calls'\necho >> '{0}/calls'\n\
                 if [ -e '{0}/says/'\"$1-$2.fails\" ]; then cat '{0}/says/'\"$1-$2.fails\" >&2; exit 1; fi\n\
                 cat '{0}/says/'\"$1-$2\"",
                root.display()
            );
            script(&root.join("bin/gh"), &gh);
            let mut place = Place {
                repo,
                gh: root.join("bin/gh"),
                root,
                head: String::new(),
                _dir: dir,
            };
            place.says("auth-status", "Logged in\n");
            place.says("repo-view", r#"{"defaultBranchRef":{"name":"main"}}"#);
            place.says("pr-list", "[]");
            place.says(
                "pr-create",
                "Creating pull request\nhttps://github.com/bat/cart-demo/pull/7\n",
            );
            place.says("api---hostname", "");
            place.commit("a.txt", "one\n");
            place.git(&["remote", "add", "origin", "git@github.com:bat/cart-demo.git"]);
            place.git(&["push", "-q", there.to_str().unwrap(), "main"]);
            place.git(&["update-ref", "refs/remotes/origin/main", "main"]);
            place.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
            // The branch of the workspace is no branch here: it is a ref of Argus's own.
            place.git(&["switch", "-q", "--detach"]);
            place.head = place.commit("b.txt", "two\n");
            place
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.repo, args)
        }

        fn commit(&self, file: &str, text: &str) -> String {
            std::fs::write(self.repo.join(file), text).unwrap();
            self.git(&["add", "."]);
            self.git(&["commit", "-q", "-m", file]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// What `gh` says to a call, by its first two words. With `.fails` behind them it is what
        /// it says when it does not work out.
        fn says(&self, call: &str, text: &str) {
            std::fs::write(self.root.join("says").join(call), text).unwrap();
        }

        fn works(&self, call: &str) {
            std::fs::remove_file(self.root.join("says").join(format!("{call}.fails"))).unwrap();
        }

        fn way(&self) -> Way {
            let path = std::env::var("PATH").unwrap();
            let own = |name: &str| self.root.join(name).to_str().unwrap().to_string();
            let all = [
                ("HOME", own("")),
                ("PATH", format!("{}:{path}", own("bin"))),
                ("GIT_CONFIG_GLOBAL", own("gitconfig")),
                ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
                ("GIT_SSH_COMMAND", own("bin/ssh")),
                ("GIT_TRACE", "1".to_string()),
            ];
            Way {
                terminal: Some(all.map(|(name, value)| (name.to_string(), value.into())).to_vec()),
                limit: Duration::from_secs(60),
            }
        }

        fn publish(&self) -> Result<Published, String> {
            self.publish_with(|_| {})
        }

        fn publish_with<'a>(&'a self, change: impl FnOnce(&mut Publish<'a>)) -> Result<Published, String> {
            let mut wanted = Publish {
                root: &self.repo,
                commit: &self.head,
                branch: BRANCH,
                base: None,
                remote: Some(ADDRESS),
                title: "Fix the login",
                body: "What was done.",
                draft: false,
                gh: &self.gh,
            };
            change(&mut wanted);
            self.way().publish(&wanted).map_err(|e| format!("{e:#}"))
        }

        /// Why nothing was pushed, and that nothing was.
        fn refused<'a>(&'a self, change: impl FnOnce(&mut Publish<'a>)) -> String {
            let before = self.at_remote();
            let why = self.publish_with(change).unwrap_err();
            assert_eq!(self.at_remote(), before, "{why}");
            assert!(!self.calls().iter().any(|call| call.starts_with("pr|create")), "{why}");
            let why = why.strip_prefix("nothing was pushed: ");
            why.expect("it says that nothing was pushed").to_string()
        }

        /// The calls of `gh` since the last time, each with a `|` behind each word.
        fn calls(&self) -> Vec<String> {
            let calls = std::fs::read_to_string(self.root.join("calls")).unwrap_or_default();
            let _ = std::fs::remove_file(self.root.join("calls"));
            calls.lines().map(String::from).collect()
        }

        /// Every ref of the remote.
        fn at_remote(&self) -> Vec<String> {
            let there = self.root.join("remotes/bat/cart-demo.git");
            let refs = git(&there, &["for-each-ref", "--format=%(refname) %(objectname)"]);
            refs.lines().map(String::from).collect()
        }
    }

    #[test]
    fn a_branch_goes_out_with_a_pull_request() {
        let p = Place::new();
        p.git(&["tag", "-a", "v1", "-m", "One", &p.head]);
        // What a repository can name for a push to start or to take along.
        let mark = p.root.join("ran");
        let evil = format!("touch '{}'; false", mark.display());
        script(&p.repo.join(".git/hooks/pre-push"), &evil);
        script(&p.repo.join(".git/hooks/reference-transaction"), &evil);
        for (name, value) in [
            ("core.sshCommand", &*evil),
            ("credential.helper", &format!("!{evil}")),
            ("push.followTags", "true"),
            ("push.gpgSign", "true"),
            ("push.default", "matching"),
            ("remote.origin.push", "+refs/heads/*:refs/heads/*"),
            ("remote.origin.receivepack", &format!("{evil}; git-receive-pack")),
        ] {
            p.git(&["config", name, value]);
        }
        let main = p.git(&["rev-parse", "main"]);
        let before = p.git(&["status", "--porcelain", "--branch"]);
        let done = p.publish_with(|wanted| wanted.draft = true).unwrap();
        let url = "https://github.com/bat/cart-demo/pull/7".to_string();
        let expected = Published {
            number: 7,
            url: url.clone(),
            existed: false,
            pushed: true,
        };
        assert_eq!(done, expected);
        let there = [
            format!("refs/heads/{BRANCH} {}", p.head),
            format!("refs/heads/main {main}"),
        ];
        assert_eq!(p.at_remote(), there);
        assert!(!mark.exists(), "a program of the repository ran");
        assert_eq!(p.git(&["status", "--porcelain", "--branch"]), before);
        let ssh = std::fs::read_to_string(p.root.join("ssh-calls")).unwrap();
        assert!(
            ssh.contains("-oBatchMode=yes") && ssh.contains("git@github.com"),
            "{ssh}"
        );
        let calls = [
            "auth|status|--hostname|github.com|",
            "repo|view|github.com/bat/cart-demo|--json|defaultBranchRef|",
            "pr|list|--repo|github.com/bat/cart-demo|--head|argus/fix-login|--state|open|--json|number,url,isCrossRepository|",
            "pr|create|--repo|github.com/bat/cart-demo|--head=argus/fix-login|--base=main|--title=Fix the login|--body=What was done.|--draft|",
        ];
        assert_eq!(p.calls(), calls);

        // The same call again, when the pull request is there: nothing is made twice.
        p.says(
            "pr-list",
            &format!(
                r#"[{{"number":3,"url":"https://github.com/x/y/pull/3","isCrossRepository":true}},
            {{"number":7,"url":"{url}","isCrossRepository":false}}]"#
            ),
        );
        let again = p.publish().unwrap();
        assert_eq!((again.number, again.existed, again.pushed), (7, true, false));
        assert_eq!(p.calls().len(), 3);
        // With a later commit the branch goes on.
        std::fs::remove_dir_all(p.repo.join(".git/hooks")).unwrap();
        let later = p.commit("c.txt", "three\n");
        let more = p.publish_with(|wanted| wanted.commit = &later).unwrap();
        assert_eq!((more.number, more.existed, more.pushed), (7, true, true));
        assert_eq!(p.at_remote()[0], format!("refs/heads/{BRANCH} {later}"));
    }

    #[test]
    fn nothing_goes_out_while_something_is_not_as_it_should_be() {
        let p = Place::new();
        // The names.
        assert_eq!(p.refused(|w| w.commit = "main"), "`main` is not a full commit id");
        let nowhere = "a".repeat(40);
        assert_eq!(
            p.refused(|w| w.commit = &nowhere),
            "the commit aaaaaaaa is not in this repository"
        );
        for branch in [
            "main",
            "production",
            "a..b",
            "-x",
            "x:main",
            "",
            "argus/",
            "argus/A",
            "argus/a/b",
            "argus/a:main",
        ] {
            let why = format!("`{branch}` is no branch of a workspace: Argus pushes only to `argus/<name>`");
            assert_eq!(p.refused(|w| w.branch = branch), why);
        }
        assert_eq!(p.refused(|w| w.title = " "), "the pull request needs a title");
        assert_eq!(p.calls(), [] as [&str; 0], "until here nobody was asked");
        // The default branch, whatever it is called.
        p.says("repo-view", r#"{"defaultBranchRef":{"name":"argus/fix-login"}}"#);
        let why = p.refused(|_| {});
        assert!(
            why.starts_with("argus/fix-login is the default branch at github.com/bat/cart-demo"),
            "{why}"
        );
        p.says("repo-view", r#"{"defaultBranchRef":null}"#);
        assert!(p.refused(|_| {}).contains("has no default branch yet"));
        p.says("repo-view", r#"{"defaultBranchRef":{"name":"main"}}"#);
        assert_eq!(
            p.refused(|w| w.base = Some(BRANCH)),
            "argus/fix-login cannot be merged into itself"
        );
        // Nothing new in it.
        let main = p.git(&["rev-parse", "main"]);
        assert_eq!(
            p.refused(|w| w.commit = &main),
            "argus/fix-login has no commit that main does not have"
        );

        // Who is signed in, and whether there is a `gh`.
        p.says("auth-status.fails", "You are not logged into any GitHub hosts.\n");
        let why = p.refused(|_| {});
        assert!(
            why.contains("is not signed in at github.com") && why.contains("not logged into any"),
            "{why}"
        );
        p.works("auth-status");
        let nowhere = p.root.join("bin/nowhere");
        assert!(p
            .refused(|w| w.gh = &nowhere)
            .starts_with("the GitHub CLI is not installed"));
        p.says("repo-view.fails", "HTTP 404\n");
        assert_eq!(p.refused(|_| {}), "GitHub does not show this repository: HTTP 404");
        p.works("repo-view");
        p.says("pr-list.fails", "HTTP 502\n");
        assert_eq!(
            p.refused(|_| {}),
            "the open pull requests could not be looked up: HTTP 502"
        );
        p.works("pr-list");

        // The remote is another one than when the repository was connected.
        let of =
            |address: &str| format!("this repository was connected with {ADDRESS}, and a push goes to {address} now");
        p.git(&[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:other/cart-demo.git",
        ]);
        assert_eq!(p.refused(|_| {}), of("github.com/other/cart-demo"));
        p.git(&["config", "--unset", "remote.origin.pushurl"]);
        p.git(&["config", "url.git@evil.example:.insteadOf", "git@github.com:"]);
        assert_eq!(p.refused(|_| {}), of("evil.example/bat/cart-demo"));
        p.git(&["config", "--unset", "url.git@evil.example:.insteadOf"]);
        p.git(&[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            "git@github.com:bat/cart-demo.git",
        ]);
        p.git(&[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            "git@github.com:other/cart-demo.git",
        ]);
        assert_eq!(p.refused(|_| {}), of("nowhere"));
        assert!(p.refused(|w| w.remote = None).contains("goes to several places"));
        p.git(&["config", "--unset-all", "remote.origin.pushurl"]);
        // An address that leads through a program.
        let mark = p.root.join("ran");
        let ext = format!("ext::sh -c \"touch% '{}'\"/github.com/bat/cart-demo", mark.display());
        p.git(&["remote", "set-url", "origin", &ext]);
        assert!(!p.refused(|w| w.remote = None).is_empty());
        let there = p.root.join("remotes/bat/cart-demo.git");
        p.git(&["remote", "set-url", "origin", there.to_str().unwrap()]);
        assert!(p.refused(|w| w.remote = None).contains("is no repository on GitHub"));
        assert!(!mark.exists());
        p.git(&["remote", "remove", "origin"]);
        p.git(&["update-ref", "refs/remotes/origin/main", "main"]);
        assert_eq!(p.refused(|_| {}), of("nowhere"));
        assert!(p.refused(|w| w.remote = None).contains("has no remote to push to"));
        p.git(&["remote", "add", "origin", "git@github.com:bat/cart-demo.git"]);
        // Nobody knows the default branch.
        p.git(&["update-ref", "refs/remotes/origin/main", "main"]);
        p.git(&["branch", "-q", "-m", "main", "trunk"]);
        p.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert!(p
            .refused(|_| {})
            .starts_with("the default branch of this repository is not known"));
        p.git(&["branch", "-q", "-m", "trunk", "main"]);
        p.git(&["update-ref", "refs/remotes/origin/main", "main"]);

        // A name of the user's own for GitHub, as ssh knows it.
        p.git(&["remote", "set-url", "origin", "github-work:bat/cart-demo.git"]);
        assert!(p
            .refused(|w| w.remote = Some("github.com/bat/pay-demo"))
            .contains("goes to github-work/bat/cart-demo now"));
        for remote in [ADDRESS, "github-work/bat/cart-demo"] {
            let main = p.refused(|w| (w.remote, w.base) = (Some(remote), Some(BRANCH)));
            assert_eq!(main, "argus/fix-login cannot be merged into itself");
        }

        // Files that only git-lfs uploads.
        std::fs::create_dir_all(p.repo.join("art")).unwrap();
        for file in ["art/.gitattributes", ".gitattributes"] {
            let lfs = p.commit(file, "*.psd filter=lfs diff=lfs merge=lfs -text\n");
            assert!(p
                .publish_with(|w| w.commit = lfs.leak())
                .unwrap_err()
                .contains("git-lfs"));
            p.commit(file, "*.psd binary\n");
        }
        // Then everything is as it should be, and `gh` is asked about the host itself.
        assert!(p.publish().unwrap().pushed);
        assert_eq!(p.calls()[0], "auth|status|--hostname|github.com|");
    }

    #[test]
    fn what_somebody_else_pushed_is_not_written_over() {
        let p = Place::new();
        // It has a commit that is not known here.
        let there = p.root.join("remotes/bat/cart-demo.git");
        let other = p.root.join("other");
        git(
            &p.root,
            &["clone", "-q", there.to_str().unwrap(), other.to_str().unwrap()],
        );
        git(&other, &["switch", "-q", "-c", BRANCH]);
        git(&other, &["commit", "-q", "--allow-empty", "-m", "Theirs"]);
        git(&other, &["push", "-q", "origin", BRANCH]);
        let why = p.refused(|_| {});
        assert!(
            why.contains("argus/fix-login at github.com/bat/cart-demo has commits that are not here"),
            "{why}"
        );
        // The same once it is known, whatever the settings say about force.
        p.git(&[
            "fetch",
            "-q",
            there.to_str().unwrap(),
            &format!("{BRANCH}:refs/remotes/origin/{BRANCH}"),
        ]);
        p.git(&["config", "remote.origin.push", &format!("+refs/heads/{BRANCH}")]);
        assert!(p.refused(|_| {}).contains("somebody else pushed to it"));
        // The remote says no.
        let hook = there.join("hooks/pre-receive");
        script(&hook, "echo 'Protected here' >&2\nexit 1");
        let why = p.publish_with(|wanted| wanted.branch = "argus/another").unwrap_err();
        assert!(
            why.starts_with("nothing was pushed: ") && why.contains("Protected here"),
            "{why}"
        );
        assert!(!why.contains("trace:"), "{why}");
    }

    #[test]
    fn a_push_without_a_pull_request_is_told_and_goes_on_from_there() {
        let p = Place::new();
        p.says(
            "pr-create.fails",
            "pull request create failed: GraphQL: was submitted too quickly\n",
        );
        let why = p.publish().unwrap_err();
        let begin = "argus/fix-login was pushed to github.com/bat/cart-demo, but the pull request was not opened: ";
        assert!(why.starts_with(begin) && why.contains("too quickly"), "{why}");
        assert_eq!(p.at_remote().len(), 2);
        let why = p.publish().unwrap_err();
        assert!(
            why.starts_with("argus/fix-login is at github.com/bat/cart-demo, but"),
            "{why}"
        );
        p.works("pr-create");
        let done = p.publish().unwrap();
        assert_eq!((done.number, done.existed, done.pushed), (7, false, false));
        // `gh` that says nothing of the page.
        p.says("pr-create", "Done\n");
        assert!(p.publish().unwrap_err().ends_with("gh did not say where it is"));
    }

    #[test]
    fn later_commits_and_another_text_follow() {
        let p = Place::new();
        let more = |commit: &str, branch: &str| {
            let sent = p.way().push_more(&p.repo, commit, branch, Some(ADDRESS));
            sent.map_err(|e| format!("{e:#}"))
        };
        let gone = more(&p.head, BRANCH).unwrap_err();
        assert!(
            gone.contains("argus/fix-login is not at github.com/bat/cart-demo any more"),
            "{gone}"
        );
        assert_eq!(p.at_remote().len(), 1, "a branch that is gone is not made again");
        p.publish().unwrap();
        assert_eq!(more(&p.head, BRANCH), Ok(More::Same));
        let later = p.commit("c.txt", "three\n");
        assert_eq!(more(&later, BRANCH), Ok(More::Pushed));
        assert_eq!(p.at_remote()[0], format!("refs/heads/{BRANCH} {later}"));
        // One from before is not newer: the branch stays.
        assert_eq!(more(&p.head, BRANCH), Ok(More::Theirs(later.clone())));
        assert!(more(&later, "main")
            .unwrap_err()
            .contains("is no branch of a workspace"));
        assert_eq!(p.at_remote()[0], format!("refs/heads/{BRANCH} {later}"));

        p.calls();
        let body = "Together with:\n- github.com/bat/pay-demo";
        let set = |url: &str| p.way().set_body(url, body, &p.gh).map_err(|e| format!("{e:#}"));
        let page = "https://github.com/bat/cart-demo/pull/7";
        set(page).unwrap();
        let call = p.calls().join("\n");
        let expected =
            "api|--hostname|github.com|--method|PATCH|--silent|repos/bat/cart-demo/pulls/7|--raw-field|body=Together";
        assert!(call.starts_with(expected), "{call}");
        p.says("api---hostname.fails", "HTTP 403\n");
        assert_eq!(
            set(page).unwrap_err(),
            "the text of the pull request was not changed: HTTP 403"
        );
        p.calls();
        for other in [
            "",
            "https://github.com/bat/cart-demo/issues/7",
            "https://github.com/bat/../pull/7",
            "http://x/a/b/pull/7",
        ] {
            assert!(
                set(other).unwrap_err().contains("is not the page of a pull request"),
                "{other}"
            );
        }
        assert_eq!(p.calls(), [] as [&str; 0]);
    }

    #[test]
    fn a_name_that_is_taken_at_the_remote_is_left_alone() {
        let p = Place::new();
        let main = p.git(&["rev-parse", "main"]);
        let there = p.root.join("remotes/bat/cart-demo.git");
        // Everything in it is in the new commit too, and still it is somebody's.
        git(&there, &["branch", BRANCH, "main"]);
        let why = p.refused(|_| {});
        assert!(
            why.starts_with("there is a branch argus/fix-login at github.com/bat/cart-demo already"),
            "{why}"
        );
        git(&there, &["branch", "-q", "-D", BRANCH]);

        // Somebody is faster than the push that makes it, and than a later one.
        let online = |quiet: Quiet| quiet.online(p.way().terminal.as_ref()).unwrap();
        let quiet = Quiet::at(&p.repo, Duration::from_secs(60)).unwrap();
        let to = p.way().find_remote(&quiet, &p.repo, BRANCH, Some(ADDRESS)).unwrap();
        let online = online(quiet);
        let push = |from: Option<&str>| push(&online, &to, &p.head, BRANCH, from).unwrap();
        git(&there, &["branch", BRANCH, "main"]);
        let before = p.at_remote();
        assert!(!push(None) && !push(Some(&p.head)));
        assert_eq!(p.at_remote(), before);
        assert!(push(Some(&main)));
        git(&there, &["branch", "-q", "-D", BRANCH]);
        assert!(!push(Some(&main)), "a branch that is gone is not made again");
        assert_eq!(p.at_remote().len(), 1);

        // One that was pushed from here, and merged and left there, goes on with the next work.
        assert!(p.publish().unwrap().pushed);
        p.git(&["update-ref", "refs/remotes/origin/main", &p.head]);
        let later = p.commit("c.txt", "three\n");
        assert!(p.publish_with(|w| w.commit = &later).unwrap().pushed);
        p.git(&["update-ref", "refs/remotes/origin/main", &later]);
        p.git(&["update-ref", "-d", &format!("{PUSHED}{BRANCH}")]);
        let last = p.commit("d.txt", "four\n");
        p.calls();
        assert!(p.refused(|w| w.commit = &last).contains("already, from before"));
    }

    #[test]
    fn what_the_remote_has_comes_in_as_one_more_offer() {
        let p = Place::new();
        let lane = Lane::new("w_1", "b_1").unwrap();
        let me = "0123456789abcdef";
        let fetch = |branch: &str| {
            let taken = p.way().fetch_branch(&p.repo, branch, Some(ADDRESS), &lane, me);
            taken.map_err(|e| format!("{e:#}"))
        };
        let refs = || p.git(&["for-each-ref", "--format=%(refname) %(objectname)"]);
        assert_eq!(fetch(BRANCH), Ok(Ok(None)), "nobody pushed it yet");
        p.publish().unwrap();
        // Somebody changes a file on the page of the pull request.
        let other = p.root.join("other");
        let there = p.root.join("remotes/bat/cart-demo.git");
        git(
            &p.root,
            &[
                "clone",
                "-q",
                "-b",
                BRANCH,
                there.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        std::fs::write(other.join("c.txt"), "theirs\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "On the page"]);
        git(&other, &["push", "-q", "origin", BRANCH]);
        let theirs = git(&other, &["rev-parse", "HEAD"]);
        let ours = p.commit("d.txt", "ours\n");
        let more = |commit: &str| p.way().push_more(&p.repo, commit, BRANCH, Some(ADDRESS)).unwrap();
        assert_eq!(more(&ours), More::Theirs(theirs.clone()));
        assert!(!has(&p.repo, &theirs));

        // What a repository can name for a fetch to start, to load or to change.
        let mark = p.root.join("ran");
        let evil = format!("touch '{}'; false", mark.display());
        script(&p.repo.join(".git/hooks/reference-transaction"), &evil);
        let elsewhere = p.root.join("elsewhere.bundle");
        git(&other, &["bundle", "create", "-q", elsewhere.to_str().unwrap(), BRANCH]);
        for (name, value) in [
            ("core.sshCommand", &*evil),
            ("fetch.bundleURI", elsewhere.to_str().unwrap()),
            ("remote.origin.uploadpack", &format!("{evil}; git-upload-pack")),
            ("remote.origin.fetch", "+refs/heads/*:refs/heads/x/*"),
            ("remote.origin.prune", "true"),
            ("fetch.output", "full"),
        ] {
            p.git(&["config", name, value]);
        }
        let before = refs();
        assert_eq!(fetch(BRANCH), Ok(Ok(Some(theirs.clone()))));
        assert!(!mark.exists(), "a program of the repository ran");
        assert!(!p.repo.join(".git/FETCH_HEAD").exists());
        let open = lane.open(me, &theirs).unwrap();
        let after = refs();
        let new: Vec<&str> = after.lines().filter(|line| !before.contains(line)).collect();
        assert_eq!(new, [format!("{open} {theirs}")]);
        assert_eq!(fetch(BRANCH), Ok(Ok(Some(theirs.clone()))), "a second time the same");
        std::fs::remove_dir_all(p.repo.join(".git/hooks")).unwrap();

        // With both in it the branch goes on.
        let tree = p.git(&["merge-tree", "--write-tree", &ours, &theirs]);
        let both = p.git(&["commit-tree", &tree, "-p", &ours, "-p", &theirs, "-m", "Both"]);
        assert_eq!(more(&both), More::Pushed);
        assert_eq!(p.at_remote()[0], format!("refs/heads/{BRANCH} {both}"));

        // Files that cannot be taken here.
        std::os::unix::fs::symlink("/etc/hosts", other.join("hosts")).unwrap();
        git(&other, &["fetch", "-q"]);
        git(&other, &["reset", "-q", "--hard", &format!("origin/{BRANCH}")]);
        std::os::unix::fs::symlink("/etc/hosts", other.join("hosts")).unwrap_or_default();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "A link"]);
        git(&other, &["push", "-q", "origin", BRANCH]);
        let before = refs();
        let why = "it has a link that leads out of the repository: hosts".to_string();
        assert_eq!(fetch(BRANCH), Ok(Err(why)));
        assert_eq!(refs(), before);
        let why = fetch("main").unwrap_err();
        assert!(why.contains("`main` is no branch of a workspace"), "{why}");
    }

    #[test]
    fn how_a_pull_request_stands() {
        let p = Place::new();
        let page = "https://github.com/bat/cart-demo/pull/7";
        let ask = |url: &str| p.way().pull_state(url, &p.gh).map_err(|e| format!("{e:#}"));
        p.says("pr-view", r#"{"state":"MERGED","isDraft":false,"headRefOid":"abc"}"#);
        let merged = PullState {
            state: "merged".to_string(),
            draft: false,
            head: "abc".to_string(),
        };
        assert_eq!(ask(page), Ok(merged));
        let call = "pr|view|7|--repo|github.com/bat/cart-demo|--json|state,isDraft,headRefOid|";
        assert_eq!(p.calls(), [call]);
        p.says("pr-view", r#"{"state":"OPEN","isDraft":true,"headRefOid":"abc"}"#);
        let open = ask(page).unwrap();
        assert_eq!((open.state.as_str(), open.draft), ("open", true));
        p.says("pr-view", "{}");
        assert!(ask(page).unwrap_err().contains("did not say whether"));
        p.says("pr-view.fails", "HTTP 404\n");
        assert_eq!(
            ask(page).unwrap_err(),
            "GitHub does not show this pull request: HTTP 404"
        );
        p.calls();
        assert!(ask("https://github.com/bat/cart-demo/issues/7").is_err());
        assert_eq!(p.calls(), [] as [&str; 0]);
    }
}
