//! The answers of the local API have the keys the app was built against: the samples in
//! `contract/` are the app's too.

use super::*;
use crate::agents::AgentRefs;
use crate::proto::AgentTold;

/// Every object of `answer` has the keys the sample has at its place, no fewer and no more.
/// `null` fits everything, and a list is compared with the first entry of the sample's.
fn compare(at: &str, sample: &Value, answer: &Value, wrong: &mut Vec<String>) {
    match (sample, answer) {
        (Value::Null, _) | (_, Value::Null) => {}
        (Value::Object(sample), Value::Object(answer)) => {
            for key in sample.keys().filter(|key| !answer.contains_key(*key)) {
                // Only what a post points to is in its `refs`: every kind has others.
                if !at.ends_with("refs") {
                    wrong.push(format!("{at}.{key} is missing"));
                }
            }
            for (key, value) in answer {
                match sample.get(key) {
                    Some(sample) => compare(&format!("{at}.{key}"), sample, value, wrong),
                    None if at.ends_with("refs") => {}
                    None => wrong.push(format!("{at}.{key} is not in the sample")),
                }
            }
        }
        (Value::Array(sample), Value::Array(answer)) => {
            for (n, value) in answer.iter().enumerate() {
                if let Some(sample) = sample.first() {
                    compare(&format!("{at}[{n}]"), sample, value, wrong);
                }
            }
        }
        (Value::Number(_), Value::Number(_)) | (Value::String(_), Value::String(_)) => {}
        (Value::Bool(_), Value::Bool(_)) => {}
        _ => wrong.push(format!("{at} is of another type")),
    }
}

/// The sample's keys are in the answer. More are allowed on top: they were there before.
fn has_all(name: &str, answer: &Value) {
    let text = match name {
        "status" => include_str!("contract/status.json"),
        "team" => include_str!("contract/team.json"),
        "workspace" => include_str!("contract/workspace.json"),
        _ => include_str!("contract/channel.json"),
    };
    let sample: Value = serde_json::from_str(text).unwrap();
    let mut wrong = Vec::new();
    compare(name, &sample, answer, &mut wrong);
    // What the answers had before is not in every sample.
    let top = |line: &String| line.matches('.').count() == 1 && line.ends_with("not in the sample");
    let earlier = ["].left", "].removed", "].closed"].map(|key| format!("{key} is not in the sample"));
    let before = |line: &String| earlier.iter().any(|end| line.ends_with(end.as_str()));
    wrong.retain(|line| !top(line) && !before(line) && !line.contains("joins["));
    assert!(wrong.is_empty(), "{wrong:#?}\n{answer:#}");
}

#[test]
fn the_answers_have_the_keys_of_the_samples() {
    let (bat, saraa, id, ..) = pair();
    let path = format!("team/workspaces/{id}");
    let api = bat.second_project("p_api", "pay-demo", None);
    bat.post(&format!("{path}/repos"), json!({ "project_id": "p_api" }))
        .unwrap();
    wait("Saraa knows it", || {
        saraa.workspace(&id)["repos"].as_array().unwrap().len() == 2
    });
    saraa.second_project("p_mine", "my-pay", Some(&api));
    let running = Running {
        issue: 12,
        agent: Agent::Codex,
        task: 2,
        of: 5,
    };
    saraa.works_on("feat-x", &["cart.rs"], vec![running]);
    bat.works_on("main", &["cart.rs"], Vec::new());
    saraa.team.agent_told(
        &id,
        AgentTold {
            level: "changes".to_string(),
            by: Some("claude".to_string()),
            state: "limit".to_string(),
            until: Some(1_798_608_000),
            ..AgentTold::default()
        },
    );
    bat.post(&format!("{path}/agents"), json!({ "paused": true })).unwrap();
    bat.post(
        &format!("{path}/invite"),
        json!({ "uses": 5, "minutes": 60, "admit": "viewer" }),
    )
    .unwrap();
    let asked = saraa.say(&id, "@mac-of-bat and @mac-of-bat-agent: where is the total?");
    wait("the post arrives", || bat.texts(&id).len() == 3);
    let refs = AgentRefs {
        re: vec![asked["post"]["id"].as_str().unwrap().to_string()],
        ..AgentRefs::default()
    };
    bat.team
        .agent_post(&*bat.daemon, &id, "codex", "In `cart.rs:1`.", refs)
        .unwrap();
    wait("everything is there", || {
        let mine = saraa.workspace(&id);
        let theirs = bat.workspace(&id);
        mine["repos"][1]["candidates"] != json!([])
            && theirs["overlaps"] != json!([])
            && !bat.member(&theirs, &saraa)["agent"].is_null()
            && bat.member(&theirs, &saraa)["running"] != json!([])
    });
    for computer in [&bat, &saraa] {
        has_all("workspace", &computer.workspace(&id));
        has_all("team", &computer.get("team"));
        has_all("channel", &computer.get(&format!("{path}/channel?after=0")));
        let mut status = computer.team.status();
        // Its keys are workspaces.
        assert!(status["named"]
            .as_object()
            .is_some_and(|named| named.values().all(Value::is_i64)));
        status["named"] = Value::Null;
        has_all("status", &status);
    }
    let team = bat.get("team");
    assert_eq!(team["workspaces"][0]["free"], 10);
    // The user's own name on this computer is offered: without one its account's.
    assert!(!team["suggested_name"].as_str().unwrap().is_empty());
}

