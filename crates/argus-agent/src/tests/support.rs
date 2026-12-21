//! What the tests share: git repositories, a stand-in for the provider, a
//! `gh` that answers from files, and a daemon's side of the agent.

use crate::{Call, ChangedFile, Host, Nearby, ProjectInfo, Reviewer};
use anyhow::{bail, Result};
use argus_providers::Providers;
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub(crate) const KEY: &str = "sk-test-do-not-show-0123456789";
pub(crate) const MODEL: &str = "stand-in-model";

/// Run git in `root` with an identity of its own; returns what it printed.
pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"])
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub(crate) fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// Commit everything; returns the commit.
pub(crate) fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// A repository on `main` with one commit that holds `files`.
pub(crate) fn repository(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    commit(dir.path(), "first");
    dir
}

/// What the stand-in provider does with one request.
pub(crate) enum Turn {
    /// Output items, and the input, cached and output tokens it reports.
    Items(Vec<Value>, [i64; 3]),
    /// An error answer with headers.
    Status(u16, Vec<(&'static str, &'static str)>, String),
    /// Some text, then the connection ends.
    Broken(&'static str),
    /// An event of failure inside the stream.
    Failed(&'static str, &'static str),
    /// The stream as it is (`super::messages` writes those of the other API).
    Stream(String),
    /// No answer until the provider goes away.
    Silent,
    /// The first part, then the second again and again while somebody reads.
    Endless(String, String),
}

/// A function call of the model.
pub(crate) fn call(name: &str, args: Value) -> Value {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    json!({
        "id": format!("fc_{n}"), "type": "function_call", "status": "completed",
        "arguments": args.to_string(), "call_id": format!("call_{n}"), "name": name,
    })
}

pub(crate) fn say(text: &str) -> Value {
    json!({
        "id": "msg_1", "type": "message", "status": "completed", "role": "assistant",
        "content": [{ "type": "output_text", "annotations": [], "text": text }],
    })
}

pub(crate) fn think(summary: &str) -> Value {
    json!({
        "id": "rs_1", "type": "reasoning", "encrypted_content": "opaque==",
        "summary": [{ "type": "summary_text", "text": summary }],
    })
}

pub(crate) fn turn(items: Vec<Value>) -> Turn {
    Turn::Items(items, [1000, 800, 50])
}

/// A request the provider got.
#[derive(Clone)]
pub(crate) struct Got {
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Got {
    /// A header of the request; "" without it.
    pub(crate) fn header(&self, name: &str) -> &str {
        let header = self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        header.map_or("", |(_, value)| value)
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    /// The outputs of tools in the request, in order.
    pub(crate) fn outputs(&self) -> Vec<String> {
        let body = self.json();
        let items = body["input"].as_array().unwrap().iter();
        items
            .filter(|i| i["type"] == "function_call_output")
            .map(|i| i["output"].as_str().unwrap().to_string())
            .collect()
    }
}

struct Script {
    turns: Mutex<VecDeque<Turn>>,
    got: Mutex<Vec<Got>>,
    over: AtomicBool,
    hung_up: AtomicBool,
}

/// The stand-in for an API.
pub(crate) struct Provider {
    server: Arc<tiny_http::Server>,
    script: Arc<Script>,
    pub base_url: String,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn event(value: Value) -> String {
    format!("event: {}\ndata: {value}\n\n", value["type"].as_str().unwrap())
}

/// The stream of an answer, with its texts in two pieces each.
fn stream(items: &[Value], [input, cached, output]: [i64; 3]) -> String {
    let mut out = event(json!({ "type": "response.created", "response": {} }));
    for (i, item) in items.iter().enumerate() {
        out += &event(json!({ "type": "response.output_item.added", "output_index": i, "item": {} }));
        let (text, kind) = match item["type"].as_str() {
            Some("message") => (&item["content"][0]["text"], "response.output_text.delta"),
            Some("reasoning") => (&item["summary"][0]["text"], "response.reasoning_summary_text.delta"),
            _ => (&Value::Null, ""),
        };
        if let Some(text) = text.as_str() {
            let middle = text.len() / 2;
            for part in [&text[..middle], &text[middle..]] {
                out += &event(json!({ "type": kind, "output_index": i, "delta": part }));
            }
        }
        out += &event(json!({ "type": "response.output_item.done", "output_index": i, "item": item }));
    }
    out + &event(json!({ "type": "response.completed", "response": { "usage": {
        "input_tokens": input, "input_tokens_details": { "cached_tokens": cached },
        "output_tokens": output, "output_tokens_details": { "reasoning_tokens": 10 },
    } } }))
}

/// A body that does not come before the provider goes away.
struct Silence(Arc<Script>);

impl Read for Silence {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        while !self.0.over.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(0)
    }
}

/// A body without an end.
struct Endless {
    next: std::io::Cursor<Vec<u8>>,
    again: String,
    script: Arc<Script>,
}

impl Read for Endless {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let read = self.next.read(into)?;
        if read > 0 || self.script.over.load(Ordering::SeqCst) {
            return Ok(read);
        }
        std::thread::sleep(Duration::from_millis(5));
        self.next = std::io::Cursor::new(self.again.clone().into_bytes());
        self.next.read(into)
    }
}

impl Provider {
    pub(crate) fn new(turns: Vec<Turn>) -> Provider {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let script = Arc::new(Script {
            turns: Mutex::new(turns.into()),
            got: Mutex::new(Vec::new()),
            over: AtomicBool::new(false),
            hung_up: AtomicBool::new(false),
        });
        let base_url = format!("http://{}/v1", server.server_addr());
        let (listening, playing) = (server.clone(), script.clone());
        std::thread::spawn(move || {
            for request in listening.incoming_requests() {
                let script = playing.clone();
                std::thread::spawn(move || play(request, &script));
            }
        });
        Provider {
            server,
            script,
            base_url,
        }
    }

