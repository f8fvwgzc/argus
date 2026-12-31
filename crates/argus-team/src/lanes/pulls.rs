//! Pull requests of the branches: Argus pushes a branch and opens one with the user's own
//! `gh`, after a click, or for an agent whose owner allowed it. It never pushes with force,
//! never to a default branch, and only to the address the repository had when it was
//! connected.
//!
//! Each push is a thread of its own, away from the one that moves the branches: it can take
//! minutes. What has come to the branch at the remote meanwhile is no loss: it is offered to
//! the branch as one more commit, and the push is made again when the two are together.

use super::copies::At;
use super::json::waits_for;
use super::mover::{lock, PASS};
use super::{next_pull, sentence, Pulled};
use crate::host::Host;
use crate::proto::WirePull;
use crate::records::{PullRef, Refs};
use crate::repo;
use crate::rule::{short, Whose};
use crate::team::{Inner, Space};
use anyhow::{anyhow, bail, Result};
use argus_projects::lane::Lane;
use argus_projects::publish::{fetch_remote_branch, publish, pull_state, push_more, More, Publish, Published};
use argus_projects::ProjectInfo;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the answer whether `gh` is signed in holds. It costs a program.
const SIGNED_IN: Duration = Duration::from_secs(120);
/// How often GitHub is asked how an open pull request stands.
const ASK: Duration = Duration::from_secs(600);
/// How long the pull requests of an agent wait for what it sent a moment ago: another computer can
/// be the one that puts the branch together. And how often that is looked at.
const JOINED: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(300);

/// A push or a pull request that is on its way, or that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Job {
    /// `working` or `failed`.
    pub state: &'static str,
    pub why: Option<String>,
}

/// Whether a pull request of a project could be opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ready {
    pub why: Option<String>,
    /// The branch it would be merged into.
    pub base: Option<String>,
    at: Option<Instant>,
}

/// `github.com` of `github.com/bat/cart-demo`.
fn host_of(remote: &str) -> &str {
    remote.split('/').next().unwrap_or_default()
}

/// Why nothing was pushed or opened, for the user. Without a network git and `gh` say so in words
/// of their own and over several lines: then a plain sentence comes first, and one line of theirs.
fn why_not(why: &str) -> String {
    let small = why.to_lowercase();
    let no_way = [
        "could not resolve host",
        "network is unreachable",
        "network is down",
        "no route to host",
        "timed out",
        "connection refused",
        "failed to connect",
        "could not connect",
        "error connecting to",
    ];
    if !no_way.iter().any(|words| small.contains(words)) {
        return sentence(why);
    }
    let first = why.lines().next().unwrap_or_default();
    format!("GitHub cannot be reached from this computer now. {}", sentence(first))
}

/// Whether `gh` has a sign-in for `host`. It looks into its own settings and does not go
/// online. The token it would print goes nowhere.
fn signed_in(gh: &Path, host: &str) -> bool {
    let mut look = Command::new(gh);
    look.args(["auth", "token", "--hostname", host])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let ended = argus_core::process::spawn(&mut look).and_then(|mut gh| gh.wait());
    ended.is_ok_and(|status| status.success())
}

impl Inner {
    fn job(&self, at: &At, job: Option<Job>) {
        let key = (at.workspace.clone(), at.lid.clone(), at.rid.clone());
        let mut jobs = lock(&self.movers.jobs);
        match job {
            Some(job) => drop(jobs.insert(key, job)),
            None => drop(jobs.remove(&key)),
        }
    }

    /// The place for one push of this branch. Refused while there is one.
    fn begin_job(&self, at: &At) -> Result<()> {
        let key = (at.workspace.clone(), at.lid.clone(), at.rid.clone());
        let mut jobs = lock(&self.movers.jobs);
        if jobs.get(&key).is_some_and(|job| job.state == "working") {
            bail!("#{} in {} is being pushed already.", at.name, at.repo);
        }
        let job = Job {
            state: "working",
            why: None,
        };
        jobs.insert(key, job);
        Ok(())
    }

