//! Projects the user makes, through a real daemon and socket: the record in
//! the daemon's database, what a restart keeps, and that making a project
//! neither indexes its folder nor writes into it. There is no Codex home.

use argus_proxy::server::{serve as serve_here, Config, Daemon, Serving};
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

struct Served {
    serving: Serving,
    _daemon: Arc<Daemon>,
    base: String,
    agent: ureq::Agent,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.serving.end();
    }
}

fn serve(daemon: Arc<Daemon>) -> Served {
    let serving = serve_here(&daemon).unwrap();
    let addr = serving.address;
    let config = ureq::Agent::config_builder().http_status_as_error(false);
    let config = config.timeout_global(Some(Duration::from_secs(60))).build();
    Served {
        serving,
        _daemon: daemon,
        base: format!("http://{addr}/argus/api/"),
        agent: ureq::Agent::new_with_config(config),
    }
}

type Answer = (u16, Value);

fn read(response: ureq::http::Response<ureq::Body>) -> Answer {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

impl Served {
    fn get(&self, path: &str) -> Value {
        let (status, body) = read(self.agent.get(format!("{}{path}", self.base)).call().unwrap());
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }

    fn post(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Answer {
        let mut request = self.agent.post(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        read(request.send(body.to_string()).unwrap())
    }

    fn patch(&self, path: &str, headers: &[(&str, &str)], body: &Value) -> Answer {
        let mut request = self.agent.patch(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        read(request.send(body.to_string()).unwrap())
    }

    fn delete(&self, path: &str) -> Answer {
        read(self.agent.delete(format!("{}{path}", self.base)).call().unwrap())
    }
}

/// Every file and folder under `dir` with its size and when it was written.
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

/// The records of `kind` in the daemon's database, as (id, owner, data).
fn records(data: &Path, kind: &str) -> Vec<(String, String, Value)> {
    let store = Store::open(&data.join("usage.lbug")).unwrap();
    let all = store.list_records(kind, "", i64::MIN).unwrap();
    all.into_iter()
        .map(|r| (r.id, r.owner, serde_json::from_str(&r.data).unwrap()))
        .collect()
}

#[test]
fn a_made_project_is_a_record_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let shop = root.join("work/shop");
    for (file, text) in [
        ("package.json", r#"{"workspaces":{"packages":["apps/*"]}}"#),
        ("apps/api/package.json", "{}"),
        ("apps/api/index.js", "export function total() { return 1 }\n"),
        ("apps/web/package.json", "{}"),
    ] {
        let file = shop.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let untouched = everything(&shop);
    let mut cfg = Config::new(root.join("data"));
    cfg.port = 0;
    // A Codex home that is not there: Codex never ran on this machine.
    cfg.codex_home = Some(root.join("no-codex"));
    let data = cfg.data_dir.clone();

    let api = serve(Daemon::open(cfg.clone()).unwrap());
    assert_eq!(api.get("projects")["projects"], json!([]));

    // A page on another site makes none, nor does a form.
    let new = json!({ "root": shop, "name": "Shop" });
    let foreign = [JSON, ("Origin", "http://evil.example")];
    let refused = json!({ "error": "requests from other sites are refused" });
    assert_eq!(api.post("projects", &foreign, &new), (403, refused.clone()));
    assert_eq!(
        api.post("projects", &[("Content-Type", "text/plain")], &new),
        (403, refused.clone())
    );
    assert_eq!(api.get("projects")["projects"], json!([]));

    // Made: listed at once, with its services, though Codex never worked there.
    let (status, made) = api.post("projects", &[JSON], &new);
    assert_eq!(status, 200, "{made}");
    let project = made["project"].clone();
    let id = project["id"].as_str().unwrap().to_string();
    assert_eq!(id, argus_core::stable_id(&["project", shop.to_str().unwrap()]));
    let services = json!([{ "name": "api", "path": "apps/api" }, { "name": "web", "path": "apps/web" }]);
    assert_eq!(
        json!([
            project["name"],
            project["root"],
            project["key_kind"],
            project["made"],
            project["services"]
        ]),
        json!(["Shop", shop, "folder", true, services])
    );
    assert_eq!(api.get("projects")["projects"], json!([project]));
    assert_eq!(api.get(&format!("projects/{id}"))["project"], project);

    // What is wrong is said with a 400.
    let gone = root.join("work/gone");
    assert_eq!(
        api.post("projects", &[JSON], &json!({ "root": gone })),
        (400, json!({ "error": format!("{} does not exist", gone.display()) }))
    );
    let path = format!("projects/{id}");
    assert_eq!(
        api.patch(&path, &[JSON], &json!({ "services": [{ "path": "apps/mail" }] })),
        (
            400,
            json!({ "error": "service 1: there is no folder apps/mail in the project" })
        )
    );
    assert_eq!(
        api.patch(&path, &foreign, &json!({ "name": "Stolen" })),
        (403, refused.clone())
    );
    assert_eq!(
        api.delete("projects/0000"),
        (400, json!({ "error": "no such project: 0000" }))
    );

    // A name with PATCH, services with POST to the same path.
    let (status, named) = api.patch(&path, &[JSON], &json!({ "name": "The shop" }));
    assert_eq!(
        (status, &named["project"]["name"]),
        (200, &json!("The shop")),
        "{named}"
    );
    let own = json!([{ "name": "API", "path": "apps/api" }]);
    let (status, set) = api.post(&path, &[JSON], &json!({ "services": own }));
    assert_eq!((status, &set["project"]["services"]), (200, &own), "{set}");

    // An issue on its board: stored under the project's id.
    let issue = json!({ "project_id": id, "title": "Count the total", "service": "apps/api" });
    let (status, issue) = api.post("board/issues", &[JSON], &issue);
    assert_eq!(status, 200, "{issue}");
    assert_eq!(
        api.get(&format!("board?project={id}"))["issues"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Nothing was indexed and nothing was written into the folder. An index
    // would start in a thread at once and make `graphs/` in the data folder.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(api.get("status")["repos"], json!([]));
    assert!(!data.join("graphs").exists(), "a graph was made");
    assert_eq!(everything(&shop), untouched);
    let saved = std::fs::read_to_string(data.join("daemon.json")).unwrap_or_default();
    assert!(
        !saved.contains("shop"),
        "the folder is on the list of indexed folders: {saved}"
    );

    // The record, as an engine reads it that starts on this data folder.
    drop(api);
    let stored = json!({ "id": id, "name": "The shop", "root": shop, "services": own, "made": true });
    assert_eq!(records(&data, "project"), vec![(id.clone(), String::new(), stored)]);

    // After a restart: the name, the services and the issue are there.
    let api = serve(Daemon::open(cfg.clone()).unwrap());
    let listed = api.get("projects")["projects"].clone();
    assert_eq!(
        json!([
            listed[0]["id"],
            listed[0]["name"],
            listed[0]["made"],
            listed[0]["services"],
            listed[1]
        ]),
        json!([id, "The shop", true, own, null])
    );
    assert_eq!(api.get(&format!("board?project={id}"))["issues"][0]["id"], issue["id"]);

    // Forgotten: only the record goes. The folder and the issue stay.
    assert_eq!(api.delete(&path), (200, json!({ "removed": true, "listed": false })));
    assert_eq!(api.get("projects")["projects"], json!([]));
    assert_eq!(everything(&shop), untouched);
    drop(api);
    assert_eq!(records(&data, "project"), Vec::new());
    let issues = records(&data, "issue");
    assert_eq!(issues.len(), 1);
    assert_eq!(
        (&issues[0].0, &issues[0].1, &issues[0].2["title"]),
        (
            &issue["id"].as_str().unwrap().to_string(),
            &id,
            &json!("Count the total")
        )
    );

    // Made again: the same id, so the issue is the project's again.
    let api = serve(Daemon::open(cfg).unwrap());
    let (status, again) = api.post("projects", &[JSON], &json!({ "root": shop }));
    assert_eq!(
        (status, &again["project"]["id"], &again["project"]["name"]),
        (200, &json!(id), &json!("shop"))
    );
    assert_eq!(api.get(&format!("board?project={id}"))["issues"][0]["id"], issue["id"]);
}

/// What the released 0.5.5 does with the new record: it never asks for the
/// kind, so it reads its own kinds as before. The store's code is the one of
/// 0.5.5 (crates/argus-store has no change since that tag), and every read of
/// records in 0.5.5 names its kind (`list_records(kind, …)`, `get_record(kind, id)`).
#[test]
fn a_record_of_a_kind_an_older_engine_does_not_know_is_not_in_its_way() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("usage.lbug");
    let record = |kind: &str, id: &str, owner: &str, data: &str| argus_core::AppRecord {
        kind: kind.to_string(),
        id: id.to_string(),
        owner: owner.to_string(),
        seq: 1,
        updated_at: 100,
        data: data.to_string(),
    };
    {
        // What 0.5.5 wrote, then what this engine adds: under the same id as an issue, even.
        let store = Store::open_records(&file).unwrap();
        store
            .put_records(&[
                record("issue", "p1", "p1", r#"{"id":"p1","title":"An issue"}"#),
                record("profile", "f1", "/work/shop", "{}"),
            ])
            .unwrap();
        let made = r#"{"id":"p1","name":"Shop","root":"/work/shop","services":[{"name":"api","path":"apps/api"}],"made":true}"#;
        store.put_records(&[record("project", "p1", "", made)]).unwrap();
        store
            .put_records(&[record("board_columns", "p1", "p1", r#"{"columns":[]}"#)])
            .unwrap();
    }
    // Opened again, as the older engine opens it at its start.
    let store = Store::open_records(&file).unwrap();
    let ids = |kind: &str, owner: &str| -> Vec<String> {
        let all = store.list_records(kind, owner, i64::MIN).unwrap();
        all.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(
        (ids("issue", ""), ids("issue", "p1"), ids("profile", "")),
        (vec!["p1".to_string()], vec!["p1".to_string()], vec!["f1".to_string()])
    );
    let issue = store.get_record("issue", "p1").unwrap().unwrap();
    assert_eq!(issue.data, r#"{"id":"p1","title":"An issue"}"#);
    // It rewrites and deletes its own without touching the one it does not know.
    store.put_records(&[record("issue", "p1", "p1", "{}")]).unwrap();
    store.delete_record("issue", "p1").unwrap();
    store.delete_records("issue_item", "p1").unwrap();
    assert_eq!(ids("project", ""), vec!["p1".to_string()]);
    assert!(store
        .get_record("project", "p1")
        .unwrap()
        .unwrap()
        .data
        .contains("\"made\":true"));
}

/// An Argus before 0.10.1 lost sight of the issues of a folder that became a repository: the
/// project was listed under another id from then on. Making the project again brings them home.
#[test]
fn the_issues_of_a_folder_come_home_when_it_became_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let (data, root) = (base.join("data"), base.join("work/shop"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("notes.md"), "one\n").unwrap();
    let mut cfg = Config::new(data.clone());
    cfg.port = 0;
    cfg.codex_home = Some(base.join("no-codex"));
    let daemon = || Daemon::open(cfg.clone()).unwrap();
    let project = |served: &Served| {
        let (status, made) = served.post("projects", &[JSON], &json!({ "root": root }));
        assert_eq!(status, 200, "{made}");
        made["project"]["id"].as_str().unwrap().to_string()
    };
    let (before, issue) = {
        let served = serve(daemon());
        let id = project(&served);
        let new = json!({ "project_id": id, "title": "Connect the repository" });
        let (status, issue) = served.post("board/issues", &[JSON], &new);
        assert_eq!(status, 200, "{issue}");
        let new = json!({ "project_id": id, "title": "Rules" });
        assert_eq!(served.post("board/contexts", &[JSON], &new).0, 200);
        (id, issue["id"].as_str().unwrap().to_string())
    };
    // Such an Argus had no record of a project that was only known from a session.
    {
        let store = Store::open(&data.join("usage.lbug")).unwrap();
        store.delete_record("project", &before).unwrap();
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b.example",
            "commit",
            "-qm",
            "First",
        ],
    ] {
        let mut git = std::process::Command::new("git");
        assert!(git.arg("-C").arg(&root).args(args).status().unwrap().success());
    }
    let served = serve(daemon());
    let place = served.get(&format!("board/issues/{issue}/place"));
    assert_eq!(place["state"], "gone", "{place}");
    let now = project(&served);
    assert_ne!(now, before);
    let board = served.get(&format!("board?project={now}"));
    assert_eq!(
        json!([board["issues"][0]["id"], board["issues"][0]["number"]]),
        json!([issue, 1])
    );
    assert_eq!(board["contexts"][0]["title"], "Rules", "{board}");
    let place = served.get(&format!("board/issues/{issue}/place"));
    assert_eq!(
        json!([place["state"], place["on"], place["branch"], place["from"]]),
        json!(["ready", "main", "argus/1-connect-the-repository", "main"])
    );
}
