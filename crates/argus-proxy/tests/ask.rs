//! `POST ask` and `GET ask/forms` of the daemon (desktop/DESIGN.md section 4),
//! through a real socket.

use argus_proxy::server::{bind, Config, Daemon, ASK_GONE_FOLDER, ASK_UNKNOWN_FOLDER};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Served {
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
    daemon: Arc<Daemon>,
    base: String,
    agent: ureq::Agent,
    /// A copy of the mixed fixture, not listed yet.
    repo: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn serve() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let repo = root.join("work/shop");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &repo,
    );
    std::fs::create_dir_all(root.join("codex")).unwrap();
    let mut cfg = Config::new(root.join("data"));
    cfg.port = 0;
    cfg.codex_home = Some(root.join("codex"));
    let daemon = Daemon::open(cfg).unwrap();
    let (server, addr) = bind(&daemon).unwrap();
    let server = Arc::new(server);
    let (listening, answering) = (server.clone(), daemon.clone());
    let thread = std::thread::spawn(move || {
        for request in listening.incoming_requests() {
            let daemon = answering.clone();
            std::thread::spawn(move || daemon.handle(request));
        }
    });
    Served {
        server,
        thread: Some(thread),
        daemon,
        base: format!("http://{addr}/argus/api/"),
        agent: ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).build()),
        repo,
        _dir: dir,
    }
}

impl Served {
    fn read(response: ureq::http::Response<ureq::Body>) -> (u16, Value) {
        let status = response.status().as_u16();
        let body = response.into_body().read_to_vec().unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn post(&self, body: &Value) -> (u16, Value) {
        self.send(body.to_string().as_bytes())
    }

    fn send(&self, body: &[u8]) -> (u16, Value) {
        Self::read(
            self.agent
                .post(format!("{}ask", self.base))
                .header("content-type", "application/json")
                .send(body)
                .unwrap(),
        )
    }

    /// List the folder and wait for its graph.
    fn add(&self) {
        self.daemon.add_repo(&self.repo).unwrap();
        let until = Instant::now() + Duration::from_secs(120);
        while self.ask("create_order")["why"] == "indexing" {
            assert!(Instant::now() < until, "the fixture is indexed in time");
        }
    }

    fn ask(&self, question: &str) -> Value {
        let (status, v) = self.post(&json!({ "repo": self.repo, "question": question }));
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["ok"], true);
        v
    }
}

