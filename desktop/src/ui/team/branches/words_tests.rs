//! Tests of what the pages of branches say.

use serde_json::{Value, json};

use super::*;

/// The workspace shop on the computer of Bat: Saraa is online, Tomo is away, Dorj is a viewer.
/// It has the repositories web, api (both connected here) and deployment (only Saraa has it).
fn workspace(role: &str, branches: Value) -> Workspace {
    serde_json::from_value(json!({
        "id": "w_1", "name": "shop", "role": role, "me": "bat",
        "members": [
            { "id": "bat", "name": "Bat", "role": role, "me": true, "state": "online" },
            { "id": "saraa", "name": "Saraa", "role": "admin", "state": "online" },
            { "id": "tomo", "name": "Tomo", "role": "participant", "state": "away" },
            { "id": "dorj", "name": "Dorj", "role": "viewer", "state": "online" },
        ],
        "repos": [
            { "id": "r_web", "name": "web", "project_id": "p1", "here": ["bat", "saraa"] },
            { "id": "r_api", "name": "api", "project_id": "p2", "here": ["bat", "tomo"] },
            { "id": "r_dep", "name": "deployment", "here": ["tomo"] },
        ],
        "branches": branches,
    }))
    .expect("the workspace of the test")
}

/// A branch in some repositories: each with what is not as at first.
fn branch(repos: &[(&str, Value)]) -> Value {
    let repos: Vec<Value> = repos
        .iter()
        .map(|(id, more)| {
            let mut repo = json!({
                "repo": id, "connected": *id != "r_dep", "line": "9e1c", "files": 2, "ahead": 1,
                "copy": null, "agent_copy": null, "others": [], "conflicts": [], "stuck": [],
            });
            for (key, value) in more.as_object().into_iter().flatten() {
                repo[key] = value.clone();
            }
            repo
        })
        .collect();
    json!({
        "id": "b_1", "name": "fix-login", "state": "open", "repos": repos,
        "made_by": { "member": "saraa", "name": "Saraa", "agent": false },
    })
}

fn of(role: &str, repos: &[(&str, Value)]) -> (Workspace, Branch) {
    let workspace = workspace(role, json!([branch(repos)]));
    let branch = workspace.branches[0].clone();
    (workspace, branch)
}

fn at(repos: &[(&str, Value)]) -> (Workspace, Branch) {
    of("participant", repos)
}

fn state(repos: &[(&str, Value)]) -> String {
    let (workspace, branch) = at(repos);
    standing(&workspace, &branch, true).words()
}

fn a_copy(state: &str, files: i64) -> Value {
    json!({ "worktree": "/work/web/fix-login", "branch": "argus/fix-login", "state": state, "files": files })
}

fn someone(member: &str, name: &str, agent: bool, state: &str, files: i64) -> Value {
    json!({ "member": member, "name": name, "agent": agent, "state": state, "files": files })
}

fn conflict(member: &str, name: &str, mine: bool, by_agent: bool) -> Value {
    json!({ "member": member, "name": name, "agent": false, "files": ["src/login.tsx"], "mine": mine, "by_agent": by_agent })
}

#[test]
fn the_first_state_that_fits_is_the_one_a_row_says() {
    let working = json!([
        someone("saraa", "Saraa", true, "working", 3),
        someone("tomo", "Tomo", false, "working", 1)
    ]);
    let both = json!([
        conflict("tomo", "Tomo", false, false),
        conflict("bat", "Bat", true, false)
    ]);
    // Mine before that of others, both before who works, that before all the rest.
    assert_eq!(
        state(&[("r_web", json!({ "conflicts": both, "others": working }))]),
        "Fix needed"
    );
    assert_eq!(
        state(&[(
            "r_web",
            json!({ "conflicts": [conflict("tomo", "Tomo", false, true)], "others": working })
        )]),
        "Tomo's changes do not fit yet"
    );
    // One who works in two repositories is one.
    assert_eq!(
        state(&[
            (
                "r_web",
                json!({ "others": working, "agent_copy": a_copy("working", 1) })
            ),
            ("r_api", json!({ "others": working })),
        ]),
        "3 at work"
    );
    let not_begun = json!({ "line": null });
    assert_eq!(
        state(&[("r_web", json!({ "waits_for": "Saraa" })), ("r_dep", not_begun.clone())]),
        "Not started in deployment: nobody online has it"
    );
    assert_eq!(state(&[("r_web", not_begun)]), "Not started in web yet");
    assert_eq!(
        state(&[("r_web", json!({ "waits_for": "Saraa" }))]),
        "Waits for Saraa's computer"
    );
    assert_eq!(
        state(&[("r_web", json!({ "copy": a_copy("changed", 2) }))]),
        "2 files not sent"
    );
    // What the own agent left is with nobody else either.
    assert_eq!(
        state(&[(
            "r_web",
            json!({ "copy": a_copy("changed", 2), "agent_copy": a_copy("changed", 1) })
        )]),
        "3 files not sent"
    );
    assert_eq!(state(&[("r_dep", json!({}))]), "Not on this computer");
    let merged = json!({ "pull": { "number": 12, "state": "merged" } });
    assert_eq!(state(&[("r_web", merged.clone())]), "Merged");
    assert_eq!(
        state(&[("r_web", merged), ("r_api", json!({}))]),
        "Up to date",
        "one of two is merged"
    );
    assert_eq!(state(&[("r_web", json!({}))]), "Up to date");
}

#[test]
fn what_the_own_agent_fixes_needs_no_person() {
    let mine = |by_agent| json!({ "conflicts": [conflict("bat", "Bat", true, by_agent)] });
    assert_eq!(state(&[("r_web", mine(true))]), "Your agent is fixing it");
    assert_eq!(state(&[("r_web", mine(true)), ("r_api", mine(false))]), "Fix needed");
    // Refused for another reason: nobody but the person can change that.
    let stuck = json!({ "stuck": [{ "member": "bat", "name": "Bat", "why": "It holds a link out of the folder." }] });
    assert_eq!(state(&[("r_web", stuck)]), "Fix needed");
    let (_, branch) = at(&[("r_web", mine(false))]);
    assert_eq!(standing(&at(&[]).0, &branch, true).dot(), DotState::NeedsYou);
}

