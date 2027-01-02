//! A host with a database, a temporary repository, and fakes of Codex, Claude
//! Code and an API.

// Each test file uses its own part of this.
#![allow(dead_code)]

use anyhow::bail;
use argus_board::{
    Board, Brief, BriefAsk, Call, Host, OwnTurn, ProjectInfo, Recording, Reviewed, TeamAsk, TeamBlock, TeamEvent, Work,
};
use argus_providers::{Answer, ApiAsk, Heard, Providers, Tokens, Use, WorkAsk, Worked};
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Both CLIs. It says who it is like the real ones; any other call is recorded,
/// its input read to the end (so it hangs when that is not closed), and then it
/// does what the test wrote to `behave.<name>`.
const CLI: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
name=$(basename "$0")
case "$name $*" in
  "codex --version") echo "codex-cli $(cat "$here/version")"; exit 0 ;;
  "codex login status") echo "Logged in using ChatGPT"; exit 0 ;;
  "claude --version") echo "2.1.302 (Claude Code)"; exit 0 ;;
  "claude auth status") echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0 ;;
esac
n=1
while ! mkdir "$here/calls/$n" 2>/dev/null; do n=$((n+1)); done
call="$here/calls/$n"
echo "$name" > "$call/name"
printf '%s\n' "$@" > "$call/args"
pwd -P > "$call/cwd"
printf '%s' "$PATH" > "$call/path"
cat > "$call/stdin"
: > "$call/ready"
. "$here/behave.$name"
"#;

/// The GitHub CLI of a test.
const GH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
printf '%s: %s\n' "$(pwd -P)" "$*" >> "$here/gh.calls"
. "$here/gh.does"
"#;

/// A run that answers "All good." in the thread `thread-1`.
pub const ANSWER: &str = r#"
echo '{"type":"thread.started","thread_id":"thread-1"}'
echo '{"type":"turn.started"}'
echo '{"type":"item.started","item":{"id":"item_0","type":"command_execution","command":"/bin/zsh -lc '"'cargo test'"'"}}'
echo '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"All good."}}'
echo '{"type":"turn.completed","usage":{}}'
"#;

/// The same of Claude, in the session `session-1`.
pub const CLAUDE_ANSWER: &str = r#"
echo '{"type":"system","subtype":"init","session_id":"session-1","tools":["Read"]}'
echo '{"type":"assistant","session_id":"session-1","parent_tool_use_id":null,"message":{"model":"m","content":[{"type":"text","text":"Claude agrees."}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"Claude agrees.","session_id":"session-1","usage":{"input_tokens":2,"cache_read_input_tokens":30,"cache_creation_input_tokens":10,"output_tokens":4}}'
"#;

/// A run that goes on until it is ended.
pub const HANG: &str = r#"
echo '{"type":"thread.started","thread_id":"thread-1"}'
echo '{"type":"turn.started"}'
exec sleep 60
"#;

/// The work a review was looked for: project, pull request, worktree, branch.
pub type WorkAsked = (String, Option<u64>, Option<PathBuf>, String);

/// What the API answers in a test.
pub type Api = dyn Fn(&ApiAsk, &mut dyn FnMut(Heard)) -> anyhow::Result<Answer> + Send + Sync;

/// What Argus's own agent does in a test, in the folder of its turn.
pub type Own = dyn Fn(&Path, &WorkAsk, &mut dyn FnMut(Heard)) -> Worked + Send + Sync;

/// What the team's workspace has for a turn in a test.
pub type Team = dyn Fn(&TeamAsk) -> Option<TeamBlock> + Send + Sync;

