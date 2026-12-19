//! The conversation after a review, what the user does with its findings, and
//! what a restart leaves.

use super::support::*;
use super::*;

fn reviewed() -> Vec<Turn> {
    vec![
        turn(reads()),
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
    ]
}

#[test]
fn the_chat_goes_on_after_the_review_and_after_a_restart() {
    let repo = change();
    let mut script = reviewed();
    script.extend([
        turn(vec![call("read_file", json!({ "path": "src/api.rs" }))]),
        turn(vec![say("`show` at src/api.rs:2 calls it without a guard.")]),
    ]);
    let mut lab = Setup::of(repo.path()).lab(script);
    let id = lab.start(branches());
    let last = lab.settled(&id)["items"].as_array().unwrap().len();
    let message = format!("reviews/{id}/message");
    assert_eq!(
        lab.post(&message, json!({ "text": "Who calls it?" }))["state"],
        "running"
    );
    let seen = lab.settled(&id);
    assert_eq!(
        (&seen["review"]["state"], &seen["review"]["verdict"]),
        (&json!("idle"), &json!("request_changes"))
    );
    assert!(rows(&seen, "assistant")[0]["text"]
        .as_str()
        .unwrap()
        .contains("without a guard"));
    // Only what is new is sent to a caller that knows the rest.
    let new = lab.get(&format!("reviews/{id}?after={last}"));
    let kinds: Vec<&str> = new["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["user", "tool", "assistant"]);

    lab.restart();
    assert_eq!(lab.get(&format!("reviews/{id}")), seen, "the same from the database");
    // The finding turns out wrong, and the verdict changes with it.
    lab.provider.add(vec![
        turn(vec![call(
            "update_finding",
            json!({ "id": "f1", "action": "withdraw", "reason": "callers check" }),
        )]),
        turn(vec![finish("approve"), say("Withdrawn.")]),
        turn(vec![say("The verdict is approve now.")]),
    ]);
    lab.post(&message, json!({ "text": "The callers check it." }));
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["verdict"], "approve", "{seen:#}");
    assert_eq!(seen["review"]["findings"][0]["state"], "dismissed");
    let reason = seen["review"]["findings"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("agent") && reason.contains("callers check"));
    // Before and after the restart it is one conversation for the cache.
    for pair in lab.provider.got().windows(2) {
        assert!(pair[1].body.starts_with(pair[0].body.strip_suffix("]}").unwrap()));
    }
}

#[test]
fn a_message_during_a_review_joins_its_next_step() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    setup.graph = Box::new(move |_, tool, _| {
        if tool == "search_symbols" {
            let _ = gate.lock().unwrap().recv();
        }
        Ok("# Symbols".to_string())
    });
    let mut script = vec![turn(vec![call("search_symbols", json!({ "query": "total" }))])];
    script.extend(reviewed());
    let lab = setup.lab(script);
    let id = lab.start(branches());
    lab.wait(&id, |v| !rows(v, "tool").is_empty());
    lab.post(
        &format!("reviews/{id}/message"),
        json!({ "text": "Look at empty lists." }),
    );
    open.send(()).unwrap();
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    let second = lab.provider.got()[1].json();
    let last = second["input"].as_array().unwrap().last().unwrap();
    assert_eq!(last["content"][0]["text"], "Look at empty lists.");
    assert_eq!(rows(&seen, "user").len(), 1);
}

#[test]
fn a_dismissal_is_kept_as_a_convention_and_told_to_the_agent() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    let root = setup.projects[0].root.clone();
    setup.roots = vec![root.clone()];
    setup.graph = Box::new(|_, tool, args| {
        assert_eq!(tool, "recall_memory");
        assert!(args["query"].as_str().unwrap().contains("src/pay.rs"), "{args}");
        Ok("[convention] amounts are in cents".to_string())
    });
    let lab = setup.lab(reviewed());
    let id = lab.start(branches());
    lab.settled(&id);
    let first = lab.provider.got()[0].json()["input"][0]["content"][0]["text"].to_string();
    assert!(
        first.contains("amounts are in cents") && first.contains("out of date"),
        "{first}"
    );

    let finding = format!("reviews/{id}/findings/f1");
    let dismissal = json!({ "state": "dismissed", "reason": "Lists are never empty here" });
    let review = lab.post(&finding, dismissal.clone());
    assert_eq!(review["findings"][0]["state"], "dismissed");
    assert_eq!(review["findings"][0]["reason"], "Lists are never empty here");
    lab.post(&finding, dismissal);
    {
        let retained = lab.home.retained.lock().unwrap();
        assert_eq!(retained.len(), 1, "once: {retained:?}");
        let (at, fact) = &retained[0];
        assert_eq!((at, &fact["kind"]), (&root, &json!("convention")));
        assert_eq!(fact["source"], format!("review:{id}"));
        let text = fact["text"].as_str().unwrap();
        assert!(text.contains("src/pay.rs") && text.contains("never empty"), "{text}");
    }
    assert!(lab.call("POST", &finding, json!({ "state": "wrong" })).is_err());
    assert!(lab
        .call("POST", &format!("reviews/{id}/findings/f9"), json!({ "state": "open" }))
        .is_err());

    lab.provider.add(vec![turn(vec![say("Noted.")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "All right?" }));
    lab.settled(&id);
    let told = lab.provider.got().last().unwrap().body.clone();
    assert!(told.contains("[Argus] The user dismissed f1: Lists are never empty here"));

    // The next review of the same file starts with it.
    lab.provider.add(reviewed());
    let again = lab.start(branches());
    lab.settled(&again);
    let got = lab.provider.got();
    let first = got[got.len() - 3].json()["input"][0]["content"][0]["text"].to_string();
    assert!(first.contains("dismissed: Lists are never empty here"), "{first}");
    // Newest first.
    let list = lab.get("reviews?project=p");
    assert_eq!(list["reviews"][0]["id"], again.as_str());
    assert_eq!(list["reviews"][1]["id"], id.as_str());
    assert_eq!(lab.get("reviews?project=other")["reviews"], json!([]));
}

