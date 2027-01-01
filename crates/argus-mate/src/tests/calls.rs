//! The calls of the app, and what it is shown.

use super::*;

#[test]
fn only_the_calls_of_the_agent_are_taken() {
    for path in [
        "team/workspaces/w_1/agent",
        "team/workspaces/w_1/agent/",
        "team/workspaces/w_1/agent/stop",
        "team/workspaces/w_1/agent/turns/t_1",
        "team/agents/stop",
    ] {
        assert!(Mate::handles(path), "{path}");
    }
    for path in [
        "team",
        "team/workspaces/w_1",
        // To pause all agents of the workspace is the team's own.
        "team/workspaces/w_1/agents",
        "team/workspaces/agent",
        "team/agents",
        "board/agents/stop",
    ] {
        assert!(!Mate::handles(path), "{path}");
    }
}

/// The keys of a JSON object with the kind of each value, however deep.
fn shape(value: &Value) -> Value {
    match value {
        Value::Object(map) => map.iter().map(|(key, value)| (key.clone(), shape(value))).collect(),
        Value::Array(all) => json!([all.first().map(shape)]),
        Value::String(_) => json!("text"),
        Value::Number(_) => json!("number"),
        Value::Bool(_) => json!("bool"),
        Value::Null => json!("null"),
    }
}

#[test]
fn the_agent_is_shown_as_the_app_expects_it() {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent #login do it");
    let shown = Arc::new(Mutex::new(Value::Null));
    let its = shown.clone();
    bat.says(move |fake, _| {
        fake.team.write("Tomo", "@bat-agent #login Is price in cents?");
        fake.round();
        *its.lock().unwrap() = fake.agent();
        fake.says(|_, _| answers("Yes."));
        answers("Done.")
    });
    bat.round();
    let agent = shown.lock().unwrap().clone();
    let expected = json!({
        "chosen": true, "level": "changes", "program": "codex", "label": "Codex", "use": null, "draft": true,
        "per_hour": 10, "per_day": 40, "state": "working", "why": null, "until": null, "hour": 1, "today": 1,
        "turn": {
            "id": agent["turn"]["id"], "kind": "work", "branch": LOGIN, "repos": ["r_web", "r_api"], "there": null,
            "started_at": "2026-12-30T14:00:00Z",
            "asked_by": [{"member": "m_saraa", "name": "Saraa", "agent": false}],
        },
        "waiting": [{
            "post": "p_tomo_2", "at": "2026-12-30T14:00:00Z", "name": "Tomo", "agent": false,
            "text": "@bat-agent #login Is price in cents?", "branch": LOGIN, "code": "branch",
            "why": "Your agent works in #login. It reads this when that turn ends.",
        }],
    });
    assert_eq!(agent, expected);
    let id = agent["turn"]["id"].as_str().unwrap();
    assert!(id.starts_with("t_") && id.len() == 14, "{id}");
    // The same in short, for the list of workspaces.
    assert_eq!(
        bat.mate.agent_short_json(bat.as_ref(), W),
        json!({"chosen": true, "level": "changes", "state": "ready"})
    );
    assert_eq!(
        bat.mate.agent_short_json(bat.as_ref(), "w_2"),
        json!({"chosen": false, "level": "off", "state": "off"})
    );
    assert_eq!(
        shape(&bat.mate.agent_json(bat.as_ref(), "w_2"))["waiting"],
        json!([null])
    );
}

