//! The answers of the contract, as files: the engine's own tests check that it sends exactly
//! these keys, and here every one of them must reach a field.

use super::*;
use crate::api::models::from_value;
use crate::api::team::{Channel, TeamLink, TeamStatus};

fn sample(name: &str) -> Value {
    let path = format!("{}/fixtures/contract/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The keys of `sent` that do not come back with the same value once it was read: each would be
/// something the engine says and the app does not hear.
fn lost(sent: &Value, read: &Value, at: &str, found: &mut Vec<String>) {
    match (sent, read) {
        (Value::Object(sent), Value::Object(read)) => {
            for (key, value) in sent {
                let at = format!("{at}.{key}");
                match read.get(key) {
                    Some(there) => lost(value, there, &at, found),
                    None => found.push(at),
                }
            }
        }
        (Value::Array(sent), Value::Array(read)) if sent.len() == read.len() => {
            for (place, (sent, read)) in sent.iter().zip(read).enumerate() {
                lost(sent, read, &format!("{at}[{place}]"), found);
            }
        }
        (sent, read) if sent == read => {}
        // An empty review of the sample stands for one: its keys have tests of their own.
        (Value::Object(sent), Value::Null) if sent.is_empty() => {}
        _ => found.push(at.to_string()),
    }
}

fn whole<T: serde::de::DeserializeOwned + serde::Serialize + Default>(name: &str) -> T {
    let sent = sample(name);
    let read: T = from_value(&sent);
    let mut found = Vec::new();
    lost(&sent, &serde_json::to_value(&read).unwrap(), name, &mut found);
    assert!(found.is_empty(), "not read: {found:#?}");
    read
}

#[test]
fn every_key_of_the_contract_reaches_a_field() {
    whole::<TeamStatus>("status");
    whole::<TeamLink>("team");
    whole::<Workspace>("workspace");
    whole::<Channel>("channel");
    whole::<Turns>("turns");
    whole::<Changes>("diff");
}

/// A workspace with every key about agents that work at a member, as the contract has them.
fn guests() -> Value {
    json!({
        "id": "w_1",
        "needs": 1,
        "core": {
            "open": null,
            "runs": false,
            "asks": [{ "member": "d09b", "name": "Tomo" }],
            "works": [{ "id": "k_1", "member": "d09b", "name": "Tomo", "agent": "tomo-agent", "branch": "b_1",
                        "repos": ["r_web"], "since": "2026-12-31T10:00:00Z", "files": 3, "write": true,
                        "command": "npm test" }],
        },
        "repos": [
            { "id": "r_web", "name": "web", "elsewhere": null },
            { "id": "r_api", "name": "api", "elsewhere": { "member": "81c4", "name": "Saraa", "state": "open" } },
        ],
        "branches": [{ "id": "b_1", "name": "fix-login", "repos": [{ "repo": "r_web", "guests": [
            { "member": "d09b", "name": "Tomo", "agent": "tomo-agent", "on": "5a11", "on_name": "Bat",
              "state": "working", "files": 3, "worktree": "/Users/bat/.argus/worktrees/web-1/fix-login-tomo-agent" },
        ] }] }],
        "lost": { "since": "2026-12-31T10:00:00Z", "looks_for": [{ "name": "Saraa", "address": "192.168.1.20" }],
                  "admin": false },
    })
}

#[test]
fn every_key_about_agents_at_a_member_reaches_a_field() {
    let sent = guests();
    let read: Workspace = from_value(&sent);
    let mut found = Vec::new();
    lost(&sent, &serde_json::to_value(&read).unwrap(), "workspace", &mut found);
    assert!(found.is_empty(), "not read: {found:#?}");
    let core = read.core.as_ref().unwrap();
    assert_eq!((core.open, core.asks[0].name.as_str()), (None, "Tomo"), "not decided");
    assert_eq!((core.works[0].files, core.works[0].branch.as_deref()), (3, Some("b_1")));
    assert_eq!(
        (core.runs, core.works[0].command.as_deref()),
        (Some(false), Some("npm test"))
    );
    assert_eq!(read.repos[0].elsewhere, None);
    assert_eq!(read.repos[1].elsewhere.as_ref().unwrap().state, elsewhere::OPEN);
    let decided: Workspace = from_value(&json!({ "core": { "open": false, "asks": [], "works": [] } }));
    assert_eq!(
        decided.core.unwrap().open,
        Some(false),
        "a no is not the same as no answer"
    );
}

#[test]
fn an_engine_that_knows_no_agents_at_a_member_says_nothing_of_them() {
    fn without(value: &mut Value, keys: &[&str]) {
        match value {
            Value::Object(all) => {
                all.retain(|key, _| !keys.contains(&key.as_str()));
                all.values_mut().for_each(|value| without(value, keys));
            }
            Value::Array(all) => all.iter_mut().for_each(|value| without(value, keys)),
            _ => {}
        }
    }
    let mut before = sample("workspace");
    without(&mut before, &["core", "lost", "elsewhere", "guests"]);
    let read: Workspace = from_value(&before);
    assert!(read.core.is_none() && read.lost.is_none());
    assert!(read.repos.iter().all(|repo| repo.elsewhere.is_none()));
    let mut repos = read.branches.iter().flat_map(|branch| &branch.repos);
    assert!(repos.all(|repo| repo.guests.is_empty()));
}

#[test]
fn the_calls_about_agents_at_a_member_follow_the_contract() {
    assert_eq!(core_path("w_1"), "team/workspaces/w_1/core");
    assert_eq!(core_stop_path("w_1"), "team/workspaces/w_1/core/stop");
    assert_eq!(core_body(false), json!({ "open": false }));
    assert_eq!(core_runs_body(true), json!({ "runs": true }));
    assert_eq!(core_stop_body("k_1"), json!({ "id": "k_1" }));
    assert_eq!(
        repo_body("r_1", &Whose::Guest("d09b".into())),
        json!({ "repo": "r_1", "whose": "guest:d09b" })
    );
    assert_eq!(
        add_repo_body("p1", None, Some(true)),
        json!({ "project_id": "p1", "open": true })
    );
}

#[test]
fn a_workspace_says_who_works_on_what_and_what_waits() {
    let workspace: Workspace = from_value(&sample("workspace"));
    let branch = workspace.open_branches().next().unwrap();
    assert_eq!((branch.name.as_str(), branch.made_by.agent), ("fix-login", true));
    assert!(branch.waits_for_me());
    let repo = branch.repo("r_web").unwrap();
    assert_eq!(repo.copy.as_ref().unwrap().state, copy::CHANGED);
    // Beside the files that wait to be sent: one that never is.
    assert_eq!(repo.copy.as_ref().unwrap().stays[0].path, ".env");
    assert_eq!(repo.agent_copy.as_ref().unwrap().state, copy::WORKING);
    assert_eq!(repo.pull.as_ref().unwrap().number, 12);
    assert_eq!(repo.pull_ready.as_ref().unwrap().base.as_deref(), Some("main"));
    assert!(repo.publishing.is_none());
    let trouble = repo.trouble.as_deref().unwrap();
    assert!(trouble.starts_with("Git cannot bring this branch up to date here"));
    assert!(!workspace.repos[0].looking);
    // A repository that was removed has its name at the copy that is still in it.
    let mut removed = workspace.clone();
    removed.repos.clear();
    assert_eq!(removed.repo_name("r_web"), "r_web");
    removed.branches[0].repos[0].name = Some("web".into());
    assert_eq!(removed.repo_name("r_web"), "web");
    assert_eq!(
        workspace.repo_names(&["r_api".into(), "r_gone".into()]),
        ["api", "r_gone"]
    );
    let agent = workspace.agent.as_ref().unwrap();
    assert!(agent.is_on() && agent.changes_code());
    assert_eq!(agent.turn.as_ref().unwrap().asked_by[0].name, "Saraa");
    assert_eq!(agent.waiting[0].code, "next");
    assert_eq!(workspace.agents_paused.as_ref().unwrap().name, "Saraa");
    let member = &workspace.members[0];
    assert_eq!(
        (member.handle.as_str(), member.version, member.takes_part),
        ("saraa", 2, true)
    );
    assert!(member.agent.as_ref().unwrap().changes_code());
}

#[test]
fn an_engine_before_this_one_is_read_and_says_nothing_of_branches_and_agents() {
    let link: TeamLink = from_value(&json!({ "on": true, "workspaces": [{ "id": "w_1", "project_id": "p1" }] }));
    assert!(link.is_older() && link.workspaces[0].repos.is_empty() && link.workspaces[0].free.is_none());
    let now: TeamLink = from_value(&sample("team"));
    assert!(!now.is_older());
    assert_eq!((now.workspaces[0].connected(), now.workspaces[0].repos.len()), (1, 2));
    let workspace: Workspace = from_value(&json!({ "id": "w_1", "members": [{ "id": "a", "name": "Bat" }] }));
    assert!(workspace.branches.is_empty() && workspace.agent.is_none() && workspace.agents_paused.is_none());
    assert_eq!(
        (workspace.members[0].version, workspace.members[0].agent.is_none()),
        (0, true)
    );
}

#[test]
fn words_this_version_does_not_know_stay_texts() {
    let workspace: Workspace = from_value(&json!({
        "branches": [{ "id": "b_1", "name": "x", "state": "resting", "repos": [{ "repo": "r_1",
            "copy": { "state": "dreaming" }, "pull": { "number": 3, "state": "queued" } }] }],
        "agent": { "level": "everything", "state": "humming" },
        "members": [{ "id": "a", "agent": { "level": "everything", "state": "humming" } }],
    }));
    let branch = &workspace.branches[0];
    assert!(branch.is_open(), "only a branch that is said to be closed is closed");
    assert_eq!(branch.repos[0].copy.as_ref().unwrap().state, "dreaming");
    // A level nobody knows here may be anything: it is not said to change code.
    let agent = workspace.members[0].agent.as_ref().unwrap();
    assert!(agent.is_on() && !agent.changes_code());
    let mine = workspace.agent.as_ref().unwrap();
    assert!(!mine.is_on(), "the owner did not choose yet");
}

#[test]
fn paths_follow_the_contract() {
    assert_eq!(repos_path("w_1"), "team/workspaces/w_1/repos");
    assert_eq!(repo_path("w_1", "r_1"), "team/workspaces/w_1/repos/r_1");
    assert_eq!(branches_path("w_1"), "team/workspaces/w_1/branches");
    assert_eq!(branch_path("w_1", "b_1"), "team/workspaces/w_1/branches/b_1");
    assert_eq!(
        branch_step_path("w_1", "b_1", "settle"),
        "team/workspaces/w_1/branches/b_1/settle"
    );
    assert_eq!(agent_path("w_1"), "team/workspaces/w_1/agent");
    assert_eq!(agent_stop_path("w_1"), "team/workspaces/w_1/agent/stop");
    assert_eq!(agent_go_path("w_1"), "team/workspaces/w_1/agent/go");
    assert_eq!(agents_path("w_1"), "team/workspaces/w_1/agents");
    assert_eq!(turns_path("w_1"), "team/workspaces/w_1/agent/turns");
    assert_eq!(turn_path("w_1", "t/1"), "team/workspaces/w_1/agent/turns/t%2F1");
    let branch = Where::Branch("b_1".into());
    assert_eq!(
        diff_path("w_1", "r_1", &branch, &Of::Together, None, None),
        "team/workspaces/w_1/diff?repo=r_1&branch=b_1&of=line"
    );
    let path = diff_path(
        "w_1",
        "r_1",
        &branch,
        &Of::AgentOf("ab12".into()),
        Some("src/a b.rs"),
        Some("9f3c"),
    );
    assert!(path.starts_with("team/workspaces/w_1/diff?repo=r_1&branch=b_1&of=ab12"));
    assert!(path.ends_with("&path=src%2Fa%20b.rs&have=9f3c"), "{path}");
    // Another worktree of a member stands in the place of the branch.
    let worktree = Where::Worktree("web 2".into());
    assert_eq!(
        diff_path("w_1", "r_1", &worktree, &Of::Member("ab12".into()), None, None),
        "team/workspaces/w_1/diff?repo=r_1&worktree=web%202&of=ab12"
    );
}

#[test]
fn whose_changes_are_read_is_named_and_read_back() {
    let all = [
        Of::Together,
        Of::Mine,
        Of::MyAgent,
        Of::Member("ab12".into()),
        Of::AgentOf("ab12".into()),
    ];
    let keys: Vec<String> = all.iter().map(Of::key).collect();
    assert_eq!(keys, ["line", "mine", "agent", "ab12", "ab12:agent"]);
    for of in all {
        assert_eq!(Of::from_key(&of.key()), of);
    }
    assert_eq!(Of::who("ab12", true, true), Of::MyAgent);
    assert_eq!(Of::who("ab12", false, true), Of::AgentOf("ab12".into()));
}

#[test]
fn bodies_follow_the_contract() {
    assert_eq!(add_repo_body("p1", None, None), json!({ "project_id": "p1" }));
    assert_eq!(
        add_repo_body("p1", Some("web"), None),
        json!({ "project_id": "p1", "name": "web" })
    );
    assert_eq!(connect_body(Some("p1")), json!({ "project_id": "p1" }));
    assert_eq!(connect_body(None), json!({ "project_id": null }));
    let repos = ["r_1".to_string()];
    assert_eq!(
        new_branch_body("fix-login", &repos, &BTreeMap::new()),
        json!({ "name": "fix-login", "repos": ["r_1"] })
    );
    let from = BTreeMap::from([("r_1".to_string(), "feat/x".to_string())]);
    assert_eq!(
        new_branch_body("fix-login", &repos, &from),
        json!({ "name": "fix-login", "repos": ["r_1"], "from": { "r_1": "feat/x" } })
    );
    assert_eq!(repo_body("r_1", &Whose::Mine), json!({ "repo": "r_1" }));
    assert_eq!(
        repo_body("r_1", &Whose::MyAgent),
        json!({ "repo": "r_1", "agent": true })
    );
    assert_eq!(settle_body("r_1", "done", &[]), json!({ "repo": "r_1", "do": "done" }));
    assert_eq!(
        settle_body("r_1", "done", &["a.png".into()]),
        json!({ "repo": "r_1", "do": "done", "chosen": ["a.png"] })
    );
    assert_eq!(
        pull_body(&repos, "Fix the login page", "", true),
        json!({ "repos": ["r_1"], "title": "Fix the login page", "body": "", "draft": true })
    );
    assert_eq!(answer_now_body("p_1"), json!({ "post": "p_1" }));
    assert_eq!(drop_post_body("p_1"), json!({ "drop": "p_1" }));
    assert_eq!(pause_body(true), json!({ "paused": true }));
}

#[test]
fn a_change_of_the_agent_names_only_what_it_changes() {
    assert_eq!(AgentPatch::default().body(), json!({}));
    assert_eq!(AgentPatch::level(level::ANSWERS).body(), json!({ "level": "answers" }));
    let as_settings = AgentPatch {
        pick: Some(None),
        ..Default::default()
    };
    assert_eq!(
        as_settings.body(),
        json!({ "use": null }),
        "none is a choice of its own"
    );
    let all = AgentPatch {
        level: Some(level::PULLS.into()),
        pick: Some(Some(Use {
            provider: "claude".into(),
            ..Default::default()
        })),
        per_hour: Some(5),
        per_day: Some(20),
        draft: Some(false),
    };
    assert_eq!(
        all.body(),
        json!({ "level": "pulls", "use": { "provider": "claude", "model": "", "effort": "" },
                "per_hour": 5, "per_day": 20, "draft": false })
    );
}
