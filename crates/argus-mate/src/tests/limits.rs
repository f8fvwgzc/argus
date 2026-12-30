//! How much the agent runs: the limits of the user, the two places of the computer, the
//! pause for all, and what a day of a team costs.

use super::*;
use std::sync::atomic::AtomicUsize;

#[test]
fn ten_runs_an_hour_and_forty_a_day() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    for _ in 0..12 {
        team.write("Saraa", "@bat-agent and this?");
        bat.round();
        team.pass(60);
    }
    assert_eq!(bat.runs().len(), 10);
    let agent = bat.agent();
    assert_eq!(
        (&agent["state"], &agent["hour"], &agent["today"]),
        (&json!("limit"), &json!(10), &json!(10))
    );
    // The first one was at 14:00.
    assert_eq!(
        agent["why"],
        json!("10 of 10 runs of this hour are used. The next one can start at 15:00.")
    );
    assert_eq!(agent["until"], json!("2026-12-30T15:00:00Z"));
    assert_eq!(bat.codes(), ["next", "next"]);
    assert_eq!(bat.is_told().until, Some(START + 3_600));
    // It is no fault the user has to mend.
    assert!(!bat.mate.needs(W));
    // An hour after the first one the two that wait are answered with one run.
    team.pass(START + 3_600 - team.now());
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes().len()), (11, 0));
    // The user allows more: it goes on at once.
    bat.choose(json!({"per_hour": 100}));
    for _ in 0..40 {
        team.write("Saraa", "@bat-agent and this?");
        bat.round();
    }
    assert_eq!(bat.runs().len(), 40);
    let agent = bat.agent();
    assert_eq!(
        agent["why"],
        json!("40 of 40 runs of today are used. The next one can start at 14:00.")
    );
    assert_eq!(agent["until"], json!("2026-12-31T14:00:00Z"));
}

#[test]
fn a_restart_does_not_make_the_count_new() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    bat.choose(json!({"per_hour": 2}));
    for _ in 0..2 {
        team.write("Saraa", "@bat-agent and this?");
        bat.round();
    }
    let bat = bat.restart();
    team.write("Saraa", "@bat-agent and this?");
    bat.round();
    assert_eq!((bat.runs().len(), &bat.agent()["state"]), (0, &json!("limit")));
}

#[test]
fn work_that_was_announced_goes_on_at_the_limit() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    bat.choose(json!({"per_hour": 1}));
    team.write("Saraa", "@bat-agent repair it");
    bat.says(|_, run| match run.write.is_empty() {
        true => answers("Yes.\nWork on: #login in api"),
        false => answers("Done."),
    });
    bat.round();
    assert_eq!((bat.runs().len(), &bat.agent()["hour"]), (2, &json!(1)));
    team.write("Saraa", "@bat-agent #login and more");
    bat.round();
    assert_eq!(bat.runs().len(), 2);
}

#[test]
fn a_question_is_answered_while_the_agent_works() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent #login add a test");
    bat.says(|fake, run| {
        if run.write.is_empty() {
            assert_eq!(fake.mate.counts().working, 2);
            return answers("In the api.");
        }
        assert_eq!(
            fake.mate.works_in(&fake.copy("web", "login").join("src")).as_deref(),
            Some("your agent works there")
        );
        assert_eq!(fake.mate.works_in(&fake.copy("web", "prices")), None);
        assert_eq!(fake.is_told().standing, Standing::Working);
        fake.team.write("Saraa", "@bat-agent #login use JWT");
        fake.team.write("Saraa", "@bat-agent #prices is it in cents?");
        fake.team.write("Saraa", "@bat-agent where is the cookie set?");
        fake.round();
        // One of each kind at a time, and the same branch waits for its turn to end.
        assert_eq!(fake.team.said(), ["In the api."]);
        assert_eq!(fake.codes(), ["branch", "next"]);
        let agent = fake.agent();
        assert_eq!(
            agent["waiting"][0]["why"],
            json!("Your agent works in #login. It reads this when that turn ends.")
        );
        assert_eq!(
            agent["waiting"][1]["why"],
            json!("A run for a workspace goes on here already. This one is next.")
        );
        let turn = &agent["turn"];
        assert_eq!((&turn["kind"], &turn["branch"]), (&json!("work"), &json!(LOGIN)));
        fake.says(|_, _| answers("Done."));
        answers("The first one.")
    });
    bat.round();
    assert_eq!(bat.runs().len(), 4);
    assert_eq!(bat.mate.counts(), crate::Counts::default());
    assert_eq!(bat.mate.works_in(&bat.copy("web", "login")), None);
}

