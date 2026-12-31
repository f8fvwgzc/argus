//! Several repositories in one workspace: whole teams on loopback.

use super::*;
use crate::proto::WireRepo;
use crate::repos::repo_id;

const API: &str = "p_api";
const DEPLOY: &str = "p_deploy";

/// `repos` of a workspace as one computer has it.
fn repos(computer: &Computer, workspace: &str) -> Vec<Value> {
    computer.workspace(workspace)["repos"].as_array().unwrap().clone()
}

fn repo(computer: &Computer, workspace: &str, name: &str) -> Value {
    let all = repos(computer, workspace);
    let found = all.iter().find(|repo| repo["name"] == name).cloned();
    found.unwrap_or(Value::Null)
}

fn rid(repo: &Value) -> String {
    repo["id"].as_str().unwrap_or_default().to_string()
}

fn root(folder: &Path) -> String {
    git(folder, &["rev-list", "--max-parents=0", "HEAD"])
}

fn path(workspace: &str, rid: &str) -> String {
    format!("team/workspaces/{workspace}/repos/{rid}")
}

/// Put the project `id` of `computer` into the workspace, and give the repository's id.
fn adds(computer: &Computer, workspace: &str, id: &str) -> String {
    let before: Vec<String> = repos(computer, workspace).iter().map(rid).collect();
    let body = json!({ "project_id": id });
    let all = computer
        .post(&format!("team/workspaces/{workspace}/repos"), body)
        .unwrap();
    let new = all["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(rid)
        .find(|rid| !before.contains(rid));
    new.expect("it is in the list at once")
}

/// The entry one computer has for a repository.
fn entry(computer: &Computer, workspace: &str, rid: &str) -> WireRepo {
    let st = computer.team.inner.state();
    st.spaces[workspace].repos.all[rid].told.clone()
}

/// What another program on the link of `from` could send.
fn sends(from: &Computer, to: &Computer, workspace: &str, list: Vec<WireRepo>) {
    let msg = Msg::Repos {
        w: workspace.to_string(),
        list,
        here: Vec::new(),
        agents_here: false,
    };
    from.team.link().send(&to.me(), &msg).unwrap();
}

#[test]
fn a_workspace_is_made_with_several_repositories() {
    let bat = Computer::on("Mac of Bat");
    bat.project();
    let api = bat.second_project(API, "Pay API", None);
    bat.second_project("p_copy", "pay-copy", Some(&api));
    let make = |ids: Value| {
        bat.post(
            "team/workspaces",
            json!({ "project_ids": ids, "name": "shop", "your_name": "Bat" }),
        )
    };
    assert_eq!(
        make(json!([])).unwrap_err().to_string(),
        "Choose at least one repository."
    );
    let twice = make(json!([API, "p_copy"])).unwrap_err().to_string();
    assert_eq!(
        twice,
        "pay-copy began as a copy of Pay API. Both cannot be in one workspace."
    );
    assert_eq!(bat.get("team")["workspaces"], json!([]));

    let made = make(json!([PROJECT, API])).unwrap();
    let id = made["workspace"]["id"].as_str().unwrap().to_string();
    let all = bat.workspace(&id);
    assert_eq!(
        (&all["project_id"], &all["members"][0]["name"]),
        (&json!(PROJECT), &json!("Bat"))
    );
    let first = &all["repos"][0];
    assert_eq!(
        (&first["name"], &first["first"], &first["can_remove"]),
        (&json!("cart-demo"), &json!(true), &json!(false))
    );
    let second = &all["repos"][1];
    // One plain word: a name can stand in a text.
    assert_eq!(
        (&second["name"], &second["project_id"]),
        (&json!("Pay-API"), &json!(API))
    );
    assert_eq!((&second["first"], &second["can_remove"]), (&json!(false), &json!(true)));
    assert_eq!(
        (&second["here"], &second["candidates"]),
        (&json!([bat.me().hex()]), &json!([]))
    );
    assert_eq!(second["path"], api.canonicalize().unwrap().to_str().unwrap());
    // One project is in one workspace, whichever of its repositories it is.
    let again = bat.refused("team/workspaces", json!({ "project_id": API, "name": "x" }));
    assert_eq!(again, "This project has a workspace already.");

    // All of it is there after a start.
    let (again, count) = starts_again(bat);
    assert_eq!((count, repos(&again, &id).len()), (1, 2));
    assert_eq!(repo(&again, &id, "Pay-API")["project_id"], API);
}

#[test]
fn a_repository_is_added_connected_renamed_and_taken_out_for_everybody() {
    let (bat, saraa, id, bat_root, _) = pair();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&bat_root);
    joins(&bat, &tomo, &id, "Tomo", "participant");
    let api = bat.second_project(API, "pay-demo", None);
    let empty = bat.dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "--quiet"]);
    bat.daemon.projects.lock().unwrap().push(ProjectInfo {
        id: "p_empty".to_string(),
        name: "empty".to_string(),
        root: empty.canonicalize().unwrap(),
        git: true,
        default_branch: None,
        worktrees: vec![empty],
    });
    let into = format!("team/workspaces/{id}/repos");
    assert_eq!(
        bat.refused(&into, json!({ "project_id": "p_empty" })),
        "It has no commit yet."
    );
    let api_id = adds(&bat, &id, API);
    assert_eq!(api_id, repo_id(&id, &root(&api)));
    wait("Saraa sees the new repository", || {
        !repo(&saraa, &id, "pay-demo").is_null()
    });
    let seen = repo(&saraa, &id, "pay-demo");
    assert_eq!(
        (&seen["project_id"], &seen["path"], &seen["candidates"]),
        (&Value::Null, &Value::Null, &json!([]))
    );
    assert_eq!(
        (&seen["here"], &seen["can_remove"]),
        (&json!([bat.me().hex()]), &json!(false))
    );
    let fact = "Added the repository pay-demo.";
    wait("the chat says it", || saraa.texts(&id).iter().any(|text| text == fact));

    // Another project is not taken for it; her clone is found by itself.
    let other = saraa.second_project("p_other", "other", None);
    let wrong = saraa.refused(&path(&id, &api_id), json!({ "project_id": "p_other" }));
    assert_eq!(wrong, "This folder is not pay-demo: it does not have its first commit.");
    let clone = saraa.second_project("p_mine", "my-pay", Some(&api));
    wait("her clone is found", || {
        repo(&saraa, &id, "pay-demo")["candidates"] != json!([])
    });
    let expected = json!([{ "project_id": "p_mine", "name": "my-pay", "path": clone.canonicalize().unwrap() }]);
    assert_eq!(repo(&saraa, &id, "pay-demo")["candidates"], expected);
    let _ = other;
    saraa
        .post(&path(&id, &api_id), json!({ "project_id": "p_mine" }))
        .unwrap();
    assert_eq!(repo(&saraa, &id, "pay-demo")["project_id"], "p_mine");
    let both = || {
        let all = repos(&bat, &id);
        let one = all.iter().find(|repo| repo["id"] == json!(api_id)).unwrap();
        one["here"].as_array().unwrap().len() == 2
    };
    wait("Bat sees that she has it", both);
    // One folder is one repository of it, and a second folder of the same history is none.
    let first = repo(&saraa, &id, "cart-demo");
    let twice = saraa.refused(&path(&id, &rid(&first)), json!({ "project_id": "p_mine" }));
    assert_eq!(
        twice,
        "This folder is not cart-demo: it does not have its first commit."
    );
    saraa.second_project("p_again", "pay-again", Some(&api));
    let twice = saraa.refused(&into, json!({ "project_id": "p_again" }));
    assert_eq!(
        twice,
        "It began as a copy of pay-demo. Both cannot be in one workspace."
    );

    // Anybody who takes part names it, but not like another one.
    let taken = saraa.refused(&path(&id, &api_id), json!({ "name": "Cart-Demo" }));
    assert_eq!(taken, "There is a repository with this name. Take another one.");
    saraa
        .post(&path(&id, &api_id), json!({ "name": "api", "kind": "backend" }))
        .unwrap();
    wait("Bat sees the name", || repo(&bat, &id, "api")["kind"] == "backend");
    let fact = "Renamed the repository pay-demo to api.";
    wait("the chat says that too", || {
        bat.texts(&id).iter().any(|text| text == fact)
    });
    // The first one can have a name of its own, and keeps its place.
    saraa.post(&path(&id, &rid(&first)), json!({ "name": "web" })).unwrap();
    wait("Tomo sees it", || repo(&tomo, &id, "web")["first"] == true);

    // Only the admin and who added it take it out, and never the first one.
    let refused = tomo.refused(&path(&id, &api_id), json!({ "remove": true }));
    assert_eq!(
        refused,
        "Only the admin and the member who added a repository can remove it."
    );
    let refused = bat.refused(&path(&id, &rid(&first)), json!({ "remove": true }));
    assert_eq!(refused, "The first repository of a workspace stays in it.");
    // Her folder can go without the repository going.
    saraa.post(&path(&id, &api_id), json!({ "project_id": null })).unwrap();
    wait("Bat sees that she has it no more", || !both());
    saraa
        .post(&path(&id, &api_id), json!({ "project_id": "p_mine" }))
        .unwrap();
    bat.post(&path(&id, &api_id), json!({ "remove": true })).unwrap();
    for computer in [&bat, &saraa, &tomo] {
        wait("it is gone everywhere", || repos(computer, &id).len() == 1);
        wait("the chat says it", || {
            let fact = "Removed the repository api. Its branches are closed.";
            computer.texts(&id).iter().any(|text| text == fact)
        });
    }
    // Her project is free again, and nothing of it was touched.
    assert_eq!(
        saraa
            .team
            .inner
            .state()
            .place_of("p_mine")
            .map(|(_, rid)| rid.to_string()),
        None
    );
    assert!(clone.join("lib.rs").exists());
    // It can come back.
    assert_eq!(adds(&saraa, &id, "p_mine"), api_id);
    wait("it is back at Bat", || {
        repo(&bat, &id, "my-pay")["here"] == json!([saraa.me().hex()])
    });
    assert_eq!(entry(&bat, &id, &api_id).added_by, saraa.me().hex());
}