#[test]
fn the_runs_are_listed_the_newest_first_with_what_they_did() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent where?");
    bat.says(|fake, _| {
        fake.team.pass(14);
        answers("There.")
    });
    bat.round();
    team.write("Saraa", "@bat-agent #login do it");
    bat.round();
    let turns = bat.turns();
    let id = turns[1]["id"].clone();
    assert_eq!(
        turns[1],
        json!({
            "id": id, "kind": "talk", "at": "2026-12-30T14:00:00Z", "seconds": 14,
            "asked_by": [{"member": "m_saraa", "name": "Saraa", "agent": false}],
            "branch": null, "there": null, "state": "answered", "tokens": 1050, "files": 0, "post": "p_bat_2",
            "why": null,
        })
    );
    assert_eq!((&turns[0]["branch"], &turns[0]["files"]), (&json!(LOGIN), &json!(2)));
    let path = format!("team/workspaces/{W}/agent/turns/{}", id.as_str().unwrap());
    let Answer::Json(one) = bat.call("GET", &path, Value::Null).unwrap() else {
        panic!("no turn")
    };
    // A row that changed is there once, as it is now.
    assert_eq!(one["items"], json!([{"seq": 1, "kind": "run", "status": "done"}]));
    assert_eq!(one["turn"], turns[1]);
    let path = format!("team/workspaces/{W}/agent/turns/t_0");
    assert_eq!(
        bat.call("GET", &path, Value::Null).unwrap_err().to_string(),
        "This run is no longer there."
    );
}

#[test]
fn a_choice_is_taken_whole_or_not_at_all() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    let path = format!("team/workspaces/{W}/agent");
    for body in [
        json!({"level": "all"}),
        json!({"level": null}),
        json!({"level": "changes", "per_hour": 0}),
        json!({"level": "changes", "per_day": 5000}),
        json!({"level": "changes", "draft": "yes"}),
        json!({"level": "changes", "since": 0}),
        json!({"level": "changes", "use": {"provider": "nobody", "model": "gpt-6"}}),
        json!([]),
        Value::Null,
    ] {
        assert!(bat.call("POST", &path, body.clone()).is_err(), "{body}");
        assert_eq!(bat.agent()["level"], json!("answers"), "{body}");
    }
    bat.choose(json!({"level": "pulls", "per_hour": 5, "per_day": 20, "draft": false,
        "use": {"provider": "claude", "model": "opus", "effort": "high"}}));
    // It is kept over a restart, with the place in the chat.
    let bat = bat.restart();
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (
            &agent["chosen"],
            &agent["level"],
            &agent["per_hour"],
            &agent["per_day"],
            &agent["draft"]
        ),
        (&json!(true), &json!("pulls"), &json!(5), &json!(20), &json!(false))
    );
    assert_eq!(
        agent["use"],
        json!({"provider": "claude", "model": "opus", "effort": "high"})
    );
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    let pick = bat.last().pick.unwrap();
    assert_eq!((pick.model.as_str(), pick.effort.as_str()), ("opus", "high"));
    bat.choose(json!({"use": null}));
    assert_eq!(bat.agent()["use"], Value::Null);
}

#[test]
fn a_viewer_and_another_computer_change_nothing() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    *bat.takes_part.lock().unwrap() = false;
    bat.round();
    for (path, body) in [
        ("agent", json!({"level": "pulls"})),
        ("agent/stop", json!({})),
        ("agent/go", json!({"post": "p_1"})),
    ] {
        let path = format!("team/workspaces/{W}/{path}");
        assert_eq!(
            bat.call("POST", &path, body).unwrap_err().to_string(),
            "A viewer cannot do this."
        );
    }
    assert_eq!(bat.agent()["level"], json!("off"));
    let path = "team/workspaces/w_9/agent";
    let error = bat.call("POST", path, json!({"level": "pulls"})).unwrap_err();
    assert_eq!(error.to_string(), "This workspace is not on this computer.");
    // Not over the network, whatever the daemon listens on.
    let host: Arc<dyn Host> = bat.clone();
    let body = json!({"level": "pulls"});
    let path = format!("team/workspaces/{W}/agent");
    let call = Call {
        method: "POST",
        path: &path,
        query: "",
        body: &body,
        local: false,
    };
    assert!(bat.mate.handle(&host, &call).is_err());
}