#[test]
fn posts_for_the_same_branch_are_answered_together() {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let bat = Fake::at(&team, "Bat", "changes");
    for n in 0..6 {
        team.write("Saraa", &format!("@bat-agent question {n}"));
    }
    team.write("Tomo", "@bat-agent #login do it");
    bat.round();
    let posts: Vec<usize> = bat.asked.lock().unwrap().iter().map(|ask| ask.answer.len()).collect();
    // At most five in one run, and work apart from questions.
    assert_eq!(posts, [5, 1, 1]);
    assert_eq!(bat.asked.lock().unwrap()[1].branch.as_deref(), Some(LOGIN));
}

#[test]
fn a_pause_for_all_lets_running_turns_finish() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent #login do it");
    bat.says(|fake, _| {
        *fake.team.paused.lock().unwrap() = true;
        fake.team.write("Saraa", "@bat-agent and this?");
        fake.round();
        answers("Done.")
    });
    bat.round();
    assert_eq!(team.said(), ["Done.\n\nBranch login · 2 files"]);
    let agent = bat.agent();
    assert_eq!(
        (&agent["state"], bat.codes()),
        (&json!("paused"), vec!["next".to_string()])
    );
    assert_eq!(agent["why"], json!("All agents of this workspace are paused."));
    *team.paused.lock().unwrap() = false;
    bat.says(|_, _| answers("Yes."));
    bat.round();
    assert_eq!(bat.runs().len(), 2);
}

#[test]
fn a_program_that_cannot_run_is_told_and_looked_at_again() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    let not = NotReady {
        program: "codex".into(),
        label: "Codex".into(),
        reason: Reason::NotSignedIn,
    };
    *bat.ready.lock().unwrap() = Err(not);
    bat.choose(json!({"level": "answers"}));
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (&agent["state"], &agent["program"]),
        (&json!("not_ready"), &json!("codex"))
    );
    assert_eq!(
        agent["why"],
        json!("Codex is not signed in. Run `codex login` in a terminal.")
    );
    // Nobody waits for it yet.
    assert!(!bat.mate.needs(W));
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    assert!(bat.mate.needs(W) && bat.runs().is_empty());
    assert_eq!((bat.mate.counts().needs, bat.codes()), (1, vec!["next".to_string()]));
    // The user signs in: within a minute it goes on, and the post is answered.
    *bat.ready.lock().unwrap() = Ok(Ready {
        program: "codex".into(),
        label: "Codex".into(),
    });
    team.pass(60);
    bat.round();
    assert_eq!((bat.runs().len(), &bat.agent()["state"]), (1, &json!("ready")));
    // It can fail between two looks: then nothing ran, and the post waits.
    *bat.ready.lock().unwrap() = Err(NotReady {
        program: "codex".into(),
        label: "Codex".into(),
        reason: Reason::DiskFull,
    });
    team.write("Saraa", "@bat-agent and now?");
    bat.round();
    assert_eq!(
        (bat.runs().len(), bat.codes().len(), &bat.agent()["hour"]),
        (1, 1, &json!(1))
    );
    assert_eq!(bat.agent()["why"], json!("Less than 1 GB is free on this disk."));
}

#[test]
fn without_a_repository_it_cannot_run() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    bat.connected.lock().unwrap().clear();
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (&agent["state"], bat.codes()),
        (&json!("not_ready"), vec!["repository".to_string()])
    );
    assert_eq!(
        agent["why"],
        json!("No repository of this workspace is connected on this computer.")
    );
    assert!(bat.mate.needs(W));
    // One is connected, but not that of the branch.
    bat.connected.lock().unwrap().push("web");
    team.write("Saraa", "@bat-agent #prices is it in cents?");
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (1, vec!["repository".to_string()]));
    let why = bat.agent()["waiting"][0]["why"].clone();
    assert_eq!(why, json!("api is not connected on this computer."));
}

#[test]
fn before_anybody_looked_for_the_repositories_it_is_starting() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", "@bat-agent where?");
    team.write("Saraa", "@bat-agent #prices is it in cents?");
    *bat.looked.lock().unwrap() = false;
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (&agent["state"], &agent["why"], bat.codes()),
        (
            &json!("waiting"),
            &json!("Argus is starting."),
            vec!["next".to_string(), "next".to_string()]
        )
    );
    assert_eq!(agent["waiting"][1]["why"], json!("Argus is starting."));
    // Neither the user nor a member is told that something has to be done.
    assert!(!bat.mate.needs(W));
    let told = bat.is_told();
    assert_eq!((told.standing, told.why), (Standing::Waiting, None));
    assert!(bat.runs().is_empty());
    *bat.looked.lock().unwrap() = true;
    bat.round();
    assert_eq!((bat.runs().len(), &bat.agent()["state"]), (2, &json!("ready")));
}