pub struct TestHost {
    pub dir: PathBuf,
    store: Store,
    pub projects: Mutex<Vec<ProjectInfo>>,
    /// Called whenever the projects are asked for.
    pub on_projects: Mutex<Arc<dyn Fn() + Send + Sync>>,
    pub codex: Mutex<Option<PathBuf>>,
    providers: Providers,
    /// What is known about every work, and the text and folder it was asked with.
    pub brief: Mutex<Option<String>>,
    pub briefs_asked: Mutex<Vec<(String, PathBuf)>>,
    /// The graph of every project is ready, or its first index still runs.
    pub graph: AtomicBool,
    pub indexing: AtomicBool,
    /// The folders whose index was to be started.
    pub prepared: Mutex<Vec<PathBuf>>,
    pub codex_starts_graph_tools: AtomicBool,
    /// The settings a Codex is started with, and why its requests go elsewhere.
    pub codex_options: Mutex<Vec<(String, Value)>>,
    pub codex_model_reviews: AtomicBool,
    pub codex_elsewhere: Mutex<Option<String>>,
    /// What Argus counted for each thread, one answer after the other; the last one stays.
    pub counted: Mutex<Vec<Tokens>>,
    pub api: Mutex<Arc<Api>>,
    pub asked: Mutex<Vec<ApiAsk>>,
    /// Argus's own agent, what it was asked, and the conversations it can go on in.
    pub own: Mutex<Arc<Own>>,
    pub own_asked: Mutex<Vec<(PathBuf, WorkAsk)>>,
    /// Whether it got the tools that change files, by turn.
    pub own_writes: Mutex<Vec<bool>>,
    pub open_threads: Mutex<Vec<String>>,
    /// Tokens of the last request in each of them.
    pub own_size: Mutex<Option<u64>>,
    /// The GitHub CLI of a test; none unless it makes one.
    pub gh: Mutex<Option<PathBuf>>,
    /// What the Reviewer and the profiles have, and the work a review was looked for:
    /// project, pull request, worktree, branch.
    pub review: Mutex<Option<Reviewed>>,
    pub reviews_asked: Mutex<Vec<WorkAsked>>,
    pub recording: Mutex<Option<Recording>>,
    /// The team's workspace: none unless a test makes one. What it was asked, and
    /// what it was told of the runs.
    pub team: Mutex<Option<Arc<Team>>>,
    pub team_asked: Mutex<Vec<TeamAsk>>,
    pub team_events: Mutex<Vec<TeamEvent>>,
    clock: AtomicI64,
    _temp: tempfile::TempDir,
}

impl Host for TestHost {
    fn store(&self) -> &dyn GraphStore {
        &self.store
    }

    fn projects(&self) -> Vec<ProjectInfo> {
        let asked = self.on_projects.lock().unwrap().clone();
        asked();
        self.projects.lock().unwrap().clone()
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn now(&self) -> i64 {
        self.clock.fetch_add(1, Ordering::SeqCst)
    }

    fn codex(&self) -> Option<PathBuf> {
        self.codex.lock().unwrap().clone()
    }

    fn codex_home(&self) -> PathBuf {
        self.dir.join("codex-home")
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.dir.join("home"))
    }

    fn providers(&self) -> &Providers {
        &self.providers
    }

    fn prepare(&self, root: &Path) {
        self.prepared.lock().unwrap().push(root.to_path_buf());
    }

    fn indexing(&self, _project: &ProjectInfo, _root: &Path) -> bool {
        self.indexing.load(Ordering::SeqCst)
    }

    fn brief(&self, ask: &BriefAsk) -> Brief {
        let asked = (ask.text.to_string(), ask.root.to_path_buf());
        self.briefs_asked.lock().unwrap().push(asked);
        Brief {
            text: self.brief.lock().unwrap().clone(),
            whole: self.graph.load(Ordering::SeqCst),
        }
    }

    fn codex_starts_graph_tools(&self) -> bool {
        self.codex_starts_graph_tools.load(Ordering::SeqCst)
    }

    fn codex_options(&self) -> Vec<(String, Value)> {
        self.codex_options.lock().unwrap().clone()
    }

    fn codex_model_reviews(&self) -> bool {
        self.codex_model_reviews.load(Ordering::SeqCst)
    }

    fn codex_elsewhere(&self) -> Option<String> {
        self.codex_elsewhere.lock().unwrap().clone()
    }

