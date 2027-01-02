//! Where an issue is worked on when its project is no git repository, or is one only now.

mod common;

use argus_board::{Host, ProjectInfo};
use common::{git, Bench};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A repository with one commit at `root`.
fn repository(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "First commit"]);
}

/// List the repository at `root` as the project `id` from now on.
fn listed(b: &Bench, id: &str, root: &Path) {
    b.host.projects.lock().unwrap().push(ProjectInfo {
        id: id.into(),
        name: root.file_name().unwrap().to_string_lossy().into_owned(),
        root: root.to_path_buf(),
        git: true,
        default_branch: Some(("main".into(), "main".into())),
        worktrees: vec![root.to_path_buf()],
    });
}

fn issue(b: &Bench, title: &str, more: Value) -> String {
    let mut body = json!({ "project_id": "p2", "title": title });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    b.post("board/issues", body)["id"].as_str().unwrap().to_string()
}

fn place(b: &Bench, id: &str) -> Value {
    b.get(&format!("board/issues/{id}/place"))
}

fn notes(b: &Bench) -> PathBuf {
    b.host.dir.join("notes")
}

#[test]
fn a_plain_folder_says_what_it_needs_and_becomes_a_repository_on_a_click() {
    let b = Bench::new();
    let id = issue(&b, "Connect the repository", json!({}));
    let before = place(&b, &id);
    assert_eq!(
        json!([before["state"], before["set_up"], before["branch"], before["inside"]]),
        json!(["folder", true, "", []])
    );
    std::fs::write(notes(&b).join("plan.md"), "one\n").unwrap();
    let done = b.post(&format!("board/issues/{id}/place"), json!({ "do": "init" }));
    let text = done["text"].as_str().unwrap();
    assert!(
        text.starts_with("notes is a git repository now, with 1 file in a first commit on"),
        "{text}"
    );
    assert_eq!(done["issue"]["project_id"], "p2");
    let after = place(&b, &id);
    assert_eq!(
        json!([after["state"], after["set_up"], after["branch"]]),
        json!(["ready", false, "argus/1-connect-the-repository"])
    );
    assert_eq!(after["from"], after["on"]);
    // Work starts in that branch.
    b.host.projects.lock().unwrap()[1].git = true;
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    assert_eq!(b.read(&id)["branch"], "argus/1-connect-the-repository");
    let again = b.refused("POST", &format!("board/issues/{id}/place"), json!({ "do": "init" }));
    assert!(again.contains("with commits already"), "{again}");
}