#[test]
fn a_review_that_ran_when_the_daemon_ended_is_stopped_and_can_go_on() {
    let repo = change();
    let mut lab = Setup::of(repo.path()).lab(vec![turn(reads()), Turn::Silent]);
    let id = lab.start(branches());
    lab.wait(&id, |_| lab.provider.got().len() == 2);
    // The old agent still hangs in its request: its database is read as it is.
    lab.restart();
    let seen = lab.get(&format!("reviews/{id}"));
    assert_eq!(seen["review"]["state"], "stopped");
    assert!(seen["review"]["error"].as_str().unwrap().contains("Send a message"));

    lab.provider.add(vec![
        turn(vec![finding(json!({}))]),
        turn(vec![finish("request_changes")]),
        turn(vec![say("Done.")]),
    ]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["verdict"], "request_changes", "{seen:#}");
    let got = lab.provider.got();
    assert!(got[2].body.starts_with(got[1].body.strip_suffix("]}").unwrap()));
}

#[test]
fn a_stopped_call_is_answered_before_the_conversation_goes_on() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    setup.graph = Box::new(|_, tool, _| {
        if tool == "search_symbols" {
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        Ok(String::new())
    });
    let lab = setup.lab(vec![turn(vec![
        call("search_symbols", json!({ "query": "total" })),
        reads().remove(0),
    ])]);
    let id = lab.start(branches());
    lab.wait(&id, |v| !rows(v, "tool").is_empty());
    lab.post(&format!("reviews/{id}/stop"), Value::Null);
    lab.provider.add(vec![turn(vec![say("Where was I?")])]);
    lab.post(&format!("reviews/{id}/message"), json!({ "text": "Go on." }));
    let seen = lab.settled(&id);
    assert_eq!(seen["review"]["state"], "idle", "{seen:#}");
    let body = lab.provider.got().last().unwrap().json();
    let count = |kind: &str| {
        body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == kind)
            .count()
    };
    assert_eq!((count("function_call"), count("function_call_output")), (2, 2));
}

#[test]
fn a_dismissal_does_not_wait_for_a_slow_graph() {
    let repo = change();
    let mut setup = Setup::of(repo.path());
    setup.roots = vec![setup.projects[0].root.clone()];
    let slow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = slow.clone();
    setup.graph = Box::new(move |_, _, _| {
        if asked.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_secs(6));
        }
        // What the daemon says while it indexes: another folder would take the note.
        Ok("note: /p is still being indexed; this answer comes from the graph of /q (another checkout).".into())
    });
    let lab = setup.lab(reviewed());
    let id = lab.start(branches());
    lab.settled(&id);
    let first = lab.provider.got()[0].body.clone();
    assert!(
        !first.contains("still being indexed"),
        "facts of another folder are left out"
    );
    slow.store(true, std::sync::atomic::Ordering::SeqCst);
    let since = std::time::Instant::now();
    let dismissal = json!({ "state": "dismissed", "reason": "Known" });
    let review = lab.post(&format!("reviews/{id}/findings/f1"), dismissal);
    assert_eq!(review["findings"][0]["reason"], "Known");
    assert!(
        since.elapsed() < std::time::Duration::from_secs(4),
        "{:?}",
        since.elapsed()
    );
    slow.store(false, std::sync::atomic::Ordering::SeqCst);
    lab.post(
        &format!("reviews/{id}/findings/f1"),
        json!({ "state": "dismissed", "reason": "Known well" }),
    );
    assert!(
        lab.home.retained.lock().unwrap().is_empty(),
        "no note goes to another folder's graph"
    );
}
