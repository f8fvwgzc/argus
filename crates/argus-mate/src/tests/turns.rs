//! What a turn is given, what becomes of its changes, and what is posted.

use super::*;
use std::sync::atomic::AtomicUsize;

fn asks(text: &'static str) -> (Arc<Team>, Arc<Fake>) {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.write("Saraa", text);
    (team, bat)
}

#[test]
fn work_that_an_answer_announces_begins_at_once_in_the_same_conversation() {
    let (team, bat) = asks("@bat-agent the login is red, repair it");
    bat.says(|fake, run| {
        if run.write.is_empty() {
            return answers("The api answers 401. I repair it.\n\nWork on: #fix-login in api");
        }
        // The answer is in the chat before the work is done.
        assert_eq!(fake.team.said().len(), 1);
        assert_eq!(run.thread.as_deref(), Some("th_1"));
        answers("Send the token again after a redirect.\n\nTests: 12 passed.")
    });
    bat.round();
    assert_eq!(
        *bat.made.lock().unwrap(),
        [("fix-login".to_string(), vec!["r_api".to_string()])]
    );
    let [talk, work] = &bat.runs()[..] else {
        panic!("two runs")
    };
    assert!(talk.prompt.starts_with("Argus workspace turn: answer."));
    assert!(work.prompt.starts_with("Argus workspace turn: work."));
    assert_eq!(
        (work.folder.clone(), work.write.clone()),
        (bat.copy("api", "fix-login"), vec![bat.copy("api", "fix-login")])
    );
    assert_eq!((work.read.len(), work.seconds), (1, 3_600));
    // The question is marked in the block of both.
    assert!(work.prompt.contains(">> Saraa: @bat-agent the login is red"));
    let posts = team.posts();
    let done = posts.last().unwrap();
    assert_eq!(
        done.text,
        "Send the token again after a redirect.\n\nTests: 12 passed.\n\nBranch fix-login · 2 files"
    );
    assert_eq!(
        (done.branch.as_deref(), &done.re),
        (Some("b_fix-login"), &vec![posts[0].id.clone()])
    );
    let (message, well) = bat.ended.lock().unwrap().last().cloned().unwrap();
    assert!(well);
    assert_eq!(
        message,
        "Send the token again after a redirect\n\nMade by Bat's agent (Codex), asked by Saraa.\n\n\
         Co-authored-by: Codex <noreply@openai.com>"
    );
    // Both are one run of the hour.
    let agent = bat.agent();
    assert_eq!(
        (&agent["hour"], &agent["today"], &agent["state"]),
        (&json!(1), &json!(1), &json!("ready"))
    );
    let turns = bat.turns();
    assert_eq!((&turns[0]["state"], &turns[0]["files"]), (&json!("worked"), &json!(2)));
    assert_eq!(turns[1]["state"], json!("answered"));
    // The next work in the branch goes on in that conversation, the next question does not.
    team.write("Saraa", "@bat-agent #fix-login add a test");
    team.write("Saraa", "@bat-agent and where is the cookie set?");
    bat.says(|_, _| answers("Done."));
    bat.round();
    let runs = bat.runs();
    let in_branch = runs[2..].iter().find(|run| !run.write.is_empty()).unwrap();
    let in_chat = runs[2..].iter().find(|run| run.write.is_empty()).unwrap();
    assert_eq!(
        (in_branch.thread.as_deref(), in_chat.thread.as_deref()),
        (Some("th_1"), None)
    );
}

#[test]
fn another_program_begins_a_new_conversation_for_its_work() {
    let (_team, bat) = asks("@bat-agent the login is red, repair it");
    *bat.ready.lock().unwrap() = Ok(Ready {
        program: "claude".into(),
        label: "Claude Code".into(),
    });
    bat.says(|_, run| match run.write.is_empty() {
        true => answers("I do it.\nWork on: #fix-login in api"),
        false => answers("Done."),
    });
    bat.round();
    let [_, work] = &bat.runs()[..] else { panic!("two runs") };
    assert_eq!(work.thread, None);
    assert_eq!(bat.asked.lock().unwrap().last().unwrap().since, None);
}

#[test]
fn the_level_decides_whether_a_turn_in_a_branch_may_write() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    team.write("Saraa", "@bat-agent what does #login change?");
    bat.says(|_, _| answers("It adds a field.\n\nWork on: #login in api"));
    bat.round();
    let run = bat.last();
    assert!(run.write.is_empty() && run.prompt.starts_with("Argus workspace turn: answer."));
    // It looks at the branch, in the agent's own copy, and nothing is sent from there.
    assert!(run.read.contains(&bat.copy("web", "login")) && run.read.contains(&bat.copy("api", "login")));
    assert_eq!(
        *bat.begun.lock().unwrap(),
        [(LOGIN.into(), vec!["r_web".into(), "r_api".into()], false)]
    );
    assert!(bat.ended.lock().unwrap().iter().all(|(_, well)| !well));
    // It may not go to work, and the chat says so.
    assert_eq!(bat.runs().len(), 1);
    assert!(team.said()[0].ends_with("\n\nBat's agent only answers. It cannot change code."));
    // One level more, and the same words let it write.
    bat.choose(json!({"level": "changes"}));
    bat.says(|_, _| answers("Done."));
    team.write("Saraa", "@bat-agent what does #login change?");
    bat.round();
    assert_eq!(bat.last().write.len(), 2);
}

