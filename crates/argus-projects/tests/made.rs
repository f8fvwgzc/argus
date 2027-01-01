//! Projects the user makes, names and forgets, their services, and the
//! service of a session: over a shelf in memory, temporary folders and real
//! temporary git repositories. No Codex home is needed for most of it.

use argus_projects::{Call, Context, Graph, Projects, Shelf, Stored};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Run git for a test, isolated from the user's configuration.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Dev")
        .env("GIT_AUTHOR_EMAIL", "dev@example.com")
        .env("GIT_COMMITTER_NAME", "Dev")
        .env("GIT_COMMITTER_EMAIL", "dev@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// What a daemon would keep, in memory. It outlives a [`Projects`], as the
/// daemon's database outlives a run of it.
#[derive(Default)]
struct Memory(Mutex<Vec<Stored>>);

impl Memory {
    fn held(&self) -> Vec<Stored> {
        self.0.lock().unwrap().clone()
    }
}

impl Shelf for Memory {
    fn all(&self) -> anyhow::Result<Vec<Stored>> {
        Ok(self.held())
    }

    fn put(&self, project: &Stored) -> anyhow::Result<()> {
        let mut all = self.0.lock().unwrap();
        all.retain(|s| s.id != project.id);
        all.push(project.clone());
        Ok(())
    }

    fn forget(&self, id: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().retain(|s| s.id != id);
        Ok(())
    }
}

struct Bench {
    _dir: tempfile::TempDir,
    /// The temporary folder, links resolved.
    root: PathBuf,
    /// The Codex home, when the test has one.
    home: Option<PathBuf>,
    shelf: Memory,
}

impl Bench {
    fn new() -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        Bench {
            _dir: dir,
            root,
            home: None,
            shelf: Memory::default(),
        }
    }

    /// With a Codex home that holds nothing yet.
    fn with_home() -> Bench {
        let mut bench = Bench::new();
        let home = bench.root.join("codex");
        std::fs::create_dir_all(home.join("sessions/2026/01/01")).unwrap();
        bench.home = Some(home);
        bench
    }

    /// A session of Codex that worked in `cwd`; `lines` follow its first line.
    fn session(&self, n: u32, cwd: &Path, lines: &[Value]) {
        let id = format!("thread-{n}");
        let meta = json!({
            "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta",
            "payload": { "id": id, "session_id": id, "timestamp": "2026-01-01T00:00:00.000Z", "cwd": cwd,
                         "originator": "codex_exec", "source": "exec", "cli_version": "0.160.0" }
        });
        let mut text = format!("{meta}\n");
        for line in lines {
            text.push_str(&format!("{line}\n"));
        }
        let day = self.home.as_ref().unwrap().join("sessions/2026/01/01");
        let name = format!("rollout-2026-01-01T00-00-{n:02}-00000000-0000-0000-0000-{n:012}.jsonl");
        std::fs::write(day.join(name), text).unwrap();
    }

    fn with<T>(&self, f: impl FnOnce(&Context) -> T) -> T {
        let graphs = Vec::<Graph>::new;
        f(&Context {
            codex_home: self.home.as_deref(),
            graphs: &graphs,
            stored: &self.shelf,
        })
    }

    fn get(&self, p: &Projects, path: &str) -> Value {
        self.with(|ctx| p.get(ctx, path, ""))
            .unwrap_or_else(|e| panic!("GET {path}: {e:#}"))
    }

    fn list(&self, p: &Projects) -> Vec<Value> {
        self.get(p, "projects")["projects"].as_array().unwrap().clone()
    }

    /// A call that changes a project, by somebody on this machine: the answer
    /// or the words of the refusal.
    fn call(&self, p: &Projects, method: &str, path: &str, body: Value) -> Result<Value, String> {
        assert!(Projects::changes(method, path), "{method} {path}");
        let call = Call {
            method,
            path,
            query: "",
            body: &body,
            local: true,
        };
        self.with(|ctx| p.change(ctx, &call)).map_err(|e| format!("{e:#}"))
    }

    /// `POST projects`: the project of the answer.
    fn make(&self, p: &Projects, root: &Path, name: Option<&str>) -> Value {
        let body = match name {
            Some(name) => json!({ "root": root, "name": name }),
            None => json!({ "root": root }),
        };
        let answer = self.call(p, "POST", "projects", body).unwrap();
        assert_eq!(answer.as_object().unwrap().len(), 1, "{answer}");
        answer["project"].clone()
    }
}

