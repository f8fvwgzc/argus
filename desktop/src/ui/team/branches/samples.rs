//! What the samples (`ARGUS_DESKTOP_FIXTURES=1`) answer about the branches of a workspace, called
//! by `../samples.rs`.
//!
//! - `GET …/diff`: what a person changed, from `team-changes-<workspace>.json`: a list for
//!   `<repository>/<whose>`. With several entries in a list somebody is at work, and the next one
//!   is there after a few questions. Another computer lets one wait for its first answer.
//! - `POST …/branches…`: what the pages of the branches can do. It is kept in memory ([`Held`])
//!   until the app quits, as the other samples are. Nothing is written into a folder.
//!
//! What goes wrong can be looked at too: the first time files are sent one of them stays here,
//! a file still has marks when a fix is ended the first time, and the pull request in the second
//! repository of a branch fails once.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::api::ApiError;
use crate::api::team::rfc3339;

/// How often the workspace is asked for until something that is pushed has arrived.
const PUSHED_AFTER: u32 = 3;
/// How many questions somebody who is at work needs for the next change.
const NEXT_AFTER: u32 = 4;
/// Why a file stays on this computer.
const NEVER: &str = "a file with this name often holds passwords or keys";

/// The branches as they were changed here, by workspace, and what was asked for.
#[derive(Debug, Default)]
pub struct Held {
    branches: BTreeMap<String, Vec<Value>>,
    /// Pull requests and pushes on their way: branch and repository, and the questions since.
    pushing: BTreeMap<(String, String), u32>,
    /// How often the changes of somebody were asked for.
    asked: BTreeMap<String, u32>,
    /// What went wrong once, so that it works the next time.
    failed: Vec<String>,
    made: u32,
}