#[test]
fn a_question_is_answered_from_the_graph_of_its_folder() {
    let s = serve();
    s.add();
    let v = s.ask("who calls insert_order");
    assert_eq!(v["answered"], true);
    assert_eq!(v["form"], "callers");
    assert_eq!(v["headline"], "`insert_order` has 1 caller: `create_order`.");
    let row = &v["groups"][0]["rows"][0];
    assert_eq!(
        (&row["path"], &row["line"], &v["groups"][0]["certainty"]),
        (&json!("orders_api/routes.py"), &json!(13), &json!("certain"))
    );
    assert_eq!((&v["index"]["files"], &v["index"]["fresh"]), (&json!(17), &json!(true)));
    assert!(v.get("why").is_none());

    // A folder inside it, and the row's id as the target.
    let (_, v) = s.post(&json!({
        "repo": s.repo.join("orders_api"), "question": "which tests cover `create_order`", "target": row["id"],
    }));
    assert_eq!(
        v["headline"],
        "`create_order` is covered by 1 test: `test_create_order`."
    );

    // A file that changed since is read first.
    let path = s.repo.join("orders_api/extra.py");
    std::fs::write(
        &path,
        "from .repo import insert_order\n\n\ndef again():\n    return insert_order(1, 2)\n",
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let v = s.ask("who calls insert_order");
        if v["headline"] == "`insert_order` has 2 callers: `again` and `create_order`." {
            break;
        }
        assert!(Instant::now() < until, "{v}");
        // The daemon looks at a folder's files at most every few seconds.
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_question_that_is_not_answered_says_why() {
    let s = serve();
    let v = s.ask("who calls insert_order");
    assert_eq!((&v["answered"], &v["why"]), (&json!(false), &json!(ASK_UNKNOWN_FOLDER)));
    assert!(
        v["reason"].as_str().unwrap().starts_with("Argus has no code graph of "),
        "{v}"
    );
    assert!(v["forms"].as_array().unwrap().len() > 10);

    s.add();
    let v = s.ask("make the orders faster");
    assert_eq!(v["answered"], false);
    assert!(v.get("why").is_none(), "the question is at fault, not the graph: {v}");

    for body in [
        json!({ "question": "who calls a" }),
        json!({ "repo": s.repo, "question": "  " }),
        json!({ "repo": 1, "question": 2 }),
    ] {
        let (status, v) = s.post(&body);
        assert_eq!(status, 400, "{body}: {v}");
        assert!(v["error"].as_str().unwrap().contains("is required"), "{v}");
    }
}

/// A listed folder that was deleted is said to be gone, and not to hold no
/// repeated code or the tables it had.
#[test]
fn a_folder_that_is_gone_is_said_to_be_gone() {
    let s = serve();
    s.add();
    std::fs::remove_dir_all(&s.repo).unwrap();
    for (path, body) in [
        ("ask", json!({ "repo": s.repo, "question": "who calls insert_order" })),
        ("schema", json!({ "repo": s.repo })),
        ("same", json!({ "repo": s.repo, "asked": "all" })),
    ] {
        let response = s
            .agent
            .post(format!("{}{path}", s.base))
            .header("content-type", "application/json")
            .send(body.to_string().as_bytes())
            .unwrap();
        let (status, v) = Served::read(response);
        assert_eq!((status, &v["why"]), (200, &json!(ASK_GONE_FOLDER)), "{path}: {v}");
        assert!(v["reason"].as_str().unwrap().contains("is gone"), "{v}");
    }
}

/// A worktree or a clone in a listed folder has files of its own: the graph of
/// the folder around it is of another branch.
#[test]
fn a_checkout_inside_a_listed_folder_is_not_answered_for_from_the_folder() {
    let s = serve();
    std::fs::create_dir_all(s.repo.join(".git")).unwrap();
    s.add();
    let why = |folder: PathBuf| {
        let (status, v) = s.post(&json!({ "repo": folder, "question": "who calls insert_order" }));
        assert_eq!(status, 200, "{v}");
        v["why"].clone()
    };
    assert_eq!(why(s.repo.join("orders_api")), Value::Null, "a folder of the checkout");
    // A worktree has a file called .git, a clone a folder.
    let worktree = s.repo.join(".worktrees/fast");
    std::fs::create_dir_all(worktree.join("orders_api")).unwrap();
    std::fs::write(worktree.join(".git"), "gitdir: elsewhere\n").unwrap();
    let clone = s.repo.join("vendor/lib");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    for folder in [worktree.clone(), worktree.join("orders_api"), clone] {
        assert_eq!(why(folder.clone()), json!(ASK_UNKNOWN_FOLDER), "{}", folder.display());
    }
    assert_eq!(why(s.repo.clone()), Value::Null);
}

/// A folder that only holds repositories has one graph of all of them, and a
/// submodule is a part of the checkout around it.
#[test]
fn a_repository_that_is_a_part_of_a_listed_folder_is_answered_for_from_the_folder() {
    let s = serve();
    s.add();
    let callers = |folder: PathBuf| {
        let (status, v) = s.post(&json!({ "repo": folder, "question": "who calls insert_order" }));
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["why"], Value::Null, "{v}");
        assert!(v.to_string().contains("create_order"), "{v}");
    };
    let part = s.repo.join("orders_api");
    std::fs::create_dir_all(part.join(".git")).unwrap();
    callers(part.clone());
    callers(part.join("tests"));
    std::fs::remove_dir(part.join(".git")).unwrap();
    std::fs::create_dir_all(s.repo.join(".git/modules/orders_api")).unwrap();
    std::fs::write(part.join(".git"), "gitdir: ../.git/modules/orders_api\n").unwrap();
    callers(part);
    // A worktree of a submodule is another checkout again.
    let link = "gitdir: ../.git/modules/orders_api/worktrees/fast\n";
    std::fs::write(s.repo.join("orders_api/.git"), link).unwrap();
    let body = json!({ "repo": s.repo.join("orders_api"), "question": "who calls insert_order" });
    assert_eq!(s.post(&body).1["why"], json!(ASK_UNKNOWN_FOLDER));
}

#[test]
fn a_body_that_cannot_be_read_is_said_to_be_that() {
    let s = serve();
    let whole = json!({ "repo": s.repo, "question": "who calls a" }).to_string();
    let long = json!({ "repo": s.repo, "question": "a".repeat(1024 * 1024) }).to_string();
    for (body, said) in [
        (long.as_bytes(), "the body is longer than 1048576 bytes"),
        (&whole.as_bytes()[..whole.len() - 4], "the body is not valid JSON"),
        (b"who calls a", "the body is not valid JSON"),
        (b"", "`repo` is required"),
    ] {
        let (status, v) = s.send(body);
        assert_eq!(status, 400, "{v}");
        assert!(v["error"].as_str().unwrap().starts_with(said), "{said}: {v}");
    }
}

#[test]
fn the_forms_are_listed() {
    let s = serve();
    let (status, v) = Served::read(s.agent.get(format!("{}ask/forms", s.base)).call().unwrap());
    assert_eq!((status, &v["ok"]), (200, &json!(true)));
    assert_eq!(v["forms"], json!(argus_retrieve::ask::EXAMPLES));
}