#[test]
fn a_viewer_changes_nothing_about_the_repositories() {
    let (bat, bat_root, id) = admin();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&bat_root);
    joins(&bat, &tomo, &id, "Tomo", "viewer");
    tomo.second_project(API, "pay-demo", None);
    let first = rid(&repos(&tomo, &id)[0]);
    let no = "A viewer cannot do this.";
    assert_eq!(
        tomo.refused(&format!("team/workspaces/{id}/repos"), json!({ "project_id": API })),
        no
    );
    for body in [
        json!({ "name": "x" }),
        json!({ "project_id": null }),
        json!({ "remove": true }),
    ] {
        assert_eq!(tomo.refused(&path(&id, &first), body), no);
    }
    let mut told = entry(&bat, &id, &first);
    (told.ver, told.by, told.name) = (9, tomo.me().hex(), "mine".to_string());
    sends(&tomo, &bat, &id, vec![told]);
    never("a viewer's list counts", || repos(&bat, &id)[0]["name"] == "mine");
}

#[test]
fn of_two_entries_the_newer_one_holds_and_what_makes_no_sense_is_dropped() {
    let (bat, saraa, id, ..) = pair();
    let api = bat.second_project(API, "pay-demo", None);
    let api_id = adds(&bat, &id, API);
    let first = rid(&repos(&bat, &id)[0]);
    let good = entry(&bat, &id, &api_id);
    let me = saraa.me().hex();
    let with = |change: &dyn Fn(&mut WireRepo)| {
        let mut entry = WireRepo {
            ver: 5,
            by: me.clone(),
            name: "forged".to_string(),
            ..good.clone()
        };
        change(&mut entry);
        entry
    };
    let bad = vec![
        with(&|e| e.ver = 0),
        with(&|e| e.ver = u64::MAX),
        // Another commit than the one the id is made of.
        with(&|e| e.root = "a".repeat(40)),
        with(&|e| e.root = "--upload-pack=x".to_string()),
        with(&|e| e.rid = "r_0123456789abcdef".to_string()),
        with(&|e| e.rid = "../../x".to_string()),
        with(&|e| e.by = "Saraa".to_string()),
        with(&|e| e.name = " \u{202e}// ".to_string()),
        // She did not add it and is not the admin.
        with(&|e| e.gone = true),
        with(&|e| {
            (e.rid, e.root) = (first.clone(), root(&bat.dir.path().join("cart-demo")));
            (e.gone, e.by, e.added_by) = (true, bat.me().hex(), bat.me().hex());
        }),
        with(&|e| e.ver = 1),
    ];
    sends(&saraa, &bat, &id, bad);
    sends(
        &saraa,
        &bat,
        &id,
        vec![with(&|e| (e.ver, e.name) = (2, "Paying \u{202e}<b>".to_string()))],
    );
    wait("the newer entry holds", || {
        repo(&bat, &id, "Paying-b")["id"] == json!(api_id)
    });
    assert_eq!((repos(&bat, &id).len(), entry(&bat, &id, &api_id).ver), (2, 2));
    // An older one does not come back, and of two with one number both computers take the same.
    sends(
        &saraa,
        &bat,
        &id,
        vec![with(&|e| (e.ver, e.name) = (1, "old".to_string()))],
    );
    let (low, high) = match bat.me().hex() < me {
        true => (bat.me().hex(), me.clone()),
        false => (me.clone(), bat.me().hex()),
    };
    sends(
        &saraa,
        &bat,
        &id,
        vec![with(&|e| (e.ver, e.by, e.name) = (3, high.clone(), "high".to_string()))],
    );
    sends(
        &saraa,
        &bat,
        &id,
        vec![with(&|e| (e.ver, e.by, e.name) = (3, low.clone(), "low".to_string()))],
    );
    wait("the one that sorts last", || !repo(&bat, &id, "high").is_null());
    never("the other one", || repo(&bat, &id, "high").is_null());

    // What the admin takes out stays out, also for a computer that was away.
    let old = entry(&saraa, &id, &api_id);
    saraa.switch(false);
    wait("Saraa is away", || bat.sees(&id, &saraa) == "away");
    bat.post(&path(&id, &api_id), json!({ "remove": true })).unwrap();
    saraa.switch(true);
    wait("she hears of it", || repos(&saraa, &id).len() == 1);
    sends(&saraa, &bat, &id, vec![old]);
    never("it comes back", || repos(&bat, &id).len() > 1);
    assert!(api.join("lib.rs").exists());
}

