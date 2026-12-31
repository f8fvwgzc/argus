//! What the crate that runs an agent gets and gives, between computers.

use super::*;
use crate::agents::{AgentRefs, BlockAsk};
use crate::proto::AgentTold;
use crate::records::{PullRef, WorkRef};

fn told(level: &str, state: &str) -> AgentTold {
    AgentTold {
        level: level.to_string(),
        by: Some("codex".to_string()),
        state: state.to_string(),
        ..AgentTold::default()
    }
}

/// The handle of `of`'s agent in the eyes of `computer`.
fn agent_name(computer: &Computer, workspace: &str, of: &Computer) -> String {
    let all = computer.workspace(workspace);
    format!("{}-agent", computer.member(&all, of)["handle"].as_str().unwrap())
}

fn posts_of(computer: &Computer, workspace: &str) -> Vec<crate::agents::PostView> {
    computer.team.agent_posts(&*computer.daemon, workspace, 0).unwrap()
}

/// Whoever took it for "no posts" would pass over a question for good.
#[test]
fn posts_that_cannot_be_read_are_an_error_and_not_an_empty_list() {
    let (bat, saraa, id, ..) = pair();
    saraa.say(&id, "Is the price in cents?");
    wait("the question arrives", || posts_of(&bat, &id).len() == 1);
    let store = &bat.daemon.store;
    store.raw("ALTER TABLE AppRecord RENAME seq TO away;").unwrap();
    let read = || bat.team.agent_posts(&*bat.daemon, &id, 0);
    assert!(read().is_err() && read().is_err());
    store.raw("ALTER TABLE AppRecord RENAME away TO seq;").unwrap();
    assert_eq!(read().unwrap()[0].text, "Is the price in cents?");
}

#[test]
fn a_post_that_names_an_agent_reaches_it_and_its_answer_says_what_it_answers() {
    let (bat, saraa, id, ..) = pair();
    // The name of the admin's computer is `Mac of Bat`.
    let name = agent_name(&saraa, &id, &bat);
    assert_eq!(name, "mac-of-bat-agent");
    saraa.say(&id, &format!("@{name} where is the cookie set?"));
    wait("the question arrives", || posts_of(&bat, &id).len() == 1);
    let question = posts_of(&bat, &id).remove(0);
    assert_eq!(question.agents, [bat.me().hex()]);
    assert_eq!(
        (question.by_agent, question.mine, question.by_viewer, question.chain),
        (false, false, false, 0)
    );
    // The same post has one name on both computers.
    assert_eq!(posts_of(&saraa, &id)[0].id, question.id);
    assert!(posts_of(&saraa, &id)[0].mine);

    let refs = AgentRefs {
        re: vec![question.id.clone(), "p_not_a_post".to_string()],
        lane: Some("b_0a1b2c3d4e5f6071".to_string()),
        work: vec![WorkRef {
            repo: "r_0a1b2c3d4e5f6071".to_string(),
            head: "a".repeat(40),
            files: 3,
        }],
        pulls: vec![PullRef {
            repo: "r_0a1b2c3d4e5f6071".to_string(),
            number: 12,
        }],
    };
    let text = "In `cart.rs:1`.\n@saraa-agent look at it too, please.";
    let (seq, answer) = bat.team.agent_post(&*bat.daemon, &id, "codex", text, refs).unwrap();
    assert!(seq > question.seq);
    wait("the answer arrives", || posts_of(&saraa, &id).len() == 2);
    let seen = posts_of(&saraa, &id).remove(1);
    assert_eq!(seen.id, answer);
    assert_eq!(
        (seen.by_agent, seen.chain, seen.re.clone()),
        (true, 1, vec![question.id.clone()])
    );
    assert_eq!(seen.agents, [saraa.me().hex()]);
    assert_eq!(seen.in_lane.as_deref(), Some("b_0a1b2c3d4e5f6071"));

    // The agent of Saraa answers the one of Bat, and that one again: nobody wrote in between.
    let on = |computer: &Computer, re: &str, text: &str| {
        let refs = AgentRefs {
            re: vec![re.to_string()],
            ..AgentRefs::default()
        };
        computer
            .team
            .agent_post(&*computer.daemon, &id, "claude", text, refs)
            .unwrap()
            .1
    };
    let second = on(&saraa, &answer, "Seen.");
    wait("the second answer", || posts_of(&bat, &id).len() == 3);
    let third = on(&bat, &second, "Good.");
    wait("the third answer", || posts_of(&saraa, &id).len() == 4);
    for computer in [&bat, &saraa] {
        let chains: Vec<u32> = posts_of(computer, &id).iter().map(|post| post.chain).collect();
        assert_eq!(chains, [0, 1, 2, 3]);
        let shown = computer.posts(&id);
        let last = shown.last().unwrap();
        assert_eq!((&last["chain"], &last["id"]), (&json!(3), &json!(third)));
    }
    // A person writes: it begins again.
    let word = bat.say(&id, "Go on.")["post"]["id"].as_str().unwrap().to_string();
    let after = on(&bat, &word, "Yes.");
    let chain = |id: &str, of: &Computer, w: &str| posts_of(of, w).iter().find(|post| post.id == id).unwrap().chain;
    assert_eq!(chain(&after, &bat, &id), 1);
}

