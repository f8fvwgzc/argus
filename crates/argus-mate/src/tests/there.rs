//! Repositories that are not on this computer: the agent works at the member who has them,
//! when that person lets it, and never at two computers in one run.

use super::*;

/// The computer of Tomo, who has none of the repositories: Saraa has them.
fn without_a_copy(level: &str) -> (Arc<Team>, Arc<Fake>) {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let tomo = Fake::new(&team, "Tomo");
    tomo.connected.lock().unwrap().clear();
    for repo in ["web", "api"] {
        at(&tomo, repo, "Saraa", Open::Yes);
    }
    tomo.choose(json!({"level": level}));
    tomo.round();
    (team, tomo)
}

fn at(fake: &Fake, repo: &'static str, of: &'static str, state: Open) {
    fake.elsewhere.lock().unwrap().insert(repo, (of, state));
    // The workspace is looked at again every few seconds.
    fake.team.pass(10);
}

fn begun(fake: &Fake) -> ThereAsk {
    let begun = fake.begun_there.lock().unwrap();
    begun.last().cloned().expect("nothing was begun at another computer")
}

fn turn(fake: &Arc<Fake>) -> Value {
    fake.turns()[0].clone()
}

#[test]
fn a_question_is_answered_from_the_code_at_another_member() {
    let (team, tomo) = without_a_copy("answers");
    assert_eq!(tomo.agent()["state"], "ready");
    let post = team.write("Bat", "@tomo-agent where is the cookie set?");
    tomo.round();
    assert_eq!(team.said(), ["The cookie is set in `api src/auth.ts:42`."]);
    let ask = begun(&tomo);
    assert_eq!((ask.branch, ask.write, ask.seconds), (None, false, 900));
    assert_eq!(ask.repos, ["r_web", "r_api"]);
    // It runs in the empty folder and has nothing of this computer.
    let run = tomo.last();
    assert!(run.there && run.graph.is_none() && run.read.is_empty() && run.write.is_empty());
    assert_eq!(run.folder, tomo.data().join("talk").join(W));
    assert!(run
        .prompt
        .contains("It is on another member's computer and your own folder is empty"));
    let asked = tomo.asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (asked.answer, asked.read.len(), asked.write.len()),
        (vec![post.id], 0, 0)
    );
    let there: Vec<(String, String)> = asked.there.into_iter().map(|(name, p)| (name, p.repo)).collect();
    assert_eq!(
        there,
        [("Saraa".into(), "r_web".into()), ("Saraa".into(), "r_api".into())]
    );
    // Its name is for the block: outside of the marks nobody's name stands.
    let above = run.prompt.split("<team-WORD>").next().unwrap().to_string();
    assert!(!above.contains("Saraa") && !above.contains("Bat"), "{above}");
    // It begins with what the graph at the other computer knows, of the first repository.
    let knows = format!("set_cookie of r_web at the other one, for {}.", run.turn);
    assert!(run.prompt.contains(&knows), "{}", run.prompt);
    // What was begun there is given back, and nothing is sent.
    assert!(tomo.held.lock().unwrap().is_empty() && tomo.well.lock().unwrap().is_empty());
    assert_eq!(turn(&tomo)["there"], json!({"member": "m_saraa", "name": "Saraa"}));
}

#[test]
fn argus_s_own_agent_is_chosen_and_told_of_its_own_tools() {
    let (team, tomo) = without_a_copy("changes");
    *tomo.ready.lock().unwrap() = Ok(Ready {
        program: crate::OWN.into(),
        label: "Argus agent · gpt-6".into(),
    });
    tomo.choose(json!({"level": "changes", "use": {"provider": "openai", "model": "gpt-6"}}));
    tomo.round();
    let agent = tomo.agent();
    assert_eq!((&agent["program"], &agent["state"]), (&json!("argus"), &json!("ready")));
    tomo.says(|_, _| answers("Add the button\n\nIt is in `web src/a.ts:3`."));
    team.write("Bat", "@tomo-agent #login add the button");
    tomo.round();
    let run = tomo.last();
    assert_eq!(run.pick.unwrap().provider, argus_providers::ProviderId::Openai);
    let above = run.prompt.split("<team-WORD>").next().unwrap();
    assert!(
        above.contains("The code is on another member's computer: your tools reach it."),
        "{above}"
    );
    assert!(!above.contains("team_code") && !above.contains("AGENTS.md"), "{above}");
    let (message, _) = tomo.ended.lock().unwrap()[0].clone();
    assert_eq!(
        message,
        "Add the button\n\nMade by Tomo's agent (Argus agent), asked by Bat."
    );
}