    pub(crate) fn add(&self, turns: Vec<Turn>) {
        guard(&self.script.turns).extend(turns);
    }

    pub(crate) fn got(&self) -> Vec<Got> {
        guard(&self.script.got).clone()
    }

    /// Whether somebody closed the connection of a [`Turn::Endless`].
    pub(crate) fn hung_up(&self) -> bool {
        self.script.hung_up.load(Ordering::SeqCst)
    }

    pub(crate) fn forget_hang_up(&self) {
        self.script.hung_up.store(false, Ordering::SeqCst);
    }

    /// The turns nobody asked for yet.
    pub(crate) fn left(&self) -> usize {
        guard(&self.script.turns).len()
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.script.over.store(true, Ordering::SeqCst);
        self.server.unblock();
    }
}

fn play(mut request: tiny_http::Request, script: &Arc<Script>) {
    let mut body = String::new();
    request.as_reader().read_to_string(&mut body).unwrap();
    let headers = request.headers().iter();
    let got = Got {
        path: request.url().to_string(),
        headers: headers.map(|h| (h.field.to_string(), h.value.to_string())).collect(),
        body,
    };
    guard(&script.got).push(got);
    let header = |name: &str, value: &str| tiny_http::Header::from_bytes(name, value).unwrap();
    let events = header("Content-Type", "text/event-stream");
    let next = guard(&script.turns).pop_front();
    let text = match next {
        Some(Turn::Items(items, tokens)) => stream(&items, tokens),
        Some(Turn::Stream(text)) => text,
        Some(Turn::Broken(text)) => {
            event(json!({ "type": "response.output_text.delta", "output_index": 0, "delta": text }))
        }
        Some(Turn::Failed(code, message)) => {
            event(json!({ "type": "response.failed", "response": { "error": { "code": code, "message": message } } }))
        }
        Some(Turn::Status(status, headers, body)) => {
            let mut response = tiny_http::Response::from_string(body).with_status_code(status);
            for (name, value) in headers {
                response.add_header(header(name, value));
            }
            let _ = request.respond(response);
            return;
        }
        Some(Turn::Silent) => {
            let body = Silence(script.clone());
            let _ = request.respond(tiny_http::Response::new(200.into(), vec![events], body, None, None));
            return;
        }
        Some(Turn::Endless(first, again)) => {
            let body = Endless {
                next: std::io::Cursor::new(first.into_bytes()),
                again,
                script: script.clone(),
            };
            let _ = request.respond(tiny_http::Response::new(200.into(), vec![events], body, None, None));
            let closed = !script.over.load(Ordering::SeqCst);
            script.hung_up.store(closed, Ordering::SeqCst);
            return;
        }
        None => {
            let body = r#"{"error":{"message":"the script of this test is over","code":"script_over"}}"#;
            let _ = request.respond(tiny_http::Response::from_string(body).with_status_code(400));
            return;
        }
    };
    let _ = request.respond(tiny_http::Response::from_string(text).with_header(events));
}

/// A `gh` that answers from the files beside it and notes how it was called.
pub(crate) struct FakeGh {
    dir: TempDir,
}

impl FakeGh {
    /// `cases` are the arms of a shell `case` on all arguments; `$here` is the
    /// folder of the files.
    pub(crate) fn new(cases: &str, files: &[(&str, String)]) -> FakeGh {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            write(dir.path(), name, text);
        }
        let script = format!(
            "#!/bin/sh\nhere=\"$(dirname \"$0\")\"\nprintf '%s\\n' \"$*\" >> \"$here/calls.txt\"\n\
             case \"$*\" in\n{cases}\n*) echo \"gh does not know: $*\" >&2; exit 1;;\nesac\n"
        );
        write(dir.path(), "gh", &script);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path().join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGh { dir }
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.dir.path().join("gh")
    }