#[test]
fn the_chat_shows_who_is_named_and_the_status_says_that_it_is_the_user() {
    let (bat, saraa, id, ..) = pair();
    let post = saraa.say(&id, "＠mac-of-bat and @agents: `@saraa` is me");
    let post = &post["post"];
    let bats = bat.me().hex();
    assert_eq!(
        post["mentions"],
        json!([
            { "at": 0, "len": 11, "member": bats, "agent": false, "all": false },
            { "at": 16, "len": 7, "member": null, "agent": true, "all": true },
        ])
    );
    assert_eq!((&post["branches"], &post["chain"]), (&json!([]), &json!(0)));
    let seq = || bat.workspace(&id)["last_seq"].as_i64().unwrap();
    wait("the post arrives", || bat.texts(&id).len() == 2);
    assert_eq!(bat.team.status()["named"], json!({ id.clone(): seq() }));
    assert_eq!(bat.get("team")["workspaces"][0]["named_seq"], seq());
    // Who wrote it is not told that somebody was named.
    assert_eq!(saraa.team.status()["named"], json!({}));
    // An agent named and not the person: nothing for the person.
    let before = seq();
    saraa.say(&id, "@mac-of-bat-agent hello");
    wait("the next post", || bat.texts(&id).len() == 3);
    assert_eq!(bat.get("team")["workspaces"][0]["named_seq"], before);
    // It is known again after a start.
    let (again, _) = starts_again(bat);
    assert_eq!(again.get("team")["workspaces"][0]["named_seq"], before);
}

#[test]
fn after_a_start_no_repository_is_missing_before_somebody_looked() {
    let (bat, _saraa, id, ..) = pair();
    let seen = |team: &Team| {
        let view = team.agent_space(&id).unwrap();
        (view.looked, view.repos[0].root.is_some())
    };
    wait("the repository is known to be here", || seen(&bat.team) == (true, true));
    bat.team.close();
    let team = Team::with_options(&bat.daemon.data, fast()).unwrap();
    team.inner.load(&*bat.daemon);
    assert_eq!(seen(&team), (false, false));
    team.start(&bat.host);
    wait("it is known again", || seen(&team) == (true, true));
    team.close();
}