#[test]
fn work_begins_only_in_a_branch_of_the_workspace_with_a_repository_that_is_here() {
    for (line, begins, below) in [
        (
            "Work on: #main in api",
            None,
            Some("Not started: agents work only in branches of the workspace."),
        ),
        (
            "Work on: #Main",
            None,
            Some("Not started: agents work only in branches of the workspace."),
        ),
        (
            "Work on: #x in deploy",
            None,
            Some("Bat's agent does not have the repository deploy."),
        ),
        (
            "Work on: #x in api, deploy",
            Some(("x", vec!["r_api"])),
            Some("Bat's agent does not have the repository deploy."),
        ),
        ("Work on: #LOGIN", Some(("login", vec!["r_web", "r_api"])), None),
        ("Work on: login in API.", Some(("login", vec!["r_api"])), None),
        ("work on: it in api", None, None),
        ("Work on: #New/Thing", Some(("new-thing", vec!["r_api"])), None),
        ("I will work on #x in api", None, None),
    ] {
        let (team, bat) = asks("@bat-agent in api, please");
        bat.says(move |_, run| match run.write.is_empty() {
            true => answers(&format!("Yes.\n\n{line}")),
            false => answers("Done."),
        });
        bat.round();
        let made = bat.made.lock().unwrap().clone();
        let expected: Vec<(String, Vec<String>)> = begins
            .into_iter()
            .map(|(name, repos)| (name.to_string(), repos.into_iter().map(str::to_string).collect()))
            .collect();
        assert_eq!(made, expected, "{line}");
        assert_eq!(bat.runs().len(), 1 + made.len(), "{line}");
        let said = &team.said()[0];
        match below {
            Some(below) => assert!(said.ends_with(&format!("{line}\n\n{below}")), "{said}"),
            None => assert!(said.ends_with(line), "{said}"),
        }
    }
}

#[test]
fn a_turn_that_did_not_end_well_sends_nothing() {
    for (ran, state, why) in [
        (
            ends(End::Failed, "You've hit your usage limit."),
            "failed",
            "Your plan or account gave no answer: You've hit your usage limit.",
        ),
        (ends(End::Stopped, "Argus ended it."), "stopped", "Argus ended it."),
        (
            ends(End::TimedOut, ""),
            "failed",
            "It was stopped after 60 minutes. Its changes are in the folder and not committed.",
        ),
    ] {
        let (team, bat) = asks("@bat-agent #login add a test");
        bat.says(move |_, _| ran.clone());
        bat.round();
        let ended = bat.ended.lock().unwrap().clone();
        assert_eq!(ended, [(String::new(), false)], "{state}");
        assert!(team.said().is_empty());
        assert_eq!(*bat.early.lock().unwrap(), [(Some(LOGIN.to_string()), true)]);
        let turn = &bat.turns()[0];
        assert_eq!((&turn["state"], &turn["why"]), (&json!(state), &json!(why)));
        // It counts, and it is not repeated.
        assert_eq!((bat.runs().len(), &bat.agent()["hour"]), (1, &json!(1)));
    }
}

#[test]
fn a_program_that_breaks_the_turn_leaves_nothing_open() {
    let (team, bat) = asks("@bat-agent #login add a test");
    bat.says(|_, _| panic!("a test of a panic"));
    bat.round();
    assert_eq!(*bat.ended.lock().unwrap(), [(String::new(), false)]);
    assert_eq!(bat.turns()[0]["state"], json!("failed"));
    assert_eq!((team.said().len(), bat.mate.counts().working), (0, 0));
    bat.says(|_, _| answers("Done."));
    team.write("Saraa", "@bat-agent #login again");
    bat.round();
    assert_eq!(team.said().len(), 1);
}

#[test]
fn the_user_can_stop_a_turn() {
    for all in [false, true] {
        let (team, bat) = asks("@bat-agent #login add a test");
        let on = bat.clone();
        bat.says(move |fake, run| {
            assert_eq!(fake.agent()["state"], json!("working"));
            let path = match all {
                true => "team/agents/stop".to_string(),
                false => format!("team/workspaces/{W}/agent/stop"),
            };
            on.call("POST", &path, json!({})).unwrap();
            assert_eq!(*fake.stopped.lock().unwrap(), std::slice::from_ref(&run.turn));
            // The program can still have said its last word.
            answers("Done.")
        });
        bat.round();
        assert_eq!(*bat.ended.lock().unwrap(), [(String::new(), false)]);
        assert!(team.said().is_empty());
        let turn = &bat.turns()[0];
        assert_eq!(
            (&turn["state"], &turn["why"]),
            (&json!("stopped"), &json!("You stopped it."))
        );
        assert_eq!(bat.early.lock().unwrap().len(), 1);
    }
}