    pub(crate) fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
}

/// Stores open at once: each reserves a large share of the address space.
const OPEN_AT_ONCE: usize = 4;
static OPEN: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Slot;

impl Slot {
    fn take() -> Slot {
        let mut n = guard(&OPEN.0);
        while *n >= OPEN_AT_ONCE {
            n = OPEN.1.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *guard(&OPEN.0) -= 1;
        OPEN.1.notify_one();
    }
}

type Graph = Box<dyn Fn(&Path, &str, &Value) -> Result<String> + Send + Sync>;
type Near = Box<dyn Fn(&[ChangedFile]) -> Result<Vec<Nearby>> + Send + Sync>;

/// The daemon's side: a real database, projects and graphs from the test.
pub(crate) struct Home {
    // Dropped in this order: the database closes before its place is free.
    store: Store,
    _slot: Slot,
    data: TempDir,
    /// No program and no variable of this machine is seen.
    providers: Providers,
    projects: Vec<ProjectInfo>,
    graph: Graph,
    nearby: Near,
    roots: Vec<PathBuf>,
    gh: Option<PathBuf>,
    /// Calls of graph tools, without those that only look something up.
    pub retained: Mutex<Vec<(PathBuf, Value)>>,
    /// Itself, as the daemon hands it out.
    me: Weak<Home>,
}

impl Host for Home {
    fn shared(&self) -> Option<Arc<dyn Host>> {
        Some(self.me.upgrade()?)
    }

    fn store(&self) -> &dyn GraphStore {
        &self.store
    }

    fn projects(&self) -> Vec<ProjectInfo> {
        self.projects.clone()
    }

    fn data_dir(&self) -> PathBuf {
        self.data.path().to_path_buf()
    }

    fn providers(&self) -> &Providers {
        &self.providers
    }

    fn now(&self) -> i64 {
        crate::text::now_ms() / 1000
    }

    fn graph(&self, root: &Path, tool: &str, args: &Value) -> Result<String> {
        if tool == "retain_memory" {
            guard(&self.retained).push((root.to_path_buf(), args.clone()));
            return Ok("Stored.".to_string());
        }
        (self.graph)(root, tool, args)
    }

    fn graph_roots(&self) -> Vec<PathBuf> {
        self.roots.clone()
    }

    fn nearby(&self, _: &Path, files: &[ChangedFile]) -> Result<Vec<Nearby>> {
        (self.nearby)(files)
    }

    fn gh(&self) -> Option<PathBuf> {
        self.gh.clone()
    }
}

/// The project of the repository at `root`.
pub(crate) fn project_at(id: &str, root: &Path) -> ProjectInfo {
    let root = root.canonicalize().unwrap();
    ProjectInfo {
        id: id.to_string(),
        name: id.to_string(),
        git: true,
        default_branch: Some(("main".to_string(), "main".to_string())),
        worktrees: vec![root.clone()],
        root,
    }
}

/// The agent with everything around it.
pub(crate) struct Lab {
    pub reviewer: Reviewer,
    pub host: Arc<dyn Host>,
    pub home: Arc<Home>,
    pub provider: Provider,
}

/// What a test sets up before the agent is there.
pub(crate) struct Setup {
    pub projects: Vec<ProjectInfo>,
    pub graph: Graph,
    pub nearby: Near,
    pub roots: Vec<PathBuf>,
    pub gh: Option<PathBuf>,
}

impl Setup {
    /// One project `p`, with no graph and no GitHub.
    pub(crate) fn of(root: &Path) -> Setup {
        Setup {
            projects: vec![project_at("p", root)],
            graph: Box::new(|_, _, _| bail!("no graph")),
            nearby: Box::new(|_| Ok(Vec::new())),
            roots: Vec::new(),
            gh: None,
        }
    }