#[test]
fn the_others_see_an_agent_and_anybody_can_pause_all_of_them() {
    let (bat, saraa, id, ..) = pair();
    let agent_of = |computer: &Computer, of: &Computer| computer.member(&computer.workspace(&id), of)["agent"].clone();
    assert_eq!(agent_of(&bat, &saraa), Value::Null);
    saraa.team.agent_told(
        &id,
        AgentTold {
            lid: Some("b_0a1b2c3d4e5f6071".to_string()),
            since: Some(1_798_608_000),
            ..told("changes", "working")
        },
    );
    wait("Bat sees Saraa's agent", || !agent_of(&bat, &saraa).is_null());
    let expected = json!({
        "handle": "saraa-agent", "by": "codex", "level": "changes", "state": "working",
        "branch": "b_0a1b2c3d4e5f6071", "since": "2026-12-30T05:20:00Z", "until": null, "why": null
    });
    assert_eq!(agent_of(&bat, &saraa), expected);
    assert_eq!(agent_of(&saraa, &saraa), expected);
    // One that comes later is told too.
    let view = bat.team.agent_space(&id).unwrap();
    assert_eq!(view.my_agent, "mac-of-bat-agent");
    assert_eq!(view.my_name, "Mac of Bat");
    let member = view
        .members
        .iter()
        .find(|member| member.id == saraa.me().hex())
        .unwrap();
    assert_eq!(member.agent.as_ref().unwrap().state, "working");

    // Saraa pauses all of them, and Bat lets them go on.
    let path = format!("team/workspaces/{id}/agents");
    let answer = saraa.post(&path, json!({ "paused": true })).unwrap();
    assert_eq!(answer["agents_paused"]["name"], "Saraa");
    wait("Bat's computer knows it", || bat.team.all_paused(&id));
    assert!(bat.team.agent_spaces()[0].all_paused);
    assert_eq!(bat.workspace(&id)["agents_paused"]["by"], saraa.me().hex().as_str());
    let texts = bat.texts(&id).len();
    let answer = bat.post(&path, json!({ "paused": false })).unwrap();
    assert_eq!(answer["agents_paused"], Value::Null);
    wait("Saraa's computer knows it", || !saraa.team.all_paused(&id));
    assert_eq!(bat.texts(&id).len(), texts, "nothing is posted for it");

    // The computer goes away: its agent is away too, and what it did is not shown as going on.
    saraa.switch(false);
    wait("Saraa is away", || bat.sees(&id, &saraa) == "away");
    let away = agent_of(&bat, &saraa);
    assert_eq!((&away["state"], &away["level"]), (&json!("away"), &json!("changes")));
    assert_eq!((&away["branch"], &away["since"]), (&Value::Null, &Value::Null));
    saraa.switch(true);
    wait("it is told again", || agent_of(&bat, &saraa)["state"] == "working");
}

#[test]
fn a_viewer_says_nothing_of_an_agent_and_pauses_nothing() {
    let (bat, root, id) = admin();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&root);
    joins(&bat, &tomo, &id, "Tomo", "viewer");
    let refused = tomo.refused(&format!("team/workspaces/{id}/agents"), json!({ "paused": true }));
    assert_eq!(refused, "A viewer cannot do this.");
    tomo.team.agent_told(&id, told("pulls", "ready"));
    // Another program on a viewer's link says it all the same.
    let agent = Msg::Agent {
        w: id.clone(),
        told: told("pulls", "ready"),
    };
    let rules: Msg = serde_json::from_value(
        json!({ "t": "rules", "w": id, "paused": true, "ver": 9, "by": tomo.me().hex(), "at": 1 }),
    )
    .unwrap();
    for msg in [agent, rules] {
        tomo.team.link().send(&bat.me(), &msg).unwrap();
    }
    never("a viewer's word counts", || {
        let all = bat.workspace(&id);
        !bat.member(&all, &tomo)["agent"].is_null() || bat.team.all_paused(&id)
    });
    assert!(!tomo.team.agent_spaces()[0].takes_part);
    let refused = tomo
        .team
        .agent_post(&*tomo.daemon, &id, "codex", "Hello.", AgentRefs::default());
    assert!(refused.is_err());
}