/// Ten people, 50 questions and 10 tasks in eight hours: what the agents make of it.
#[test]
fn a_day_of_a_team_of_ten() {
    const NAMES: [&str; 10] = [
        "Bat", "Saraa", "Tomo", "Dorj", "Anu", "Emi", "Oyun", "Ken", "Mina", "Zul",
    ];
    let team = Team::new(&NAMES);
    let fakes = NAMES.map(|name| Fake::at(&team, name, "changes"));
    let asked = Arc::new(AtomicUsize::new(0));
    for fake in &fakes {
        let asked = asked.clone();
        fake.says(move |fake, run| {
            let post = run
                .prompt
                .lines()
                .rfind(|line| line.starts_with(">>"))
                .unwrap_or("")
                .to_string();
            // Every second work asks another agent for a field, and goes on with the answer.
            if !run.write.is_empty() {
                let n = asked.fetch_add(1, Ordering::SeqCst);
                let other = NAMES[(NAMES.iter().position(|name| *name == fake.me).unwrap() + 1) % NAMES.len()];
                return match n % 2 {
                    0 => answers(&format!(
                        "Half of it.\n@{}-agent Which field is it?",
                        other.to_lowercase()
                    )),
                    _ => answers("Done."),
                };
            }
            match post.contains("task") {
                true => answers(&format!(
                    "I do it.\n\nWork on: #task-{} in api",
                    fake.team.posts().len()
                )),
                false if run.prompt.contains("It is `token`") => answers("NOTHING TO ADD"),
                false => answers("It is `token`, `api src/auth.ts:42`."),
            }
        });
    }
    let mut written = 0;
    for minute in 0..480_usize {
        let to = NAMES[written * 3 % NAMES.len()].to_lowercase();
        let from = NAMES[(written * 3 + 4) % NAMES.len()];
        let text = match (minute % 48, minute % 160, minute % 10) {
            (5, _, _) => format!("@{to}-agent task: repair the login"),
            (_, 72, _) => "@agents who knows it?".to_string(),
            (_, _, 0) => format!("@{to}-agent which field is it?"),
            _ => String::new(),
        };
        if !text.is_empty() {
            team.write(from, &text);
            written += 1;
        }
        fakes.iter().for_each(|fake| fake.round());
        team.pass(60);
    }
    let runs: Vec<usize> = fakes.iter().map(|fake| fake.runs().len()).collect();
    let work: usize = fakes
        .iter()
        .flat_map(|fake| fake.runs())
        .filter(|run| !run.write.is_empty())
        .count();
    let all: usize = runs.iter().sum();
    // Measured: 1.2 million tokens for a question in a company's repository, 2.4 for work.
    let tokens = (all - work) as f64 * 1.2 + work as f64 * 2.4;
    println!("{all} runs, {work} of them work, {tokens:.0} million tokens, by agent {runs:?}");
    assert!((70..=170).contains(&all), "{all} runs");
    assert!(runs.iter().all(|runs| *runs <= 40), "{runs:?}");
    // About a sixth of one heavy day of one developer for each member.
    assert!(tokens / 10.0 < 25.0, "{tokens} million tokens");
    for fake in &fakes {
        assert_eq!(fake.codes().len(), 0, "{} left a post", fake.me);
    }
}

#[test]
fn nothing_starts_while_the_team_link_is_off() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    *bat.linked.lock().unwrap() = false;
    team.write("Bat", "@bat-agent where?");
    bat.round();
    let agent = bat.agent();
    assert_eq!(
        (bat.runs().len(), &agent["state"], &agent["why"]),
        (0, &json!("not_ready"), &json!("The team link is off."))
    );
    *bat.linked.lock().unwrap() = true;
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn a_program_that_cannot_be_looked_at_is_looked_at_again_after_a_while() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    *bat.no_look.lock().unwrap() = true;
    bat.choose(json!({"level": "answers"}));
    // It comes to an end: it is not asked again and again.
    bat.round();
    let agent = bat.agent();
    assert_eq!(agent["state"], json!("not_ready"));
    assert_eq!(
        agent["why"],
        json!("Argus could not check whether Codex or Claude Code can run.")
    );
    team.write("Saraa", "@bat-agent where is the cookie set?");
    *bat.no_look.lock().unwrap() = false;
    bat.round();
    assert!(bat.runs().is_empty());
    team.pass(61);
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn a_conflict_that_waits_for_a_program_that_cannot_run_needs_the_user() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    *bat.ready.lock().unwrap() = Err(NotReady {
        program: "codex".into(),
        label: "Codex".into(),
        reason: Reason::NotSignedIn,
    });
    team.pass(601);
    bat.round();
    assert!(!bat.mate.needs(W));
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.pass(5);
    bat.round();
    // Everybody is told that this agent settles it.
    assert!(bat.mate.needs(W));
    bat.choose(json!({"level": "answers"}));
    assert!(!bat.mate.needs(W));
}
