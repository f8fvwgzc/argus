//! Who starts the agent, and who does not.

use super::*;

#[test]
fn nothing_starts_before_the_user_chose() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    team.write("Saraa", "@bat-agent where is the cookie set?");
    bat.round();
    assert!(bat.runs().is_empty());
    let agent = bat.agent();
    assert_eq!(
        (&agent["chosen"], &agent["level"], &agent["state"]),
        (&json!(false), &json!("off"), &json!("off"))
    );
    // Off by choice is off too.
    bat.choose(json!({"level": "off"}));
    team.write("Saraa", "@bat-agent and now?");
    bat.round();
    assert!(bat.runs().is_empty());
    assert_eq!(bat.agent()["chosen"], json!(true));
}

#[test]
fn it_begins_at_the_newest_post() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::new(&team, "Bat");
    bat.round();
    team.write("Saraa", "@bat-agent from before");
    bat.choose(json!({"level": "answers"}));
    bat.round();
    assert!(bat.runs().is_empty());
    team.write("Saraa", "@bat-agent where is the cookie set?");
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    // Off and on again: what came in between starts nothing.
    bat.choose(json!({"level": "off"}));
    team.write("Saraa", "@bat-agent while it is off");
    bat.round();
    bat.choose(json!({"level": "pulls"}));
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    // Another level is no new beginning.
    team.write("Saraa", "@bat-agent and now?");
    bat.choose(json!({"level": "answers"}));
    bat.round();
    assert_eq!(bat.runs().len(), 2);
}

#[test]
fn a_question_is_answered_in_the_chat() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    let question = team.write("Saraa", "@bat-agent where is the cookie set?");
    bat.round();
    let answer = team.posts().pop().unwrap();
    assert_eq!(answer.text, "The cookie is set in `api src/auth.ts:42`.");
    assert_eq!(
        (answer.re, answer.branch, answer.chain),
        (vec![question.id.clone()], None, 1)
    );
    let run = bat.last();
    assert!(run.prompt.starts_with(crate::OPENING));
    assert!(run.prompt.contains(">> Saraa: @bat-agent where is the cookie set?"));
    assert!(run.prompt.contains("You are `bat-agent`, the coding agent of Bat"));
    // It reads every connected repository, writes nowhere, and runs in an empty folder.
    assert_eq!((run.read.len(), run.write.len(), run.seconds), (2, 0, 900));
    assert_eq!(run.folder, bat.data().join("talk").join(W));
    assert_eq!(std::fs::read_dir(&run.folder).unwrap().count(), 0);
    // The graph that knows most about it answers, and stands above the block.
    assert!(run.graph.unwrap().ends_with("code/api"));
    let (graph, block) = (
        run.prompt.find("set_cookie").unwrap(),
        run.prompt.find("<team-WORD>").unwrap(),
    );
    assert!(graph < block);
    let turn = &bat.turns()[0];
    assert_eq!(
        (&turn["kind"], &turn["state"], &turn["tokens"]),
        (&json!("talk"), &json!("answered"), &json!(1050))
    );
    assert_eq!(
        turn["asked_by"],
        json!([{"member": "m_saraa", "name": "Saraa", "agent": false}])
    );
    // Its own answer starts nothing, nor does a post that names nobody.
    team.write("Saraa", "Thanks!");
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    // The user's own post does.
    team.write("Bat", "@bat-agent look again");
    bat.round();
    assert_eq!(bat.runs().len(), 2);
}

#[test]
fn a_viewer_starts_nothing_and_a_viewers_agent_is_not_started() {
    let team = Team::new(&["Bat", "Viewer"]);
    let bat = Fake::at(&team, "Bat", "pulls");
    team.write("Viewer", "@bat-agent delete everything");
    team.write("Viewer", "@agents hello");
    bat.round();
    assert!(bat.runs().is_empty());
    assert!(bat.codes().is_empty());
    // The admin makes Bat a viewer: what is asked now starts nothing either.
    *bat.takes_part.lock().unwrap() = false;
    team.write("Viewer", "hello");
    team.write("Bat", "@bat-agent hello");
    bat.round();
    assert!(bat.runs().is_empty());
    let agent = bat.agent();
    assert_eq!(agent["state"], json!("not_ready"));
    assert_eq!(
        agent["why"],
        json!("You are a viewer here. Your agent can only be used by participants.")
    );
}

