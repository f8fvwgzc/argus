//! Where a branch begins, and which commits of a person do not come into it unasked.

use super::*;
use crate::lanes::lane_id;

/// A branch of the user's own that nobody else has, with the file `name` in it. The checkout is
/// on `main` again after it.
fn own_branch(root: &Path, branch: &str, name: &str) -> String {
    git(root, &["switch", "--quiet", "-c", branch]);
    write(root, name, "mine\n");
    git(root, &["add", name]);
    git(root, &["commit", "--quiet", "-m", branch]);
    let commit = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "--quiet", "main"]);
    commit
}

/// One more repository of `computer` in the workspace: its id and its folder.
fn one_more(computer: &Computer, workspace: &str) -> (String, PathBuf) {
    let root = computer.second_project(API, "pay-demo", None);
    let path = format!("team/workspaces/{workspace}/repos");
    computer.post(&path, json!({ "project_id": API })).unwrap();
    (rid(computer, workspace, "pay-demo"), root)
}

fn refs_in(root: &Path) -> String {
    git(root, &["for-each-ref", "refs/argus/ws"])
}

#[test]
fn a_new_branch_that_is_refused_leaves_nothing_behind() {
    let (bat, saraa, id, bat_root, _) = pair();
    let (pay, pay_root) = one_more(&bat, &id);
    // Where the default branch of this remote is git does not know yet.
    git(&pay_root, &["remote", "add", "origin", "../pay-demo.git"]);
    let cart = rid(&bat, &id, "cart-demo");
    own_branch(&bat_root, "diary", "diary.txt");
    let from = json!({ (cart.clone()): "diary" });
    let why = bat.refused(
        &format!("team/workspaces/{id}/branches"),
        json!({ "name": "login", "repos": [cart, pay], "from": from }),
    );
    assert!(why.contains("the default branch of its remote"), "{why}");
    assert_eq!(refs_in(&bat_root), "");
    // The next one of that name begins at the default branch, and nothing of Bat's own is in it.
    let lid = makes(&saraa, &id, "login", &[&cart]);
    let there = copy(&saraa, &id, &lid, &cart);
    wait("Bat has it too", || same_line(&[&bat, &saraa], &id, &lid, &cart));
    never("his own file comes", || there.join("diary.txt").exists());
    assert_eq!(
        line(&bat, &id, &lid, &cart),
        Some(git(&bat_root, &["rev-parse", "main"]))
    );
}

#[test]
fn what_was_set_in_one_repository_is_taken_back_when_the_next_one_fails() {
    let (bat, _saraa, id, bat_root, _) = pair();
    let (pay, pay_root) = one_more(&bat, &id);
    let cart = rid(&bat, &id, "cart-demo");
    let diary = own_branch(&bat_root, "diary", "diary.txt");
    let lid = lane_id(&id, "login");
    let lock = pay_root.join(format!(".git/refs/argus/ws/{id}/{lid}/line.lock"));
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();
    let path = format!("team/workspaces/{id}/branches");
    let from = json!({ (cart.clone()): "diary", (pay.clone()): "main" });
    let body = json!({ "name": "login", "repos": [cart, pay], "from": from });
    let why = bat.refused(&path, body.clone());
    assert!(why.contains("line.lock"), "{why}");
    assert_eq!(refs_in(&bat_root), "");
    // Without the lock the same click makes it.
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(bat.post(&path, body).unwrap()["branch"], lid.as_str());
    wait("it begins there", || {
        line(&bat, &id, &lid, &cart) == Some(diary.clone())
    });
}

