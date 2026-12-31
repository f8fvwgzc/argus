//! Branches that several computers have together: whole teams on loopback, with real git and
//! the real link.

use super::*;
use crate::lanes::{NoWork, Sent, Work};
use crate::proto::{AgentTold, ChangesAnswer, ChangesAsk, LaneFetch};
use std::collections::BTreeSet;

mod begins;
mod guests;

const API: &str = "p_api";

fn repos(computer: &Computer, workspace: &str) -> Vec<Value> {
    computer.workspace(workspace)["repos"].as_array().unwrap().clone()
}

/// The id of the repository `name`, `""` when the workspace has none of that name yet.
fn rid(computer: &Computer, workspace: &str, name: &str) -> String {
    let all = repos(computer, workspace);
    let found = all.iter().find(|repo| repo["name"] == name);
    found.map_or(String::new(), |repo| repo["id"].as_str().unwrap().to_string())
}

/// Make a branch, as a click does.
fn makes(computer: &Computer, workspace: &str, name: &str, rids: &[&str]) -> String {
    let body = json!({ "name": name, "repos": rids });
    let made = computer.post(&format!("team/workspaces/{workspace}/branches"), body);
    made.unwrap()["branch"].as_str().unwrap().to_string()
}

fn branch(computer: &Computer, workspace: &str, lid: &str) -> Value {
    let all = computer.workspace(workspace);
    let found = all["branches"].as_array().unwrap().iter().find(|one| one["id"] == lid);
    found.cloned().unwrap_or(Value::Null)
}