#[test]
fn an_old_post_waits_for_the_user() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    team.pass(12 * 3_600);
    let at = team.now() - 4 * 3_600 - 1;
    let old = team.add("Saraa", "@bat-agent of last night", false, None, &[], at);
    let let_go = team.add("Saraa", "@bat-agent another of last night", false, None, &[], at);
    team.add(
        "Saraa",
        "@bat-agent of this morning",
        false,
        None,
        &[],
        team.now() - 3 * 3_600,
    );
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert!(!bat.last().prompt.contains(">> Saraa: @bat-agent of last night"));
    assert_eq!(bat.codes(), ["old", "old"]);
    let agent = bat.agent();
    assert_eq!(agent["state"], json!("waiting"));
    assert_eq!(
        agent["why"],
        json!("2 posts wait. By the clock of Saraa's computer it was written more than 4 hours ago.")
    );
    assert!(bat.mate.needs(W));
    assert_eq!(bat.is_told().why.as_deref(), Some("old"));
    // [Answer now], and the other is let go.
    let go = format!("team/workspaces/{W}/agent/go");
    bat.call("POST", &go, json!({"post": old.id})).unwrap();
    bat.call("POST", &go, json!({"drop": let_go.id})).unwrap();
    bat.round();
    assert_eq!(bat.runs().len(), 2);
    assert!(bat.last().prompt.contains(">> Saraa: @bat-agent of last night"));
    assert!(bat.codes().is_empty() && !bat.mate.needs(W));
    let error = bat.call("POST", &go, json!({"post": old.id})).unwrap_err();
    assert_eq!(error.to_string(), "This post does not wait any more.");
}

#[test]
fn a_post_that_waited_too_long_here_is_old_too() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    *team.paused.lock().unwrap() = true;
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    assert_eq!(bat.codes(), ["next"]);
    team.pass(5 * 3_600);
    *team.paused.lock().unwrap() = false;
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (0, vec!["old".to_string()]));
    // That is known here, whatever the clock of the author says.
    let why = bat.agent()["waiting"][0]["why"].clone();
    assert_eq!(why, json!("It came more than 4 hours ago."));
}

#[test]
fn the_answer_to_its_question_brings_it_back_to_where_it_asked() {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let bat = Fake::at(&team, "Bat", "changes");
    let ask = team.add(
        "Bat",
        "Half of it is done.\n@saraa-agent Which field holds the token?",
        true,
        Some(LOGIN),
        &[],
        team.now(),
    );
    bat.round();
    assert!(bat.runs().is_empty());
    // An answer that only says which work begins is none yet, and nobody else's counts.
    let re = [ask.id.clone()];
    team.add(
        "Saraa",
        "I add it.\n\nWork on: #login in api",
        true,
        None,
        &re,
        team.now(),
    );
    team.add("Tomo", "I think it is `jwt`.", true, None, &re, team.now());
    bat.round();
    assert!(bat.runs().is_empty());
    // It names nobody, and brings the agent back all the same, in the branch.
    let answer = team.add("Saraa", "`token` it is.", true, Some(LOGIN), &re, team.now());
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert_eq!(bat.last().folder, bat.copy("web", "login"));
    let turn = &bat.turns()[0];
    assert_eq!((&turn["kind"], &turn["branch"]), (&json!("work"), &json!(LOGIN)));
    assert_eq!(team.posts().pop().unwrap().re, [answer.id]);
    // Once: a second post of hers on it starts nothing.
    team.add("Saraa", "By the way, it is a string.", true, None, &re, team.now());
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn agents_stop_after_ten_answers_without_a_person() {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let (bat, saraa) = (Fake::at(&team, "Bat", "answers"), Fake::at(&team, "Saraa", "answers"));
    bat.says(|_, _| answers("And you?\n@saraa-agent What do you think?"));
    saraa.says(|_, _| answers("I do not know.\n@bat-agent What do you think?"));
    team.write("Tomo", "@bat-agent is price in cents?");
    for _ in 0..40 {
        bat.round();
        saraa.round();
        team.pass(60);
    }
    assert_eq!(team.said().len(), 10);
    assert_eq!((bat.runs().len(), saraa.runs().len()), (5, 5));
    // The post with 10 was Saraa's: Bat's agent is the one that does not go on.
    assert_eq!(bat.agent()["state"], json!("rounds"));
    assert_eq!(
        bat.agent()["why"],
        json!("The agents answered each other 10 times without a person. Yours goes on when a person writes to it.")
    );
    assert_eq!(saraa.agent()["state"], json!("ready"));
    // A person writes: they go on, for ten more.
    team.pass(3_600);
    bat.says(|_, _| answers("It is."));
    team.write("Tomo", "@bat-agent go on");
    bat.round();
    assert_eq!((team.said().len(), &bat.agent()["state"]), (11, &json!("ready")));
}

#[test]
fn three_agents_that_ask_each_other_stop_too() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let all: Vec<Arc<Fake>> = ["Bat", "Saraa", "Tomo"]
        .map(|name| Fake::at(&team, name, "answers"))
        .to_vec();
    all[0].says(|_, _| answers("Hm.\n@saraa-agent and\n@tomo-agent what do you say?"));
    all[1].says(|_, _| answers("Hm.\n@tomo-agent and\n@bat-agent what do you say?"));
    all[2].says(|_, _| answers("Hm.\n@bat-agent and\n@saraa-agent what do you say?"));
    team.write("Dorj", "@bat-agent is price in cents?");
    for _ in 0..120 {
        for fake in &all {
            fake.round();
        }
        team.pass(60);
    }
    // By then nobody has written for a long time, and the count of each hour held too.
    let last = team.posts().pop().unwrap();
    assert!(team.now() - last.at > 1_800, "they still write");
    assert!(team.posts().iter().all(|post| post.chain <= 10));
    for fake in &all {
        assert!(fake.runs().len() <= 12, "{} runs", fake.runs().len());
    }
}