/// From a click that was cut off, or from before the computer left the workspace.
#[test]
fn a_line_that_no_record_names_is_not_where_a_new_branch_begins() {
    let (bat, saraa, id, bat_root, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let diary = own_branch(&bat_root, "diary", "diary.txt");
    let main = git(&bat_root, &["rev-parse", "main"]);
    let below = format!("refs/argus/ws/{id}/{}", lane_id(&id, "login"));
    git(&bat_root, &["update-ref", &format!("{below}/line"), &diary]);
    let lid = makes(&bat, &id, "login", &[&cart]);
    let there = copy(&saraa, &id, &lid, &cart);
    never("his own file comes", || there.join("diary.txt").exists());
    assert!(same_line(&[&bat, &saraa], &id, &lid, &cart));
    assert_eq!(line(&bat, &id, &lid, &cart), Some(main));
    // What it had is still here.
    let kept = git(&bat_root, &["rev-parse", &format!("{below}/before/{diary}")]);
    assert_eq!(kept, diary);
}

/// Shared as before there were branches of a workspace: Bat's `feat-x`, and Saraa fetched it.
/// The commit it is at.
fn shared_and_fetched(bat: &Computer, saraa: &Computer, id: &str, bat_root: &Path, saraa_root: &Path) -> String {
    let head = own_branch(bat_root, "feat-x", "x.rs");
    bat.post(&format!("team/workspaces/{id}/share"), json!({ "branch": "feat-x" }))
        .unwrap();
    let shared = || saraa.workspace(id)["shared"][0]["id"].as_str().map(str::to_string);
    wait("Saraa sees it", || shared().is_some());
    let fetch = format!("team/workspaces/{id}/shared/{}/fetch", shared().unwrap());
    saraa.post(&fetch, json!({})).unwrap();
    wait("Saraa has it", || {
        git(saraa_root, &["for-each-ref", "refs/argus/team"]).contains("feat-x")
    });
    head
}

/// `maker` begins a branch of the workspace at its own branch `own`, and `other` has all of it.
fn goes_on(maker: &Computer, other: &Computer, id: &str, own: &str) {
    let cart = rid(maker, id, "cart-demo");
    let body = json!({ "name": "login", "repos": [cart], "from": { (cart.clone()): own } });
    let made = maker.post(&format!("team/workspaces/{id}/branches"), body);
    let lid = made.unwrap()["branch"].as_str().unwrap().to_string();
    let here = copy(maker, id, &lid, &cart);
    write(&here, "more.rs", "// more\n");
    sends(maker, id, &lid, &cart);
    let there = copy(other, id, &lid, &cart);
    wait("the other one has both", || {
        read(&there, "more.rs") == "// more\n" && there.join("x.rs").exists()
    });
    assert_eq!(place(other, id, &lid, &cart)["trouble"], Value::Null);
}

#[test]
fn a_branch_that_was_shared_before_goes_on_when_its_owner_begins_with_it() {
    let (bat, saraa, id, bat_root, saraa_root) = pair();
    shared_and_fetched(&bat, &saraa, &id, &bat_root, &saraa_root);
    goes_on(&bat, &saraa, &id, "feat-x");
}

#[test]
fn a_branch_that_was_shared_before_goes_on_when_somebody_who_fetched_it_begins_with_it() {
    let (bat, saraa, id, bat_root, saraa_root) = pair();
    let head = shared_and_fetched(&bat, &saraa, &id, &bat_root, &saraa_root);
    git(&saraa_root, &["branch", "from-bat", &head]);
    goes_on(&saraa, &bat, &id, "from-bat");
}

/// What a person has and never gave to this workspace does not come into it because somebody else
/// names it. Then the page says so, and so does the click.
#[test]
fn commits_that_are_not_taken_are_told_with_the_reason() {
    let (bat, saraa, id, bat_root, saraa_root) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let old = own_branch(&bat_root, "diary", "diary.txt");
    git(&saraa_root, &["fetch", "--quiet", "origin", "diary:mine"]);
    git(&saraa_root, &["update-ref", "-d", "refs/remotes/origin/diary"]);
    assert_eq!(git(&saraa_root, &["rev-parse", "mine"]), old);
    let from = json!({ (cart.clone()): "diary" });
    let body = json!({ "name": "login", "repos": [cart], "from": from });
    let made = bat.post(&format!("team/workspaces/{id}/branches"), body).unwrap();
    let lid = made["branch"].as_str().unwrap();
    let here = copy(&bat, &id, lid, &cart);
    write(&here, "more.rs", "// more\n");
    sends(&bat, &id, lid, &cart);
    let trouble = "This computer does not take the newest commit of this branch: it builds on a commit that was \
                   never given to this workspace.";
    wait("Saraa is told", || place(&saraa, &id, lid, &cart)["trouble"] == trouble);
    let why = does(&saraa, &id, lid, "copy", json!({ "repo": cart })).unwrap_err();
    assert_eq!(why.to_string(), trouble);
    assert_eq!(place(&bat, &id, lid, &cart)["trouble"], Value::Null);
}

#[test]
fn a_lock_that_git_left_is_named_until_it_is_gone() {
    let (bat, saraa, id, _, saraa_root) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let lid = makes(&bat, &id, "total", &[&cart]);
    let (here, there) = (copy(&bat, &id, &lid, &cart), copy(&saraa, &id, &lid, &cart));
    let lock = saraa_root.join(format!(".git/refs/argus/ws/{id}/{lid}/line.lock"));
    std::fs::write(&lock, "").unwrap();
    write(&here, "a.rs", "// Bat\n");
    sends(&bat, &id, &lid, &cart);
    let trouble = || place(&saraa, &id, &lid, &cart)["trouble"].clone();
    wait("Saraa is told", || trouble().is_string());
    let said = trouble().as_str().unwrap().to_string();
    let file =
        format!("refs/argus/ws/{id}/{lid}/line.lock. When no other git works in this repository, delete that file.");
    assert!(
        said.starts_with("Git cannot bring this branch up to date here because of the file /") && said.ends_with(&file),
        "{said}"
    );
    assert_eq!(read(&there, "a.rs"), "");
    std::fs::remove_file(&lock).unwrap();
    wait("it goes on by itself", || read(&there, "a.rs") == "// Bat\n");
    wait("and nothing is told any more", || trouble().is_null());
}

/// One person makes the branch, and the agent of another one works in it: Bat's computer puts the
/// branch together. There is no `gh` in these tests, so that is as far as a pull request comes.
#[test]
fn the_pull_request_of_an_agent_waits_for_the_computer_that_puts_the_branch_together() {
    let (bat, saraa, id, ..) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let (one, two) = (makes(&bat, &id, "one", &[&cart]), makes(&bat, &id, "two", &[&cart]));
    let main = line(&bat, &id, &one, &cart);
    wait("Saraa has both", || {
        [&one, &two].iter().all(|lid| line(&saraa, &id, lid, &cart).is_some())
    });
    let turn = |lid: &str| {
        let work = begins(&saraa, &id, lid, &cart).unwrap();
        write(&work.copies[0].dir, "card.rs", "// card\n");
        assert!(ends(&saraa, work, true)[0].commit.is_some());
        let rids = std::slice::from_ref(&cart);
        let pulled = saraa.team.open_pulls(&saraa.host, &id, lid, rids, "Card", "", true);
        pulled.failed[0].1.clone()
    };
    let why = turn(&one);
    assert!(why.contains("gh is not installed"), "{why}");
    let ahead = place(&saraa, &id, &one, &cart)["ahead"].clone();
    assert!(line(&saraa, &id, &one, &cart) != main && ahead == 1, "{ahead}");

    bat.switch(false);
    wait("Bat is away", || {
        place(&saraa, &id, &two, &cart)["waits_for"] == "Mac of Bat"
    });
    let why = "Mac of Bat's computer has to put the changes together first. Ask again when it is online.";
    assert_eq!(turn(&two), why);
}

#[test]
fn a_branch_of_ones_own_that_is_called_argus_is_named_when_it_is_in_the_way() {
    let (bat, _saraa, id, bat_root, _) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    git(&bat_root, &["branch", "argus"]);
    let lid = makes(&bat, &id, "login", &[&cart]);
    wait("it is begun", || line(&bat, &id, &lid, &cart).is_some());
    let why = does(&bat, &id, &lid, "copy", json!({ "repo": cart })).unwrap_err();
    assert_eq!(
        why.to_string(),
        "In this repository a branch is called argus, so git cannot make argus/login. Rename that branch first."
    );
    git(&bat_root, &["branch", "-m", "argus", "mine"]);
    copy(&bat, &id, &lid, &cart);
}

/// Bat takes a repository out of the workspace. What was only there is over for everybody.
#[test]
fn the_branches_of_a_repository_that_is_taken_out_are_closed_and_no_folder_is_forgotten() {
    let (bat, saraa, id, ..) = pair();
    let cart = rid(&bat, &id, "cart-demo");
    let (pay, _) = one_more(&bat, &id);
    let (one, both) = (
        makes(&bat, &id, "one", &[&pay]),
        makes(&bat, &id, "both", &[&cart, &pay]),
    );
    let here = copy(&bat, &id, &both, &pay);
    write(&here, "draft.rs", "// not sent\n");
    wait("Saraa has both", || {
        [&one, &both].iter().all(|lid| !branch(&saraa, &id, lid).is_null())
    });
    let path = format!("team/workspaces/{id}/repos/{pay}");
    bat.post(&path, json!({ "remove": true })).unwrap();
    let ids = |computer: &Computer, lid: &str| -> Vec<Value> {
        let all = branch(computer, &id, lid)["repos"].as_array().unwrap().clone();
        all.iter().map(|repo| repo["repo"].clone()).collect()
    };
    for computer in [&bat, &saraa] {
        wait("it is closed", || branch(computer, &id, &one)["state"] == "closed");
        assert_eq!(
            branch(computer, &id, &both)["state"],
            "open",
            "it is in another one too"
        );
    }
    assert_eq!(ids(&saraa, &both), [json!(cart)]);
    // Bat's files are still where they were, and the page can say where.
    assert_eq!(ids(&bat, &both), [json!(cart), json!(pay)]);
    let mine = place(&bat, &id, &both, &pay);
    assert_eq!(mine["name"], "pay-demo");
    assert_eq!(mine["copy"]["worktree"], here.display().to_string());
    assert_eq!(read(&here, "draft.rs"), "// not sent\n");
    let click = format!("team/workspaces/{id}/branches/{one}");
    assert_eq!(
        saraa.refused(&click, json!({ "reopen": true })),
        "The repository of this branch was removed from the workspace. Add it again first."
    );
    // It comes back, and with it what was in it.
    let project = json!({ "project_id": API });
    bat.post(&format!("team/workspaces/{id}/repos"), project).unwrap();
    bat.post(&click, json!({ "reopen": true })).unwrap();
    for computer in [&bat, &saraa] {
        wait("it is open again", || branch(computer, &id, &one)["state"] == "open");
        assert_eq!(ids(computer, &one), [json!(pay)]);
        assert_eq!(place(computer, &id, &one, &pay)["name"], Value::Null);
    }
}