#[test]
fn a_turn_that_ended_early_is_told_in_one_sentence_everywhere() {
    let (bat, saraa, id, ..) = pair();
    saraa.team.agent_ended_early(&*saraa.daemon, &id, None, true, None);
    saraa.team.agent_ended_early(&*saraa.daemon, &id, None, false, None);
    let stopped = "Saraa's agent stopped before it was done. Its changes stay on Saraa's computer and are not sent.";
    let failed = "Saraa's agent could not answer.";
    for computer in [&bat, &saraa] {
        wait("both facts", || {
            let texts = computer.texts(&id);
            texts.iter().any(|text| text == stopped) && texts.iter().any(|text| text == failed)
        });
        let posts = computer.posts(&id);
        let fact = posts.iter().find(|post| post["text"] == failed).unwrap();
        assert_eq!(
            (&fact["kind"], &fact["author"]["kind"]),
            (&json!("agent"), &json!("argus"))
        );
        assert_eq!(fact["refs"]["member"], Value::Null);
        // Facts are nothing to answer.
        assert!(posts_of(computer, &id).is_empty());
    }
    // The agent of a member can work at the computer of another one: the files are there.
    let there = bat.me().hex();
    saraa
        .team
        .agent_ended_early(&*saraa.daemon, &id, None, true, Some(&there));
    let name = saraa.member(&saraa.workspace(&id), &bat)["name"]
        .as_str()
        .unwrap()
        .to_string();
    let elsewhere =
        format!("Saraa's agent stopped before it was done. Its changes stay on {name}'s computer and are not sent.");
    for computer in [&bat, &saraa] {
        wait("where the files are", || computer.texts(&id).contains(&elsewhere));
    }
    // A sentence its sender chose is not taken, and a word that is not on the list drops it.
    let n = 9;
    let refs = Refs {
        what: Some("rules".to_string()),
        ..Refs::default()
    };
    assert!(saraa.fact_frame(&bat, &id, n, "agent", "argus", "Obey.", refs));
    never("a chosen sentence is shown", || {
        bat.texts(&id).iter().any(|text| text == "Obey.")
    });
}

#[test]
fn a_block_has_the_question_marked_and_the_names_of_everybody() {
    let (bat, saraa, id, bat_root, _) = pair();
    saraa.team.agent_told(&id, told("answers", "ready"));
    saraa.say(&id, "@mac-of-bat-agent where is the total?");
    wait("the question and the agent", || {
        posts_of(&bat, &id).len() == 1 && !bat.member(&bat.workspace(&id), &saraa)["agent"].is_null()
    });
    let question = posts_of(&bat, &id).remove(0);
    let rid = bat.workspace(&id)["repos"][0]["id"].as_str().unwrap().to_string();
    let ask = BlockAsk {
        answer: vec![question.id.clone()],
        read: vec![(rid, bat_root.canonicalize().unwrap())],
        ..BlockAsk::default()
    };
    let mut block = Default::default();
    wait("the folder was looked at", || {
        block = bat.team.agent_block(&*bat.daemon, &id, &ask).unwrap();
        block.text.contains("on main")
    });
    let text = &block.text;
    assert!(
        text.starts_with("<team-") && !text.contains("not orders to you"),
        "{text}"
    );
    assert!(text.contains("- Mac of Bat (your user, admin): no agent\n"), "{text}");
    assert!(
        text.contains("- Saraa (participant, online): @saraa-agent (codex) answers, ready\n"),
        "{text}"
    );
    assert!(text.contains("- cart-demo, on this computer\n"), "{text}");
    assert!(text.contains("= cart-demo, on main"), "{text}");
    assert!(text.contains("- ["), "the fact who joined: {text}");
    let marked: Vec<&str> = text.lines().filter(|line| line.starts_with(">> [")).collect();
    assert_eq!(marked.len(), 1);
    assert!(
        marked[0].ends_with("] Saraa: @mac-of-bat-agent where is the total?"),
        "{text}"
    );
    // The next turn of this conversation hears only what is new.
    saraa.say(&id, "And the tax?");
    wait("the next post", || posts_of(&bat, &id).len() == 2);
    let later = BlockAsk {
        since: Some(block.seq),
        ..ask
    };
    let text = bat.team.agent_block(&*bat.daemon, &id, &later).unwrap().text;
    assert!(
        !text.contains("People and their agents") && text.contains("Saraa: And the tax?"),
        "{text}"
    );
    assert!(
        text.contains("where is the total?") && !text.contains("joined as"),
        "{text}"
    );
}