#[test]
fn a_list_travels_over_a_third_computer() {
    let (bat, saraa, id, bat_root, _) = pair();
    let tomo = Computer::on("Tomo");
    tomo.clone_of(&bat_root);
    joins(&bat, &tomo, &id, "Tomo", "participant");
    wait("Saraa and Tomo meet", || saraa.sees(&id, &tomo) == "online");
    saraa.switch(false);
    wait("Saraa is away", || {
        tomo.sees(&id, &saraa) == "away" && bat.sees(&id, &saraa) == "away"
    });
    bat.second_project(API, "pay-demo", None);
    adds(&bat, &id, API);
    wait("Tomo has it", || !repo(&tomo, &id, "pay-demo").is_null());
    bat.switch(false);
    wait("Bat is away", || tomo.sees(&id, &bat) == "away");
    saraa.switch(true);
    wait("Saraa has it from Tomo", || !repo(&saraa, &id, "pay-demo").is_null());
    assert_eq!(saraa.sees(&id, &bat), "away");
}

#[test]
fn a_computer_joins_without_a_project_and_connects_it_later() {
    let (bat, bat_root, first) = admin();
    bat.second_project(API, "pay-demo", None);
    let made = bat
        .post("team/workspaces", json!({ "project_id": API, "name": "pay" }))
        .unwrap();
    let second = made["workspace"]["id"].as_str().unwrap().to_string();
    let tomo = Computer::on("Tomo");
    // Two workspaces with nothing connected in either: they have no project in common.
    joins_with(&bat, &tomo, &first, "Tomo", "participant", "");
    joins_with(&bat, &tomo, &second, "Tomo", "participant", "");
    assert_eq!(tomo.get("team")["workspaces"].as_array().unwrap().len(), 2);
    let all = tomo.workspace(&first);
    assert_eq!(
        (&all["project_id"], &all["repos"][0]["project_id"]),
        (&json!(""), &Value::Null)
    );
    // The first repository has the workspace's name until it is known here.
    assert_eq!(all["repos"][0]["name"], "cart-demo");
    // It stays there: what says so goes out although there is nothing to tell.
    never("it is away for the others", || bat.sees(&first, &tomo) != "online");
    std::thread::sleep(Duration::from_millis(1_600));
    assert_eq!(bat.sees(&first, &tomo), "online");
    // What needs the repository says so instead of guessing.
    let refused = tomo.refused(&format!("team/workspaces/{first}/share"), json!({ "branch": "main" }));
    assert_eq!(refused, "The repository cart-demo is not connected on this computer.");

    let folder = tomo.clone_of(&bat_root);
    tomo.works_on("main", &[], Vec::new());
    let rid = rid(&all["repos"][0]);
    wait("the clone is found", || {
        repos(&tomo, &first)[0]["candidates"] != json!([])
    });
    tomo.post(&path(&first, &rid), json!({ "project_id": PROJECT }))
        .unwrap();
    assert_eq!(tomo.workspace(&first)["project_id"], PROJECT);
    wait("Bat sees his folder", || {
        let all = bat.workspace(&first);
        bat.member(&all, &tomo)["worktrees"][0]["repo"] == json!(rid)
    });
    // The other workspace cannot have it too.
    let taken = tomo.refused(
        &format!("team/workspaces/{second}/repos"),
        json!({ "project_id": PROJECT }),
    );
    assert_eq!(taken, "It is in the workspace cart-demo already.");
    // Not connected any more: nothing of it is told.
    tomo.post(&path(&first, &rid), json!({ "project_id": null })).unwrap();
    wait("Bat sees nothing of it", || {
        let all = bat.workspace(&first);
        bat.member(&all, &tomo)["worktrees"] == json!([]) && bat.sees(&first, &tomo) == "online"
    });
    assert!(folder.join("cart.rs").exists());
}