    /// Do `work` for each of `places`, one after the other on a thread of its own, and say in
    /// the answers how it goes. Refused when one of them has a push on its way.
    fn run_jobs(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        places: Vec<At>,
        work: impl Fn(&Arc<Inner>, &Arc<dyn Host>, &At) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let mut keys = Vec::new();
        for at in &places {
            if let Err(why) = self.begin_job(at) {
                lock(&self.movers.jobs).retain(|key, _| !keys.contains(key));
                return Err(why);
            }
            keys.push((at.workspace.clone(), at.lid.clone(), at.rid.clone()));
        }
        let (inner, host) = (self.clone(), host.clone());
        let spawned = std::thread::Builder::new()
            .name("argus-team-push".to_string())
            .spawn(move || {
                for at in &places {
                    let job = work(&inner, &host, at).err().map(|why| Job {
                        state: "failed",
                        why: Some(why_not(&format!("{why:#}"))),
                    });
                    inner.job(at, job);
                }
            });
        if spawned.is_err() {
            lock(&self.movers.jobs).retain(|key, _| !keys.contains(key));
            bail!("The push could not start.");
        }
        Ok(())
    }

    /// `…/pull`: a pull request for each of these repositories, one after the other: a later
    /// one names those that are there.
    pub(crate) fn click_pull(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        places: Vec<At>,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<()> {
        let (title, body) = (title.to_string(), body.to_string());
        self.run_jobs(host, places, move |inner, host, at| {
            inner.publish_one(host, at, &title, &body, draft).map(|_| ())
        })
    }

    /// `…/push`: what came to the branch since goes to its pull request.
    pub(crate) fn click_push(self: &Arc<Self>, host: &Arc<dyn Host>, at: At) -> Result<()> {
        self.run_jobs(host, vec![at], |inner, host, at| inner.push_one(host, at))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_pulls(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        rids: &[String],
        title: &str,
        body: &str,
        draft: bool,
    ) -> Pulled {
        let mut out = Pulled::default();
        let until = Instant::now() + JOINED;
        for rid in rids {
            let opened = self.at(host, workspace, lid, rid).and_then(|at| {
                self.begin_job(&at)?;
                let opened = match self.is_in_line(&at, until) {
                    Ok(()) => self.publish_one(host, &at, title, body, draft),
                    Err(why) => Err(why),
                };
                let job = opened.as_ref().err().map(|why| Job {
                    state: "failed",
                    why: Some(why_not(&format!("{why:#}"))),
                });
                self.job(&at, job);
                opened
            });
            match opened {
                Ok(published) => out.pulls.push((rid.clone(), published)),
                Err(why) => out.failed.push((rid.clone(), why_not(&format!("{why:#}")))),
            }
        }
        out
    }

    /// Wait until the last commit of the agent's copy is in the branch. When it does not get
    /// there, a branch that has other commits goes out without it: the push comes by itself
    /// later. An error: nothing is in the branch, and why.
    fn is_in_line(&self, at: &At, until: Instant) -> Result<()> {
        loop {
            // The pass offers the commit, or takes the line that has it.
            at.mover.settled(PASS);
            let (why, ahead) = {
                let mut st = self.state();
                let space = crate::act::space_mut(&mut st, &at.workspace)?;
                let Some(now) = space.lanes.now.get(&(at.rid.clone(), at.lid.clone())) else {
                    return Ok(());
                };
                let Some(copy) = now.copies.get(&Whose::Agent).filter(|copy| !copy.in_line) else {
                    return Ok(());
                };
                let mut stuck = space.stuck_now(&at.rid, &at.lid).iter();
                let stuck = stuck
                    .find(|stuck| stuck.commit == copy.head)
                    .map(|stuck| match &stuck.why {
                        Some(why) => sentence(why),
                        None => "It changes the same lines as the branch. That has to be settled first.".to_string(),
                    });
                let repo = space.lane_repo(&at.rid, &at.lid);
                let away = repo.and_then(|repo| waits_for(space, repo, &at.lid)).map(|name| {
                    format!("{name}'s computer has to put the changes together first. Ask again when it is online.")
                });
                (now.trouble.clone().or(stuck).or(away), now.row.ahead)
            };
            let over = Instant::now() >= until;
            if why.is_none() && !over && self.pause(LOOK) {
                continue;
            }
            return match ahead {
                0 => bail!(
                    "{}",
                    why.unwrap_or_else(|| "The changes are not in the branch yet. Ask again in a moment.".to_string())
                ),
                _ => Ok(()),
            };
        }
    }

    /// The branch as it stands now, and where its repository was when it was connected.
    fn to_push(&self, at: &At) -> Result<(String, String)> {
        // With everything that was sent until now.
        at.mover.settled(PASS);
        let line = self.stand(at)?.line;
        let line = line.ok_or_else(|| anyhow!("Nothing is in #{} in {} yet.", at.name, at.repo))?;
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &at.workspace)?;
        let remote = remote_of(space, &at.rid);
        Ok((line, remote.ok_or_else(|| anyhow!(no_remote(&at.repo)))?))
    }

    fn publish_one(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        at: &At,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<Published> {
        self.is_open(at)?;
        let gh = host.gh().ok_or_else(|| anyhow!("{NO_GH}"))?;
        let (line, remote) = self.to_push(at)?;
        let body = self.with_the_others(at, body);
        let published = publish(&Publish {
            root: &at.project.root,
            commit: &line,
            branch: &format!("argus/{}", at.name),
            base: None,
            remote: Some(&remote),
            title,
            body: &body,
            draft,
            gh: &gh,
        })?;
        let me = self.me().hex();
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &at.workspace)?;
        let old = space.lane_repo(&at.rid, &at.lid).and_then(|repo| repo.p.clone());
        let known = old.as_ref().filter(|old| old.number == published.number);
        let pull = WirePull {
            number: published.number,
            state: "open".to_string(),
            draft: known.map_or(draft && !published.existed, |known| known.draft),
            head: line,
            who: known.map_or(me.clone(), |known| known.who.clone()),
            ..WirePull::default()
        };
        let is_new = known.is_none_or(|known| known.state != "open");
        self.pull_is(&**host, space, at, pull, is_new)?;
        Ok(published)
    }

    /// The pull request stands like this now: everybody is told, and with `says` the chat too.
    pub(crate) fn pull_is(
        &self,
        host: &dyn Host,
        space: &mut Space,
        at: &At,
        pull: WirePull,
        says: bool,
    ) -> Result<()> {
        self.note_pull(host, space, at, pull.clone())?;
        if says {
            let what = match pull.state.as_str() {
                "open" if pull.draft => "draft",
                "open" => "opened",
                over => over,
            };
            self.pull_happened(host, space, at, &pull, what);
        }
        Ok(())
    }

    /// `body` with the open pull requests that the same branch has in other repositories.
    pub(crate) fn with_the_others(&self, at: &At, body: &str) -> String {
        let st = self.state();
        let space = st.spaces.get(&at.workspace);
        let lane = space.and_then(|space| Some((space, space.lanes.all.get(&at.lid)?)));
        let Some((space, lane)) = lane else {
            return body.to_string();
        };
        let mut others = String::new();
        for repo in lane.told.repos.iter().filter(|repo| repo.rid != at.rid) {
            let pull = repo.p.as_ref().filter(|pull| pull.state == "open");
            if let (Some(pull), Some(remote)) = (pull, remote_of(space, &repo.rid)) {
                let name = space.repo_name(&repo.rid);
                others += &format!("\n- {name}: {}", url_of(&remote, pull.number));
            }
        }
        match others.is_empty() {
            true => body.to_string(),
            false => format!(
                "{}\n\nThe same branch in other repositories:\n{others}",
                body.trim_end()
            ),
        }
    }

    fn note_pull(&self, host: &dyn Host, space: &mut Space, at: &At, pull: WirePull) -> Result<()> {
        let me = space.me.hex();
        self.change_lane(host, space, &at.lid, |lane| {
            if let Some(repo) = lane.told.repos.iter_mut().find(|repo| repo.rid == at.rid) {
                repo.p = Some(next_pull(repo.p.as_ref(), &me, pull));
            }
        })?;
        self.tell_lane(space, &at.lid);
        self.poke(&at.workspace, &at.rid);
        Ok(())
    }

    fn pull_happened(&self, host: &dyn Host, space: &mut Space, at: &At, pull: &WirePull, what: &str) {
        let refs = Refs {
            repo: Some(at.rid.clone()),
            what: Some(what.to_string()),
            pull: Some(vec![PullRef {
                repo: at.rid.clone(),
                number: pull.number,
            }]),
            ..Refs::default()
        };
        self.lane_happened(host, space, "pull", &at.lid, refs);
    }

    fn push_one(self: &Arc<Self>, host: &Arc<dyn Host>, at: &At) -> Result<()> {
        let branch = format!("argus/{}", at.name);
        // Once more when the remote had something the branch did not have.
        for _ in 0..3 {
            let (line, remote) = self.to_push(at)?;
            match push_more(&at.project.root, &line, &branch, Some(&remote))? {
                More::Same | More::Pushed => {
                    let mut st = self.state();
                    let space = crate::act::space_mut(&mut st, &at.workspace)?;
                    let old = space.lane_repo(&at.rid, &at.lid).and_then(|repo| repo.p.clone());
                    let old = old.ok_or_else(|| anyhow!("There is no pull request for #{} yet.", at.name))?;
                    return match old.head == line {
                        true => Ok(()),
                        false => self.note_pull(&**host, space, at, WirePull { head: line, ..old }),
                    };
                }
                More::Theirs(_) => {
                    let lane = Lane::new(&at.workspace, &at.lid).ok_or_else(|| anyhow!("that is no branch"))?;
                    let me = self.me().hex();
                    let root = &at.project.root;
                    let taken = fetch_remote_branch(root, &branch, Some(&remote), &lane, short(&me))?;
                    if let Err(why) = taken {
                        bail!("The remote has commits that cannot be taken: {why}");
                    }
                }
            }
        }
        bail!("Somebody else pushed to #{} at the same time. Try it again.", at.name)
    }

    /// The branch of a pull request this computer opened got commits, and its owner lets the
    /// agent push: they go there without a click. Called with the state held.
    pub(crate) fn push_by_itself(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        space: &Space,
        rid: &str,
        lid: &str,
        line: &str,
    ) {
        let me = space.me.hex();
        let pull = space.lane_repo(rid, lid).and_then(|repo| repo.p.as_ref());
        let mine = pull.is_some_and(|pull| pull.who == me && pull.state == "open" && pull.head != line);
        let level = space.agents.mine.as_ref().map(|agent| agent.level.as_str());
        if !mine || level != Some("pulls") {
            return;
        }
        let (inner, host) = (self.clone(), host.clone());
        let (workspace, lid, rid) = (space.id().to_string(), lid.to_string(), rid.to_string());
        // Without a thread the next commit tries it again, or the user clicks.
        let _ = std::thread::Builder::new()
            .name("argus-team-push".to_string())
            .spawn(move || {
                if let Ok(at) = inner.at(&host, &workspace, &lid, &rid) {
                    let _ = inner.click_push(&host, at);
                }
            });
    }

    /// Whether pull requests could be opened, and how those stand that this computer opened.
    /// On the looker's thread, which asks programs and never the network.
    pub(crate) fn look_at_remotes(self: &Arc<Self>, host: &Arc<dyn Host>) {
        self.note_remotes(&**host);
        let mut wanted: Vec<(String, String, Option<String>)> = Vec::new();
        let mut open: Vec<(String, String, String)> = Vec::new();
        {
            let st = self.state();
            for space in st.spaces.values().filter(|space| space.takes_part()) {
                let me = space.me.hex();
                for (rid, project) in space.connected() {
                    let mut lanes = space.lanes.all.values().filter(|lane| lane.told.open).peekable();
                    if lanes.peek().is_none() {
                        continue;
                    }
                    wanted.push((project, space.repo_name(&rid), remote_of(space, &rid)));
                    for lane in lanes {
                        let repo = lane.told.repos.iter().find(|repo| repo.rid == rid);
                        let pull = repo.and_then(|repo| repo.p.as_ref());
                        if pull.is_some_and(|pull| pull.who == me && pull.state == "open") {
                            open.push((space.id().to_string(), lane.told.lid.clone(), rid.clone()));
                        }
                    }
                }
            }
        }
        let gh = host.gh();
        for (id, name, remote) in wanted {
            let known = self.known().lanes.ready.get(&id).cloned();
            if known.is_some_and(|known| known.at.is_some_and(|at| at.elapsed() < SIGNED_IN)) {
                continue;
            }
            let project = self.known().project(&id).cloned();
            let mut ready = ready_of(project.as_ref(), &name, remote.as_deref(), gh.as_deref());
            ready.at = Some(Instant::now());
            self.known().lanes.ready.insert(id, ready);
        }
        self.ask_for_pulls(host, open);
    }

    /// Whoever joined a workspace, or has one from an earlier Argus, connected its first
    /// repository without a word about the remote. It is noted in the first look, before an
    /// agent works there, and then it stays.
    fn note_remotes(&self, host: &dyn Host) {
        let mut open: Vec<(String, String, String)> = Vec::new();
        for space in self.state().spaces.values().filter(|space| space.takes_part()) {
            let noted = |rid: &String| space.repos.all.get(rid).is_none_or(|repo| repo.remote_noted);
            let left = space.connected().into_iter().filter(|(rid, _)| !noted(rid));
            open.extend(left.map(|(rid, project)| (space.id().to_string(), rid, project)));
        }
        for (workspace, rid, project) in open {
            let root = self.known().project(&project).map(|project| project.root.clone());
            let Some(remote) = root.and_then(|root| repo::remote_now(&root)) else {
                continue;
            };
            let mut st = self.state();
            let space = st.spaces.get_mut(&workspace).filter(|_| !self.stop.load(SeqCst));
            // A click can have connected another project meanwhile.
            let Some(space) = space.filter(|space| space.project_of(&rid) == Some(project.as_str())) else {
                continue;
            };
            if let Some(repo) = space.repos.all.get_mut(&rid).filter(|repo| !repo.remote_noted) {
                (repo.remote, repo.remote_noted) = (remote, true);
                self.keep_repo(host, space, &rid);
            }
        }
    }

    /// Every ten minutes: is a pull request merged or closed by now? The network is asked on a
    /// thread of its own.
    fn ask_for_pulls(self: &Arc<Self>, host: &Arc<dyn Host>, open: Vec<(String, String, String)>) {
        let due = {
            let mut known = self.known();
            let due = known.lanes.pulls_asked.is_none_or(|at| at.elapsed() >= ASK);
            if due && !open.is_empty() {
                known.lanes.pulls_asked = Some(Instant::now());
            }
            due && !open.is_empty()
        };
        if !due {
            return;
        }
        let (inner, host) = (self.clone(), host.clone());
        let _ = std::thread::Builder::new()
            .name("argus-team-pulls".to_string())
            .spawn(move || {
                for (workspace, lid, rid) in open {
                    let _ = inner.ask_for_pull(&host, &workspace, &lid, &rid);
                }
            });
    }

    fn ask_for_pull(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, lid: &str, rid: &str) -> Result<()> {
        let at = self.at(host, workspace, lid, rid)?;
        let gh = host.gh().ok_or_else(|| anyhow!("{NO_GH}"))?;
        let (number, remote) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            let pull = space.lane_repo(rid, lid).and_then(|repo| repo.p.as_ref());
            let pull = pull.ok_or_else(|| anyhow!("no pull request"))?;
            let remote = remote_of(space, rid).ok_or_else(|| anyhow!("no remote"))?;
            (pull.number, remote)
        };
        let now = pull_state(&url_of(&remote, number), &gh)?;
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, workspace)?;
        let old = space.lane_repo(rid, lid).and_then(|repo| repo.p.clone());
        let old = old
            .filter(|old| old.number == number)
            .ok_or_else(|| anyhow!("another pull request"))?;
        if (old.state.as_str(), old.draft) == (now.state.as_str(), now.draft) {
            return Ok(());
        }
        let over = old.state != now.state && matches!(now.state.as_str(), "merged" | "closed");
        let pull = WirePull {
            state: now.state,
            draft: now.draft,
            ..old
        };
        self.pull_is(&**host, space, &at, pull, over)
    }
}