    fn counted(&self, _thread: &str) -> Tokens {
        let mut counted = self.counted.lock().unwrap();
        match counted.len() {
            0 => Tokens::default(),
            1 => counted[0],
            _ => counted.remove(0),
        }
    }

    fn mcp_url(&self) -> Option<String> {
        Some("http://127.0.0.1:1/mcp".to_string())
    }

    fn ask(&self, ask: ApiAsk, hear: &mut dyn FnMut(Heard)) -> anyhow::Result<Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        let api = self.api.lock().unwrap().clone();
        api(&ask, hear)
    }

    fn work(&self, turn: &OwnTurn, hear: &mut dyn FnMut(Heard)) -> Worked {
        let asked = (turn.dir.to_path_buf(), turn.ask.clone());
        self.own_asked.lock().unwrap().push(asked);
        self.own_writes.lock().unwrap().push(turn.write);
        let own = self.own.lock().unwrap().clone();
        own(turn.dir, &turn.ask, hear)
    }

    fn goes_on(&self, thread: &str, _pick: &Use) -> bool {
        self.open_threads.lock().unwrap().iter().any(|open| open == thread)
    }

    fn size_of(&self, _thread: &str) -> Option<u64> {
        *self.own_size.lock().unwrap()
    }

    // Never the one of this machine.
    fn gh(&self) -> Option<PathBuf> {
        self.gh.lock().unwrap().clone()
    }

    fn review(&self, work: &Work) -> Option<Reviewed> {
        let worktree = work.worktree.map(Path::to_path_buf);
        let asked = (
            work.project_id.to_string(),
            work.pull_request,
            worktree,
            work.branch.to_string(),
        );
        self.reviews_asked.lock().unwrap().push(asked);
        self.review.lock().unwrap().clone()
    }

    fn recording(&self, project: &ProjectInfo) -> Option<Recording> {
        self.recording.lock().unwrap().clone().filter(|_| project.git)
    }

    fn team_block(&self, ask: &TeamAsk) -> Option<TeamBlock> {
        self.team_asked.lock().unwrap().push(ask.clone());
        let team = self.team.lock().unwrap().clone()?;
        team(ask)
    }

    fn team_event(&self, event: &TeamEvent) {
        self.team_events.lock().unwrap().push(event.clone());
    }
}

impl TestHost {
    /// Let `seconds` pass.
    pub fn later(&self, seconds: i64) {
        self.clock.fetch_add(seconds, Ordering::SeqCst);
    }
}

/// How a fake CLI was called.
pub struct Called {
    pub name: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub path: String,
    pub stdin: String,
}

/// The API key of every provider.
pub const KEY: &str = "sk-test-0123456789";

pub struct Bench {
    pub host: Arc<TestHost>,
    pub board: Board,
}

pub fn git(dir: &Path, args: &[&str]) -> String {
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
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub fn commit(repo: &Path, file: &str, text: &str) -> String {
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "Change"]);
    git(repo, &["rev-parse", "HEAD"])
}