#[test]
fn work_takes_the_only_repository_in_the_folder() {
    let b = Bench::new();
    let root = notes(&b).join("shop");
    repository(&root);
    listed(&b, "p3", &root);
    let context = b.post("board/contexts", json!({ "project_id": "p2", "title": "Rules" }));
    let with = json!({ "contexts": [context["id"]], "service": "shop" });
    let (first, second) = (issue(&b, "Sort", with), issue(&b, "Count", json!({})));
    let now = place(&b, &first);
    assert_eq!(
        json!([now["state"], now["takes"], now["branch"], now["from"], now["set_up"]]),
        json!(["folder", "shop", "argus/1-sort", "main", false])
    );
    // A plan is still made in the folder, where it was before.
    b.run(&first, json!({ "mode": "plan" }));
    b.ended(&first);
    assert_eq!(b.read(&first)["project_id"], "p2");

    b.run(&first, json!({ "mode": "work" }));
    b.ended(&first);
    let moved = b.read(&first);
    assert_eq!(
        json!([
            moved["project_id"],
            moved["number"],
            moved["branch"],
            moved["service"],
            moved["contexts"],
            moved["repository"]
        ]),
        json!(["p2", 1, "argus/1-sort", "shop", [context["id"]], "p3"])
    );
    // The branch is in that repository, and the board of the project has everything still.
    let made = PathBuf::from(moved["worktree"].as_str().unwrap());
    let common = git(&made, &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    assert_eq!(
        Path::new(common.trim()).canonicalize().unwrap(),
        root.join(".git").canonicalize().unwrap()
    );
    let after = place(&b, &first);
    assert_eq!(json!([after["state"], after["root"]]), json!(["ready", root]));
    assert_eq!(b.read(&second)["repository"], "");
    let board = b.get("board?project=p2");
    let status = |id: &str| {
        let mut issues = board["issues"].as_array().unwrap().iter();
        issues.find(|i| i["id"] == id).unwrap()["status"].clone()
    };
    assert_eq!(
        json!([status(&first), status(&second)]),
        json!(["in_progress", "backlog"])
    );
    assert_eq!(board["contexts"][0]["id"], context["id"]);
    assert!(b.get("board?project=p3")["issues"].as_array().unwrap().is_empty());
}

#[test]
fn of_several_repositories_a_person_chooses_for_one_issue() {
    let b = Bench::new();
    for (name, id) in [("api", "p3"), ("web", "p4")] {
        let root = notes(&b).join(name);
        repository(&root);
        listed(&b, id, &root);
    }
    let there = b.post(
        "board/issues",
        json!({ "project_id": "p4", "title": "Was there before" }),
    );
    let context = b.post("board/contexts", json!({ "project_id": "p2", "title": "Rules" }));
    let with = json!({ "contexts": [context["id"]] });
    let (first, second) = (issue(&b, "Sort", with.clone()), issue(&b, "Count", with));
    let now = place(&b, &first);
    let names: Vec<&str> = now["inside"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!((names, now["takes"].as_str()), (vec!["api", "web"], Some("")));
    let why = b.refused("POST", &format!("board/issues/{first}/run"), json!({ "mode": "work" }));
    assert!(why.contains("choose the one this issue is for"), "{why}");

    let web = json!({ "do": "use", "root": notes(&b).join("web") });
    let done = b.post(&format!("board/issues/{first}/place"), web);
    assert_eq!(done["text"], "The work on this issue is in web now.");
    let moved = b.read(&first);
    assert_eq!(
        json!([
            moved["project_id"],
            moved["repository"],
            moved["number"],
            moved["contexts"]
        ]),
        json!(["p2", "p4", 1, [context["id"]]])
    );
    assert_eq!(place(&b, &first)["state"], "ready");
    // It is for this issue alone, and nothing goes to the board of the repository.
    assert_eq!(b.read(&second)["repository"], "");
    let board = b.get("board?project=p4");
    assert_eq!(board["issues"].as_array().unwrap().len(), 1);
    assert_eq!(board["issues"][0]["id"], there["id"]);
    assert!(board["contexts"].as_array().unwrap().is_empty());
    // Another one can be chosen as long as there is no branch.
    let api = json!({ "do": "use", "root": notes(&b).join("api") });
    b.post(&format!("board/issues/{first}/place"), api);
    assert_eq!(b.read(&first)["repository"], "p3");

    // A folder that is none of them is for this issue only as well.
    let root = b.host.dir.join("elsewhere/site");
    repository(&root);
    listed(&b, "p5", &root);
    let fourth = issue(&b, "Fourth", json!({}));
    b.post(
        &format!("board/issues/{fourth}/place"),
        json!({ "do": "use", "root": root }),
    );
    assert_eq!(b.read(&fourth)["project_id"], "p5");
    assert_eq!(b.read(&second)["project_id"], "p2");

    // The service of an issue says which one is meant.
    b.post(&format!("board/issues/{second}"), json!({ "service": "api" }));
    assert_eq!(place(&b, &second)["takes"], "api");
    b.run(&second, json!({ "mode": "work" }));
    b.ended(&second);
    let worked = b.read(&second);
    assert_eq!(json!([worked["project_id"], worked["repository"]]), json!(["p2", "p3"]));

    // The folder of its repository has another name: its page offers the ones in the folder of
    // the project, and the work goes on in the one it was begun in.
    b.host.projects.lock().unwrap().retain(|p| p.id != "p3");
    std::fs::rename(notes(&b).join("api"), notes(&b).join("server")).unwrap();
    listed(&b, "p6", &notes(&b).join("server"));
    let gone = place(&b, &second);
    let names: Vec<&str> = gone["inside"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        (json!([gone["state"], gone["alone"]]), names),
        (json!(["gone", true]), vec!["server", "web"])
    );
    let why = b.refused("POST", &format!("board/issues/{second}/run"), json!({ "mode": "plan" }));
    assert!(why.contains("choose on its page where it is now"), "{why}");
    let web = json!({ "do": "use", "root": notes(&b).join("web") });
    let why = b.refused("POST", &format!("board/issues/{second}/place"), web);
    assert!(why.contains("began in another repository than"), "{why}");
    assert_eq!(b.read(&second)["repository"], "p3");
    let api = json!({ "do": "use", "root": notes(&b).join("server") });
    b.post(&format!("board/issues/{second}/place"), api.clone());
    let again = b.read(&second);
    git(Path::new(again["worktree"].as_str().unwrap()), &["status", "--short"]);
    assert_eq!(
        json!([again["repository"], again["worktree"]]),
        json!(["p6", worked["worktree"]])
    );
    let why = b.refused("POST", &format!("board/issues/{second}/place"), api);
    assert!(why.contains("has a branch and a worktree already"), "{why}");
}

/// What was chosen last counts: the repository of a part, a repository, or one elsewhere.
#[test]
fn an_issue_is_worked_on_where_it_was_said_last() {
    let b = Bench::new();
    for (name, id) in [("api", "p3"), ("web", "p4")] {
        let root = notes(&b).join(name);
        repository(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        listed(&b, id, &root);
    }
    let id = issue(&b, "Sort", json!({}));
    let (path, at) = (format!("board/issues/{id}"), format!("board/issues/{id}/place"));
    let now = |what: &str| {
        let issue = b.read(&id);
        assert_eq!(
            format!(
                "{} {} {}",
                issue["project_id"].as_str().unwrap(),
                issue["repository"].as_str().unwrap(),
                issue["service"].as_str().unwrap()
            ),
            what
        );
    };
    let choose = |root: PathBuf| b.post(&at, json!({ "do": "use", "root": root }));
    choose(notes(&b).join("api"));
    now("p2 p3 ");
    b.post(&path, json!({ "service": "web/src" }));
    now("p2  web/src");
    assert_eq!(place(&b, &id)["takes"], "web");
    // The same part again changes nothing.
    choose(notes(&b).join("web"));
    b.post(&path, json!({ "service": "web/src" }));
    now("p2 p4 web/src");
    // Another repository: it is not about the part any more.
    choose(notes(&b).join("api"));
    now("p2 p3 ");

    // One that is no part of the folder: the issue goes alone, and its work with it.
    let other = issue(&b, "Count", json!({}));
    let site = b.host.dir.join("elsewhere/site");
    repository(&site);
    listed(&b, "p5", &site);
    assert_eq!(place(&b, &id)["alone"], true);
    choose(site.clone());
    now("p5  ");
    assert_eq!(b.read(&other)["project_id"], "p2");
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    let worktree = b.read(&id)["worktree"].as_str().unwrap().to_string();
    assert!(Path::new(&worktree).is_dir());
    git(
        &site,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{}", b.read(&id)["branch"].as_str().unwrap()),
        ],
    );
}

/// One repository in the folder: an issue that has it goes alone as well when it is given another
/// one elsewhere. The others stay, and so does the project.
#[test]
fn an_issue_with_a_repository_leaves_the_others_of_its_project_behind() {
    let b = Bench::new();
    let only = notes(&b).join("api");
    repository(&only);
    listed(&b, "p3", &only);
    let (first, second) = (issue(&b, "Sort", json!({})), issue(&b, "Count", json!({})));
    let at = |id: &str| format!("board/issues/{id}/place");
    b.post(&at(&first), json!({ "do": "use", "root": only }));
    assert_eq!(place(&b, &first)["alone"], true);
    assert_eq!(place(&b, &second)["alone"], false);
    let site = b.host.dir.join("elsewhere/site");
    repository(&site);
    listed(&b, "p5", &site);
    let done = b.post(&at(&first), json!({ "do": "use", "root": site }));
    assert_eq!(done["text"], "This issue is in site now.");
    let moved = b.read(&first);
    assert_eq!(json!([moved["project_id"], moved["repository"]]), json!(["p5", ""]));
    assert_eq!(b.read(&second)["project_id"], "p2");
}

#[test]
fn an_issue_goes_to_the_folder_a_person_chooses_also_when_its_own_is_gone() {
    let b = Bench::new();
    let id = issue(&b, "Sort", json!({}));
    let root = b.host.dir.join("elsewhere/shop");
    repository(&root);
    listed(&b, "p3", &root);
    let path = format!("board/issues/{id}/place");
    for (body, why) in [
        (json!({ "do": "use" }), "as an absolute path"),
        (json!({ "do": "use", "root": "shop" }), "as an absolute path"),
        (json!({ "do": "clone" }), "`do` is init or use"),
    ] {
        let refused = b.refused("POST", &path, body);
        assert!(refused.contains(why), "{refused}");
    }
    // The project of the issue is not listed any more.
    b.host.projects.lock().unwrap().retain(|p| p.id != "p2");
    assert_eq!(
        json!([place(&b, &id)["state"], place(&b, &id)["set_up"]]),
        json!(["gone", false])
    );
    let done = b.post(&path, json!({ "do": "use", "root": root }));
    assert_eq!(done["issue"]["project_id"], "p3");
    assert_eq!(place(&b, &id)["state"], "ready");
    // From a repository that can be worked in only the issue goes.
    let other = b.post("board/issues", json!({ "project_id": "p3", "title": "Count" }));
    let other = other["id"].as_str().unwrap();
    let back = json!({ "do": "use", "root": b.host.dir.join("repo-a") });
    b.post(&format!("board/issues/{other}/place"), back);
    assert_eq!(b.read(other)["project_id"], "p1");
    assert_eq!(b.read(&id)["project_id"], "p3");
    // Work began: the repository of the issue stays what it is.
    b.run(&id, json!({ "mode": "work" }));
    b.ended(&id);
    let why = b.refused("POST", &path, json!({ "do": "use", "root": b.host.dir.join("repo-a") }));
    assert!(why.contains("has a branch and a worktree already"), "{why}");
}

#[test]
fn work_goes_on_when_the_folder_of_the_repository_has_another_name() {
    let b = Bench::new();
    let (before, after) = (b.host.dir.join("before"), b.host.dir.join("after"));
    repository(&before);
    listed(&b, "p3", &before);
    let made = b.post("board/issues", json!({ "project_id": "p3", "title": "Sort" }));
    let id = made["id"].as_str().unwrap();
    b.run(id, json!({ "mode": "work" }));
    b.ended(id);
    let worktree = PathBuf::from(b.read(id)["worktree"].as_str().unwrap());
    std::fs::rename(&before, &after).unwrap();
    // The list still has the folder under its old name when the click comes.
    assert_eq!(place(&b, id)["state"], "gone");

    // Nobody can work in a repository without files.
    let bare = b.host.dir.join("bare.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    let path = format!("board/issues/{id}/place");
    let why = b.refused("POST", &path, json!({ "do": "use", "root": bare }));
    assert!(why.contains("nobody can work in"), "{why}");

    listed(&b, "p4", &after);
    b.post(&path, json!({ "do": "use", "root": after }));
    let moved = b.read(id);
    assert_eq!(moved["project_id"], "p4");
    assert_eq!(moved["worktree"], worktree.to_str().unwrap());
    git(&worktree, &["status", "--short"]);
}

/// An issue that was written in a chat in the home folder: the repository that is chosen for it is
/// no part of a project over that folder, and its board is the one that is looked at then.
#[test]
fn from_the_home_folder_an_issue_goes_to_the_project_of_its_repository() {
    let b = Bench::new();
    let home = b.host.dir.join("home");
    let shop = home.join("src/shop");
    repository(&shop);
    b.host.projects.lock().unwrap().push(ProjectInfo {
        id: "p5".into(),
        name: "home".into(),
        root: home.clone(),
        git: false,
        default_branch: None,
        worktrees: Vec::new(),
    });
    listed(&b, "p6", &shop);
    let id = issue(&b, "Charge the saved card", json!({ "project_id": "p5" }));
    assert_eq!(place(&b, &id)["state"], "folder");
    let done = b.post(
        &format!("board/issues/{id}/place"),
        json!({ "do": "use", "root": shop }),
    );
    assert_eq!(done["text"], "This issue is in shop now.");
    let now = b.read(&id);
    assert_eq!(json!([now["project_id"], now["repository"]]), json!(["p6", ""]));
    assert_eq!(b.get("board?project=p6")["issues"].as_array().unwrap().len(), 1);
}

#[test]
fn what_was_noted_under_a_former_id_comes_home_once() {
    let b = Bench::new();
    let columns = json!({ "columns": [{ "id": "", "name": "Open", "kind": "todo" }, { "id": "", "name": "Closed", "kind": "done" }] });
    b.post("board/columns?project=p2", columns);
    let column = b.get("board?project=p2")["columns"][0]["id"].clone();
    let old = issue(&b, "Sort", json!({ "column": column }));
    b.post("board/contexts", json!({ "project_id": "p2", "title": "Rules" }));
    b.run(&old, json!({ "mode": "plan" }));
    b.ended(&old);
    let formerly = std::collections::HashMap::from([("p2".to_string(), "p1".to_string())]);
    let host = &*b.host;
    assert_eq!(b.board.gather(host, &formerly).unwrap(), 1);
    let home = b.get("board?project=p1");
    assert_eq!(home["contexts"][0]["project_id"], "p1");
    assert_eq!(home["columns"][0]["name"], "Open");
    let back = b.read(&old);
    assert_eq!(json!([back["project_id"], back["column"]]), json!(["p1", column]));
    let episodes = |project: &str| host.store().list_records("episode", project, i64::MIN).unwrap().len();
    assert_eq!((episodes("p1"), episodes("p2")), (1, 0));
    assert_eq!(b.board.gather(host, &formerly).unwrap(), 0);
}