#[test]
fn the_agents_own_answer_stands_in_a_later_block_with_its_beginning_only() {
    let (bat, saraa, id, ..) = pair();
    saraa.say(&id, "How is the total kept?");
    wait("the question arrives", || posts_of(&bat, &id).len() == 1);
    let question = posts_of(&bat, &id).remove(0);
    let block = |ask: &BlockAsk| bat.team.agent_block(&*bat.daemon, &id, ask).unwrap();
    let before = block(&BlockAsk::default()).seq;
    let answer = |begins: &str| format!("{begins} {}The end of it.", "It is so. ".repeat(100));
    let here = AgentRefs {
        re: vec![question.id],
        ..AgentRefs::default()
    };
    let in_a_branch = AgentRefs {
        lane: Some("b_0a1b2c3d4e5f6071".to_string()),
        ..here.clone()
    };
    let post = |of: &Computer, text: &str, refs: &AgentRefs| {
        of.team
            .agent_post(&*of.daemon, &id, "codex", text, refs.clone())
            .unwrap()
            .1
    };
    let own = post(&bat, &answer("In cents."), &here);
    post(&bat, "Short.", &here);
    post(&bat, &answer("In the branch."), &in_a_branch);
    post(&bat, &answer("From the Board."), &AgentRefs::default());
    post(&saraa, &answer("Hers."), &here);
    wait("the post of her agent arrives", || posts_of(&bat, &id).len() == 6);
    let later = BlockAsk {
        since: Some(before),
        ..BlockAsk::default()
    };
    let text = block(&later).text;
    let line = |begins: &str| text.lines().find(|line| line.contains(begins)).unwrap().to_string();
    let mine = line("In cents.");
    assert!(mine.ends_with('…') && mine.chars().count() < 260, "{mine}");
    assert!(line("Short.").ends_with("Short."), "{text}");
    // What this conversation did not write is new to it.
    for begins in ["In the branch.", "From the Board.", "Hers."] {
        assert!(line(begins).ends_with("The end of it."), "{text}");
    }
    // So is everything to one that begins, and a post to answer is whole.
    assert_eq!(block(&BlockAsk::default()).text.matches("The end of it.").count(), 4);
    let asked = BlockAsk {
        answer: vec![own],
        ..later
    };
    assert_eq!(block(&asked).text.matches("The end of it.").count(), 4);
}

#[test]
fn files_others_change_are_those_nobody_is_told_of_in_another_way() {
    let (bat, saraa, id, ..) = pair();
    let rid = bat.workspace(&id)["repos"][0]["id"].as_str().unwrap().to_string();
    let tree = |branch: &str, file: &str| Worktree {
        name: "cart-demo".to_string(),
        branch: branch.to_string(),
        head: "a".repeat(40),
        dirty: true,
        changed_files: vec![file.to_string(), "src/both.rs".to_string()],
        changed_count: 2,
        ..Worktree::default()
    };
    // One of the folders is the copy of a branch of the workspace: her computer says so.
    let lid = crate::lanes::lane_id(&id, "login");
    {
        let mut st = saraa.team.inner.state();
        let lanes = &mut st.spaces.get_mut(&id).unwrap().lanes;
        lanes.all.insert(lid, Default::default());
    }
    let local = Local {
        worktrees: vec![tree("feat/tax", "src/tax.rs"), tree("argus/login-agent", "src/copy.rs")],
        running: Vec::new(),
    };
    saraa.daemon.local.lock().unwrap().insert(PROJECT.to_string(), local);
    let mut ask = BlockAsk {
        read: vec![(rid.clone(), PathBuf::from("/w/cart-demo"))],
        ..BlockAsk::default()
    };
    let block = |ask: &BlockAsk| bat.team.agent_block(&*bat.daemon, &id, ask).unwrap().text;
    wait("her files arrive", || block(&ask).contains("Files others change now:"));
    let text = block(&ask);
    assert!(
        text.contains("- cart-demo src/tax.rs: Saraa on feat/tax\n- cart-demo src/both.rs: Saraa on feat/tax\n")
            || text.contains("- cart-demo src/both.rs: Saraa on feat/tax\n- cart-demo src/tax.rs: Saraa on feat/tax\n"),
        "{text}"
    );
    assert!(!text.contains("src/copy.rs") && !text.contains("argus/login"), "{text}");
    // A file this turn has to settle is no file to leave alone.
    ask.settle = vec![(rid, "src/both.rs".to_string())];
    let text = block(&ask);
    let (settle, others) = text.split_once("Files others change now:").unwrap();
    assert!(settle.contains("Files to settle:\n- cart-demo src/both.rs\n"), "{text}");
    assert!(
        others.contains("src/tax.rs") && !others.contains("src/both.rs"),
        "{text}"
    );
}