#[test]
fn work_is_done_there_and_sent_when_it_ended_well() {
    let (team, tomo) = without_a_copy("changes");
    team.write("Bat", "@tomo-agent #login add the button");
    tomo.says(|fake, _| {
        assert_eq!(fake.agent()["turn"]["there"]["name"], "Saraa");
        answers("Add the button\n\nIt is in `web src/a.ts:3`.")
    });
    tomo.round();
    let ask = begun(&tomo);
    assert_eq!(
        (ask.branch.as_deref(), ask.write, ask.seconds),
        (Some(LOGIN), true, 3_600)
    );
    assert_eq!(ask.repos, ["r_web", "r_api"]);
    assert_eq!(turn(&tomo)["state"], "worked");
    assert_eq!(tomo.well.lock().unwrap().len(), 1);
    assert!(team.said()[0].ends_with("Branch login · 2 files"), "{:?}", team.said());
    let run = tomo.last();
    assert!(run.there && run.write.is_empty());
    assert!(run.prompt.contains("Change it with `write_file` and `edit_file`"));
    let (message, _) = tomo.ended.lock().unwrap()[0].clone();
    assert!(
        message.starts_with("Add the button\n\nMade by Tomo's agent (Codex), asked by Bat."),
        "{message}"
    );
}

#[test]
fn a_run_that_did_not_end_well_sends_nothing_there() {
    for (end, why, state, said) in [
        (End::Failed, "The model stopped.", "failed", "The model stopped."),
        (
            End::Stopped,
            "Saraa stopped it on that computer.",
            "stopped",
            "Saraa stopped it on that computer.",
        ),
        (
            End::TimedOut,
            "",
            "failed",
            "It was stopped after 60 minutes. Its changes are in its folder on that computer and not committed.",
        ),
    ] {
        let (team, tomo) = without_a_copy("changes");
        tomo.says(move |_, _| ends(end, why));
        team.write("Bat", "@tomo-agent #login add the button");
        tomo.round();
        assert_eq!(*tomo.ended.lock().unwrap(), [(String::new(), false)], "{why}");
        let turn = turn(&tomo);
        assert_eq!((&turn["state"], &turn["why"]), (&json!(state), &json!(said)));
        assert!(team.said().is_empty());
        // The members read at whose computer its files are.
        assert_eq!(tomo.early.lock().unwrap().len(), 1);
        assert_eq!(json!(*tomo.early_there.lock().unwrap()), turn["there"]["member"]);
        assert!(turn["there"]["member"].is_string());
    }
}

#[test]
fn a_repository_that_is_here_goes_first() {
    let (team, tomo) = without_a_copy("changes");
    tomo.connected.lock().unwrap().push("api");
    team.pass(10);
    // Both are in this branch: the run is here, with the one that is here.
    team.write("Bat", "@tomo-agent #login add the button");
    tomo.round();
    assert!(tomo.begun_there.lock().unwrap().is_empty());
    let begun = tomo.begun.lock().unwrap().last().cloned();
    assert_eq!(begun, Some((LOGIN.into(), vec!["r_api".into()], true)));
    assert!(!tomo.last().there);
    assert_eq!(turn(&tomo)["there"], Value::Null);
    // A question goes to the other computer only when it names nothing that is here.
    for (question, there) in [
        ("why is it slow?", false),
        ("why does web call the api twice?", false),
        ("what does the README of web say?", true),
        ("is deploy ready?", false),
    ] {
        team.write("Bat", &format!("@tomo-agent {question}"));
        tomo.round();
        assert_eq!(tomo.last().there, there, "{question}");
    }
    assert_eq!(begun_repos(&tomo), ["r_web"]);
}

fn begun_repos(fake: &Fake) -> Vec<String> {
    begun(fake).repos
}

#[test]
fn of_several_computers_the_one_that_has_the_most_is_taken() {
    let (team, tomo) = without_a_copy("answers");
    at(&tomo, "web", "Bat", Open::Yes);
    at(&tomo, "deploy", "Saraa", Open::Yes);
    team.write("Bat", "@tomo-agent where is the cookie set?");
    tomo.round();
    assert_eq!(begun_repos(&tomo), ["r_api", "r_deploy"]);
    assert_eq!(turn(&tomo)["there"]["name"], "Saraa");
    // With as many at each, the one with the first repository of the branch.
    team.write("Bat", "@tomo-agent #login what is new?");
    tomo.round();
    assert_eq!(
        (begun_repos(&tomo), turn(&tomo)["there"]["name"].clone()),
        (vec!["r_web".into()], json!("Bat"))
    );
}