#[test]
fn what_the_user_allows_counts_when_the_turn_is_over() {
    // From changing to answering, while it works: the answer is posted, the changes stay.
    let (team, bat) = asks("@bat-agent #login add a test");
    let on = bat.clone();
    bat.says(move |_, _| {
        on.choose(json!({"level": "answers"}));
        answers("Done.")
    });
    bat.round();
    assert!(!bat.ended.lock().unwrap()[0].1);
    assert_eq!(team.said(), ["Done."]);
    assert_eq!(*bat.early.lock().unwrap(), [(Some(LOGIN.to_string()), true)]);

    // Off: it is stopped, nothing is posted, and nothing waits any more.
    let (team, bat) = asks("@bat-agent #login add a test");
    let on = bat.clone();
    bat.says(move |fake, _| {
        on.team.write("Saraa", "@bat-agent #login and another");
        on.tick();
        assert_eq!(on.codes(), ["branch"]);
        on.choose(json!({"level": "off"}));
        assert_eq!(fake.stopped.lock().unwrap().len(), 1);
        answers("Done.")
    });
    bat.round();
    assert!(team.said().is_empty() && !bat.ended.lock().unwrap()[0].1);
    assert_eq!((bat.runs().len(), bat.agent()["state"].clone()), (1, json!("off")));
    assert!(bat.codes().is_empty());

    // A user who only watches by now sends nothing either.
    let (team, bat) = asks("@bat-agent #login add a test");
    bat.says(|fake, _| {
        *fake.takes_part.lock().unwrap() = false;
        fake.tick();
        answers("Done.")
    });
    bat.round();
    assert!(team.said().is_empty() && !bat.ended.lock().unwrap()[0].1);
}

#[test]
fn a_pull_request_is_opened_only_when_the_user_lets_the_agent() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    bat.says(|_, _| {
        answers("@saraa-agent the login works. Tell @tomo.\n\nIt is tested.\n\nPull request: Login for @saraa <b>")
    });
    team.write("Saraa", "@bat-agent #login finish it");
    bat.round();
    assert!(bat.pulls.lock().unwrap().is_empty());
    assert_eq!(
        bat.turns()[0]["why"],
        json!("It asked for a pull request, and here a person opens them.")
    );
    // Whoever reads the line in the chat reads there too that there is none.
    let post = team.posts().pop().unwrap();
    assert!(
        post.text
            .ends_with("Login for @saraa <b>\n\nNo pull request was opened. Bat sees why on the page People.\n\nBranch login · 2 files"),
        "{}",
        post.text
    );
    bat.choose(json!({"level": "pulls"}));
    team.write("Saraa", "@bat-agent #login and now?");
    bat.round();
    let pull = bat.pulls.lock().unwrap()[0].clone();
    // For the repository it changed, not for the other one of the branch.
    assert_eq!(
        (pull.title.as_str(), pull.repos),
        ("Login for saraa b", vec!["r_web".to_string()])
    );
    // On GitHub somebody else has these names, and nobody there is written to.
    assert_eq!(
        (pull.draft, pull.body.as_str()),
        (true, "saraa-agent the login works. Tell tomo.\n\nIt is tested.")
    );
    let message = bat.ended.lock().unwrap()[1].0.clone();
    assert!(
        message.starts_with("the login works. Tell tomo\n\nMade by Bat's agent"),
        "{message}"
    );
    let post = team.posts().pop().unwrap();
    assert!(
        post.text.ends_with("\n\nBranch login · 2 files · pull request 12"),
        "{}",
        post.text
    );
    // No draft, when the user wants that.
    bat.choose(json!({"draft": false}));
    team.write("Saraa", "@bat-agent #login more");
    bat.round();
    assert!(!bat.pulls.lock().unwrap()[1].draft);
    // Asked for when the work is done: for what the agent changed there before.
    *bat.files.lock().unwrap() = 0;
    let bat = bat.restart();
    bat.says(|_, _| answers("It is ready.\n\nPull request: Add the login"));
    team.write("Saraa", "@bat-agent #login please open the pull request");
    bat.round();
    assert_eq!(bat.pulls.lock().unwrap()[2].repos, ["r_web"]);
    let post = team.posts().pop().unwrap();
    assert!(
        post.text
            .ends_with("Pull request: Add the login\n\nBranch login · pull request 12"),
        "{}",
        post.text
    );
    // And none in a branch where only others were at work.
    team.write("Saraa", "@bat-agent #prices please open the pull request");
    bat.round();
    assert_eq!(bat.pulls.lock().unwrap().len(), 3);
    assert_eq!(
        bat.turns()[0]["why"],
        json!("It asked for a pull request, but it changed no file in this branch.")
    );
    let post = team.posts().pop().unwrap();
    let none = "\n\nNo pull request was opened. Bat sees why on the page People.";
    assert!(post.text.ends_with(none), "{}", post.text);
}

#[test]
fn nothing_to_add_is_not_posted() {
    let (team, bat) = asks("@bat-agent who knows it?");
    bat.says(|_, _| answers("**Nothing to add.**"));
    bat.round();
    assert!(team.said().is_empty() && bat.early.lock().unwrap().is_empty());
    assert_eq!(bat.turns()[0]["state"], json!("nothing"));
    // What it changed all the same is told.
    team.write("Saraa", "@bat-agent #login do it");
    bat.says(|_, _| answers("NOTHING TO ADD"));
    bat.round();
    assert_eq!(team.said(), ["Branch login · 2 files"]);
}

