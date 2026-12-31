//! What is said about agents, state by state.

use super::*;
use crate::api::team::Author;
use crate::api::workspace::{Branch, BranchMention, BranchRepo, MemberAgent, Mention, Paused, Repo, Waiting, branch};
use crate::ui::widgets::LocalTime;

/// 14:02 of the day the tests are on.
const NOW: i64 = 1_767_103_320;

fn utc(at: i64) -> Option<LocalTime> {
    let day = at.div_euclid(86_400) - NOW.div_euclid(86_400);
    Some(LocalTime {
        year: 2026,
        month: 12,
        day: (30 + day) as u32,
        hour: (at.rem_euclid(86_400) / 3_600) as u32,
        minute: (at.rem_euclid(3_600) / 60) as u32,
        second: 0,
    })
}

/// `minutes` before [`NOW`], as the engine writes a time.
fn ago(minutes: i64) -> String {
    let at = NOW - minutes * 60;
    let (hour, minute, second) = (
        at.rem_euclid(86_400) / 3_600,
        at.rem_euclid(3_600) / 60,
        at.rem_euclid(60),
    );
    let day = 30 + at.div_euclid(86_400) - NOW.div_euclid(86_400);
    format!("2025-12-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn member(id: &str, name: &str, may: &str, state: &str) -> Member {
    Member {
        id: id.into(),
        name: name.into(),
        handle: id.into(),
        me: id == "bat",
        state: "online".into(),
        agent: Some(MemberAgent {
            handle: format!("{id}-agent"),
            level: may.into(),
            state: state.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn shop(members: Vec<Member>) -> Workspace {
    Workspace {
        name: "shop".into(),
        members,
        repos: ["web", "api"]
            .map(|name| Repo {
                id: format!("r_{name}"),
                name: name.into(),
                ..Default::default()
            })
            .into(),
        branches: vec![Branch {
            id: "b_1".into(),
            name: "fix-login".into(),
            state: branch::OPEN.into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn post(n: i64, minutes: i64, by: (&str, &str), names: &[&str], re: &[&str]) -> Post {
    Post {
        seq: n,
        id: format!("p_{n}"),
        at: ago(minutes),
        kind: "note".into(),
        author: Author {
            member: by.0.into(),
            kind: by.1.into(),
            ..Default::default()
        },
        mentions: names
            .iter()
            .map(|name| Mention {
                agent: true,
                all: *name == "agents",
                member: (*name != "agents").then(|| name.to_string()),
                ..Default::default()
            })
            .collect(),
        refs: team::Refs {
            re: re.iter().map(|id| id.to_string()).collect(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn the_button_of_the_own_agent_says_what_it_may_and_when_it_needs_its_owner() {
    let say = |chosen: bool, may: &str, state: &str| label(chosen, may, state);
    // Nobody chose yet, or it is off: the same words, they lead to the choice.
    assert_eq!(say(false, "", "off").text, "Turn on my agent");
    assert_eq!(say(false, "changes", "ready").text, "Turn on my agent");
    assert_eq!(say(true, "off", "off").text, "Turn on my agent");
    assert_eq!(say(true, "answers", "ready").text, "My agent: answers");
    assert_eq!(say(true, "changes", "ready").text, "My agent: changes code");
    assert_eq!(say(true, "pulls", "paused").text, "My agent: opens pull requests");
    let works = say(true, "changes", "working");
    assert_eq!(
        (works.text, works.dot, works.asks),
        ("My agent works", Some(DotState::Working), false)
    );
    assert_eq!(say(true, "changes", "waiting").text, "My agent waits");
    assert_eq!(say(true, "changes", "limit").text, "My agent is at its limit");
    let stuck = say(true, "changes", "not_ready");
    assert!(stuck.asks && stuck.text == "My agent cannot run");
}

#[test]
fn an_agent_that_was_asked_has_a_row_until_it_answered() {
    let rows = |members: Vec<Member>, posts: &[Post]| -> Vec<String> {
        let shop = shop(members);
        statuses(&shop, posts, NOW, &utc)
            .into_iter()
            .map(|row| row.text)
            .collect()
    };
    let person = ("bat", "person");
    let asked = [post(1, 1, person, &["saraa"], &[])];
    let ready = || {
        vec![
            member("bat", "Bat", "off", "off"),
            member("saraa", "Saraa", "answers", "ready"),
        ]
    };
    assert_eq!(rows(ready(), &asked), ["Saraa's agent starts in a moment."]);
    // It answered this post, or a turn of it ended early and Argus said so.
    let answered = [asked[0].clone(), post(2, 0, ("saraa", "agent"), &[], &["p_1"])];
    assert!(rows(ready(), &answered).is_empty());
    let ended = Post {
        kind: "agent".into(),
        ..post(2, 0, ("saraa", "argus"), &[], &["p_1"])
    };
    assert!(rows(ready(), &[asked[0].clone(), ended]).is_empty());
    // An answer to somebody else is none.
    let other = [asked[0].clone(), post(2, 0, ("saraa", "agent"), &[], &["p_0"])];
    assert_eq!(rows(ready(), &other).len(), 1);
    // Ready for a while and silent: nothing more is known.
    assert!(rows(ready(), &[post(1, 5, person, &["saraa"], &[])]).is_empty());
    // Nobody was asked, and nobody works.
    assert!(rows(ready(), &[post(1, 1, person, &[], &[])]).is_empty());
}

#[test]
fn a_row_says_why_an_agent_does_not_answer() {
    let row = |member: Member, minutes: i64| {
        let shop = shop(vec![member]);
        let names = shop.members[0].id.clone();
        statuses(
            &shop,
            &[post(1, minutes, ("tomo", "person"), &[&names], &[])],
            NOW,
            &utc,
        )
        .pop()
    };
    let text = |member: Member| row(member, 5).map(|row| row.text).unwrap_or_default();
    assert_eq!(
        text(member("saraa", "Saraa", "off", "off")),
        "Saraa's agent is off. Only Saraa can switch it on."
    );
    let away = Member {
        state: "away".into(),
        ..member("saraa", "Saraa", "changes", "ready")
    };
    assert!(text(away.clone()).starts_with("Saraa's agent waits: Saraa's computer is away."));
    // After four hours the post does not wait any more.
    assert_eq!(row(away, 241), None);
    let mut limit = member("saraa", "Saraa", "changes", "limit");
    limit.agent.as_mut().unwrap().until = Some(ago(-60));
    assert_eq!(text(limit), "Saraa's agent is at its limit. It goes on at 15:02.");
    assert_eq!(
        text(member("saraa", "Saraa", "changes", "not_ready")),
        "Saraa's agent cannot start on that computer now. Saraa sees why."
    );
    let mine = row(member("bat", "Bat", "off", "off"), 1).unwrap();
    assert_eq!(
        (mine.text.as_str(), mine.act),
        ("Your agent is off.", Some(Act::TurnOn))
    );
    // Whoever may only read cannot turn it on: nothing is offered.
    let viewer = |id, name, level| Member {
        role: "viewer".into(),
        ..member(id, name, level, "off")
    };
    let mine = row(viewer("bat", "Bat", "off"), 1).unwrap();
    assert_eq!(
        (mine.text.as_str(), mine.act),
        ("You are a viewer here. A viewer's agent is not used.", None)
    );
    for level in ["off", "answers"] {
        assert_eq!(
            text(viewer("dorj", "Dorj", level)),
            "Dorj is a viewer here. A viewer's agent is not used."
        );
    }
    let rounds = row(member("saraa", "Saraa", "changes", "rounds"), 1).unwrap();
    assert_eq!(rounds.act, Some(Act::GoOn("saraa-agent".into())));
}

#[test]
fn a_row_says_what_keeps_an_agent_from_starting_at_all() {
    let row = |member: Member, why: &str| {
        let mut member = member;
        member.agent.as_mut().unwrap().why = Some(why.into());
        let mut shop = shop(vec![member]);
        shop.branches[0].repos = vec![BranchRepo {
            repo: "r_api".into(),
            ..Default::default()
        }];
        let names = shop.members[0].id.clone();
        let mut asked = post(1, 5, ("dorj", "person"), &[&names], &[]);
        asked.branches = vec![BranchMention {
            id: "b_1".into(),
            ..Default::default()
        }];
        statuses(&shop, &[asked], NOW, &utc).pop().unwrap().text
    };
    let tomo = |why: &str| row(member("tomo", "Tomo", "changes", "waiting"), why);
    let mine = |why: &str| row(member("bat", "Bat", "changes", "waiting"), why);
    assert_eq!(
        tomo("repository"),
        "Tomo's agent waits: api is not connected on Tomo's computer."
    );
    assert_eq!(
        mine("repository"),
        "Your agent waits: api is not connected on this computer."
    );
    assert_eq!(
        tomo("old"),
        "Tomo's agent does not answer this by itself: the post is too old. Tomo can let it answer."
    );
    assert!(mine("old").ends_with("Answer now is under People."));
    assert_eq!(
        tomo("level"),
        "Tomo's agent waits: this needs more than Tomo lets it do."
    );
    assert_eq!(
        tomo("closed"),
        "Tomo's agent waits: the branch is closed. Reopen it to go on."
    );
    assert_eq!(tomo("branch"), "Tomo's agent waits. It answers when its turn comes.");
    // A reason of a later engine: that its turn comes is not promised.
    assert_eq!(tomo("weather"), "Tomo's agent waits.");
}

#[test]
fn the_agent_of_somebody_who_was_made_a_viewer_is_not_called_broken() {
    let tomo = member("tomo", "Tomo", "changes", agent::NOT_READY);
    let viewer = Member {
        role: "viewer".into(),
        ..tomo.clone()
    };
    let shop = shop(vec![tomo.clone(), viewer.clone()]);
    let beside = |member: &Member| beside_name(member, &shop, NOW, &utc).unwrap().1;
    assert_eq!(beside(&tomo), "agent cannot run now");
    assert_eq!(beside(&viewer), "a viewer's agent is not used");
}

#[test]
fn a_member_with_0_8_0_has_no_switch_to_be_asked_for() {
    let saraa = Member {
        version: 1,
        agent: None,
        ..member("saraa", "Saraa", "off", "off")
    };
    let shop = shop(vec![saraa]);
    let asked = [post(1, 5, ("bat", "person"), &["saraa"], &[])];
    let rows = statuses(&shop, &asked, NOW, &utc);
    assert_eq!(
        rows[0].text,
        "Saraa has Argus 0.8.0: no agent answers there until it is updated."
    );
}

#[test]
fn who_works_is_said_with_the_branch_and_the_time_and_the_own_run_can_be_stopped() {
    let mut works = member("saraa", "Saraa", "changes", "working");
    let told = works.agent.as_mut().unwrap();
    (told.branch, told.since) = (Some("b_1".into()), Some(ago(2)));
    let mine = member("bat", "Bat", "answers", "working");
    let shop = shop(vec![mine, works.clone()]);
    let rows = statuses(&shop, &[], NOW, &utc);
    assert_eq!(rows[0].text, "Your agent is writing an answer");
    assert_eq!(rows[0].act, Some(Act::Stop));
    assert_eq!(rows[1].text, "Saraa's agent is working on #fix-login · 2 min");
    assert_eq!(rows[1].act, None, "nobody stops the run of another");
    assert_eq!(
        beside_name(&works, &shop, NOW, &utc),
        Some((DotState::Working, "agent works on #fix-login · 2 min".into()))
    );
}

#[test]
fn everybody_was_asked_and_the_rows_stay_few() {
    let names = ["bat", "saraa", "tomo", "dorj", "ren", "anu", "zaya"];
    let mut members: Vec<Member> = names.map(|name| member(name, name, "answers", "ready")).into();
    members[1].agent.as_mut().unwrap().level = "off".into();
    let mut shop = shop(members);
    let asked = [post(1, 1, ("bat", "person"), &["agents"], &[])];
    let rows = statuses(&shop, &asked, NOW, &utc);
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[4].text, "2 more agents were asked.");
    assert!(
        !rows.iter().any(|row| row.text.contains("saraa")),
        "it is off: not meant"
    );
    // One sentence for all of them.
    shop.agents_paused = Some(Paused::default());
    let paused = statuses(&shop, &asked, NOW, &utc);
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].text, "All agents are paused. Nothing starts.");
}

#[test]
fn the_own_agent_says_in_one_line_how_it_stands() {
    let shop = shop(vec![member("bat", "Bat", "changes", "ready")]);
    let mine = |state: &str| MyAgent {
        chosen: true,
        level: "changes".into(),
        state: state.into(),
        per_hour: 10,
        per_day: 40,
        hour: 3,
        today: 12,
        ..Default::default()
    };
    let say = |mine: &MyAgent| my_state(mine, &shop, NOW, &utc);
    assert_eq!(say(&MyAgent::default()), "Off.");
    assert_eq!(
        say(&mine("ready")),
        "Ready. It starts when somebody writes @bat-agent or @agents."
    );
    let saraa = Who {
        name: "Saraa".into(),
        ..Default::default()
    };
    let turn = |kind: &str, branch: Option<&str>| TurnNow {
        kind: kind.into(),
        branch: branch.map(str::to_string),
        repos: vec!["r_api".into(), "r_web".into()],
        started_at: ago(0),
        asked_by: vec![saraa.clone()],
        ..Default::default()
    };
    let works = |turn: TurnNow| MyAgent {
        turn: Some(turn),
        ..mine("working")
    };
    assert_eq!(say(&works(turn("talk", None))), "Answers Saraa, since 14:02.");
    assert_eq!(
        say(&works(turn("work", Some("b_1")))),
        "Works in #fix-login (api, web) for Saraa, since 14:02."
    );
    assert_eq!(
        say(&works(turn("settle", Some("b_1")))),
        "Fixes a conflict in #fix-login (api, web), since 14:02."
    );
    let waits = MyAgent {
        waiting: vec![
            Waiting {
                why: "The conflict in #fix-login has to be fixed first.".into(),
                ..Default::default()
            };
            2
        ],
        ..mine("waiting")
    };
    assert_eq!(
        say(&waits),
        "2 posts wait. The conflict in #fix-login has to be fixed first."
    );
    // The sentence of the engine begins with the number: it is said once.
    let engine = MyAgent {
        why: Some("1 post waits. deploy is not connected on this computer.".into()),
        waiting: waits.waiting[..1].to_vec(),
        ..mine("waiting")
    };
    assert_eq!(say(&engine), "1 post waits. deploy is not connected on this computer.");
    let limit = MyAgent {
        hour: 10,
        until: Some(ago(-60)),
        ..mine("limit")
    };
    assert_eq!(
        say(&limit),
        "10 of 10 runs of this hour are used. The next one can start at 15:02."
    );
    let stuck = MyAgent {
        why: Some("Codex is not installed on this computer.".into()),
        ..mine("not_ready")
    };
    assert_eq!(say(&stuck), "Codex is not installed on this computer.");
    assert_eq!(runs(&mine("ready")), "3 of 10 runs this hour, 12 of 40 today");
    let mut shop = shop;
    let paused_by = |by: &str, name: &str| {
        Some(Paused {
            by: by.into(),
            name: name.into(),
            at: ago(0),
        })
    };
    shop.agents_paused = paused_by(&shop.own().expect("a row of the own").id.clone(), "Bat");
    let own = my_state(&mine("paused"), &shop, NOW, &utc);
    assert_eq!(own, "You paused all agents of this workspace.");
    shop.agents_paused = paused_by("another", "Saraa");
    let other = my_state(&mine("paused"), &shop, NOW, &utc);
    assert_eq!(other, "All agents of this workspace are paused by Saraa.");
}

#[test]
fn a_run_that_ended_says_what_came_of_it() {
    let shop = shop(Vec::new());
    let turn = |state: &str, seconds: i64, files: i64, branch: Option<&str>| Turn {
        state: state.into(),
        seconds,
        files,
        branch: branch.map(str::to_string),
        asked_by: vec![Who {
            name: "Saraa".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let say = |turn: &Turn| turn_line(turn, &shop);
    assert_eq!(say(&turn("answered", 14, 0, None)), "answered Saraa · 14 s");
    assert_eq!(
        say(&turn("worked", 260, 3, Some("b_1"))),
        "changed 3 files in #fix-login · 4 min"
    );
    assert_eq!(say(&turn("nothing", 9, 0, None)), "had nothing to add for Saraa · 9 s");
    assert_eq!(
        say(&turn("stopped", 3_900, 0, Some("b_1"))),
        "was stopped in #fix-login after 1 h 5 min"
    );
    // Who pressed Stop knows it. That somebody else did, or that the connection was lost, is said.
    let stopped = |why: &str| Turn {
        why: Some(why.into()),
        ..turn("stopped", 3, 0, Some("b_1"))
    };
    assert_eq!(say(&stopped("You stopped it.")), "was stopped in #fix-login after 3 s");
    assert_eq!(
        say(&stopped("Bat stopped it on that computer.")),
        "was stopped in #fix-login after 3 s · Bat stopped it on that computer. It does not start again by itself."
    );
    assert_eq!(
        say(&stopped("The connection to Bat's computer was lost")),
        "was stopped in #fix-login after 3 s · The connection to Bat's computer was lost. It does not start again by \
         itself."
    );
    let failed = Turn {
        why: Some("Codex is not signed in.".into()),
        ..turn("failed", 2, 0, None)
    };
    assert_eq!(say(&failed), "could not finish: Codex is not signed in.");
    // Nobody asked for it, so it answers nobody.
    let left = Turn {
        kind: "settle".into(),
        asked_by: Vec::new(),
        why: Some("web: src/cart.rs still has the marks of a conflict, so nothing was sent.".into()),
        ..turn("answered", 9, 0, Some("b_1"))
    };
    assert_eq!(
        say(&left),
        "fixed no conflict in #fix-login: web: src/cart.rs still has the marks of a conflict, so nothing was sent."
    );
    let silent = Turn { why: None, ..left };
    assert_eq!(say(&silent), "fixed no conflict in #fix-login · 9 s");
    let no_pull = Turn {
        why: Some("web: the GitHub CLI is not signed in".into()),
        ..turn("worked", 260, 3, Some("b_1"))
    };
    assert_eq!(
        say(&no_pull),
        "changed 3 files in #fix-login · 4 min · web: the GitHub CLI is not signed in"
    );
    let settle = |turn: Turn| Turn {
        kind: "settle".into(),
        asked_by: Vec::new(),
        ..turn
    };
    assert_eq!(
        say(&settle(turn("worked", 7, 1, Some("b_1")))),
        "fixed a conflict in #fix-login · 7 s"
    );
    let not_needed = Turn {
        why: Some("the changes fit together now".into()),
        ..settle(turn("failed", 2, 0, Some("b_1")))
    };
    assert_eq!(
        say(&not_needed),
        "fixed no conflict in #fix-login: the changes fit together now"
    );
}

/// web is on the computer of Tomo, in this state.
fn at_tomo(state: &str, members: Vec<Member>) -> Workspace {
    let mut shop = shop(members);
    shop.repos.truncate(1);
    shop.repos[0].elsewhere = Some(crate::api::workspace::Elsewhere {
        member: "tomo".into(),
        name: "Tomo".into(),
        state: state.into(),
    });
    shop
}

#[test]
fn what_a_level_means_names_the_computer_that_has_the_code() {
    for (at, (.., text)) in LEVELS.iter().enumerate() {
        assert_eq!(level_text(at, None), *text, "with the code here nothing changes");
    }
    assert_eq!(level_text(0, Some("Tomo")), LEVELS[0].2, "off is off");
    for at in 1..LEVELS.len() {
        let text = level_text(at, Some("Tomo"));
        assert!(text.contains("on Tomo's computer"), "{text}");
    }
}

#[test]
fn an_agent_that_waits_for_another_computer_says_for_what() {
    let said = |id: &str, name: &str, code: &str, state: &str| {
        let mut one = member(id, name, "changes", "not_ready");
        one.agent.as_mut().unwrap().why = Some(code.into());
        let shop = at_tomo(state, vec![one.clone()]);
        let posts = [post(1, 2, ("saraa", "person"), &[id], &[])];
        let line = statuses(&shop, &posts, NOW, &utc).remove(0).text;
        (line, beside_name(&one, &shop, NOW, &utc).unwrap().1)
    };
    // The own one: who has to do something, and there is no button to look for.
    assert_eq!(
        said("bat", "Bat", "core_closed", "closed").0,
        "Your agent waits. Tomo has not allowed members' agents on that computer yet."
    );
    assert_eq!(
        said("bat", "Bat", "core_away", "away").0,
        "Your agent waits. Tomo's computer is not online. Your agent starts when it is back."
    );
    assert_eq!(
        said("bat", "Bat", "program", "open").0,
        "Your agent cannot run now. The button over the chat says why."
    );
    // That of somebody else, in the chat and beside the name.
    assert_eq!(
        said("saraa", "Saraa", "core_closed", "closed"),
        (
            "Saraa's agent waits to be allowed on the computer that has the code.".into(),
            "agent waits to be allowed".into()
        )
    );
    assert_eq!(said("saraa", "Saraa", "program", "open").1, "agent cannot run now");
}