/// A monorepo in one git repository, two services inside.
fn monorepo(at: &Path) {
    for (file, text) in [
        ("apps/api/package.json", "{}"),
        ("apps/api/src/main.js", ""),
        ("apps/web/package.json", "{}"),
        ("docs/readme.md", "# docs\n"),
    ] {
        let file = at.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(at, &["init", "-q", "-b", "main"]);
    git(at, &["add", "."]);
    git(at, &["commit", "-q", "-m", "First commit"]);
}

/// Every file and folder under `dir` with its size and when it was written:
/// two of these are the same when nothing was written there.
fn everything(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(folder) = todo.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            out.push((entry.path(), meta.len(), meta.modified().unwrap()));
            if meta.is_dir() {
                todo.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

fn services(list: &[(&str, &str)]) -> Value {
    json!(list
        .iter()
        .map(|(name, path)| json!({ "name": name, "path": path }))
        .collect::<Vec<_>>())
}

const PROJECT_KEYS: [&str; 18] = [
    "id",
    "name",
    "root",
    "key_kind",
    "missing",
    "remote_url",
    "default_branch",
    "current_branch",
    "sessions",
    "running",
    "waiting",
    "worktrees",
    "dirty_worktrees",
    "last_activity",
    "state",
    "graph",
    "services",
    "made",
];

#[test]
fn a_project_made_inside_a_repository_is_the_one_the_list_has() {
    let b = Bench::with_home();
    let repo = b.root.join("work/shop");
    std::fs::create_dir_all(&repo).unwrap();
    monorepo(&repo);
    let linked = b.root.join("work/shop-linked");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap(), "HEAD"],
    );
    b.session(1, &repo, &[]);

    // As the list derives it today: from the session's folder.
    let p = Projects::new();
    let before = b.list(&p);
    assert_eq!(before.len(), 1, "{before:?}");
    let id = before[0]["id"].as_str().unwrap().to_string();
    assert_eq!(keys(&before[0]), PROJECT_KEYS, "the two new keys come last");
    assert_eq!(
        (&before[0]["name"], &before[0]["made"]),
        (&json!("shop"), &json!(false))
    );
    assert_eq!(
        before[0]["services"],
        services(&[("api", "apps/api"), ("web", "apps/web")])
    );
    assert!(b.shelf.held().is_empty());

    // Made over a folder inside it: the same project, now made. The name that came
    // with the folder is not taken: the project of the repository keeps its own.
    let untouched = everything(&repo);
    let inside = b.make(&p, &repo.join("apps/api"), Some("API"));
    assert_eq!(
        (&inside["id"], &inside["name"], &inside["made"]),
        (&json!(id), &json!("shop"), &json!(true))
    );
    // Over the repository itself a name is its name.
    let made = b.make(&p, &repo, Some("  The\nshop "));
    assert_eq!(
        made["id"],
        id.as_str(),
        "issues, chats and reviews are kept under this id"
    );
    assert_eq!(keys(&made), PROJECT_KEYS);
    assert_eq!(
        (&made["name"], &made["made"], &made["key_kind"], &made["sessions"]),
        (&json!("The shop"), &json!(true), &json!("git"), &json!(1))
    );
    assert_eq!(made["root"], json!(repo), "the repository, not the folder inside it");
    let listed = b.list(&p);
    assert_eq!(listed, vec![made.clone()], "one project, and the list has it at once");
    assert_eq!(everything(&repo), untouched, "nothing is written into the folder");

    // Over the repository itself and over another checkout of it: still that one.
    for folder in [&repo, &linked, &linked.join("apps/web")] {
        assert_eq!(b.make(&p, folder, None)["id"], id.as_str(), "{}", folder.display());
    }
    let held = b.shelf.held();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(
        serde_json::to_value(&held[0]).unwrap(),
        json!({ "id": id, "name": "The shop", "root": repo, "services": null, "made": true }),
        "the record as it is stored, a name that is not given again is kept"
    );

    // A daemon that starts again reads the same from what is stored.
    let again = Projects::new();
    assert_eq!(b.list(&again), listed);
}

#[test]
fn a_made_project_is_listed_without_a_codex_home() {
    let b = Bench::new();
    let notes = b.root.join("work/notes");
    std::fs::create_dir_all(notes.join("drafts")).unwrap();
    std::fs::write(notes.join("drafts/one.md"), "one\n").unwrap();
    let p = Projects::new();
    assert!(b.list(&p).is_empty());
    assert!(b.with(|ctx| p.infos(ctx)).is_empty());

    let untouched = everything(&notes);
    let made = b.make(&p, &notes, None);
    let id = argus_core::stable_id(&["project", notes.to_str().unwrap()]);
    assert_eq!(made["id"], id.as_str(), "a plain folder is a project by its path");
    assert_eq!(
        json!([
            made["name"],
            made["root"],
            made["key_kind"],
            made["missing"],
            made["made"],
            made["services"]
        ]),
        json!(["notes", notes, "folder", false, true, []])
    );
    assert_eq!(
        json!([made["sessions"], made["worktrees"], made["state"], made["graph"]]),
        json!([0, 0, "idle", null])
    );
    assert_eq!(b.list(&p), vec![made.clone()]);

    // The other features of the daemon see it, and its own page opens.
    let infos = b.with(|ctx| p.infos(ctx));
    assert_eq!(infos.len(), 1);
    assert_eq!(
        (infos[0].id.as_str(), infos[0].root.as_path(), infos[0].git),
        (id.as_str(), notes.as_path(), false)
    );
    let detail = b.get(&p, &format!("projects/{id}"));
    assert_eq!(
        detail,
        json!({ "project": made, "sessions": [], "worktrees": [], "branches": [] })
    );
    assert_eq!(b.get(&p, "sessions")["sessions"], json!([]));
    assert_eq!(b.get(&p, "live")["sessions"], json!([]));

    // The same with a Codex home that holds nothing, and with one that is not there.
    for home in [b.root.join("empty-home"), b.root.join("no-such-home")] {
        if home.ends_with("empty-home") {
            std::fs::create_dir_all(&home).unwrap();
        }
        let graphs = Vec::<Graph>::new;
        let ctx = Context {
            codex_home: Some(&home),
            graphs: &graphs,
            stored: &b.shelf,
        };
        let listed = Projects::new().get(&ctx, "projects", "").unwrap();
        assert_eq!(listed["projects"], json!([made]), "{}", home.display());
    }

    // A name, then forgotten: only the record goes.
    let named = b
        .call(&p, "PATCH", &format!("projects/{id}"), json!({ "name": "Notes" }))
        .unwrap();
    assert_eq!(named["project"]["name"], "Notes");
    assert_eq!(
        b.call(&p, "DELETE", &format!("projects/{id}"), Value::Null),
        Ok(json!({ "removed": true, "listed": false }))
    );
    assert!(b.list(&p).is_empty() && b.shelf.held().is_empty());
    assert_eq!(everything(&notes), untouched, "the folder is as it was");
    assert_eq!(
        b.call(&p, "DELETE", &format!("projects/{id}"), Value::Null),
        Err(format!("no such project: {id}"))
    );
}

#[test]
fn a_name_and_services_are_set_for_any_project_and_found_again() {
    let b = Bench::with_home();
    let repo = b.root.join("work/shop");
    std::fs::create_dir_all(&repo).unwrap();
    monorepo(&repo);
    b.session(1, &repo, &[]);
    let p = Projects::new();
    let id = b.list(&p)[0]["id"].as_str().unwrap().to_string();
    let path = format!("projects/{id}");
    let found = services(&[("api", "apps/api"), ("web", "apps/web")]);

    // A name for a project Codex made: stored beside it, the project is not "made".
    let named = b.call(&p, "PATCH", &path, json!({ "name": "Shop" })).unwrap();
    assert_eq!(keys(&named), ["project"]);
    assert_eq!(
        json!([
            named["project"]["name"],
            named["project"]["made"],
            named["project"]["services"]
        ]),
        json!(["Shop", false, found])
    );
    assert_eq!(
        serde_json::to_value(b.shelf.held()).unwrap(),
        json!([{ "id": id, "name": "Shop", "root": repo, "services": null, "made": false }])
    );
    assert_eq!(b.list(&Projects::new())[0]["name"], "Shop", "after a restart too");

    // Services: as given, in the order given; a name that is left out is found.
    let given = json!({ "services": [{ "path": "docs", "name": "Handbook" }, { "path": "./apps/api/" }] });
    let set = b.call(&p, "POST", &path, given).unwrap();
    let own = services(&[("Handbook", "docs"), ("api", "apps/api")]);
    assert_eq!(
        json!([set["project"]["name"], set["project"]["services"]]),
        json!(["Shop", own])
    );
    assert_eq!(b.list(&Projects::new())[0]["services"], own);
    // An empty list is a plain project, though the folder shows two.
    let none = b.call(&p, "PATCH", &path, json!({ "services": [] })).unwrap();
    assert_eq!(none["project"]["services"], json!([]));
    // `null`: found again. The name stays.
    let again = b.call(&p, "PATCH", &path, json!({ "services": null })).unwrap();
    assert_eq!(
        json!([again["project"]["name"], again["project"]["services"]]),
        json!(["Shop", found])
    );

    // What is refused, in words. Nothing of it is stored.
    let held = b.shelf.held();
    let refused = |method: &str, path: &str, body: Value| b.call(&p, method, path, body).unwrap_err();
    assert_eq!(
        refused("PATCH", &path, json!({})),
        "give `name` or `services`: nothing else of a project can be set"
    );
    assert_eq!(
        refused("PATCH", &path, json!([])),
        "the request needs a JSON object with `name` or `services`"
    );
    assert_eq!(refused("PATCH", &path, json!({ "name": 7 })), "`name` must be a text");
    assert_eq!(
        refused("PATCH", &path, json!({ "name": "n".repeat(81) })),
        "`name` has 81 characters, at most 80 are allowed"
    );
    assert_eq!(
        refused("PATCH", &path, json!({ "services": [{ "path": "apps/mail" }] })),
        "service 1: there is no folder apps/mail in the project"
    );
    assert_eq!(
        refused(
            "PATCH",
            &path,
            json!({ "name": "Other", "services": [{ "path": "../shop" }] })
        ),
        "service 1: `path` must be a folder inside the project, relative to its root"
    );
    assert_eq!(
        refused("PATCH", "projects/0000", json!({ "name": "x" })),
        "no such project: 0000"
    );
    assert_eq!(refused("DELETE", "projects/0000", Value::Null), "no such project: 0000");
    assert_eq!(b.shelf.held(), held);

    // Forgotten: the project stays, Codex worked there; its name is the folder's again.
    assert_eq!(
        b.call(&p, "DELETE", &path, Value::Null),
        Ok(json!({ "removed": true, "listed": true }))
    );
    assert_eq!(json!([b.list(&p)[0]["id"], b.list(&p)[0]["name"]]), json!([id, "shop"]));
    assert_eq!(
        refused("DELETE", &path, Value::Null),
        "nothing is stored of this project: it is listed because Codex worked in its folder or Argus has a graph of it"
    );
    // A name that is taken away again leaves no record behind.
    b.call(&p, "PATCH", &path, json!({ "name": "Shop" })).unwrap();
    let plain = b.call(&p, "PATCH", &path, json!({ "name": "" })).unwrap();
    assert_eq!(plain["project"]["name"], "shop");
    assert!(b.shelf.held().is_empty());
}

#[test]
fn making_a_project_says_what_is_wrong_with_the_folder() {
    let b = Bench::new();
    let p = Projects::new();
    let file = b.root.join("file.txt");
    std::fs::write(&file, "").unwrap();
    let refused = |body: Value| b.call(&p, "POST", "projects", body).unwrap_err();
    let required = "`root` is required: the folder of the project, as an absolute path";
    assert_eq!(refused(json!({})), required);
    assert_eq!(refused(json!({ "root": "  " })), required);
    assert_eq!(refused(json!({ "root": null, "name": "x" })), required);
    assert_eq!(refused(json!({ "root": 3 })), "`root` must be a text");
    assert_eq!(
        refused(Value::Null),
        "the request needs a JSON object with `root`, the folder of the project"
    );
    assert_eq!(
        refused(json!({ "root": "work/notes" })),
        "`root` must be an absolute path, got work/notes"
    );
    let gone = b.root.join("gone");
    assert_eq!(
        refused(json!({ "root": gone })),
        format!("{} does not exist", gone.display())
    );
    assert_eq!(
        refused(json!({ "root": file })),
        format!("{} is not a folder", file.display())
    );
    assert_eq!(refused(json!({ "root": b.root, "name": [] })), "`name` must be a text");
    assert_eq!(
        refused(json!({ "root": b.root, "name": "n".repeat(81) })),
        "`name` has 81 characters, at most 80 are allowed"
    );
    assert!(b.shelf.held().is_empty() && b.list(&p).is_empty());

    // Somebody on another machine changes nothing.
    let body = json!({ "root": b.root });
    let call = Call {
        method: "POST",
        path: "projects",
        query: "",
        body: &body,
        local: false,
    };
    let far = b.with(|ctx| p.change(ctx, &call)).unwrap_err();
    assert_eq!(far.to_string(), "this is only possible on the machine Argus runs on");
    assert!(b.shelf.held().is_empty());
}

#[test]
fn a_made_project_keeps_its_id_when_its_folder_changes() {
    let b = Bench::new();
    let (shop, other) = (b.root.join("work/shop"), b.root.join("work/other"));
    for folder in [&shop, &other] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("readme.md"), "").unwrap();
    }
    let p = Projects::new();
    let id = b.make(&p, &shop, Some("Shop"))["id"].as_str().unwrap().to_string();
    b.make(&p, &other, None);

    // The folder becomes a repository: the list would give it another id now.
    git(&shop, &["init", "-q", "-b", "main"]);
    git(&shop, &["add", "."]);
    git(&shop, &["commit", "-q", "-m", "First commit"]);
    let common = shop.join(".git");
    assert_ne!(argus_core::stable_id(&["project", common.to_str().unwrap()]), id);
    let p = Projects::new();
    let listed = b.list(&p);
    let mine = listed.iter().find(|x| x["name"] == "Shop").unwrap();
    assert_eq!(
        json!([mine["id"], mine["key_kind"], mine["made"]]),
        json!([id, "git", true])
    );
    assert_eq!(listed.len(), 2, "{listed:?}");
    // Made again over it: the stored one, not a second project.
    assert_eq!(b.make(&p, &shop, None)["id"], id.as_str());
    assert_eq!(b.shelf.held().len(), 2);

    // The folder goes: the project stays listed as missing, under its id and name.
    std::fs::remove_dir_all(&shop).unwrap();
    let p = Projects::new();
    let listed = b.list(&p);
    let mine = listed.iter().find(|x| x["id"] == id.as_str()).unwrap();
    assert_eq!(
        json!([
            mine["name"],
            mine["missing"],
            mine["made"],
            mine["key_kind"],
            mine["services"]
        ]),
        json!(["Shop", true, true, "folder", []])
    );
    assert_eq!(listed.len(), 2);
    // It can still be named and forgotten.
    let path = format!("projects/{id}");
    let named = b.call(&p, "PATCH", &path, json!({ "name": "Old shop" })).unwrap();
    assert_eq!(named["project"]["name"], "Old shop");
    assert_eq!(
        b.call(&p, "DELETE", &path, Value::Null),
        Ok(json!({ "removed": true, "listed": false }))
    );
    assert_eq!(b.list(&p).len(), 1);
}