#[test]
fn an_answer_with_a_key_is_not_posted() {
    let (team, bat) = asks("@bat-agent which key do you use?");
    bat.says(|_, _| answers("It is sk-live-123."));
    bat.round();
    assert!(team.said().is_empty());
    assert_eq!(*bat.early.lock().unwrap(), [(None, false)]);
    let turn = &bat.turns()[0];
    assert_eq!(
        turn["why"],
        json!("The answer held something that looks like a key. It was not posted.")
    );
    // Its work is sent all the same: the files are looked through by who commits them. The
    // message of the commit does not have the key.
    team.write("Saraa", "@bat-agent #login do it");
    bat.round();
    assert_eq!(team.said(), ["Branch login · 2 files"]);
    let (message, well) = bat.ended.lock().unwrap()[0].clone();
    assert!(well && message.starts_with("Changes in login\n"), "{message}");
}

#[test]
fn a_file_is_named_by_its_repository() {
    let (team, bat) = asks("@bat-agent #login where?");
    bat.says(|fake, _| {
        let copy = fake.copy("web", "login");
        answers(&format!(
            "In [a.ts]({}/src/a.ts:3), not in {}/notes.md",
            copy.display(),
            fake.data().display()
        ))
    });
    bat.round();
    assert!(
        team.said()[0].starts_with("In `web src/a.ts:3`, not in ~/data/notes.md"),
        "{}",
        team.said()[0]
    );
}

#[test]
fn a_conversation_is_not_dragged_on() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    let count = Arc::new(AtomicUsize::new(0));
    bat.says(move |_, run| {
        let new = format!("th_{}", count.fetch_add(1, Ordering::SeqCst));
        Ran {
            thread: Some(run.thread.clone().unwrap_or(new)),
            ..answers("Yes.")
        }
    });
    let ask = |wait: i64| {
        team.pass(wait);
        team.write("Saraa", "@bat-agent and this?");
        bat.round();
        let asked = bat.asked.lock().unwrap().last().cloned().unwrap();
        (bat.last().thread, asked.since)
    };
    assert_eq!(ask(0), (None, None));
    // It goes on, and is told only what is new.
    assert_eq!(ask(1_799), (Some("th_0".into()), Some(1)));
    assert!(bat
        .last()
        .prompt
        .contains("The chat has new posts since your last turn here."));
    // Half an hour later it begins a new one.
    assert_eq!(ask(1_800), (None, None));
    // And after five turns.
    for _ in 0..4 {
        assert!(ask(60).0.is_some());
    }
    assert_eq!(ask(60), (None, None));
}

#[test]
fn the_conversation_of_a_branch_begins_anew_when_it_is_long_and_was_left() {
    let (team, bat) = asks("@bat-agent #login do it");
    let read = Arc::new(AtomicUsize::new(0));
    let reads = read.clone();
    bat.says(move |_, run| {
        let mut ran = answers("Done.");
        ran.thread = Some(run.thread.clone().unwrap_or("th_new".into()));
        ran.tokens.as_mut().unwrap().input = reads.load(Ordering::SeqCst) as u64;
        ran
    });
    let ask = |wait: i64, tokens: usize| {
        read.store(tokens, Ordering::SeqCst);
        team.pass(wait);
        team.write("Saraa", "@bat-agent #login do more");
        bat.round();
        let run = bat.last();
        let told = run.prompt.contains("You have worked in this branch before");
        (run.thread.is_some(), told)
    };
    bat.round();
    assert!(!bat.last().prompt.contains("You have worked in this branch before"));
    // A small one goes on, however long ago it was. A long one goes on while it is warm.
    assert_eq!(ask(100_000, 400_000), (true, false));
    assert_eq!(ask(3_599, 400_000), (true, false));
    // An hour later it would be read once more from its beginning.
    assert_eq!(ask(3_600, 399_999), (false, true));
    assert_eq!(ask(100_000, 1), (true, false));
}

#[test]
fn a_conversation_that_is_gone_begins_anew() {
    let (team, bat) = asks("@bat-agent #login do it");
    bat.round();
    team.write("Saraa", "@bat-agent #login do more");
    bat.says(|_, run| match run.thread {
        Some(_) => Ran {
            thread_lost: true,
            ..ends(End::Failed, "gone")
        },
        None => answers("Done."),
    });
    bat.round();
    let runs = bat.runs();
    assert_eq!(
        (runs.len(), runs[1].thread.is_some(), runs[2].thread.is_some()),
        (3, true, false)
    );
    // The new one is told everything, and the copies were held for both.
    assert_eq!(bat.asked.lock().unwrap().last().unwrap().since, None);
    assert!(runs[2].prompt.contains("You are `bat-agent`"));
    assert_eq!((bat.begun.lock().unwrap().len(), team.said().len()), (2, 2));
}

#[test]
fn a_turn_is_told_what_happened_in_its_folder() {
    let (team, bat) = asks("@bat-agent #login do it");
    bat.round();
    assert!(!bat.last().prompt.contains("ended early"));
    *bat.moved.lock().unwrap() = true;
    *bat.cut.lock().unwrap() = true;
    team.write("Saraa", "@bat-agent #login go on");
    bat.round();
    let prompt = bat.last().prompt;
    assert!(prompt.contains("\nOthers changed this branch since your last turn."));
    assert!(prompt.contains("\nYour last turn here ended early."));
}

