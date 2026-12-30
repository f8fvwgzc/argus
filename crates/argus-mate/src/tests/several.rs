//! Several agents that one post names: one after the other, and of all agents three at a time.

use super::*;

/// Rounds of every computer.
fn all(fakes: &[Arc<Fake>]) {
    fakes.iter().for_each(|fake| fake.round());
}

#[test]
fn named_agents_start_in_the_order_of_the_post() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let fakes = ["Bat", "Saraa", "Tomo"].map(|name| Fake::at(&team, name, "answers"));
    let [bat, saraa, tomo] = &fakes;
    team.write("Dorj", "@saraa-agent @bat-agent and @tomo-agent build the login");
    bat.round();
    tomo.round();
    assert!(bat.runs().is_empty() && tomo.runs().is_empty());
    assert_eq!(bat.codes(), ["order"]);
    let agent = bat.agent();
    assert_eq!(
        agent["waiting"][0]["why"],
        json!("It starts after Saraa's agent, which was named first.")
    );
    // Bat's agent reads what Saraa's agent said, and Tomo's what both said.
    saraa.says(|_, _| answers("I take the api."));
    saraa.round();
    tomo.round();
    assert!(tomo.runs().is_empty());
    bat.says(|_, _| answers("Then I take the web."));
    bat.round();
    assert!(bat.last().prompt.contains("Saraa: I take the api."));
    tomo.round();
    assert!(tomo.last().prompt.contains("Bat: Then I take the web."));
    // Nobody had to wait for a clock.
    assert_eq!(team.now(), START);
}

#[test]
fn nobody_waits_longer_than_two_minutes_for_another() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let bat = Fake::at(&team, "Bat", "answers");
    let _others = ["Saraa", "Tomo"].map(|name| Fake::at(&team, name, "answers"));
    team.write("Dorj", "@saraa-agent @tomo-agent @bat-agent who knows it?");
    bat.round();
    team.pass(239);
    bat.round();
    assert!(bat.runs().is_empty());
    let why = &bat.agent()["waiting"][0]["why"];
    assert_eq!(why, &json!("It starts after Tomo's agent, which was named first."));
    team.pass(1);
    bat.round();
    assert_eq!(bat.runs().len(), 1);
}

#[test]
fn an_agent_that_cannot_start_is_passed_over() {
    for reason in ["off", "away", "paused", "limit", "older"] {
        let team = Team::new(&["Bat", "Saraa", "Dorj"]);
        let bat = Fake::at(&team, "Bat", "answers");
        let saraa = Fake::at(&team, "Saraa", "answers");
        let told = |standing: Standing| {
            let mut all = team.told.lock().unwrap();
            all.get_mut("m_saraa").unwrap().standing = standing;
        };
        match reason {
            "off" => {
                saraa.choose(json!({"level": "off"}));
                saraa.round();
            }
            "away" => team.away.lock().unwrap().push("Saraa".into()),
            "paused" => told(Standing::Paused),
            "limit" => told(Standing::Limit),
            _ => drop(team.told.lock().unwrap().remove("m_saraa")),
        }
        team.write("Dorj", "@saraa-agent @bat-agent who knows it?");
        bat.round();
        assert_eq!(bat.runs().len(), 1, "{reason}");
    }
}

#[test]
fn of_all_agents_three_start_at_a_time() {
    const NAMES: [&str; 8] = ["Bat", "Saraa", "Tomo", "Dorj", "Anu", "Emi", "Oyun", "Ken"];
    let team = Team::new(&NAMES);
    let fakes = NAMES.map(|name| Fake::at(&team, name, "answers"));
    fakes[7].choose(json!({"level": "off"}));
    fakes[7].round();
    team.write("Bat", "@agents who knows why the login fails?");
    let ran = |fakes: &[Arc<Fake>]| fakes.iter().filter(|fake| !fake.runs().is_empty()).count();
    all(&fakes);
    assert_eq!(ran(&fakes), 3);
    let waits = fakes.iter().find(|fake| fake.codes() == ["order"]).unwrap();
    let why = waits.agent()["waiting"][0]["why"].as_str().unwrap().to_string();
    assert!(
        why.starts_with("It starts after ") && why.ends_with("'s agent."),
        "{why}"
    );
    // The others read the first answers, and most have nothing to add.
    for fake in fakes.iter() {
        fake.says(|_, run| match run.prompt.contains("The cookie is set") {
            true => answers("NOTHING TO ADD"),
            false => answers("It is the cookie."),
        });
    }
    team.pass(119);
    all(&fakes);
    assert_eq!(ran(&fakes), 3);
    team.pass(1);
    all(&fakes);
    assert_eq!(ran(&fakes), 6);
    team.pass(120);
    all(&fakes);
    assert_eq!(ran(&fakes), 7);
    assert_eq!(team.said().len(), 3);
    let quiet = fakes.iter().filter(|fake| {
        let turns = fake.turns();
        turns.first().is_some_and(|turn| turn["state"] == json!("nothing"))
    });
    assert_eq!(quiet.count(), 4);
}

#[test]
fn an_agent_does_not_start_all_others() {
    let team = Team::new(&["Bat", "Saraa"]);
    let bat = Fake::at(&team, "Bat", "answers");
    team.add("Saraa", "@agents who is free?", true, None, &[], team.now());
    bat.round();
    assert!(bat.runs().is_empty());
}

#[test]
fn in_a_team_of_two_both_start_at_once() {
    let team = Team::new(&["Bat", "Saraa"]);
    let fakes = ["Bat", "Saraa"].map(|name| Fake::at(&team, name, "answers"));
    team.write("Bat", "@agents who knows why the login fails?");
    all(&fakes);
    assert!(fakes.iter().all(|fake| fake.runs().len() == 1));
}

#[test]
fn nobody_who_writes_a_lot_keeps_the_others_waiting() {
    let team = Team::new(&["Bat", "Saraa", "Tomo"]);
    let bat = Fake::at(&team, "Bat", "changes");
    for n in 0..150 {
        let branch = ["", "#login ", "#prices "][n % 3];
        team.write("Tomo", &format!("@bat-agent {branch}question {n}"));
    }
    let hers = team.write("Saraa", "@bat-agent is it in cents?");
    bat.tick();
    // Of all that came at once hers is answered by the first run that answers.
    let first = bat.asked.lock().unwrap()[0].clone();
    assert_eq!((first.answer.len(), first.answer.last()), (5, Some(&hers.id)));
    let agent = bat.agent();
    let waiting = agent["waiting"].as_array().unwrap();
    assert!(waiting.len() <= 100);
    // What was let go is the oldest of his.
    assert!(waiting
        .iter()
        .all(|waiting| waiting["text"] != json!("@bat-agent question 0")));
}