fn commit_all(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "First commit"]);
}

#[test]
fn a_repository_made_by_hand_is_seen_by_the_next_list() {
    let b = Bench::new();
    let shop = b.root.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("readme.md"), "").unwrap();
    let p = Projects::new();
    let id = b.make(&p, &shop, None)["id"].clone();
    assert_eq!(b.list(&p)[0]["key_kind"], "folder");
    // The same Projects, no second later: nothing waits for what is remembered.
    commit_all(&shop);
    let now = &b.list(&p)[0];
    assert_eq!(
        json!([now["id"], now["key_kind"], now["current_branch"]]),
        json!([id, "git", "main"])
    );
}

#[test]
fn a_folder_that_was_found_is_kept_as_it_is_once_work_is_noted_for_it() {
    let b = Bench::with_home();
    let (shop, other) = (b.root.join("shop"), b.root.join("other"));
    for (n, folder) in [&shop, &other].into_iter().enumerate() {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("readme.md"), "").unwrap();
        b.session(n as u32 + 1, folder, &[]);
    }
    let p = Projects::new();
    let id_in = |list: &[Value], folder: &Path| {
        let found = list.iter().find(|x| x["root"] == folder.to_str().unwrap());
        found.unwrap()["id"].as_str().unwrap().to_string()
    };
    let before = b.list(&p);
    let (kept, lost) = (id_in(&before, &shop), id_in(&before, &other));
    b.with(|ctx| p.keep(ctx, &kept)).unwrap();
    assert_eq!(b.shelf.held().len(), 1);
    commit_all(&shop);
    commit_all(&other);
    let after = b.list(&p);
    assert_eq!(id_in(&after, &shop), kept);
    // The one nobody kept has another id now, and is found by the one it had.
    let now = id_in(&after, &other);
    assert_ne!(now, lost);
    let formerly = b.with(|ctx| p.formerly(ctx));
    assert_eq!(formerly.get(&lost), Some(&now));
    assert!(!formerly.contains_key(&kept) && !formerly.contains_key(&now));
    // A repository has its id from git: nothing is stored of it.
    b.with(|ctx| p.keep(ctx, &now)).unwrap();
    assert_eq!(b.shelf.held().len(), 1);
}