#[test]
fn a_run_that_finds_no_place_goes_later_and_does_not_count() {
    let (team, bat) = asks("@bat-agent #login do it");
    bat.says(|_, _| Ran {
        busy: true,
        ..ends(End::NotStarted, "No place is free.")
    });
    bat.round();
    assert_eq!(
        (bat.codes(), bat.turns().len(), &bat.agent()["hour"]),
        (vec!["next".to_string()], 0, &json!(0))
    );
    assert!(bat.early.lock().unwrap().is_empty());
    bat.says(|_, _| answers("Done."));
    bat.round();
    assert!(team.said().is_empty());
    team.pass(20);
    bat.round();
    assert_eq!(team.said().len(), 1);
}

#[test]
fn a_folder_with_changes_nobody_sent_is_left_alone() {
    for (no, code, needs) in [
        (NoWork::Held, "held", true),
        (NoWork::Conflict, "conflict", false),
        (NoWork::Busy, "next", false),
        (NoWork::Closed, "closed", false),
    ] {
        let (team, bat) = asks("@bat-agent #login do it");
        *bat.no_work.lock().unwrap() = Some(no);
        bat.round();
        assert_eq!((bat.runs().len(), bat.codes()), (0, vec![code.to_string()]));
        assert_eq!(bat.mate.needs(W), needs, "{code}");
        assert_eq!(bat.turns().len(), 0);
        // The user sent them or undid them.
        *bat.no_work.lock().unwrap() = None;
        team.pass(60);
        bat.round();
        assert_eq!((bat.runs().len(), bat.codes().len()), (1, 0), "{code}");
    }
}

#[test]
fn a_post_for_a_closed_branch_says_so() {
    let (team, bat) = asks("@bat-agent #login do it");
    team.branches.lock().unwrap()[0].open = false;
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (0, vec!["closed".to_string()]));
    let why = &bat.agent()["waiting"][0]["why"];
    assert_eq!(why, "The branch is closed. Reopen it to go on.");
    team.branches.lock().unwrap()[0].open = true;
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    // One for a branch that stays closed is gone after a while: nobody has to clear it away.
    team.branches.lock().unwrap()[0].open = false;
    team.write("Saraa", "@bat-agent #login and the tests?");
    bat.round();
    assert_eq!(bat.codes(), ["closed"]);
    team.pass(4 * 3_600 + 1);
    bat.round();
    assert_eq!((bat.codes().len(), &bat.agent()["state"]), (0, &json!("ready")));
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn its_own_conflict_is_settled_before_other_work_in_the_branch() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.write("Saraa", "@bat-agent #login add a test");
    bat.says(|fake, run| {
        match run.prompt.contains("settle a conflict") {
            true => assert_eq!(fake.codes(), ["conflict"]),
            false => assert!(fake.codes().is_empty()),
        }
        answers("Both changes stay.")
    });
    bat.round();
    let runs = bat.runs();
    assert!(runs[0].prompt.starts_with("Argus workspace turn: settle a conflict."));
    assert_eq!(
        bat.asked.lock().unwrap()[0].settle,
        [("r_web".to_string(), "src/login.tsx".to_string())]
    );
    assert!(runs[1].prompt.starts_with("Argus workspace turn: work."));
    // It answers no post, it is told, and it counts.
    let settled = team.posts()[1].clone();
    assert_eq!((settled.re.len(), settled.chain), (0, 1));
    assert_eq!(bat.agent()["hour"], json!(2));
    assert!(bat.ended.lock().unwrap()[0]
        .0
        .starts_with("Both changes stay\n\nMade by Bat's agent (Codex)."));
}

#[test]
fn a_conflict_that_comes_back_twice_is_for_a_person() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    for _ in 0..2 {
        team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
        team.pass(5);
        bat.round();
    }
    assert_eq!((bat.runs().len(), bat.left.lock().unwrap().len()), (2, 0));
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.pass(5);
    bat.round();
    bat.round();
    assert_eq!(bat.runs().len(), 2);
    assert_eq!(*bat.left.lock().unwrap(), [(LOGIN.to_string(), "r_web".to_string())]);
    // Work of its own in between, and it is not in a row any more.
    team.conflict(LOGIN, "r_web", &[]);
    team.write("Saraa", "@bat-agent #login go on");
    team.pass(5);
    bat.round();
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.pass(5);
    bat.round();
    assert!(bat.last().prompt.contains("settle a conflict"));
    // An agent that only answers settles nothing.
    let saraa = Fake::at(&team, "Saraa", "answers");
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.pass(5);
    saraa.round();
    assert!(saraa.runs().is_empty());
}

#[test]
fn a_conflict_that_is_still_in_the_files_is_told() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    *bat.sent.lock().unwrap() = Some(vec![Sent {
        repo: "r_web".into(),
        files: 1,
        marked: vec!["src/login.tsx".into()],
        ..Sent::default()
    }]);
    team.write("Saraa", "@bat-agent #login do it");
    bat.says(|_, _| answers("One question is open."));
    bat.round();
    assert_eq!(team.said(), ["One question is open."]);
    assert_eq!(*bat.early.lock().unwrap(), [(Some(LOGIN.to_string()), true)]);
    assert_eq!(
        bat.turns()[0]["why"],
        json!("web: src/login.tsx still has the marks of a conflict, so nothing was sent.")
    );
}