#[test]
fn work_in_a_further_repository_is_told_and_overlaps_are_found_there() {
    let (bat, saraa, id, ..) = pair();
    let api = bat.second_project(API, "pay-demo", None);
    let api_id = adds(&bat, &id, API);
    wait("Saraa knows it", || !repo(&saraa, &id, "pay-demo").is_null());
    saraa.second_project("p_mine", "pay-demo", Some(&api));
    saraa
        .post(&path(&id, &api_id), json!({ "project_id": "p_mine" }))
        .unwrap();
    let works = |computer: &Computer, project: &str, files: &[&str], running: Vec<Running>| {
        let local = Local {
            worktrees: vec![Worktree {
                name: "pay-demo".to_string(),
                branch: "feat/tax".to_string(),
                head: "a".repeat(40),
                dirty: !files.is_empty(),
                changed_files: files.iter().map(|file| file.to_string()).collect(),
                changed_count: files.len(),
                ..Worktree::default()
            }],
            running,
        };
        computer.daemon.local.lock().unwrap().insert(project.to_string(), local);
    };
    let runs = Running {
        issue: 7,
        agent: Agent::Codex,
        task: 1,
        of: 2,
    };
    works(&saraa, "p_mine", &["lib.rs", "tax.rs"], vec![runs]);
    works(&bat, API, &["lib.rs"], Vec::new());
    let hers = || bat.member(&bat.workspace(&id), &saraa).clone();
    wait("Bat sees what she does there", || {
        let trees = hers()["worktrees"].clone();
        trees
            .as_array()
            .unwrap()
            .iter()
            .any(|tree| tree["repo"] == json!(api_id) && tree["changed_count"] == 2)
    });
    let run = &hers()["running"][0];
    assert_eq!((&run["repo"], &run["issue"]), (&json!(api_id), &json!(7)));
    wait("the file both change", || bat.workspace(&id)["overlaps"] != json!([]));
    let overlaps = bat.workspace(&id)["overlaps"].clone();
    assert_eq!(
        (&overlaps[0]["path"], &overlaps[0]["repo"]),
        (&json!("lib.rs"), &json!(api_id))
    );
    assert_eq!(overlaps.as_array().unwrap().len(), 1);
    // The board of that project has the note, the one of the first repository has not.
    assert_eq!(bat.team.note_lines(API, "lib.rs").len(), 1);
    assert_eq!(bat.team.note_lines(PROJECT, "lib.rs").len(), 0);
    // The message an earlier Argus reads has the first repository alone.
    let st = saraa.team.inner.state();
    let Msg::Presence { worktrees, running, .. } = Inner::presence_msg(&st.spaces[&id]) else {
        panic!("not a presence");
    };
    assert!(running.is_empty() && worktrees.iter().all(|tree| tree.changed_files.is_empty()));
}