#[test]
fn while_the_other_computer_is_not_open_the_agent_waits_and_says_why() {
    for (state, code, why) in [
        (
            Open::No,
            "core_closed",
            "Saraa has not allowed members' agents on that computer yet.",
        ),
        (
            Open::Away,
            "core_away",
            "Saraa's computer is not online. Your agent starts when it is back.",
        ),
        (Open::Old, "core_old", "Saraa's computer needs Argus 0.9.1 for this."),
    ] {
        let (team, tomo) = without_a_copy("changes");
        for repo in ["web", "api"] {
            at(&tomo, repo, "Saraa", state);
        }
        tomo.round();
        let agent = tomo.agent();
        assert_eq!((&agent["state"], &agent["why"]), (&json!("not_ready"), &json!(why)));
        // The others learn it from the code, so that the person there can be asked.
        assert_eq!(tomo.is_told().why.as_deref(), Some(code));
        team.write("Bat", "@tomo-agent #login add the button");
        team.write("Bat", "@tomo-agent where is the cookie set?");
        tomo.round();
        assert_eq!(tomo.codes(), [code, code]);
        assert!(tomo.runs().is_empty());
        // Nothing of it is for the user of this computer.
        assert!(!tomo.mate.needs(W));
        // It goes on by itself.
        for repo in ["web", "api"] {
            at(&tomo, repo, "Saraa", Open::Yes);
        }
        tomo.round();
        assert_eq!(
            (tomo.runs().len(), &tomo.agent()["state"]),
            (2, &json!("ready")),
            "{code}"
        );
    }
}

#[test]
fn a_computer_that_refuses_at_the_last_moment_is_asked_again() {
    for (no, code) in [
        (NoWork::NotOpen, "core_closed"),
        (NoWork::Away, "core_away"),
        (NoWork::Old, "core_old"),
        (NoWork::Busy, "next"),
        (NoWork::Held, "held"),
    ] {
        let (team, tomo) = without_a_copy("changes");
        *tomo.no_work.lock().unwrap() = Some(no);
        team.write("Bat", "@tomo-agent #login add the button");
        tomo.round();
        assert_eq!((tomo.codes(), tomo.runs().len()), (vec![code.to_string()], 0));
        assert_eq!(tomo.agent()["hour"], 0);
        let why = tomo.agent()["waiting"][0]["why"].as_str().unwrap().to_string();
        assert!(why.contains("Saraa"), "{why}");
        *tomo.no_work.lock().unwrap() = None;
        team.pass(61);
        tomo.round();
        assert_eq!(turn(&tomo)["state"], "worked", "{code}");
    }
    // The person there ended it: it is over and does not begin again.
    let (team, tomo) = without_a_copy("changes");
    *tomo.no_work.lock().unwrap() = Some(NoWork::Stopped);
    team.write("Bat", "@tomo-agent #login add the button");
    tomo.round();
    assert_eq!(
        (turn(&tomo)["state"].clone(), tomo.codes().len()),
        (json!("stopped"), 0)
    );
    assert_eq!(turn(&tomo)["why"], "Saraa stopped it on that computer.");
}

#[test]
fn work_that_it_announces_follows_there_in_the_same_conversation() {
    let (team, tomo) = without_a_copy("pulls");
    // Claude Code too: every run there has the same empty folder.
    *tomo.ready.lock().unwrap() = Ok(Ready {
        program: "claude".into(),
        label: "Claude Code".into(),
    });
    tomo.says(|_, run| match run.prompt.contains("turn: answer") {
        true => answers("I do it.\nWork on: #cookie in api, deploy"),
        false => answers("Set the cookie\n\nPull request: Set the cookie"),
    });
    team.write("Bat", "@tomo-agent set the cookie in api");
    tomo.round();
    assert_eq!(
        *tomo.made.lock().unwrap(),
        [("cookie".to_string(), vec!["r_api".to_string()])]
    );
    let runs = tomo.runs();
    assert_eq!((runs.len(), runs[1].thread.as_deref()), (2, Some("th_1")));
    assert!(runs[1].there);
    assert_eq!(begun_repos(&tomo), ["r_api"]);
    let said = team.said();
    assert!(
        said[0].ends_with("Tomo's agent does not have the repository deploy."),
        "{said:?}"
    );
    // The account of the person there is not used: no pull request is opened from here.
    assert!(tomo.pulls.lock().unwrap().is_empty());
    let line = "No pull request was opened. A person who has the repository opens it on the page of the branch.";
    assert!(said[1].contains(line), "{said:?}");
    assert!(runs[1]
        .prompt
        .contains("A pull request is opened by a person who has the repository"));
}

#[test]
fn announced_work_in_a_repository_that_is_not_open_says_why() {
    let (team, tomo) = without_a_copy("changes");
    at(&tomo, "deploy", "Bat", Open::No);
    tomo.says(|_, _| answers("I do it.\nWork on: #ship in deploy"));
    team.write("Bat", "@tomo-agent make the deploy faster in api");
    tomo.round();
    assert!(tomo.made.lock().unwrap().is_empty());
    assert_eq!(
        turn(&tomo)["why"],
        "Bat has not allowed members' agents on that computer yet."
    );
}