/// The branch in one repository, as `computer` shows it.
fn place(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> Value {
    let branch = branch(computer, workspace, lid);
    let repos = branch["repos"].as_array().cloned().unwrap_or_default();
    repos
        .into_iter()
        .find(|repo| repo["repo"] == rid)
        .unwrap_or(Value::Null)
}

fn line(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> Option<String> {
    let place = place(computer, workspace, lid, rid);
    place["line"].as_str().map(str::to_string)
}

fn does(computer: &Computer, workspace: &str, lid: &str, what: &str, body: Value) -> anyhow::Result<Value> {
    computer.post(&format!("team/workspaces/{workspace}/branches/{lid}/{what}"), body)
}

/// The person's copy on `computer`, made when there is none.
fn copy(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> PathBuf {
    wait("the branch is there", || line(computer, workspace, lid, rid).is_some());
    let made = does(computer, workspace, lid, "copy", json!({ "repo": rid })).unwrap();
    PathBuf::from(made["worktree"].as_str().unwrap())
}

fn sends(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> Value {
    does(
        computer,
        workspace,
        lid,
        "send",
        json!({ "repo": rid, "message": "Work" }),
    )
    .unwrap()
}

fn read(folder: &Path, name: &str) -> String {
    std::fs::read_to_string(folder.join(name)).unwrap_or_default()
}

fn write(folder: &Path, name: &str, text: &str) {
    std::fs::write(folder.join(name), text).unwrap();
}

/// Everybody of `all` is at the same commit of the branch.
fn same_line(all: &[&Computer], workspace: &str, lid: &str, rid: &str) -> bool {
    let first = line(all[0], workspace, lid, rid);
    first.is_some() && all.iter().all(|one| line(one, workspace, lid, rid) == first)
}

/// Nothing of the user's own checkout was touched, and there are no branches but the user's
/// and those of the copies.
fn own_checkout_is_as_it_was(root: &Path) {
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(git(root, &["symbolic-ref", "--short", "HEAD"]), "main");
    let branches = git(root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
    for name in branches.lines() {
        assert!(name == "main" || name.starts_with("argus/"), "{name}");
    }
}

#[test]
fn what_one_person_sends_is_in_the_copy_of_the_other() {
    let (bat, saraa, id, bat_root, saraa_root) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "Fix the Login!", &[&cart]);
    wait("saraa sees the branch", || {
        branch(&saraa, &id, &lid)["name"] == "fix-the-login"
    });
    let (here, there) = (copy(&bat, &id, &lid, &cart), copy(&saraa, &id, &lid, &cart));

    write(&here, "cart.rs", "fn total() { 1 }\n");
    let sent = sends(&bat, &id, &lid, &cart);
    assert_eq!((&sent["files"], &sent["left_out"]), (&json!(1), &json!([])), "{sent}");
    wait("the copy of the other one has it", || {
        read(&there, "cart.rs") == "fn total() { 1 }\n"
    });

    // Both at the same moment, in other files. A file with a secret stays where it is.
    write(&here, "a.rs", "// Bat\n");
    write(&there, "b.rs", "// Saraa\n");
    write(&there, ".env", "KEY=1\n");
    sends(&bat, &id, &lid, &cart);
    let sent = sends(&saraa, &id, &lid, &cart);
    assert_eq!(sent["left_out"][0]["path"], ".env", "{sent}");
    wait("both have both", || {
        read(&here, "b.rs") == "// Saraa\n" && read(&there, "a.rs") == "// Bat\n"
    });
    wait("both are at the same commit", || {
        same_line(&[&bat, &saraa], &id, &lid, &cart)
    });
    assert!(!here.join(".env").exists() && there.join(".env").exists());
    // What is never sent does not wait to be sent: not for Saraa, and not for the others.
    wait("nothing waits in the copy of Saraa", || {
        let copy = place(&saraa, &id, &lid, &cart)["copy"].clone();
        (&copy["state"], &copy["files"]) == (&json!("same"), &json!(0))
            && copy["stays"]
                == json!([{ "path": ".env", "why": "a file with this name often holds passwords or keys" }])
    });
    wait("Bat is told the same", || {
        let of_saraa = place(&bat, &id, &lid, &cart)["others"][0].clone();
        (&of_saraa["state"], &of_saraa["files"]) == (&json!("same"), &json!(0))
    });
    write(&there, "c.rs", "// more\n");
    wait("one file waits", || {
        let copy = place(&saraa, &id, &lid, &cart)["copy"].clone();
        (&copy["state"], &copy["files"]) == (&json!("changed"), &json!(1)) && copy["stays"][0]["path"] == ".env"
    });
    std::fs::remove_file(there.join("c.rs")).unwrap();
    let now = place(&bat, &id, &lid, &cart);
    assert_eq!((&now["files"], &now["conflicts"]), (&json!(3), &json!([])), "{now}");
    own_checkout_is_as_it_was(&bat_root);
    own_checkout_is_as_it_was(&saraa_root);

    // Nothing is sent twice, and a second branch of that name is not made.
    let nothing = sends(&bat, &id, &lid, &cart);
    assert_eq!((&nothing["commit"], &nothing["files"]), (&Value::Null, &json!(0)));
    let twice = bat.refused(
        &format!("team/workspaces/{id}/branches"),
        json!({ "name": "fix the login", "repos": [cart] }),
    );
    assert_eq!(twice, "There is a branch with this name.");
}

#[test]
fn a_conflict_waits_for_who_sent_later_and_is_settled_by_hand() {
    let (bat, saraa, id, bat_root, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let (here, there) = (copy(&bat, &id, &lid, &cart), copy(&saraa, &id, &lid, &cart));
    write(&here, "cart.rs", "fn total() { bat }\n");
    write(&there, "cart.rs", "fn total() { saraa }\n");
    sends(&bat, &id, &lid, &cart);
    wait("saraa has the new commit", || {
        same_line(&[&bat, &saraa], &id, &lid, &cart)
    });
    // Her file is as she typed it, and the app says why the copy stays.
    wait("the copy says why it stays", || {
        let copy = place(&saraa, &id, &lid, &cart)["copy"].clone();
        copy["why"].as_str().is_some_and(|why| why.contains("cart.rs"))
    });
    assert_eq!(read(&there, "cart.rs"), "fn total() { saraa }\n");

    sends(&saraa, &id, &lid, &cart);
    let waits = |computer: &Computer| place(computer, &id, &lid, &cart)["conflicts"][0].clone();
    wait("both see the conflict", || {
        waits(&bat).is_object() && waits(&saraa).is_object()
    });
    let (his, hers) = (waits(&bat), waits(&saraa));
    assert_eq!((&his["name"], &his["mine"]), (&json!("Saraa"), &json!(false)), "{his}");
    assert_eq!((&hers["mine"], &hers["files"]), (&json!(true), &json!(["cart.rs"])));
    let before = line(&bat, &id, &lid, &cart);
    let said = |computer: &Computer| -> Vec<Value> {
        let posts = computer.posts(&id).into_iter();
        let conflicts = posts.filter(|post| post["kind"] == "conflict");
        conflicts.map(|post| post["text"].clone()).collect()
    };
    let begins = "#total in cart-demo: changes of Saraa and of the team touch the same lines in 1 file. \
                  Saraa has to fix it.";
    wait("the chat says it once", || said(&saraa) == [begins]);

    let settle = |what: &str| does(&saraa, &id, &lid, "settle", json!({ "repo": cart, "do": what })).unwrap();
    let begun = settle("start");
    assert_eq!(
        (&begun["state"], &begun["marked"]),
        (&json!("fixing"), &json!(["cart.rs"]))
    );
    assert!(read(&there, "cart.rs").contains("<<<<<<<"));
    // While marks are left nothing goes out.
    let not_yet = settle("done");
    assert_eq!(
        (&not_yet["state"], &not_yet["marked"]),
        (&json!("fixing"), &json!(["cart.rs"]))
    );
    never("a file with marks leaves this computer", || {
        line(&bat, &id, &lid, &cart) != before
    });
    let all = git(&bat_root, &["rev-list", "--all"]);
    for commit in all.lines() {
        assert!(
            !git(&bat_root, &["show", &format!("{commit}:cart.rs")]).contains("<<<<"),
            "{commit}"
        );
    }

    assert_eq!(settle("stop")["state"], "stopped");
    assert_eq!(read(&there, "cart.rs"), "fn total() { saraa }\n");
    settle("start");
    write(&there, "cart.rs", "fn total() { bat + saraa }\n");
    assert_eq!(settle("done")["state"], "done");
    wait("both have what was settled", || {
        read(&here, "cart.rs") == "fn total() { bat + saraa }\n" && same_line(&[&bat, &saraa], &id, &lid, &cart)
    });
    wait("nothing waits any more", || {
        waits(&bat).is_null() && waits(&saraa).is_null()
    });
    wait("the chat says that it is over", || {
        said(&saraa) == [begins, "#total in cart-demo: the conflict is fixed."]
    });
}

#[test]
fn when_the_computer_that_keeps_a_branch_is_away_the_others_go_on() {
    let (bat, saraa, id, root, _) = pair();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&root);
    joins(&bat, &tomo, &id, "Tomo", "participant");
    wait("saraa and tomo see each other", || {
        saraa.sees(&id, &tomo) == "online" && tomo.sees(&id, &saraa) == "online"
    });
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "login", &[&cart]);
    let [his, hers, third] = [&bat, &saraa, &tomo].map(|one| copy(one, &id, &lid, &cart));
    write(&his, "a.rs", "// before\n");
    sends(&bat, &id, &lid, &cart);
    wait("everybody has it", || {
        read(&hers, "a.rs") == read(&his, "a.rs") && read(&third, "a.rs") == read(&his, "a.rs")
    });

    bat.switch(false);
    wait("he is away", || {
        saraa.sees(&id, &bat) == "away" && tomo.sees(&id, &bat) == "away"
    });
    write(&hers, "b.rs", "// while he is away\n");
    sends(&saraa, &id, &lid, &cart);
    wait("somebody else puts the branch together", || {
        read(&third, "b.rs") == "// while he is away\n"
    });
    write(&his, "c.rs", "// alone\n");
    sends(&bat, &id, &lid, &cart);

    bat.switch(true);
    wait("everybody has everything", || {
        let all = [&his, &hers, &third];
        let has = |name: &str| all.iter().all(|folder| folder.join(name).exists());
        has("b.rs") && has("c.rs") && same_line(&[&bat, &saraa, &tomo], &id, &lid, &cart)
    });
}

#[test]
fn a_branch_is_also_in_a_repository_its_maker_does_not_have() {
    let (bat, saraa, id, _, _) = pair();
    let pay_root = saraa.second_project(API, "pay-demo", None);
    saraa
        .post(&format!("team/workspaces/{id}/repos"), json!({ "project_id": API }))
        .unwrap();
    wait("bat sees the second repository", || {
        !rid(&bat, &id, "pay-demo").is_empty()
    });
    let (cart, pay) = (rid(&bat, &id, "cart-demo"), rid(&bat, &id, "pay-demo"));
    let lid = makes(&bat, &id, "login", &[&cart, &pay]);
    assert_eq!(place(&bat, &id, &lid, &pay)["connected"], false);
    let no = does(&bat, &id, &lid, "copy", json!({ "repo": pay }))
        .unwrap_err()
        .to_string();
    assert_eq!(no, "pay-demo is not connected on this computer.");

    // She has both, and begins it where he cannot.
    let folder = copy(&saraa, &id, &lid, &pay);
    write(&folder, "login.rs", "// login\n");
    sends(&saraa, &id, &lid, &pay);
    let numbers = |computer: &Computer| {
        let place = place(computer, &id, &lid, &pay);
        (place["ahead"].clone(), place["files"].clone())
    };
    wait("bat sees the numbers", || numbers(&bat) == (json!(1), json!(1)));

    // With a clone of it he has the code too.
    bat.second_project(API, "pay-demo", Some(&pay_root));
    let body = json!({ "project_id": API });
    bat.post(&format!("team/workspaces/{id}/repos/{pay}"), body).unwrap();
    let his = copy(&bat, &id, &lid, &pay);
    assert_eq!(read(&his, "login.rs"), "// login\n");
}

#[test]
fn a_viewer_reads_names_and_numbers_and_gets_no_code() {
    let (bat, saraa, id, root, _) = pair();
    let tomo = Computer::on("Tomo");
    let tomo_root = tomo.clone_of(&root);
    joins(&bat, &tomo, &id, "Tomo", "viewer");
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "login", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    write(&here, "secret-plan.rs", "// plan\n");
    let sent = sends(&bat, &id, &lid, &cart);
    let commit = sent["commit"].as_str().unwrap().to_string();
    wait("the viewer sees the numbers", || {
        place(&tomo, &id, &lid, &cart)["ahead"] == 1
    });
    wait("the participant has it", || {
        line(&saraa, &id, &lid, &cart) == Some(commit.clone())
    });

    for (what, body) in [
        ("copy", json!({ "repo": cart })),
        ("send", json!({ "repo": cart, "message": "x" })),
        ("settle", json!({ "repo": cart, "do": "start" })),
        ("pull", json!({ "repos": [cart], "title": "x" })),
        ("push", json!({ "repo": cart })),
    ] {
        let no = does(&tomo, &id, &lid, what, body).unwrap_err().to_string();
        assert_eq!(no, "A viewer cannot do this.", "{what}");
    }
    let path = format!("team/workspaces/{id}/branches");
    assert_eq!(
        tomo.refused(&path, json!({ "name": "x", "repos": [cart] })),
        "A viewer cannot do this."
    );
    let diff = format!("team/workspaces/{id}/diff?repo={cart}&branch={lid}&of=line");
    assert_eq!(
        tomo.call("GET", &diff, Value::Null).unwrap_err().to_string(),
        "A viewer cannot do this."
    );

    // Nor does another program on that computer get it.
    let asks = LaneFetch {
        t: "lane".to_string(),
        w: id.clone(),
        rid: cart.clone(),
        lid: lid.clone(),
        commit,
        ..LaneFetch::default()
    };
    let mut stream = tomo.team.link().open_stream(&bat.me(), &asks).unwrap();
    let answer = stream.reader.read_answer(Duration::from_secs(5)).unwrap_or_default();
    let answer: FetchAnswer = serde_json::from_value(answer.unwrap_or_default()).unwrap_or_default();
    assert!(!answer.ok, "{answer:?}");
    // Also not from a folder that Bat shows to those who take part.
    bat.works_on("main", &["cart.rs"], Vec::new());
    bat.post(&format!("team/workspaces/{id}"), json!({ "show_open": true }))
        .unwrap();
    wait("he shows it", || {
        bat.member(&bat.workspace(&id), &bat)["worktrees"][0]["open"] == true
    });
    let line = ChangesAsk {
        t: "changes".to_string(),
        w: id.clone(),
        rid: cart.clone(),
        of: "line".to_string(),
        lid: Some(lid.clone()),
        ..ChangesAsk::default()
    };
    let folder = ChangesAsk {
        of: "worktree".to_string(),
        lid: None,
        worktree: Some("cart-demo".to_string()),
        ..line.clone()
    };
    let asks = |computer: &Computer, asks: &ChangesAsk| -> ChangesAnswer {
        let mut stream = computer.team.link().open_stream(&bat.me(), asks).unwrap();
        let answer = stream.reader.read_answer(Duration::from_secs(20)).unwrap_or_default();
        serde_json::from_value(answer.unwrap_or_default()).unwrap_or_default()
    };
    assert!(asks(&saraa, &folder).ok, "who takes part gets it");
    let answer = asks(&tomo, &folder);
    assert!(!answer.ok && answer.review.is_none(), "{answer:?}");
    let answer = asks(&tomo, &line);
    assert!(!answer.ok && answer.review.is_none(), "{answer:?}");
    never("a commit reaches the viewer", || {
        !git(&tomo_root, &["for-each-ref", "refs/argus", "refs/heads/argus"]).is_empty()
    });
}

// ------------------------------------------------------------------------- turns of an agent

fn begins(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> Result<Work, NoWork> {
    computer
        .team
        .begin_work(&computer.host, workspace, lid, &[rid.to_string()], true)
}

fn ends(computer: &Computer, work: Work, well: bool) -> Vec<Sent> {
    computer
        .team
        .end_work(&computer.host, work, "Count the total", None, well)
}

#[test]
fn a_turn_sends_what_it_did_when_it_ended_well_and_nothing_else() {
    let (bat, saraa, id, _, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let there = copy(&saraa, &id, &lid, &cart);
    let before = line(&bat, &id, &lid, &cart);

    let work = begins(&bat, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    assert!(
        !work.cut && dir.to_string_lossy().ends_with("-agent"),
        "{}",
        dir.display()
    );
    write(&dir, "half.rs", "// half\n");
    // Some agents commit by themselves.
    git(&dir, &["add", "half.rs"]);
    git(&dir, &["commit", "--quiet", "-m", "Half of it"]);
    write(&dir, "cart.rs", "fn total() { half }\n");
    // Stopped, failed or cut: what lies there stays, and is told to whoever asked.
    let left = ends(&bat, work, false);
    assert_eq!((left[0].files, &left[0].commit), (2, &None), "{left:?}");
    never("half of the work goes out", || line(&saraa, &id, &lid, &cart) != before);

    let work = begins(&bat, &id, &lid, &cart).unwrap();
    assert!(work.cut, "the next turn is told");
    assert_eq!(read(&dir, "cart.rs"), "fn total() { half }\n");
    write(&dir, "cart.rs", "fn total() { whole }\n");
    let sent = ends(&bat, work, true);
    assert!(sent[0].commit.is_some() && sent[0].files == 2, "{sent:?}");
    wait("the other copy has it", || {
        read(&there, "cart.rs") == "fn total() { whole }\n" && read(&there, "half.rs") == "// half\n"
    });

    // Something a person left in the agent's copy is not the agent's to send.
    write(&dir, "notes.rs", "// mine\n");
    let held = begins(&bat, &id, &lid, &cart).map(|_| ()).unwrap_err();
    assert_eq!(held, NoWork::Held);
    does(&bat, &id, &lid, "undo", json!({ "repo": cart, "agent": true })).unwrap();
    assert!(!dir.join("notes.rs").exists());
    let kept = git(&dir, &["for-each-ref", "--format=%(objectname)", "refs/argus/undone"]);
    assert_eq!(
        git(&dir, &["show", &format!("{kept}:notes.rs")]),
        "// mine",
        "it can be had back"
    );
    // One that nobody sends keeps the agent from nothing.
    write(&dir, ".env", "KEY=1\n");
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    assert!(!work.cut && work.copies[0].conflict.is_none());

    // An undo takes what the agent committed by itself too: a stopped turn is never sent.
    let before = line(&bat, &id, &lid, &cart);
    write(&dir, "wrong.rs", "// wrong\n");
    git(&dir, &["add", "wrong.rs"]);
    git(&dir, &["commit", "--quiet", "-m", "Wrong"]);
    write(&dir, "more.rs", "// more\n");
    ends(&bat, work, false);
    does(&bat, &id, &lid, "undo", json!({ "repo": cart, "agent": true })).unwrap();
    assert!(!dir.join("wrong.rs").exists() && !dir.join("more.rs").exists());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(line(&bat, &id, &lid, &cart), before);
    let kept = git(&dir, &["for-each-ref", "--format=%(objectname)", "refs/argus/undone"]);
    assert_eq!(git(&dir, &["show", &format!("{kept}:wrong.rs")]), "// wrong");
}

#[test]
fn an_agent_that_may_change_code_settles_the_conflict_of_its_own_work() {
    let (bat, saraa, id, _, _) = pair();
    saraa.team.agent_told(
        &id,
        AgentTold {
            level: "changes".to_string(),
            by: Some("codex".to_string()),
            state: "ready".to_string(),
            ..AgentTold::default()
        },
    );
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    wait("saraa has the branch", || line(&saraa, &id, &lid, &cart).is_some());
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    write(&dir, "cart.rs", "fn total() { agent }\n");
    write(&here, "cart.rs", "fn total() { bat }\n");
    sends(&bat, &id, &lid, &cart);
    wait("saraa's line went on", || same_line(&[&bat, &saraa], &id, &lid, &cart));
    ends(&saraa, work, true);
    wait("the conflict is the agent's", || {
        let conflict = place(&saraa, &id, &lid, &cart)["conflicts"][0].clone();
        conflict["mine"] == true && conflict["by_agent"] == true
    });

    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    assert_eq!(work.copies[0].conflict, Some(vec!["cart.rs".to_string()]));
    assert!(read(&dir, "cart.rs").contains("<<<<<<<"));
    // It did not finish: the marks stay here.
    let sent = ends(&saraa, work, true);
    assert_eq!(
        (&sent[0].commit, &sent[0].marked),
        (&None, &vec!["cart.rs".to_string()]),
        "{sent:?}"
    );
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    write(&dir, "cart.rs", "fn total() { bat + agent }\n");
    let sent = ends(&saraa, work, true);
    assert!(sent[0].commit.is_some() && sent[0].marked.is_empty(), "{sent:?}");
    wait("bat has what the agent settled", || {
        read(&here, "cart.rs") == "fn total() { bat + agent }\n"
    });
}

/// The agent of `computer` may change code, and settles its own conflicts.
fn may_change_code(computer: &Computer, workspace: &str) {
    let level = AgentTold {
        level: "changes".to_string(),
        by: Some("codex".to_string()),
        state: "ready".to_string(),
        ..AgentTold::default()
    };
    computer.team.agent_told(workspace, level);
}

#[test]
fn a_conflict_in_files_without_marks_waits_for_the_person_and_not_for_the_agent() {
    let (bat, saraa, id, _, _) = pair();
    may_change_code(&saraa, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    // One side takes a file out that the other one changes, and both have another picture.
    std::fs::remove_file(here.join("cart.rs")).unwrap();
    std::fs::write(here.join("logo.png"), b"\x89PNG\0 bat").unwrap();
    write(&dir, "cart.rs", "fn total() { agent }\n");
    std::fs::write(dir.join("logo.png"), b"\x89PNG\0 agent").unwrap();
    sends(&bat, &id, &lid, &cart);
    wait("saraa's line went on", || same_line(&[&bat, &saraa], &id, &lid, &cart));
    ends(&saraa, work, true);
    let conflict = || place(&saraa, &id, &lid, &cart)["conflicts"][0].clone();
    wait("the conflict is told", || conflict()["mine"] == true);

    let (before, head) = (line(&bat, &id, &lid, &cart), git(&dir, &["rev-parse", "HEAD"]));
    let by_hand = |computer: &Computer| {
        let posts = computer.posts(&id).into_iter();
        let text = "#total in cart-demo: Saraa fixes the conflict by hand.";
        posts.filter(|post| post["text"] == text).count()
    };
    for _ in 0..2 {
        assert!(matches!(begins(&saraa, &id, &lid, &cart), Err(NoWork::Conflict)));
        // Nothing of it is in the folder, and nothing was committed.
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
        assert_eq!(read(&dir, "cart.rs"), "fn total() { agent }\n");
    }
    wait("both are told whose it is", || {
        by_hand(&bat) == 1 && by_hand(&saraa) == 1 && conflict()["by_agent"] == false
    });
    assert_eq!(line(&bat, &id, &lid, &cart), before);

    // She looks at each file and says so.
    let settle = |body: Value| does(&saraa, &id, &lid, "settle", body).unwrap();
    let begun = settle(json!({ "repo": cart, "do": "start" }));
    let both = json!(["cart.rs", "logo.png"]);
    assert_eq!(
        (&begun["state"], &begun["choose"]),
        (&json!("fixing"), &both),
        "{begun}"
    );
    let folder = PathBuf::from(begun["worktree"].as_str().unwrap());
    write(&folder, "cart.rs", "fn total() { agent }\n");
    let one = settle(json!({ "repo": cart, "do": "done", "chosen": ["cart.rs"] }));
    assert_eq!(
        (&one["state"], &one["marked"]),
        (&json!("fixing"), &json!(["logo.png"]))
    );
    let done = settle(json!({ "repo": cart, "do": "done", "chosen": both }));
    assert_eq!(done["state"], "done", "{done}");
    wait("both have what she chose", || {
        read(&here, "cart.rs") == "fn total() { agent }\n" && conflict().is_null()
    });
    assert_eq!((by_hand(&bat), by_hand(&saraa)), (1, 1));
}

/// Its commit comes back to the member who puts the branch together, and that takes a moment. A
/// question to the agent in it finds a conflict in the last list that is none any more.
#[test]
fn an_agent_that_settled_a_conflict_goes_on_before_the_branch_has_it() {
    let (bat, saraa, id, bat_root, _) = pair();
    may_change_code(&saraa, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    write(&dir, "cart.rs", "fn total() { agent }\n");
    write(&here, "cart.rs", "fn total() { bat }\n");
    sends(&bat, &id, &lid, &cart);
    wait("saraa's line went on", || same_line(&[&bat, &saraa], &id, &lid, &cart));
    ends(&saraa, work, true);
    let conflicts = || place(&saraa, &id, &lid, &cart)["conflicts"].clone();
    wait("the conflict is the agent's", || conflicts()[0]["by_agent"] == true);
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    write(&dir, "cart.rs", "fn total() { bat + agent }\n");

    // Bat's computer has the branch, and it is busy.
    let busy = argus_projects::quiet::hold(&bat_root, std::time::Duration::from_secs(20)).unwrap();
    let sent = ends(&saraa, work, true);
    assert!(sent[0].commit.is_some() && sent[0].marked.is_empty(), "{sent:?}");
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    assert_eq!(work.copies[0].conflict, None);
    assert_eq!(read(&dir, "cart.rs"), "fn total() { bat + agent }\n");
    assert_eq!(conflicts()[0]["mine"], true, "it still stands in the list");
    write(&dir, "more.rs", "// more\n");
    let sent = ends(&saraa, work, true);
    assert!(sent[0].commit.is_some(), "{sent:?}");
    drop(busy);
    wait("bat has all of it", || {
        read(&here, "cart.rs") == "fn total() { bat + agent }\n" && here.join("more.rs").exists()
    });
    assert_eq!(conflicts(), json!([]));
    let twice = |post: &Value| post["text"].as_str().is_some_and(|text| text.contains("by hand"));
    assert!(!saraa.posts(&id).iter().any(twice));
}

/// The agent can have tried twice, somebody can have stopped it, or it could not begin.
#[test]
fn a_conflict_that_goes_from_the_agent_to_its_person_is_told_in_one_true_sentence() {
    let (bat, saraa, id, _, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "login", &[&cart]);
    wait("saraa has the branch", || line(&saraa, &id, &lid, &cart).is_some());
    saraa.team.leave_conflict(&saraa.host, &id, &lid, &cart);
    for computer in [&bat, &saraa] {
        wait("the chat says who does it now", || {
            computer.posts(&id).iter().any(|post| {
                post["kind"] == "conflict" && post["text"] == "#login in cart-demo: Saraa fixes the conflict by hand."
            })
        });
    }
}

#[test]
fn a_conflict_that_somebody_else_settled_does_not_hold_the_agent_up() {
    let (bat, saraa, id, _, _) = pair();
    let level = AgentTold {
        level: "changes".to_string(),
        by: Some("codex".to_string()),
        state: "ready".to_string(),
        ..AgentTold::default()
    };
    saraa.team.agent_told(&id, level);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    write(&dir, "cart.rs", "fn total() { agent }\n");
    write(&here, "cart.rs", "fn total() { bat }\n");
    sends(&bat, &id, &lid, &cart);
    let sent = ends(&saraa, work, true)[0].commit.clone().unwrap();
    wait("the conflict is told", || {
        place(&saraa, &id, &lid, &cart)["conflicts"][0]["mine"] == true
    });
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    assert!(work.copies[0].conflict.is_some());
    ends(&saraa, work, false);

    // Bat puts both together himself, with git.
    wait("the commit is here", || {
        Command::new("git")
            .arg("-C")
            .arg(&here)
            .args(["cat-file", "-e", &sent])
            .status()
            .unwrap()
            .success()
    });
    git(&here, &["merge", "--quiet", "-s", "ours", "-m", "Both", &sent]);
    wait("the conflict is gone", || {
        place(&saraa, &id, &lid, &cart)["conflicts"] == json!([]) && same_line(&[&bat, &saraa], &id, &lid, &cart)
    });
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    assert!(work.copies[0].conflict.is_none(), "there is nothing to settle any more");
    assert_eq!(read(&dir, "cart.rs"), "fn total() { bat }\n");
    ends(&saraa, work, true);
}

// ------------------------------------------------------------------------ what a copy needs

const GONE: &str = "This copy belongs to a repository folder that is no longer there. Your files are still in ";
const THEN: &str = ". Take what you need, delete that folder, then make a new copy.";

#[test]
fn a_copy_whose_repository_was_moved_or_cloned_again_says_what_to_do() {
    let (bat, saraa, id, bat_root, saraa_root) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let (here, there) = (copy(&bat, &id, &lid, &cart), copy(&saraa, &id, &lid, &cart));
    for folder in [&here, &there] {
        write(folder, "work.rs", "// an hour of work\n");
    }
    // Bat gives the folder of his repository another name. Saraa clones hers again.
    let moved = bat_root.parent().unwrap().join("cart-moved");
    std::fs::rename(&bat_root, &moved).unwrap();
    bat.has_project(&moved);
    std::fs::remove_dir_all(&saraa_root).unwrap();
    let from = format!("file://{}", moved.display());
    git(
        saraa_root.parent().unwrap(),
        &["clone", "--quiet", &from, saraa_root.to_str().unwrap()],
    );
    let ((bat, _), (saraa, _)) = (starts_again(bat), starts_again(saraa));
    for (one, folder) in [(&bat, &here), (&saraa, &there)] {
        let said = format!("{GONE}{}{THEN}", folder.display());
        let shown = || place(one, &id, &lid, &cart)["copy"].clone();
        wait("the copy says what became of it", || shown()["why"] == said.as_str());
        let copy = shown();
        assert_eq!(
            (&copy["state"], &copy["files"]),
            (&json!("changed"), &json!(0)),
            "{copy}"
        );
        let body = json!({ "repo": cart, "message": "Work" });
        let no = does(one, &id, &lid, "send", body).unwrap_err().to_string();
        assert!(no.contains(&GONE[1..]), "{no}");
        assert_eq!(read(folder, "work.rs"), "// an hour of work\n");
        // As the sentence says.
        std::fs::remove_dir_all(folder).unwrap();
        let new = copy_when_it_goes(one, &id, &lid, &cart);
        write(&new, "again.rs", "// again\n");
        assert!(sends(one, &id, &lid, &cart)["commit"].is_string());
        wait("it is a copy as every other", || shown()["state"] == "same");
    }
}

/// A new copy as soon as this computer knows where the branch is.
fn copy_when_it_goes(computer: &Computer, workspace: &str, lid: &str, rid: &str) -> PathBuf {
    let mut made = Value::Null;
    wait("a new copy is made", || {
        made = does(computer, workspace, lid, "copy", json!({ "repo": rid })).unwrap_or_default();
        made["worktree"].is_string()
    });
    PathBuf::from(made["worktree"].as_str().unwrap())
}

#[test]
fn what_an_agent_left_out_does_not_hold_it_up_after_a_conflict() {
    let (bat, saraa, id, _, _) = pair();
    may_change_code(&saraa, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    // More of them than a look sorts.
    std::fs::create_dir(dir.join("keys")).unwrap();
    for number in 0..1_002 {
        write(&dir, &format!("keys/{number:04}.pem"), "");
    }
    write(&dir, "cart.rs", "fn total() { agent }\n");
    write(&here, "cart.rs", "fn total() { bat }\n");
    sends(&bat, &id, &lid, &cart);
    wait("saraa's line went on", || same_line(&[&bat, &saraa], &id, &lid, &cart));
    assert_eq!(ends(&saraa, work, true)[0].left_out.len(), 1_002);
    wait("the conflict is the agent's", || {
        place(&saraa, &id, &lid, &cart)["conflicts"][0]["by_agent"] == true
    });
    let work = begins(&saraa, &id, &lid, &cart).unwrap();
    assert!(work.copies[0].conflict.is_some());
    write(&dir, "cart.rs", "fn total() { bat + agent }\n");
    assert!(ends(&saraa, work, true)[0].commit.is_some());
    wait("bat has it", || {
        read(&here, "cart.rs") == "fn total() { bat + agent }\n"
    });
    let next = begins(&saraa, &id, &lid, &cart).unwrap();
    assert_eq!((next.cut, &next.copies[0].conflict), (false, &None));
}

#[test]
fn the_end_of_a_turn_waits_for_its_repository() {
    let (bat, saraa, id, bat_root, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let there = copy(&saraa, &id, &lid, &cart);
    wait("bat has the branch", || line(&bat, &id, &lid, &cart).is_some());
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    write(&work.copies[0].dir, "cart.rs", "fn total() { agent }\n");
    // Longer than a step waits, as when somebody makes a copy of a large repository.
    let busy = std::time::Duration::from_secs(12);
    let (tell, held) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let has = argus_projects::quiet::hold(&bat_root, std::time::Duration::from_secs(20));
        tell.send(has.is_some()).unwrap();
        std::thread::sleep(busy);
    });
    assert!(held.recv().unwrap());
    let sent = ends(&bat, work, true);
    assert!(sent[0].commit.is_some() && sent[0].why.is_none(), "{sent:?}");
    other.join().unwrap();
    wait("saraa has it", || read(&there, "cart.rs") == "fn total() { agent }\n");
}

#[test]
fn after_a_turn_that_did_nothing_the_files_there_are_not_its_own() {
    let (bat, _saraa, id, _, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    wait("bat has the branch", || line(&bat, &id, &lid, &cart).is_some());
    // The program for the agent is missing, or somebody stopped it at once.
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    let dir = work.copies[0].dir.clone();
    assert_eq!(ends(&bat, work, false)[0].files, 0);
    write(&dir, "notes.rs", "// of the person\n");
    assert!(matches!(begins(&bat, &id, &lid, &cart), Err(NoWork::Held)));
    // One that left something goes on with it.
    std::fs::remove_file(dir.join("notes.rs")).unwrap();
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    write(&dir, "half.rs", "// half\n");
    assert_eq!(ends(&bat, work, false)[0].files, 1);
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    assert!(work.cut);
    // And one that did nothing after it does not make that somebody else's.
    ends(&bat, work, false);
    assert!(begins(&bat, &id, &lid, &cart).unwrap().cut);
}

// ------------------------------------------------------------------------------ pull requests

#[test]
fn a_pull_request_is_shown_to_everybody_and_named_in_the_next_one() {
    let bat = Computer::on("Mac of Bat");
    let root = bat.project();
    git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "https://bat:word@github.com/bat/cart-demo.git",
        ],
    );
    git(&root, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(
        &root,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    bat.second_project(API, "pay-demo", None);
    let made = bat
        .post(
            "team/workspaces",
            json!({ "project_ids": [PROJECT, API], "name": "shop" }),
        )
        .unwrap();
    let id = made["workspace"]["id"].as_str().unwrap().to_string();
    let saraa = Computer::on("Saraa");
    // Each computer has the address from its own clone: none is told to the others.
    let there = saraa.clone_of(&root);
    let address = "git@github.com:bat/cart-demo.git";
    let _ = Command::new("git")
        .arg("-C")
        .arg(&there)
        .args(["remote", "remove", "origin"])
        .output();
    git(&there, &["remote", "add", "origin", address]);
    joins(&bat, &saraa, &id, "Saraa", "participant");
    let (cart, pay) = (rid(&bat, &id, "cart-demo"), rid(&bat, &id, "pay-demo"));
    let lid = makes(&bat, &id, "login", &[&cart, &pay]);
    wait("both are begun", || {
        line(&bat, &id, &lid, &cart).is_some() && line(&bat, &id, &lid, &pay).is_some()
    });

    // Without the program for it, or without a remote, the user is told why.
    wait("the app knows why not", || {
        place(&bat, &id, &lid, &pay)["pull_ready"]["why"]
            == "pay-demo had no remote when it was connected here. Add one, and connect it again."
    });
    let no_gh = place(&bat, &id, &lid, &cart)["pull_ready"].clone();
    assert!(
        no_gh["ok"] == false && no_gh["why"].as_str().unwrap().contains("gh is not installed"),
        "{no_gh}"
    );
    let body = json!({ "repos": [cart], "title": "Add the login", "body": "", "draft": true });
    does(&bat, &id, &lid, "pull", body).unwrap();
    wait("it says that it failed", || {
        place(&bat, &id, &lid, &cart)["publishing"]["state"] == "failed"
    });
    let no_title = does(&bat, &id, &lid, "pull", json!({ "repos": [cart] }))
        .unwrap_err()
        .to_string();
    assert_eq!(no_title, "The pull request needs a title.");

    // As if GitHub had taken it.
    let inner = &bat.team.inner;
    let at = inner.at(&bat.host, &id, &lid, &cart).unwrap();
    let opened = |state: &str| {
        let pull = crate::proto::WirePull {
            number: 12,
            state: state.to_string(),
            draft: true,
            head: line(&bat, &id, &lid, &cart).unwrap(),
            who: bat.me().hex(),
            ..Default::default()
        };
        let mut st = inner.state();
        let space = st.spaces.get_mut(&id).unwrap();
        inner.pull_is(&*bat.host, space, &at, pull, true).unwrap();
    };
    opened("open");
    let shown = || place(&saraa, &id, &lid, &cart)["pull"].clone();
    wait("the other one sees it", || shown()["number"] == 12);
    let pull = shown();
    assert_eq!(
        pull["url"], "https://github.com/bat/cart-demo/pull/12",
        "no name and no password"
    );
    assert_eq!(
        (&pull["state"], &pull["draft"], &pull["mine"]),
        (&json!("open"), &json!(true), &json!(false))
    );
    wait("the chat says it", || {
        saraa.posts(&id).iter().any(|post| post["kind"] == "pull")
    });
    let other = inner.at(&bat.host, &id, &lid, &pay).unwrap();
    let text = inner.with_the_others(&other, "What was done.");
    let names = "What was done.\n\nThe same branch in other repositories:\n\n- cart-demo: https://github.com/bat/cart-demo/pull/12";
    assert_eq!(text, names);
    assert_eq!(inner.with_the_others(&at, "Alone."), "Alone.");
    // What is written into the settings of git later does not lead anybody somewhere else.
    git(
        &there,
        &["remote", "set-url", "origin", "git@github.com:other/thing.git"],
    );
    opened("merged");
    wait("the other one sees that it is merged", || shown()["state"] == "merged");
    assert_eq!(shown()["url"], pull["url"]);
    assert_eq!(inner.with_the_others(&other, "What was done."), "What was done.");
}

// ----------------------------------------------------------------------------- what it shows

/// Each key of `sample` is in `answer` and none is new. Of a list the first entry is looked at.
fn has_its_keys(at: &str, sample: &Value, answer: &Value) {
    match (sample, answer) {
        (Value::Object(sample), Value::Object(answer)) => {
            let (of, is): (BTreeSet<_>, BTreeSet<_>) = (sample.keys().collect(), answer.keys().collect());
            assert_eq!(of, is, "{at}");
            for (key, sample) in sample {
                has_its_keys(&format!("{at}.{key}"), sample, &answer[key]);
            }
        }
        (Value::Array(sample), Value::Array(answer)) => {
            if let (Some(sample), Some(answer)) = (sample.first(), answer.first()) {
                has_its_keys(&format!("{at}[]"), sample, answer);
            }
        }
        _ => {}
    }
}

#[test]
fn the_changes_of_a_teammate_can_be_read_while_they_are_made() {
    let (bat, saraa, id, _, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    copy(&bat, &id, &lid, &cart);
    let there = copy(&saraa, &id, &lid, &cart);
    write(&there, "cart.rs", "fn total() { typed }\n");
    write(&there, ".env", "KEY=1\n");
    let shown = |rest: &str| {
        let of = saraa.me().hex();
        bat.get(&format!(
            "team/workspaces/{id}/diff?repo={cart}&branch={lid}&of={of}{rest}"
        ))
    };
    wait("the list of files is there", || {
        let now = shown("");
        let files = now["review"]["files"].as_array().cloned().unwrap_or_default();
        now["state"] == "ready" && files.iter().any(|file| file["path"] == "cart.rs")
    });
    let now = shown("");
    let sample: Value = serde_json::from_str(include_str!("contract/diff.json")).unwrap();
    let keys = |of: &Value| of.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(keys(&now), keys(&sample));
    wait("the lines are there", || {
        shown("&path=cart.rs")["diff"].to_string().contains("typed")
    });
    wait("a secret is not", || shown("&path=.env")["state"] != "asking");
    assert!(!shown("&path=.env").to_string().contains("KEY=1"));
    write(&there, "cart.rs", "fn total() { typed on }\n");
    wait("it goes on", || {
        shown("&path=cart.rs")["diff"].to_string().contains("typed on")
    });
    // His own copy and the branch itself are read here.
    for of in ["mine", "line"] {
        let path = format!("team/workspaces/{id}/diff?repo={cart}&branch={lid}&of={of}");
        wait("a look of his own", || bat.get(&path)["state"] == "ready");
    }
}

#[test]
fn another_folder_of_a_member_is_read_only_while_its_owner_shows_it() {
    let (bat, saraa, id, _, first) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    // Programs for agents call each worktree like the repository.
    let second = saraa.dir.path().join("made/cart-demo");
    git(
        &first,
        &["worktree", "add", "-q", "-b", "prices", second.to_str().unwrap()],
    );
    let second = second.canonicalize().unwrap();
    write(&first, "cart.rs", "fn total() { first }\n");
    write(&second, "cart.rs", "fn total() { typed }\n");
    write(&second, "diary.txt", "private\n");
    saraa.daemon.projects.lock().unwrap()[0].worktrees.push(second.clone());
    let local = Local {
        worktrees: crate::repo::worktrees_of(&saraa.daemon.projects()[0]),
        running: Vec::new(),
    };
    let names: Vec<&str> = local.worktrees.iter().map(|tree| tree.name.as_str()).collect();
    assert_eq!(names, ["cart-demo", "cart-demo (2)"], "each can be asked for");
    saraa.daemon.local.lock().unwrap().insert(PROJECT.to_string(), local);

    let shown = |name: &str, rest: &str| {
        let of = saraa.me().hex();
        bat.get(&format!(
            "team/workspaces/{id}/diff?repo={cart}&worktree={name}&of={of}{rest}"
        ))
    };
    const SECOND: &str = "cart-demo%20(2)";
    let is_closed = |rest: &str| {
        let now = shown(SECOND, rest);
        let nothing = now["review"].is_null() && now["diff"].is_null();
        nothing && now["why"] == "Saraa's computer does not show this."
    };
    let trees = || bat.member(&bat.workspace(&id), &saraa)["worktrees"].clone();
    wait("Bat sees her folders", || trees()[1]["name"] == "cart-demo (2)");
    wait("nobody looks into them", || is_closed(""));

    let path = format!("team/workspaces/{id}");
    saraa.post(&path, json!({ "show_open": true })).unwrap();
    wait("the row says that it can be opened", || trees()[1]["open"] == true);
    wait("the files are there", || {
        let now = shown(SECOND, "");
        now["state"] == "ready" && now["review"]["files"][0]["path"] == "cart.rs"
    });
    let now = shown(SECOND, "");
    let sample: Value = serde_json::from_str(include_str!("contract/diff.json")).unwrap();
    let keys = |of: &Value| of.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(keys(&now), keys(&sample));
    let review = &now["review"];
    assert_eq!(
        (&review["worktree"], &review["branch"]),
        (&json!("cart-demo (2)"), &json!("prices"))
    );
    assert_eq!(
        review["files"].as_array().unwrap().len(),
        1,
        "only what git tracks: {now}"
    );
    wait("the lines are there", || {
        shown(SECOND, "&path=cart.rs")["diff"].to_string().contains("typed")
    });
    wait("each folder has its own", || {
        shown("cart-demo", "&path=cart.rs")["diff"]
            .to_string()
            .contains("first")
    });
    assert!(!shown(SECOND, "&path=diary.txt").to_string().contains("private"));
    wait("a new file is not shown", || {
        shown(SECOND, "&path=diary.txt")["state"] != "asking"
    });
    assert!(!shown(SECOND, "&path=diary.txt").to_string().contains("private"));
    // Committed they are still her changes. What she wrote about them is not told.
    git(&second, &["commit", "-q", "-a", "-m", "Before I leave"]);
    write(&second, "cart.rs", "fn total() { typed on }\n");
    wait("it goes on", || {
        shown(SECOND, "&path=cart.rs")["diff"].to_string().contains("typed on")
    });
    wait("the list goes on too", || {
        shown(SECOND, "")["review"]["files"][0]["additions"] == 1
    });
    assert_eq!(shown(SECOND, "")["review"]["commits"], json!([]));

    saraa.post(&path, json!({ "show_open": false })).unwrap();
    for rest in ["", "&path=cart.rs"] {
        wait("they are hers alone again", || is_closed(rest));
    }

    // Who is made a viewer shows nothing any more, and can still take it back.
    saraa.post(&path, json!({ "show_open": true })).unwrap();
    let own = || saraa.member(&saraa.workspace(&id), &saraa)["worktrees"][1]["open"].clone();
    wait("it is on again", || own() == true);
    let member = format!("{path}/members/{}", saraa.me().hex());
    bat.post(&member, json!({ "role": "viewer" })).unwrap();
    wait("a viewer shows nothing", || own() == false);
    assert_eq!(saraa.workspace(&id)["show_open"], true);
    saraa.post(&path, json!({ "show_open": false })).unwrap();
    assert_eq!(saraa.workspace(&id)["show_open"], false);
    let no = saraa.refused(&path, json!({ "show_open": true }));
    assert_eq!(no, "A viewer cannot do this.");
}

#[test]
fn a_branch_has_the_keys_of_the_contract_and_can_be_closed_and_opened_again() {
    let (bat, saraa, id, _, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "login", &[&cart]);
    let here = copy(&bat, &id, &lid, &cart);
    write(&here, "a.rs", "// a\n");
    wait("the other one sees who changes how many files", || {
        place(&saraa, &id, &lid, &cart)["others"][0]["files"] == 1
    });
    let work = begins(&bat, &id, &lid, &cart).unwrap();
    wait("the agent's copy is shown", || {
        place(&bat, &id, &lid, &cart)["agent_copy"]["state"] == "working"
    });
    let sample: Value = serde_json::from_str(include_str!("contract/workspace.json")).unwrap();
    for (computer, of) in [(&bat, "bat"), (&saraa, "saraa")] {
        let mut sample = sample["branches"][0].clone();
        let branch = branch(computer, &id, &lid);
        // What is not there now has no keys.
        for key in ["pull", "publishing", "copy", "agent_copy"] {
            if branch["repos"][0][key].is_null() {
                sample["repos"][0][key] = Value::Null;
            }
        }
        has_its_keys(of, &sample, &branch);
    }
    ends(&bat, work, true);

    let close = |computer: &Computer, body: Value| {
        computer
            .post(&format!("team/workspaces/{id}/branches/{lid}"), body)
            .unwrap();
    };
    close(&saraa, json!({ "close": true }));
    wait("it is closed for both", || branch(&bat, &id, &lid)["state"] == "closed");
    let closed = "The branch is closed. Reopen it to go on.";
    let work = begins(&bat, &id, &lid, &cart).map(|_| ()).unwrap_err();
    assert_eq!((&work, work.to_string().as_str()), (&NoWork::Closed, closed));
    let refused = does(&bat, &id, &lid, "send", json!({ "repo": cart })).unwrap_err();
    assert_eq!(refused.to_string(), closed);
    let one_more = json!({ "add": ["r_0a1b2c3d4e5f6071"] });
    let refused = bat.post(&format!("team/workspaces/{id}/branches/{lid}"), one_more);
    assert_eq!(refused.unwrap_err().to_string(), closed);
    // What nobody sent is still in the folder.
    assert_eq!(read(&here, "a.rs"), "// a\n");
    close(&bat, json!({ "reopen": true }));
    wait("it is open for both", || branch(&saraa, &id, &lid)["state"] == "open");
    // All of it is there after a start.
    let (bat, _) = starts_again(bat);
    wait("the branch is there", || line(&bat, &id, &lid, &cart).is_some());
    assert_eq!(
        place(&bat, &id, &lid, &cart)["copy"]["worktree"],
        here.to_str().unwrap()
    );
    let refused = does(&bat, &id, &lid, "remove_copy", json!({ "repo": cart })).unwrap_err();
    assert!(refused.to_string().contains("not committed"), "{refused}");
    sends(&bat, &id, &lid, &cart);
    does(&bat, &id, &lid, "remove_copy", json!({ "repo": cart })).unwrap();
    assert!(!here.exists());
    // A folder somebody threw away leaves nothing in the way of the next copy.
    assert_eq!(copy(&bat, &id, &lid, &cart), here);
    std::fs::remove_dir_all(&here).unwrap();
    does(&bat, &id, &lid, "remove_copy", json!({ "repo": cart })).unwrap();
    assert_eq!(copy(&bat, &id, &lid, &cart), here);
}