/// Write a program through another process: this one must not hold it open for
/// writing while a test in another thread forks (Linux refuses to run it then).
pub fn write_program(path: &Path, text: &str) {
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

impl Bench {
    /// `p1` is the git repository `repo-a` with one commit on `main`, `p2` the
    /// plain folder `notes`.
    pub fn new() -> Bench {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let (repo, notes) = (dir.join("repo-a"), dir.join("notes"));
        for folder in [&repo, &notes, &dir.join("bin/calls")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        git(&repo, &["init", "-q", "-b", "main"]);
        commit(&repo, "a.rs", "fn a() {}\n");
        let codex = dir.join("bin/codex");
        write_program(&codex, CLI);
        write_program(&dir.join("bin/claude"), CLI);
        let projects = vec![
            ProjectInfo {
                id: "p1".into(),
                name: "repo-a".into(),
                root: repo.clone(),
                git: true,
                default_branch: Some(("main".into(), "main".into())),
                worktrees: vec![repo],
            },
            ProjectInfo {
                id: "p2".into(),
                name: "notes".into(),
                root: notes,
                ..ProjectInfo::default()
            },
        ];
        let bin = dir.join("bin");
        let find = move |name: &str| Some(bin.join(name)).filter(|p| p.exists());
        let host = Arc::new(TestHost {
            store: Store::open(&dir.join("test.lbug")).unwrap(),
            // With a key in the environment, as no test may look at an API.
            providers: Providers::with(dir.join("data"), find, |_| Some(KEY.to_string())),
            brief: Mutex::default(),
            briefs_asked: Mutex::default(),
            graph: AtomicBool::new(true),
            indexing: AtomicBool::default(),
            prepared: Mutex::default(),
            codex_starts_graph_tools: AtomicBool::default(),
            codex_options: Mutex::default(),
            codex_model_reviews: AtomicBool::default(),
            codex_elsewhere: Mutex::default(),
            counted: Mutex::default(),
            api: Mutex::new(Arc::new(|_, _| bail!("no API in this test"))),
            asked: Mutex::default(),
            own: Mutex::new(Arc::new(|_, ask, _| {
                Worked::failed(ask.thread.clone(), "no agent in this test".into())
            })),
            own_asked: Mutex::default(),
            own_writes: Mutex::default(),
            open_threads: Mutex::default(),
            own_size: Mutex::default(),
            gh: Mutex::default(),
            review: Mutex::default(),
            reviews_asked: Mutex::default(),
            recording: Mutex::default(),
            team: Mutex::default(),
            team_asked: Mutex::default(),
            team_events: Mutex::default(),
            dir,
            projects: Mutex::new(projects),
            on_projects: Mutex::new(Arc::new(|| {})),
            codex: Mutex::new(Some(codex)),
            clock: AtomicI64::new(1_000),
            _temp: temp,
        });
        let bench = Bench {
            host,
            board: Board::new(),
        };
        bench.codex_is("0.160.0");
        bench.behave(ANSWER);
        bench.claude_does(CLAUDE_ANSWER);
        bench
    }

    pub fn repo(&self) -> PathBuf {
        self.host.dir.join("repo-a")
    }

    /// Which version the fake Codex says it is, before anything asks it.
    pub fn codex_is(&self, version: &str) {
        std::fs::write(self.host.dir.join("bin/version"), version).unwrap();
    }

    /// What the fake Codex does after it has read its input.
    pub fn behave(&self, script: &str) {
        std::fs::write(self.host.dir.join("bin/behave.codex"), script).unwrap();
    }

    pub fn claude_does(&self, script: &str) {
        std::fs::write(self.host.dir.join("bin/behave.claude"), script).unwrap();
    }

    /// Choose a model for an issue; its JSON.
    pub fn choose(&self, id: &str, provider: &str, model: &str) -> Value {
        let pick = json!({ "use": { "provider": provider, "model": model, "effort": "high" } });
        self.post(&format!("board/issues/{id}"), pick)
    }

    /// Ask in the talk of an issue and wait for the end of the run.
    pub fn discuss(&self, id: &str, message: &str) -> Value {
        self.run(id, json!({ "mode": "discuss", "message": message }));
        self.ended(id)
    }

    /// The rows of an issue's conversation.
    pub fn items(&self, id: &str) -> Vec<Value> {
        let answer = self.get(&format!("board/issues/{id}/items"));
        answer["items"].as_array().unwrap().clone()
    }

    /// The same as `kind: text`, with the tool and its arguments where there are some.
    pub fn talk(&self, id: &str) -> Vec<String> {
        let word = |v: &Value| v.as_str().unwrap_or("").to_string();
        let line = |i: &Value| {
            let words = [word(&i["tool"]), word(&i["args"]), word(&i["text"])].join(" ");
            format!("{}: {}", word(&i["kind"]), words.trim())
        };
        self.items(id).iter().map(line).collect()
    }

    fn call(&self, method: &str, path: &str, body: &Value, local: bool) -> Result<Value, String> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let host: Arc<dyn Host> = self.host.clone();
        let call = Call {
            method,
            path,
            query,
            body,
            local,
        };
        self.board.handle(&host, &call).map_err(|e| format!("{e:#}"))
    }

    pub fn get(&self, path: &str) -> Value {
        self.call("GET", path, &Value::Null, true).unwrap()
    }

    pub fn post(&self, path: &str, body: Value) -> Value {
        self.call("POST", path, &body, true)
            .unwrap_or_else(|e| panic!("POST {path}: {e}"))
    }

    pub fn put(&self, path: &str, body: Value) -> Value {
        self.call("PUT", path, &body, true)
            .unwrap_or_else(|e| panic!("PUT {path}: {e}"))
    }

    /// The error of a call that must fail.
    pub fn refused(&self, method: &str, path: &str, body: Value) -> String {
        match self.call(method, path, &body, true) {
            Err(e) => e,
            Ok(v) => panic!("{method} {path} {body} was answered: {v}"),
        }
    }

    pub fn refused_from_elsewhere(&self, path: &str, body: Value) -> String {
        self.call("POST", path, &body, false).unwrap_err()
    }

    /// A `GET` of a caller on another machine.
    pub fn get_from_elsewhere(&self, path: &str) -> Value {
        self.call("GET", path, &Value::Null, false).unwrap()
    }

    /// Give this machine a GitHub CLI that writes down each call and then does `script`.
    pub fn gh_does(&self, script: &str) {
        let bin = self.host.dir.join("bin");
        std::fs::write(bin.join("gh.does"), script).unwrap();
        if self.host.gh.lock().unwrap().is_none() {
            write_program(&bin.join("gh"), GH);
            *self.host.gh.lock().unwrap() = Some(bin.join("gh"));
        }
    }

    /// How the fake GitHub CLI was called until now: the folder, then the arguments.
    pub fn gh_calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.host.dir.join("bin/gh.calls")).unwrap_or_default();
        calls.lines().map(String::from).collect()
    }

    pub fn delete(&self, path: &str) {
        let answer = self.call("DELETE", path, &Value::Null, true).unwrap();
        assert_eq!(answer, json!({ "deleted": true }));
    }

    /// A new issue of `p1`; its id.
    pub fn issue(&self, title: &str) -> String {
        let issue = self.post("board/issues", json!({ "project_id": "p1", "title": title }));
        issue["id"].as_str().unwrap().to_string()
    }

    pub fn run(&self, id: &str, body: Value) -> Value {
        self.post(&format!("board/issues/{id}/run"), body)
    }

    pub fn read(&self, id: &str) -> Value {
        let board = self.get("board");
        let mut issues = board["issues"].as_array().unwrap().iter();
        issues.find(|i| i["id"] == id).unwrap().clone()
    }

    /// The issue once its run has ended.
    pub fn ended(&self, id: &str) -> Value {
        until("the run ends", || {
            Some(self.read(id)).filter(|i| i["run"]["state"] != "running")
        })
    }

    /// The call `n` (from 1) of a fake CLI, once it has read its input.
    pub fn called(&self, n: usize) -> Called {
        let dir = self.host.dir.join("bin/calls").join(n.to_string());
        until("the CLI is called", || dir.join("ready").exists().then_some(()));
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        Called {
            name: read("name").trim().to_string(),
            args: read("args").lines().map(String::from).collect(),
            cwd: PathBuf::from(read("cwd").trim()),
            path: read("path"),
            stdin: read("stdin"),
        }
    }

    pub fn calls(&self) -> usize {
        std::fs::read_dir(self.host.dir.join("bin/calls")).unwrap().count()
    }
}

/// A shell cannot catch SIGINT when it was started with it ignored, and a test
/// run in the background of a script is: give the children the default.
pub fn default_sigint() {
    // SAFETY: SIG_DFL installs no code of this process.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
}

pub fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "waited too long until {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