#[test]
fn the_name_of_the_computer_stands_only_where_its_user_typed_none() {
    let bat = Computer::on("Mac of Bat");
    bat.project();
    bat.second_project(API, "pay-demo", None);
    let make = |project: &str, your_name: Value| {
        let body = json!({ "project_id": project, "name": project, "your_name": your_name });
        let made = bat.post("team/workspaces", body).unwrap();
        made["workspace"]["id"].as_str().unwrap().to_string()
    };
    let (typed, not) = (make(PROJECT, json!("Bat")), make(API, Value::Null));
    let called = |id: &str| {
        let me = bat.workspace(id)["members"][0].clone();
        (me["name"].clone(), me["handle"].clone())
    };
    assert_eq!(called(&not), (json!("Mac of Bat"), json!("mac-of-bat")));
    bat.post("team", json!({ "device_name": "Mac mini" })).unwrap();
    assert_eq!(
        called(&typed),
        (json!("Bat"), json!("bat")),
        "the others know him by it"
    );
    assert_eq!(called(&not), (json!("Mac mini"), json!("mac-mini")));
}

#[test]
fn what_a_member_does_not_do_any_more_is_not_shown_for_ever() {
    let (bat, saraa, id, ..) = pair();
    let api = bat.second_project(API, "pay-demo", None);
    let api_id = adds(&bat, &id, API);
    wait("Saraa knows it", || !repo(&saraa, &id, "pay-demo").is_null());
    saraa.second_project("p_mine", "pay-demo", Some(&api));
    let at = path(&id, &api_id);
    saraa.post(&at, json!({ "project_id": "p_mine" })).unwrap();
    let tree = Worktree {
        name: "pay-demo".to_string(),
        branch: "feat/tax".to_string(),
        ..Worktree::default()
    };
    let local = Local {
        worktrees: vec![tree],
        running: Vec::new(),
    };
    saraa.daemon.local.lock().unwrap().insert("p_mine".to_string(), local);
    let seen = || bat.member(&bat.workspace(&id), &saraa)["worktrees"].clone();
    wait("Bat sees her folder", || seen()[0]["branch"] == "feat/tax");
    saraa.post(&at, json!({ "project_id": null })).unwrap();
    wait("it is not connected there any more", || seen() == json!([]));

    // The last copy of a branch in the first repository goes: an empty list says so.
    let first = rid(&repos(&bat, &id)[0]);
    let copy = crate::proto::WireCopy {
        lid: crate::lanes::lane_id(&id, "login"),
        paths: vec!["cart.rs".to_string()],
        ..Default::default()
    };
    let copies = |computer: &Computer| -> usize {
        let st = computer.team.inner.state();
        let places = &st.spaces[&id].live[&saraa.me()].places;
        places.get(&first).map_or(0, |place| place.copies.len())
    };
    {
        let mut st = bat.team.inner.state();
        let live = st.spaces.get_mut(&id).unwrap().live.get_mut(&saraa.me()).unwrap();
        live.places.entry(first.clone()).or_default().copies.push(copy);
    }
    assert_eq!(copies(&bat), 1);
    {
        let mut st = saraa.team.inner.state();
        let space = st.spaces.get_mut(&id).unwrap();
        saraa.team.inner.tell_places(space, None, std::slice::from_ref(&first));
    }
    wait("the copy is gone", || copies(&bat) == 0);
}

