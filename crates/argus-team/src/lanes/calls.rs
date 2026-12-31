//! The calls of the local API below `team/workspaces/<w>/branches`: each is a click of this
//! computer's user. They run on the thread of the call, which may wait for git.

use super::copies::At;
use super::sentence;
use super::{lane_id, wire_keeper, CLOSED, KEPT_MAX, OPEN_MAX, REPOS_MAX};
use crate::handles::without_names;
use crate::host::Host;
use crate::proto::{WireLane, WireLaneRepo};
use crate::records::{lane_record, LaneRec, Refs, Rows};
use crate::rule::{Guest, Keeper, Whose};
use crate::team::{complain_of, Inner, Space};
use crate::text::clean_line;
use anyhow::{anyhow, bail, Result};
use argus_projects::lane::{self, slug, Lane, Move};
use argus_projects::quiet::{self, Held};
use argus_projects::Call;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Longest text a person gives a commit or the title of a pull request, in characters.
const LINE_CHARS: usize = 200;
const BODY_CHARS: usize = 20_000;

/// How long a new branch waits for the step before it in the same repository.
const BUSY: Duration = Duration::from_secs(10);

/// What a click set in git for a branch before its record has the repository. What is not told to
/// stay is taken back when this goes: a try that was refused leaves nothing. The id of a branch
/// comes from its name, so the next one of that name, whoever makes it, would go on from there.
#[derive(Default)]
struct Begun {
    /// The id of the repository, its folder, and the ref that moved there.
    moved: Vec<(String, PathBuf, Move)>,
    /// Nobody else of this program moves a ref there meanwhile.
    _held: Vec<Held>,
}

impl Begun {
    /// The record of the branch has the repositories `rids` now.
    fn stays(mut self, rids: &[String]) {
        self.moved.retain(|(rid, _, _)| !rids.contains(rid));
    }
}

impl Drop for Begun {
    fn drop(&mut self) {
        for (rid, root, one) in self.moved.drain(..) {
            let back = Move {
                name: one.name,
                from: one.to,
                to: one.from,
            };
            if !matches!(lane::move_refs(&root, &[back]), Ok(true)) {
                complain_of("a branch was not made, and its start is still there", &rid, "git");
            }
        }
    }
}