#[test]
fn a_conflict_it_leaves_to_a_person_is_not_begun_with_again() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    let conflict = |repo: &str| Conflict {
        repo: repo.into(),
        files: vec!["src/total.ts".into()],
    };
    team.branches.lock().unwrap()[0].conflicts = vec![conflict("r_web"), conflict("r_api")];
    // In one repository both fit, in the other one somebody has to decide.
    let sent = |repo: &str, marked: &[&str]| Sent {
        repo: repo.into(),
        commit: marked.is_empty().then(|| "4f1c2d3e".to_string()),
        files: 1,
        marked: marked.iter().map(|file| file.to_string()).collect(),
        ..Sent::default()
    };
    *bat.sent.lock().unwrap() = Some(vec![sent("r_web", &[]), sent("r_api", &["src/total.ts"])]);
    let on = team.clone();
    bat.says(move |_, _| {
        on.conflict(LOGIN, "r_api", &["src/total.ts"]);
        answers("Is the total in cents? A person has to decide.")
    });
    team.pass(5);
    bat.round();
    bat.round();
    // One run, one answer, and the person has it. It was not cut short.
    assert_eq!(
        (bat.runs().len(), team.said().len(), &bat.agent()["hour"]),
        (1, 1, &json!(1))
    );
    assert_eq!(*bat.left.lock().unwrap(), [(LOGIN.to_string(), "r_api".to_string())]);
    assert!(bat.early.lock().unwrap().is_empty());
    assert_eq!(
        bat.turns()[0]["why"],
        json!("api: src/total.ts still has the marks of a conflict, so nothing was sent.")
    );
    // The next one in the other repository is for the agent.
    *bat.sent.lock().unwrap() = None;
    team.conflict(LOGIN, "r_web", &["src/total.ts"]);
    bat.says(|_, _| answers("Both changes stay."));
    team.pass(5);
    bat.round();
    assert_eq!((bat.runs().len(), bat.left.lock().unwrap().len()), (2, 1));
}

#[test]
fn a_run_for_a_branch_is_told_nothing_of_the_users_own_folder() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    // The graph knows the user's own folder: without a branch that is what the run reads.
    team.write("Saraa", "@bat-agent where is the cookie set?");
    bat.round();
    assert!(bat.last().prompt.contains("set_cookie in src/auth.ts:42"));
    for level in ["answers", "changes"] {
        bat.choose(json!({"level": level}));
        team.write("Saraa", "@bat-agent #prices where is the cookie set?");
        bat.round();
        let run = bat.last();
        assert_eq!(run.write.is_empty(), level == "answers");
        assert!(
            !run.prompt.contains("set_cookie in src/auth.ts:42"),
            "{level}: {}",
            run.prompt
        );
        // The graph of the copy is asked in its place.
        assert!(run.prompt.contains("/copies/api/prices."), "{level}: {}", run.prompt);
        // It is still the repository that it looks into first.
        assert!(run.graph.unwrap().ends_with("code/api"), "{level}");
    }
}

#[test]
fn a_restart_in_the_middle_repeats_nothing() {
    let (team, bat) = asks("@bat-agent #login do it");
    team.write("Saraa", "@bat-agent #login and more");
    // The daemon ends while the program runs: its end finds a mate that is closed.
    bat.says(|fake, _| {
        fake.mate.close();
        ends(End::Stopped, "Argus is ending.")
    });
    bat.tick();
    while bat.mate.counts().working == 0 {
        bat.tick();
    }
    assert!(bat.early.lock().unwrap().is_empty());
    let bat = bat.restart();
    bat.says(|_, _| answers("Done."));
    bat.round();
    let turn = &bat.turns()[0];
    assert_eq!(
        (&turn["state"], &turn["why"]),
        (
            &json!("cut"),
            &json!("Argus was restarted during this run. It counts and is not repeated.")
        )
    );
    assert_eq!(*bat.early.lock().unwrap(), [(Some(LOGIN.to_string()), true)]);
    assert_eq!((bat.runs().len(), &bat.agent()["hour"]), (0, &json!(1)));
    assert!(team.said().is_empty());
    // What waited before still waits, and new posts start it as before.
    team.write("Saraa", "@bat-agent #login go on");
    bat.round();
    assert_eq!((bat.runs().len(), team.said().len()), (1, 1));
}

#[test]
fn posts_that_wait_and_an_announced_work_outlive_a_restart() {
    let (team, bat) = asks("@bat-agent the login is red");
    bat.says(|fake, run| {
        if run.write.is_empty() {
            // Nothing starts from here on.
            fake.mate.close();
        }
        answers("I repair it.\n\nWork on: #login in api")
    });
    while bat.runs().is_empty() {
        bat.tick();
    }
    assert_eq!((bat.runs().len(), team.said().len()), (1, 1));
    let bat = bat.restart();
    bat.says(|_, _| answers("Done."));
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert_eq!(
        (bat.last().write.len(), bat.last().thread.as_deref()),
        (1, Some("th_1"))
    );
    assert_eq!(team.said().len(), 2);
}