#[test]
fn the_name_to_offer_is_the_one_typed_last_else_the_one_git_knows() {
    let bat = Computer::new("Mac of Bat");
    *bat.daemon.person.lock().unwrap() = Some("Bat".to_string());
    let offered = || bat.get("team")["suggested_name"].clone();
    assert_ne!(offered(), "", "before anybody asked git it is the one of the account");
    wait("git was asked", || offered() == "Bat");
    bat.project();
    let body = json!({ "project_id": PROJECT, "name": "cart-demo", "your_name": "Bat of the shop" });
    bat.post("team/workspaces", body).unwrap();
    assert_eq!(offered(), "Bat of the shop");
}

#[test]
fn a_computer_whose_git_takes_long_is_still_there() {
    let (bat, saraa, id, ..) = pair();
    // Longer than Bat's computer waits until it calls her away.
    *saraa.daemon.slow.lock().unwrap() = Duration::from_secs(4);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        assert_eq!(bat.sees(&id, &saraa), "online", "after {:?}", started.elapsed());
        std::thread::sleep(Duration::from_millis(50));
    }
    *saraa.daemon.slow.lock().unwrap() = Duration::ZERO;
}

#[test]
fn a_member_tells_whether_its_open_changes_may_be_looked_at_and_which_folder_is_a_copy() {
    let (bat, saraa, id, ..) = pair();
    let lid = crate::lanes::lane_id(&id, "login");
    saraa
        .team
        .inner
        .state()
        .spaces
        .get_mut(&id)
        .unwrap()
        .lanes
        .all
        .insert(lid.clone(), Default::default());
    let tree = |branch: &str| Worktree {
        name: "cart-demo".to_string(),
        branch: branch.to_string(),
        head: "a".repeat(40),
        ..Worktree::default()
    };
    let branches = ["main", "argus/login", "argus/login-agent", "argus/other", "login"];
    let local = Local {
        worktrees: branches.map(tree).to_vec(),
        running: Vec::new(),
    };
    saraa.daemon.local.lock().unwrap().insert(PROJECT.to_string(), local);
    let told = || -> Vec<(String, Option<String>, bool)> {
        let st = bat.team.inner.state();
        let theirs = st.spaces[&id]
            .live
            .get(&saraa.me())
            .and_then(|live| live.presence.clone());
        let trees = theirs.unwrap_or_default().worktrees.into_iter();
        trees.map(|tree| (tree.branch, tree.lane, tree.open)).collect()
    };
    let expected = |open: bool| -> Vec<(String, Option<String>, bool)> {
        let lane = |branch: &str| branch.starts_with("argus/login").then(|| lid.clone());
        branches
            .map(|branch| (branch.to_string(), lane(branch), open && lane(branch).is_none()))
            .to_vec()
    };
    wait("Bat sees her folders", || told() == expected(false));
    let path = format!("team/workspaces/{id}");
    saraa.post(&path, json!({ "show_open": true })).unwrap();
    wait("they may be looked at", || told() == expected(true));
    assert_eq!(bat.member(&bat.workspace(&id), &saraa)["worktrees"][0]["open"], true);
    saraa.post(&path, json!({ "show_open": false })).unwrap();
    wait("they are hers alone again", || told() == expected(false));
}