/// The id a session's folder has in `list`, by its root.
fn id_of_root(list: &[Value], root: &Path) -> Option<String> {
    let found = list.iter().find(|x| x["root"] == root.to_str().unwrap());
    found.map(|x| x["id"].as_str().unwrap().to_string())
}

#[test]
fn a_clone_whose_disk_is_away_is_not_taken_for_the_other_one() {
    let b = Bench::with_home();
    let (disk, home) = (b.root.join("disk/shop"), b.root.join("shop"));
    for (n, folder) in [&disk, &home].into_iter().enumerate() {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("readme.md"), "").unwrap();
        commit_all(folder);
        git(folder, &["remote", "add", "origin", "https://example.test/shop.git"]);
        let n = n as u32 + 1;
        b.session(n, folder, &[]);
        // Codex notes the remote of the repository it works in.
        let day = b.home.as_ref().unwrap().join("sessions/2026/01/01");
        let file = day.join(format!(
            "rollout-2026-01-01T00-00-{n:02}-00000000-0000-0000-0000-{n:012}.jsonl"
        ));
        let mut meta: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        meta["payload"]["git"] = json!({ "repository_url": "https://example.test/shop.git", "branch": "main" });
        std::fs::write(&file, format!("{meta}\n")).unwrap();
    }
    let there = id_of_root(&b.list(&Projects::new()), &disk).unwrap();
    std::fs::rename(b.root.join("disk"), b.root.join("away")).unwrap();
    // The daemon starts while the disk is not there.
    let p = Projects::new();
    assert!(id_of_root(&b.list(&p), &disk).is_none());
    assert!(!b.with(|ctx| p.formerly(ctx)).contains_key(&there));
}