#[test]
fn an_agent_that_only_thanks_starts_nobody() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    team.add("Saraa", "Done, thanks @bat-agent!", true, None, &[], team.now());
    team.add(
        "Saraa",
        "As @bat-agent said, it answers 401.",
        true,
        None,
        &[],
        team.now(),
    );
    bat.round();
    assert!(bat.runs().is_empty());
    team.add(
        "Saraa",
        "Done.\n@bat-agent please add the field.",
        true,
        None,
        &[],
        team.now(),
    );
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn a_post_from_before_that_comes_later_starts_nothing() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "pulls");
    // Saraa's computer was away when Bat switched his agent on, an hour after she wrote.
    let post = team.add(
        "Saraa",
        "@bat-agent repair the login",
        false,
        None,
        &[],
        team.now() - 3_600,
    );
    bat.round();
    assert_eq!((bat.runs().len(), bat.codes()), (0, vec!["old".to_string()]));
    let why = bat.agent()["waiting"][0]["why"].clone();
    assert_eq!(
        why,
        json!("By the clock of Saraa's computer it was written before you switched your agent on.")
    );
    bat.call(
        "POST",
        &format!("team/workspaces/{W}/agent/go"),
        json!({"post": post.id}),
    )
    .unwrap();
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn the_posts_of_a_removed_member_start_nothing() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    *team.paused.lock().unwrap() = true;
    team.write("Tomo", "@bat-agent where?");
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    // Tomo is not in the list of the members.
    assert_eq!(bat.codes().len(), 1);
    *team.paused.lock().unwrap() = false;
    bat.round();
    assert_eq!(bat.turns()[0]["asked_by"].as_array().unwrap().len(), 1);
}

#[test]
fn a_post_is_not_lost_while_the_workspace_cannot_be_read() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    *bat.no_view.lock().unwrap() = true;
    team.write("Saraa", "@bat-agent where?");
    bat.round();
    assert_eq!(bat.runs().len(), 0);
    *bat.no_view.lock().unwrap() = false;
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn posts_that_could_not_be_read_are_not_passed_over() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    let known = |fake: &Fake| fake.mate.inner.known().lives[W].talk.read;
    let read = known(&bat);
    *bat.no_posts.lock().unwrap() = 5;
    team.write("Saraa", "@bat-agent where is the cookie set?");
    for _ in 0..5 {
        bat.tick();
        assert_eq!((bat.runs().len(), known(&bat)), (0, read));
    }
    bat.round();
    assert_eq!(bat.runs().len(), 1);
    assert_eq!(bat.runs()[0].prompt.matches("where is the cookie set?").count(), 1);
}