#[test]
fn nothing_stays_of_a_workspace_that_was_left() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "pulls");
    team.write("Saraa", "@bat-agent #login do it");
    bat.says(|fake, _| {
        fake.mate.forget(fake, W).unwrap();
        assert_eq!(fake.stopped.lock().unwrap().len(), 1);
        answers("Done.")
    });
    bat.tick();
    // What ran is not posted and not sent.
    assert!(team.said().is_empty());
    assert_eq!(*bat.ended.lock().unwrap(), [(String::new(), false)]);
    for kind in ["agent_rights", "agent_talk", "agent_turn"] {
        assert!(bat.store().list_records(kind, "", -1).unwrap().is_empty(), "{kind}");
    }
    // Joined again, with the same id: it asks anew.
    bat.joined.store(200, Ordering::SeqCst);
    team.write("Saraa", "@bat-agent #login do it");
    bat.round();
    assert_eq!(bat.agent()["chosen"], json!(false));
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn a_workspace_that_was_left_and_joined_while_nobody_said_so_asks_anew() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "pulls");
    bat.joined.store(200, Ordering::SeqCst);
    team.write("Saraa", "@bat-agent #login do it");
    bat.round();
    assert_eq!((bat.runs().len(), &bat.agent()["chosen"]), (0, &json!(false)));
    assert!(bat.store().list_records("agent_rights", "", -1).unwrap().is_empty());
}

#[test]
fn what_a_board_agent_wrote_for_the_team_is_posted_when_the_agent_is_on() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    bat.round();
    let note = "The field is `token` now.\n@saraa-agent Please use it in the web.";
    // Off: it stays with the user.
    assert!(!bat.mate.board_note(bat.as_ref(), "prj_api", "codex", note));
    bat.choose(json!({"level": "answers"}));
    bat.round();
    assert!(!bat.mate.board_note(bat.as_ref(), "prj_other", "codex", note));
    assert!(!bat.mate.board_note(bat.as_ref(), "prj_deploy", "codex", note));
    assert!(!bat
        .mate
        .board_note(bat.as_ref(), "prj_api", "codex", "The key is sk-live-1."));
    assert!(team.said().is_empty());
    assert!(bat.mate.board_note(bat.as_ref(), "prj_api", "codex", note));
    let post = team.posts().pop().unwrap();
    assert_eq!((post.text.as_str(), post.agents), (note, vec!["m_saraa".to_string()]));
    // The answer to it starts this computer's agent, as after any question of it.
    bat.round();
    team.add("Saraa", "Done.", true, None, &[post.id], team.now());
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn the_worker_does_it_by_itself() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    let host: Arc<dyn Host> = bat.clone();
    bat.mate.start(Arc::downgrade(&host));
    bat.mate.start(Arc::downgrade(&host));
    bat.choose(json!({"level": "answers"}));
    let question = team.write("Saraa", "@bat-agent where?");
    bat.mate.poke();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while team.said().is_empty() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(team.posts().pop().unwrap().re, [question.id]);
    // Closed: nothing starts any more.
    bat.mate.close();
    team.write("Saraa", "@bat-agent and now?");
    bat.mate.poke();
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn the_user_sees_what_would_run_before_the_agent_is_on() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (&agent["program"], &agent["label"], &agent["why"]),
        (&json!("codex"), &json!("Codex"), &Value::Null)
    );
    // And right after the choice how it stands, without a wait for the next round.
    bat.choose(json!({"level": "answers"}));
    assert_eq!(bat.agent()["state"], json!("ready"));
}