#[test]
fn a_repository_around_made_projects_does_not_make_them_one() {
    let b = Bench::new();
    let p = Projects::new();
    let made = ["notes/c", "notes/d"].map(|folder| {
        let folder = b.root.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        b.make(&p, &folder, None)["id"].as_str().unwrap().to_string()
    });
    // `git init` in the wrong folder.
    git(&b.root.join("notes"), &["init", "-q"]);
    assert_eq!(b.list(&p).len(), 1);
    let formerly = b.with(|ctx| p.formerly(ctx));
    assert!(made.iter().all(|id| !formerly.contains_key(id)), "{formerly:?}");
    // The folder of the repository is the project that is listed for it, not a new one.
    let listed = b.list(&p)[0]["id"].as_str().unwrap().to_string();
    let over = b.with(|ctx| p.over(ctx, &b.root.join("notes"), "Notes")).unwrap();
    assert_eq!(over.id, listed);
    assert_eq!(b.make(&p, &b.root.join("notes"), None)["id"], json!(listed));
    std::fs::remove_dir_all(b.root.join("notes/.git")).unwrap();
    assert_eq!(b.list(&p).len(), 2);
}

#[test]
fn a_repository_that_git_does_not_open_keeps_what_is_noted_for_it() {
    let b = Bench::with_home();
    let app = b.root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("readme.md"), "").unwrap();
    commit_all(&app);
    b.session(1, &app, &[]);
    let id = id_of_root(&b.list(&Projects::new()), &app).unwrap();
    // As on a Mac whose command line tools are gone after an update.
    std::fs::rename(app.join(".git/HEAD"), app.join(".git/away")).unwrap();
    let p = Projects::new();
    let other = id_of_root(&b.list(&p), &app).unwrap();
    assert_ne!(other, id);
    assert!(b.with(|ctx| p.formerly(ctx)).is_empty());
    b.with(|ctx| p.keep(ctx, &other)).unwrap();
    assert!(b.shelf.held().is_empty());
    std::fs::rename(app.join(".git/away"), app.join(".git/HEAD")).unwrap();
    assert_eq!(id_of_root(&b.list(&Projects::new()), &app), Some(id));
}

