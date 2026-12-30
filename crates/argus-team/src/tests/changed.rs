//! What a member whose Argus was changed can make the computers of the others do, keep or show,
//! and what a member with an unchanged one is told when a limit against that is reached.

use super::*;
use crate::lanes::lane_id;
use crate::proto::{WireKeeper, WireLane, WireLaneRepo, WireRepo};
use crate::repos::repo_id;

const API: &str = "p_api";
/// Higher than anybody comes with clicks.
const FAR: u64 = 1 << 40;

fn repos(computer: &Computer, workspace: &str) -> Vec<Value> {
    computer.workspace(workspace)["repos"].as_array().unwrap().clone()
}

fn first_repo(computer: &Computer, workspace: &str) -> String {
    repos(computer, workspace)[0]["id"].as_str().unwrap().to_string()
}

/// What `from` says about the repositories arrives at `to`. Not over the link: these are more
/// messages than a busy computer that builds something takes in before the connection is over.
fn tells_repos(from: &Computer, to: &Computer, workspace: &str, list: Vec<WireRepo>) {
    let mut st = to.team.inner.state();
    let space = st.spaces.get_mut(workspace).unwrap();
    to.team.inner.on_repos(&*to.host, space, from.me(), list, Vec::new());
}

/// The same for branches.
fn tells_lanes(from: &Computer, to: &Computer, workspace: &str, list: Vec<WireLane>) {
    let mut st = to.team.inner.state();
    let space = st.spaces.get_mut(workspace).unwrap();
    to.team.inner.on_lanes(&*to.host, space, from.me(), list);
}

/// A branch that `by` made, as it is told.
fn lane(by: &Computer, workspace: &str, name: &str, ver: u64, open: bool) -> WireLane {
    let (me, now) = (by.me().hex(), by.daemon.now());
    WireLane {
        lid: lane_id(workspace, name),
        ver,
        by: me.clone(),
        name: name.to_string(),
        open,
        made_by: me,
        made_at: now,
        at: now,
        ..WireLane::default()
    }
}

/// How many branches `computer` has in its list, the open ones or those that are closed.
fn count(computer: &Computer, workspace: &str, open: bool) -> usize {
    let st = computer.team.inner.state();
    let lanes = st.spaces[workspace].lanes.all.values();
    lanes.filter(|lane| lane.told.open == open).count()
}

#[test]
fn everybody_can_pause_the_agents_whatever_number_a_member_said_before() {
    let (bat, saraa, id, ..) = pair();
    let said = json!({ "t": "rules", "w": id, "paused": false, "ver": FAR, "by": saraa.me().hex(), "at": 1 });
    saraa.team.link().send(&bat.me(), &said).unwrap();
    bat.team.link().send(&saraa.me(), &said).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    bat.post(&format!("team/workspaces/{id}/agents"), json!({ "paused": true }))
        .unwrap();
    wait("the pause reaches Saraa", || saraa.team.all_paused(&id));
}

#[test]
fn a_repository_can_be_put_in_again_whatever_number_took_it_out() {
    let (bat, saraa, id, ..) = pair();
    bat.second_project(API, "pay-demo", None);
    let path = format!("team/workspaces/{id}/repos");
    bat.post(&path, json!({ "project_id": API })).unwrap();
    wait("Saraa has it in her list", || repos(&saraa, &id).len() == 2);
    let pay = repos(&bat, &id)[1]["id"].as_str().unwrap().to_string();
    // As if the admin had taken it out: the word of Saraa alone does not do that.
    let good = bat.team.inner.state().spaces[&id].repos.all[&pay].told.clone();
    let forged = |ver: u64| WireRepo {
        gone: true,
        ver,
        by: bat.me().hex(),
        ..good.clone()
    };
    tells_repos(&saraa, &bat, &id, vec![forged(FAR)]);
    never("a number like that is taken", || repos(&bat, &id).len() != 2);
    tells_repos(&saraa, &bat, &id, vec![forged(good.ver + 1)]);
    wait("the next number is", || repos(&bat, &id).len() == 1);
    bat.post(&path, json!({ "project_id": API })).unwrap();
    wait("it is back everywhere", || {
        [&bat, &saraa].iter().all(|one| repos(one, &id).len() == 2)
    });
}