#[test]
fn a_conversation_goes_on_only_where_it_read_the_code() {
    let (team, tomo) = without_a_copy("changes");
    let work = |team: &Team| {
        team.write("Bat", "@tomo-agent #login go on");
        tomo.round();
        let run = tomo.last();
        (
            run.there,
            run.thread.is_some(),
            run.prompt.contains("Go on in the branch"),
        )
    };
    assert_eq!(work(&team), (true, false, false));
    assert_eq!(work(&team), (true, true, true));
    // The repository is connected here: what it was told of the tools there does not hold.
    tomo.connected.lock().unwrap().push("web");
    team.pass(10);
    assert_eq!(work(&team), (false, false, false));
    assert_eq!(work(&team), (false, true, true));
    tomo.connected.lock().unwrap().clear();
    team.pass(10);
    assert_eq!(work(&team), (true, false, false));
    // And at another member's computer it begins anew too.
    for repo in ["web", "api"] {
        at(&tomo, repo, "Bat", Open::Yes);
    }
    assert_eq!(work(&team), (true, false, false));
}

#[test]
fn its_conflict_is_settled_there() {
    let (team, tomo) = without_a_copy("changes");
    team.conflict(LOGIN, "r_api", &["src/auth.ts"]);
    team.pass(10);
    tomo.says(|_, _| answers("Fix the cookie"));
    tomo.round();
    let ask = begun(&tomo);
    assert_eq!(
        (ask.branch.as_deref(), ask.repos, ask.write),
        (Some(LOGIN), vec!["r_api".to_string()], true)
    );
    let asked = tomo.asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(asked.settle, [("r_api".to_string(), "src/auth.ts".to_string())]);
    assert!(tomo
        .last()
        .prompt
        .contains("Argus began the merge on another member's computer and your own folder is empty: only"));
    assert_eq!(turn(&tomo)["kind"], "settle");
    // One of a repository nobody lets it into waits, and is not handed to the user.
    let (team, tomo) = without_a_copy("changes");
    at(&tomo, "api", "Saraa", Open::Away);
    team.conflict(LOGIN, "r_api", &["src/auth.ts"]);
    for _ in 0..9 {
        team.pass(70);
        tomo.round();
    }
    assert!(tomo.runs().is_empty() && tomo.left.lock().unwrap().is_empty());
}

#[test]
fn pull_requests_are_only_for_what_can_be_pushed_from_here() {
    let (team, tomo) = without_a_copy("pulls");
    team.write("Bat", "@tomo-agent #login add the button");
    tomo.round();
    // The other repository of the branch is connected here now, and that one was not changed.
    tomo.connected.lock().unwrap().push("api");
    team.pass(10);
    *tomo.files.lock().unwrap() = 0;
    tomo.says(|_, _| answers("It is ready.\nPull request: The button"));
    team.write("Bat", "@tomo-agent #login open the pull request");
    tomo.round();
    assert!(!tomo.last().there && tomo.pulls.lock().unwrap().is_empty());
}

#[test]
fn the_program_that_was_chosen_last_holds_where_nothing_was_chosen() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    assert_eq!(bat.agent()["use"], Value::Null);
    let claude = json!({"provider": "claude", "model": "", "effort": ""});
    bat.choose(json!({"use": claude}));
    // The workspace is left and joined again.
    bat.mate.forget(&*bat, W).unwrap();
    bat.joined.store(200, Ordering::SeqCst);
    bat.round();
    let agent = bat.agent();
    assert_eq!((&agent["chosen"], &agent["level"]), (&json!(false), &json!("off")));
    assert_eq!(agent["use"]["provider"], claude["provider"]);
    // A restart knows it, and the first choice there takes it over.
    bat.mate.forget(&*bat, W).unwrap();
    let bat = bat.restart();
    bat.joined.store(300, Ordering::SeqCst);
    bat.round();
    bat.choose(json!({"level": "answers"}));
    assert_eq!(bat.agent()["use"]["provider"], claude["provider"]);
    // Back to the choice of the settings is a choice too.
    bat.choose(json!({"use": null}));
    bat.mate.forget(&*bat, W).unwrap();
    bat.joined.store(400, Ordering::SeqCst);
    bat.round();
    assert_eq!(bat.agent()["use"], Value::Null);
}

#[test]
fn a_program_that_was_chosen_before_this_was_kept_is_found() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    bat.choose(json!({"use": {"provider": "claude"}}));
    // As an earlier Argus leaves it: only the choice of the workspace is there.
    bat.store().delete_records("agent_use", "last").unwrap();
    let bat = bat.restart();
    bat.joined.store(200, Ordering::SeqCst);
    bat.round();
    assert_eq!(
        (&bat.agent()["chosen"], &bat.agent()["use"]["provider"]),
        (&json!(false), &json!("claude"))
    );
}