#[test]
fn a_closed_branch_says_only_that() {
    let mut closed = branch(&[("r_web", json!({ "conflicts": [conflict("bat", "Bat", true, false)] }))]);
    closed["state"] = "closed".into();
    let workspace = workspace("participant", json!([closed]));
    assert_eq!(standing(&workspace, &workspace.branches[0], true), Standing::Closed);
    assert!(troubles(&workspace, &workspace.branches[0]).is_empty());
    assert_eq!(count(&workspace), "0 open, 1 closed");
}

#[test]
fn a_row_names_who_works_and_how_much_changed() {
    let others = json!([
        someone("saraa", "Saraa", true, "same", 0),
        someone("tomo", "Tomo", false, "changed", 1)
    ]);
    let pull = json!({ "number": 12, "state": "open", "draft": true });
    let (workspace, branch) = at(&[
        (
            "r_web",
            json!({ "files": 3, "copy": a_copy("same", 0), "others": others, "pull": pull }),
        ),
        ("r_api", json!({ "files": 2, "others": others })),
    ]);
    assert_eq!(
        facts(&workspace, &branch, true),
        "You, Saraa's agent, Tomo · 5 files · web #12 draft"
    );
    assert_eq!(facts(&workspace, &branch, false), "You, Saraa's agent, Tomo · 5 files");
    let both = json!({ "copy": a_copy("same", 0), "agent_copy": a_copy("same", 0) });
    let (of, mine) = at(&[("r_web", both)]);
    assert_eq!(who(&of, &mine), "You, your agent");
    let (of, mine) = at(&[("r_web", json!({ "agent_copy": a_copy("same", 0) }))]);
    assert_eq!(who(&of, &mine), "Your agent");
    assert_eq!(
        chips(&workspace, &branch, true),
        (vec!["web".to_string(), "api".to_string()], 0)
    );

    // Nobody has a copy: who made it. More than three are counted.
    let (workspace, branch) = at(&[("r_web", json!({ "files": 0 }))]);
    assert_eq!(facts(&workspace, &branch, true), "Made by Saraa · no changes yet");
    let many = json!([
        someone("a", "Saraa", false, "same", 0),
        someone("b", "Tomo", false, "same", 0),
        someone("c", "Dorj", false, "same", 0),
        someone("c", "Dorj", true, "same", 0),
    ]);
    let (workspace, branch) = at(&[(
        "r_web",
        json!({ "files": 1, "copy": a_copy("same", 0), "others": many }),
    )]);
    assert_eq!(who(&workspace, &branch), "You, Saraa, Tomo, +2");
    let four = ["r_1", "r_2", "r_3", "r_4"].map(|id| (id, json!({})));
    let (workspace, branch) = at(&four);
    assert_eq!(
        chips(&workspace, &branch, true),
        (vec!["r_1".into(), "r_2".into(), "r_3".into()], 1)
    );
    // The name of the branch needs the room of a narrow row; two names are no longer than one and a number.
    assert_eq!(chips(&workspace, &branch, false), (vec!["r_1".into()], 3));
    let (workspace, branch) = at(&four[..2]);
    assert_eq!(chips(&workspace, &branch, false).1, 0);
}

#[test]
fn everybody_with_a_copy_can_be_looked_at_once() {
    let agent = |state: &str, files| someone("saraa", "Saraa", true, state, files);
    let (workspace, branch) = at(&[
        (
            "r_web",
            json!({ "copy": a_copy("changed", 2), "agent_copy": a_copy("working", 1), "others": [agent("working", 3)] }),
        ),
        (
            "r_api",
            json!({ "others": [agent("same", 0), someone("tomo", "Tomo", false, "changed", 1)] }),
        ),
    ]);
    let names = |people: &[Person]| {
        people
            .iter()
            .map(|p| (p.name.clone(), p.works, p.files))
            .collect::<Vec<_>>()
    };
    let line = |name: &str, works, files| (name.to_string(), works, files);
    let shown = people(&workspace, &branch, &Of::Together);
    assert_eq!(
        names(&shown),
        [
            line("Together", false, 0),
            line("You", false, 2),
            line("Your agent", true, 1),
            line("Saraa's agent", true, 3),
            line("Tomo", false, 1),
        ]
    );
    // One that is looked at stays, also when the copy is gone: the page does not jump.
    let gone = Of::Member("saraa".into());
    let shown = people(&workspace, &branch, &gone);
    assert_eq!(shown.last().map(|p| (p.name.as_str(), &p.of)), Some(("Saraa", &gone)));
    // Alone: what is together, and the own copy.
    let (workspace, branch) = at(&[("r_web", json!({}))]);
    assert_eq!(names(&people(&workspace, &branch, &Of::Mine)).len(), 2);
}

