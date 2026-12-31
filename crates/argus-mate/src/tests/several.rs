//! Several agents that one post names: all of them start at the same time, and each works out
//! alone which part is its own.

use super::*;

/// Rounds of every computer.
fn all(fakes: &[Arc<Fake>]) {
    fakes.iter().for_each(|fake| fake.round());
}

/// `asks {count} agents … do part {place}` of the last prompt.
fn part(fake: &Fake) -> Option<(usize, usize)> {
    let prompt = fake.last().prompt;
    let after = |words: &str| {
        let rest = &prompt[prompt.find(words)? + words.len()..];
        rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    };
    Some((after("A marked post asks ")?, after(", do part ")?))
}

#[test]
fn named_agents_start_at_the_same_time() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let fakes = ["Bat", "Saraa", "Tomo"].map(|name| Fake::at(&team, name, "answers"));
    let [bat, saraa, tomo] = &fakes;
    team.write("Dorj", "@saraa-agent @bat-agent and @tomo-agent build the login");
    // None of them has answered when the others begin: the last one that is named goes first.
    for fake in [tomo, bat, saraa] {
        assert_eq!(fake.mate.inner.tick(&**fake).len(), 1);
        assert!(fake.codes().is_empty(), "{:?}", fake.codes());
    }
    assert!(team.said().is_empty());
    assert_eq!(team.now(), START);
}

#[test]
fn each_of_several_agents_knows_its_part() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let fakes = ["Bat", "Saraa", "Tomo"].map(|name| Fake::at(&team, name, "answers"));
    let [bat, saraa, tomo] = &fakes;
    team.write("Dorj", "@saraa-agent @bat-agent and @tomo-agent build the login");
    all(&fakes);
    assert_eq!(
        [saraa, bat, tomo].map(|fake| part(fake)),
        [(3, 1), (3, 2), (3, 3)].map(Some)
    );
    // One that is asked alone hears nothing of others, also when a person is named with it.
    team.write("Dorj", "@bat-agent and @saraa who knows it?");
    bat.round();
    assert_eq!(part(bat), None);
    assert!(!bat.last().prompt.contains("at the same time"));
}

#[test]
fn an_agent_that_cannot_start_has_no_part() {
    for reason in ["off", "away", "paused", "limit", "older"] {
        let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
        let bat = Fake::at(&team, "Bat", "answers");
        let saraa = Fake::at(&team, "Saraa", "answers");
        let _tomo = Fake::at(&team, "Tomo", "answers");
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
        team.write("Dorj", "@saraa-agent @tomo-agent @bat-agent build it");
        bat.round();
        assert_eq!(part(&bat), Some((2, 2)), "{reason}");
        // The only one that is left does all of it.
        team.write("Dorj", "@saraa-agent @bat-agent build it");
        bat.round();
        assert_eq!((bat.runs().len(), part(&bat)), (2, None), "{reason}");
    }
}

#[test]
fn all_agents_start_at_the_same_time() {
    const NAMES: [&str; 8] = ["Bat", "Saraa", "Tomo", "Dorj", "Anu", "Emi", "Oyun", "Ken"];
    let team = Team::new(&NAMES);
    let fakes = NAMES.map(|name| Fake::at(&team, name, "answers"));
    fakes[7].choose(json!({"level": "off"}));
    fakes[7].round();
    team.write("Bat", "@agents who knows why the login fails?");
    all(&fakes);
    let mut parts: Vec<_> = fakes[..7].iter().map(|fake| part(fake).unwrap()).collect();
    parts.sort_unstable();
    // Each has a part of its own, without a word between them.
    assert_eq!(parts, (1..=7).map(|n| (7, n)).collect::<Vec<_>>());
    assert!(fakes[7].runs().is_empty());
    assert_eq!((team.said().len(), team.now()), (7, START));
}

#[test]
fn two_agents_that_an_agent_asks_start_at_the_same_time() {
    let team = Team::new(&["Bat", "Saraa", "Tomo", "Dorj"]);
    let fakes = ["Bat", "Saraa", "Tomo"].map(|name| Fake::at(&team, name, "answers"));
    let [bat, saraa, tomo] = &fakes;
    bat.says(|_, _| answers("I need two facts.\n@saraa-agent who reads the cookie?\n@tomo-agent who sets it?"));
    team.write("Dorj", "@bat-agent why does the login fail?");
    bat.round();
    for fake in [tomo, saraa] {
        assert_eq!(fake.mate.inner.tick(&**fake).len(), 1);
    }
    assert_eq!(team.said().len(), 1);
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