#[test]
fn what_an_earlier_argus_left_behind_is_put_right_at_a_start() {
    let (bat, _, id) = admin();
    bat.second_project(API, "pay-demo", None);
    let api_id = adds(&bat, &id, API);
    bat.second_project(DEPLOY, "deploy", None);
    adds(&bat, &id, DEPLOY);
    let (life, now) = {
        let st = bat.team.inner.state();
        (st.spaces[&id].rec.life(), bat.daemon.now())
    };
    // It left the workspace and joined it again: the same id, another life. It knows nothing of
    // the new records, so they are still there.
    let rows = Rows(bat.daemon.store());
    // What its agent might do there was chosen in the earlier life.
    let rights = |life: &str| argus_core::AppRecord {
        kind: "agent_rights".to_string(),
        id: life.to_string(),
        owner: life.to_string(),
        seq: 1,
        data: r#"{"level":"changes"}"#.to_string(),
        updated_at: now,
    };
    let mut rec = bat.team.inner.state().spaces[&id].rec.clone();
    rec.created_at += 100;
    // A workspace whose record cannot be read: nobody knows which life it is in.
    let unread = argus_core::AppRecord {
        kind: "team_workspace".to_string(),
        id: "w_00000000000000bb".to_string(),
        data: "damaged".to_string(),
        ..rights(&life)
    };
    let of_unread = "w_00000000000000bb@12";
    rows.put(&[rights(&life), rights(&rec.life()), unread, rights(of_unread)])
        .unwrap();
    rows.put(&[crate::records::workspace_record(&rec, now).unwrap()])
        .unwrap();
    // And it made a workspace for the project of a further repository.
    let own = crate::records::WorkspaceRec {
        id: "w_00000000000000aa".to_string(),
        name: "pay".to_string(),
        project_id: API.to_string(),
        created_at: 5,
        ..rec.clone()
    };
    let admin = MemberRec {
        id: bat.me().hex(),
        name: "Bat".to_string(),
        role: "admin".to_string(),
        ..MemberRec::default()
    };
    rows.put(&[
        crate::records::workspace_record(&own, now).unwrap(),
        crate::records::member_record(&own.id, &admin, now).unwrap(),
    ])
    .unwrap();
    let mine = |bat: &Computer, life: &str| Rows(bat.daemon.store()).repos(life).unwrap().len();
    assert!(mine(&bat, &life) >= 2);
    let (bat, count) = starts_again(bat);
    assert_eq!(count, 2);
    // Nothing of the earlier life counts, and it is not kept either.
    assert_eq!(repos(&bat, &id).len(), 1);
    // Nobody gave the first repository a name: it is shown with the workspace's, the one word
    // that is the same on all computers, and the others are not told one. The project is called
    // cart-demo here and can have another name there.
    bat.post(&format!("team/workspaces/{id}"), json!({ "name": "shop" }))
        .unwrap();
    let first = rid(&repos(&bat, &id)[0]);
    assert_eq!(
        (&repos(&bat, &id)[0]["name"], entry(&bat, &id, &first).ver),
        (&json!("shop"), 0)
    );
    let told = |bat: &Computer| match bat.team.inner.state().spaces[&id].repos_msg() {
        Msg::Repos { list, .. } => list,
        _ => Vec::new(),
    };
    assert_eq!(told(&bat), []);
    bat.post(&path(&id, &first), json!({ "kind": "frontend" })).unwrap();
    let list = told(&bat);
    assert_eq!((list[0].ver, list[0].name.as_str(), list.len()), (1, "shop", 1));
    assert_eq!(mine(&bat, &life), 0);
    let rights = |life: &str| bat.daemon.store().get_record("agent_rights", life).unwrap();
    assert!(rights(&life).is_none(), "a choice of an earlier life would still count");
    assert!(rights(&rec.life()).is_some(), "the choice of this life is gone");
    assert!(
        rights(of_unread).is_some(),
        "something of a workspace that was not read is gone"
    );
    let st = bat.team.inner.state();
    assert_eq!(
        st.place_of(API).map(|(space, _)| space.id()),
        Some("w_00000000000000aa")
    );
    let _ = api_id;
}