const NO_GH: &str = "GitHub's program gh is not installed. Install it to open pull requests from here.";

/// Only the address of that moment counts, so a later one needs a click of the user.
fn no_remote(name: &str) -> String {
    format!("{name} had no remote when it was connected here. Add one, and connect it again.")
}

/// Where the repository was when it was connected, without a name or a password in it.
pub(crate) fn remote_of(space: &Space, rid: &str) -> Option<String> {
    let repo = space.repos.all.get(rid)?;
    repo.remote.as_ref().map(|remote| remote.url.clone())
}

pub(crate) fn url_of(remote: &str, number: u64) -> String {
    format!("https://{remote}/pull/{number}")
}

fn ready_of(project: Option<&ProjectInfo>, name: &str, remote: Option<&str>, gh: Option<&Path>) -> Ready {
    let base = project.and_then(|project| project.default_branch.as_ref());
    let base = base.map(|(name, _)| name.clone());
    let why = match (remote, gh) {
        (None, _) => Some(no_remote(name)),
        (Some(_), None) => Some(NO_GH.to_string()),
        (Some(remote), Some(gh)) if !signed_in(gh, host_of(remote)) => {
            Some("GitHub's program gh is not signed in: run `gh auth login`.".to_string())
        }
        _ => None,
    };
    Ready { why, base, at: None }
}

#[cfg(test)]
mod tests {
    use super::why_not;

    #[test]
    fn without_a_network_a_plain_sentence_comes_first_and_one_line_of_git() {
        let git = "Nothing was pushed: git ls-remote failed: ssh: Could not resolve hostname github.com: nodename nor \
                   servname provided, or not known\nfatal: Could not read from remote repository.\n\nPlease make sure \
                   you have the correct access rights\nand the repository exists.";
        let line = git.lines().next().unwrap();
        let said = format!("GitHub cannot be reached from this computer now. {line}.");
        assert_eq!(why_not(git), said);
        let gh = "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com";
        assert_eq!(
            why_not(gh),
            "GitHub cannot be reached from this computer now. Error connecting to api.github.com."
        );
        assert_eq!(why_not("the remote has other commits"), "The remote has other commits.");
    }
}