#[test]
fn a_project_over_another_folder_gets_the_name_it_is_known_by() {
    let b = Bench::new();
    let (notes, shop) = (b.root.join("notes"), b.root.join("notes/shop"));
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("readme.md"), "").unwrap();
    commit_all(&shop);
    let p = Projects::new();
    let old = b.make(&p, &notes, Some("Our shop"));
    let old = old["id"].as_str().unwrap();
    assert_eq!(b.with(|ctx| p.name_given(ctx, old)), "Our shop");
    let new = b.with(|ctx| p.over(ctx, &shop, "Our shop")).unwrap();
    assert!(new.git && new.name == "Our shop" && new.id != old, "{new:?}");
    // A name that somebody gave it stays.
    let again = b.with(|ctx| p.over(ctx, &shop, "Another")).unwrap();
    assert_eq!((again.id, again.name.as_str()), (new.id, "Our shop"));
    b.with(|ctx| p.retire(ctx, old)).unwrap();
    assert_eq!(b.list(&p).len(), 1);

    // One that is listed is known by the name of its folder: another one's is not for it.
    let b = Bench::with_home();
    let clone = b.root.join("some-clone");
    std::fs::create_dir_all(&clone).unwrap();
    std::fs::write(clone.join("readme.md"), "").unwrap();
    commit_all(&clone);
    b.session(1, &clone, &[]);
    let p = Projects::new();
    let id = id_of_root(&b.list(&p), &clone).unwrap();
    let over = b.with(|ctx| p.over(ctx, &clone, "My plans")).unwrap();
    assert_eq!((over.id, over.name.as_str()), (id, "some-clone"));
}