#[test]
fn a_project_with_a_workspace_of_its_own_is_cut_from_another_one() {
    let (bat, _, id) = admin();
    bat.second_project(API, "pay-demo", None);
    let api_id = adds(&bat, &id, API);
    // An earlier Argus sees that project in no workspace and makes one for it.
    let rows = Rows(bat.daemon.store());
    let mut own = bat.team.inner.state().spaces[&id].rec.clone();
    (own.id, own.name) = ("w_00000000000000aa".to_string(), "pay".to_string());
    own.project_id = API.to_string();
    let admin = MemberRec {
        id: bat.me().hex(),
        name: "Bat".to_string(),
        role: "admin".to_string(),
        ..MemberRec::default()
    };
    rows.put(&[
        crate::records::workspace_record(&own, 1).unwrap(),
        crate::records::member_record(&own.id, &admin, 1).unwrap(),
    ])
    .unwrap();
    let (bat, _) = starts_again(bat);
    assert_eq!(repo(&bat, &id, "pay-demo")["project_id"], Value::Null);
    assert_eq!(repo(&bat, "w_00000000000000aa", "pay")["project_id"], API);
    // It is still a repository of the first workspace, for the others.
    assert_eq!(repo(&bat, &id, "pay-demo")["id"], json!(api_id));
}

/// A daemon whose look at a project takes long.
struct Slow {
    daemon: Arc<Daemon>,
    looks: AtomicBool,
}

impl Host for Slow {
    fn store(&self) -> &dyn GraphStore {
        assert!(!self.looks.load(SeqCst), "the records are used while the look goes on");
        self.daemon.store()
    }

    fn data_dir(&self) -> PathBuf {
        self.daemon.data_dir()
    }

    fn now(&self) -> i64 {
        self.daemon.now()
    }

    fn projects(&self) -> Vec<ProjectInfo> {
        self.daemon.projects()
    }

    fn presence(&self, _project: &ProjectInfo) -> Local {
        self.looks.store(true, SeqCst);
        std::thread::sleep(Duration::from_secs(5));
        Local::default()
    }

    fn issue_branch(&self, _project_id: &str, _issue_id: &str) -> Option<String> {
        None
    }

    fn mask(&self, _path: &str, text: &str) -> String {
        text.to_string()
    }
}

#[test]
fn the_end_does_not_wait_for_a_long_look() {
    let (bat, _, _) = admin();
    bat.team.close();
    let slow = Arc::new(Slow {
        daemon: bat.daemon.clone(),
        looks: AtomicBool::new(false),
    });
    let team = Team::with_options(&bat.daemon.data, fast()).unwrap();
    let host: Arc<dyn Host> = slow.clone();
    team.start(&host);
    wait("the look goes on", || slow.looks.load(SeqCst));
    let began = Instant::now();
    team.close();
    assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
}

/// Whoever has many projects is not told for a long time that a repository is not here.
#[test]
fn a_repository_is_found_soon_among_many_projects() {
    let (bat, root, id) = admin();
    let mut slow = fast();
    slow.pace.tick = Duration::from_millis(500);
    let saraa = Computer::with("Saraa", slow);
    saraa.switch(true);
    saraa.clone_of(&root);
    joins(&bat, &saraa, &id, "Saraa", "participant");
    saraa.second_project("p_0", "other", None);
    {
        let mut projects = saraa.daemon.projects.lock().unwrap();
        let other = projects.last().unwrap().clone();
        projects.extend((1..40).map(|n| ProjectInfo {
            id: format!("p_{n}"),
            ..other.clone()
        }));
    }
    let api = bat.second_project("p_api", "pay-demo", None);
    saraa.second_project("p_mine", "my-pay", Some(&api));
    let path = format!("team/workspaces/{id}/repos");
    bat.post(&path, json!({ "project_id": "p_api" })).unwrap();
    let there = || repo(&saraa, &id, "pay-demo");
    wait("it is found", || there()["candidates"][0]["project_id"] == "p_mine");
    assert_eq!(there()["looking"], false);
}
