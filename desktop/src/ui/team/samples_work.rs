//! What the samples (`ARGUS_DESKTOP_FIXTURES=1`) answer about the repositories and the agents of
//! a workspace, called by `samples.rs`; the branches are in `branches/samples.rs`.
//!
//! What is changed is kept in memory ([`Held`]) until the app quits: a repository that is added,
//! connected, renamed or removed, what the own agent may do, a post that waits and is answered or
//! dropped, and the pause for everybody. No agent runs: a post that is answered now is only
//! taken from the list. The last runs come from `team-turns-<workspace>.json`.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::samples::{Read, file_name, read_moved, refused};
use crate::api::ApiError;
use crate::api::team::rfc3339;

/// The key of what the members are told of the own agent.
const TOLD: &str = "told";

/// The parts of a workspace as they were changed here: by workspace, by the key of the answer.
#[derive(Debug, Default)]
pub struct Held(BTreeMap<String, BTreeMap<&'static str, Value>>);

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

impl Held {
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Puts what was changed here over the sample.
    pub fn lay_over(&self, id: &str, workspace: &mut Value) {
        for (key, value) in self.0.get(id).into_iter().flatten() {
            if *key != TOLD {
                workspace[*key] = value.clone();
                continue;
            }
            // What the others are told of the own agent stands beside the own name.
            let mut members = workspace["members"].as_array_mut().into_iter().flatten();
            if let Some(me) = members.find(|member| member["me"] == true) {
                me["agent"] = value.clone();
            }
        }
    }

    fn keep(&mut self, id: &str, key: &'static str, value: Value) {
        self.0.entry(id.to_string()).or_default().insert(key, value);
    }
}

/// `GET …/agent/turns`, and the steps of one of them.
pub fn turns(read: Read, id: &str, turn: Option<&str>, now: i64) -> Result<Value, ApiError> {
    let turns = read_moved(read, &file_name("turns", id), now).unwrap_or_else(|_| json!({ "turns": [] }));
    let Some(turn) = turn else { return Ok(turns) };
    let mut all = turns["turns"].as_array().into_iter().flatten();
    let found = all.find(|t| text(t, "id") == turn).cloned();
    let found = found.ok_or_else(|| refused(404, "no such run"))?;
    Ok(json!({ "turn": found, "items": [] }))
}

/// What the members are told of the own agent.
fn told(workspace: &Value, agent: &Value) -> Value {
    let mut members = workspace["members"].as_array().into_iter().flatten();
    let me = members.find(|member| member["me"] == true).cloned().unwrap_or_default();
    let handle = format!("{}-agent", text(&me, "name").to_lowercase());
    json!({
        "handle": handle, "by": agent["program"].as_str().unwrap_or("codex"),
        "level": agent["level"], "state": agent["state"], "branch": agent["turn"]["branch"],
    })
}

/// `POST …/repos…`, `…/agent…` and `…/agents`. `workspace`: as it is now; `names`: the projects of
/// this computer with their names.
pub fn change(
    held: &mut Held,
    workspace: &Value,
    path: &[&str],
    body: &Value,
    names: &dyn Fn(&str) -> Option<String>,
    now: i64,
) -> Result<(), ApiError> {
    let id = text(workspace, "id").to_string();
    if !matches!(text(workspace, "role"), "admin" | "participant") {
        return Err(refused(403, "A viewer cannot do this."));
    }
    match path {
        ["repos"] => {
            let project = text(body, "project_id");
            let mut repos = workspace["repos"].as_array().cloned().unwrap_or_default();
            if repos.iter().any(|repo| repo["project_id"] == project) {
                return Err(refused(400, "This repository is in the workspace already."));
            }
            let name = body["name"].as_str().map(str::to_string).or_else(|| names(project));
            let name = name.ok_or_else(|| refused(400, "There is no such project on this computer."))?;
            let rid = format!("r_new{}", repos.len());
            repos.push(json!({
                "id": rid, "name": name, "kind": "", "first": false, "project_id": project,
                "path": format!("/Users/dev/src/{name}"), "candidates": [], "here": [workspace["me"]],
                "can_remove": true,
            }));
            held.keep(&id, "repos", repos.into());
        }
        ["repos", rid] => {
            let mut repos = workspace["repos"].as_array().cloned().unwrap_or_default();
            let Some(at) = repos.iter().position(|repo| text(repo, "id") == *rid) else {
                return Err(refused(404, "no such repository"));
            };
            if body["remove"] == true {
                if repos[at]["can_remove"] != true {
                    return Err(refused(
                        403,
                        "Only the admin or the member who added it removes a repository.",
                    ));
                }
                repos.remove(at);
            } else if let Some(name) = body["name"].as_str() {
                if repos.iter().any(|repo| text(repo, "name").eq_ignore_ascii_case(name)) {
                    return Err(refused(400, "Another repository of this workspace has this name."));
                }
                repos[at]["name"] = name.into();
            } else {
                let me = workspace["me"].clone();
                let here = repos[at]["here"].as_array().cloned().unwrap_or_default();
                let others: Vec<Value> = here.into_iter().filter(|member| *member != me).collect();
                repos[at]["project_id"] = body["project_id"].clone();
                match body["project_id"].as_str() {
                    Some(project) => {
                        let name = names(project).unwrap_or_else(|| "repository".into());
                        repos[at]["path"] = format!("/Users/dev/src/{name}").into();
                        repos[at]["here"] = others.into_iter().chain([me]).collect();
                        repos[at]["candidates"] = json!([]);
                        // What is here is worked on here.
                        if repos[at].get("elsewhere").is_some() {
                            repos[at]["elsewhere"] = Value::Null;
                        }
                    }
                    None => {
                        repos[at]["path"] = Value::Null;
                        repos[at]["here"] = others.into();
                    }
                }
            }
            held.keep(&id, "repos", repos.into());
        }
        ["agents"] => {
            let paused = match body["paused"].as_bool() {
                Some(true) => {
                    let mut members = workspace["members"].as_array().into_iter().flatten();
                    let name = members.find(|member| member["me"] == true).map(|me| me["name"].clone());
                    json!({ "by": workspace["me"], "name": name, "at": rfc3339(now) })
                }
                Some(false) => Value::Null,
                None => return Err(refused(400, "`paused` must be true or false")),
            };
            held.keep(&id, "agents_paused", paused);
        }
        ["agent", rest @ ..] => {
            let mut agent = workspace["agent"].clone();
            match rest {
                [] => {
                    for key in ["use", "per_hour", "per_day", "draft"] {
                        if let Some(value) = body.get(key) {
                            agent[key] = value.clone();
                        }
                    }
                    if let Some(level) = body["level"].as_str() {
                        agent["level"] = level.into();
                        agent["chosen"] = true.into();
                        agent["state"] = if level == "off" { "off" } else { "ready" }.into();
                    }
                }
                ["stop"] => {
                    agent["turn"] = Value::Null;
                    agent["state"] = "ready".into();
                }
                ["go"] => {
                    let post = body["post"].as_str().or(body["drop"].as_str()).unwrap_or_default();
                    let waiting = agent["waiting"].as_array().cloned().unwrap_or_default();
                    let left: Vec<Value> = waiting.into_iter().filter(|w| text(w, "post") != post).collect();
                    agent["waiting"] = left.into();
                }
                _ => return Err(refused(400, "no such endpoint")),
            }
            held.keep(&id, TOLD, told(workspace, &agent));
            held.keep(&id, "agent", agent);
        }
        _ => return Err(refused(400, "no such endpoint")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop() -> Value {
        json!({
            "id": "w_1", "role": "participant", "me": "bat",
            "members": [{ "id": "bat", "name": "Bat", "me": true, "agent": null }],
            "repos": [{ "id": "r_1", "name": "web", "project_id": null, "here": [], "can_remove": false,
                        "candidates": [{ "project_id": "p1" }] }],
            "agent": { "chosen": false, "level": "off", "state": "off", "waiting": [{ "post": "p_1" }] },
        })
    }

    /// The workspace after some changes, each with its path and its body.
    fn after(steps: &[(&[&str], Value)]) -> Result<Value, ApiError> {
        let (mut held, mut shown) = (Held::new(), shop());
        for (path, body) in steps {
            change(
                &mut held,
                &shown,
                path,
                body,
                &|project| Some(format!("name of {project}")),
                0,
            )?;
            held.lay_over("w_1", &mut shown);
        }
        Ok(shown)
    }

    #[test]
    fn what_is_changed_shows_in_the_next_answer() {
        let shown = after(&[
            (&["repos", "r_1"], json!({ "project_id": "p1" })),
            (&["repos"], json!({ "project_id": "p2" })),
            (&["agent"], json!({ "level": "changes" })),
            (&["agent", "go"], json!({ "drop": "p_1" })),
            (&["agents"], json!({ "paused": true })),
        ])
        .unwrap();
        assert_eq!(shown["repos"][0]["project_id"], "p1");
        assert_eq!(shown["repos"][0]["here"], json!(["bat"]));
        assert_eq!(shown["repos"][1]["name"], "name of p2");
        assert_eq!(
            (&shown["agent"]["chosen"], &shown["agent"]["state"]),
            (&json!(true), &json!("ready"))
        );
        assert_eq!(shown["agent"]["waiting"], json!([]));
        assert_eq!(shown["members"][0]["agent"]["handle"], "bat-agent");
        assert_eq!(shown["agents_paused"]["name"], "Bat");
    }

    #[test]
    fn what_the_engine_refuses_is_refused_here_too() {
        for (path, body) in [
            (&["repos", "r_1"] as &[&str], json!({ "remove": true })),
            (&["repos", "r_9"], json!({ "name": "x" })),
            (&["repos", "r_1"], json!({ "name": "Web" })),
            (&["agents"], json!({})),
            (&["agent", "sleep"], json!({})),
        ] {
            assert!(after(&[(path, body)]).is_err(), "{path:?}");
        }
        let mut viewer = shop();
        viewer["role"] = "viewer".into();
        let refused = change(
            &mut Held::new(),
            &viewer,
            &["agents"],
            &json!({ "paused": true }),
            &|_| None,
            0,
        );
        assert!(refused.is_err());
    }
}