#[test]
fn changes_are_asked_for_only_where_there_are_some() {
    let (workspace, branch) = at(&[
        (
            "r_web",
            json!({ "copy": a_copy("same", 0), "others": [someone("tomo", "Tomo", false, "same", 0)] }),
        ),
        ("r_api", json!({ "line": null })),
        (
            "r_dep",
            json!({ "others": [someone("saraa", "Saraa", true, "working", 1)] }),
        ),
    ]);
    let asked = |of: Of| {
        asked(&workspace, &branch, &of)
            .iter()
            .map(|repo| repo.repo.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        asked(Of::Together),
        ["r_web"],
        "api is not begun, deployment is not here"
    );
    assert_eq!(asked(Of::Mine), ["r_web"]);
    assert!(asked(Of::MyAgent).is_empty());
    assert_eq!(asked(Of::Member("tomo".into())), ["r_web"]);
    assert_eq!(
        asked(Of::AgentOf("saraa".into())),
        ["r_dep"],
        "the computer of Saraa has it, also when this one does not"
    );

    let nothing = |of: Of| nothing(&workspace, &branch, &of, true).0;
    assert_eq!(nothing(Of::Member("tomo".into())), "Tomo's computer is away");
    assert_eq!(
        nothing(Of::AgentOf("saraa".into())),
        "Saraa's agent has no changes that are not sent"
    );
    assert_eq!(nothing(Of::Together), "No changes yet");
    // To a closed one nobody can send any more.
    let closed = Branch {
        state: "closed".into(),
        ..branch.clone()
    };
    assert_eq!(super::nothing(&workspace, &closed, &Of::Together, true).0, "No changes");
    assert_eq!(
        not_here(&workspace, &branch).as_deref(),
        Some("deployment is not on this computer.")
    );
}

#[test]
fn the_foot_says_what_was_not_sent_and_offers_to_send_it() {
    let (workspace, branch) = at(&[
        ("r_web", json!({ "copy": a_copy("changed", 2) })),
        ("r_api", json!({ "copy": a_copy("changed", 1) })),
    ]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].text,
        "You changed 2 files in web and 1 file in api. They are not sent."
    );
    let repos = vec!["r_web".to_string(), "r_api".to_string()];
    assert_eq!(
        lines[0].acts[1],
        Act::Send {
            repos,
            whose: Whose::Mine
        }
    );

    let (workspace, branch) = at(&[("r_web", json!({ "copy": a_copy("changed", 1) }))]);
    assert_eq!(
        own(&workspace, &branch, true)[0].text,
        "You changed 1 file in web. It is not sent."
    );
    let (workspace, branch) = at(&[("r_web", json!({ "copy": a_copy("same", 0) }))]);
    assert_eq!(own(&workspace, &branch, true)[0].text, "Your copy is up to date.");
}