#[test]
fn an_answer_is_kept_until_it_is_in_the_chat() {
    let (team, bat) = asks("@bat-agent #login do it");
    *bat.refuse_posts.lock().unwrap() = true;
    bat.says(|_, _| answers("Done."));
    bat.round();
    assert!(team.said().is_empty());
    team.pass(20);
    bat.round();
    // Also over a restart, and it is posted once.
    let bat = bat.restart();
    bat.round();
    *bat.refuse_posts.lock().unwrap() = false;
    team.pass(20);
    bat.round();
    team.pass(20);
    bat.round();
    assert_eq!(team.said(), ["Done.\n\nBranch login · 2 files"]);
    let turn = &bat.turns()[0];
    assert_eq!((&turn["state"], &turn["post"]), (&json!("worked"), &json!("p_bat_2")));
    assert_eq!((bat.runs().len(), bat.ended.lock().unwrap().len()), (0, 1));
}

#[test]
fn an_answer_that_is_in_the_chat_already_is_not_posted_again() {
    let (team, bat) = asks("@bat-agent #login do it");
    *bat.refuse_posts.lock().unwrap() = true;
    // With a sign that nobody sees, which the team takes out.
    bat.says(|_, _| answers("Done \u{26a0}\u{fe0f}."));
    bat.round();
    // It went out, and the daemon ended before it could note that.
    let question = team.posts()[0].id.clone();
    let there = team.add(
        "Bat",
        "Done \u{26a0}.\n\nBranch login · 2 files",
        true,
        Some(LOGIN),
        &[question],
        team.now(),
    );
    *bat.refuse_posts.lock().unwrap() = false;
    let bat = bat.restart();
    team.pass(20);
    bat.round();
    assert_eq!(team.said().len(), 1);
    assert_eq!(bat.turns()[0]["post"], json!(there.id));
}

#[test]
fn a_folder_that_cannot_be_made_ends_the_turn() {
    let (team, bat) = asks("@bat-agent #login do it");
    *bat.no_work.lock().unwrap() = Some(NoWork::Failed("The folder of web is not there.".into()));
    bat.round();
    // Whoever asked is told, instead of waiting for nothing.
    assert_eq!(*bat.early.lock().unwrap(), [(Some(LOGIN.to_string()), false)]);
    let turn = &bat.turns()[0];
    assert_eq!(
        (&turn["state"], &turn["why"]),
        (&json!("failed"), &json!("The folder of web is not there."))
    );
    assert_eq!(
        (bat.codes().len(), team.said().len(), &bat.agent()["hour"]),
        (0, 0, &json!(0))
    );
}

#[test]
fn announced_work_does_not_begin_the_next_morning() {
    let (team, bat) = asks("@bat-agent the login is red");
    bat.says(|fake, run| {
        if run.write.is_empty() {
            *fake.team.paused.lock().unwrap() = true;
            fake.tick();
        }
        answers("I repair it.\n\nWork on: #login in api")
    });
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (1, vec!["next".to_string()]));
    team.pass(9 * 3_600);
    *team.paused.lock().unwrap() = false;
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (1, vec!["old".to_string()]));
    // The user still wants it.
    let post = team.posts()[0].id.clone();
    bat.call("POST", &format!("team/workspaces/{W}/agent/go"), json!({"post": post}))
        .unwrap();
    bat.round();
    assert_eq!((bat.runs().len(), bat.last().write.len()), (2, 1));
}

#[test]
fn an_answer_is_posted_once_when_two_threads_want_to() {
    let (team, bat) = asks("@bat-agent where?");
    let hook: Hook = Arc::new(|fake| {
        fake.tick();
    });
    *bat.at_post.lock().unwrap() = Some(hook);
    bat.round();
    assert_eq!(team.said().len(), 1);
    assert_eq!(bat.turns()[0]["post"], json!("p_bat_2"));
}

#[test]
fn a_turn_that_is_stopped_before_it_runs_is_not_tried_again() {
    let (team, bat) = asks("@bat-agent #login do it");
    *bat.no_work.lock().unwrap() = Some(NoWork::Busy);
    let hook: Hook = Arc::new(|fake| fake.mate.inner.stop(fake, None));
    *bat.at_begin.lock().unwrap() = Some(hook);
    bat.round();
    let turn = &bat.turns()[0];
    assert_eq!(
        (&turn["state"], &turn["why"]),
        (&json!("stopped"), &json!("You stopped it."))
    );
    assert_eq!(
        (bat.codes().len(), &bat.agent()["hour"], team.said().len()),
        (0, &json!(0), 0)
    );
    assert_eq!(bat.early.lock().unwrap().len(), 1);
    // Also when the branch was there: the program is not started.
    *bat.no_work.lock().unwrap() = None;
    team.write("Saraa", "@bat-agent #login do it");
    bat.round();
    assert_eq!((bat.runs().len(), bat.ended.lock().unwrap().len()), (0, 1));
}

#[test]
fn an_answer_that_waits_is_not_posted_after_the_agent_was_switched_off() {
    let (team, bat) = asks("@bat-agent #login do it");
    *bat.refuse_posts.lock().unwrap() = true;
    bat.round();
    bat.choose(json!({"level": "off"}));
    *bat.refuse_posts.lock().unwrap() = false;
    team.pass(86_400);
    let bat = bat.restart();
    bat.choose(json!({"level": "changes"}));
    bat.round();
    assert!(team.said().is_empty());
    // What it did was sent, and that is not taken back.
    let turn = &bat.turns()[0];
    assert_eq!(
        (&turn["state"], &turn["why"]),
        (&json!("worked"), &json!("You stopped it."))
    );
}