#[test]
fn the_comparison_finds_a_key_that_is_missing_or_new_or_of_another_type() {
    let sample = json!({ "a": [{ "b": 1, "c": null }], "d": { "e": "x" } });
    let find = |answer: Value| {
        let mut wrong = Vec::new();
        compare("x", &sample, &answer, &mut wrong);
        wrong
    };
    assert!(find(json!({ "a": [], "d": { "e": "y" } })).is_empty());
    assert_eq!(find(json!({ "a": [{ "b": 1 }], "d": null })), ["x.a[0].c is missing"]);
    assert_eq!(
        find(json!({ "a": [{ "b": "1", "c": 2 }], "d": null })),
        ["x.a[0].b is of another type"]
    );
    assert_eq!(
        find(json!({ "a": [], "d": { "e": "y", "f": 1 } })),
        ["x.d.f is not in the sample"]
    );
}

#[test]
fn an_open_invite_is_shown_again_and_counts_who_came() {
    let (bat, root, id) = admin();
    let path = format!("team/workspaces/{id}/invite");
    assert_eq!(
        bat.refused(&path, json!({ "show": true })),
        "There is no open invite. Make a new one."
    );
    let made = invites(&bat, &id, json!({ "uses": 3, "minutes": 60, "admit": "participant" }));
    let shown = bat.post(&path, json!({ "show": true })).unwrap();
    assert_eq!((&shown["link"], &shown["code"]), (&made["link"], &made["code"]));
    assert_eq!(shown["expires_at"], made["expires_at"]);
    let open = |key: &str| bat.workspace(&id)["invite"][key].clone();
    assert_eq!(
        (open("uses"), open("uses_left"), open("used")),
        (json!(3), json!(3), json!(0))
    );
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&root);
    let answer = pastes(&tomo, &made, "Tomo", PROJECT);
    assert!(answer["join"].is_object(), "{answer}");
    both_are_there(&bat, &tomo, &id);
    assert_eq!((open("uses_left"), open("used")), (json!(2), json!(1)));
    // It is the admin's alone.
    let refused = tomo.refused(&path, json!({ "show": true }));
    assert_eq!(refused, "Only the admin of the workspace can do this.");
    // The link still works for the next one after it was shown.
    let saraa = Computer::on("Saraa");
    saraa.clone_of(&root);
    let shown = bat.post(&path, json!({ "show": true })).unwrap();
    pastes(&saraa, &shown, "Saraa", PROJECT);
    both_are_there(&bat, &saraa, &id);
    assert_eq!(open("used"), 2);
    // Who picked the wrong project goes by itself: its place in the invite is free again.
    let dorj = Computer::on("Dorj");
    dorj.second_project("p_other", "other", None);
    let answer = pastes(&dorj, &shown, "Dorj", "p_other");
    let state = || join_now(&dorj, &answer)["state"].clone();
    wait("it is the wrong project", || state() == "failed");
    wait("the place is free again", || open("used") == 2 && open("open") == true);
    assert_eq!(bat.workspace(&id)["members"].as_array().unwrap().len(), 3);
}