#[test]
fn many_threads_at_once_lose_nothing_and_do_nothing_twice() {
    let team = Team::new(&["Bat", "Saraa"]);
    let fakes = ["Bat", "Saraa"].map(|name| Fake::new(&team, name));
    let count = Arc::new(AtomicI64::new(0));
    for fake in &fakes {
        let count = count.clone();
        fake.says(move |_, run| {
            std::thread::sleep(std::time::Duration::from_millis(3));
            let n = count.fetch_add(1, Ordering::SeqCst);
            match n % 3 {
                0 if run.write.is_empty() => answers(&format!("I do it. {n}\n\nWork on: #login in web")),
                _ => answers(&format!("Done. {n}")),
            }
        });
        let host: Arc<dyn Host> = fake.clone();
        fake.mate.start(Arc::downgrade(&host));
        fake.choose(json!({"level": "changes", "per_hour": 100, "per_day": 1000}));
    }
    std::thread::scope(|scope| {
        for (at, fake) in fakes.iter().enumerate() {
            let writer = ["Saraa", "Bat"][at];
            scope.spawn(move || {
                let whom = fake.me.to_lowercase();
                for n in 0..60 {
                    let branch = ["", "#login ", "#prices "][n % 3];
                    fake.team.write(writer, &format!("@{whom}-agent {branch}question {n}"));
                    fake.mate.poke();
                    std::thread::sleep(std::time::Duration::from_millis(7));
                }
            });
            scope.spawn(move || {
                for n in 0..200 {
                    fake.agent();
                    fake.turns();
                    fake.mate.agent_short_json(fake.as_ref(), W);
                    if n % 40 == 39 {
                        fake.choose(json!({"draft": n % 80 == 39}));
                    }
                    assert!(fake.mate.counts().working <= 2);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            });
        }
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let is_done = |fake: &Arc<Fake>| {
        let last = team.posts().len() as i64;
        let known = fake.mate.inner.known();
        let life = &known.lives[W];
        let is_said = life.turns.iter().all(|turn| turn.pending.is_none());
        is_said && life.talk.read == last && life.talk.waiting.is_empty() && life.active.is_empty()
    };
    while !fakes.iter().all(is_done) && std::time::Instant::now() < until {
        fakes.iter().for_each(|fake| fake.mate.poke());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut said = team.said();
    let answered: Vec<String> = team.posts().into_iter().flat_map(|post| post.re).collect();
    let asked: Vec<Post> = team.posts().into_iter().filter(|post| !post.by_agent).collect();
    assert_eq!(asked.len(), 120);
    let lost: Vec<&Post> = asked.iter().filter(|post| !answered.contains(&post.id)).collect();
    assert!(lost.is_empty(), "{lost:?}");
    let all = said.len();
    said.sort();
    said.dedup();
    assert_eq!(said.len(), all);
    for fake in &fakes {
        assert_eq!(
            fake.runs().len() as i64,
            fake.team.said().len() as i64 - other(&fakes, fake)
        );
        assert!(fake.held.lock().unwrap().is_empty());
    }
}

/// How many posts the other agent has.
fn other(fakes: &[Arc<Fake>; 2], fake: &Arc<Fake>) -> i64 {
    let other = fakes.iter().find(|other| other.me != fake.me).unwrap();
    let id = id_of(&other.me);
    let posts = fake.team.posts();
    posts.iter().filter(|post| post.by_agent && post.author == id).count() as i64
}

#[test]
fn a_call_that_comes_before_the_first_round_finds_what_waits() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    *team.paused.lock().unwrap() = true;
    team.write("Saraa", "@agents who knows this?");
    bat.round();
    let bat = bat.restart();
    bat.choose(json!({"draft": false}));
    assert_eq!(bat.codes(), ["next"]);
    assert_eq!((bat.mate.counts().needs, bat.mate.needs(W)), (0, false));
}

#[test]
fn what_the_user_chose_is_known_as_soon_as_the_agent_is_started() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent where is the cookie set?");
    // It begins to answer, and the daemon ends.
    assert_eq!(bat.mate.inner.tick(bat.as_ref()).len(), 1);
    let bat = bat.restart();
    let host: Arc<dyn Host> = bat.clone();
    bat.mate.start(Arc::downgrade(&host));
    let agent = bat.mate.agent_short_json(bat.as_ref(), W);
    assert_eq!((&agent["chosen"], &agent["level"]), (&json!(true), &json!("changes")));
    // And what the start found is done by the worker.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while bat.early.lock().unwrap().is_empty() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    bat.mate.close();
    assert_eq!(*bat.early.lock().unwrap(), [(None, false)]);
    assert!(bat.runs().is_empty());
}