#[test]
fn a_session_says_the_service_its_folder_is_in() {
    let b = Bench::with_home();
    let repo = b.root.join("work/shop");
    std::fs::create_dir_all(&repo).unwrap();
    monorepo(&repo);
    let linked = b.root.join("work/shop-linked");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap(), "HEAD"],
    );
    let plain = b.root.join("work/plain");
    std::fs::create_dir_all(&plain).unwrap();
    // One that runs now, so `live` has it.
    let now = now_iso();
    let running = [
        json!({ "timestamp": now, "type": "turn_context", "payload": { "model": "gpt-5.5" } }),
        json!({ "timestamp": now, "type": "event_msg", "payload": { "type": "task_started" } }),
    ];
    b.session(1, &repo, &[]);
    b.session(2, &repo.join("apps/api/src"), &running);
    b.session(3, &linked.join("apps/web"), &[]);
    b.session(4, &repo.join("docs"), &[]);
    b.session(5, &plain, &[]);

    let p = Projects::new();
    let listed = b.list(&p);
    let shop = listed.iter().find(|x| x["name"] == "shop").unwrap();
    let id = shop["id"].as_str().unwrap();
    let of = |rows: &Value| -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_string(),
                    r["service"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        out.sort();
        out
    };
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    };

    // In the project: the path of the service, "" at the root and beside the services.
    let detail = b.get(&p, &format!("projects/{id}"));
    assert_eq!(
        of(&detail["sessions"]),
        pairs(&[
            ("thread-1", ""),
            ("thread-2", "apps/api"),
            ("thread-3", "apps/web"),
            ("thread-4", "")
        ])
    );
    let row = &detail["sessions"][0];
    assert_eq!(keys(row).last(), Some(&"service"), "after the keys there were before");
    assert_eq!(keys(row)[keys(row).len() - 2], "commits");

    // In the list of every project: after `project`, which was the last key.
    let all = b.get(&p, "sessions");
    assert_eq!(
        of(&all["sessions"]),
        pairs(&[
            ("thread-1", ""),
            ("thread-2", "apps/api"),
            ("thread-3", "apps/web"),
            ("thread-4", ""),
            ("thread-5", "")
        ])
    );
    let row = keys(&all["sessions"][0]);
    assert_eq!(row[row.len() - 3..], ["project_id", "project", "service"]);

    // And where a session runs now.
    let live = b.get(&p, "live");
    assert_eq!(of(&live["sessions"]), pairs(&[("thread-2", "apps/api")]));
    let row = keys(&live["sessions"][0]);
    assert_eq!(row[row.len() - 2..], ["last_event", "service"]);

    // Services the user set decide it from then on.
    let own = json!({ "services": [{ "path": "apps" }, { "path": "docs" }] });
    b.call(&p, "PATCH", &format!("projects/{id}"), own).unwrap();
    let detail = b.get(&p, &format!("projects/{id}"));
    assert_eq!(
        of(&detail["sessions"]),
        pairs(&[
            ("thread-1", ""),
            ("thread-2", "apps"),
            ("thread-3", "apps"),
            ("thread-4", "docs")
        ])
    );
}

/// The time now as an ISO time (UTC), without a date library.
fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}