fn text_of(body: &Value, key: &str) -> Option<String> {
    let text = body.get(key).and_then(Value::as_str)?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn is_set(body: &Value, key: &str) -> bool {
    body.get(key).and_then(Value::as_bool) == Some(true)
}

/// Which copy a click is about: the user's own, with `agent` the one of its agent, and with
/// `whose` as `guest:<member>` the one in which the agent of that member works.
fn whose_of(body: &Value) -> Result<Whose> {
    match text_of(body, "whose").as_deref() {
        None | Some("") if is_set(body, "agent") => Ok(Whose::Agent),
        None | Some("" | "own") => Ok(Whose::Own),
        Some("agent") => Ok(Whose::Agent),
        Some(other) => {
            let guest = other.strip_prefix("guest:").and_then(Guest::of);
            guest.map(Whose::Guest).ok_or_else(|| anyhow!("`whose` names no copy."))
        }
    }
}

fn list_of(body: &Value, key: &str) -> Vec<String> {
    let list = body.get(key).and_then(Value::as_array).into_iter().flatten();
    list.filter_map(Value::as_str).map(str::to_string).collect()
}

impl Inner {
    /// `None`: there is no such call.
    pub(crate) fn branch_call(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        rest: &[&str],
        call: &Call,
    ) -> Option<Result<Value>> {
        if call.method != "POST" {
            return None;
        }
        let done = self.click(host, workspace, rest, call)?;
        Some(done.map_err(|why| anyhow!("{}", sentence(&format!("{why:#}")))))
    }

    fn click(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        rest: &[&str],
        call: &Call,
    ) -> Option<Result<Value>> {
        match rest {
            [] => Some(self.click_branch(host, workspace, call.body)),
            [lid] => Some(self.click_change(host, workspace, lid, call.body)),
            [lid, "pull"] => Some(self.click_pulls(host, workspace, lid, call.body)),
            [lid, what @ ("copy" | "remove_copy" | "send" | "undo" | "settle" | "push")] => {
                let at = match text_of(call.body, "repo") {
                    Some(rid) => self.at(host, workspace, lid, &rid),
                    None => Err(anyhow!("`repo` is missing.")),
                };
                Some(at.and_then(|at| self.click_in(host, at, what, call.body)))
            }
            _ => None,
        }
    }

    fn click_in(self: &Arc<Self>, host: &Arc<dyn Host>, at: At, what: &str, body: &Value) -> Result<Value> {
        let workspace = at.workspace.clone();
        let whose = whose_of(body)?;
        match what {
            "copy" => return self.click_copy(host, &at),
            "send" => {
                let message = text_of(body, "message").unwrap_or_default();
                return self.click_send(host, &at, whose, &clean_message(&message));
            }
            "settle" => {
                return match text_of(body, "do").as_deref() {
                    Some("start") => self.settle_start(host, &at),
                    Some("done") => self.settle_done(host, &at, &list_of(body, "chosen")),
                    Some("stop") => self.settle_stop(host, &at),
                    _ => bail!("`do` is `start`, `done` or `stop`."),
                };
            }
            "remove_copy" => self.click_remove(host, &at, whose)?,
            // Files a person changed are given up with git or in the editor, never here.
            "undo" if !whose.is_agents() => bail!("Only changes of your agent can be undone here."),
            "undo" => self.click_undo(host, &at, whose)?,
            _ => self.click_push(host, at)?,
        }
        self.workspace_json(&**host, &workspace)
    }

    fn click_pulls(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, lid: &str, body: &Value) -> Result<Value> {
        let title = clean_line(&text_of(body, "title").unwrap_or_default(), LINE_CHARS);
        if title.is_empty() {
            bail!("The pull request needs a title.");
        }
        let rids = list_of(body, "repos");
        if rids.is_empty() {
            bail!("Choose a repository.");
        }
        let text: String = text_of(body, "body")
            .unwrap_or_default()
            .chars()
            .take(BODY_CHARS)
            .collect();
        let names = {
            let mut st = self.state();
            crate::act::space_mut(&mut st, workspace)?.names_of_members()
        };
        let (title, text) = (without_names(&title, &names), without_names(&text, &names));
        let mut places = Vec::new();
        for rid in rids {
            let at = self.at(host, workspace, lid, &rid)?;
            self.is_open(&at)?;
            places.push(at);
        }
        // Not said: a draft, which nobody merges by mistake.
        let draft = body.get("draft").and_then(Value::as_bool).unwrap_or(true);
        self.click_pull(host, places, &title, &text, draft)?;
        self.workspace_json(&**host, workspace)
    }

    fn click_branch(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, body: &Value) -> Result<Value> {
        let name = text_of(body, "name").ok_or_else(|| anyhow!("Give the branch a name."))?;
        let from = body.get("from").and_then(Value::as_object);
        let from: BTreeMap<String, String> = from
            .into_iter()
            .flatten()
            .filter_map(|(rid, branch)| Some((rid.clone(), branch.as_str()?.to_string())))
            .collect();
        let lid = self.make_lane(host, workspace, &name, &list_of(body, "repos"), &from, false, false)?;
        Ok(json!({ "branch": lid, "workspace": self.workspace_json(&**host, workspace)? }))
    }

    fn click_change(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, lid: &str, body: &Value) -> Result<Value> {
        let add = list_of(body, "add");
        if !add.is_empty() {
            self.add_repos(host, workspace, lid, &add, &BTreeMap::new())?;
            return self.workspace_json(&**host, workspace);
        }
        let open = match (is_set(body, "close"), is_set(body, "reopen")) {
            (true, false) => false,
            (false, true) => true,
            _ => bail!("Say `add`, `close` or `reopen`."),
        };
        {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            let lane = space.lanes.all.get(lid);
            let lane = lane.ok_or_else(|| anyhow!("This branch is not in the workspace."))?;
            if lane.told.open != open {
                if open {
                    if space.is_nowhere(&lane.told) {
                        bail!("The repository of this branch was removed from the workspace. Add it again first.");
                    }
                    may_open(space)?;
                }
                self.set_open(&**host, space, lid, open)?;
                let refs = Refs {
                    what: Some(if open { "opened" } else { "closed" }.to_string()),
                    ..Refs::default()
                };
                self.lane_happened(&**host, space, "branch", lid, refs);
            }
        }
        self.tick_lanes(host);
        self.workspace_json(&**host, workspace)
    }

    /// Make the branch `typed` in the repositories `rids`. Where one is connected here this
    /// computer begins the line, at the default branch or at the own branch `from` names; in
    /// the others the first computer that has them. `take_open`: when there is an open one of
    /// that name it is taken.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn make_lane(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        typed: &str,
        rids: &[String],
        from: &BTreeMap<String, String>,
        by_agent: bool,
        take_open: bool,
    ) -> Result<String> {
        let name = slug(typed).ok_or_else(|| anyhow!("Use letters and digits in the name of the branch."))?;
        let lid = lane_id(workspace, &name);
        let known = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            let known = space.lanes.all.get(&lid).map(|lane| lane.told.open);
            if known.is_none() {
                has_room(space)?;
                if rids.is_empty() {
                    bail!("Choose a repository.");
                }
            }
            known
        };
        match known {
            Some(false) => bail!("There was a branch #{name}, and it is closed. Reopen it or take another name."),
            Some(true) if !take_open => bail!("There is a branch with this name."),
            Some(true) => {
                self.add_repos(host, workspace, &lid, rids, from)?;
                return Ok(lid);
            }
            None => {}
        }
        let (repos, begun) = self.begin_repos(host, workspace, &lid, &name, rids, from)?;
        let has: Vec<String> = repos.iter().map(|repo| repo.rid.clone()).collect();
        {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            // It came from somebody else while git was asked.
            if space.lanes.all.contains_key(&lid) {
                bail!("There is a branch with this name.");
            }
            let (me, now) = (space.me.hex(), host.now());
            let lane = LaneRec {
                told: WireLane {
                    lid: lid.clone(),
                    ver: 1,
                    by: me.clone(),
                    name,
                    open: true,
                    made_by: me,
                    made_agent: by_agent,
                    made_at: now,
                    at: now,
                    repos,
                },
                ..LaneRec::default()
            };
            Rows(host.store()).put(&[lane_record(&space.rec.life(), &lane, now)?])?;
            space.lanes.all.insert(lid.clone(), lane);
            self.tell_lane(space, &lid);
            let refs = Refs {
                what: Some("made".to_string()),
                ..Refs::default()
            };
            self.lane_happened(&**host, space, "branch", &lid, refs);
        }
        begun.stays(&has);
        self.tick_lanes(host);
        Ok(lid)
    }

    fn add_repos(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        rids: &[String],
        from: &BTreeMap<String, String>,
    ) -> Result<()> {
        let (name, new) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            let lane = space.lanes.all.get(lid);
            let lane = lane.ok_or_else(|| anyhow!("This branch is not in the workspace."))?;
            let has = |rid: &String| lane.told.repos.iter().any(|repo| repo.rid == *rid);
            let new: Vec<String> = rids.iter().filter(|rid| !has(rid)).cloned().collect();
            if !lane.told.open && !new.is_empty() {
                bail!(CLOSED);
            }
            (lane.told.name.clone(), new)
        };
        if new.is_empty() {
            return Ok(());
        }
        let (repos, begun) = self.begin_repos(host, workspace, lid, &name, &new, from)?;
        let mut added = Vec::new();
        {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            self.change_lane(&**host, space, lid, |lane| {
                for repo in repos {
                    if !lane.told.repos.iter().any(|known| known.rid == repo.rid) {
                        added.push(repo.rid.clone());
                        lane.told.repos.push(repo);
                    }
                }
            })?;
            self.tell_lane(space, lid);
            for rid in &added {
                let refs = Refs {
                    what: Some("added".to_string()),
                    repo: Some(rid.clone()),
                    ..Refs::default()
                };
                self.lane_happened(&**host, space, "branch", lid, refs);
            }
        }
        // One that somebody else put in meanwhile has the line that this computer had of it.
        begun.stays(&added);
        self.tick_lanes(host);
        Ok(())
    }

    /// The registers of the branch in the repositories `rids`, asked of git without a lock, and
    /// what was set for them in git already.
    fn begin_repos(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        name: &str,
        rids: &[String],
        from: &BTreeMap<String, String>,
    ) -> Result<(Vec<WireLaneRepo>, Begun)> {
        let (me, places) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            let mut places: Vec<(String, String, Option<String>)> = Vec::new();
            for rid in rids {
                if places.iter().any(|(known, _, _)| known == rid) {
                    continue;
                }
                let repo = space.repo_name(rid);
                if repo.is_empty() || places.len() >= REPOS_MAX {
                    bail!("This repository is not in the workspace.");
                }
                places.push((rid.clone(), repo, space.project_of(rid).map(str::to_string)));
            }
            (space.me.hex(), places)
        };
        let mut projects = BTreeMap::new();
        for (rid, repo, project) in &places {
            let Some(id) = project else {
                continue;
            };
            let project = self.project_here(&**host, id)?;
            let main = project.default_branch.as_ref().map(|(main, _)| main.clone());
            if main.is_some_and(|main| main.eq_ignore_ascii_case(name)) {
                bail!("{name} is the default branch of {repo}. Take another name.");
            }
            projects.insert(rid.clone(), project);
        }
        // Where each of them begins comes first: what fails here has changed nothing yet.
        let mut starts = BTreeMap::new();
        for (rid, project) in &projects {
            let own = from.get(rid).map(String::as_str);
            starts.insert(rid.clone(), lane::start_point(project, own)?);
        }
        let lane = Lane::new(workspace, lid).ok_or_else(|| anyhow!("that is no branch"))?;
        let mut begun = Begun::default();
        for (rid, repo, _) in &places {
            let (Some(project), Some(start)) = (projects.get(rid), starts.get(rid)) else {
                continue;
            };
            let root = &project.root;
            // No record names a line yet. One that is there is from before this computer left the
            // workspace, or from a click that was cut off. It is not where this branch begins.
            let old = lane::refs_of(root, workspace)?.remove(lid).and_then(|refs| refs.line);
            // The commits of an own branch are this user's own until now, and the user gives
            // them. From the default branch the next pass begins it.
            let wanted = from.contains_key(rid) || old.is_some();
            if !wanted || old.as_ref() == Some(start) {
                continue;
            }
            let held = quiet::hold(root, BUSY);
            let held = held.ok_or_else(|| anyhow!("Argus is busy in {repo}. Try it again in a moment."))?;
            begun._held.push(held);
            if let Some(old) = &old {
                lane::keep_before(root, &lane, old)?;
            }
            let one = Move {
                name: lane.line(),
                from: old,
                to: Some(start.clone()),
            };
            if !lane::move_refs(root, std::slice::from_ref(&one))? {
                bail!("Somebody else changes this branch in {repo} now. Try it again in a moment.");
            }
            begun.moved.push((rid.clone(), root.clone(), one));
        }
        let mut out = Vec::new();
        for (rid, _, _) in places {
            let mut keeper = Keeper {
                ver: 1,
                by: me.clone(),
                ..Keeper::default()
            };
            if let Some(start) = starts.remove(&rid) {
                keeper.keeper = Some(me.clone());
                keeper.start = Some(start);
            }
            out.push(WireLaneRepo {
                rid,
                k: wire_keeper(&keeper),
                p: None,
            });
        }
        Ok((out, begun))
    }
}

/// Whether the workspace takes one branch more. Those that are closed stay in its list.
fn has_room(space: &Space) -> Result<()> {
    if space.lanes.all.len() >= KEPT_MAX {
        let most = format!("{},{:03}", KEPT_MAX / 1_000, KEPT_MAX % 1_000);
        bail!("This workspace has had {most} branches, and more do not fit. Make a new workspace.");
    }
    may_open(space)
}

fn may_open(space: &Space) -> Result<()> {
    let open = space.lanes.all.values().filter(|lane| lane.told.open).count();
    if open >= OPEN_MAX {
        bail!("{open} branches are open. Close one first.");
    }
    Ok(())
}

/// The text of a commit: its first line short, the rest as it was typed.
pub(crate) fn clean_message(typed: &str) -> String {
    let typed = crate::text::clean_text(typed);
    typed.chars().take(BODY_CHARS).collect::<String>().trim().to_string()
}