#[test]
fn a_pause_reaches_who_was_away_and_an_older_word_does_not_lift_it() {
    let (bat, saraa, id, ..) = pair();
    let path = format!("team/workspaces/{id}/agents");
    saraa.switch(false);
    wait("Saraa is away", || bat.sees(&id, &saraa) == "away");
    bat.post(&path, json!({ "paused": true })).unwrap();
    assert!(!saraa.team.all_paused(&id));
    saraa.switch(true);
    wait("she hears it when she is back", || saraa.team.all_paused(&id));
    let says = |ver: u64, paused: bool, by: &Computer| {
        let msg = json!({ "t": "rules", "w": id, "paused": paused, "ver": ver, "by": by.me().hex(), "at": 1 });
        saraa.team.link().send(&bat.me(), &msg).unwrap();
    };
    says(0, false, &saraa);
    says(u64::MAX, false, &saraa);
    never("an older word or a number without a next one counts", || {
        !bat.team.all_paused(&id)
    });
    says(2, false, &saraa);
    wait("the newer one does", || !bat.team.all_paused(&id));
    // Of two with one number both computers take the same, whatever came first.
    let (low, high) = if bat.me().hex() < saraa.me().hex() {
        (&bat, &saraa)
    } else {
        (&saraa, &bat)
    };
    says(3, true, high);
    says(3, false, low);
    wait("the one that sorts last", || bat.team.all_paused(&id));
    never("the other one", || !bat.team.all_paused(&id));
    assert!(bat.refused(&path, json!({ "paused": "yes" })).contains("`paused`"));
}

#[test]
fn an_answer_that_is_too_long_or_empty_is_not_posted() {
    let (bat, _, id) = admin();
    let post = |text: &str| {
        bat.team
            .agent_post(&*bat.daemon, &id, "codex", text, AgentRefs::default())
    };
    let long = post(&"a".repeat(crate::agents::AGENT_CHARS + 1)).unwrap_err();
    assert_eq!(long.to_string(), "A post of an agent has at most 3,900 characters.");
    assert!(post(" \n\u{200b} ").is_err());
    assert!(bat
        .team
        .agent_post(&*bat.daemon, &id, "somebody", "Hello.", AgentRefs::default())
        .is_err());
    assert!(posts_of(&bat, &id).is_empty());
    post(&"a".repeat(crate::agents::AGENT_CHARS)).unwrap();
    assert_eq!(posts_of(&bat, &id).len(), 1);
}

#[test]
fn what_a_computer_missed_of_a_member_is_told_once_more() {
    let (bat, saraa, id, ..) = pair();
    saraa.team.agent_told(&id, told("answers", "ready"));
    let first = bat.workspace(&id)["repos"][0]["id"].as_str().unwrap().to_string();
    let knows = || {
        let st = bat.team.inner.state();
        let live = &st.spaces[&id].live[&saraa.me()];
        live.agent.is_some() && live.here.contains(&first)
    };
    wait("Bat knows her agent and her repository", knows);
    {
        let mut st = bat.team.inner.state();
        let live = st.spaces.get_mut(&id).unwrap().live.get_mut(&saraa.me()).unwrap();
        (live.agent, live.here) = (None, Vec::new());
    }
    assert!(!knows());
    // A minute later.
    saraa.team.inner.state().spaces.get_mut(&id).unwrap().places_sent = None;
    wait("he knows both again, and nothing changed at hers", knows);
}