    pub(crate) fn lab(self, turns: Vec<Turn>) -> Lab {
        let slot = Slot::take();
        let data = tempfile::tempdir().unwrap();
        let home = Arc::new_cyclic(|me| Home {
            me: me.clone(),
            store: Store::open(&data.path().join("app.lbug")).unwrap(),
            _slot: slot,
            providers: Providers::with(data.path().to_path_buf(), |_| None, |_| None),
            data,
            projects: self.projects,
            graph: self.graph,
            nearby: self.nearby,
            roots: self.roots,
            gh: self.gh,
            retained: Mutex::new(Vec::new()),
        });
        let provider = Provider::new(turns);
        let lab = Lab {
            reviewer: Reviewer::new(),
            host: home.clone(),
            home,
            provider,
        };
        lab.connect(json!({
            "api_key": KEY, "base_url": lab.provider.base_url, "models": [{ "id": MODEL, "effort": "high" }],
        }));
        lab
    }
}

impl Lab {
    pub(crate) fn call(&self, method: &str, path: &str, body: Value) -> Result<Value> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let call = Call {
            method,
            path,
            query,
            body: &body,
            local: true,
        };
        self.reviewer.handle(&self.host, &call)
    }

    /// Change how the OpenAI API is set up.
    pub(crate) fn connect(&self, body: Value) -> Value {
        self.set("providers/openai", body)
    }

    /// `POST providers…`.
    pub(crate) fn set(&self, path: &str, body: Value) -> Value {
        let call = Call {
            method: "POST",
            path,
            query: "",
            body: &body,
            local: true,
        };
        self.home.providers.handle(&call).unwrap()
    }

    pub(crate) fn get(&self, path: &str) -> Value {
        self.call("GET", path, Value::Null).unwrap()
    }

    pub(crate) fn post(&self, path: &str, body: Value) -> Value {
        self.call("POST", path, body).unwrap()
    }

    /// Start the review of `target`; returns its id.
    pub(crate) fn start(&self, target: Value) -> String {
        let review = self.post("reviews", json!({ "project_id": "p", "target": target }));
        assert_eq!(review["state"], "running", "{review}");
        review["id"].as_str().unwrap().to_string()
    }

    /// Wait until `done` holds for the review and its items.
    pub(crate) fn wait(&self, id: &str, done: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let seen = self.get(&format!("reviews/{id}"));
            if done(&seen) {
                return seen;
            }
            assert!(Instant::now() < until, "still waiting: {seen:#}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until the agent is done.
    pub(crate) fn settled(&self, id: &str) -> Value {
        let seen = self.wait(id, |v| v["review"]["state"] != "running");
        let open = |i: &&Value| i["running"] == true;
        assert!(
            seen["items"].as_array().unwrap().iter().find(open).is_none(),
            "{seen:#}"
        );
        seen
    }

    /// Review `target` to its end.
    pub(crate) fn review(&self, target: Value) -> Value {
        let id = self.start(target);
        self.settled(&id)
    }

    /// Change the stored review `id`, as another version of Argus would have
    /// left it, and start the agent anew.
    pub(crate) fn rewrite(&mut self, id: &str, change: impl FnOnce(&mut Value)) {
        self.restart();
        let store = self.home.store();
        let mut record = store.get_record("review", id).unwrap().unwrap();
        let mut data: Value = serde_json::from_str(&record.data).unwrap();
        change(&mut data);
        record.data = data.to_string();
        store.put_records(&[record]).unwrap();
    }

    /// The same database with a new agent, as after a restart of the daemon.
    /// The old agent's threads live on here, so its last write is awaited.
    pub(crate) fn restart(&mut self) {
        let written = || {
            let stored = self.get("reviews")["reviews"].as_array().unwrap().clone();
            stored.iter().all(|r| {
                let now = self.get(&format!("reviews/{}", r["id"].as_str().unwrap()));
                now["review"]["state"] == r["state"]
            })
        };
        let until = Instant::now() + Duration::from_secs(20);
        while !written() {
            assert!(Instant::now() < until, "the last state was not stored");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.reviewer = Reviewer::new();
    }

    /// Every stored record as text.
    pub(crate) fn records(&self) -> String {
        let store = self.home.store();
        ["review", "review_item", "review_input", "episode"]
            .iter()
            .flat_map(|kind| store.list_records(kind, "", i64::MIN).unwrap())
            .map(|r| r.data + "\n")
            .collect()
    }
}

/// The rows of one kind.
pub(crate) fn rows<'a>(seen: &'a Value, kind: &str) -> Vec<&'a Value> {
    let items = seen["items"].as_array().unwrap().iter();
    items.filter(|i| i["kind"] == kind).collect()
}