#[test]
fn a_conflict_that_comes_as_the_work_begins_goes_first() {
    let (team, bat) = asks("@bat-agent #login add a test");
    let hook: Hook = Arc::new(|fake| {
        *fake.at_begin.lock().unwrap() = None;
        fake.team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    });
    *bat.at_begin.lock().unwrap() = Some(hook);
    bat.round();
    let runs = bat.runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].prompt.contains("settle a conflict"));
    team.pass(60);
    bat.round();
    assert!(bat.last().prompt.starts_with("Argus workspace turn: work."));
    assert_eq!(
        (bat.runs().len(), bat.codes().len(), &bat.agent()["hour"]),
        (2, 0, &json!(2))
    );
}

#[test]
fn a_conflict_that_a_person_settled_first_starts_no_program() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    let hook: Hook = Arc::new(|fake| fake.team.conflict(LOGIN, "r_web", &[]));
    *bat.at_begin.lock().unwrap() = Some(hook);
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    team.pass(5);
    bat.round();
    assert_eq!(
        (bat.runs().len(), bat.turns().len(), &bat.agent()["hour"]),
        (0, 0, &json!(0))
    );
    assert_eq!((bat.early.lock().unwrap().len(), team.said().len()), (0, 0));
}

#[test]
fn a_conflict_that_is_gone_in_its_folder_is_not_given_to_a_person() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    *bat.fits.lock().unwrap() = true;
    for _ in 0..7 {
        team.pass(61);
        bat.round();
    }
    assert!(bat.left.lock().unwrap().is_empty());
    assert_eq!((bat.runs().len(), bat.turns().len()), (0, 0));
    // One that is there is still for the agent.
    *bat.fits.lock().unwrap() = false;
    team.pass(61);
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert!(bat.last().prompt.contains("settle a conflict"));
}

#[test]
fn a_conflict_that_the_agent_cannot_begin_with_is_for_a_person() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    // Files that nobody sent are in its folder.
    *bat.no_work.lock().unwrap() = Some(NoWork::Held);
    team.write("Saraa", "@bat-agent #login go on");
    for _ in 0..4 {
        team.pass(61);
        bat.round();
        assert!(bat.left.lock().unwrap().is_empty());
    }
    team.pass(61);
    bat.round();
    bat.round();
    assert_eq!(*bat.left.lock().unwrap(), [(LOGIN.to_string(), "r_web".to_string())]);
    assert_eq!((bat.runs().len(), &bat.agent()["hour"]), (0, &json!(0)));
    // The user cleared both away, and the post has its turn.
    *bat.no_work.lock().unwrap() = None;
    team.conflict(LOGIN, "r_web", &[]);
    team.pass(61);
    bat.round();
    assert!(bat.last().prompt.starts_with("Argus workspace turn: work."));
}

#[test]
fn an_empty_answer_says_what_it_is() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    bat.says(|_, _| answers(" \n"));
    *bat.files.lock().unwrap() = 0;
    for post in ["@bat-agent where is the cookie set?", "@bat-agent #login set it again"] {
        team.write("Saraa", post);
        bat.round();
        let turn = &bat.turns()[0];
        assert_eq!(
            (&turn["state"], &turn["why"]),
            (&json!("failed"), &json!("It ended without an answer."))
        );
    }
    assert_eq!(
        *bat.early.lock().unwrap(),
        [(None, false), (Some(LOGIN.to_string()), false)]
    );
    assert!(team.said().is_empty());
}

#[test]
fn a_conflict_whose_turn_the_user_stopped_is_for_the_user() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    team.conflict(LOGIN, "r_web", &["src/login.tsx"]);
    let on = bat.clone();
    bat.says(move |_, _| {
        let path = format!("team/workspaces/{W}/agent/stop");
        on.call("POST", &path, json!({})).unwrap();
        ends(End::Stopped, "")
    });
    team.pass(5);
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert_eq!(*bat.left.lock().unwrap(), [(LOGIN.to_string(), "r_web".to_string())]);
    // One that the user did not stop is tried once more.
    let saraa = Fake::new(&team, "Saraa");
    saraa.says(|_, _| ends(End::TimedOut, ""));
    saraa.choose(json!({"level": "changes"}));
    saraa.round();
    assert_eq!((saraa.runs().len(), saraa.left.lock().unwrap().len()), (2, 1));
}

#[test]
fn a_new_conflict_after_one_that_the_user_settled_is_for_the_agent_again() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "changes");
    let comes = |files: &[&str]| {
        team.conflict(LOGIN, "r_web", files);
        team.pass(5);
        bat.round();
    };
    (0..3).for_each(|_| comes(&["src/login.tsx"]));
    assert_eq!((bat.runs().len(), bat.left.lock().unwrap().len()), (2, 1));
    // The user settles it. Else everybody would wait for an agent that does nothing.
    comes(&[]);
    comes(&["src/login.tsx"]);
    assert_eq!((bat.runs().len(), bat.left.lock().unwrap().len()), (3, 1));
}
