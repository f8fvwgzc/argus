//! What the samples (`ARGUS_DESKTOP_FIXTURES=1`) answer about agents of members that work on this
//! computer, called by `samples.rs`: the decision of its person, and a run that is stopped.
//!
//! Only the answers of an engine that knows it have a `core`; the others stay as they are. No
//! agent works: one that is stopped is only taken from the list, and what it changed so far stays
//! in its folder.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::samples::refused;
use crate::api::ApiError;

/// What was decided here, by workspace.
#[derive(Debug, Default)]
pub struct Held {
    open: BTreeMap<String, bool>,
    /// The runs that were stopped, by their id.
    stopped: BTreeSet<String>,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// What an engine says of a workspace nobody works in yet; `open`: what its person decided.
pub fn fresh(open: Option<bool>) -> Value {
    json!({ "open": open, "asks": [], "works": [] })
}

impl Held {
    pub const fn new() -> Self {
        Self {
            open: BTreeMap::new(),
            stopped: BTreeSet::new(),
        }
    }

    /// Keeps what a form said besides: `open` in the call that makes a workspace or adds a
    /// repository.
    pub fn keep(&mut self, id: &str, body: &Value) {
        if let Some(open) = body["open"].as_bool() {
            self.open.insert(id.to_string(), open);
        }
    }

    /// Puts what was decided here over the sample. Without a repository on this computer there is
    /// nothing to decide.
    pub fn lay_over(&self, id: &str, workspace: &mut Value) {
        if workspace.get("core").is_none() {
            return;
        }
        let repos = workspace["repos"].as_array().into_iter().flatten();
        if !repos.clone().any(|repo| repo["project_id"].is_string()) {
            workspace["core"] = Value::Null;
            return;
        }
        if workspace["core"].is_null() {
            workspace["core"] = fresh(None);
        }
        if let Some(open) = self.open.get(id) {
            let asked = workspace["core"]["asks"]
                .as_array()
                .is_some_and(|asks| !asks.is_empty());
            if let Some(needs) = workspace["needs"].as_i64().filter(|_| asked) {
                workspace["needs"] = (needs - 1).max(0).into();
            }
            workspace["core"]["open"] = (*open).into();
            workspace["core"]["asks"] = json!([]);
        }
        let closed = workspace["core"]["open"] == false;
        let works = workspace["core"]["works"].as_array().cloned().unwrap_or_default();
        let (ended, goes_on): (Vec<Value>, Vec<Value>) = works
            .into_iter()
            .partition(|work| closed || self.stopped.contains(text(work, "id")));
        workspace["core"]["works"] = goes_on.into();
        // What an agent changed until then stays in its folder.
        let branches = workspace["branches"].as_array_mut().into_iter().flatten();
        for branch in branches {
            let ended = ended.iter().filter(|work| work["branch"] == branch["id"]);
            let who: Vec<Value> = ended.map(|work| work["member"].clone()).collect();
            let repos = branch["repos"].as_array_mut().into_iter().flatten();
            for guest in repos.flat_map(|repo| repo["guests"].as_array_mut().into_iter().flatten()) {
                if guest["state"] == "working" && who.contains(&guest["member"]) {
                    let nothing = guest["files"].as_i64().unwrap_or(0) == 0;
                    guest["state"] = if nothing { "same" } else { "changed" }.into();
                }
            }
        }
    }
}

/// `POST …/core` and `…/core/stop`. `workspace`: as it is now.
pub fn change(held: &mut Held, workspace: &Value, path: &[&str], body: &Value) -> Result<(), ApiError> {
    if !matches!(text(workspace, "role"), "admin" | "participant") {
        return Err(refused(403, "A viewer cannot do this."));
    }
    if workspace["core"].is_null() {
        return Err(refused(400, "No repository of this workspace is on this computer."));
    }
    match path {
        ["core"] => {
            if !body["open"].is_boolean() {
                return Err(refused(400, "`open` must be true or false"));
            }
            held.keep(text(workspace, "id"), body);
        }
        ["core", "stop"] => {
            let id = text(body, "id");
            let mut works = workspace["core"]["works"].as_array().into_iter().flatten();
            if !works.any(|work| text(work, "id") == id) {
                return Err(refused(404, "This agent does not work here any more."));
            }
            held.stopped.insert(id.to_string());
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
            "id": "w_1", "role": "admin", "needs": 2,
            "repos": [{ "id": "r_1", "project_id": "p1" }],
            "core": { "open": null, "asks": [{ "member": "tomo", "name": "Tomo" }],
                      "works": [{ "id": "g_1", "member": "saraa", "branch": "b_1" }] },
            "branches": [{ "id": "b_1", "repos": [{ "guests": [
                { "member": "saraa", "state": "working", "files": 3 },
                { "member": "tomo", "state": "working", "files": 1 },
            ] }] }],
        })
    }

    fn after(path: &[&str], body: Value) -> Result<Value, ApiError> {
        let (mut held, mut shown) = (Held::new(), shop());
        change(&mut held, &shown, path, &body)?;
        held.lay_over("w_1", &mut shown);
        Ok(shown)
    }

    #[test]
    fn a_decision_answers_all_who_ask() {
        let shown = after(&["core"], json!({ "open": true })).unwrap();
        assert_eq!((&shown["core"]["open"], &shown["needs"]), (&json!(true), &json!(1)));
        assert_eq!(shown["core"]["asks"], json!([]));
        assert_eq!(
            shown["core"]["works"].as_array().map(Vec::len),
            Some(1),
            "who works here goes on"
        );
        let shown = after(&["core"], json!({ "open": false })).unwrap();
        assert_eq!(shown["core"]["works"], json!([]));
        assert_eq!(shown["branches"][0]["repos"][0]["guests"][0]["state"], "changed");
    }

    #[test]
    fn a_run_that_is_stopped_leaves_its_folder() {
        let shown = after(&["core", "stop"], json!({ "id": "g_1" })).unwrap();
        let guests = &shown["branches"][0]["repos"][0]["guests"];
        assert_eq!(
            (&guests[0]["state"], &guests[0]["files"]),
            (&json!("changed"), &json!(3))
        );
        assert_eq!(guests[1]["state"], "working", "the agent of another member");
        assert!(after(&["core", "stop"], json!({ "id": "g_9" })).is_err());
        assert!(after(&["core"], json!({})).is_err());
    }

    #[test]
    fn who_has_no_repository_here_has_nothing_to_decide() {
        let mut shown = shop();
        shown["repos"][0]["project_id"] = Value::Null;
        Held::new().lay_over("w_1", &mut shown);
        assert_eq!(shown["core"], Value::Null);
        assert!(change(&mut Held::new(), &shown, &["core"], &json!({ "open": true })).is_err());
        // Once one is connected there is, and the answers of an older engine stay without it.
        shown["repos"][0]["project_id"] = "p1".into();
        Held::new().lay_over("w_1", &mut shown);
        assert_eq!(shown["core"], fresh(None));
        let mut old = json!({ "id": "w_1", "repos": [{ "project_id": "p1" }] });
        Held::new().lay_over("w_1", &mut old);
        assert!(old.get("core").is_none());
    }
}