#[test]
fn a_member_who_was_made_a_viewer_does_not_let_itself_in_with_the_open_invite() {
    let (bat, root, id) = admin();
    let invite = invites(&bat, &id, json!({ "uses": 5, "minutes": 1440, "admit": "participant" }));
    let saraa = Computer::on("Saraa");
    saraa.clone_of(&root);
    pastes(&saraa, &invite, "Saraa", PROJECT);
    both_are_there(&bat, &saraa, &id);
    let member = format!("team/workspaces/{id}/members/{}", saraa.me().hex());
    bat.post(&member, json!({ "role": "viewer" })).unwrap();
    assert!(bat.workspace(&id)["invite"].is_null(), "it ends");
    wait("she is a viewer", || saraa.workspace(&id)["role"] == "viewer");
    saraa.post(&format!("team/workspaces/{id}/leave"), json!({})).unwrap();
    wait("she is off the list", || {
        bat.member(&bat.workspace(&id), &saraa).is_null()
    });
    pastes(&saraa, &invite, "Saraa", PROJECT);
    never("she is in again", || !bat.member(&bat.workspace(&id), &saraa).is_null());
}

#[test]
fn a_full_list_of_branches_is_told_as_that_and_reopening_keeps_to_the_limit() {
    let (bat, saraa, id, ..) = pair();
    let all = |ver: u64, open: bool| {
        let list: Vec<WireLane> = (0..2_000)
            .map(|n| lane(&saraa, &id, &format!("x{n}"), ver, open))
            .collect();
        for piece in list.chunks(500) {
            tells_lanes(&saraa, &bat, &id, piece.to_vec());
        }
    };
    all(1, false);
    wait("Bat has them", || count(&bat, &id, false) == 2_000);
    let body = json!({ "name": "fix-login", "repos": [first_repo(&bat, &id)] });
    assert_eq!(
        bat.refused(&format!("team/workspaces/{id}/branches"), body),
        "This workspace has had 2,000 branches, and more do not fit. Make a new workspace."
    );
    all(2, true);
    wait("some are open again", || count(&bat, &id, true) == 80);
    never("more than that are", || count(&bat, &id, true) != 80);
    // One that is closed is in the list already: only the open ones count for it.
    let last = lane_id(&id, "x1999");
    assert_eq!(
        bat.refused(
            &format!("team/workspaces/{id}/branches/{last}"),
            json!({ "reopen": true })
        ),
        "80 branches are open. Close one first."
    );
}

#[test]
fn a_full_list_of_repositories_is_told_as_that() {
    let (bat, saraa, id, ..) = pair();
    let (me, now) = (saraa.me().hex(), saraa.daemon.now());
    let list = (0..120).map(|n| {
        let root = format!("{n:040x}");
        WireRepo {
            rid: repo_id(&id, &root),
            name: format!("r{n}"),
            root,
            ver: 1,
            by: me.clone(),
            added_by: me.clone(),
            gone: true,
            at: now,
            ..WireRepo::default()
        }
    });
    let list: Vec<WireRepo> = list.collect();
    for piece in list.chunks(60) {
        tells_repos(&saraa, &bat, &id, piece.to_vec());
    }
    wait("Bat has them", || {
        bat.team.inner.state().spaces[&id].repos.all.len() == 120
    });
    assert_eq!(repos(&bat, &id).len(), 1);
    bat.second_project(API, "pay-demo", None);
    assert_eq!(
        bat.refused(&format!("team/workspaces/{id}/repos"), json!({ "project_id": API })),
        "This workspace has had 120 repositories, and more do not fit. Make a new workspace."
    );
}

/// The state of all workspaces is held while a message is taken in: its rows are stored at once.
#[test]
fn one_message_with_many_branches_does_not_hold_the_local_api_up() {
    let (bat, saraa, id, ..) = pair();
    let list: Vec<WireLane> = (0..500)
        .map(|n| lane(&saraa, &id, &format!("y{n}"), 1, false))
        .collect();
    let msg = Msg::Lanes { w: id.clone(), list };
    saraa.team.link().send(&bat.me(), &msg).unwrap();
    let mut longest = Duration::ZERO;
    wait("Bat has them", || {
        let asked = Instant::now();
        bat.get("team");
        longest = longest.max(asked.elapsed());
        count(&bat, &id, false) == 500
    });
    assert!(longest < Duration::from_secs(1), "GET team waited {longest:?}");
    let (bat, _) = starts_again(bat);
    assert_eq!(count(&bat, &id, false), 500, "they are in the records");
}