fn refused(message: impl Into<String>) -> ApiError {
    ApiError::Status {
        status: 400,
        message: message.into(),
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn names(value: &Value) -> Vec<String> {
    let list = value.as_array().into_iter().flatten();
    list.filter_map(Value::as_str).map(String::from).collect()
}

/// Where the folder of the agent of `member` stands among those of a repository of a branch.
fn guest(place: &Value, member: &str) -> Option<usize> {
    place["guests"]
        .as_array()?
        .iter()
        .position(|one| text(one, "member") == member)
}

impl Held {
    pub const fn new() -> Self {
        Self {
            branches: BTreeMap::new(),
            pushing: BTreeMap::new(),
            asked: BTreeMap::new(),
            failed: Vec::new(),
            made: 0,
        }
    }

    /// Whether an own copy (`<repository>/mine`, `<repository>/agent`) or the folder of a member's
    /// agent (`<repository>/<member>:guest`) has nothing that was not sent since something was
    /// done here.
    fn is_same(&self, id: &str, branch: &str, whose: &str) -> bool {
        let Some((repo, whose)) = whose.split_once('/') else {
            return false;
        };
        let is_same = |place: &Value| match (whose, whose.strip_suffix(":guest")) {
            ("mine", _) => text(&place["copy"], "state") == "same",
            ("agent", _) => text(&place["agent_copy"], "state") == "same",
            (_, Some(member)) => {
                let folder = guest(place, member);
                folder.is_none_or(|ix| text(&place["guests"][ix], "state") == "same")
            }
            _ => false,
        };
        let branches = self.branches.get(id).into_iter().flatten();
        let repos = branches
            .filter(|b| text(b, "id") == branch)
            .filter_map(|b| b["repos"].as_array())
            .flatten();
        repos.into_iter().any(|r| text(r, "repo") == repo && is_same(r))
    }

    /// Puts what was changed here over the branches of the sample.
    pub fn lay_over(&self, id: &str, workspace: &mut Value) {
        if let Some(branches) = self.branches.get(id) {
            workspace["branches"] = branches.clone().into();
        }
    }

    /// A question for the workspace: what is on its way comes nearer.
    pub fn asked_again(&mut self, id: &str) {
        let Some(branches) = self.branches.get_mut(id) else {
            return;
        };
        let mut over = Vec::new();
        for ((branch, repo), asked) in &mut self.pushing {
            *asked += 1;
            if *asked < PUSHED_AFTER {
                continue;
            }
            over.push((branch.clone(), repo.clone()));
            let found = branches.iter_mut().find(|b| text(b, "id") == branch);
            let place = found.and_then(|b| {
                b["repos"]
                    .as_array_mut()?
                    .iter_mut()
                    .enumerate()
                    .find(|(_, r)| text(r, "repo") == repo)
            });
            let Some((ix, place)) = place else { continue };
            place["publishing"] = Value::Null;
            if place["pull"]["state"] == "open" {
                place["pull"]["behind"] = 0.into();
            } else if ix == 1 && !self.failed.contains(repo) {
                self.failed.push(repo.clone());
                let why = "GitHub did not take the push: the branch has commits that are not from this workspace.";
                place["publishing"] = json!({ "state": "failed", "why": why });
            } else {
                let number = 14 + ix;
                place["pull"] = json!({
                    "number": number, "state": "open", "draft": true, "mine": true, "by_name": "Bat", "behind": 0,
                    "url": format!("https://github.com/example/shop/pull/{number}"),
                });
            }
        }
        self.pushing.retain(|key, _| !over.contains(key));
    }
}

/// Reads a file of the samples by its name.
type Read<'a> = &'a dyn Fn(&str) -> Result<Value, ApiError>;

/// `GET …/diff`: what somebody changed in one repository of a branch, or in another worktree that
/// a member shows.
pub fn diff(read: Read, held: &mut Held, id: &str, query: &str) -> Result<Value, ApiError> {
    let now = crate::ui::widgets::unix_now();
    let of = |key: &str| {
        let mut pairs = url_pairs(query);
        pairs.find(|(name, _)| name == key).map(|(_, value)| value)
    };
    let mut whose = format!("{}/{}", of("repo").unwrap_or_default(), of("of").unwrap_or_default());
    let far = match of("of").unwrap_or_default().split_once(':') {
        // A folder of a member's agent: on this computer, or on another one that has the code.
        Some((member, "guest")) => {
            let workspace = read(&format!("team-workspace-{id}.json"))?;
            let mut branches = workspace["branches"].as_array().into_iter().flatten();
            let branch = branches.find(|branch| Some(text(branch, "id")) == of("branch").as_deref());
            let mut repos = branch
                .and_then(|branch| branch["repos"].as_array())
                .into_iter()
                .flatten();
            let place = repos.find(|place| Some(text(place, "repo")) == of("repo").as_deref());
            let folder = place.and_then(|place| Some(&place["guests"][guest(place, member)?]));
            folder.is_none_or(|folder| folder["on"] != workspace["me"])
        }
        _ => !["line", "mine", "agent"].contains(&of("of").unwrap_or_default().as_str()),
    };
    if let Some(name) = of("worktree") {
        let workspace = read(&format!("team-workspace-{id}.json"))?;
        let mut members = workspace["members"].as_array().into_iter().flatten();
        let member = members.find(|member| Some(text(member, "id")) == of("of").as_deref());
        let member = member.ok_or_else(|| refused("This member is not in the workspace."))?;
        let mut worktrees = member["worktrees"].as_array().into_iter().flatten();
        if !worktrees.any(|worktree| worktree["name"] == name.as_str() && worktree["open"] == true) {
            return Err(refused(format!(
                "{}'s computer does not show this.",
                text(member, "name")
            )));
        }
        whose = format!("{whose}/{name}");
    }
    let all = read(&format!("team-changes-{id}.json")).unwrap_or(Value::Null);
    let views = all[&whose].as_array().cloned().unwrap_or_default();
    let place = format!("{}/{whose}", of("branch").unwrap_or_default());
    // What was sent, or taken back, is not in the own copy any more.
    let gone = held.is_same(id, &of("branch").unwrap_or_default(), &whose);
    let asked = held.asked.entry(place).or_default();
    // Only questions for the list count: the lines belong to the list that is shown.
    if of("path").is_none() {
        *asked += 1;
    }
    let ready = |stamp: &str, review: &Value, diff: &Value| {
        let same = of("have").as_deref() == Some(stamp);
        let shown = |value: &Value| if same { Value::Null } else { value.clone() };
        json!({ "state": "ready", "why": null, "at": rfc3339(now), "stamp": stamp, "same": same,
                "review": shown(review), "diff": shown(diff) })
    };
    if far && *asked < 2 {
        return Ok(json!({ "state": "asking", "at": null, "stamp": "", "review": null, "diff": null }));
    }
    if views.is_empty() || gone {
        return Ok(ready("0-none", &json!({ "worktree": "", "files": [] }), &Value::Null));
    }
    let at = (*asked / NEXT_AFTER) as usize % views.len();
    let view = &views[at];
    match of("path") {
        None => Ok(ready(&at.to_string(), &view["review"], &Value::Null)),
        Some(path) => match view["diffs"].get(&path) {
            Some(diff) => Ok(ready(&at.to_string(), &Value::Null, diff)),
            None => Ok(ready(
                &at.to_string(),
                &Value::Null,
                &json!({ "path": path, "hunks": [] }),
            )),
        },
    }
}

/// The parts of a query, each without its `%` signs.
fn url_pairs(query: &str) -> impl Iterator<Item = (String, String)> + '_ {
    let plain = crate::ui::projects::fixtures::percent_decode;
    let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs.map(move |(key, value)| (key.to_string(), plain(value)))
}

/// `POST …/branches`, `…/branches/<id>` and what stands behind it. `workspace` is as it is now.
pub fn change(held: &mut Held, workspace: &Value, rest: &[&str], body: &Value, now: i64) -> Result<Value, ApiError> {
    let id = text(workspace, "id").to_string();
    let mut branches = workspace["branches"].as_array().cloned().unwrap_or_default();
    let with = |held: &mut Held, branches: Vec<Value>| {
        let mut workspace = workspace.clone();
        held.branches.insert(id.clone(), branches);
        held.lay_over(&id, &mut workspace);
        workspace
    };
    if workspace["role"] == "viewer" {
        return Err(refused("A viewer cannot do this."));
    }
    let repo_of = |rid: &str| {
        let repos = workspace["repos"].as_array().into_iter().flatten();
        repos
            .clone()
            .find(|repo| repo["id"] == rid)
            .cloned()
            .unwrap_or_default()
    };
    let fresh = |rid: &str, from: bool| {
        let here = !repo_of(rid)["project_id"].is_null();
        json!({
            "repo": rid, "connected": here, "line": "9e1c3a5b", "files": if from { 3 } else { 0 },
            "ahead": if from { 2 } else { 0 }, "others": [], "conflicts": [], "stuck": [],
            "pull_ready": here.then(|| json!({ "ok": true, "why": null, "base": "main" })),
        })
    };
    let [branch_id, act @ ..] = rest else {
        let name = text(body, "name").to_string();
        if name == "main" {
            return Err(refused("main is the default branch of web. Take another name."));
        }
        if branches.iter().any(|branch| branch["name"] == name) {
            return Err(refused("There is a branch with this name."));
        }
        held.made += 1;
        let new = format!("b_new{}", held.made);
        let repos: Vec<Value> = names(&body["repos"])
            .iter()
            .map(|repo| fresh(repo, body["from"][repo].is_string()))
            .collect();
        let me = json!({ "member": workspace["me"], "name": "Bat", "agent": false });
        branches.insert(
            0,
            json!({
                "id": new, "name": name, "state": "open", "made_by": me, "made_at": rfc3339(now), "at": rfc3339(now),
                "repos": repos,
            }),
        );
        return Ok(json!({ "branch": new, "workspace": with(held, branches) }));
    };
    let Some(branch) = branches.iter_mut().find(|branch| branch["id"] == *branch_id) else {
        return Err(refused("no such branch"));
    };
    let called = text(branch, "name").to_string();
    let Some(act) = act.first() else {
        if body["close"] == true {
            branch["state"] = "closed".into();
        } else if body["reopen"] == true {
            branch["state"] = "open".into();
        }
        for repo in names(&body["add"]) {
            branch["repos"].as_array_mut().expect("repos").push(fresh(&repo, false));
        }
        return Ok(with(held, branches));
    };
    if ["pull", "push"].contains(act) {
        let asked = names(&body["repos"])
            .into_iter()
            .chain(body["repo"].as_str().map(String::from));
        for rid in asked {
            held.pushing.insert((branch_id.to_string(), rid.clone()), 0);
            let repos = branch["repos"].as_array_mut().expect("repos");
            if let Some(repo) = repos.iter_mut().find(|repo| repo["repo"] == rid.as_str()) {
                repo["publishing"] = json!({ "state": "working", "why": null });
            }
        }
        return Ok(with(held, branches));
    }
    let rid = text(body, "repo").to_string();
    let named = repo_of(&rid);
    let repos = branch["repos"].as_array_mut().expect("repos");
    let Some(repo) = repos.iter_mut().find(|repo| repo["repo"] == rid.as_str()) else {
        return Err(refused("no such repository"));
    };
    let copy = if body["agent"] == true { "agent_copy" } else { "copy" };
    // The folder of a member's agent on this computer.
    let of_guest = body["whose"].as_str().and_then(|whose| whose.strip_prefix("guest:"));
    let of_guest = match of_guest {
        Some(member) => Some(guest(repo, member).ok_or_else(|| refused("This folder is not on this computer."))?),
        None => None,
    };
    let answer = match *act {
        "copy" => {
            let worktree = format!("/Users/bat/.argus/worktrees/{}/{called}", text(&named, "name"));
            let local = format!("argus/{called}");
            repo["copy"] = json!({ "worktree": worktree, "branch": local, "state": "same", "files": 0 });
            json!({ "worktree": worktree, "branch": local, "notice": null })
        }
        "remove_copy" if of_guest.is_some() => {
            let folder = &repo["guests"][of_guest.unwrap_or_default()];
            if folder["state"] == "working" {
                return Err(refused("This agent works in it now. Stop it first."));
            }
            if folder["files"].as_i64().unwrap_or(0) > 0 {
                return Err(refused("It has changes that are not sent. Send them first."));
            }
            if let Some(guests) = repo["guests"].as_array_mut() {
                guests.remove(of_guest.unwrap_or_default());
            }
            Value::Null
        }
        "send" if of_guest.is_some() => {
            let folder = &mut repo["guests"][of_guest.unwrap_or_default()];
            let count = folder["files"].as_i64().unwrap_or(0);
            (folder["state"], folder["files"]) = ("same".into(), 0.into());
            repo["ahead"] = (repo["ahead"].as_i64().unwrap_or(0) + i64::from(count > 0)).into();
            repo["files"] = (repo["files"].as_i64().unwrap_or(0) + count).into();
            json!({ "commit": (count > 0).then_some("9e1c3a5b"), "files": count, "left_out": [] })
        }
        "remove_copy" => {
            if repo[copy]["files"].as_i64().unwrap_or(0) > 0 {
                let why = "it has changes that are not sent. Send them first.";
                return Err(refused(format!("Your copy of {} stays: {why}", text(&named, "name"))));
            }
            repo[copy] = Value::Null;
            Value::Null
        }
        "send" => {
            let count = repo[copy]["files"].as_i64().unwrap_or(0);
            let first = !held.failed.contains(&"sent".to_string());
            let left = match first {
                true => json!([{ "path": ".env", "why": NEVER }]),
                false => json!([]),
            };
            if first {
                repo[copy]["stays"] = left.clone();
            }
            held.failed.push("sent".into());
            repo["ahead"] = (repo["ahead"].as_i64().unwrap_or(0) + i64::from(count > 0)).into();
            repo["files"] = (repo["files"].as_i64().unwrap_or(0) + count).into();
            (repo[copy]["state"], repo[copy]["files"]) = ("same".into(), 0.into());
            json!({ "commit": (count > 0).then_some("9e1c3a5b"), "files": count, "left_out": left })
        }
        "undo" => {
            let copy = &mut repo["agent_copy"];
            (copy["state"], copy["files"]) = ("same".into(), 0.into());
            copy["stays"] = json!([{ "path": ".env", "why": NEVER }]);
            Value::Null
        }
        "settle" => {
            let marked = repo["conflicts"][0]["files"].clone();
            let worktree = repo["copy"]["worktree"].clone();
            let once = format!("marks {rid}");
            let (state, left) = match text(body, "do") {
                "start" => ("fixing", marked.clone()),
                "done" if !held.failed.contains(&once) => {
                    held.failed.push(once);
                    ("fixing", marked.clone())
                }
                "done" => ("done", json!([])),
                _ => ("stopped", json!([])),
            };
            let copy = &mut repo["copy"];
            copy["marked"] = left.clone();
            copy["by"] = if state == "fixing" {
                "person".into()
            } else {
                Value::Null
            };
            copy["state"] = match state {
                "fixing" => "fixing",
                "done" => "same",
                _ => "conflict",
            }
            .into();
            if state == "done" {
                repo["conflicts"] = json!([]);
            }
            json!({ "state": state, "marked": left, "choose": [], "worktree": worktree })
        }
        _ => return Err(refused("no such endpoint")),
    };
    let workspace = with(held, branches);
    Ok(if answer.is_null() { workspace } else { answer })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop() -> Value {
        json!({
            "id": "w_1", "name": "shop", "role": "admin", "me": "fp_bat",
            "repos": [{"id": "r_web", "name": "web", "project_id": "p1"}, {"id": "r_api", "name": "api", "project_id": "p2"}],
            "branches": [{"id": "b_1", "name": "prices", "state": "open", "repos": [
                {"repo": "r_web", "connected": true, "ahead": 1, "files": 2,
                 "copy": {"worktree": "/c", "state": "conflict", "files": 1},
                 "conflicts": [{"member": "fp_bat", "mine": true, "files": ["a.ts"]}]},
                {"repo": "r_api", "connected": true, "ahead": 1, "files": 1},
            ]}],
        })
    }

    #[test]
    fn a_fix_goes_from_its_marks_to_its_end() {
        let mut held = Held::new();
        let mut now = shop();
        let mut step = |act: &str| {
            let body = json!({ "repo": "r_web", "do": act });
            let answer = change(&mut held, &now, &["b_1", "settle"], &body, 0).unwrap();
            held.lay_over("w_1", &mut now);
            (answer, now["branches"][0]["repos"][0]["copy"]["state"].clone())
        };
        assert_eq!(step("start").1, "fixing");
        let (first, state) = step("done");
        assert_eq!((first["marked"][0].clone(), state), ("a.ts".into(), "fixing".into()));
        assert_eq!(step("done").1, "same");
    }

    #[test]
    fn pull_requests_arrive_and_one_fails_once() {
        let mut held = Held::new();
        let body = json!({ "repos": ["r_web", "r_api"], "title": "Prices" });
        let mut now = change(&mut held, &shop(), &["b_1", "pull"], &body, 0).unwrap();
        let place = |now: &Value, ix: usize| now["branches"][0]["repos"][ix].clone();
        assert_eq!(place(&now, 0)["publishing"]["state"], "working");
        for _ in 0..PUSHED_AFTER {
            held.asked_again("w_1");
        }
        held.lay_over("w_1", &mut now);
        assert_eq!(place(&now, 0)["pull"]["state"], "open");
        assert_eq!(place(&now, 1)["publishing"]["state"], "failed");
    }

    #[test]
    fn a_worktree_of_a_member_is_shown_only_while_that_member_shows_it() {
        let all = json!({ "r_web/fp_saraa/web": [{ "review": { "worktree": "web", "files": [{ "path": "a.ts" }] } }] });
        let ask = |held: &mut Held, open: bool, name: &str| {
            let workspace = json!({ "members": [
                { "id": "fp_saraa", "name": "Saraa", "worktrees": [{ "name": "web", "repo": "r_web", "open": open }] },
            ]});
            let read = |file: &str| match file {
                "team-changes-w_1.json" => Ok(all.clone()),
                _ => Ok(workspace.clone()),
            };
            diff(&read, held, "w_1", &format!("repo=r_web&worktree={name}&of=fp_saraa"))
        };
        let mut held = Held::new();
        assert_eq!(ask(&mut held, true, "web").unwrap()["state"], "asking");
        assert_eq!(
            ask(&mut held, true, "web").unwrap()["review"]["files"][0]["path"],
            "a.ts"
        );
        // Switched off, and another folder.
        for (open, name) in [(false, "web"), (true, "api")] {
            let why = ask(&mut held, open, name).unwrap_err().to_string();
            assert!(why.contains("does not show this"), "{why}");
        }
    }

    #[test]
    fn what_was_sent_is_not_in_the_own_copy_any_more() {
        let mut held = Held::new();
        let file = json!({ "path": "a.ts", "status": "M", "additions": 1, "deletions": 0 });
        let all = json!({ "r_web/mine": [{ "review": { "worktree": "/c", "files": [file] }, "diffs": {} }] });
        let read = |_: &str| Ok(all.clone());
        let files = |held: &mut Held| {
            let answer = diff(&read, held, "w_1", "repo=r_web&branch=b_1&of=mine").unwrap();
            answer["review"]["files"].as_array().unwrap().len()
        };
        assert_eq!(files(&mut held), 1);
        change(&mut held, &shop(), &["b_1", "send"], &json!({ "repo": "r_web" }), 0).unwrap();
        assert_eq!(files(&mut held), 0);
    }

    #[test]
    fn a_viewer_changes_nothing() {
        let mut viewer = shop();
        viewer["role"] = "viewer".into();
        let answer = change(
            &mut Held::new(),
            &viewer,
            &[],
            &json!({ "name": "x", "repos": ["r_web"] }),
            0,
        );
        assert!(answer.is_err());
    }
}