#[test]
fn the_folder_of_a_copy_without_changes_is_found_beside_other_lines() {
    let same = json!({ "copy": a_copy("same", 0) });
    let folder = |lines: &[Line], text: &str| {
        let line = lines.iter().find(|line| line.text == text);
        line.map(|line| line.acts.clone()).unwrap_or_default()
    };
    let shows = vec![Act::Show(vec!["/work/web/fix-login".to_string()])];
    // The other repository has no copy yet.
    let (workspace, branch) = at(&[("r_web", same.clone()), ("r_api", json!({}))]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(lines[0].text, "You have no copy of api.");
    assert_eq!(folder(&lines, "Your copy of web is up to date."), shows);
    // Or files that were not sent.
    let (workspace, branch) = at(&[("r_web", same), ("r_api", json!({ "copy": a_copy("changed", 1) }))]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(lines[0].text, "You changed 1 file in api. It is not sent.");
    assert_eq!(folder(&lines, "Your copy of web is up to date."), shows);
}

#[test]
fn a_copy_on_another_computer_has_the_name_of_its_branch() {
    let (workspace, _) = at(&[]);
    assert_eq!(branch_there(&workspace, "argus/fix-login"), "#fix-login");
    assert_eq!(branch_there(&workspace, "argus/fix-login-agent"), "#fix-login");
    // Branches that are not of the workspace keep their names.
    assert_eq!(branch_there(&workspace, "argus/12-rounding"), "argus/12-rounding");
    assert_eq!(branch_there(&workspace, "fix-login"), "fix-login");
}

#[test]
fn a_copy_that_newer_changes_cannot_come_into_says_why() {
    let said = |state: &str, count: i64, why: Option<&str>| {
        let mut copy = a_copy(state, count);
        copy["why"] = why.into();
        let (workspace, branch) = at(&[("r_web", json!({ "copy": copy }))]);
        let lines = own(&workspace, &branch, true);
        let texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
        (texts, lines.iter().filter(|line| line.warn).count())
    };
    let why = Some("notes.txt here would be written over");
    let behind = "Your copy of web is behind: notes.txt here would be written over.".to_string();
    assert_eq!(said("behind", 0, why), (vec![behind.clone()], 1));
    // The copy has files that are not sent, or commits on their way: the reason is not lost.
    let (texts, warnings) = said("changed", 2, why);
    assert_eq!(texts[0], "You changed 2 files in web. They are not sent.");
    assert_eq!((&texts[1], warnings), (&behind, 1));
    assert_eq!(said("ahead", 0, why).0[0], behind);
    // Without a reason the changes come by themselves in a moment.
    assert_eq!(
        said("behind", 0, None),
        (vec!["Newer changes come into your copy of web now.".to_string()], 0)
    );
}

#[test]
fn a_copy_is_made_only_where_there_is_none() {
    let (workspace, branch) = at(&[("r_web", json!({})), ("r_api", json!({})), ("r_dep", json!({}))]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(lines[0].text, "You have no copy of this branch.");
    assert_eq!(
        lines[0].acts,
        [Act::Copy(vec!["r_web".into(), "r_api".into()])],
        "not where it is not connected"
    );
    // A repository came later: only there.
    let (workspace, branch) = at(&[("r_web", json!({ "copy": a_copy("same", 0) })), ("r_api", json!({}))]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(lines[0].text, "You have no copy of api.");
    assert_eq!(lines[0].acts, [Act::Copy(vec!["r_api".into()])]);
    // Nobody began it there: nothing to copy.
    let (workspace, branch) = at(&[("r_web", json!({ "line": null }))]);
    assert!(own(&workspace, &branch, true).is_empty());
}

#[test]
fn files_the_agent_left_are_sent_or_given_up_by_a_person_only() {
    let (workspace, branch) = at(&[(
        "r_web",
        json!({ "copy": a_copy("same", 0), "agent_copy": a_copy("changed", 3) }),
    )]);
    let lines = own(&workspace, &branch, true);
    let left = lines.last().unwrap();
    assert_eq!(left.text, "Your agent left 3 files in web. They are not sent.");
    assert!(left.warn);
    let repos = vec!["r_web".to_string()];
    assert_eq!(
        left.acts[1..],
        [
            Act::Undo {
                repos: repos.clone(),
                files: 3
            },
            Act::Send {
                repos,
                whose: Whose::MyAgent
            }
        ]
    );
    // While it works they are its own.
    let (workspace, branch) = at(&[("r_web", json!({ "agent_copy": a_copy("working", 3) }))]);
    assert!(own(&workspace, &branch, true).iter().all(|line| !line.warn));
}

#[test]
fn files_that_are_never_sent_are_named_and_wait_for_nobody() {
    let with = |state: &str, files: i64, paths: &[&str]| {
        let mut copy = a_copy(state, files);
        let stays = paths.iter().map(|path| json!({ "path": path, "why": "a key" }));
        copy["stays"] = stays.collect::<Vec<_>>().into();
        copy
    };
    let texts = |lines: &[Line]| lines.iter().map(|line| line.text.clone()).collect::<Vec<_>>();
    let (workspace, branch) = at(&[("r_web", json!({ "copy": with("same", 0, &[".env"]) }))]);
    assert_eq!(standing(&workspace, &branch, true), Standing::UpToDate);
    let lines = own(&workspace, &branch, true);
    assert_eq!(
        texts(&lines),
        ["Your copy is up to date.", "1 file stays on this computer: .env"]
    );
    // It asks for nothing, says why, and the line before it shows the folder.
    assert!(!lines[1].warn && lines[1].acts.is_empty());
    assert_eq!(lines[1].tip.as_deref(), Some(".env: a key"));

    // Beside files that can be sent: only those are counted.
    let (workspace, branch) = at(&[("r_web", json!({ "copy": with("changed", 2, &[".env", "key.pem"]) }))]);
    let lines = own(&workspace, &branch, true);
    assert_eq!(
        texts(&lines),
        [
            "You changed 2 files in web. They are not sent.",
            "2 files stay on this computer: .env and key.pem"
        ]
    );
    // In several copies each has the name of its repository, and many are counted.
    let mut api = with("same", 0, &[".env", "d.pem"]);
    api["worktree"] = "/work/api/fix-login".into();
    let (workspace, branch) = at(&[
        (
            "r_web",
            json!({ "copy": with("ahead", 0, &["a.pem", "b.pem", "c.pem"]) }),
        ),
        ("r_api", json!({ "copy": api })),
    ]);
    let lines = own(&workspace, &branch, true);
    let last = lines.last().unwrap();
    assert_eq!(
        last.text,
        "5 files stay on this computer: web/a.pem, web/b.pem, web/c.pem and 2 more"
    );
    // Only the folder that no other line shows.
    assert_eq!(last.acts, [Act::Show(vec!["/work/web/fix-login".into()])]);
}

#[test]
fn a_file_the_agent_leaves_that_is_never_sent_is_said_also_after_an_undo() {
    let left = |state: &str| {
        let mut copy = a_copy(state, 0);
        copy["stays"] = json!([{ "path": ".env", "why": "" }]);
        at(&[("r_web", json!({ "agent_copy": copy }))])
    };
    let (workspace, branch) = left("same");
    let lines = own(&workspace, &branch, true);
    let last = lines.last().unwrap();
    assert_eq!(last.text, "1 file of your agent stays on this computer: .env");
    assert_eq!(last.acts, [Act::Show(vec!["/work/web/fix-login".into()])]);
    assert!(!last.warn && last.tip.is_none());
    // While it works the folder is its own.
    let (workspace, branch) = left("working");
    assert!(
        own(&workspace, &branch, true)
            .iter()
            .all(|line| !line.text.contains(".env"))
    );
}

#[test]
fn a_member_that_was_removed_still_finds_the_own_files() {
    let removed = |web: Value| -> Workspace {
        let mut value = serde_json::to_value(at(&[("r_web", web), ("r_api", json!({}))]).0).unwrap();
        value["removed"] = true.into();
        serde_json::from_value(value).unwrap()
    };
    // How the branch was when the member was removed says nothing now.
    let before = [
        ("copy", a_copy("changed", 2)),
        ("conflicts", json!([conflict("bat", "Bat", true, false)])),
    ];
    let workspace = removed(Value::Object(
        before.map(|(key, value)| (key.into(), value)).into_iter().collect(),
    ));
    let branch = &workspace.branches[0];
    assert_eq!(standing(&workspace, branch, true), Standing::NotSent(2));
    assert!(troubles(&workspace, branch).is_empty());
    let others = json!({ "others": [someone("saraa", "Saraa", false, "changed", 3)], "copy": a_copy("same", 0) });
    let still = removed(others);
    assert_eq!(standing(&still, &still.branches[0], true), Standing::OnlyHere);
    let lines = own(&workspace, &workspace.branches[0], true);
    assert_eq!(lines.len(), 1, "no copy is offered");
    assert_eq!(
        lines[0].acts,
        [Act::Show(vec!["/work/web/fix-login".into()])],
        "shown, not sent"
    );
    assert_eq!(
        own_folders(&workspace.branches[0]),
        [("r_web".to_string(), "/work/web/fix-login".to_string())]
    );
}

#[test]
fn a_person_fixes_what_the_agent_does_not() {
    let mine =
        |by_agent| json!({ "conflicts": [conflict("bat", "Bat", true, by_agent)], "copy": a_copy("conflict", 1) });
    let (workspace, branch) = at(&[("r_web", mine(false))]);
    let trouble = &troubles(&workspace, &branch)[0];
    assert_eq!(
        trouble.line.text,
        "Your changes and newer ones in the branch touch the same lines in web: src/login.tsx."
    );
    assert_eq!(trouble.line.acts, [Act::Fix("r_web".into())]);
    let (workspace, branch) = at(&[("r_web", mine(true))]);
    let trouble = &troubles(&workspace, &branch)[0];
    assert!(trouble.line.text.ends_with("Your agent is fixing it."));
    assert_eq!(trouble.line.acts, [Act::StopAgent]);
    // A viewer has no copy and no button.
    let (workspace, branch) = of("viewer", &[("r_web", mine(false))]);
    assert!(troubles(&workspace, &branch)[0].line.acts.is_empty());
}

#[test]
fn the_foot_speaks_of_the_copies_without_a_conflict_alone() {
    let api = || json!({ "copy": { "worktree": "/work/api/fix-login", "state": "same" } });
    for state in ["conflict", "fixing"] {
        let web = json!({ "conflicts": [conflict("bat", "Bat", true, false)], "copy": a_copy(state, 1) });
        let (workspace, branch) = at(&[("r_web", web), ("r_api", api())]);
        let lines = own(&workspace, &branch, true);
        assert_eq!(lines.len(), 1, "{state}");
        assert_eq!(lines[0].text, "Your copy of api is up to date.", "{state}");
        assert_eq!(lines[0].acts, [Act::Show(vec!["/work/api/fix-login".into()])]);
    }
    let (workspace, branch) = at(&[("r_web", json!({ "copy": a_copy("same", 0) })), ("r_api", api())]);
    assert_eq!(own(&workspace, &branch, true)[0].text, "Your copy is up to date.");
}

#[test]
fn where_the_branch_cannot_be_brought_up_to_date_says_why() {
    let why = "The files of this branch are too large to be read here";
    let web = json!({ "trouble": why, "copy": a_copy("same", 0) });
    let api = json!({ "copy": { "worktree": "/work/api/fix-login", "state": "same" } });
    let (workspace, mut branch) = at(&[("r_web", web), ("r_api", api)]);
    let lines = own(&workspace, &branch, true);
    let said: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    // The copy there is not called up to date, and its folder is still to be found.
    let first = format!("web: {why}.");
    assert_eq!(said, [first.as_str(), "Your copy of api is up to date."]);
    assert!(lines[0].warn && lines[0].acts == [Act::Show(vec!["/work/web/fix-login".into()])]);
    let now = standing(&workspace, &branch, true);
    assert_eq!(
        (now.dot(), now.words()),
        (DotState::NeedsYou, "Not up to date in web".into())
    );
    // What was sent does not go on, and nothing newer comes: neither is promised beside it.
    for state in ["ahead", "behind"] {
        let web = json!({ "trouble": why, "copy": a_copy(state, 0) });
        let (workspace, branch) = at(&[("r_web", web)]);
        let lines = own(&workspace, &branch, true);
        let said: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(said, [first.as_str()], "{state}");
        assert_eq!(
            lines[0].acts,
            [Act::Show(vec!["/work/web/fix-login".into()])],
            "{state}"
        );
    }
    // A branch that was closed is not brought up to date, and nobody has to look.
    branch.state = "closed".into();
    assert!(hindered(&workspace, &branch).is_empty());
    // An engine that says nothing about it, or nothing is wrong.
    let (workspace, branch) = at(&[("r_web", json!({ "trouble": null }))]);
    assert!(hindered(&workspace, &branch).is_empty());
}

#[test]
fn while_the_own_link_is_off_no_teammate_is_waited_for() {
    let web = json!({ "waits_for": "Saraa", "copy": a_copy("ahead", 0) });
    let (workspace, branch) = at(&[("r_web", web)]);
    let says = |listening: bool| {
        let line = own(&workspace, &branch, listening).remove(0).text;
        (standing(&workspace, &branch, listening).words(), line)
    };
    let on = (
        "Waits for Saraa's computer",
        "What you sent in web waits for Saraa's computer.",
    );
    let off = (
        "Waits for your team link",
        "What you sent in web waits until your team link is on.",
    );
    assert_eq!(says(true), (on.0.to_string(), on.1.to_string()));
    assert_eq!(says(false), (off.0.to_string(), off.1.to_string()));
}

#[test]
fn a_copy_that_cannot_be_looked_at_any_more_says_where_its_files_are() {
    let why = "This copy belongs to a repository folder that is no longer there. Your files are still in \
               /work/web/fix-login. Take what you need, delete that folder, then make a new copy.";
    let lost = |folder: &str| json!({ "worktree": folder, "branch": "argus/fix-login", "state": "changed", "files": 0, "why": why });
    let web = json!({ "copy": lost("/work/web/fix-login"), "agent_copy": lost("/work/web/fix-login-agent") });
    let (workspace, branch) = at(&[("r_web", web)]);
    let lines = own(&workspace, &branch, true);
    let said: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    // One line each: not that 0 files were changed, nor that it is behind.
    assert_eq!(
        said,
        [
            format!("Your copy of web: {why}"),
            format!("The copy of your agent in web: {why}")
        ]
    );
    // Its folder is shown. Nothing is sent from it, and nothing in it is undone.
    assert_eq!(lines[0].acts, [Act::Show(vec!["/work/web/fix-login".into()])]);
    assert_eq!(lines[1].acts, [Act::Show(vec!["/work/web/fix-login-agent".into()])]);
    assert!(lines.iter().all(|line| line.warn));
    // Changed files and a reason why nothing newer comes: that copy is looked at.
    let behind = json!({ "copy": { "worktree": "/work/web/fix-login", "state": "changed", "files": 2, "why": "It is in the way" } });
    let (workspace, branch) = at(&[("r_web", behind)]);
    assert!(
        own(&workspace, &branch, true)[0]
            .text
            .starts_with("You changed 2 files in web.")
    );
}

#[test]
fn a_copy_nobody_looks_at_is_not_called_up_to_date() {
    let web = json!({ "connected": false, "copy": a_copy("same", 0) });
    let api = json!({ "copy": { "worktree": "/work/api/fix-login", "state": "same" } });
    let (mut workspace, branch) = at(&[("r_web", web), ("r_api", api)]);
    let said = |workspace: &Workspace| -> Vec<String> {
        let lines = own(workspace, &branch, true);
        lines.into_iter().map(|line| line.text).collect()
    };
    assert_eq!(
        said(&workspace),
        [
            "web is not connected here. Argus does not look at your copy there.",
            "Your copy of api is up to date."
        ]
    );
    assert_eq!(
        own(&workspace, &branch, true)[0].acts,
        [Act::Show(vec!["/work/web/fix-login".into()])]
    );
    // After a removal none is connected, and the page says that by itself.
    workspace.removed = true;
    assert!(!said(&workspace).iter().any(|text| text.contains("not connected here")));
}

#[test]
fn who_was_made_a_viewer_reads_why_nothing_can_be_sent() {
    let web = json!({ "copy": a_copy("changed", 5) });
    let (mut workspace, branch) = at(&[("r_web", web)]);
    let text = |workspace: &Workspace| own(workspace, &branch, true)[0].text.clone();
    assert!(text(&workspace).ends_with("They are not sent."));
    workspace.role = "viewer".into();
    assert_eq!(
        text(&workspace),
        "You changed 5 files in web. A viewer cannot send them. They stay on this computer."
    );
}

#[test]
fn what_did_not_open_is_over_once_the_branch_is_closed() {
    let told = |state: &str| json!({ "publishing": { "state": state, "why": "gh is not signed in" } });
    let (_, mut branch) = at(&[("r_web", told("failed")), ("r_api", told("working"))]);
    assert!(branch.repos.iter().all(|repo| publishing(&branch, repo).is_some()));
    branch.state = "closed".into();
    assert!(
        publishing(&branch, &branch.repos[0]).is_none(),
        "nothing opens there any more"
    );
    assert!(publishing(&branch, &branch.repos[1]).is_some(), "it still goes on");
}

#[test]
fn while_a_person_fixes_the_files_with_marks_are_named() {
    let fixing = |marked: Value, by: &str| {
        let mut copy = a_copy("fixing", 1);
        (copy["marked"], copy["by"]) = (marked, by.into());
        json!({ "conflicts": [conflict("bat", "Bat", true, false)], "copy": copy })
    };
    let (workspace, branch) = at(&[("r_web", fixing(json!(["src/login.tsx", "src/form.tsx"]), "person"))]);
    let shown = troubles(&workspace, &branch);
    assert_eq!(
        shown.len(),
        1,
        "not said twice, as a conflict and as what is being fixed"
    );
    assert_eq!(
        shown[0].line.text,
        "Open the files in your editor, keep the right lines and remove the marks. Still marked: src/login.tsx, src/form.tsx"
    );
    let id = "r_web".to_string();
    assert_eq!(
        shown[0].line.acts,
        [
            Act::Show(vec!["/work/web/fix-login".into()]),
            Act::Stop(id.clone()),
            Act::Done(id)
        ]
    );
    let (workspace, branch) = at(&[("r_web", fixing(json!([]), "person"))]);
    assert!(
        troubles(&workspace, &branch)[0]
            .line
            .text
            .starts_with("No file in web has marks any more.")
    );
    // The agent has begun: a person can only stop it.
    let (workspace, branch) = at(&[("r_web", fixing(json!(["a"]), "agent"))]);
    assert_eq!(troubles(&workspace, &branch)[0].line.acts, [Act::StopAgent]);
}

#[test]
fn what_others_have_to_fix_is_said_after_the_own() {
    let stuck = json!([
        { "member": "tomo", "name": "Tomo", "agent": true, "why": "It has two files whose names differ only in capitals" },
        { "member": "bat", "name": "Bat", "agent": false, "why": "It holds a link out of the folder." },
    ]);
    let mut two = conflict("tomo", "Tomo", false, false);
    two["files"] = json!(["a", "b"]);
    let (workspace, branch) = at(&[("r_web", json!({ "stuck": stuck, "conflicts": [two] }))]);
    let shown = troubles(&workspace, &branch);
    let texts: Vec<&str> = shown.iter().map(|trouble| trouble.line.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Your changes in web are not in this branch. It holds a link out of the folder.",
            "Tomo's changes are not in this branch yet: 2 files in web do not fit. Tomo fixes them.",
            "Tomo's agent's changes in web are not in this branch yet. It has two files whose names differ only in capitals.",
        ]
    );
    assert!(shown[0].line.warn && !shown[1].line.warn);
}

#[test]
fn a_closed_branch_is_reopened_only_by_who_takes_part() {
    let shop = |role: &str| Workspace {
        role: role.into(),
        ..Default::default()
    };
    assert_eq!(
        closed(&shop("participant")),
        "The branch is closed. Reopen it to go on."
    );
    assert_eq!(closed(&shop("viewer")), "The branch is closed.");
}

#[test]
fn no_word_of_the_engine_is_on_the_page() {
    let everything = json!({
        "copy": a_copy("changed", 2), "agent_copy": a_copy("changed", 1),
        "waits_for": "Saraa", "others": [someone("saraa", "Saraa", true, "working", 1)],
        "conflicts": [conflict("bat", "Bat", true, false), conflict("tomo", "Tomo", false, true)],
        "stuck": [{ "member": "tomo", "name": "Tomo", "why": "no" }],
    });
    let (workspace, branch) = at(&[("r_web", everything), ("r_api", json!({ "copy": a_copy("ahead", 0) }))]);
    let mut said = vec![
        standing(&workspace, &branch, true).words(),
        facts(&workspace, &branch, true),
        VIEWER.into(),
        closed(&workspace).into(),
    ];
    said.extend(own(&workspace, &branch, true).into_iter().map(|line| line.text));
    said.extend(
        troubles(&workspace, &branch)
            .into_iter()
            .map(|trouble| trouble.line.text),
    );
    for of in [Of::Together, Of::Mine, Of::MyAgent, Of::Member("tomo".into())] {
        let (title, text) = nothing(&workspace, &branch, &of, true);
        said.extend([title, text]);
    }
    for text in said {
        let small = text.to_lowercase();
        for word in ["keeper", "lane", "level", "round", "settle", "worktree", "conflict"] {
            assert!(!small.contains(word), "{word} in: {text}");
        }
    }
}

// ------------------------------------------------------------------------------------------
// Agents that work where the code is
// ------------------------------------------------------------------------------------------

fn a_guest(member: &str, name: &str, on: (&str, &str), state: &str, files: i64) -> Value {
    json!({ "member": member, "name": name, "agent": "codex", "on": on.0, "on_name": on.1, "state": state,
            "files": files, "worktree": (on.0 == "bat").then(|| format!("/work/web/{member}")) })
}

/// The branch on a computer that has none of its repositories: all are at `name`.
fn far(role: &str, state: &str, repos: &[(&str, Value)]) -> (Workspace, Branch) {
    let (mut workspace, mut branch) = of(role, repos);
    for repo in &mut workspace.repos {
        repo.project_id = None;
        repo.elsewhere = Some(crate::api::workspace::Elsewhere {
            member: "saraa".into(),
            name: "Saraa".into(),
            state: state.into(),
        });
    }
    branch.repos.iter_mut().for_each(|repo| repo.connected = false);
    workspace.branches = vec![branch.clone()];
    (workspace, branch)
}

const SAY: (&str, &str) = ("saraa", "Saraa");

#[test]
fn a_branch_that_is_at_a_member_says_where_its_code_is() {
    let guests =
        json!({ "guests": [a_guest("tomo", "Tomo", SAY, "changed", 2), a_guest("bat", "Bat", SAY, "same", 0)] });
    let (workspace, branch) = far("participant", "open", &[("r_web", guests), ("r_api", json!({}))]);
    assert_eq!(standing(&workspace, &branch, true), Standing::There("Saraa".into()));
    assert_eq!(standing(&workspace, &branch, true).words(), "On Saraa's computer");
    // Nothing asks for a folder: neither "Connect…" nor a copy of the own.
    assert_eq!(not_here(&workspace, &branch), None);
    assert_eq!(own(&workspace, &branch, true), Vec::new());
    assert_eq!(
        there(&workspace, &branch),
        ["web and api: The code stays on Saraa's computer, and your agent works there."]
    );
    let names: Vec<String> = people(&workspace, &branch, &Of::Together)
        .into_iter()
        .map(|person| person.name)
        .collect();
    assert_eq!(
        names,
        [
            "Together",
            "Tomo's agent, on Saraa's computer",
            "Your agent, on Saraa's computer"
        ]
    );
    // What was sent to the branch is asked for there, as the changes of an agent are.
    let ids = |of: &Of| {
        let asked = asked(&workspace, &branch, of);
        asked.iter().map(|repo| repo.repo.clone()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&Of::Together), ["r_web", "r_api"]);
    assert_eq!(nothing(&workspace, &branch, &Of::Together, true).0, "No changes yet");
    let tomo = Of::GuestOf("tomo".into());
    assert_eq!(ids(&tomo), ["r_web"]);
    assert_eq!(asking(&workspace, &tomo), "Asking Saraa's computer…");
    assert_eq!(
        nothing(&workspace, &branch, &tomo, true).0,
        "Tomo's agent has no changes on Saraa's computer that are not sent"
    );

    let (workspace, branch) = far("viewer", "closed", &[("r_web", json!({}))]);
    assert_eq!(there(&workspace, &branch), ["The code stays on Saraa's computer."]);
    let (workspace, branch) = far("participant", "closed", &[("r_web", json!({}))]);
    assert_eq!(
        there(&workspace, &branch),
        ["The code stays on Saraa's computer. Saraa has to allow your agent to work there."]
    );
}

/// "Show changes" under an answer: what was sent is not in the copy it was made in any more.
#[test]
fn a_post_leads_to_the_place_where_its_changes_are() {
    let web = |more: Value| {
        let (workspace, branch) = at(&[("r_web", more)]);
        let by = |member: &str, agent: bool| changed_by(&workspace, &branch, member, agent);
        (by("bat", true), by("bat", false), by("tomo", true))
    };
    let guest = |state: &str, files: i64| json!({ "guests": [a_guest("tomo", "Tomo", SAY, state, files)] });
    let (all, tomo) = (Of::Together, Of::GuestOf("tomo".into()));
    assert_eq!(web(guest("same", 0)).2, all);
    assert_eq!(web(guest("changed", 1)).2, tomo);
    assert_eq!(web(guest("conflict", 0)).2, tomo, "its commit waits there");
    assert_eq!(web(guest("working", 1)).2, all, "it works on something else already");
    let both = json!({
        "copy": a_copy("same", 0), "agent_copy": a_copy("changed", 2),
        "others": [someone("tomo", "Tomo", true, "changed", 1)],
    });
    assert_eq!(web(both), (Of::MyAgent, all.clone(), Of::AgentOf("tomo".into())));
    assert_eq!(web(json!({ "agent_copy": a_copy("same", 0) })).0, all);
    // The own agent at the computer of another member.
    let mine = json!({ "guests": [a_guest("bat", "Bat", SAY, "same", 0)] });
    let (workspace, branch) = far("participant", "open", &[("r_web", mine)]);
    assert_eq!(changed_by(&workspace, &branch, "bat", true), all);
    let people = people(&workspace, &branch, &all);
    assert!(people.iter().all(|person| person.name != "Your agent"));
}

#[test]
fn a_branch_whose_computer_is_away_is_not_called_empty() {
    let quiet = json!({ "line": null, "files": 0, "ahead": 0 });
    let (workspace, branch) = far("participant", "away", &[("r_web", quiet.clone())]);
    let standing = standing(&workspace, &branch, true);
    assert_eq!(standing.words(), "Saraa is not online");
    assert_eq!(facts(&workspace, &branch, true), "Made by Saraa");
    // What came from it before still shows, so it is asked for. Until then no error stands there.
    assert_eq!(asked(&workspace, &branch, &Of::Together).len(), 1);
    let away = |title: &str, text: &str| Some((title.to_string(), text.to_string()));
    assert_eq!(
        unread(&workspace, &branch, &Of::Together),
        away(
            "Saraa's computer is not online",
            "What was sent to this branch shows here when that computer is back."
        )
    );
    // Its folders are not told of either: that nothing waits in them is not known.
    let mine = Of::GuestOf("bat".into());
    assert_eq!(name_of(&workspace, &mine), "Your agent, on Saraa's computer");
    assert_eq!(
        Some(nothing(&workspace, &branch, &mine, true)),
        away(
            "Saraa's computer is not online",
            "What the agent changed there shows here when that computer is back."
        )
    );
    // Another member is online and has what was sent.
    let (workspace, branch) = far("participant", "away", &[("r_web", json!({}))]);
    assert_eq!(unread(&workspace, &branch, &Of::Together), None);
    // Nobody began it, and the computer that has the code is there.
    let (workspace, branch) = far("participant", "open", &[("r_web", quiet)]);
    assert_eq!(
        super::standing(&workspace, &branch, true),
        Standing::NotStarted("web".into(), true)
    );
    assert!(asked(&workspace, &branch, &Of::Together).is_empty());
}

#[test]
fn the_folder_of_a_member_who_left_is_not_somebodys() {
    let here = ("bat", "Bat");
    let fixing = |name: &str| {
        let mut guest = a_guest("dash", name, here, "fixing", 0);
        guest["by"] = "agent".into();
        let web =
            json!({ "copy": a_copy("same", 0), "guests": [guest], "conflicts": [conflict("bat", "Bat", true, false)] });
        at(&[("r_web", web)])
    };
    // The engine keeps the last name it knew.
    let (workspace, branch) = fixing("Dash");
    let text = |workspace: &Workspace, branch: &Branch| troubles(workspace, branch)[0].line.text.clone();
    let said = text(&workspace, &branch);
    assert!(said.starts_with("The changes of Dash's agent and newer ones"), "{said}");
    // An earlier one does not: it is still not called the change of the person here.
    let (workspace, branch) = fixing("");
    let said = text(&workspace, &branch);
    assert!(
        said.starts_with("The changes of the agent of an earlier member and newer ones"),
        "{said}"
    );
    assert_eq!(troubles(&workspace, &branch)[0].line.acts, [Act::Fix("r_web".into())]);
    let people = people(&workspace, &branch, &Of::Together);
    assert_eq!(people[2].name, "The agent of an earlier member, on this computer");
    assert!(who(&workspace, &branch).contains("the agent of an earlier member"));
    let (workspace, branch) = at(&[("r_web", json!({ "guests": [a_guest("dash", "", here, "changed", 1)] }))]);
    let line = &guests(&workspace, &branch)[0];
    assert_eq!(
        line.text,
        "The agent of an earlier member left 1 file in web on this computer. It is not sent."
    );
    // The own copy does not fit either: then it is the person's.
    let own = json!({ "copy": a_copy("conflict", 0), "guests": [a_guest("dash", "", here, "conflict", 0)],
                      "conflicts": [conflict("bat", "Bat", true, false)] });
    let (workspace, branch) = at(&[("r_web", own)]);
    assert!(text(&workspace, &branch).starts_with("Your changes and newer ones"));
}

#[test]
fn an_agent_at_work_over_there_shows_in_the_list() {
    let guests = json!({ "guests": [a_guest("tomo", "Tomo", SAY, "working", 2)] });
    let (workspace, branch) = far("participant", "open", &[("r_web", guests)]);
    assert_eq!(standing(&workspace, &branch, true).words(), "1 at work");
    assert!(facts(&workspace, &branch, true).contains("Tomo's agent"));
}

#[test]
fn the_folder_of_a_members_agent_can_be_sent_and_removed_here() {
    let here = ("bat", "Bat");
    let web = json!({ "copy": a_copy("same", 0), "guests": [
        a_guest("tomo", "Tomo", here, "changed", 3),
        a_guest("saraa", "Saraa", here, "same", 0),
        a_guest("dorj", "Dorj", here, "working", 1),
    ] });
    let api = json!({ "copy": a_copy("same", 0), "guests": [a_guest("tomo", "Tomo", here, "changed", 1)] });
    let (workspace, branch) = at(&[("r_web", web), ("r_api", api)]);
    let lines = guests(&workspace, &branch);
    assert_eq!(
        lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>(),
        [
            "Tomo's agent left 3 files in web and 1 file in api on this computer. They are not sent.",
            "Saraa's agent has a folder for web on this computer. Everything in it is sent.",
        ],
        "one that works now has a line with Stop"
    );
    let repos = vec!["r_web".to_string(), "r_api".to_string()];
    assert_eq!(
        lines[0].acts,
        [
            Act::Show(vec!["/work/web/tomo".into(), "/work/web/tomo".into()]),
            Act::Remove {
                repos: repos.clone(),
                member: "tomo".into(),
                name: "Tomo's agent".into()
            },
            Act::Send {
                repos,
                whose: Whose::Guest("tomo".into())
            },
        ]
    );
    assert!(lines[0].warn && !lines[1].warn);
    // One whose commit does not fit has no file to send, and is not up to date either.
    let mut waits = a_guest("tomo", "Tomo", here, "conflict", 0);
    let (workspace, branch) = at(&[("r_web", json!({ "guests": [waits.clone()] }))]);
    assert_eq!(
        guests(&workspace, &branch)[0].text,
        "Tomo's agent has a folder for web on this computer. Something in it is not in the branch yet."
    );
    // Its agent gave it up: the person here has the folder, and fixes it there.
    let mut left = conflict("bat", "Bat", true, false);
    left["from_name"] = "Tomo".into();
    let (workspace, branch) = at(&[(
        "r_web",
        json!({ "guests": [waits.clone()], "conflicts": [left.clone()] }),
    )]);
    let line = &troubles(&workspace, &branch)[0].line;
    assert!(
        line.text.starts_with("The changes of Tomo's agent and newer ones"),
        "{}",
        line.text
    );
    assert_eq!(line.acts, [Act::Fix("r_web".into())]);
    (waits["state"], waits["by"], waits["marked"]) = ("fixing".into(), "person".into(), json!(["a.ts"]));
    let (workspace, branch) = at(&[("r_web", json!({ "guests": [waits.clone()], "conflicts": [left] }))]);
    let line = &troubles(&workspace, &branch)[0].line;
    assert!(line.text.ends_with("Still marked: a.ts"), "{}", line.text);
    assert_eq!(line.acts[0], Act::Show(vec!["/work/web/tomo".into()]));
    assert!(guests(&workspace, &branch).is_empty(), "it is said once");
    // While that agent fixes it, nobody here has to.
    waits["by"] = "agent".into();
    let (workspace, branch) = at(&[("r_web", json!({ "guests": [waits] }))]);
    assert!(troubles(&workspace, &branch).is_empty() && guests(&workspace, &branch).is_empty());
    // At the other members the folder is not theirs to touch.
    let (mut workspace, branch) = at(&[(
        "r_web",
        json!({ "guests": [a_guest("tomo", "Tomo", here, "changed", 3)] }),
    )]);
    workspace.me = "saraa".into();
    assert!(guests(&workspace, &branch).is_empty());
}