/// Everybody runs an unchanged Argus here: Bat checks out a branch of his own in the folder that
/// is his copy of a branch of the workspace, and commits there.
#[test]
fn a_branch_of_ones_own_in_the_folder_of_a_copy_is_not_shown() {
    let (bat, saraa, id, ..) = pair();
    let cart = first_repo(&bat, &id);
    let path = format!("team/workspaces/{id}/branches");
    let made = bat.post(&path, json!({ "name": "total", "repos": [cart] })).unwrap();
    let lid = made["branch"].as_str().unwrap().to_string();
    let mut there = PathBuf::new();
    wait("the copy is there", || {
        let made = bat.post(&format!("{path}/{lid}/copy"), json!({ "repo": cart }));
        made.map(|made| there = PathBuf::from(made["worktree"].as_str().unwrap()))
            .is_ok()
    });
    let of = bat.me().hex();
    let ask = |rest: &str| {
        let diff = format!("team/workspaces/{id}/diff?repo={cart}&branch={lid}&of={of}{rest}");
        saraa.call("GET", &diff, Value::Null).unwrap_or_default()
    };
    std::fs::write(there.join("open.txt"), "of the branch\n").unwrap();
    wait("she sees what he does in it", || {
        ask("&path=open.txt")["diff"].to_string().contains("of the branch")
    });
    git(&there, &["checkout", "-q", "-b", "diary"]);
    std::fs::write(there.join("diary.txt"), "his own\n").unwrap();
    git(&there, &["add", "diary.txt"]);
    git(&there, &["commit", "-q", "-m", "a branch of my own"]);
    let mut shown = Value::Null;
    wait("she is told that there is nothing to see", || {
        shown = ask("&path=diary.txt");
        shown["state"] == "failed"
    });
    never("she sees his own branch", || {
        let (list, file) = (ask(""), ask("&path=diary.txt"));
        let seen = format!("{} {}", list["review"], file["diff"]);
        seen.contains("diary") || seen.contains("his own")
    });
    assert!(!shown.to_string().contains("of my own"), "{shown}");
}

/// A member can say that a branch begins at a commit of Bat's that he never pushed: every member
/// is told the ids of the commits that are checked out.
#[test]
fn what_nobody_pushed_from_main_stays_here_when_a_member_names_it() {
    let (bat, saraa, id, root, saraa_root) = pair();
    let cart = first_repo(&bat, &id);
    let main = git(&root, &["rev-parse", "main"]);
    // The remote need not be called `origin`.
    git(&root, &["remote", "add", "github", "../cart-demo.git"]);
    git(&root, &["update-ref", "refs/remotes/github/main", &main]);
    std::fs::write(root.join("diary.txt"), "his own\n").unwrap();
    git(&root, &["add", "diary.txt"]);
    git(&root, &["commit", "-q", "-m", "not pushed"]);
    let private = git(&root, &["rev-parse", "HEAD"]);
    let begins_at = |name: &str, start: &str| WireLane {
        repos: vec![WireLaneRepo {
            rid: cart.clone(),
            k: WireKeeper {
                ver: 1,
                by: saraa.me().hex(),
                keeper: Some(bat.me().hex()),
                start: start.to_string(),
            },
            p: None,
        }],
        ..lane(&saraa, &id, name, 1, true)
    };
    let list = vec![begins_at("docs", &private), begins_at("open", &main)];
    tells_lanes(&saraa, &bat, &id, list);
    let line = |name: &str| {
        let lid = lane_id(&id, name);
        git(&root, &["for-each-ref", &format!("refs/argus/ws/{id}/{lid}/line")])
    };
    wait("the other one begins", || !line("open").is_empty());
    never("this one does", || !line("docs").is_empty());
    let has_it = git(&saraa_root, &["cat-file", "--batch-check", "--batch-all-objects"]);
    assert!(!has_it.contains(&private), "{has_it}");
}
